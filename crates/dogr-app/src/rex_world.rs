//! The world the window shows when Rex servers are in the list: the core's machines first, then one entry for each server
//! in the order they were added.
//!
//! Every connection scopes its machine ids by its own connection id, so the machines of the core and of the servers can be
//! put into one list without clashes. A server that is not connected still has its card, so the person sees it, can read
//! why it is not there and can try again; the card is a machine with no workspaces and a link state, the same shape the
//! core's own unreachable machines have.
//!
//! This is plain data: no connection, no thread, no screen. The wiring is in `ui/rex_area.rs`.
// TEST:rex_world::tests (this file)
use crate::rex_hosts::RexHost;
use dogr_shell::{ConnectionId, LinkState, Machine, MachineId, Origin, ScopedMachineId, World};

/// What the window knows about one server right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The connection is being made (or made again).
    Connecting,
    /// The connection is open; this is the server's newest world.
    Live(World),
    /// The connection could not be opened or was lost; the text is the library's own words.
    Failed(String),
    /// Another server answers at this address than the one the record kept (its host id differs). Nothing of it is
    /// shown or used, so no terminal of the wrong machine is mistaken for the person's one.
    Other(String),
}

/// The card of a connection that has no world to show: a machine with no workspaces and a link state, the same shape the
/// core's own unreachable machines have. A Rex server's and a dogr-backend's cards are both made by it.
///
/// # Parameters
/// - `connection`: the id of the connection the card belongs to.
/// - `native`: the machine's own id on that connection.
/// - `name`: the name the card shows.
/// - `link`: the link state the card shows.
/// - `why`: the words to show under it, when there are any.
///
/// # Returns
/// The card, as a machine that runs on the host of its connection.
// TEST:rex_world::tests[a_server_without_a_world_has_a_card_with_its_state], dgrn_world::tests[a_core_without_a_world_has_a_card_with_its_state]
pub fn card(
    connection: ConnectionId,
    native: &str,
    name: &str,
    link: LinkState,
    why: Option<String>,
) -> Machine {
    Machine {
        id: ScopedMachineId::new(connection, MachineId::new(native)),
        name: name.to_owned(),
        host: None,
        origin: Origin::Host,
        route: None,
        link,
        link_detail: why,
        version: None,
        temporary: false,
        workspaces: Vec::new(),
        unplaced: Vec::new(),
    }
}

/// The card of a server that has no world to show.
///
/// # Parameters
/// - `host`: the server's record.
/// - `link`: the link state the card shows.
/// - `why`: the words to show under it, when there are any.
///
/// # Returns
/// A machine with no workspaces. Its id is the server's own host id when the record has kept it (so the card keeps its
/// saved name, colour and place from the first time on), else a fixed placeholder text.
// TEST:rex_world::tests[a_server_without_a_world_has_a_card_with_its_state]
pub fn placeholder(host: &RexHost, link: LinkState, why: Option<String>) -> Machine {
    let native = host.host_id.as_deref().unwrap_or("server");
    card(host.connection_id(), native, &host.name, link, why)
}

/// The machines of one server as the window shows them.
///
/// # Parameters
/// - `host`: the server's record.
/// - `slot`: what is known about it.
///
/// # Returns
/// The server's own machines when it is connected (a connected server that listed none still gets its card), else the
/// one card of [`placeholder`].
// TEST:rex_world::tests[a_connected_server_shows_its_own_machines]
pub fn machines_of(host: &RexHost, slot: &Slot) -> Vec<Machine> {
    match slot {
        Slot::Live(world) if !world.machines.is_empty() => world.machines.clone(),
        Slot::Live(_) => vec![placeholder(host, LinkState::Connected, None)],
        Slot::Connecting => vec![placeholder(host, LinkState::Connecting, None)],
        Slot::Failed(why) | Slot::Other(why) => {
            vec![placeholder(host, LinkState::Unreachable, Some(why.clone()))]
        }
    }
}

/// Puts the servers' machines after the core's.
///
/// # Parameters
/// - `core`: the core's world; its epoch, sequence and backend information are kept (the window does not read the
///   numbers of a merged world, only the machines).
/// - `servers`: the records in the order they were added, each with what is known about it.
///
/// # Returns
/// The one world the window lays out and shows.
// TEST:rex_world::tests[the_servers_follow_the_core_in_the_order_they_were_added]
pub fn merged(core: &World, servers: &[(&RexHost, &Slot)]) -> World {
    let mut world = core.clone();
    for (host, slot) in servers {
        world.machines.extend(machines_of(host, slot));
    }
    world
}

