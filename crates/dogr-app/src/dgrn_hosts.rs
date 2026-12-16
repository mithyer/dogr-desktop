//! The dogr-backend cores the person added, as plain data.
//!
//! A dogr-backend (`dgrn`) is a second kind of core beside herdr-core. The window keeps no single one of it: like a Rex
//! server, each one is a saved record and a connection of its own, so that several of them (and herdr-core) can be open
//! at the same time. A record names a SESSION of the local `dgrn` program (`DGRN_SESSION`, see
//! `docs/handoff-dogr-backend.md`, "5a"); other computers are added INTO that core with `machine.add`, not as records.
//! This module is the data and the rules: what a record holds, which session names are accepted, how a record gets its
//! id and how a connection id is made from it. It has no window code and starts nothing (the connection is
//! `crate::dgrn_link`). The records are saved in `workspace.json`, format 4 (`crate::store`).
//!
//! A record's `id` is made once, when the core is added, and never changes. The id of the connection (and so the key of
//! the core's machines, `crate::identity`) is built from it, not from the session name, so the person can rename the
//! record without every name, colour and choice saved under a machine's key being lost.
// TEST:dgrn_hosts::tests (this file), store::tests[the_first_dgrn_host_makes_format_4_and_keeps_the_older_file_once]
use dogr_shell::ConnectionId;
use serde::{Deserialize, Serialize};

/// The longest name kept for a core, in characters (the same limit as the person's own names, `store::ALIAS_LIMIT`).
pub const NAME_LIMIT: usize = 120;

/// The longest session name accepted, in bytes. The session goes into folder and pipe names inside the backend, so it is
/// kept short enough for a socket path.
pub const SESSION_LIMIT: usize = 64;

/// The session a record uses when none was typed: the one a `dgrn` started by hand uses too.
pub const DEFAULT_SESSION: &str = "default";

/// The start of the connection id of every dogr-backend core (the rest is the record's id). The window tells a machine of
/// a dogr-backend from one of herdr-core or of a Rex server by it, because a machine's own fields cannot say so.
pub const CONNECTION_PREFIX: &str = "dgrn-";

/// Why a typed session name is not one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionError {
    /// More than [`SESSION_LIMIT`] bytes.
    TooLong,
    /// A character other than an ASCII letter, a digit, `-`, `_` or `.`, or a name that starts with a dot (`.` and `..`
    /// are folder names). The backend refuses less than this; the window is stricter so that one name works the same on
    /// every system and never needs quoting in a command line.
    BadCharacter,
}

/// One dogr-backend core of the person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DgrnHost {
    /// Made when the core was added; never changes. See the module text.
    pub id: String,
    /// The name shown for the core's first machine until the person gives it a name of their own.
    pub name: String,
    /// The session of the local `dgrn` this record connects to (`DGRN_SESSION`); [`DEFAULT_SESSION`] for the usual one.
    pub session: String,
    /// The id of the computer the core runs on (its first machine's own id), learned at a connection. The card of a core
    /// that is not connected carries it, so the card keeps its saved name, colour and place whether or not the core is up.
    /// A core is a local session, so a changed id is adopted and never refused (a Rex server on another computer is
    /// different: there a changed id means another computer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
}

impl DgrnHost {
    /// The id the library gives the connection of this core, which is part of the key of its machines.
    ///
    /// # Returns
    /// `dgrn-<id>`: not equal to the id of herdr-core's connection or of a Rex server's, and the same for as long as the
    /// record lives.
    // TEST:dgrn_hosts::tests[the_connection_id_follows_the_record_and_not_the_session]
    pub fn connection_id(&self) -> ConnectionId {
        connection_of(&self.id)
    }
}

/// Whether a machine was read from a dogr-backend of the list.
///
/// # Parameters
/// - `id`: the machine's scoped id.
///
/// # Returns
/// `true` when its connection is one of a dogr-backend ([`DgrnHost::connection_id`]).
// TEST:dgrn_hosts::tests[a_machine_is_told_by_its_connection]
pub fn is_dgrn(id: &dogr_shell::ScopedMachineId) -> bool {
    is_dgrn_connection(&id.connection)
}

/// Whether a connection is a dogr-backend's.
///
/// # Parameters
/// - `connection`: the connection id.
///
/// # Returns
/// `true` when it starts with [`CONNECTION_PREFIX`].
// TEST:dgrn_hosts::tests[a_machine_is_told_by_its_connection]
pub fn is_dgrn_connection(connection: &ConnectionId) -> bool {
    connection.as_str().starts_with(CONNECTION_PREFIX)
}

