//! The reminder in the bottom right corner of the window about the questions macOS asks on behalf of a dogr-backend.
//!
//! Plain data, no drawing (`ui/access_area.rs` asks the cores and draws it). A dogr-backend that runs from its Mac app
//! reports, through the library's `Terminals::folder_access`, which protected folders (Desktop, Documents, Downloads,
//! network and removable volumes) macOS is asking the person about. Without that report a terminal whose program reaches
//! such a folder simply waits, and nothing in the window says why: the question is on the screen, often under other
//! windows. The reminder names the folders and offers the way that ends every question for good, Full Disk Access. macOS
//! has no dialog a program can use to ask for it, so the card opens System Settings on that page and shows the app in
//! Finder, ready to be added.
//!
//! The reminder goes away by itself when the report says nothing is asked any more (the person answered, or turned Full
//! Disk Access on). Closing it hides the questions it showed; a question that comes later has a later time and shows it
//! again.
// TEST:access_toast::tests (this file)

use dogr_shell::{ConnectionId, FolderAccess, ProtectedFolder};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// How often each connection is asked for its report. The core looks at macOS about as often (every few seconds), so a
/// shorter wait would only ask the same thing twice.
pub const POLL_EVERY: Duration = Duration::from_secs(4);

/// How long one ask may take before the window stops waiting for it; the next ask follows after [`POLL_EVERY`].
pub const CALL_TIMEOUT: Duration = Duration::from_secs(3);

/// The address that opens System Settings on the Full Disk Access page (macOS 13 and later).
// TEST:access_toast::tests[the_settings_address_names_the_full_disk_access_page]
pub const FULL_DISK_ACCESS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

/// One question of one core, the way a person closes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    /// The connection of the core that reports the question.
    pub connection: ConnectionId,
    /// The folder macOS asks about.
    pub folder: ProtectedFolder,
    /// When the question appeared (Unix milliseconds on the core's clock). A folder that is asked about again later has a
    /// later time, which is what makes a closed reminder show again.
    pub since_ms: u64,
}

/// What the reminder shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// The folders asked about, each once, the one asked first at the front.
    pub folders: Vec<ProtectedFolder>,
    /// The path of the app to add under Full Disk Access, as the core that has asked longest reports it (empty when the
    /// core did not say).
    pub app: String,
    /// Every question the reminder shows, to be hidden together when the person closes it.
    pub questions: Vec<Key>,
}

/// Decides whether the reminder shows and what it says.
///
/// # Parameters
/// - `reports`: the latest report of each connection that has one.
/// - `closed`: the questions the person closed the reminder for.
///
/// # Returns
/// The reminder when some question is asked and not closed; `None` otherwise (nothing asked, Full Disk Access on, or every
/// question closed).
// TEST:access_toast::tests[nothing_is_shown_without_a_question, a_question_shows_its_folder_and_the_app, one_folder_from_two_cores_shows_once_oldest_first, a_closed_question_stays_closed_until_a_new_one_comes, full_disk_access_silences_a_leftover_question]
pub fn plan(reports: &HashMap<ConnectionId, FolderAccess>, closed: &HashSet<Key>) -> Option<Toast> {
    let mut asked: Vec<(Key, &str)> = Vec::new();
    for (connection, report) in reports {
        // With Full Disk Access on macOS asks nothing (the core never lists a question then); a report that says both is
        // taken at its safer word, so a stale question cannot keep the reminder up.
        if report.full_disk_access == Some(true) {
            continue;
        }
        for question in &report.asking {
            let key = Key {
                connection: connection.clone(),
                folder: question.folder,
                since_ms: question.since_ms,
            };
            if !closed.contains(&key) {
                asked.push((key, report.app.as_str()));
            }
        }
    }
    // Oldest first. The folder and the connection settle a tie, so the order never depends on how the map hashed.
    asked.sort_by(|a, b| {
        (a.0.since_ms, a.0.folder, &a.0.connection).cmp(&(
            b.0.since_ms,
            b.0.folder,
            &b.0.connection,
        ))
    });
    let app = asked.first()?.1.to_owned();
    let mut folders: Vec<ProtectedFolder> = Vec::new();
    for (key, _) in &asked {
        if !folders.contains(&key.folder) {
            folders.push(key.folder);
        }
    }
    Some(Toast {
        folders,
        app,
        questions: asked.into_iter().map(|(key, _)| key).collect(),
    })
}

