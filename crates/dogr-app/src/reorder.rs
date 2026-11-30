//! Moving cards and tab groups by hand: what can be carried, where it may land, and what the new order is.
//!
//! The order is only Dogr's own (the store); herdr-core is never asked to move anything. Everything here is plain data
//! and pure functions, so the rules are tested without a window. The drawing and the pointer handling are in
//! `ui/spaces_area.rs`.

use std::rc::Rc;

use crate::groups::SpaceKey;
use crate::store::Store;

/// The list an item is moved inside. An item can only land in the list it came from: a tab group never leaves its card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Container {
    /// The first-level cards of a machine (keys are space ids).
    Machine,
    /// The first-level cards of a group of machines, across all of them (keys are [`SpaceKey::token`] texts, because space
    /// ids repeat between machines; the value is the group's id, which also stands in for the machine in [`Carried`] and
    /// [`may_land`]).
    Group(String),
    /// The tab groups and worktrees inside one card (keys are `tab:<id>` and `worktree:<id>`); the value is the space id.
    Card(String),
}

/// What a press-and-drag carries. It lives as long as the drag does (it is the payload of the engine's drag).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    /// The machine's key in the store.
    pub machine: String,
    /// The list the item came from.
    pub container: Container,
    /// The item's key in that list.
    pub key: String,
    /// The text of the small picture that follows the pointer.
    pub label: String,
}

/// Where the carried item would land if it were dropped now: before or after one of its neighbours.
///
/// It holds everything the drop needs, because the engine hands a drop to the innermost element under the pointer (a pane
/// group or a worktree inside the card whose line is showing), not to the neighbour that drew the line: whoever hears
/// the drop makes the move this describes (see [`drop_order`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Over {
    /// The machine's key in the store (or the group's id for a merged list).
    pub machine: String,
    /// The list the neighbour is in.
    pub container: Container,
    /// The neighbour's key.
    pub key: String,
    /// The keys of the whole list in the order they are drawn now.
    pub siblings: Rc<Vec<String>>,
    /// Whether the item goes after the neighbour (the pointer is in its lower half).
    pub after: bool,
}

/// Whether the pointer is in the lower half of a box.
///
/// # Parameters
/// - `y`: the pointer's vertical position.
/// - `top`: the box's top edge.
/// - `height`: the box's height.
// TEST:reorder[the_lower_half_counts_as_after]
pub fn after_middle(y: f32, top: f32, height: f32) -> bool {
    y >= top + height / 2.0
}

/// The order after an item is moved before or after a neighbour.
///
/// # Parameters
/// - `order`: the keys as they are drawn now.
/// - `item`: the key that is moved.
/// - `target`: the neighbour it lands next to.
/// - `after`: whether it lands after the neighbour (else before).
///
/// # Returns
/// The new order, or `None` when nothing would change (the item is its own neighbour, a key is not in the list, or it
/// already sits there).
// TEST:reorder[an_item_lands_before_or_after_its_neighbour, a_move_that_changes_nothing_is_none, unknown_keys_move_nothing]
pub fn moved(order: &[String], item: &str, target: &str, after: bool) -> Option<Vec<String>> {
    if item == target || !order.iter().any(|k| k == item) || !order.iter().any(|k| k == target) {
        return None;
    }
    let mut next: Vec<String> = order.iter().filter(|k| *k != item).cloned().collect();
    // The neighbour is still in the list (it is not the item), so the position is found.
    let at = next.iter().position(|k| k == target)? + usize::from(after);
    next.insert(at, item.to_owned());
    (next != order).then_some(next)
}

/// Whether the pointer is in a neighbour's drop zone: the neighbour's own box plus half of the gap to the next one on
/// each side, so the lower half of one card and the upper half of the next are one continuous area (there is no dead
/// strip between two cards where a drop does nothing).
///
/// # Parameters
/// - `y`: the pointer's vertical position.
/// - `top`: the box's top edge.
/// - `height`: the box's height.
/// - `reach`: how far the zone reaches beyond the box on each side (half of the gap).
// TEST:reorder[the_zone_of_a_card_reaches_into_the_gap]
pub fn in_zone(y: f32, top: f32, height: f32, reach: f32) -> bool {
    y >= top - reach && y < top + height + reach
}

