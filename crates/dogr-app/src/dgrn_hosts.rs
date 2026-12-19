//! The cores of this computer the person added (herdr-core and dogr-backend), as plain data.
//!
//! A core of this computer is a SESSION of a local program: `hc` for herdr-core (`HC_SESSION`) or `dgrn` for a
//! dogr-backend (`DGRN_SESSION`, see `docs/handoff-dogr-backend.md`, "5a"). The window keeps no single one of them: like
//! a Rex server, each one is a saved record and a connection of its own, so that several of them, of either kind and of
//! different sessions of one program, can be open at the same time and each has its own machine card. Other computers
//! are added INTO a core with `machine.add`, not as records.
//! This module is the data and the rules: what a record holds, which session names are accepted, how a record gets its
//! id, what kind of core an id says and how a connection id is made from it. It has no window code and starts nothing
//! (the connection is `crate::dgrn_link`). The records are saved in `workspace.json`, format 4 (`crate::store`).
//!
//! A record's `id` is made once, when the core is added, and never changes. The id of the connection (and so the key of
//! the core's machines, `crate::identity`) is built from it, not from the session name, so the person can rename the
//! record without every name, colour and choice saved under a machine's key being lost.
//!
//! The kind of core is told by the id, so that a caller that holds only an id (or a machine's connection) knows how to
//! reach it: a dogr-backend's id is a plain hexadecimal number and its connection is `dgrn-<id>`; a herdr-core's id
//! starts with `hc-` (or is [`LEGACY_ID`], the one that the window's single herdr-core connection had before the
//! sessions became records) and is its own connection id.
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

/// The start of the id of every herdr-core record made by the add page (the rest is a hexadecimal number). The id is the
/// connection id too, so the machines of a herdr-core carry it in their keys.
pub const HERDR_PREFIX: &str = "hc-";

/// The id of the herdr-core record that stands for the window's old single connection. The saved key of every machine
/// of that connection starts with it, so it never changes (it is [`dogr_hc::link::CONNECTION`]): the record that is made
/// from an older file, and the scratch core of a test run, take it so that nothing saved is lost.
pub const LEGACY_ID: &str = dogr_hc::link::CONNECTION;

/// Which program a core of this computer is a session of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreKind {
    /// herdr-core, reached with `hc connect` and `HC_SESSION`.
    HerdrCore,
    /// A dogr-backend, reached with `dgrn connect` and `DGRN_SESSION`.
    DogrBackend,
}

impl CoreKind {
    /// The library backend kind that matches this core kind.
    ///
    /// # Returns
    /// [`dogr_shell::BackendKind::Herdr`] for herdr-core, [`dogr_shell::BackendKind::DogrBackend`] for dogr-backend.
    pub fn backend_kind(self) -> dogr_shell::BackendKind {
        match self {
            CoreKind::HerdrCore => dogr_shell::BackendKind::Herdr,
            CoreKind::DogrBackend => dogr_shell::BackendKind::DogrBackend,
        }
    }
}

/// A core the whole run is tied to (`DOGR_SESSION`, see `crate::settings::fixed_core`): it is not a saved record but is
/// shown and connected like one, and the herdr-core sessions the person saved are left alone for the run.
#[derive(Clone, Debug)]
pub struct FixedCore {
    /// The record that stands for the core (a herdr-core one with [`LEGACY_ID`], so that what a test run saved under the
    /// old single connection is found).
    pub host: DgrnHost,
    /// How to reach a scratch core made for the run (an isolated session of `hc`, never updated by the window); `None`
    /// for a named session of the person's own herdr-core.
    pub scratch: Option<dogr_hc::Launch>,
}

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

/// One core of this computer that the person added: a session of herdr-core or of a dogr-backend ([`DgrnHost::kind`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DgrnHost {
    /// Made when the core was added; never changes. See the module text.
    pub id: String,
    /// The name shown for the core's first machine until the person gives it a name of their own. Empty for a
    /// herdr-core that was not named: its machine keeps the name the core gives it (the computer's own name), see
    /// [`DgrnHost::title`].
    pub name: String,
    /// The session of the local program this record connects to (`HC_SESSION` or `DGRN_SESSION`); [`DEFAULT_SESSION`]
    /// for the usual one.
    pub session: String,
    /// The id of the computer the core runs on (its first machine's own id), learned at a connection. The card of a core
    /// that is not connected carries it, so the card keeps its saved name, colour and place whether or not the core is up.
    /// A core is a local session, so a changed id is adopted and never refused (a Rex server on another computer is
    /// different: there a changed id means another computer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// When `true`, this core was started silently in the background to reach remote SSH machines: its own
    /// `Origin::Host` card is hidden from the machines column while the connection and remote machines stay visible.
    /// Adding the same `(kind, session)` explicitly under "This computer" clears this flag.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hide_host: bool,
}