/// Lets go of the closed questions that a core no longer asks, so the set stays as small as the questions that are asked.
///
/// Call it with every good report, never when an ask failed: a core that does not answer for a moment has not answered the
/// questions, and a closed one must stay closed when its report comes back.
///
/// # Parameters
/// - `closed`: the closed questions (changed).
/// - `connection`: the connection the report came from.
/// - `report`: the fresh report of that connection.
// TEST:access_toast::tests[an_answered_question_is_forgotten]
pub fn forget_answered(
    closed: &mut HashSet<Key>,
    connection: &ConnectionId,
    report: &FolderAccess,
) {
    closed.retain(|key| {
        &key.connection != connection
            || report
                .asking
                .iter()
                .any(|q| q.folder == key.folder && q.since_ms == key.since_ms)
    });
}

/// The text key of a folder's name, as macOS names it in Finder and System Settings.
///
/// # Parameters
/// - `folder`: the folder macOS asks about.
///
/// # Returns
/// The key in `resources/strings.csv`; a folder this window does not know reads as "a protected folder".
// TEST:access_toast::tests[every_folder_and_text_of_the_reminder_has_twelve_languages]
pub fn folder_key(folder: ProtectedFolder) -> &'static str {
    match folder {
        ProtectedFolder::Desktop => "desktop.access.folder.desktop",
        ProtectedFolder::Documents => "desktop.access.folder.documents",
        ProtectedFolder::Downloads => "desktop.access.folder.downloads",
        ProtectedFolder::NetworkVolumes => "desktop.access.folder.networkVolumes",
        ProtectedFolder::RemovableVolumes => "desktop.access.folder.removableVolumes",
        // The library's enum may gain members; an unknown one gets the general words instead of a wrong name.
        _ => "desktop.access.folder.other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::FolderQuestion;

    /// The path a report names in these tests.
    const APP: &str = "/h/.local/share/dogr-backend/Dogr Backend.app";

    /// A connection id.
    fn conn(text: &str) -> ConnectionId {
        ConnectionId::new(text)
    }

    /// A question about `folder` that appeared at `since_ms`.
    fn q(folder: ProtectedFolder, since_ms: u64) -> FolderQuestion {
        FolderQuestion { folder, since_ms }
    }

    /// A report with these questions and no word about Full Disk Access.
    fn report(app: &str, asking: Vec<FolderQuestion>) -> FolderAccess {
        FolderAccess {
            full_disk_access: Some(false),
            asking,
            app: app.to_owned(),
        }
    }

    /// The key of a question of a connection.
    fn key(connection: &str, folder: ProtectedFolder, since_ms: u64) -> Key {
        Key {
            connection: conn(connection),
            folder,
            since_ms,
        }
    }

    #[test]
    fn nothing_is_shown_without_a_question() {
        let none = HashSet::new();
        assert_eq!(plan(&HashMap::new(), &none), None);
        // A core that reports no question, whatever it says about Full Disk Access.
        for full_disk_access in [Some(true), Some(false), None] {
            let quiet = FolderAccess {
                full_disk_access,
                asking: Vec::new(),
                app: APP.to_owned(),
            };
            let reports = HashMap::from([(conn("dgrn-a"), quiet)]);
            assert_eq!(plan(&reports, &none), None, "{full_disk_access:?}");
        }
    }

    #[test]
    fn a_question_shows_its_folder_and_the_app() {
        let reports = HashMap::from([(
            conn("dgrn-a"),
            report(APP, vec![q(ProtectedFolder::Documents, 100)]),
        )]);
        assert_eq!(
            plan(&reports, &HashSet::new()),
            Some(Toast {
                folders: vec![ProtectedFolder::Documents],
                app: APP.to_owned(),
                questions: vec![key("dgrn-a", ProtectedFolder::Documents, 100)],
            })
        );
    }

    #[test]
    fn one_folder_from_two_cores_shows_once_oldest_first() {
        let reports = HashMap::from([
            (
                conn("dgrn-a"),
                report(
                    "/a/Dogr Backend.app",
                    vec![
                        q(ProtectedFolder::Desktop, 100),
                        q(ProtectedFolder::Documents, 300),
                    ],
                ),
            ),
            (
                conn("dgrn-b"),
                report(
                    "/b/Dogr Backend.app",
                    vec![q(ProtectedFolder::Documents, 200)],
                ),
            ),
        ]);
        let toast = plan(&reports, &HashSet::new()).unwrap();
        assert_eq!(
            toast.folders,
            [ProtectedFolder::Desktop, ProtectedFolder::Documents]
        );
        // The app of the core that has waited longest.
        assert_eq!(toast.app, "/a/Dogr Backend.app");
        assert_eq!(
            toast.questions,
            [
                key("dgrn-a", ProtectedFolder::Desktop, 100),
                key("dgrn-b", ProtectedFolder::Documents, 200),
                key("dgrn-a", ProtectedFolder::Documents, 300),
            ]
        );
    }

    #[test]
    fn a_closed_question_stays_closed_until_a_new_one_comes() {
        let mut reports = HashMap::from([(
            conn("dgrn-a"),
            report(APP, vec![q(ProtectedFolder::Documents, 100)]),
        )]);
        let shown = plan(&reports, &HashSet::new()).unwrap();
        // What the close cross does: every question of the card goes into the closed set.
        let closed: HashSet<Key> = shown.questions.into_iter().collect();
        assert_eq!(plan(&reports, &closed), None);
        // The same folder asked about again later (a later time), and another folder: only the new ones show.
        reports.insert(
            conn("dgrn-a"),
            report(
                APP,
                vec![
                    q(ProtectedFolder::Documents, 100),
                    q(ProtectedFolder::Downloads, 500),
                ],
            ),
        );
        let again = plan(&reports, &closed).unwrap();
        assert_eq!(again.folders, [ProtectedFolder::Downloads]);
        reports.insert(
            conn("dgrn-a"),
            report(APP, vec![q(ProtectedFolder::Documents, 900)]),
        );
        let later = plan(&reports, &closed).unwrap();
        assert_eq!(
            later.questions,
            [key("dgrn-a", ProtectedFolder::Documents, 900)]
        );
    }

    #[test]
    fn full_disk_access_silences_a_leftover_question() {
        let both = FolderAccess {
            full_disk_access: Some(true),
            asking: vec![q(ProtectedFolder::Documents, 100)],
            app: APP.to_owned(),
        };
        let reports = HashMap::from([(conn("dgrn-a"), both)]);
        assert_eq!(plan(&reports, &HashSet::new()), None);
    }

    #[test]
    fn an_answered_question_is_forgotten() {
        let mut closed = HashSet::from([
            key("dgrn-a", ProtectedFolder::Documents, 100),
            key("dgrn-a", ProtectedFolder::Desktop, 200),
            key("dgrn-b", ProtectedFolder::Documents, 100),
        ]);
        // The core of `a` still asks about Desktop, and Documents was answered; `b` is not part of this report.
        let fresh = report(APP, vec![q(ProtectedFolder::Desktop, 200)]);
        forget_answered(&mut closed, &conn("dgrn-a"), &fresh);
        assert_eq!(
            closed,
            HashSet::from([
                key("dgrn-a", ProtectedFolder::Desktop, 200),
                key("dgrn-b", ProtectedFolder::Documents, 100),
            ])
        );
    }

    #[test]
    fn the_settings_address_names_the_full_disk_access_page() {
        assert!(FULL_DISK_ACCESS_URL.starts_with("x-apple.systempreferences:"));
        assert!(FULL_DISK_ACCESS_URL.ends_with("Privacy_AllFiles"));
    }

    /// Every folder has its own key, and every key (and every text the card uses) has all twelve languages.
    // TEST:i18n::tests[every_key_in_the_code_has_twelve_texts] (scans the literal calls; the keys chosen by `folder_key` are checked here)
    #[test]
    fn every_folder_and_text_of_the_reminder_has_twelve_languages() {
        let folders = [
            ProtectedFolder::Desktop,
            ProtectedFolder::Documents,
            ProtectedFolder::Downloads,
            ProtectedFolder::NetworkVolumes,
            ProtectedFolder::RemovableVolumes,
            ProtectedFolder::Other,
        ];
        let keys: HashSet<&str> = folders.iter().map(|f| folder_key(*f)).collect();
        assert_eq!(keys.len(), folders.len(), "two folders share a key");
        for key in keys.into_iter().chain([
            "desktop.access.asking",
            "desktop.access.hint",
            "desktop.access.openSettings",
            "desktop.access.showApp",
            "desktop.access.separator",
        ]) {
            if let Err(why) = crate::i18n::twelve_texts(key) {
                panic!("{why}");
            }
        }
    }
}
