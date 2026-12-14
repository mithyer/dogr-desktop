//! The Rex servers the person added, as plain data.
//!
//! herdr-core keeps its own list of machines and reaches them itself. A Rex server does not: it never proxies another
//! server, so the window must remember each Rex server it connects to and connect to it by itself (library question
//! Q2). This module is that memory's data and rules: what a record holds, which endpoints are accepted, and how a new
//! record gets its id. It has no window code, and nothing here starts a connection or a server (the start of a missing
//! Rex server of this computer is in `crate::rex_probe` and is asked for by `crate::rex_link`). The records are saved in
//! `workspace.json`, format 3 (`crate::store`).
//!
//! A record's `id` is made once, when the server is added, and never changes. The id of the connection (and so the key
//! of the server's machine, `crate::identity`) is built from it, not from the address, so the person can correct an
//! address later without every name, colour and choice saved under the machine's key being lost.
// TEST:rex_hosts::tests (this file), store::tests[the_first_rex_host_makes_format_3_and_keeps_the_format_2_file_once]
use dogr_shell::ConnectionId;
use dogr_shell::rex::percent_decode;
use dogr_shell::ssh::SshTarget;
use serde::{Deserialize, Serialize};

/// The longest name kept for a server, in characters (the same limit as the person's own names, `store::ALIAS_LIMIT`).
pub const NAME_LIMIT: usize = 120;

/// The longest socket path accepted, in bytes. A Unix socket path is limited to 104 bytes on macOS and 108 on Linux,
/// end mark included; this is the library's own limit for the sockets it makes (`rex::tunnel`), kept the same so a
/// path that works for a tunnel works here.
pub const SOCKET_PATH_LIMIT: usize = 100;

/// Where a Rex server is reached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Endpoint {
    /// A server on this computer, by the path of its Unix socket.
    Local {
        /// The absolute path of the server's socket.
        socket: String,
    },
    /// A server on another computer, reached through one forward of the system `ssh` (the library asks that computer
    /// where its server listens).
    Ssh {
        /// Where to log in, as `ssh` takes it: `host`, `user@host` or `user@host:port`.
        target: String,
    },
}

/// Which kind of endpoint a person is describing, before the text of it is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointKind {
    /// A server on this computer.
    Local,
    /// A server on another computer, over `ssh`.
    Ssh,
}

/// Whether a Rex server of this kind can be reached from a system.
///
/// A server on another computer is reached through an `ssh` forward, which every system can open (the library ends it in
/// a socket where there are Unix sockets and in a port of `127.0.0.1` elsewhere). A server on this computer listens on a
/// Unix socket, which only a Unix system can dial.
///
/// # Parameters
/// - `kind`: where the server is.
/// - `local_supported`: whether this system can dial a Unix socket (`rex_probe::SUPPORTED`).
///
/// # Returns
/// `true` when the server can be kept and connected on this system.
// TEST:rex_hosts::tests[a_local_server_needs_a_system_with_unix_sockets, the_first_choice_is_one_that_works]
pub const fn usable(kind: EndpointKind, local_supported: bool) -> bool {
    matches!(kind, EndpointKind::Ssh) || local_supported
}

/// The kind the add page offers first: the usual "this computer", or "another computer" where the first cannot work, so
/// that the person does not start on a dead end.
///
/// # Parameters
/// - `local_supported`: whether this system can dial a Unix socket (`rex_probe::SUPPORTED`).
///
/// # Returns
/// The kind to choose at the start.
// TEST:rex_hosts::tests[the_first_choice_is_one_that_works]
pub const fn first_kind(local_supported: bool) -> EndpointKind {
    if local_supported {
        EndpointKind::Local
    } else {
        EndpointKind::Ssh
    }
}

/// Why a text is not an endpoint. The window turns each into a text of its own language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointError {
    /// Nothing was typed.
    Empty,
    /// A socket path that is not absolute.
    NotAbsolute,
    /// A socket path with a control character in it.
    ControlCharacter,
    /// A `unix://` text with a percent escape that is cut short or is not a character (`%2`, `%zz`).
    BadEscape,
    /// A socket path longer than [`SOCKET_PATH_LIMIT`] bytes.
    TooLong,
    /// An `ssh` target the library does not accept (no host, a bad port, or characters `ssh` could take for an option).
    BadTarget,
}

