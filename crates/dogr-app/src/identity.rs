//! The text keys under which the saved file and the memories of the window name a machine and a pane.
//!
//! The library names a machine by a [`ScopedMachineId`] (the connection it was seen through and the machine's own id) and a pane by a
//! [`PaneId`] (its machine and the core's own text for it, which is the terminal address `t7` or `box/t7`). The saved file
//! (`workspace.json`) is a set of maps from text to data, so the typed ids are written as text, once, here:
//!
//! ```text
//! machine key   <connection>|<machine>                    local-core|3f2a...
//! pane key      <machine key>|<native id>                 local-core|3f2a...|box/t7
//! legacy        unresolved:<name>                         unresolved:box        ("unresolved:" is this computer)
//! legacy pane   unresolved:<name>|<address>               unresolved:box|box/t7
//! ```
//!
//! Every part is escaped ([`escape`]) so that `|` and `:` only ever separate: a key can be taken apart without guessing, a
//! pane key starts with the key of its machine followed by `|`, and a legacy key can never equal a resolved one.
//!
//! A legacy key is what an old file's name or address becomes while it is not known which machine of the core it belonged to
//! (the core may be away, the machine renamed or removed). It is kept, not guessed, and replaced when the machine shows up
//! ([`crate::store::Store::resolve_legacy`]).
// TEST:identity::tests (this file), store::legacy::tests (crates/dogr-app/src/store/legacy.rs)
use dogr_shell::{ConnectionId, MachineId, PaneId, ScopedMachineId};

// The connection id of the window's one herdr-core connection is part of every machine key, so it never changes; it lives
// beside the code that opens the connection.
pub use dogr_hc::link::{CONNECTION, connection_id};

/// The start of a key that is not resolved yet.
const LEGACY_PREFIX: &str = "unresolved:";

/// Escapes a part of a key: `%`, `|` and `:` become `%25`, `%7C` and `%3A`, so the parts of a key can be told apart.
///
/// # Parameters
/// - `part`: a connection id, a machine id, a native id or an old machine name.
///
/// # Returns
/// The part with the three characters written as `%` and their code.
// TEST:identity::tests[parts_are_escaped_and_restored]
pub fn escape(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    for c in part.chars() {
        match c {
            '%' => out.push_str("%25"),
            '|' => out.push_str("%7C"),
            ':' => out.push_str("%3A"),
            other => out.push(other),
        }
    }
    out
}

/// Undoes [`escape`].
///
/// # Parameters
/// - `part`: an escaped part.
///
/// # Returns
/// The original text. A `%` that does not start one of the three codes stays as it is.
pub fn unescape(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    let mut rest = part;
    // One pass from the left, so that the text a code produced is never read as the start of another code.
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let (text, used) = match tail.get(..3) {
            Some("%25") => ("%", 3),
            Some("%7C") => ("|", 3),
            Some("%3A") => (":", 3),
            _ => ("%", 1),
        };
        out.push_str(text);
        rest = &tail[used..];
    }
    out.push_str(rest);
    out
}

/// The key of a machine.
///
/// # Parameters
/// - `id`: the machine's id.
///
/// # Returns
/// `<connection>|<machine>`, each part escaped.
// TEST:identity::tests[a_machine_key_holds_the_connection_and_the_machine]
pub fn machine_key(id: &ScopedMachineId) -> String {
    format!(
        "{}|{}",
        escape(id.connection.as_str()),
        escape(id.machine.as_str())
    )
}

/// The key of a pane.
///
/// # Parameters
/// - `id`: the pane's id.
///
/// # Returns
/// The key of its machine, `|`, and the escaped native id.
// TEST:identity::tests[a_pane_key_starts_with_the_key_of_its_machine]
pub fn pane_key(id: &PaneId) -> String {
    pane_key_in(&machine_key(&id.0.machine), &id.0.native)
}

/// The key of a pane from the key of its machine and its native id.
///
/// # Parameters
/// - `machine`: a machine key, resolved or legacy.
/// - `native`: the terminal address the core gave (`t7`, `box/t7`).
pub fn pane_key_in(machine: &str, native: &str) -> String {
    format!("{machine}|{}", escape(native))
}

