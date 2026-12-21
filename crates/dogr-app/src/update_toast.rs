//! The update reminder in the bottom right corner of the window: what it says and which buttons it has.
//!
//! Plain data, no drawing (`ui/app_update_area.rs` draws it). The reminder shows while a newer Dogr is known
//! ([`Status::Available`]) and the person has not closed it for that version. It follows the install: first the offer
//! with "Update now", then the progress of the download and the check, then "Restart now" when the new app waits, or
//! the reason when the install failed. Its status sentences come from the settings page ([`update_note`],
//! [`install_note`]); only the first offer may also show a short summary from the update file.
// TEST:update_toast::tests (this file)

use crate::app_install::Install;
use crate::app_update::Status;
use crate::settings_panel::{install_note, update_note};

/// A button of the reminder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Download, check and keep the new app ready ("Update now").
    Install,
    /// Open the verified release installer or archive download URL directly in the browser ("Update").
    Download,
    /// Replace the app and start it again ("Restart now").
    Restart,
    /// Open the release page (for release notes or picking the portable archive by hand).
    Page,
    /// Close the reminder for this version.
    Close,
}

/// What the reminder shows right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// The version the reminder is about (as the update file wrote it); closing it is remembered for this version.
    pub version: String,
    /// The sentence: the key of its text, the value it holds and whether it is a failure (drawn red).
    pub note: (&'static str, Option<String>, bool),
    /// Optional short release text, separate from the status and the linked release page.
    pub summary: Option<String>,
    /// The buttons, in the order they are drawn from left to right. [`Action::Close`] is always the last one.
    pub actions: Vec<Action>,
}