/// The id of the record a dogr-backend machine was read from.
///
/// # Parameters
/// - `id`: the machine's scoped id.
///
/// # Returns
/// The record's id ([`DgrnHost::id`]), or `None` for a machine that is not a dogr-backend's.
// TEST:dgrn_hosts::tests[a_machine_is_told_by_its_connection]
pub fn host_of(id: &dogr_shell::ScopedMachineId) -> Option<&str> {
    id.connection.as_str().strip_prefix(CONNECTION_PREFIX)
}

/// The connection id of a core, from the id of its record (what `DgrnHost::connection_id` says, for a caller that only
/// holds the id).
///
/// # Parameters
/// - `host`: the record's id ([`DgrnHost::id`]).
///
/// # Returns
/// `dgrn-<host>`; [`host_of`] is its inverse.
// TEST:dgrn_hosts::tests[the_connection_id_follows_the_record_and_not_the_session]
pub fn connection_of(host: &str) -> ConnectionId {
    ConnectionId::new(format!("{CONNECTION_PREFIX}{host}"))
}

/// Checks the text a person typed for a session name.
///
/// # Parameters
/// - `text`: what was typed; blanks around it are ignored, and nothing at all means [`DEFAULT_SESSION`].
///
/// # Returns
/// The session name, or what is wrong with it.
// TEST:dgrn_hosts::tests[a_session_name_is_short_and_plain]
pub fn parse_session(text: &str) -> Result<String, SessionError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(DEFAULT_SESSION.to_owned());
    }
    if text.len() > SESSION_LIMIT {
        return Err(SessionError::TooLong);
    }
    let plain = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !plain || text.starts_with('.') {
        return Err(SessionError::BadCharacter);
    }
    Ok(text.to_owned())
}

/// The name a new core gets when the person gave none.
///
/// # Parameters
/// - `session`: the session the record connects to.
///
/// # Returns
/// `dogr-backend` for the usual session, `dogr-backend (<session>)` for another one, so that two records can be told
/// apart in the list.
// TEST:dgrn_hosts::tests[a_core_without_a_name_is_named_after_its_session]
pub fn default_name(session: &str) -> String {
    if session == DEFAULT_SESSION {
        "dogr-backend".to_owned()
    } else {
        format!("dogr-backend ({session})")
    }
}

/// Keeps a name: trimmed and cut to [`NAME_LIMIT`] characters.
///
/// # Parameters
/// - `text`: what the person typed.
///
/// # Returns
/// The name, or `None` when nothing is left.
// TEST:dgrn_hosts::tests[a_name_is_trimmed_and_cut]
pub fn clean_name(text: &str) -> Option<String> {
    let name: String = text.trim().chars().take(NAME_LIMIT).collect();
    let name = name.trim_end().to_owned();
    (!name.is_empty()).then_some(name)
}

/// Makes the id of a new record.
///
/// # Parameters
/// - `existing`: the records that are kept already; the new id is not one of theirs.
/// - `now_nanos`: the time now in nanoseconds since 1970 (a parameter so a test can make the same time twice).
///
/// # Returns
/// A short lowercase hexadecimal id.
// TEST:dgrn_hosts::tests[a_new_id_is_never_one_that_exists]
pub fn new_id(existing: &[DgrnHost], now_nanos: u128) -> String {
    let mut number = now_nanos;
    loop {
        let id = format!("{number:x}");
        if existing.iter().all(|host| host.id != id) {
            return id;
        }
        number += 1;
    }
}

/// Why the add page cannot make a record of what the person typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewHostError {
    /// The session name is not one (see [`parse_session`]).
    Session(SessionError),
    /// A record for the same session is kept already: a second one would open a second connection to one core and show
    /// its terminals twice.
    AlreadyAdded,
}