/// Whether a pane key belongs to a machine key.
///
/// # Parameters
/// - `pane`: a pane key.
/// - `machine`: a machine key.
///
/// # Returns
/// `true` when the pane key is the machine key followed by `|` and the native part. The test is exact because the parts
/// never hold a bare `|`.
// TEST:identity::tests[a_pane_key_starts_with_the_key_of_its_machine]
pub fn belongs_to(pane: &str, machine: &str) -> bool {
    pane.strip_prefix(machine)
        .is_some_and(|rest| rest.starts_with('|'))
}

/// The core's own address of a pane (`t7`, `box/t7`) out of its pane key.
///
/// # Parameters
/// - `pane`: a pane key.
/// - `machine`: the key of the machine the pane should belong to.
///
/// # Returns
/// The unescaped native address, or `None` when the pane key does not belong to the machine (see [`belongs_to`]).
// TEST:identity::tests[the_native_address_comes_out_of_a_pane_key]
pub fn native_of(pane: &str, machine: &str) -> Option<String> {
    let rest = pane.strip_prefix(machine)?.strip_prefix('|')?;
    // A native part never holds a bare `|` (it is escaped), so a rest with one is no pane of this machine.
    (!rest.contains('|')).then(|| unescape(rest))
}

/// The key a machine of an old file gets before it is known which machine of the core it was.
///
/// # Parameters
/// - `name`: the old key: the machine's name, or the empty text for this computer.
// TEST:identity::tests[a_legacy_key_is_marked_and_cannot_equal_a_resolved_one]
pub fn legacy_machine_key(name: &str) -> String {
    format!("{LEGACY_PREFIX}{}", escape(name))
}

/// The key a pane of an old file gets: the legacy key of its machine and the address.
///
/// The machine of an old pane is told by its address: the text before the first `/` (`box/t7`), or this computer when
/// there is none (`t7`).
///
/// # Parameters
/// - `address`: the old key of the pane: its terminal address.
// TEST:identity::tests[a_legacy_pane_key_names_the_machine_by_the_address]
pub fn legacy_pane_key(address: &str) -> String {
    let name = address.split_once('/').map_or("", |(name, _)| name);
    pane_key_in(&legacy_machine_key(name), address)
}

/// Whether a key is a legacy key of a machine or of a pane.
///
/// # Parameters
/// - `key`: a machine key or a pane key.
pub fn is_legacy(key: &str) -> bool {
    key.starts_with(LEGACY_PREFIX)
}

/// The old machine name of a legacy machine key.
///
/// # Parameters
/// - `key`: a machine key.
///
/// # Returns
/// The name (empty for this computer), or `None` when the key is not a legacy machine key.
// TEST:identity::tests[a_legacy_key_is_marked_and_cannot_equal_a_resolved_one]
pub fn legacy_name(key: &str) -> Option<String> {
    let rest = key.strip_prefix(LEGACY_PREFIX)?;
    // A pane key has a `|` and more; a machine key does not.
    (!rest.contains('|')).then(|| unescape(rest))
}

/// The key of a machine without the connection: what is left to show a person when only the key is known.
///
/// # Parameters
/// - `key`: a resolved machine key.
///
/// # Returns
/// The machine part, unescaped; `None` for a legacy key or text that is not a machine key.
pub fn machine_part(key: &str) -> Option<String> {
    if is_legacy(key) {
        return None;
    }
    let (_, machine) = key.split_once('|')?;
    (!machine.contains('|')).then(|| unescape(machine))
}

/// Rebuilds the typed id of a resolved machine key.
///
/// # Parameters
/// - `key`: a machine key made by [`machine_key`].
///
/// # Returns
/// The id, or `None` for a legacy key or text that is not a machine key.
// TEST:identity::tests[a_machine_key_holds_the_connection_and_the_machine]
pub fn parse_machine_key(key: &str) -> Option<ScopedMachineId> {
    if is_legacy(key) {
        return None;
    }
    let (connection, machine) = key.split_once('|')?;
    if machine.contains('|') {
        return None;
    }
    Some(ScopedMachineId::new(
        ConnectionId::new(unescape(connection)),
        MachineId::new(unescape(machine)),
    ))
}