/// The new order a drop of `carried` would make where the line `over` is.
///
/// # Parameters
/// - `carried`: what is dropped.
/// - `over`: where the line showed it would land.
///
/// # Returns
/// The new order of the list, or `None` when the item may not land there (another list) or nothing would change.
// TEST:reorder[a_drop_makes_the_move_the_line_showed]
pub fn drop_order(carried: &Carried, over: &Over) -> Option<Vec<String>> {
    if !may_land(carried, &over.machine, &over.container) {
        return None;
    }
    moved(&over.siblings, &carried.key, &over.key, over.after)
}

/// Whether a drop of `carried` next to a neighbour of `container` is allowed.
///
/// # Parameters
/// - `carried`: what is in the air.
/// - `machine`: the machine of the neighbour.
/// - `container`: the list of the neighbour.
// TEST:reorder[an_item_only_lands_in_its_own_list]
pub fn may_land(carried: &Carried, machine: &str, container: &Container) -> bool {
    carried.machine == machine && carried.container == *container
}

/// Saves a new order of one list.
///
/// # Parameters
/// - `store`: Dogr's own storage.
/// - `machine`: the machine's key.
/// - `container`: the list that changed.
/// - `order`: every key of the list in the new order.
/// - `now`: the current time in seconds (the store keeps when a space was last touched).
// TEST:reorder[a_saved_order_is_read_back_by_the_builder]
pub fn save(store: &mut Store, machine: &str, container: &Container, order: Vec<String>, now: u64) {
    match container {
        Container::Machine => store.set_space_order(machine, order),
        // The drawn order of the whole group; cards of machines that are not shown keep their old place at the end.
        Container::Group(id) => {
            let drawn: Vec<SpaceKey> = order
                .iter()
                .filter_map(|t| SpaceKey::from_token(t))
                .collect();
            store.change_listing(id, |listing| listing.place(drawn));
        }
        Container::Card(space) => store.set_tab_order(machine, space, order, now),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Carried, Container, Over, after_middle, drop_order, in_zone, may_land, moved, save,
    };
    use crate::groups::{ALL_ID, SpaceKey};
    use crate::store::Store;
    use crate::workspaces::{tab_key, worktree_key};
    use std::rc::Rc;

    fn keys(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_lower_half_counts_as_after() {
        assert!(!after_middle(10.0, 0.0, 40.0));
        assert!(after_middle(20.0, 0.0, 40.0));
        assert!(after_middle(39.0, 0.0, 40.0));
    }

    #[test]
    fn the_zone_of_a_card_reaches_into_the_gap() {
        // A card 100 px tall at y 50, with 8 px between cards: the zone reaches 4 px to each side.
        assert!(in_zone(46.0, 50.0, 100.0, 4.0));
        assert!(in_zone(153.9, 50.0, 100.0, 4.0));
        assert!(!in_zone(45.0, 50.0, 100.0, 4.0));
        assert!(!in_zone(154.0, 50.0, 100.0, 4.0));
        // The gap between two cards belongs to exactly one of them half and half.
        let (first, second) = ((0.0, 100.0), (108.0, 100.0));
        for y in [100.0, 103.9, 104.0, 107.9] {
            let a = in_zone(y, first.0, first.1, 4.0);
            let b = in_zone(y, second.0, second.1, 4.0);
            assert!(a != b, "y {y} must be in exactly one zone");
        }
    }

    #[test]
    fn a_drop_makes_the_move_the_line_showed() {
        let siblings = Rc::new(keys(&["a", "b", "c"]));
        let carried = Carried {
            machine: "box".into(),
            container: Container::Machine,
            key: "a".into(),
            label: "a".into(),
        };
        let line = |container: Container, key: &str, after: bool| Over {
            machine: "box".into(),
            container,
            key: key.into(),
            siblings: Rc::clone(&siblings),
            after,
        };
        // After the second card: a goes between b and c.
        assert_eq!(
            drop_order(&carried, &line(Container::Machine, "b", true)),
            Some(keys(&["b", "a", "c"]))
        );
        // A line of another list, or one that changes nothing, makes no move.
        assert_eq!(
            drop_order(&carried, &line(Container::Card("x".into()), "b", true)),
            None
        );
        assert_eq!(
            drop_order(&carried, &line(Container::Machine, "b", false)),
            None
        );
    }

    #[test]
    fn an_item_lands_before_or_after_its_neighbour() {
        let order = keys(&["a", "b", "c", "d"]);
        assert_eq!(
            moved(&order, "d", "b", false),
            Some(keys(&["a", "d", "b", "c"]))
        );
        assert_eq!(
            moved(&order, "a", "c", true),
            Some(keys(&["b", "c", "a", "d"]))
        );
        assert_eq!(
            moved(&order, "a", "d", true),
            Some(keys(&["b", "c", "d", "a"]))
        );
        assert_eq!(
            moved(&order, "d", "a", false),
            Some(keys(&["d", "a", "b", "c"]))
        );
    }

    #[test]
    fn a_move_that_changes_nothing_is_none() {
        let order = keys(&["a", "b", "c"]);
        // Onto itself, just before the next one, just after the previous one.
        assert_eq!(moved(&order, "b", "b", true), None);
        assert_eq!(moved(&order, "a", "b", false), None);
        assert_eq!(moved(&order, "b", "a", true), None);
        assert_eq!(moved(&order, "c", "b", true), None);
    }

    #[test]
    fn unknown_keys_move_nothing() {
        let order = keys(&["a", "b"]);
        assert_eq!(moved(&order, "x", "a", false), None);
        assert_eq!(moved(&order, "a", "x", false), None);
        assert_eq!(moved(&[], "a", "b", false), None);
    }

    #[test]
    fn an_item_only_lands_in_its_own_list() {
        let carried = Carried {
            machine: "box".into(),
            container: Container::Card("sp1".into()),
            key: tab_key("t1"),
            label: "tab".into(),
        };
        assert!(may_land(&carried, "box", &Container::Card("sp1".into())));
        // Another card, the first level, or another machine are all refused.
        assert!(!may_land(&carried, "box", &Container::Card("sp2".into())));
        assert!(!may_land(&carried, "box", &Container::Machine));
        assert!(!may_land(&carried, "other", &Container::Card("sp1".into())));
    }

    #[test]
    fn cards_of_a_group_are_moved_across_machines_by_their_tokens() {
        let mut store = Store::default();
        // The same space id on two machines: the token tells them apart.
        let (here, there) = (SpaceKey::new("", "sp1"), SpaceKey::new("box", "sp1"));
        let drawn = keys(&[&here.token(), &there.token()]);
        let order = moved(&drawn, &there.token(), &here.token(), false).expect("a move");
        let container = Container::Group(ALL_ID.into());
        save(&mut store, ALL_ID, &container, order, 1000);
        assert_eq!(store.listing(ALL_ID).order, vec![there.clone(), here]);

        // A card of a group lands only in that group's list, never on a machine's own first level.
        let carried = Carried {
            machine: ALL_ID.into(),
            container: container.clone(),
            key: there.token(),
            label: "card".into(),
        };
        assert!(may_land(&carried, ALL_ID, &container));
        assert!(!may_land(&carried, ALL_ID, &Container::Machine));
        assert!(!may_land(
            &carried,
            "other",
            &Container::Group("other".into())
        ));
    }

    #[test]
    fn a_saved_order_is_read_back_by_the_builder() {
        let mut store = Store::default();
        let spaces = keys(&["a", "b", "c"]);
        let order = moved(&spaces, "c", "a", false).expect("a move");
        save(&mut store, "box", &Container::Machine, order, 1000);
        assert_eq!(store.space_order("box", &spaces), keys(&["c", "a", "b"]));

        // Tab groups and worktrees of a card share one list, with their own keys.
        let present = vec![tab_key("t1"), worktree_key("w1"), tab_key("t2")];
        let order = moved(&present, &tab_key("t2"), &tab_key("t1"), false).expect("a move");
        save(
            &mut store,
            "box",
            &Container::Card("sp1".into()),
            order,
            1000,
        );
        assert_eq!(
            store.tab_order("box", "sp1", &present),
            vec![tab_key("t2"), tab_key("t1"), worktree_key("w1")]
        );
    }
}