/// The start of the connection id of every Rex server (the rest is the record's id). The window tells a Rex machine from
/// one of the herdr-core by it, because a machine's own fields cannot say so.
pub const CONNECTION_PREFIX: &str = "rex-";

/// Whether a machine was read from a Rex server of the list.
///
/// # Parameters
/// - `id`: the machine's scoped id.
///
/// # Returns
/// `true` when its connection is one of a Rex server ([`RexHost::connection_id`]).
// TEST:rex_hosts::tests[a_machine_is_told_by_its_connection]
pub fn is_rex(id: &dogr_shell::ScopedMachineId) -> bool {
    id.connection.as_str().starts_with(CONNECTION_PREFIX)
}

/// The id of the record a Rex machine was read from.
///
/// # Parameters
/// - `id`: the machine's scoped id.
///
/// # Returns
/// The record's id ([`RexHost::id`]), or `None` for a machine that is not a Rex server's.
// TEST:rex_hosts::tests[a_machine_is_told_by_its_connection]
pub fn host_of(id: &dogr_shell::ScopedMachineId) -> Option<&str> {
    id.connection.as_str().strip_prefix(CONNECTION_PREFIX)
}

/// What a connection found out about a server's identity, compared with what the record kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// The record had no identity yet and now has this one.
    First,
    /// The server is the one the record kept.
    Same,
    /// Another server answers at this address than the one the record kept.
    Other,
}

/// One Rex server of the person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RexHost {
    /// Made when the server was added; never changes. See the module text.
    pub id: String,
    /// The name shown for the server's machine until the person gives it a name of their own.
    pub name: String,
    /// How to reach it.
    pub endpoint: Endpoint,
    /// The server's own identity (`host_id`), learned at the first connection. A later connection that finds another
    /// one at the same address is a different server, and the window says so instead of showing it as the old one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
}

impl RexHost {
    /// The id the library gives the connection of this server, which is part of the key of its machine.
    ///
    /// # Returns
    /// `rex-<id>`: not equal to the id of the herdr-core connection, and the same for as long as the record lives.
    // TEST:rex_hosts::tests[the_connection_id_follows_the_record_and_not_the_address]
    pub fn connection_id(&self) -> ConnectionId {
        connection_of(&self.id)
    }
}

/// The connection id of a server, from the id of its record (what `RexHost::connection_id` says, for a caller that only
/// holds the id).
///
/// # Parameters
/// - `host`: the record's id ([`RexHost::id`]).
///
/// # Returns
/// `rex-<host>`; [`host_of`] is its inverse.
// TEST:rex_hosts::tests[the_connection_id_follows_the_record_and_not_the_address]
pub fn connection_of(host: &str) -> ConnectionId {
    ConnectionId::new(format!("{CONNECTION_PREFIX}{host}"))
}

/// Gives the socket path to dial for a saved local record, repairing one that an earlier build saved percent-encoded.
///
/// A build of 2026-12-11 saved the endpoint exactly as `rex server status` printed it, `Application%20Support` for
/// `Application Support`, so every such record failed with "entity not found". The repair needs no change of the saved
/// file: when the saved path is not there, but the decoded one is (or, with the server stopped, its folder is), the
/// decoded one is dialled. Anything else is returned as saved.
///
/// # Parameters
/// - `saved`: the path in the record.
///
/// # Returns
/// The path to dial.
// TEST:rex_hosts::tests[a_saved_encoded_socket_is_repaired]
pub fn socket_to_dial(saved: &str) -> String {
    socket_to_dial_with(saved, |path| std::path::Path::new(path).exists())
}

