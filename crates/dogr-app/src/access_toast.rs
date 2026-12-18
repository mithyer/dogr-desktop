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
//!
//! The same report also says whether Full Disk Access is on ([`standing`]). That gives the guidance that does not wait for
//! a question: a permanent row on the settings page and a card that shows once while it is off ([`advice`]), so a person
//! meets the one switch that ends every question before the first terminal hangs on one.
//!
//! Every backend that runs terminals on a Mac is a separate program for macOS and needs the switch for itself (herdr-core,
//! dogr-backend, Rex). Only a dogr-backend reports its state, so the settings page has a drop-down of the three
//! ([`DiskRow`]): the dogr-backend row says on or off, the others say what Dogr does not know and still lead to the switch.
// TEST:access_toast::tests (this file)

use dogr_shell::{BackendKind, ConnectionId, FolderAccess, ProtectedFolder};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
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

/// Where Full Disk Access stands for the dogr-backend cores of this window: what the settings row says and whether the
/// one-time card may show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Full Disk Access is on: macOS asks no folder question for the app.
    On,
    /// Full Disk Access is off: macOS asks about each protected folder separately.
    Off {
        /// The path of the app to add under Full Disk Access, as the core reports it (empty when it did not say).
        app: String,
    },
}

/// Reads where Full Disk Access stands from the latest reports.
///
/// # Parameters
/// - `reports`: the latest report of each connection that has one.
/// - `is_local`: whether an app path is on this computer. A core that runs on another computer (reached through a
///   machine) reports the path there, and this computer's System Settings cannot grant it anything, so its report is left
///   out. A report that names no path is kept: the row then has no Finder button but still tells the state.
///
/// # Returns
/// [`Standing::Off`] when any counted report says it is off (the safer word wins, and the core with the smallest connection
/// id names the app, so the answer never depends on how the map hashed), [`Standing::On`] when every counted report that
/// knows says it is on, and `None` when no counted report knows yet (nothing is shown, the row is left out).
// TEST:access_toast::tests[standing_is_nothing_until_a_report_knows, standing_off_beats_on_and_names_the_first_app, a_report_of_another_computer_is_left_out]
pub fn standing(
    reports: &HashMap<ConnectionId, FolderAccess>,
    is_local: &dyn Fn(&str) -> bool,
) -> Option<Standing> {
    let mut off: Option<(&ConnectionId, &str)> = None;
    let mut on = false;
    for (connection, report) in reports {
        if !report.app.is_empty() && !is_local(&report.app) {
            continue;
        }
        match report.full_disk_access {
            Some(true) => on = true,
            Some(false) if off.is_none_or(|(first, _)| connection < first) => {
                off = Some((connection, report.app.as_str()));
            }
            // An off report of a later connection: the first one keeps naming the app.
            Some(false) => {}
            // The core cannot tell yet (before its first check): no word either way.
            None => {}
        }
    }
    match off {
        Some((_, app)) => Some(Standing::Off {
            app: app.to_owned(),
        }),
        None => on.then_some(Standing::On),
    }
}

/// Decides whether the one-time card that suggests Full Disk Access shows.
///
/// # Parameters
/// - `standing`: where Full Disk Access stands ([`standing`]).
/// - `closed`: whether the person closed this card before (kept in the settings file, so it is final).
/// - `question_shown`: whether the card about an open macOS question shows now. That card already carries the same
///   buttons, so this one waits behind it instead of stacking a second copy of them.
///
/// # Returns
/// The path of the app to add (empty when the core did not say) when the card shows; `None` otherwise.
// TEST:access_toast::tests[the_advice_shows_only_while_it_is_off_and_neither_closed_nor_hidden_behind_a_question]
pub fn advice(standing: Option<&Standing>, closed: bool, question_shown: bool) -> Option<&str> {
    if closed || question_shown {
        return None;
    }
    match standing? {
        Standing::Off { app } => Some(app.as_str()),
        Standing::On => None,
    }
}

/// The backends of the Full Disk Access section, in the order of its drop-down (the order of the backends table).
pub const DISK_KINDS: [BackendKind; 3] = [
    BackendKind::Herdr,
    BackendKind::DogrBackend,
    BackendKind::Rex,
];

/// A backend as the drop-down of the Full Disk Access section names it: the same words as the backends table.
///
/// # Parameters
/// - `kind`: the backend.
///
/// # Returns
/// The name, which is data (a program's name) and so is not translated.
// TEST:access_toast::tests[every_backend_has_a_label_a_name_and_a_distinct_choice_value]
pub fn kind_label(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Herdr => "herdr-core",
        BackendKind::Rex => "Rex",
        _ => "dogr-backend",
    }
}