impl DgrnHost {
    /// The id the library gives the connection of this core, which is part of the key of its machines.
    ///
    /// # Returns
    /// `dgrn-<id>` for a dogr-backend, the id itself for a herdr-core ([`connection_of`]): not equal to the id of a Rex
    /// server's connection, and the same for as long as the record lives.
    // TEST:dgrn_hosts::tests[the_connection_id_follows_the_record_and_not_the_session]
    pub fn connection_id(&self) -> ConnectionId {
        connection_of(&self.id)
    }

    /// The program this record is a session of.
    ///
    /// # Returns
    /// The kind the id says ([`kind_of_id`]).
    // TEST:dgrn_hosts::tests[the_kind_of_a_core_is_told_by_its_id]
    pub fn kind(&self) -> CoreKind {
        kind_of_id(&self.id)
    }

    /// The name to put on the card of this core's first machine.
    ///
    /// # Parameters
    /// - `own`: the name the core gave that machine (the computer's own name), when it is connected and told one.
    ///
    /// # Returns
    /// The record's name when the person gave one. A herdr-core without a name keeps the computer's own name (or
    /// `herdr-core` while that is not known), with the session added after it for any session but the usual one, so that
    /// two sessions of one computer can be told apart on the cards.
    // TEST:dgrn_hosts::tests[a_herdr_core_without_a_name_keeps_the_computers_name_and_tells_its_session]
    pub fn title(&self, own: Option<&str>) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        let base = own.filter(|name| !name.is_empty()).unwrap_or("herdr-core");
        if self.session == DEFAULT_SESSION {
            base.to_owned()
        } else {
            format!("{base} ({})", self.session)
        }
    }
}

