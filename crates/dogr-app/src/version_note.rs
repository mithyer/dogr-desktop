//! The reminder that a connected backend is older than the version the library was tested with.
//!
//! The library keeps one table of what it was tested against (`dogr_shell::tested::TESTED`) and one way to compare a
//! running version with it (`Tested::relation_to`). This module is the window's use of both: it turns what a connection
//! says about itself into a plain value the settings page draws, and it is the only place that decides when to remind.
//!
//! The rule is the library's own: remind only when the answer is `Relation::Older`. A newer version may work and was not
//! tried, and a version with no number cannot be compared; neither is worth a warning, so the window stays silent on
//! both (unlike the gate of `dogr_hc::compat`, which refuses a core it cannot read, because it protects calls).
//!
//! This module has no GPUI code, so the rules are unit tested without a window.
// TEST:version_note::tests (this file)
use dogr_shell::tested::{Relation, tested_for};
use dogr_shell::{BackendInfo, BackendKind};

/// The name of a kind of backend as the person reads it (a program's name, so it is not translated).
///
/// # Parameters
/// - `kind`: the kind of backend a connection speaks to.
///
/// # Returns
/// `Rex`, `dogr-backend` or `herdr-core`.
// TEST:version_note::tests[a_note_names_the_program_it_is_about]
pub fn program_name(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Rex => "Rex",
        BackendKind::DogrBackend => "dogr-backend",
        _ => "herdr-core",
    }
}

/// The address of the project page of a backend, which its name in the settings table opens.
///
/// # Parameters
/// - `kind`: the kind of backend.
///
/// # Returns
/// The `https` address of herdr-core's, dogr-backend's or Rex's page (herdr-core is the answer for a kind the table does
/// not list, as in [`program_name`]).
// TEST:version_note::tests[a_program_name_opens_its_project_page]
pub fn program_url(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Rex => "https://www.superlogical.com/rex",
        BackendKind::DogrBackend => "https://github.com/mithyer/dogr-backend",
        _ => "https://github.com/herdrdev/herdr-core",
    }
}

/// The address of the project page of the dogr-shell library, which its heading in the settings opens.
pub const SHELL_URL: &str = "https://github.com/mithyer/dogr-shell";

/// The short name of a kind of backend for the small tag on a machine's card (the full name shows in its hint and in its
/// details). Like [`program_name`] it is a program's name, so it is not translated.
///
/// # Parameters
/// - `kind`: the kind of backend a connection speaks to.
///
/// # Returns
/// `Rex`, `dgrn` (dogr-backend's command) or `hc` (herdr-core's command).
// TEST:version_note::tests[a_note_names_the_program_it_is_about]
pub fn program_tag(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Rex => "Rex",
        BackendKind::DogrBackend => "dgrn",
        _ => "hc",
    }
}

/// What to say about a connected backend's version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reminder {
    /// Nothing to say: the version is the tested one or newer, or it cannot be compared.
    None,
    /// The backend runs an older version than the one the library was tested with.
    Older {
        /// The version the backend says it runs.
        running: String,
        /// The version the library was tested with.
        tested: String,
    },
}

/// Decides what to say about one connection.
///
/// # Parameters
/// - `info`: what the connection says about its backend (`Terminals::info()`).
///
/// # Returns
/// [`Reminder::Older`] when the library was tested with a higher version of that kind of backend; otherwise
/// [`Reminder::None`] (also for a kind the library's table does not list).
// TEST:version_note::tests[an_older_backend_is_reminded_and_the_rest_are_not, a_kind_of_backend_is_compared_with_its_own_entry]
pub fn reminder_for(info: &BackendInfo) -> Reminder {
    let Some(tested) = tested_for(info.kind) else {
        return Reminder::None;
    };
    match tested.relation_to(info) {
        Relation::Older => Reminder::Older {
            running: info.version.clone(),
            tested: tested.version.to_owned(),
        },
        _ => Reminder::None,
    }
}

/// A server the settings page tells the person about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerNote {
    /// The name the person sees for the server (its machine's name).
    pub name: String,
    /// The program the server is (`program_name`), so that the note does not call a dogr-backend core Rex.
    pub program: &'static str,
    /// The version the server says it runs.
    pub running: String,
    /// The version the library was tested with.
    pub tested: String,
}

/// The notes for a list of named connections: one for each that is older than tested.
///
/// # Parameters
/// - `servers`: the connections that are open, each with the name to show and what it says about itself. A connection
///   that is not open is not in the list (it has no version to compare).
///
/// # Returns
/// The notes, in the order of the list.
// TEST:version_note::tests[only_the_older_servers_get_a_note]
pub fn notes_for(servers: &[(String, BackendInfo)]) -> Vec<ServerNote> {
    servers
        .iter()
        .filter_map(|(name, info)| match reminder_for(info) {
            Reminder::Older { running, tested } => Some(ServerNote {
                name: name.clone(),
                program: program_name(info.kind),
                running,
                tested,
            }),
            Reminder::None => None,
        })
        .collect()
}