/// The name of the program in System Settings and in the file chooser of its "+" button, which is what the person must pick:
/// the name of the app bundle, or the file name of a bare program.
///
/// # Parameters
/// - `kind`: the backend.
///
/// # Returns
/// The name, which is data and so is not translated.
// TEST:access_toast::tests[every_backend_has_a_label_a_name_and_a_distinct_choice_value]
pub fn app_name(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Herdr => "Herdr Core",
        BackendKind::Rex => "rex",
        _ => "Dogr Backend",
    }
}

/// The value a drop-down row keeps for a backend (the library's own name for it).
///
/// # Parameters
/// - `kind`: the backend.
// TEST:access_toast::tests[every_backend_has_a_label_a_name_and_a_distinct_choice_value]
pub fn kind_value(kind: BackendKind) -> &'static str {
    kind.as_str()
}

/// The places to look for the app (or program) of a backend that is installed on this computer, before the first of them is
/// taken. Rex is not here: its program is found by the Rex probe (`rex_probe::locate_program`).
///
/// # Parameters
/// - `kind`: the backend.
/// - `home`: the person's home folder.
///
/// # Returns
/// The paths, the one to add in System Settings first. They are the stable links the installers keep (`<name>.app` next to
/// `current`), the same one a dogr-backend reports for itself.
// TEST:access_toast::tests[the_installed_apps_are_looked_for_in_the_stable_links]
pub fn app_candidates(kind: BackendKind, home: &Path) -> Vec<PathBuf> {
    match kind {
        BackendKind::Herdr => vec![home.join(".local/share/herdr-core/Herdr Core.app")],
        BackendKind::DogrBackend => vec![home.join(".local/share/dogr-backend/Dogr Backend.app")],
        _ => Vec::new(),
    }
}

/// One backend as the Full Disk Access section of the settings shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskRow {
    /// The backend.
    pub kind: BackendKind,
    /// Where Full Disk Access stands, or `None` when Dogr cannot tell (only a dogr-backend reports it).
    pub standing: Option<Standing>,
    /// The path to add in System Settings, empty when the backend was not found on this computer.
    pub app: String,
}

/// Makes the rows of the section.
///
/// # Parameters
/// - `dogr`: where Full Disk Access stands for dogr-backend ([`standing`]); the other two backends do not report.
/// - `installed`: the app or program of a backend on this computer (a path), or `None` when there is none. A path the
///   dogr-backend reports for itself while it is off wins over this one.
///
/// # Returns
/// One row for each of [`DISK_KINDS`], in that order.
// TEST:access_toast::tests[a_row_has_the_state_only_a_dogr_backend_can_report, a_reported_path_wins_over_the_installed_one]
pub fn disk_rows(
    dogr: Option<Standing>,
    installed: &dyn Fn(BackendKind) -> Option<String>,
) -> Vec<DiskRow> {
    DISK_KINDS
        .iter()
        .map(|&kind| {
            let standing = (kind == BackendKind::DogrBackend)
                .then(|| dogr.clone())
                .flatten();
            let app = match &standing {
                Some(Standing::Off { app }) if !app.is_empty() => app.clone(),
                _ => installed(kind).unwrap_or_default(),
            };
            DiskRow {
                kind,
                standing,
                app,
            }
        })
        .collect()
}

/// The backend the drop-down starts on: the one of the machine that is chosen in the window.
///
/// # Parameters
/// - `selected`: the backend of the chosen machine, if a machine is chosen.
/// - `rows`: the rows ([`disk_rows`]).
///
/// # Returns
/// `selected` when it has a row; else the first backend whose Full Disk Access is off (the one that needs attention);
/// else the first row; else herdr-core.
// TEST:access_toast::tests[the_drop_down_starts_on_the_backend_of_the_chosen_machine]
pub fn disk_default(selected: Option<BackendKind>, rows: &[DiskRow]) -> BackendKind {
    selected
        .filter(|kind| rows.iter().any(|row| row.kind == *kind))
        .or_else(|| {
            rows.iter()
                .find(|row| matches!(row.standing, Some(Standing::Off { .. })))
                .map(|row| row.kind)
        })
        .or_else(|| rows.first().map(|row| row.kind))
        .unwrap_or(BackendKind::Herdr)
}

/// The text key of the sentence that says where Full Disk Access stands for a row. It takes the program's name
/// ([`app_name`]) as its one argument.
///
/// # Parameters
/// - `row`: the row.
///
/// # Returns
/// The key in `resources/strings.csv`: on, off, "cannot tell" (the program is here but does not report), or "not found".
// TEST:access_toast::tests[every_folder_and_text_of_the_reminder_has_twelve_languages, a_row_has_the_state_only_a_dogr_backend_can_report]
pub fn disk_state_key(row: &DiskRow) -> &'static str {
    match (&row.standing, row.app.is_empty()) {
        (Some(Standing::On), _) => "desktop.settings.disk.on",
        (Some(Standing::Off { .. }), _) => "desktop.settings.disk.off",
        (None, false) => "desktop.settings.disk.unknown",
        (None, true) => "desktop.settings.disk.missing",
    }
}

