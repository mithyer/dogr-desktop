//! Reading the saved file of format 1, whose machines and panes are named by text the core never promised to keep.
//!
//! Format 1 names a machine by its name (`""` is this computer, `box` is a machine added with that name) and a pane by its
//! terminal address (`t7`, `box/t7`). The library names them by ids that stay when a machine is renamed or another is added
//! under an old name ([`crate::identity`]). The upgrade has two steps, because the file may be read while the core is away:
//!
//! 1. [`upgrade`] runs once, when the file is read. It needs nothing but the file: every key gets the mark `unresolved:`,
//!    so nothing is lost and nothing is guessed. The old file is kept beside the new one (`workspace.v1.json`) by the caller.
//! 2. [`Store::resolve_legacy`] runs with each world that arrives. A marked machine whose old name is found in the world
//!    becomes the machine of the world, and everything kept under the mark moves with it. A name that is not found (the
//!    machine was renamed or removed, or the core is away) stays marked until it is found, and goes the way of any other
//!    entry that is not seen again ([`Store::gc`]).
//!
//! What is not changed: space ids and tab ids (they are the labels the core keeps), and the unsent layout edits, which
//! were already keyed by the core's permanent id.
// TEST:store::legacy::tests (this file)
use super::{Data, MachineData, PaneData, SplitNode, Store, TabSplits, VERSION};
use crate::groups::{Group, GroupListing, SpaceKey};
use crate::identity;
use crate::model::Remembered;
use dogr_shell::{Machine, Origin};
use std::collections::{BTreeMap, BTreeSet};

/// The format version this module reads.
pub const FROM: u32 = 1;

/// A saved file of format 1, read as it was written.
///
/// The shape of format 1 is the shape of [`Data`] (only the meaning of the keys changed), so it is read as one. The wrapper
/// keeps it from being used before [`upgrade`] has run: a value of this type is never a store's data.
///
/// If [`Data`] ever changes shape, this type must first become a frozen copy of format 1.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(transparent)]
pub struct V1(pub Data);

/// Gives every machine and pane of a format 1 file the mark of a key that is not resolved yet.
///
/// # Parameters
/// - `old`: the file as read.
///
/// # Returns
/// The same content under the keys of the current format ([`VERSION`]), every machine and pane marked
/// ([`identity::legacy_machine_key`], [`identity::legacy_pane_key`]).
// TEST:store::legacy::tests[a_version_1_file_gets_marked_keys]
pub fn upgrade(old: V1) -> Data {
    let mut data = old.0;
    remap(
        &mut data,
        &identity::legacy_machine_key,
        &identity::legacy_pane_key,
    );
    data.version = VERSION;
    data
}

/// Builds the answer to "which machine of this world had that old name" for [`Store::resolve_legacy`].
///
/// This computer (`""`) is the machine of origin [`Origin::Host`]. A name is a machine the host reaches that has exactly
/// that name. A name two machines share is not guessed: it stays unresolved until one of them is renamed.
///
/// # Parameters
/// - `machines`: the machines of the world, in any link state (a machine that is away is still the same machine).
///
/// # Returns
/// A function from an old name to the key of the machine ([`identity::machine_key`]), or `None`.
// TEST:store::legacy::tests[names_are_resolved_by_origin_and_name_and_never_guessed]
pub fn resolver(machines: &[Machine]) -> impl Fn(&str) -> Option<String> + '_ {
    move |name: &str| {
        let mut found = machines.iter().filter(|m| match m.origin {
            Origin::Host => name.is_empty(),
            Origin::Proxied => !name.is_empty() && m.name == name,
            // An address-book entry (a Rex host the server only lists) has no terminals and is never in a world,
            // and an old file never named one, so it cannot be what an old name meant.
            // `Origin` is `non_exhaustive`: an origin the library adds later is no machine an old file could name.
            _ => false,
        });
        let first = found.next()?;
        // Two machines with one name: the old file cannot tell which one it meant.
        found
            .next()
            .is_none()
            .then(|| identity::machine_key(&first.id))
    }
}

/// The part of a machine key or a pane key that names the machine.
///
/// # Parameters
/// - `key`: a machine key or a pane key.
fn machine_of(key: &str) -> &str {
    key.split_once('|').map_or(key, |(machine, _)| machine)
}

