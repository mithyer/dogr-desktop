//! The world the window shows when dogr-backend cores are in the list: the machines of herdr-core and of the Rex servers
//! first, then the machines of each core in the order the cores were added.
//!
//! This is the same idea as `crate::rex_world` (and it uses the same [`Slot`] and the same rule for coming back to the
//! front): every connection scopes its machine ids by its own connection id, so the machines of all connections can be
//! put into one list without clashes. A core that is not connected still has its card, so the person sees it, reads why
//! it is not there and can try again.
//!
//! One thing is different from a Rex server. A dogr-backend core is a session of a program that runs on THIS computer, so
//! its first machine is the same computer as herdr-core's first machine and would get the same name. The record's name is
//! given to that machine instead, so the two cards can be told apart.
//!
//! This is plain data: no connection, no thread, no screen. The wiring is in `ui/dgrn_area.rs`.
// TEST:dgrn_world::tests (this file)
use crate::dgrn_hosts::DgrnHost;
use crate::rex_world::{self, Slot};
use dogr_shell::{LinkState, Machine, Origin, World};

/// The card of a core that has no world to show.
///
/// # Parameters
/// - `host`: the core's record.
/// - `link`: the link state the card shows.
/// - `why`: the words to show under it, when there are any.
///
/// # Returns
/// A machine with no workspaces. Its id is the computer's own id when the record has kept it (so the card keeps its saved
/// name, colour and place from the first time on, and is the same machine as the live one), else a fixed placeholder text.
// TEST:dgrn_world::tests[a_core_without_a_world_has_a_card_with_its_state]
pub fn placeholder(host: &DgrnHost, link: LinkState, why: Option<String>) -> Machine {
    let native = host.host_id.as_deref().unwrap_or("core");
    rex_world::card(host.connection_id(), native, &host.title(None), link, why)
}

/// The machines of one core as the window shows them.
///
/// # Parameters
/// - `host`: the core's record.
/// - `slot`: what is known about it.
///
/// # Returns
/// The core's own machines when it is connected (the machine the core runs on is named after the record; a connected core
/// that listed none still gets its card unless `host.hide_host` is set), else the one card of [`placeholder`] (or empty
/// when `host.hide_host` is set).
// TEST:dgrn_world::tests[a_connected_core_shows_its_machines_and_names_its_own_after_the_record, a_hidden_core_omits_its_host_card_and_placeholders]
pub fn machines_of(host: &DgrnHost, slot: &Slot) -> Vec<Machine> {
    let conn = host.connection_id();
    let is_host_card = |m: &Machine| m.origin == Origin::Host && m.id.connection == conn;
    match slot {
        Slot::Live(world) if host.hide_host => world
            .machines
            .iter()
            .filter(|m| !is_host_card(m))
            .cloned()
            .collect(),
        Slot::Live(world) if !world.machines.is_empty() => world
            .machines
            .iter()
            .cloned()
            .map(|mut machine| {
                // The machine the core runs on; the machines added into the core keep the names they have.
                if is_host_card(&machine) {
                    machine.name = host.title(Some(&machine.name));
                }
                machine
            })
            .collect(),
        Slot::Live(_) => vec![placeholder(host, LinkState::Connected, None)],
        Slot::Connecting | Slot::Failed(_) | Slot::Other(_) if host.hide_host => Vec::new(),
        Slot::Connecting => vec![placeholder(host, LinkState::Connecting, None)],
        Slot::Failed(why) | Slot::Other(why) => {
            vec![placeholder(host, LinkState::Unreachable, Some(why.clone()))]
        }
    }
}