/// Whether the row shows the steps and the three buttons: not while it is on, and not for a program that is not here.
///
/// # Parameters
/// - `row`: the row.
// TEST:access_toast::tests[a_row_has_the_state_only_a_dogr_backend_can_report]
pub fn disk_guides(row: &DiskRow) -> bool {
    match &row.standing {
        Some(Standing::On) => false,
        Some(Standing::Off { .. }) => true,
        None => !row.app.is_empty(),
    }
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

    /// A report with only a word about Full Disk Access (no question).
    fn word(app: &str, full_disk_access: Option<bool>) -> FolderAccess {
        FolderAccess {
            full_disk_access,
            asking: Vec::new(),
            app: app.to_owned(),
        }
    }

    /// Every path is on this computer.
    fn everywhere(_: &str) -> bool {
        true
    }

    #[test]
    fn standing_is_nothing_until_a_report_knows() {
        assert_eq!(standing(&HashMap::new(), &everywhere), None);
        // A core that cannot tell yet says nothing, so neither the row nor the card shows.
        let reports = HashMap::from([(conn("dgrn-a"), word(APP, None))]);
        assert_eq!(standing(&reports, &everywhere), None);
        let reports = HashMap::from([(conn("dgrn-a"), word(APP, Some(true)))]);
        assert_eq!(standing(&reports, &everywhere), Some(Standing::On));
    }

    #[test]
    fn standing_off_beats_on_and_names_the_first_app() {
        let reports = HashMap::from([
            (conn("dgrn-b"), word("/b/Dogr Backend.app", Some(false))),
            (conn("dgrn-a"), word("/a/Dogr Backend.app", Some(false))),
            (conn("dgrn-c"), word("/c/Dogr Backend.app", Some(true))),
        ]);
        // The safer word wins, and the smallest connection id names the app whatever the map's order.
        assert_eq!(
            standing(&reports, &everywhere),
            Some(Standing::Off {
                app: "/a/Dogr Backend.app".to_owned()
            })
        );
    }

    #[test]
    fn a_report_of_another_computer_is_left_out() {
        let reports = HashMap::from([
            (
                conn("dgrn-a"),
                word("/elsewhere/Dogr Backend.app", Some(false)),
            ),
            (conn("dgrn-b"), word(APP, Some(true))),
        ]);
        let here = |path: &str| path == APP;
        // The off report names a path this computer does not have: System Settings here cannot fix it.
        assert_eq!(standing(&reports, &here), Some(Standing::On));
        // A report with no path is kept: the state is still true, only the Finder button has nothing to show.
        let reports = HashMap::from([(conn("dgrn-a"), word("", Some(false)))]);
        assert_eq!(
            standing(&reports, &here),
            Some(Standing::Off { app: String::new() })
        );
    }

    #[test]
    fn the_advice_shows_only_while_it_is_off_and_neither_closed_nor_hidden_behind_a_question() {
        let off = Standing::Off {
            app: APP.to_owned(),
        };
        assert_eq!(advice(Some(&off), false, false), Some(APP));
        // Closed for good, or the card about a question (with the same buttons) is up.
        assert_eq!(advice(Some(&off), true, false), None);
        assert_eq!(advice(Some(&off), false, true), None);
        // Nothing to suggest when it is on, or when no core knows.
        assert_eq!(advice(Some(&Standing::On), false, false), None);
        assert_eq!(advice(None, false, false), None);
    }

    /// A row of the section for a test.
    fn row(kind: BackendKind, standing: Option<Standing>, app: &str) -> DiskRow {
        DiskRow {
            kind,
            standing,
            app: app.to_owned(),
        }
    }
    #[test]
    fn every_backend_has_a_label_a_name_and_a_distinct_choice_value() {
        let values: HashSet<&str> = DISK_KINDS.iter().map(|k| kind_value(*k)).collect();
        assert_eq!(values.len(), DISK_KINDS.len(), "two backends share a value");
        // The words the person sees: the table's names in the drop-down, macOS's names in the steps.
        assert_eq!(kind_label(BackendKind::Herdr), "herdr-core");
        assert_eq!(kind_label(BackendKind::DogrBackend), "dogr-backend");
        assert_eq!(kind_label(BackendKind::Rex), "Rex");
        assert_eq!(app_name(BackendKind::Herdr), "Herdr Core");
        assert_eq!(app_name(BackendKind::DogrBackend), "Dogr Backend");
        assert_eq!(app_name(BackendKind::Rex), "rex");
    }
    #[test]
    fn the_installed_apps_are_looked_for_in_the_stable_links() {
        let home = Path::new("/h");
        assert_eq!(
            app_candidates(BackendKind::Herdr, home),
            vec![PathBuf::from("/h/.local/share/herdr-core/Herdr Core.app")]
        );
        assert_eq!(
            app_candidates(BackendKind::DogrBackend, home),
            vec![PathBuf::from(APP)]
        );
        // Rex's program is found by the Rex probe, not here.
        assert!(app_candidates(BackendKind::Rex, home).is_empty());
    }
    #[test]
    fn a_row_has_the_state_only_a_dogr_backend_can_report() {
        let off = Standing::Off {
            app: APP.to_owned(),
        };
        let found =
            |kind: BackendKind| (kind != BackendKind::Rex).then(|| format!("/found/{kind:?}"));
        let rows = disk_rows(Some(off.clone()), &found);
        assert_eq!(
            rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
            DISK_KINDS.to_vec()
        );
        // herdr-core and Rex never have a state: Dogr cannot read it.
        assert_eq!(rows[0].standing, None);
        assert_eq!(rows[2].standing, None);
        assert_eq!(rows[1].standing, Some(off));
        // A program that is here but does not report says "cannot tell" and still guides; one that is not here says so.
        assert_eq!(disk_state_key(&rows[0]), "desktop.settings.disk.unknown");
        assert!(disk_guides(&rows[0]));
        assert_eq!(disk_state_key(&rows[2]), "desktop.settings.disk.missing");
        assert!(!disk_guides(&rows[2]));
        // Off guides, on does not.
        assert_eq!(disk_state_key(&rows[1]), "desktop.settings.disk.off");
        assert!(disk_guides(&rows[1]));
        let on = disk_rows(Some(Standing::On), &found);
        assert_eq!(disk_state_key(&on[1]), "desktop.settings.disk.on");
        assert!(!disk_guides(&on[1]));
        // Without any report the dogr-backend row is "cannot tell" too.
        let quiet = disk_rows(None, &found);
        assert_eq!(quiet[1].standing, None);
    }
    #[test]
    fn a_reported_path_wins_over_the_installed_one() {
        let off = Standing::Off {
            app: APP.to_owned(),
        };
        let found = |_: BackendKind| Some("/found".to_owned());
        assert_eq!(disk_rows(Some(off), &found)[1].app, APP);
        // A report that names no path leaves the installed one.
        let silent = Standing::Off { app: String::new() };
        assert_eq!(disk_rows(Some(silent), &found)[1].app, "/found");
    }
    #[test]
    fn the_drop_down_starts_on_the_backend_of_the_chosen_machine() {
        let off = Standing::Off {
            app: APP.to_owned(),
        };
        let found = |_: BackendKind| Some("/found".to_owned());
        let rows = disk_rows(Some(off), &found);
        assert_eq!(
            disk_default(Some(BackendKind::Rex), &rows),
            BackendKind::Rex
        );
        assert_eq!(
            disk_default(Some(BackendKind::Herdr), &rows),
            BackendKind::Herdr
        );
        // No machine chosen: the one that needs attention, else the first.
        assert_eq!(disk_default(None, &rows), BackendKind::DogrBackend);
        let calm = disk_rows(Some(Standing::On), &found);
        assert_eq!(disk_default(None, &calm), BackendKind::Herdr);
        assert_eq!(disk_default(None, &[]), BackendKind::Herdr);
        // A backend with no row (the list is empty) cannot be the start.
        assert_eq!(
            disk_default(Some(BackendKind::Rex), &[]),
            BackendKind::Herdr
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
        let states = [
            disk_state_key(&row(BackendKind::DogrBackend, Some(Standing::On), "")),
            disk_state_key(&row(
                BackendKind::DogrBackend,
                Some(Standing::Off { app: String::new() }),
                "",
            )),
            disk_state_key(&row(BackendKind::Herdr, None, APP)),
            disk_state_key(&row(BackendKind::Herdr, None, "")),
        ];
        let distinct: HashSet<&str> = states.iter().copied().collect();
        assert_eq!(distinct.len(), states.len(), "two states share a text");
        for key in keys.into_iter().chain(states).chain([
            "desktop.access.asking",
            "desktop.access.hint",
            "desktop.access.openSettings",
            "desktop.access.showApp",
            "desktop.access.copyPath",
            "desktop.access.advice",
            "desktop.access.steps",
            "desktop.access.separator",
            "desktop.settings.disk.title",
        ]) {
            if let Err(why) = crate::i18n::twelve_texts(key) {
                panic!("{why}");
            }
        }
    }
}