/// [`socket_to_dial`] with the look at the disk given, so that a test needs no files.
///
/// # Parameters
/// - `saved`: the path in the record.
/// - `exists`: whether a path exists on this computer.
///
/// # Returns
/// The path to dial.
fn socket_to_dial_with(saved: &str, exists: impl Fn(&str) -> bool) -> String {
    // No `%` means nothing was encoded; a path that exists is the right one whatever it looks like.
    if !saved.contains('%') || exists(saved) {
        return saved.to_owned();
    }
    let Some(decoded) = percent_decode(saved) else {
        return saved.to_owned();
    };
    // The socket file is gone while the server is stopped, but its folder stays, which is enough to know the
    // decoded path is the real one.
    let folder_exists = std::path::Path::new(&decoded)
        .parent()
        .and_then(std::path::Path::to_str)
        .is_some_and(&exists);
    if exists(&decoded) || folder_exists {
        decoded
    } else {
        saved.to_owned()
    }
}

/// Checks the text a person typed for an endpoint.
///
/// # Parameters
/// - `kind`: which kind of endpoint it is meant to be.
/// - `text`: what was typed; blanks around it are ignored.
///
/// # Returns
/// The endpoint (with the text trimmed), or what is wrong with it.
// TEST:rex_hosts::tests[a_local_endpoint_is_an_absolute_short_path, an_ssh_endpoint_is_one_the_library_accepts]
pub fn parse_endpoint(kind: EndpointKind, text: &str) -> Result<Endpoint, EndpointError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(EndpointError::Empty);
    }
    match kind {
        EndpointKind::Local => {
            // `rex server status` prints the socket as `unix:///path`; taking that form saves the person a cut and paste.
            // That form is a URL, so a space arrives as `%20` and is decoded; a plain path is taken as typed (a `%` in it
            // is a real character). Keeping the escape would save a path that does not exist and the connection would
            // fail with "entity not found" (seen 2026-12-11 on macOS, `Application%20Support`).
            let decoded;
            let text = match text.strip_prefix("unix://") {
                Some(url_path) => {
                    decoded = percent_decode(url_path).ok_or(EndpointError::BadEscape)?;
                    decoded.as_str()
                }
                None => text,
            };
            if text.chars().any(char::is_control) {
                return Err(EndpointError::ControlCharacter);
            }
            if !std::path::Path::new(text).is_absolute() {
                return Err(EndpointError::NotAbsolute);
            }
            if text.len() > SOCKET_PATH_LIMIT {
                return Err(EndpointError::TooLong);
            }
            Ok(Endpoint::Local {
                socket: text.to_owned(),
            })
        }
        // The library's own parser decides: what it refuses (a host that starts with `-`, a bad port) is exactly what
        // `ssh` could misread, so the app does not keep a second, looser rule.
        EndpointKind::Ssh => SshTarget::parse(text)
            .map(|_| Endpoint::Ssh {
                target: text.to_owned(),
            })
            .map_err(|_| EndpointError::BadTarget),
    }
}

/// The name a new server gets when the person gave none.
///
/// # Parameters
/// - `endpoint`: where it is reached.
///
/// # Returns
/// The host of an `ssh` target (without the user and the port), or `Rex` for a server on this computer.
// TEST:rex_hosts::tests[a_server_without_a_name_is_named_after_its_host]
pub fn default_name(endpoint: &Endpoint) -> String {
    match endpoint {
        Endpoint::Local { .. } => "Rex".to_owned(),
        Endpoint::Ssh { target } => SshTarget::parse(target)
            .map(|parsed| parsed.destination())
            .ok()
            .and_then(|destination| {
                // `destination()` is `user@host` or `host`; the name is the host.
                destination
                    .rsplit_once('@')
                    .map_or(Some(destination.clone()), |(_, host)| Some(host.to_owned()))
            })
            .filter(|host| !host.is_empty())
            .unwrap_or_else(|| "Rex".to_owned()),
    }
}

/// Keeps a name: trimmed and cut to [`NAME_LIMIT`] characters.
///
/// # Parameters
/// - `text`: what the person typed.
///
/// # Returns
/// The name, or `None` when nothing is left.
// TEST:rex_hosts::tests[a_name_is_trimmed_and_cut]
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
// TEST:rex_hosts::tests[a_new_id_is_never_one_that_exists]
pub fn new_id(existing: &[RexHost], now_nanos: u128) -> String {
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
    /// The endpoint text is not one (see [`parse_endpoint`]).
    Endpoint(EndpointError),
    /// A record with the same endpoint is kept already.
    AlreadyAdded,
}