/// Swaps the machine part of a pane key.
///
/// # Parameters
/// - `pane`: a pane key.
/// - `old`: a machine key.
/// - `new`: the machine key that takes its place.
///
/// # Returns
/// The new pane key when `pane` belongs to `old`.
fn swap_machine(pane: &str, old: &str, new: &str) -> Option<String> {
    identity::belongs_to(pane, old).then(|| format!("{new}{}", &pane[old.len()..]))
}

/// Changes every machine key and every pane key in the data.
///
/// Where two keys come to the same new key, the entry that already had that key stays and what moved is merged into it
/// ([`merge`]).
///
/// # Parameters
/// - `data`: the data.
/// - `machine`: the new key of a machine key.
/// - `pane`: the new key of a pane key.
fn remap(data: &mut Data, machine: &dyn Fn(&str) -> String, pane: &dyn Fn(&str) -> String) {
    // Machines: those that keep their key go first, so that a moved machine is merged into them and not the other way.
    let mut moved: Vec<(String, MachineData)> = Vec::new();
    let mut machines: BTreeMap<String, MachineData> = BTreeMap::new();
    for (key, mut entry) in std::mem::take(&mut data.machines) {
        remap_panes(&mut entry, pane);
        let new = machine(&key);
        if new == key {
            machines.insert(key, entry);
        } else {
            moved.push((new, entry));
        }
    }
    for (new, entry) in moved {
        match machines.get_mut(&new) {
            Some(existing) => merge(existing, entry),
            None => {
                machines.insert(new, entry);
            }
        }
    }
    data.machines = machines;
    // Panes, the same way.
    let mut moved: Vec<(String, PaneData)> = Vec::new();
    let mut panes: BTreeMap<String, PaneData> = BTreeMap::new();
    for (key, entry) in std::mem::take(&mut data.panes) {
        let new = pane(&key);
        if new == key {
            panes.insert(key, entry);
        } else {
            moved.push((new, entry));
        }
    }
    for (new, entry) in moved {
        // The newer sighting of a pane is the one to trust when both exist; the person's name comes from either.
        panes
            .entry(new)
            .and_modify(|existing| {
                existing.alias = existing.alias.take().or_else(|| entry.alias.clone());
                existing.seen = existing.seen.max(entry.seen);
            })
            .or_insert(entry);
    }
    data.panes = panes;
    for group in &mut data.groups {
        remap_group(group, machine);
    }
    remap_listing(&mut data.all_listing, machine);
    if let Some(last) = &mut data.last {
        remap_last(last, machine, pane);
    }
}

/// Changes the pane keys inside one machine's data: the pane each card remembers and the leaves of the split layouts.
///
/// # Parameters
/// - `entry`: the machine's data.
/// - `pane`: the new key of a pane key.
fn remap_panes(entry: &mut MachineData, pane: &dyn Fn(&str) -> String) {
    for space in entry.spaces.values_mut() {
        if let Some(last) = &mut space.last_pane {
            *last = pane(last);
        }
    }
    for TabSplits { tree, .. } in entry.splits.values_mut() {
        remap_leaves(tree, pane);
    }
}

/// Changes the pane key at every leaf of a split tree.
///
/// # Parameters
/// - `node`: the tree.
/// - `pane`: the new key of a pane key.
fn remap_leaves(node: &mut SplitNode, pane: &dyn Fn(&str) -> String) {
    match node {
        SplitNode::Leaf { pane: key } => *key = pane(key),
        SplitNode::Split { first, second, .. } => {
            remap_leaves(first, pane);
            remap_leaves(second, pane);
        }
    }
}

/// Changes the machine keys of a group: its members and the places of its cards.
///
/// # Parameters
/// - `group`: the group.
/// - `machine`: the new key of a machine key.
fn remap_group(group: &mut Group, machine: &dyn Fn(&str) -> String) {
    let mut members: Vec<String> = Vec::with_capacity(group.machines.len());
    for key in &group.machines {
        let new = machine(key);
        if !members.contains(&new) {
            members.push(new);
        }
    }
    group.machines = members;
    remap_listing(&mut group.listing, machine);
}

/// Changes the machine keys in the saved order of cards.
///
/// # Parameters
/// - `listing`: the listing.
/// - `machine`: the new key of a machine key.
fn remap_listing(listing: &mut GroupListing, machine: &dyn Fn(&str) -> String) {
    let mut order: Vec<SpaceKey> = Vec::with_capacity(listing.order.len());
    for key in &listing.order {
        let new = SpaceKey::new(&machine(&key.machine), &key.space);
        if !order.contains(&new) {
            order.push(new);
        }
    }
    listing.order = order;
}