/// Makes the record of a core the person is adding.
///
/// # Parameters
/// - `session_text`: what was typed for the session; empty means [`DEFAULT_SESSION`].
/// - `name_text`: what was typed for the name; empty means "name it after its session" ([`default_name`]).
/// - `existing`: the records that are kept (the new record is not a second one of the same session).
/// - `now_nanos`: the time now in nanoseconds since 1970, for the id ([`new_id`]).
///
/// # Returns
/// The new record, or why there is none.
// TEST:dgrn_hosts::tests[a_new_host_is_named_and_checked_against_the_list]
pub fn new_host(
    session_text: &str,
    name_text: &str,
    existing: &[DgrnHost],
    now_nanos: u128,
) -> Result<DgrnHost, NewHostError> {
    let session = parse_session(session_text).map_err(NewHostError::Session)?;
    if existing.iter().any(|host| host.session == session) {
        return Err(NewHostError::AlreadyAdded);
    }
    let name = clean_name(name_text).unwrap_or_else(|| default_name(&session));
    Ok(DgrnHost {
        id: new_id(existing, now_nanos),
        name,
        session,
        host_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::{MachineId, ScopedMachineId};

    /// A record for the tests.
    fn host(id: &str, session: &str) -> DgrnHost {
        DgrnHost {
            id: id.to_owned(),
            name: format!("name {id}"),
            session: session.to_owned(),
            host_id: None,
        }
    }

    /// An empty text is the usual session; a plain name is kept; a long or odd one is refused.
    #[test]
    fn a_session_name_is_short_and_plain() {
        assert_eq!(parse_session(""), Ok("default".to_owned()));
        assert_eq!(parse_session("  work-1_a.b "), Ok("work-1_a.b".to_owned()));
        assert_eq!(parse_session(&"a".repeat(64)), Ok("a".repeat(64)));
        assert_eq!(parse_session(&"a".repeat(65)), Err(SessionError::TooLong));
        for bad in [
            "a b", "a/b", "a\\b", "a:b", ".", "..", ".hidden", "é", "a\tb",
        ] {
            assert_eq!(
                parse_session(bad),
                Err(SessionError::BadCharacter),
                "{bad:?}"
            );
        }
    }

    /// The name of a record that was not named says which session it is.
    #[test]
    fn a_core_without_a_name_is_named_after_its_session() {
        assert_eq!(default_name("default"), "dogr-backend");
        assert_eq!(default_name("work"), "dogr-backend (work)");
    }

    /// A name is trimmed and cut at the limit; blanks alone are no name.
    #[test]
    fn a_name_is_trimmed_and_cut() {
        assert_eq!(clean_name("  x  "), Some("x".to_owned()));
        assert_eq!(clean_name("   "), None);
        assert_eq!(clean_name(&"é".repeat(200)).unwrap().chars().count(), 120);
    }

    /// The same time twice never gives the same id.
    #[test]
    fn a_new_id_is_never_one_that_exists() {
        let first = new_id(&[], 255);
        assert_eq!(first, "ff");
        let kept = [host(&first, "default")];
        assert_ne!(new_id(&kept, 255), first);
    }

    /// The id of the connection follows the record's id, so renaming the session or the record changes nothing.
    #[test]
    fn the_connection_id_follows_the_record_and_not_the_session() {
        let mut one = host("ab12", "default");
        let before = one.connection_id();
        assert_eq!(before.as_str(), "dgrn-ab12");
        one.session = "other".to_owned();
        one.name = "renamed".to_owned();
        assert_eq!(one.connection_id(), before);
        assert_ne!(
            before.as_str(),
            crate::rex_hosts::connection_of("ab12").as_str(),
            "a Rex server and a dogr-backend with one id are two connections"
        );
    }

    /// A machine is told by its connection, and the record id comes back out of it.
    #[test]
    fn a_machine_is_told_by_its_connection() {
        let id = |connection| ScopedMachineId::new(connection, MachineId::new("m1"));
        let mine = id(connection_of("ab12"));
        let core = id(dogr_hc::link::connection_id());
        let rex = id(crate::rex_hosts::connection_of("ab12"));
        assert!(is_dgrn(&mine));
        assert_eq!(host_of(&mine), Some("ab12"));
        assert!(!is_dgrn(&core) && host_of(&core).is_none());
        assert!(!is_dgrn(&rex) && host_of(&rex).is_none());
        assert!(is_dgrn_connection(&connection_of("x")));
    }

    /// A new record is named, gets a new id, and a second record for one session is refused.
    #[test]
    fn a_new_host_is_named_and_checked_against_the_list() {
        let kept = [host("1", "default")];
        let made = new_host("work", "", &kept, 1).expect("a new session");
        assert_eq!(made.session, "work");
        assert_eq!(made.name, "dogr-backend (work)");
        assert_ne!(made.id, "1");
        let named = new_host("work", " Mine ", &kept, 1).expect("a new session");
        assert_eq!(named.name, "Mine");
        // Nothing typed means the usual session, which the list holds already.
        assert_eq!(new_host("", "", &kept, 1), Err(NewHostError::AlreadyAdded));
        assert_eq!(
            new_host("a b", "", &kept, 1),
            Err(NewHostError::Session(SessionError::BadCharacter))
        );
    }
}