/// Which program an id says its core is a session of.
///
/// # Parameters
/// - `id`: a record's id.
///
/// # Returns
/// [`CoreKind::HerdrCore`] for an id that starts with [`HERDR_PREFIX`] or is [`LEGACY_ID`]; any other id is a dogr-backend's.
// TEST:dgrn_hosts::tests[the_kind_of_a_core_is_told_by_its_id]
pub fn kind_of_id(id: &str) -> CoreKind {
    if id == LEGACY_ID || id.starts_with(HERDR_PREFIX) {
        CoreKind::HerdrCore
    } else {
        CoreKind::DogrBackend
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

/// Whether a connection is one of the herdr-core records (made by the add page, or the old single connection).
///
/// # Parameters
/// - `connection`: the connection id.
///
/// # Returns
/// `true` when the id is [`LEGACY_ID`] or starts with [`HERDR_PREFIX`].
// TEST:dgrn_hosts::tests[a_machine_is_told_by_its_connection]
pub fn is_herdr_connection(connection: &ConnectionId) -> bool {
    kind_of_id(connection.as_str()) == CoreKind::HerdrCore
}

/// The id of the record a machine of a core of this computer was read from.
///
/// # Parameters
/// - `id`: the machine's scoped id.
///
/// # Returns
/// The record's id ([`DgrnHost::id`]) for a machine of a dogr-backend or of a herdr-core record, or `None` for any other
/// machine (a Rex server's).
// TEST:dgrn_hosts::tests[a_machine_is_told_by_its_connection]
pub fn host_of(id: &dogr_shell::ScopedMachineId) -> Option<&str> {
    let connection = id.connection.as_str();
    if let Some(host) = connection.strip_prefix(CONNECTION_PREFIX) {
        return Some(host);
    }
    is_herdr_connection(&id.connection).then_some(connection)
}

/// The connection id of a core, from the id of its record (what `DgrnHost::connection_id` says, for a caller that only
/// holds the id).
///
/// # Parameters
/// - `host`: the record's id ([`DgrnHost::id`]).
///
/// # Returns
/// `dgrn-<host>` for a dogr-backend, `host` itself for a herdr-core; [`host_of`] is its inverse.
// TEST:dgrn_hosts::tests[the_connection_id_follows_the_record_and_not_the_session]
pub fn connection_of(host: &str) -> ConnectionId {
    match kind_of_id(host) {
        CoreKind::HerdrCore => ConnectionId::new(host),
        CoreKind::DogrBackend => ConnectionId::new(format!("{CONNECTION_PREFIX}{host}")),
    }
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

/// Makes the id of a new herdr-core record.
///
/// # Parameters
/// - `existing`: the records that are kept already; the new id is not one of theirs.
/// - `now_nanos`: the time now in nanoseconds since 1970 (a parameter so a test can make the same time twice).
///
/// # Returns
/// [`HERDR_PREFIX`] and a short lowercase hexadecimal number.
// TEST:dgrn_hosts::tests[a_new_herdr_core_is_a_record_of_its_own_kind]
pub fn new_herdr_id(existing: &[DgrnHost], now_nanos: u128) -> String {
    let mut number = now_nanos;
    loop {
        let id = format!("{HERDR_PREFIX}{number:x}");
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

/// Makes the record of a dogr-backend core the person is adding.
///
/// # Parameters
/// - `session_text`: what was typed for the session; empty means [`DEFAULT_SESSION`].
/// - `name_text`: what was typed for the name; empty means "name it after its session" ([`default_name`]).
/// - `existing`: the records that are kept (the new record is not a second one of the same session of the same program).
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
    if existing
        .iter()
        .any(|host| host.kind() == CoreKind::DogrBackend && host.session == session)
    {
        return Err(NewHostError::AlreadyAdded);
    }
    let name = clean_name(name_text).unwrap_or_else(|| default_name(&session));
    Ok(DgrnHost {
        id: new_id(existing, now_nanos),
        name,
        session,
        host_id: None,
        hide_host: false,
    })
}

/// Makes the record of a herdr-core session of this computer the person is adding.
///
/// # Parameters
/// - `session_text`: what was typed for the session; empty means [`DEFAULT_SESSION`].
/// - `name_text`: what was typed for the name; empty keeps the name the core gives its machine ([`DgrnHost::title`]).
/// - `existing`: the records that are kept (the new record is not a second one of the same herdr-core session).
/// - `now_nanos`: the time now in nanoseconds since 1970, for the id ([`new_herdr_id`]).
///
/// # Returns
/// The new record, or why there is none.
// TEST:dgrn_hosts::tests[a_new_herdr_core_is_a_record_of_its_own_kind]
pub fn new_herdr_host(
    session_text: &str,
    name_text: &str,
    existing: &[DgrnHost],
    now_nanos: u128,
) -> Result<DgrnHost, NewHostError> {
    let session = parse_session(session_text).map_err(NewHostError::Session)?;
    if existing
        .iter()
        .any(|host| host.kind() == CoreKind::HerdrCore && host.session == session)
    {
        return Err(NewHostError::AlreadyAdded);
    }
    Ok(DgrnHost {
        id: new_herdr_id(existing, now_nanos),
        name: clean_name(name_text).unwrap_or_default(),
        session,
        host_id: None,
        hide_host: false,
    })
}

/// Finds a hidden core record matching the given kind and typed session name, so explicitly adding it under
/// "This computer" can reveal it instead of failing with [`NewHostError::AlreadyAdded`].
///
/// # Parameters
/// - `kind`: the core program kind.
/// - `session_text`: what was typed for the session; empty means [`DEFAULT_SESSION`].
/// - `existing`: the records currently known.
///
/// # Returns
/// The record's id when a matching hidden record exists, else `None` (including when `session_text` is invalid).
// TEST:dgrn_hosts::tests[a_silent_host_is_hidden_and_can_be_found_for_unhiding]
pub fn hidden_host(kind: CoreKind, session_text: &str, existing: &[DgrnHost]) -> Option<String> {
    let session = parse_session(session_text).ok()?;
    existing
        .iter()
        .find(|host| host.kind() == kind && host.session == session && host.hide_host)
        .map(|host| host.id.clone())
}

/// Makes a hidden [`DEFAULT_SESSION`] record for silently starting a local core when the user adds a remote SSH
/// machine before explicitly adding this computer.
///
/// # Parameters
/// - `kind`: the core program kind (`herdr-core` or `dogr-backend`).
/// - `existing`: the records already saved (refuses to duplicate an existing `(kind, DEFAULT_SESSION)` record).
/// - `now_nanos`: the time now in nanoseconds since 1970, for the id.
///
/// # Returns
/// The new hidden record, or [`NewHostError::AlreadyAdded`] if that session already exists.
// TEST:dgrn_hosts::tests[a_silent_host_is_hidden_and_can_be_found_for_unhiding]
pub fn silent_host(
    kind: CoreKind,
    existing: &[DgrnHost],
    now_nanos: u128,
) -> Result<DgrnHost, NewHostError> {
    let mut host = match kind {
        CoreKind::HerdrCore => new_herdr_host(DEFAULT_SESSION, "", existing, now_nanos)?,
        CoreKind::DogrBackend => new_host(DEFAULT_SESSION, "", existing, now_nanos)?,
    };
    host.hide_host = true;
    Ok(host)
}

/// Whether removing `machine` removes the last remote machine managed by a hidden core.
///
/// # Parameters
/// - `host`: the owning core record.
/// - `machine`: the machine about to be removed.
/// - `world`: the owning core's live world.
///
/// # Returns
/// `true` when `host.hide_host` is set, `machine` belongs to `host`, is not its `Origin::Host` machine, and no other
/// non-`Host` machine exists in `world`.
// TEST:dgrn_hosts::tests[is_last_remote_matches_only_the_sole_remote_of_a_hidden_core]
pub fn is_last_remote(
    host: &DgrnHost,
    machine: &dogr_shell::ScopedMachineId,
    world: &dogr_shell::World,
) -> bool {
    if !host.hide_host || host_of(machine) != Some(host.id.as_str()) {
        return false;
    }
    let mut remotes = world
        .machines
        .iter()
        .filter(|m| m.origin != dogr_shell::Origin::Host);
    matches!((remotes.next(), remotes.next()), (Some(only), None) if &only.id == machine)
}

/// The cores a window shows, in the order of their cards.
///
/// # Parameters
/// - `fixed`: the core the run is tied to (`DOGR_SESSION`), if any.
/// - `saved`: the records of the person's list.
///
/// # Returns
/// The core the run is tied to first, then the saved records. A run that is tied to one core leaves the saved herdr-core
/// records out (they would reach the person's own sessions, which a test must never do) but keeps the dogr-backend ones.
// TEST:dgrn_hosts::tests[a_run_tied_to_one_core_leaves_the_herdr_core_records_alone]
pub fn listed(fixed: Option<&FixedCore>, saved: &[DgrnHost]) -> Vec<DgrnHost> {
    fixed
        .iter()
        .map(|fixed| fixed.host.clone())
        .chain(
            saved
                .iter()
                .filter(|host| fixed.is_none() || host.kind() == CoreKind::DogrBackend)
                .cloned(),
        )
        .collect()
}

/// The record that stands for the single herdr-core connection older versions of the window kept.
///
/// # Parameters
/// - `session`: the session that connection used (already cleaned).
///
/// # Returns
/// A herdr-core record with [`LEGACY_ID`], so that every key saved under the old connection is still the key of its machines.
// TEST:dgrn_hosts::tests[the_old_single_connection_becomes_a_record_that_keeps_its_keys]
pub fn legacy_host(session: &str) -> DgrnHost {
    DgrnHost {
        id: LEGACY_ID.to_owned(),
        name: String::new(),
        session: session.to_owned(),
        host_id: None,
        hide_host: false,
    }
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
            hide_host: false,
        }
    }

    /// A run tied to one core lists it first and leaves the saved herdr-core records out; a free run lists the records as
    /// they are.
    // TEST:dgrn_hosts::tests[a_run_tied_to_one_core_leaves_the_herdr_core_records_alone]
    #[test]
    fn a_run_tied_to_one_core_leaves_the_herdr_core_records_alone() {
        let herdr = legacy_host("default");
        let dogr = host("a1", "work");
        let saved = vec![herdr.clone(), dogr.clone()];
        // Not tied: everything saved, in order.
        let free = listed(None, &saved);
        assert_eq!(
            free.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            [LEGACY_ID, "a1"]
        );
        // Tied: the fixed core first, the person's herdr-core record gone, the dogr-backend one kept.
        let fixed = FixedCore {
            host: legacy_host("test-1"),
            scratch: None,
        };
        let tied = listed(Some(&fixed), &saved);
        assert_eq!(tied.len(), 2);
        assert_eq!(tied[0].session, "test-1");
        assert_eq!(tied[1].id, "a1");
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
        // The old single connection is a herdr-core record now: it has a record id, but it is not a dogr-backend.
        assert!(!is_dgrn(&core) && host_of(&core) == Some("local-core"));
        assert!(is_herdr_connection(&core.connection));
        let added = id(connection_of("hc-1f"));
        assert!(!is_dgrn(&added) && host_of(&added) == Some("hc-1f"));
        assert!(!is_dgrn(&rex) && host_of(&rex).is_none());
        assert!(!is_herdr_connection(&rex.connection) && !is_herdr_connection(&mine.connection));
        assert!(is_dgrn_connection(&connection_of("x")));
    }

    /// The id says which program a record is a session of, and the connection id follows from it.
    #[test]
    fn the_kind_of_a_core_is_told_by_its_id() {
        assert_eq!(kind_of_id("ab12"), CoreKind::DogrBackend);
        assert_eq!(kind_of_id("hc-ab12"), CoreKind::HerdrCore);
        assert_eq!(kind_of_id(LEGACY_ID), CoreKind::HerdrCore);
        assert_eq!(host("ab12", "default").kind(), CoreKind::DogrBackend);
        assert_eq!(host("hc-ab12", "default").kind(), CoreKind::HerdrCore);
        // A herdr-core is its own connection; a dogr-backend's is prefixed.
        assert_eq!(
            host("hc-ab12", "default").connection_id().as_str(),
            "hc-ab12"
        );
        assert_eq!(connection_of(LEGACY_ID).as_str(), "local-core");
        assert_eq!(host_of_connection_roundtrip("hc-ab12"), "hc-ab12");
        assert_eq!(host_of_connection_roundtrip("ab12"), "ab12");
    }

    /// `host_of(connection_of(id))` is the id again, for both kinds.
    fn host_of_connection_roundtrip(id: &str) -> String {
        let machine = ScopedMachineId::new(connection_of(id), MachineId::new("m"));
        host_of(&machine).expect("a core's machine").to_owned()
    }

    /// A herdr-core without a name keeps the computer's own name, and says its session unless it is the usual one.
    #[test]
    fn a_herdr_core_without_a_name_keeps_the_computers_name_and_tells_its_session() {
        let mut core = host("hc-1", "default");
        core.name = String::new();
        assert_eq!(core.title(Some("studio")), "studio");
        assert_eq!(core.title(None), "herdr-core");
        core.session = "work".to_owned();
        assert_eq!(core.title(Some("studio")), "studio (work)");
        assert_eq!(core.title(Some("")), "herdr-core (work)");
        // A name the person gave is shown as it is.
        core.name = "Mine".to_owned();
        assert_eq!(core.title(Some("studio")), "Mine");
    }

    /// Two sessions of herdr-core are two records; the same session twice is refused; a dogr-backend session of the same
    /// name is another record.
    #[test]
    fn a_new_herdr_core_is_a_record_of_its_own_kind() {
        let kept = [legacy_host("default")];
        let work = new_herdr_host("work", "", &kept, 5).expect("a new session");
        assert_eq!(work.kind(), CoreKind::HerdrCore);
        assert!(work.id.starts_with("hc-") && work.name.is_empty());
        assert_eq!(work.connection_id().as_str(), work.id);
        assert_eq!(
            new_herdr_host("", "", &kept, 5),
            Err(NewHostError::AlreadyAdded)
        );
        assert_eq!(
            new_herdr_host("a/b", "", &kept, 5),
            Err(NewHostError::Session(SessionError::BadCharacter))
        );
        // The same session of the other program is no clash.
        assert!(new_host("", "", &kept, 5).is_ok());
        let both = [kept[0].clone(), work.clone()];
        assert_ne!(new_herdr_id(&both, 5), work.id);
        let named = new_herdr_host("x", " Mine ", &both, 6).expect("new");
        assert_eq!(named.name, "Mine");
    }

    /// The old single connection keeps its id, so the keys saved under it stay the keys of its machines.
    #[test]
    fn the_old_single_connection_becomes_a_record_that_keeps_its_keys() {
        let old = legacy_host("work");
        assert_eq!(old.id, "local-core");
        assert_eq!(old.connection_id(), dogr_hc::link::connection_id());
        assert_eq!(
            (old.kind(), old.session.as_str()),
            (CoreKind::HerdrCore, "work")
        );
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

    /// Silent hosts start hidden on the default session, refuse duplicates, match `hidden_host`, and stay
    /// backward-compatible with older JSON that omits `hide_host`.
    #[test]
    fn a_silent_host_is_hidden_and_can_be_found_for_unhiding() {
        let dgrn = silent_host(CoreKind::DogrBackend, &[], 10).expect("new silent dgrn");
        assert!(dgrn.hide_host);
        assert_eq!(dgrn.session, DEFAULT_SESSION);
        assert_eq!(dgrn.kind(), CoreKind::DogrBackend);
        assert_eq!(dgrn.name, "dogr-backend");

        let hc = silent_host(CoreKind::HerdrCore, std::slice::from_ref(&dgrn), 11)
            .expect("new silent hc");
        assert!(hc.hide_host);
        assert_eq!(hc.session, DEFAULT_SESSION);
        assert_eq!(hc.kind(), CoreKind::HerdrCore);
        assert!(hc.name.is_empty());

        let both = [dgrn.clone(), hc.clone()];
        assert_eq!(
            silent_host(CoreKind::DogrBackend, &both, 12),
            Err(NewHostError::AlreadyAdded)
        );
        assert_eq!(
            hidden_host(CoreKind::DogrBackend, "", &both),
            Some(dgrn.id.clone())
        );
        assert_eq!(
            hidden_host(CoreKind::HerdrCore, "default", &both),
            Some(hc.id.clone())
        );
        assert_eq!(hidden_host(CoreKind::DogrBackend, "work", &both), None);
        assert_eq!(hidden_host(CoreKind::DogrBackend, "bad name", &both), None);
        assert_eq!(
            hidden_host(CoreKind::DogrBackend, "", &[host("1", "default")]),
            None
        );

        // Old JSON without `hide_host` parses as visible, and visible hosts omit the field when written.
        let legacy: DgrnHost =
            serde_json::from_str(r#"{"id":"1","name":"core","session":"default"}"#).unwrap();
        assert!(!legacy.hide_host);
        let written_visible = serde_json::to_string(&legacy).unwrap();
        assert!(!written_visible.contains("hide_host"));
        let written_hidden = serde_json::to_string(&dgrn).unwrap();
        assert!(written_hidden.contains(r#""hide_host":true"#));
        let roundtrip: DgrnHost = serde_json::from_str(&written_hidden).unwrap();
        assert!(roundtrip.hide_host);
    }

    /// Only the sole non-host machine of a hidden core triggers the last-remote removal prompt.
    #[test]
    fn is_last_remote_matches_only_the_sole_remote_of_a_hidden_core() {
        let mut hidden = host("a1", "default");
        hidden.hide_host = true;
        let visible = host("a1", "default");
        let mut own = crate::testing::machine("host", vec![]);
        own.id.connection = hidden.connection_id();
        own.origin = dogr_shell::Origin::Host;
        let mut r1 = crate::testing::machine("r1", vec![]);
        r1.id.connection = hidden.connection_id();
        r1.origin = dogr_shell::Origin::Proxied;
        let mut r2 = crate::testing::machine("r2", vec![]);
        r2.id.connection = hidden.connection_id();
        r2.origin = dogr_shell::Origin::Proxied;

        let one = crate::testing::world(vec![own.clone(), r1.clone()]);
        assert!(is_last_remote(&hidden, &r1.id, &one));
        assert!(!is_last_remote(&visible, &r1.id, &one));
        assert!(!is_last_remote(&hidden, &own.id, &one));

        let two = crate::testing::world(vec![own, r1.clone(), r2]);
        assert!(!is_last_remote(&hidden, &r1.id, &two));

        let mut other = r1.clone();
        other.id.connection = connection_of("other");
        assert!(!is_last_remote(&hidden, &other.id, &one));
    }
}