/// Changes the keys of what was chosen last.
///
/// # Parameters
/// - `last`: the remembered choice.
/// - `machine`: the new key of a machine key.
/// - `pane`: the new key of a pane key.
fn remap_last(
    last: &mut Remembered,
    machine: &dyn Fn(&str) -> String,
    pane: &dyn Fn(&str) -> String,
) {
    if let Some(key) = &mut last.machine {
        *key = machine(key);
    }
    if let Some(key) = &mut last.pane {
        *key = pane(key);
    }
}

/// Adds what a machine that moved kept to the entry that already had the new key.
///
/// The entry that was there wins wherever both have something; the moved one fills what is empty. This only happens when
/// something wrote under the resolved key before the old one was resolved, which the app avoids by resolving first.
///
/// # Parameters
/// - `into`: the entry that stays.
/// - `from`: the entry that moved in.
// TEST:store::legacy::tests[a_machine_found_after_its_key_was_used_is_merged_not_replaced]
fn merge(into: &mut MachineData, from: MachineData) {
    into.alias = into.alias.take().or(from.alias);
    into.emoji = into.emoji.take().or(from.emoji);
    // The list kind and the fold switch have no "unset": the default counts as unset.
    if into.mode == MachineData::default().mode {
        into.mode = from.mode;
    }
    into.fold |= from.fold;
    if into.space_order.is_empty() {
        into.space_order = from.space_order;
    }
    for (id, space) in from.spaces {
        into.spaces.entry(id).or_insert(space);
    }
    for folder in from.closed {
        if !into.closed.contains(&folder) && into.closed.len() < super::CLOSED_KEEP {
            into.closed.push(folder);
        }
    }
    for (id, splits) in from.splits {
        into.splits.entry(id).or_insert(splits);
    }
}