/// How long a new connection attempt is left alone before the window coming back to the front may replace it, so that
/// switching to the window and away again quickly does not start one attempt after another.
pub const FOREGROUND_GAP: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether the window coming back to the front should open a server's connection again at once, instead of waiting for
/// the timer of the automatic retries.
///
/// # Parameters
/// - `slot`: what is known about the server now.
/// - `since_attempt`: how long ago the newest attempt started.
///
/// # Returns
/// `true` for a server that could not be reached or was lost, once its newest attempt is older than [`FOREGROUND_GAP`].
/// An attempt that is still running, an open connection and a server that answers with another identity are left as
/// they are (the last one needs the person to look at it).
// TEST:rex_world::tests[coming_back_retries_only_a_failed_server_after_a_gap]
pub fn retry_on_return(slot: &Slot, since_attempt: std::time::Duration) -> bool {
    matches!(slot, Slot::Failed(_)) && since_attempt >= FOREGROUND_GAP
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rex_hosts::Endpoint;
    use crate::testing as t;
    use std::time::Duration;

    /// Only a failed or lost server is opened again when the window returns, and not twice in quick succession.
    // TEST:rex_world::tests[coming_back_retries_only_a_failed_server_after_a_gap]
    #[test]
    fn coming_back_retries_only_a_failed_server_after_a_gap() {
        let long = FOREGROUND_GAP + Duration::from_secs(1);
        let failed = Slot::Failed("nobody listens".to_owned());
        assert!(retry_on_return(&failed, long));
        assert!(retry_on_return(&failed, FOREGROUND_GAP));
        // A look that came right after the last attempt waits for it.
        assert!(!retry_on_return(&failed, Duration::from_secs(1)));
        // Nothing else is touched: an attempt that runs, an open connection, a server that is not the one that was kept.
        assert!(!retry_on_return(&Slot::Connecting, long));
        assert!(!retry_on_return(&Slot::Live(t::world(vec![])), long));
        assert!(!retry_on_return(&Slot::Other("another".to_owned()), long));
    }

    /// A server record.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `host_id`: the identity it kept, if any.
    fn host(id: &str, host_id: Option<&str>) -> RexHost {
        RexHost {
            id: id.to_owned(),
            name: format!("rex {id}"),
            endpoint: Endpoint::Ssh {
                target: "box".to_owned(),
            },
            host_id: host_id.map(str::to_owned),
        }
    }

    #[test]
    fn a_server_without_a_world_has_a_card_with_its_state() {
        let h = host("a1", None);
        let card = placeholder(&h, LinkState::Unreachable, Some("no route".to_owned()));
        assert_eq!(card.name, "rex a1");
        assert_eq!(card.id.connection.as_str(), "rex-a1");
        assert_eq!(card.id.machine.as_str(), "server");
        assert_eq!(card.link, LinkState::Unreachable);
        assert_eq!(card.link_detail.as_deref(), Some("no route"));
        assert!(card.workspaces.is_empty() && card.unplaced.is_empty());
        // Once the record has kept the server's identity the card carries it, so it matches the live machine.
        let known = placeholder(&host("a1", Some("h-1")), LinkState::Connecting, None);
        assert_eq!(known.id.machine.as_str(), "h-1");
        assert!(crate::rex_hosts::is_rex(&known.id));
    }

    #[test]
    fn a_connected_server_shows_its_own_machines() {
        let h = host("a1", Some("h-1"));
        let own = t::machine("own", vec![]);
        let world = t::world(vec![own.clone()]);
        assert_eq!(machines_of(&h, &Slot::Live(world)), vec![own]);
        // A connected server that listed no machine still has a card, marked as connected.
        let empty = machines_of(&h, &Slot::Live(t::world(vec![])));
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].link, LinkState::Connected);
    }

    #[test]
    fn the_states_without_a_world_show_what_they_are() {
        let h = host("a1", None);
        assert_eq!(
            machines_of(&h, &Slot::Connecting)[0].link,
            LinkState::Connecting
        );
        let failed = &machines_of(&h, &Slot::Failed("lost".to_owned()))[0];
        assert_eq!(failed.link, LinkState::Unreachable);
        assert_eq!(failed.link_detail.as_deref(), Some("lost"));
        let other = &machines_of(&h, &Slot::Other("another".to_owned()))[0];
        assert_eq!(other.link, LinkState::Unreachable);
        assert_eq!(other.link_detail.as_deref(), Some("another"));
    }

    #[test]
    fn the_servers_follow_the_core_in_the_order_they_were_added() {
        let core = t::world(vec![t::machine("this", vec![])]);
        let (a, b) = (host("a1", None), host("b2", None));
        let none = merged(&core, &[]);
        assert_eq!(none, core, "no server: the core's world unchanged");
        let (sa, sb) = (Slot::Connecting, Slot::Failed("x".to_owned()));
        let world = merged(&core, &[(&a, &sa), (&b, &sb)]);
        let names: Vec<&str> = world.machines.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["this", "rex a1", "rex b2"]);
        assert_eq!((world.epoch, world.seq), (core.epoch, core.seq));
        // The core's own machines are never touched.
        assert_eq!(world.machines[0], core.machines[0]);
    }
}