/// Makes the record of a server the person is adding.
///
/// # Parameters
/// - `kind`: which kind of endpoint the person chose.
/// - `endpoint_text`: what was typed for the endpoint.
/// - `name_text`: what was typed for the name; empty means "name it after its host".
/// - `existing`: the records that are kept (the new record is not one of them, and is not a second one of the same
///   endpoint).
/// - `now_nanos`: the time now in nanoseconds since 1970, for the id ([`new_id`]).
///
/// # Returns
/// The new record (no `host_id` yet: the first connection learns it), or why there is none.
// TEST:rex_hosts::tests[a_new_host_is_named_and_checked_against_the_list]
pub fn new_host(
    kind: EndpointKind,
    endpoint_text: &str,
    name_text: &str,
    existing: &[RexHost],
    now_nanos: u128,
) -> Result<RexHost, NewHostError> {
    let endpoint = parse_endpoint(kind, endpoint_text).map_err(NewHostError::Endpoint)?;
    // The same endpoint twice would open two connections to one server and show its terminals twice.
    if existing.iter().any(|host| host.endpoint == endpoint) {
        return Err(NewHostError::AlreadyAdded);
    }
    let name = clean_name(name_text).unwrap_or_else(|| default_name(&endpoint));
    Ok(RexHost {
        id: new_id(existing, now_nanos),
        name,
        endpoint,
        host_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_host_is_named_and_checked_against_the_list() {
        let kept = RexHost {
            id: "1".to_owned(),
            name: "box".to_owned(),
            endpoint: Endpoint::Ssh {
                target: "me@box".to_owned(),
            },
            host_id: Some("h".to_owned()),
        };
        // No name typed: the host of the target names it; the id is new and the identity is not known yet.
        let made = new_host(
            EndpointKind::Ssh,
            " me@lab:2222 ",
            "  ",
            std::slice::from_ref(&kept),
            1,
        )
        .unwrap();
        assert_eq!(made.name, "lab");
        assert_eq!(made.id, "2");
        assert_eq!(made.host_id, None);
        // A typed name wins. The socket path is absolute on this system (`/tmp/...` has no drive on Windows).
        let socket = if cfg!(windows) {
            r"C:\tmp\rex.sock"
        } else {
            "/tmp/rex.sock"
        };
        let made = new_host(EndpointKind::Local, socket, " Mine ", &[], 255).unwrap();
        assert_eq!((made.name.as_str(), made.id.as_str()), ("Mine", "ff"));
        // The same endpoint is not added twice, however it was typed.
        assert_eq!(
            new_host(
                EndpointKind::Ssh,
                "me@box",
                "",
                std::slice::from_ref(&kept),
                9
            ),
            Err(NewHostError::AlreadyAdded)
        );
        // A text that is not an endpoint says why.
        assert_eq!(
            new_host(EndpointKind::Local, "rex.sock", "", &[kept], 9),
            Err(NewHostError::Endpoint(EndpointError::NotAbsolute))
        );
    }

    #[test]
    fn a_local_server_needs_a_system_with_unix_sockets() {
        // Another computer is reached through ssh, which every system has.
        assert!(usable(EndpointKind::Ssh, true));
        assert!(usable(EndpointKind::Ssh, false));
        assert!(usable(EndpointKind::Local, true));
        // Windows: no Unix socket to dial, so this computer's server cannot be kept.
        assert!(!usable(EndpointKind::Local, false));
    }

    #[test]
    fn the_first_choice_is_one_that_works() {
        assert_eq!(first_kind(true), EndpointKind::Local);
        assert_eq!(first_kind(false), EndpointKind::Ssh);
        for local_supported in [true, false] {
            assert!(usable(first_kind(local_supported), local_supported));
        }
    }

    fn host(id: &str, endpoint: Endpoint) -> RexHost {
        RexHost {
            id: id.to_owned(),
            name: "box".to_owned(),
            endpoint,
            host_id: None,
        }
    }

    // A Rex server's local endpoint is a Unix socket and its `unix://` form carries a POSIX path, so the paths here are
    // Unix ones; Windows has no such endpoint (`rex_probe::SUPPORTED` is `cfg!(unix)`), and `/tmp/...` is not an absolute
    // path there (the Windows test run of 2026-12-11 failed on it).
    #[cfg(unix)]
    #[test]
    fn a_local_endpoint_is_an_absolute_short_path() {
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "  /tmp/rex.sock \n"),
            Ok(Endpoint::Local {
                socket: "/tmp/rex.sock".to_owned()
            })
        );
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "  "),
            Err(EndpointError::Empty)
        );
        // The `unix://` form that `rex server status` prints gives the same path.
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "unix:///tmp/rex.sock"),
            Ok(Endpoint::Local {
                socket: "/tmp/rex.sock".to_owned()
            })
        );
        // The same form with a space in it is encoded; the saved path is the plain one.
        assert_eq!(
            parse_endpoint(
                EndpointKind::Local,
                "unix:///Users/a/Library/Application%20Support/rex/server.sock"
            ),
            Ok(Endpoint::Local {
                socket: "/Users/a/Library/Application Support/rex/server.sock".to_owned()
            })
        );
        // A plain path is not decoded: a `%` typed there is a real character.
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "/tmp/a%20b.sock"),
            Ok(Endpoint::Local {
                socket: "/tmp/a%20b.sock".to_owned()
            })
        );
        // A broken escape, and an escape that makes a control character, are refused instead of guessed at.
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "unix:///tmp/a%2/s.sock"),
            Err(EndpointError::BadEscape)
        );
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "unix:///tmp/a%0Ab.sock"),
            Err(EndpointError::ControlCharacter)
        );
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "rex.sock"),
            Err(EndpointError::NotAbsolute)
        );
        assert_eq!(
            parse_endpoint(EndpointKind::Local, "/tmp/a\u{0}b"),
            Err(EndpointError::ControlCharacter)
        );
        let long = format!("/{}", "a".repeat(SOCKET_PATH_LIMIT));
        assert_eq!(
            parse_endpoint(EndpointKind::Local, &long),
            Err(EndpointError::TooLong)
        );
        // The limit itself is allowed.
        let edge = format!("/{}", "a".repeat(SOCKET_PATH_LIMIT - 1));
        assert!(parse_endpoint(EndpointKind::Local, &edge).is_ok());
    }

    #[test]
    fn a_saved_encoded_socket_is_repaired() {
        let encoded = "/Users/a/Library/Application%20Support/rex/server.sock";
        let plain = "/Users/a/Library/Application Support/rex/server.sock";
        // A disk that holds exactly the given paths.
        let on_disk = |paths: &[&str]| {
            let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
            move |p: &str| paths.iter().any(|kept| kept == p)
        };
        // The server runs: the socket file is there under the decoded name.
        assert_eq!(socket_to_dial_with(encoded, on_disk(&[plain])), plain);
        // The server is stopped: only its folder is there, which is still enough.
        assert_eq!(
            socket_to_dial_with(
                encoded,
                on_disk(&["/Users/a/Library/Application Support/rex"])
            ),
            plain
        );
        // A path that exists as saved is never touched, even with a `%` in it.
        assert_eq!(socket_to_dial_with(encoded, on_disk(&[encoded])), encoded);
        // Neither exists: nothing to repair, the record is dialled as saved (and reports its own failure).
        assert_eq!(socket_to_dial_with(encoded, on_disk(&[])), encoded);
        // No `%`, or an escape that does not decode: as saved, without a look at the disk being needed.
        assert_eq!(socket_to_dial_with(plain, on_disk(&[])), plain);
        assert_eq!(
            socket_to_dial_with("/a%zz/s.sock", on_disk(&["/a%zz"])),
            "/a%zz/s.sock"
        );
    }

    #[test]
    fn an_ssh_endpoint_is_one_the_library_accepts() {
        for good in ["box", "me@box", "me@box:2222"] {
            assert_eq!(
                parse_endpoint(EndpointKind::Ssh, good),
                Ok(Endpoint::Ssh {
                    target: good.to_owned()
                }),
                "{good}"
            );
        }
        assert_eq!(
            parse_endpoint(EndpointKind::Ssh, ""),
            Err(EndpointError::Empty)
        );
        // A target that starts with a dash would be read by `ssh` as an option.
        for bad in ["-oProxyCommand=x", "me@", "box:notaport", "box:0"] {
            assert_eq!(
                parse_endpoint(EndpointKind::Ssh, bad),
                Err(EndpointError::BadTarget),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_server_without_a_name_is_named_after_its_host() {
        let ssh = |target: &str| Endpoint::Ssh {
            target: target.to_owned(),
        };
        assert_eq!(default_name(&ssh("me@box:2222")), "box");
        assert_eq!(default_name(&ssh("box")), "box");
        assert_eq!(
            default_name(&Endpoint::Local {
                socket: "/tmp/r.sock".to_owned()
            }),
            "Rex"
        );
    }

    #[test]
    fn a_name_is_trimmed_and_cut() {
        assert_eq!(clean_name("  Studio \n").as_deref(), Some("Studio"));
        assert_eq!(clean_name("   "), None);
        let long = "x".repeat(NAME_LIMIT + 30);
        assert_eq!(clean_name(&long).unwrap().chars().count(), NAME_LIMIT);
    }

    #[test]
    fn a_new_id_is_never_one_that_exists() {
        let local = Endpoint::Local {
            socket: "/tmp/r.sock".to_owned(),
        };
        let first = new_id(&[], 0x1000);
        assert_eq!(first, "1000");
        // The same clock reading twice (a fast double click) still gives two different ids.
        let kept = vec![host(&first, local.clone()), host("1001", local)];
        assert_eq!(new_id(&kept, 0x1000), "1002");
    }

    #[test]
    fn the_connection_id_follows_the_record_and_not_the_address() {
        let mut one = host(
            "abc",
            Endpoint::Ssh {
                target: "box".to_owned(),
            },
        );
        let before = one.connection_id();
        one.endpoint = Endpoint::Ssh {
            target: "other-name".to_owned(),
        };
        one.name = "renamed".to_owned();
        assert_eq!(one.connection_id(), before, "the key must survive an edit");
        assert_eq!(before.as_str(), "rex-abc");
        assert_ne!(before.as_str(), dogr_hc::link::CONNECTION);
        // The id of a connection and the id of its record name each other.
        assert_eq!(connection_of("abc"), before);
    }

    #[test]
    fn a_machine_is_told_by_its_connection() {
        use dogr_shell::{MachineId, ScopedMachineId};
        let one = host(
            "abc",
            Endpoint::Local {
                socket: "/tmp/rex.sock".to_owned(),
            },
        );
        let rex = ScopedMachineId::new(one.connection_id(), MachineId::new("h"));
        let core = ScopedMachineId::new(dogr_hc::link::connection_id(), MachineId::new("h"));
        assert!(is_rex(&rex));
        assert!(!is_rex(&core));
        assert_eq!(host_of(&rex), Some("abc"));
        assert_eq!(host_of(&core), None);
    }

    #[test]
    fn a_record_is_written_and_read_in_the_shape_the_file_documents() {
        let record = RexHost {
            id: "abc".to_owned(),
            name: "Studio".to_owned(),
            endpoint: Endpoint::Ssh {
                target: "me@box".to_owned(),
            },
            host_id: Some("host-1".to_owned()),
        };
        let text = serde_json::to_string(&record).unwrap();
        assert_eq!(
            text,
            r#"{"id":"abc","name":"Studio","endpoint":{"kind":"ssh","target":"me@box"},"host_id":"host-1"}"#
        );
        assert_eq!(serde_json::from_str::<RexHost>(&text).unwrap(), record);
        // A record that never connected has no `host_id` in the file, and reads back without one.
        let fresh = RexHost {
            host_id: None,
            ..record
        };
        let text = serde_json::to_string(&fresh).unwrap();
        assert!(!text.contains("host_id"));
        assert_eq!(serde_json::from_str::<RexHost>(&text).unwrap(), fresh);
    }
}