/// Takes the escaped form of `part` off the start of `key`, without building the escaped text.
///
/// # Parameters
/// - `key`: the text to read from.
/// - `part`: an unescaped connection id, machine id or native id.
///
/// # Returns
/// What follows the escaped `part`, or `None` when `key` does not start with it.
fn eat<'a>(key: &'a str, part: &str) -> Option<&'a str> {
    let mut rest = key;
    for c in part.chars() {
        rest = match c {
            '%' => rest.strip_prefix("%25")?,
            '|' => rest.strip_prefix("%7C")?,
            ':' => rest.strip_prefix("%3A")?,
            other => rest.strip_prefix(other)?,
        };
    }
    Some(rest)
}

/// Whether a machine key names this machine. The same answer as `machine_key(id) == key`, without building the text: the
/// window asks this for every pane of every redraw.
///
/// # Parameters
/// - `id`: a machine's id.
/// - `key`: a machine key.
// TEST:identity::tests[the_non_allocating_tests_agree_with_the_keys]
pub fn machine_is(id: &ScopedMachineId, key: &str) -> bool {
    eat(key, id.connection.as_str())
        .and_then(|rest| rest.strip_prefix('|'))
        .and_then(|rest| eat(rest, id.machine.as_str()))
        == Some("")
}

/// Whether a pane key names this pane. The same answer as `pane_key(id) == key`, without building the text.
///
/// # Parameters
/// - `id`: a pane's id.
/// - `key`: a pane key.
// TEST:identity::tests[the_non_allocating_tests_agree_with_the_keys]
pub fn pane_is(id: &PaneId, key: &str) -> bool {
    eat(key, id.0.machine.connection.as_str())
        .and_then(|rest| rest.strip_prefix('|'))
        .and_then(|rest| eat(rest, id.0.machine.machine.as_str()))
        .and_then(|rest| rest.strip_prefix('|'))
        .and_then(|rest| eat(rest, &id.0.native))
        == Some("")
}