/// Puts the cores' machines after the machines already in a world.
///
/// # Parameters
/// - `world`: the world so far (herdr-core's, with the Rex servers' machines); its epoch, sequence and backend information
///   are kept (the window does not read the numbers of a merged world, only the machines).
/// - `cores`: the records in the order they were added, each with what is known about it.
///
/// # Returns
/// The world with the cores' machines at its end.
// TEST:dgrn_world::tests[the_cores_follow_the_rest_in_the_order_they_were_added]
pub fn merged(world: &World, cores: &[(&DgrnHost, &Slot)]) -> World {
    let mut merged = world.clone();
    for (host, slot) in cores {
        merged.machines.extend(machines_of(host, slot));
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as t;

    /// A core record.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `host_id`: the computer id it kept, if any.
    fn host(id: &str, host_id: Option<&str>) -> DgrnHost {
        DgrnHost {
            id: id.to_owned(),
            name: format!("core {id}"),
            session: "default".to_owned(),
            host_id: host_id.map(str::to_owned),
            hide_host: false,
        }
    }

    #[test]
    fn a_core_without_a_world_has_a_card_with_its_state() {
        let h = host("a1", None);
        let card = placeholder(&h, LinkState::Unreachable, Some("no program".to_owned()));
        assert_eq!(card.name, "core a1");
        assert_eq!(card.id.connection.as_str(), "dgrn-a1");
        assert_eq!(card.id.machine.as_str(), "core");
        assert_eq!(card.link, LinkState::Unreachable);
        assert_eq!(card.link_detail.as_deref(), Some("no program"));
        assert!(card.workspaces.is_empty() && card.unplaced.is_empty());
        // Once the record has kept the computer's id the card carries it, so it matches the live machine.
        let known = placeholder(&host("a1", Some("h-1")), LinkState::Connecting, None);
        assert_eq!(known.id.machine.as_str(), "h-1");
        assert!(crate::dgrn_hosts::is_dgrn(&known.id));
    }

    #[test]
    fn a_connected_core_shows_its_machines_and_names_its_own_after_the_record() {
        let h = host("a1", Some("h-1"));
        // The world of the core: the computer it runs on, and another machine added into it.
        let mut own = t::machine("computer", vec![]);
        own.id.connection = h.connection_id();
        own.origin = Origin::Host;
        let mut added = t::machine("added", vec![]);
        added.id.connection = h.connection_id();
        added.origin = Origin::Proxied;
        let shown = machines_of(&h, &Slot::Live(t::world(vec![own.clone(), added.clone()])));
        let names: Vec<&str> = shown.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["core a1", "added"]);
        // Only the name changed.
        assert_eq!(shown[0].id, own.id);
        assert_eq!(shown[1], added);
        // A connected core that listed no machine still has a card, marked as connected.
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
    fn the_cores_follow_the_rest_in_the_order_they_were_added() {
        let world = t::world(vec![t::machine("this", vec![])]);
        let (a, b) = (host("a1", None), host("b2", None));
        let none = merged(&world, &[]);
        assert_eq!(none, world, "no core: the world unchanged");
        let (sa, sb) = (Slot::Connecting, Slot::Failed("x".to_owned()));
        let all = merged(&world, &[(&a, &sa), (&b, &sb)]);
        let names: Vec<&str> = all.machines.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["this", "core a1", "core b2"]);
        assert_eq!((all.epoch, all.seq), (world.epoch, world.seq));
        // The machines that were there are never touched.
        assert_eq!(all.machines[0], world.machines[0]);
    }

    #[test]
    fn a_hidden_core_omits_its_host_card_and_placeholders() {
        let mut h = host("a1", Some("h-1"));
        h.hide_host = true;
        let mut own = t::machine("computer", vec![]);
        own.id.connection = h.connection_id();
        own.origin = Origin::Host;
        let mut added = t::machine("added", vec![]);
        added.id.connection = h.connection_id();
        added.origin = Origin::Proxied;

        let shown = machines_of(&h, &Slot::Live(t::world(vec![own, added.clone()])));
        assert_eq!(shown, vec![added]);
        assert!(machines_of(&h, &Slot::Live(t::world(vec![]))).is_empty());
        assert!(machines_of(&h, &Slot::Connecting).is_empty());
        assert!(machines_of(&h, &Slot::Failed("lost".to_owned())).is_empty());
        assert!(machines_of(&h, &Slot::Other("err".to_owned())).is_empty());
    }
}