impl Store {
    /// Turns the marked keys of format 1 into the machines of a world.
    ///
    /// Run it with every world, before anything is written under the keys of that world.
    ///
    /// # Parameters
    /// - `resolve`: from an old machine name (`""` is this computer) to the key of the machine it was, if the world has
    ///   it (see [`resolver`]).
    ///
    /// # Returns
    /// `true` when something moved (the store is dirty then).
    // TEST:store::legacy::tests[a_marked_machine_moves_to_the_machine_of_the_world_with_everything_it_kept]
    pub fn resolve_legacy(&mut self, resolve: &dyn Fn(&str) -> Option<String>) -> bool {
        // Every marked machine key the data mentions: in the machine map, the groups, the card orders, the choice and the panes.
        let mut marked: BTreeSet<String> = BTreeSet::new();
        let data = &self.data;
        let mut note = |key: &str| {
            let machine = machine_of(key);
            if identity::legacy_name(machine).is_some() {
                marked.insert(machine.to_owned());
            }
        };
        for key in data.machines.keys().chain(data.panes.keys()) {
            note(key);
        }
        for group in &data.groups {
            group.machines.iter().for_each(|key| note(key));
            group.listing.order.iter().for_each(|k| note(&k.machine));
        }
        data.all_listing.order.iter().for_each(|k| note(&k.machine));
        if let Some(last) = &data.last {
            last.machine.iter().for_each(|key| note(key));
            last.pane.iter().for_each(|key| note(key));
        }
        let mut changed = false;
        for old in marked {
            let Some(new) = identity::legacy_name(&old).and_then(|name| resolve(&name)) else {
                continue;
            };
            remap(
                &mut self.data,
                &|key| {
                    if key == old {
                        new.clone()
                    } else {
                        key.to_owned()
                    }
                },
                &|key| swap_machine(key, &old, &new).unwrap_or_else(|| key.to_owned()),
            );
            changed = true;
        }
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// The marked machine keys that are still waiting for a world that knows them.
    ///
    /// # Returns
    /// Their old names (`""` is this computer), in order.
    pub fn unresolved_machines(&self) -> Vec<String> {
        self.data
            .machines
            .keys()
            .filter_map(|key| identity::legacy_name(key))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Mode, SpaceData, SplitDir};
    use dogr_shell::{ConnectionId, LinkState, MachineId, ScopedMachineId};

    /// A leaf of a split tree.
    fn leaf(address: &str) -> SplitNode {
        SplitNode::Leaf {
            pane: address.to_owned(),
        }
    }

    /// A machine of the window's connection.
    fn world_machine(id: &str, name: &str, origin: Origin, link: LinkState) -> Machine {
        Machine {
            id: ScopedMachineId::new(identity::connection_id(), MachineId::new(id)),
            name: name.to_owned(),
            host: None,
            origin,
            route: None,
            link,
            link_detail: None,
            version: None,
            temporary: false,
            workspaces: Vec::new(),
            unplaced: Vec::new(),
        }
    }

    /// The key of a machine of the world above.
    fn key_of(id: &str) -> String {
        identity::machine_key(&ScopedMachineId::new(
            ConnectionId::new(identity::CONNECTION),
            MachineId::new(id),
        ))
    }

    /// A machine's data with one card that remembers a pane and one tab split between two panes.
    fn machine_data(alias: &str, last_pane: &str, left: &str, right: &str) -> MachineData {
        let mut data = MachineData {
            alias: Some(alias.to_owned()),
            space_order: vec!["~".to_owned()],
            ..MachineData::default()
        };
        data.spaces.insert(
            "~".to_owned(),
            SpaceData {
                last_pane: Some(last_pane.to_owned()),
                seen: 10,
                ..SpaceData::default()
            },
        );
        data.splits.insert(
            "~/1".to_owned(),
            TabSplits {
                tree: SplitNode::Split {
                    dir: SplitDir::Right,
                    ratio: 0.5,
                    first: Box::new(leaf(left)),
                    second: Box::new(leaf(right)),
                },
                seen: 10,
            },
        );
        data
    }

    /// A format 1 file: this computer, a machine `box`, one group, the card order of all machines and a remembered choice.
    fn version_1() -> V1 {
        let mut data = Data {
            version: FROM,
            ..Data::default()
        };
        data.machines
            .insert(String::new(), machine_data("Mac", "t1", "t1", "t2"));
        data.machines.insert(
            "box".to_owned(),
            machine_data("Box", "box/t7", "box/t7", "box/t8"),
        );
        for (address, name) in [("t1", "one"), ("box/t7", "seven")] {
            data.panes.insert(
                address.to_owned(),
                PaneData {
                    alias: Some(name.to_owned()),
                    seen: 20,
                    named: 0,
                },
            );
        }
        data.groups.push(Group {
            id: "g1".to_owned(),
            name: "Work".to_owned(),
            machines: vec!["box".to_owned(), String::new()],
            listing: GroupListing {
                mode: Mode::Urgency,
                fold: true,
                order: vec![SpaceKey::new("box", "~"), SpaceKey::new("", "~")],
            },
        });
        data.all_listing.order = vec![SpaceKey::new("", "~")];
        data.last = Some(Remembered {
            group: Some("g1".to_owned()),
            machine: Some("box".to_owned()),
            space: Some("~".to_owned()),
            pane: Some("box/t7".to_owned()),
        });
        V1(data)
    }

    /// The addresses at the leaves of a split tree, left to right.
    fn leaves(node: &SplitNode) -> Vec<String> {
        match node {
            SplitNode::Leaf { pane } => vec![pane.clone()],
            SplitNode::Split { first, second, .. } => {
                let mut out = leaves(first);
                out.extend(leaves(second));
                out
            }
        }
    }

    #[test]
    fn a_version_1_file_gets_marked_keys() {
        let data = upgrade(version_1());
        assert_eq!(data.version, VERSION);
        let keys: Vec<&String> = data.machines.keys().collect();
        assert_eq!(keys, ["unresolved:", "unresolved:box"]);
        let mac = &data.machines["unresolved:"];
        assert_eq!(mac.alias.as_deref(), Some("Mac"));
        assert_eq!(mac.spaces["~"].last_pane.as_deref(), Some("unresolved:|t1"));
        assert_eq!(
            leaves(&mac.splits["~/1"].tree),
            ["unresolved:|t1", "unresolved:|t2"]
        );
        let boxed = &data.machines["unresolved:box"];
        assert_eq!(
            boxed.spaces["~"].last_pane.as_deref(),
            Some("unresolved:box|box/t7")
        );
        assert_eq!(
            leaves(&boxed.splits["~/1"].tree),
            ["unresolved:box|box/t7", "unresolved:box|box/t8"]
        );
        let panes: Vec<&String> = data.panes.keys().collect();
        assert_eq!(panes, ["unresolved:box|box/t7", "unresolved:|t1"]);
        assert_eq!(data.groups[0].machines, ["unresolved:box", "unresolved:"]);
        assert_eq!(
            data.groups[0].listing.order,
            [
                SpaceKey::new("unresolved:box", "~"),
                SpaceKey::new("unresolved:", "~")
            ]
        );
        assert_eq!(data.groups[0].listing.mode, Mode::Urgency);
        assert!(data.groups[0].listing.fold);
        assert_eq!(data.all_listing.order, [SpaceKey::new("unresolved:", "~")]);
        let last = data.last.expect("the choice is kept");
        assert_eq!(last.machine.as_deref(), Some("unresolved:box"));
        assert_eq!(last.pane.as_deref(), Some("unresolved:box|box/t7"));
        assert_eq!(last.group.as_deref(), Some("g1"));
    }

    #[test]
    fn a_file_with_a_machine_of_the_old_format_reads_as_version_1() {
        // The file is what the old app wrote; reading it through the wrapper needs no change of the text.
        let text = serde_json::to_string(&version_1().0).expect("serializes");
        let read: V1 = serde_json::from_str(&text).expect("reads");
        assert_eq!(read, version_1());
    }

    #[test]
    fn names_are_resolved_by_origin_and_name_and_never_guessed() {
        let world = vec![
            world_machine("m-host", "my-mac", Origin::Host, LinkState::Connected),
            world_machine("m-box", "box", Origin::Proxied, LinkState::Unreachable),
            world_machine("m-a", "twin", Origin::Proxied, LinkState::Connected),
            world_machine("m-b", "twin", Origin::Proxied, LinkState::Connected),
            world_machine(
                "m-book",
                "listed",
                Origin::AddressBook,
                LinkState::Connected,
            ),
        ];
        let resolve = resolver(&world);
        // This computer is the host, whatever its name is now.
        assert_eq!(resolve("").as_deref(), Some("local-core|m-host"));
        // A machine that is away is still that machine.
        assert_eq!(resolve("box").as_deref(), Some("local-core|m-box"));
        // The host's own name is not an old key: this computer was `""`.
        assert_eq!(resolve("my-mac"), None);
        // Two machines with one name cannot be told apart.
        assert_eq!(resolve("twin"), None);
        assert_eq!(resolve("gone"), None);
        // An address-book entry never answers an old name, even with the same name.
        assert_eq!(resolve("listed"), None);
    }

    #[test]
    fn a_marked_machine_moves_to_the_machine_of_the_world_with_everything_it_kept() {
        let mut store = Store::empty(None);
        store.data = upgrade(version_1());
        let world = vec![
            world_machine("m-host", "my-mac", Origin::Host, LinkState::Connected),
            world_machine("m-box", "box", Origin::Proxied, LinkState::Connected),
        ];
        assert!(store.resolve_legacy(&resolver(&world)));
        assert!(store.dirty);
        let (host, boxed) = (key_of("m-host"), key_of("m-box"));
        let data = &store.data;
        assert_eq!(
            data.machines.keys().collect::<Vec<_>>(),
            [&host, &boxed]
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        );
        assert_eq!(data.machines[&boxed].alias.as_deref(), Some("Box"));
        assert_eq!(
            data.machines[&boxed].spaces["~"].last_pane,
            Some(format!("{boxed}|box/t7"))
        );
        assert_eq!(
            leaves(&data.machines[&boxed].splits["~/1"].tree),
            [format!("{boxed}|box/t7"), format!("{boxed}|box/t8")]
        );
        assert_eq!(
            leaves(&data.machines[&host].splits["~/1"].tree),
            [format!("{host}|t1"), format!("{host}|t2")]
        );
        assert!(data.panes.contains_key(&format!("{host}|t1")));
        assert_eq!(
            data.panes[&format!("{boxed}|box/t7")].alias.as_deref(),
            Some("seven")
        );
        assert_eq!(data.groups[0].machines, [boxed.clone(), host.clone()]);
        assert_eq!(
            data.groups[0].listing.order,
            [SpaceKey::new(&boxed, "~"), SpaceKey::new(&host, "~")]
        );
        assert_eq!(data.all_listing.order, [SpaceKey::new(&host, "~")]);
        let last = data.last.as_ref().expect("kept");
        assert_eq!(last.machine.as_ref(), Some(&boxed));
        assert_eq!(last.pane, Some(format!("{boxed}|box/t7")));
        assert!(store.unresolved_machines().is_empty());
        // Nothing is left to resolve: a second run changes nothing.
        store.dirty = false;
        assert!(!store.resolve_legacy(&resolver(&world)));
        assert!(!store.dirty);
    }

    #[test]
    fn a_renamed_or_away_machine_stays_marked_until_the_world_knows_it() {
        let mut store = Store::empty(None);
        store.data = upgrade(version_1());
        // The core is away: only this computer is known (or nothing at all).
        let host_only = vec![world_machine(
            "m-host",
            "my-mac",
            Origin::Host,
            LinkState::Connected,
        )];
        assert!(store.resolve_legacy(&resolver(&host_only)));
        assert_eq!(store.unresolved_machines(), ["box"]);
        let data = &store.data;
        // The marked machine keeps its data, its place in the group and its pane.
        assert_eq!(
            data.machines["unresolved:box"].alias.as_deref(),
            Some("Box")
        );
        assert!(
            data.groups[0]
                .machines
                .contains(&"unresolved:box".to_owned())
        );
        assert_eq!(
            data.last.as_ref().and_then(|l| l.machine.as_deref()),
            Some("unresolved:box")
        );
        assert!(data.panes.contains_key("unresolved:box|box/t7"));
        // The machine was renamed in the core: its old name is not found, so nothing is guessed.
        let renamed = vec![
            world_machine("m-host", "my-mac", Origin::Host, LinkState::Connected),
            world_machine("m-box", "box-two", Origin::Proxied, LinkState::Connected),
        ];
        assert!(!store.resolve_legacy(&resolver(&renamed)));
        assert_eq!(store.unresolved_machines(), ["box"]);
        // It comes back under its old name: now it is found, even though it is away.
        let back = vec![
            world_machine("m-host", "my-mac", Origin::Host, LinkState::Connected),
            world_machine("m-box", "box", Origin::Proxied, LinkState::Unreachable),
        ];
        assert!(store.resolve_legacy(&resolver(&back)));
        assert!(store.unresolved_machines().is_empty());
        assert!(store.data.machines.contains_key(&key_of("m-box")));
    }

    #[test]
    fn a_machine_found_after_its_key_was_used_is_merged_not_replaced() {
        let mut store = Store::empty(None);
        store.data = upgrade(version_1());
        let boxed = key_of("m-box");
        // Something wrote under the resolved key first: a new alias, and a card the old data does not have.
        let mut fresh = MachineData {
            alias: Some("New name".to_owned()),
            ..MachineData::default()
        };
        fresh.spaces.insert(
            "other".to_owned(),
            SpaceData {
                seen: 30,
                ..SpaceData::default()
            },
        );
        store.data.machines.insert(boxed.clone(), fresh);
        let world = vec![world_machine(
            "m-box",
            "box",
            Origin::Proxied,
            LinkState::Connected,
        )];
        assert!(store.resolve_legacy(&resolver(&world)));
        let merged = &store.data.machines[&boxed];
        // What was there stays; what the old entry kept fills the rest.
        assert_eq!(merged.alias.as_deref(), Some("New name"));
        assert!(merged.spaces.contains_key("other"));
        assert!(merged.spaces.contains_key("~"));
        assert_eq!(merged.space_order, ["~"]);
        assert!(!store.data.machines.contains_key("unresolved:box"));
    }

    #[test]
    fn a_pane_of_a_machine_whose_key_only_starts_alike_is_not_moved() {
        let mut store = Store::empty(None);
        let mut data = Data::default();
        // `box` and `box%7C2` (a name with a bar) never share a prefix once the parts are escaped.
        for address in ["box/t1", "box|2/t1"] {
            data.panes
                .insert(identity::legacy_pane_key(address), PaneData::default());
        }
        store.data = data;
        let world = vec![world_machine(
            "m-box",
            "box",
            Origin::Proxied,
            LinkState::Connected,
        )];
        assert!(store.resolve_legacy(&resolver(&world)));
        let keys: Vec<&String> = store.data.panes.keys().collect();
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(&&format!("{}|box/t1", key_of("m-box"))));
        assert!(keys.contains(&&identity::legacy_pane_key("box|2/t1")));
    }
}