/// Rebuilds the typed id of a resolved pane key.
///
/// # Parameters
/// - `key`: a pane key made by [`pane_key`].
///
/// # Returns
/// The id, or `None` for a legacy key or text that is not a pane key.
// TEST:identity::tests[a_pane_key_comes_back_as_its_id]
pub fn parse_pane_key(key: &str) -> Option<PaneId> {
    if is_legacy(key) {
        return None;
    }
    let mut parts = key.split('|');
    let (connection, machine, native) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    Some(PaneId::new(
        ScopedMachineId::new(
            ConnectionId::new(unescape(connection)),
            MachineId::new(unescape(machine)),
        ),
        unescape(native),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dogr_shell::ObjectId;

    #[test]
    fn the_non_allocating_tests_agree_with_the_keys() {
        let ids = ["3f2a", "a|b:c", "100%", "%7C", ""].map(machine);
        for first in &ids {
            for second in &ids {
                assert_eq!(
                    machine_is(first, &machine_key(second)),
                    first == second,
                    "{first:?} {second:?}"
                );
            }
            for native in ["t7", "box/t7", "x|y", "%", ""] {
                let pane = PaneId::new(first.clone(), native);
                assert!(pane_is(&pane, &pane_key(&pane)));
                // A longer or shorter key of the same machine is another pane.
                assert!(!pane_is(&pane, &format!("{}x", pane_key(&pane))));
                assert!(!pane_is(&pane, &machine_key(first)));
                assert!(!machine_is(first, &pane_key(&pane)));
            }
        }
        assert!(!machine_is(&machine("3f2a"), "unresolved:3f2a"));
    }

    #[test]
    fn a_pane_key_comes_back_as_its_id() {
        for native in ["t7", "box/t7", "x|y:z%", ""] {
            let pane = PaneId::new(machine("a|b"), native);
            assert_eq!(parse_pane_key(&pane_key(&pane)), Some(pane));
        }
        // A machine key, a legacy key and text without the separators are not pane keys.
        assert_eq!(parse_pane_key("local-core|3f2a"), None);
        assert_eq!(parse_pane_key(&legacy_pane_key("box/t7")), None);
        assert_eq!(parse_pane_key("t7"), None);
        assert_eq!(parse_pane_key("a|b|c|d"), None);
    }

    /// A machine id of the window's connection.
    fn machine(id: &str) -> ScopedMachineId {
        ScopedMachineId::new(connection_id(), MachineId::new(id))
    }

    #[test]
    fn parts_are_escaped_and_restored() {
        for text in [
            "",
            "plain",
            "a|b",
            "a:b",
            "100%",
            "%7C",
            "x%3Ay|z:%",
            "%%7C",
            "%25",
            "%|",
        ] {
            assert_eq!(unescape(&escape(text)), text, "{text:?}");
            assert!(!escape(text).contains('|') && !escape(text).contains(':'));
        }
        assert_eq!(escape("a|b:c%"), "a%7Cb%3Ac%25");
    }

    #[test]
    fn a_machine_key_holds_the_connection_and_the_machine() {
        let id = machine("3f2a");
        assert_eq!(machine_key(&id), "local-core|3f2a");
        assert_eq!(parse_machine_key("local-core|3f2a"), Some(id));
        // A name with the separators in it still comes back whole.
        let odd = machine("a|b:c");
        assert_eq!(parse_machine_key(&machine_key(&odd)), Some(odd));
        assert_eq!(machine_part("local-core|3f2a").as_deref(), Some("3f2a"));
        assert_eq!(parse_machine_key("unresolved:box"), None);
        assert_eq!(parse_machine_key("no separator"), None);
    }

    #[test]
    fn a_pane_key_starts_with_the_key_of_its_machine() {
        let id = PaneId(ObjectId {
            machine: machine("3f2a"),
            native: "box/t7".to_owned(),
        });
        let key = pane_key(&id);
        assert_eq!(key, "local-core|3f2a|box/t7");
        assert!(belongs_to(&key, &machine_key(&id.0.machine)));
        // Another machine whose key only starts the same way does not own the pane.
        assert!(!belongs_to(&key, "local-core|3f"));
        assert!(!belongs_to(&key, "local-core|3f2a|box"));
        assert!(!belongs_to("local-core|3f2a", "local-core|3f2a"));
    }

    #[test]
    fn the_native_address_comes_out_of_a_pane_key() {
        let machine_key = "local-core|3f2a";
        for native in ["t7", "box/t7", "x|y:z%", ""] {
            let key = pane_key_in(machine_key, native);
            assert_eq!(native_of(&key, machine_key).as_deref(), Some(native));
        }
        // Another machine, the machine's own key and a longer machine key own no pane of this one.
        assert_eq!(native_of("local-core|3f2a|t7", "local-core|3f"), None);
        assert_eq!(native_of(machine_key, machine_key), None);
        assert_eq!(native_of("local-core|3f2a|a|b", machine_key), None);
    }

    #[test]
    fn a_legacy_key_is_marked_and_cannot_equal_a_resolved_one() {
        assert_eq!(legacy_machine_key(""), "unresolved:");
        assert_eq!(legacy_machine_key("box"), "unresolved:box");
        assert_eq!(legacy_name("unresolved:").as_deref(), Some(""));
        assert_eq!(legacy_name("unresolved:box").as_deref(), Some("box"));
        // A name with the separators is restored; a pane key is not a machine key.
        let odd = legacy_machine_key("my:box|1");
        assert_eq!(legacy_name(&odd).as_deref(), Some("my:box|1"));
        assert_eq!(legacy_name("unresolved:box|box/t7"), None);
        assert_eq!(legacy_name("local-core|3f2a"), None);
        // A connection named "unresolved" cannot make a resolved key look legacy: its `:` would be escaped.
        let tricky = ScopedMachineId::new(ConnectionId::new("unresolved:x"), MachineId::new("m"));
        assert!(!is_legacy(&machine_key(&tricky)));
        assert!(is_legacy("unresolved:box"));
    }

    #[test]
    fn a_legacy_pane_key_names_the_machine_by_the_address() {
        assert_eq!(legacy_pane_key("t7"), "unresolved:|t7");
        assert_eq!(legacy_pane_key("box/t7"), "unresolved:box|box/t7");
        assert!(belongs_to(
            &legacy_pane_key("box/t7"),
            &legacy_machine_key("box")
        ));
        assert!(belongs_to(&legacy_pane_key("t7"), &legacy_machine_key("")));
        assert!(!belongs_to(
            &legacy_pane_key("t7"),
            &legacy_machine_key("box")
        ));
        assert!(is_legacy(&legacy_pane_key("t7")));
    }
}
