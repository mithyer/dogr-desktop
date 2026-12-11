//! The reminder in the bottom right corner of the window about a herdr-core that could not be updated at the start.
//!
//! Plain data, no drawing (`ui/core_update_area.rs` draws it). The start updates a core that is older than the version
//! this app recommends (`session::connect`). When that fails the window still works with the older core, so nothing
//! stops the person; the reminder says the update did not work and points to the settings, where "Update now" tries
//! again and the command for doing it by hand is shown. It closes itself for the rest of the run when the person closes
//! it or opens the settings from it.
// TEST:core_toast::tests (this file)

use crate::session::{CoreVersions, Upgrade};

/// What the reminder shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// The version of the core that runs now (empty when it did not say).
    pub current: String,
    /// The version the app recommends.
    pub recommended: String,
    /// Why the update did not work, in the words of `hc update` (or what the core still runs); shown small under the
    /// sentence.
    pub reason: String,
}

/// Decides whether the reminder shows.
///
/// # Parameters
/// - `versions`: the versions of the core and what the start did about an older one.
/// - `dismissed`: whether the person closed the reminder (or opened the settings from it) during this run.
///
/// # Returns
/// The reminder when the start tried to update an older core and failed and the person has not closed it; `None` for
/// every other outcome (nothing to do, updated, or a scratch core that the app never updates).
// TEST:core_toast::tests[only_a_failed_update_shows_the_reminder, a_closed_reminder_stays_closed]
pub fn plan(versions: &CoreVersions, dismissed: bool) -> Option<Toast> {
    if dismissed {
        return None;
    }
    let Upgrade::Failed { message } = &versions.upgrade else {
        return None;
    };
    Some(Toast {
        current: versions.current.clone(),
        recommended: versions.recommended.clone(),
        reason: message.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Versions with the given outcome of the start.
    fn versions(upgrade: Upgrade) -> CoreVersions {
        CoreVersions {
            recommended: "0.1.23".into(),
            current: "0.1.13".into(),
            upgrade,
        }
    }

    #[test]
    fn only_a_failed_update_shows_the_reminder() {
        let failed = Upgrade::Failed {
            message: "no network".into(),
        };
        assert_eq!(
            plan(&versions(failed), false),
            Some(Toast {
                current: "0.1.13".into(),
                recommended: "0.1.23".into(),
                reason: "no network".into(),
            })
        );
        // The other outcomes have nothing the person must do.
        for quiet in [
            Upgrade::NotNeeded,
            Upgrade::Upgraded {
                from: "0.1.9".into(),
            },
            Upgrade::Skipped,
        ] {
            assert_eq!(plan(&versions(quiet.clone()), false), None, "{quiet:?}");
        }
    }

    #[test]
    fn a_closed_reminder_stays_closed() {
        let failed = Upgrade::Failed {
            message: "no network".into(),
        };
        assert_eq!(plan(&versions(failed), true), None);
    }
}
