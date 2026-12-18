//! The reminder in the bottom right corner of the window about a dogr-backend core that is older than the version the
//! library was tested with.
//!
//! Plain data, no drawing (`ui/core_update_area.rs` draws it). Unlike herdr-core, which the start updates by itself
//! (`session::connect`), a dogr-backend is never updated unasked: `dgrn` itself checks for nothing, and an update restarts
//! the core. So the window only says so, as soon as a connection reports an older version, and offers the update as a
//! button in the reminder (the same button as in the backends table of the settings). The reminder closes itself for the
//! rest of the run when the person closes it.
// TEST:backend_toast::tests (this file)

use crate::backends;
use crate::session::CoreUpdate;
use crate::version_note::ServerNote;

/// What the reminder shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    /// The oldest version a dogr-backend core runs.
    pub running: String,
    /// The version the library was tested with.
    pub tested: String,
    /// Whether the update is running now (the button waits).
    pub busy: bool,
    /// Why the last try did not work, in the words of `dgrn update`; shown small under the sentence.
    pub failure: Option<String>,
}

/// Decides whether the reminder shows.
///
/// # Parameters
/// - `older`: the dogr-backend cores that are older than tested, as [`crate::version_note::notes_for`] lists them (empty
///   when every connected core is current; a core that is not connected has no version and is not in the list).
/// - `update`: what the update button is doing.
/// - `dismissed`: whether the person closed the reminder during this run.
///
/// # Returns
/// The reminder when some core is older and the person has not closed it; `None` otherwise.
// TEST:backend_toast::tests[an_older_core_shows_the_reminder, a_closed_reminder_stays_closed, the_oldest_core_is_named]
pub fn plan(older: &[ServerNote], update: &CoreUpdate, dismissed: bool) -> Option<Toast> {
    if dismissed {
        return None;
    }
    let first = older.first()?;
    Some(Toast {
        running: backends::oldest_of(older.iter().map(|note| note.running.as_str())),
        tested: first.tested.clone(),
        busy: *update == CoreUpdate::Busy,
        failure: match update {
            CoreUpdate::Failed(why) => Some(why.clone()),
            _ => None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A core that runs `running` where `0.1.23-d3` was tested.
    fn note(name: &str, running: &str) -> ServerNote {
        ServerNote {
            name: name.to_owned(),
            program: "dogr-backend",
            running: running.to_owned(),
            tested: "0.1.23-d3".to_owned(),
        }
    }

    #[test]
    fn an_older_core_shows_the_reminder() {
        assert_eq!(plan(&[], &CoreUpdate::Idle, false), None);
        let toast = plan(&[note("Studio", "0.1.23-d2")], &CoreUpdate::Idle, false).unwrap();
        assert_eq!(toast.running, "0.1.23-d2");
        assert_eq!(toast.tested, "0.1.23-d3");
        assert!(!toast.busy);
        assert_eq!(toast.failure, None);
        // A running update and a failed one are carried to the card.
        let busy = plan(&[note("Studio", "0.1.23-d2")], &CoreUpdate::Busy, false).unwrap();
        assert!(busy.busy);
        let failed = plan(
            &[note("Studio", "0.1.23-d2")],
            &CoreUpdate::Failed("no network".into()),
            false,
        )
        .unwrap();
        assert_eq!(failed.failure.as_deref(), Some("no network"));
    }

    #[test]
    fn a_closed_reminder_stays_closed() {
        assert_eq!(
            plan(&[note("Studio", "0.1.23-d2")], &CoreUpdate::Idle, true),
            None
        );
    }

    #[test]
    fn the_oldest_core_is_named() {
        let toast = plan(
            &[note("Work", "0.1.23-d2"), note("Home", "0.1.23-d1")],
            &CoreUpdate::Idle,
            false,
        )
        .unwrap();
        assert_eq!(toast.running, "0.1.23-d1");
    }
}