/// The sessions to run `dgrn update` for, in the order to run them.
///
/// The program on disk is one for every session, but each session has its own core. The first call swaps the program in and
/// restarts that session's core; a later call finds the program current and only restarts a core that still runs an older
/// build. So every session with a core goes through the call once, the older ones first (a failure then stops the run
/// where it matters most).
///
/// # Parameters
/// - `cores`: each dogr-backend core of the person's list: its session, and whether its open connection says it is older
///   than tested (a core that is not connected counts as not older).
///
/// # Returns
/// The sessions without repeats, older ones first; `default` alone when there is no core (the update of the program
/// itself, for the session a `dgrn` started by hand uses).
// TEST:version_note::tests[the_sessions_to_update_start_with_the_older_ones]
pub fn sessions_to_update(cores: &[(String, bool)]) -> Vec<String> {
    let mut sessions: Vec<String> = Vec::new();
    for want_older in [true, false] {
        for (session, older) in cores {
            if *older == want_older && !sessions.contains(session) {
                sessions.push(session.clone());
            }
        }
    }
    if sessions.is_empty() {
        sessions.push(crate::dgrn_hosts::DEFAULT_SESSION.to_owned());
    }
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::BackendKind;

    /// What a connection of a kind and a version says about itself (no abilities: the reminder reads only the version).
    fn info(kind: BackendKind, version: &str) -> BackendInfo {
        BackendInfo {
            kind,
            version: version.to_owned(),
            generation: None,
            revision: None,
            capabilities: Vec::new(),
        }
    }

    /// The version the library was tested with for a kind.
    fn tested(kind: BackendKind) -> &'static str {
        tested_for(kind).expect("the table lists the kind").version
    }

    #[test]
    fn an_older_backend_is_reminded_and_the_rest_are_not() {
        let rex = tested(BackendKind::Rex);
        assert_eq!(
            reminder_for(&info(BackendKind::Rex, "0.0.1")),
            Reminder::Older {
                running: "0.0.1".into(),
                tested: rex.into()
            }
        );
        // The tested version, a newer one and one with no number say nothing.
        assert_eq!(reminder_for(&info(BackendKind::Rex, rex)), Reminder::None);
        assert_eq!(
            reminder_for(&info(BackendKind::Rex, "99.0.0")),
            Reminder::None
        );
        assert_eq!(
            reminder_for(&info(BackendKind::Rex, "unknown")),
            Reminder::None
        );
        assert_eq!(reminder_for(&info(BackendKind::Rex, "")), Reminder::None);
    }

    #[test]
    fn a_kind_of_backend_is_compared_with_its_own_entry() {
        // A herdr-core number is judged by herdr-core's entry, not by Rex's: 0.1.23-era numbers are far below Rex's.
        let herdr = tested(BackendKind::Herdr);
        assert_eq!(
            reminder_for(&info(BackendKind::Herdr, herdr)),
            Reminder::None
        );
        assert!(matches!(
            reminder_for(&info(BackendKind::Herdr, "0.0.1")),
            Reminder::Older { .. }
        ));
    }

    #[test]
    fn only_the_older_servers_get_a_note() {
        let servers = vec![
            ("studio".to_owned(), info(BackendKind::Rex, "0.0.1")),
            ("laptop".to_owned(), info(BackendKind::Rex, "99.0.0")),
            ("nas".to_owned(), info(BackendKind::Rex, "0.0.2")),
        ];
        let notes = notes_for(&servers);
        assert_eq!(
            notes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
            ["studio", "nas"]
        );
        assert_eq!(notes[0].running, "0.0.1");
        assert_eq!(notes[0].tested, tested(BackendKind::Rex));
        assert!(notes_for(&[]).is_empty());
    }

    #[test]
    fn a_program_name_opens_its_project_page() {
        for kind in crate::backends::KINDS {
            // Every table row has an https page of its own, and the three pages differ.
            assert!(program_url(kind).starts_with("https://"));
        }
        assert_eq!(
            program_url(BackendKind::DogrBackend),
            "https://github.com/mithyer/dogr-backend"
        );
        assert_ne!(
            program_url(BackendKind::Herdr),
            program_url(BackendKind::Rex)
        );
        assert!(SHELL_URL.starts_with("https://github.com/mithyer/"));
    }

    #[test]
    fn a_note_names_the_program_it_is_about() {
        // A dogr-backend build with no `-d` number counts as build 0, older than the tested `0.1.23-d3`; the note must say
        // dogr-backend, not Rex (seen on the settings page of a window on 2026-12-16).
        let notes = notes_for(&[
            ("core".to_owned(), info(BackendKind::DogrBackend, "0.1.23")),
            ("rex".to_owned(), info(BackendKind::Rex, "0.0.1")),
        ]);
        assert_eq!(notes[0].program, "dogr-backend");
        assert_eq!(notes[0].tested, tested(BackendKind::DogrBackend));
        assert_eq!(notes[1].program, "Rex");
        assert_eq!(program_name(BackendKind::Herdr), "herdr-core");
        assert_eq!(program_tag(BackendKind::Herdr), "hc");
        assert_eq!(program_tag(BackendKind::DogrBackend), "dgrn");
        assert_eq!(program_tag(BackendKind::Rex), "Rex");
    }

    #[test]
    fn the_sessions_to_update_start_with_the_older_ones() {
        let cores = [
            ("home".to_owned(), false),
            ("work".to_owned(), true),
            ("home".to_owned(), true),
            ("lab".to_owned(), false),
        ];
        // `home` is older in one record, so it counts as older; every session once.
        assert_eq!(sessions_to_update(&cores), ["work", "home", "lab"]);
        assert_eq!(sessions_to_update(&[]), ["default"]);
    }
}