/// Decides whether the reminder shows, and what it holds.
///
/// # Parameters
/// - `status`: what the look for a newer Dogr found; `None` on a system that has no update file.
/// - `install`: what the install is doing; `None` until the person started one.
/// - `can_install`: whether this copy can replace itself (it runs from a macOS `.app` bundle, an installed Windows
///   `Dogr.exe` folder, or an installed/portable Linux `dogr-app` folder). Without it the reminder offers direct
///   browser download or the release page instead of "Update now".
/// - `dismissed`: the version whose reminder the person closed, if any.
/// - `language`: the current app language for selecting a short summary.
///
/// # Returns
/// `None` when no newer version is known or the person closed this version's reminder; otherwise the reminder.
// TEST:update_toast::tests[the_reminder_follows_the_install, a_closed_reminder_stays_closed_for_its_version, no_newer_version_no_reminder]
pub fn plan(
    status: Option<&Status>,
    install: Option<&Install>,
    can_install: bool,
    dismissed: Option<&str>,
    language: &str,
) -> Option<Toast> {
    let status = status?;
    let Status::Available(offer) = status else {
        return None;
    };
    let identity = offer.identity();
    if dismissed == Some(identity.as_str()) {
        return None;
    }
    // Starting the install is a retry too, so a failure offers it again (when this copy can do it).
    let primary_action = if can_install {
        Action::Install
    } else {
        Action::Download
    };
    let (note, buttons) = match install {
        None => (
            update_note(status)?,
            vec![Some(primary_action), Some(Action::Page)],
        ),
        Some(install @ Install::Working(..)) => (install_note(install), vec![]),
        Some(install @ Install::Ready(_)) => (install_note(install), vec![Some(Action::Restart)]),
        Some(install @ Install::Failed(_)) => (
            install_note(install),
            vec![can_install.then_some(Action::Install), Some(Action::Page)],
        ),
    };
    // The buttons that do not apply (`None`) drop out; closing is always possible.
    let mut actions: Vec<Action> = buttons.into_iter().flatten().collect();
    actions.push(Action::Close);
    Some(Toast {
        version: identity,
        note,
        // Keep progress, restart, and error messages focused on the step that needs attention.
        summary: if install.is_none() {
            offer.summary_for(language).map(str::to_owned)
        } else {
            None
        },
        actions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_install::{Problem, Staged, Step};
    use crate::app_update::{Asset, Offer};
    use std::path::PathBuf;

    /// An offer for version `0.3.0`.
    fn offer() -> Offer {
        Offer {
            version: "0.3.0".into(),
            preview_build: None,
            published: None,
            tag: "v0.3.0-macos-arm64".into(),
            commit: "a".repeat(40),
            zip: Asset {
                name: "Dogr-0.3-aaaaaaaa-arm64.zip".into(),
                size: 1,
                sha256: "b".repeat(64),
            },
            installer: None,
            summary: [
                ("en".into(), "Clearer update notices.".into()),
                ("zh".into(), "更新提示更清楚。".into()),
            ]
            .into(),
        }
    }

    /// A checked package waiting for the restart.
    fn staged() -> Staged {
        Staged {
            bundle: PathBuf::from("/Applications/Dogr.app"),
            staging: PathBuf::from("/Applications/.Dogr-update-0.3.0"),
            app: PathBuf::from("/Applications/.Dogr-update-0.3.0/Dogr.app"),
            version: "0.3.0".into(),
        }
    }

    /// No summary can trigger a toast without a valid offer.
    #[test]
    fn no_newer_version_no_reminder() {
        for status in [
            None,
            Some(Status::Idle),
            Some(Status::Checking),
            Some(Status::UpToDate),
            Some(Status::Failed(crate::app_update::Problem::Invalid)),
        ] {
            assert_eq!(
                plan(status.as_ref(), None, true, None, "en"),
                None,
                "{status:?}"
            );
        }
        // An install state alone (the look has no newer version) shows nothing either.
        let ready = Install::Ready(staged());
        assert_eq!(
            plan(Some(&Status::UpToDate), Some(&ready), true, None, "en"),
            None
        );
    }

    /// The localized summary appears with the first offer only, without replacing its release-page action.
    #[test]
    fn the_reminder_follows_the_install() {
        let status = Status::Available(Box::new(offer()));
        // The offer: install (when this copy can), the release page, close.
        let first = plan(Some(&status), None, true, None, "zh").expect("offer");
        assert_eq!(first.version, "0.3.0");
        assert_eq!(first.summary.as_deref(), Some("更新提示更清楚。"));
        assert_eq!(
            first.note,
            (
                "desktop.settings.update.available",
                Some("0.3".into()),
                false
            )
        );
        assert_eq!(
            first.actions,
            vec![Action::Install, Action::Page, Action::Close]
        );
        // A copy that cannot replace itself offers direct download ("Update") and the release page.
        let by_hand = plan(Some(&status), None, false, None, "tr").expect("offer");
        assert_eq!(by_hand.summary.as_deref(), Some("Clearer update notices."));
        assert_eq!(
            by_hand.actions,
            vec![Action::Download, Action::Page, Action::Close]
        );
        let mut without_summary = offer();
        without_summary.summary.clear();
        let plain = plan(
            Some(&Status::Available(Box::new(without_summary))),
            None,
            true,
            None,
            "en",
        )
        .unwrap();
        assert_eq!(plain.summary, None);
        assert_eq!(plain.actions, first.actions);
        // Working: the progress, nothing to press but close.
        let working = Install::Working(Step::Downloading, "0.3.0".into());
        let toast = plan(Some(&status), Some(&working), true, None, "en").expect("working");
        assert_eq!(toast.summary, None);
        assert_eq!(toast.note.0, "desktop.settings.update.working.download");
        assert_eq!(toast.actions, vec![Action::Close]);
        // Ready: restart.
        let ready = Install::Ready(staged());
        let toast = plan(Some(&status), Some(&ready), true, None, "en").expect("ready");
        assert_eq!(toast.summary, None);
        assert_eq!(toast.note.0, "desktop.settings.update.ready");
        assert_eq!(toast.actions, vec![Action::Restart, Action::Close]);
        // Failed: red, and the install can be tried again.
        let failed = Install::Failed(Problem::Damaged);
        let toast = plan(Some(&status), Some(&failed), true, None, "en").expect("failed");
        assert_eq!(toast.summary, None);
        assert!(toast.note.2, "a failure is drawn as one");
        assert_eq!(
            toast.actions,
            vec![Action::Install, Action::Page, Action::Close]
        );
        let toast = plan(Some(&status), Some(&failed), false, None, "en").expect("failed");
        assert_eq!(toast.actions, vec![Action::Page, Action::Close]);
    }

    /// A summary cannot bring back a reminder dismissed for the same version.
    #[test]
    fn a_closed_reminder_stays_closed_for_its_version() {
        let status = Status::Available(Box::new(offer()));
        assert_eq!(plan(Some(&status), None, true, Some("0.3.0"), "en"), None);
        // Closed for another version: this one still shows.
        assert!(plan(Some(&status), None, true, Some("0.2.5"), "en").is_some());
        // The window forgets the closing when the install answers (see `DogrApp::set_app_install`), so a state that
        // needs the person (ready, failed) is never hidden by an old close: here the plan itself obeys `dismissed`.
        let ready = Install::Ready(staged());
        assert_eq!(
            plan(Some(&status), Some(&ready), true, Some("0.3.0"), "en"),
            None
        );
        // Preview builds are identified by their preview build number, so dismissing preview.1 does not silence preview.2.
        let mut preview1 = offer();
        preview1.version = "0.4.7".into();
        preview1.preview_build = Some(1);
        let mut preview2 = preview1.clone();
        preview2.preview_build = Some(2);
        let toast1 = plan(
            Some(&Status::Available(Box::new(preview1.clone()))),
            None,
            true,
            None,
            "en",
        )
        .expect("preview1");
        assert_eq!(toast1.version, "0.4.7-preview.1");
        assert_eq!(toast1.note.1.as_deref(), Some("0.4.7-preview.1"));
        assert_eq!(
            plan(
                Some(&Status::Available(Box::new(preview1))),
                None,
                true,
                Some("0.4.7-preview.1"),
                "en",
            ),
            None
        );
        assert!(
            plan(
                Some(&Status::Available(Box::new(preview2))),
                None,
                true,
                Some("0.4.7-preview.1"),
                "en",
            )
            .is_some()
        );
    }
}
