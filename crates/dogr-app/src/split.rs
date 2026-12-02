//! The split layout of a tab group: pure rules for a tree whose leaves are panes.
//!
//! The tree type itself ([`SplitNode`]) lives in the store, because the store keeps one tree per tab. This module
//! decides what the tree looks like when panes appear, go away or are split by hand, how small a part may become and
//! what a divider drag does to a ratio. Nothing here knows about the window, so every rule has a unit test.
use std::collections::HashSet;

use crate::store::{SplitDir, SplitNode};

/// The smallest a pane may become when a divider is dragged: width and height in pixels.
pub const MIN_LEAF: (f32, f32) = (160.0, 80.0);

/// The thickness of the line of a divider in pixels (it is drawn between the two parts and takes room from neither).
/// It is half the width of the focus ring (`RING` in `ui/terminal_area.rs`); the part of the pointer that can grab it
/// is wider, see `GRAB` there.
pub const DIVIDER: f32 = 2.0;

/// Which part of a split a step of a [`Path`] goes into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The left or upper part.
    First,
    /// The right or lower part.
    Second,
}

/// The way from the root of a tree to one of its splits: one step per split passed.
pub type Path = Vec<Side>;

/// The panes of a tree, from the first part to the second, depth first.
///
/// # Parameters
/// - `node`: the tree or subtree.
// TEST:split::tests[leaves_are_listed_depth_first]
pub fn leaves(node: &SplitNode) -> Vec<&str> {
    match node {
        SplitNode::Leaf { pane } => vec![pane.as_str()],
        SplitNode::Split { first, second, .. } => {
            let mut out = leaves(first);
            out.extend(leaves(second));
            out
        }
    }
}

/// The part of a tree a path leads to.
///
/// # Parameters
/// - `node`: the tree.
/// - `path`: the way, one step per split.
///
/// # Returns
/// The subtree; `None` when the way leaves the tree.
// TEST:split::tests[a_path_leads_to_a_subtree]
pub fn node_at<'a>(node: &'a SplitNode, path: &[Side]) -> Option<&'a SplitNode> {
    match (node, path.split_first()) {
        (_, None) => Some(node),
        (SplitNode::Split { first, second, .. }, Some((side, rest))) => match side {
            Side::First => node_at(first, rest),
            Side::Second => node_at(second, rest),
        },
        (SplitNode::Leaf { .. }, Some(_)) => None,
    }
}

/// One pane as a tree.
fn leaf(pane: &str) -> SplitNode {
    SplitNode::Leaf {
        pane: pane.to_owned(),
    }
}

/// Puts a pane to the right of a whole tree. The ratio gives every pane the same width when the tree was already
/// divided evenly, so a pane made elsewhere does not squeeze the others.
///
/// # Parameters
/// - `root`: the tree so far.
/// - `pane`: the pane to add.
fn add_right(root: SplitNode, pane: &str) -> SplitNode {
    let count = leaves(&root).len() as f32;
    SplitNode::Split {
        dir: SplitDir::Right,
        ratio: count / (count + 1.0),
        first: Box::new(root),
        second: Box::new(leaf(pane)),
    }
}

/// Removes every pane that is not in `keep` (or that appears a second time); a split that loses one side is replaced
/// by the other side.
///
/// # Parameters
/// - `node`: the tree or subtree.
/// - `keep`: the panes that exist.
/// - `seen`: the panes already met; a repeated pane is dropped.
fn prune(node: &SplitNode, keep: &HashSet<&str>, seen: &mut HashSet<String>) -> Option<SplitNode> {
    match node {
        SplitNode::Leaf { pane } => {
            if keep.contains(pane.as_str()) && seen.insert(pane.clone()) {
                Some(node.clone())
            } else {
                None
            }
        }
        SplitNode::Split {
            dir,
            ratio,
            first,
            second,
        } => match (prune(first, keep, seen), prune(second, keep, seen)) {
            (Some(a), Some(b)) => Some(SplitNode::Split {
                dir: *dir,
                ratio: *ratio,
                first: Box::new(a),
                second: Box::new(b),
            }),
            (Some(only), None) | (None, Some(only)) => Some(only),
            (None, None) => None,
        },
    }
}

/// Makes the stored tree of a tab match the panes the core lists for it: panes that are gone leave the tree (their
/// sibling takes the room), panes the tree does not know are added to the right of everything, and a tab with one
/// pane has no tree at all.
///
/// # Parameters
/// - `stored`: the tree kept for the tab, if any.
/// - `panes`: the addresses of the tab's panes, in the core's order.
///
/// # Returns
/// The tree to show and keep; `None` for fewer than two panes.
// TEST:split::tests[one_pane_has_no_tree, a_tab_without_a_tree_gets_its_panes_side_by_side, a_closed_pane_gives_its_room_to_its_sibling, an_unknown_pane_goes_to_the_right_of_everything, fitting_twice_changes_nothing, a_pane_named_twice_stays_once, a_stored_tree_survives_a_round_trip_through_json]
pub fn fit(stored: Option<&SplitNode>, panes: &[String]) -> Option<SplitNode> {
    if panes.len() < 2 {
        return None;
    }
    let keep: HashSet<&str> = panes.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut root = stored.and_then(|tree| prune(tree, &keep, &mut seen));
    // Panes the tree lacks, in the core's order.
    for pane in panes {
        if seen.contains(pane) {
            continue;
        }
        seen.insert(pane.clone());
        root = Some(match root {
            Some(tree) => add_right(tree, pane),
            None => leaf(pane),
        });
    }
    root
}

/// Replaces one pane of a tree by a split of that pane and a new one.
///
/// # Parameters
/// - `node`: the tree or subtree.
/// - `target`: the pane to split.
/// - `new`: the pane to put next to it.
/// - `dir`: the way the room is divided.
/// - `before`: whether the new pane takes the first part (left or above) instead of the second.
fn replace(
    node: SplitNode,
    target: &str,
    new: &str,
    dir: SplitDir,
    before: bool,
) -> (SplitNode, bool) {
    match node {
        SplitNode::Leaf { pane } if pane == target => {
            let (first, second) = if before {
                (leaf(new), SplitNode::Leaf { pane })
            } else {
                (SplitNode::Leaf { pane }, leaf(new))
            };
            (
                SplitNode::Split {
                    dir,
                    ratio: 0.5,
                    first: Box::new(first),
                    second: Box::new(second),
                },
                true,
            )
        }
        SplitNode::Leaf { .. } => (node, false),
        SplitNode::Split {
            dir: d,
            ratio,
            first,
            second,
        } => {
            let (first, done) = replace(*first, target, new, dir, before);
            let (second, done) = if done {
                (*second, true)
            } else {
                replace(*second, target, new, dir, before)
            };
            (
                SplitNode::Split {
                    dir: d,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                },
                done,
            )
        }
    }
}

/// The layout of a tab after the person split a pane: the new pane sits next to the pane that was split, taking half
/// of its room. The result is fitted to the panes the tab has now, so a pane that is not in the tab changes nothing.
///
/// # Parameters
/// - `stored`: the tree kept for the tab before the split, if any.
/// - `panes`: the addresses of the tab's panes now, the new one included.
/// - `target`: the pane that was split (the focused one).
/// - `new`: the pane the split made.
/// - `dir`: right (side by side) or down (one above the other).
///
/// # Returns
/// The new tree; `None` when the tab still has fewer than two panes.
// TEST:split::tests[splitting_a_single_pane_makes_two, splitting_a_leaf_inside_a_tree_keeps_the_rest, splitting_an_unknown_pane_adds_the_new_one_at_the_right, a_new_pane_already_in_the_tree_is_placed_once]
pub fn add_pane(
    stored: Option<&SplitNode>,
    panes: &[String],
    target: &str,
    new: &str,
    dir: SplitDir,
) -> Option<SplitNode> {
    add_pane_at(stored, panes, target, new, dir, false)
}

/// [`add_pane`] that can also put the new pane in front of the target (at its left, or above it): a floating terminal
/// that is added to the pane area goes to either side of the chosen pane.
///
/// # Parameters
/// - `stored`: the tree kept for the tab before the new pane, if any.
/// - `panes`: the addresses of the tab's panes now, the new one included.
/// - `target`: the pane the new one goes next to (the chosen one).
/// - `new`: the pane to place.
/// - `dir`: right (side by side) or down (one above the other).
/// - `before`: `true` puts the new pane first (left of the target for `Right`, above it for `Down`).
///
/// # Returns
/// The new tree; `None` when the tab still has fewer than two panes.
// TEST:split::tests[a_new_pane_can_go_before_the_target, a_new_pane_before_a_leaf_inside_a_tree_keeps_the_rest]
pub fn add_pane_at(
    stored: Option<&SplitNode>,
    panes: &[String],
    target: &str,
    new: &str,
    dir: SplitDir,
    before: bool,
) -> Option<SplitNode> {
    // The tree as it was before the new pane existed (also drops a leaf the new pane may have got by itself).
    let earlier: Vec<String> = panes.iter().filter(|p| *p != new).cloned().collect();
    let base = match fit(stored, &earlier) {
        Some(tree) => tree,
        None => leaf(earlier.first().map(String::as_str).unwrap_or(target)),
    };
    let (tree, found) = replace(base, target, new, dir, before);
    let tree = if found { tree } else { add_right(tree, new) };
    fit(Some(&tree), panes)
}

/// The pane that takes over the keyboard when the chosen pane was closed and it was one of several in its tab group: the
/// nearest one before it that is still there (the row above it in the card), and when nothing before it is left (it was
/// the first) the nearest one after it. Close one of a long split and the keyboard stays next to where it was, instead of
/// jumping to the front of the group.
///
/// # Parameters
/// - `order`: the addresses of the tab group's panes as they were before the pane closed, in the core's order.
/// - `gone`: the pane that closed.
/// - `alive`: the panes that still exist.
///
/// # Returns
/// The pane to choose; `None` when `gone` was not in the group or the group has no other pane left.
// TEST:split::tests[a_closed_pane_hands_the_keyboard_to_its_neighbour, a_closed_only_pane_hands_it_to_nobody]
pub fn near_sibling(order: &[String], gone: &str, alive: &HashSet<&str>) -> Option<String> {
    let at = order.iter().position(|p| p == gone)?;
    let lives = |p: &&String| p.as_str() != gone && alive.contains(p.as_str());
    // Walk backwards from the closed pane first, then forwards past it.
    order[..at]
        .iter()
        .rev()
        .find(lives)
        .or_else(|| order[at + 1..].iter().find(lives))
        .cloned()
}

/// Sets the share of one split.
///
/// # Parameters
/// - `node`: the tree.
/// - `path`: the way to the split.
/// - `ratio`: the new share of the first part; limited to 5 to 95 percent as a last guard (the divider drag has
///   already applied the real limits, see [`clamp_ratio`]).
///
/// # Returns
/// `true` when the split was found and the value was usable.
// TEST:split::tests[a_ratio_is_set_along_the_path, a_bad_path_or_ratio_changes_nothing]
pub fn set_ratio(node: &mut SplitNode, path: &[Side], ratio: f32) -> bool {
    if !ratio.is_finite() {
        return false;
    }
    match (node, path.split_first()) {
        (SplitNode::Split { ratio: r, .. }, None) => {
            *r = ratio.clamp(0.05, 0.95);
            true
        }
        (SplitNode::Split { first, second, .. }, Some((side, rest))) => match side {
            Side::First => set_ratio(first, rest, ratio),
            Side::Second => set_ratio(second, rest, ratio),
        },
        (SplitNode::Leaf { .. }, _) => false,
    }
}

/// Swaps the places of two panes: each takes the leaf the other had, so the shape of the tree and every ratio stay
/// where they are (a divider keeps its place, the panes move).
///
/// # Parameters
/// - `node`: the tree to change.
/// - `a`: one pane's address.
/// - `b`: the other pane's address.
///
/// # Returns
/// `true` when the two are different panes and both are in the tree (it was changed); `false` otherwise (nothing
/// changed).
// TEST:split::tests[two_panes_swap_places_and_nothing_else_moves, a_swap_with_itself_or_a_stranger_changes_nothing]
pub fn swap_leaves(node: &mut SplitNode, a: &str, b: &str) -> bool {
    let present = leaves(node);
    if a == b || !present.contains(&a) || !present.contains(&b) {
        return false;
    }
    rename_swapped(node, a, b);
    true
}

/// Renames the leaves `a` to `b` and `b` to `a`, all over the tree (the work of [`swap_leaves`] after its checks).
///
/// # Parameters
/// - `node`: the tree or subtree.
/// - `a`: one pane's address.
/// - `b`: the other pane's address.
fn rename_swapped(node: &mut SplitNode, a: &str, b: &str) {
    match node {
        SplitNode::Leaf { pane } => {
            if pane == a {
                *pane = b.to_owned();
            } else if pane == b {
                *pane = a.to_owned();
            }
        }
        SplitNode::Split { first, second, .. } => {
            rename_swapped(first, a, b);
            rename_swapped(second, a, b);
        }
    }
}

/// The smallest area a tree can be drawn in: every pane keeps [`MIN_LEAF`], and a divider sits between two parts.
///
/// # Parameters
/// - `node`: the tree or subtree.
///
/// # Returns
/// Width and height in pixels.
// TEST:split::tests[the_smallest_area_adds_up_along_the_split_direction]
pub fn min_size(node: &SplitNode) -> (f32, f32) {
    match node {
        SplitNode::Leaf { .. } => MIN_LEAF,
        SplitNode::Split {
            dir, first, second, ..
        } => {
            let (aw, ah) = min_size(first);
            let (bw, bh) = min_size(second);
            match dir {
                SplitDir::Right => (aw + DIVIDER + bw, ah.max(bh)),
                SplitDir::Down => (aw.max(bw), ah + DIVIDER + bh),
            }
        }
    }
}

/// Keeps a share inside what the two parts allow.
///
/// # Parameters
/// - `ratio`: the wanted share of the first part.
/// - `total`: the length of the area along the split, divider included.
/// - `first_min`: the smallest length of the first part.
/// - `second_min`: the smallest length of the second part.
///
/// # Returns
/// The share to use; one half when the area is too small for both minimums or the wanted value is not a number.
// TEST:split::tests[a_ratio_stays_between_the_two_minimums, a_too_small_area_splits_in_half]
pub fn clamp_ratio(ratio: f32, total: f32, first_min: f32, second_min: f32) -> f32 {
    let usable = total - DIVIDER;
    if !ratio.is_finite() || usable <= first_min + second_min {
        return 0.5;
    }
    ratio.clamp(first_min / usable, 1.0 - second_min / usable)
}

/// The share a divider drag asks for: where the divider's middle would be, as a part of the room the two parts share.
///
/// # Parameters
/// - `pointer`: the pointer position along the split, in window pixels.
/// - `origin`: where the area begins along the split, in window pixels.
/// - `total`: the length of the area along the split, divider included.
///
/// # Returns
/// The wanted share of the first part (not yet limited).
// TEST:split::tests[the_pointer_in_the_middle_asks_for_half]
pub fn ratio_at(pointer: f32, origin: f32, total: f32) -> f32 {
    let usable = (total - DIVIDER).max(1.0);
    (pointer - origin - DIVIDER / 2.0) / usable
}

#[cfg(test)]
mod tests {
    use super::{
        DIVIDER, MIN_LEAF, Side, add_pane, add_pane_at, clamp_ratio, fit, leaves, min_size,
        near_sibling, node_at, ratio_at, set_ratio, swap_leaves,
    };
    use crate::store::{SplitDir, SplitNode};
    use std::collections::HashSet;

    /// A leaf.
    fn l(pane: &str) -> SplitNode {
        SplitNode::Leaf { pane: pane.into() }
    }

    /// A split.
    fn s(dir: SplitDir, ratio: f32, first: SplitNode, second: SplitNode) -> SplitNode {
        SplitNode::Split {
            dir,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// Addresses from words.
    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn leaves_are_listed_depth_first() {
        let tree = s(
            SplitDir::Right,
            0.5,
            l("a"),
            s(SplitDir::Down, 0.5, l("b"), l("c")),
        );
        assert_eq!(leaves(&tree), ["a", "b", "c"]);
    }

    #[test]
    fn one_pane_has_no_tree() {
        assert!(fit(Some(&l("a")), &names(&["a"])).is_none());
        assert!(fit(None, &names(&[])).is_none());
    }

    #[test]
    fn a_tab_without_a_tree_gets_its_panes_side_by_side() {
        let tree = fit(None, &names(&["a", "b", "c"])).expect("three panes");
        assert_eq!(leaves(&tree), ["a", "b", "c"]);
        // Equal widths: the first split gives a half, the second two thirds to the pair on the left.
        let SplitNode::Split { dir, ratio, .. } = &tree else {
            panic!("a split");
        };
        assert_eq!(*dir, SplitDir::Right);
        assert!((ratio - 2.0 / 3.0).abs() < 1e-6);
    }

    #[test]
    fn a_closed_pane_gives_its_room_to_its_sibling() {
        let tree = s(
            SplitDir::Right,
            0.3,
            l("a"),
            s(SplitDir::Down, 0.4, l("b"), l("c")),
        );
        let fitted = fit(Some(&tree), &names(&["a", "c"])).expect("two panes");
        assert_eq!(fitted, s(SplitDir::Right, 0.3, l("a"), l("c")));
        // Closing the first pane of the outer split leaves the inner split whole.
        let fitted = fit(Some(&tree), &names(&["b", "c"])).expect("two panes");
        assert_eq!(fitted, s(SplitDir::Down, 0.4, l("b"), l("c")));
        // One pane left: no tree.
        assert!(fit(Some(&tree), &names(&["c"])).is_none());
    }

    #[test]
    fn an_unknown_pane_goes_to_the_right_of_everything() {
        let tree = s(SplitDir::Down, 0.5, l("a"), l("b"));
        let fitted = fit(Some(&tree), &names(&["a", "b", "x"])).expect("three panes");
        let SplitNode::Split {
            dir,
            ratio,
            first,
            second,
        } = fitted
        else {
            panic!("a split");
        };
        assert_eq!(dir, SplitDir::Right);
        assert!((ratio - 2.0 / 3.0).abs() < 1e-6);
        assert_eq!(*first, tree);
        assert_eq!(*second, l("x"));
    }

    #[test]
    fn fitting_twice_changes_nothing() {
        let tree = s(SplitDir::Down, 0.25, l("a"), l("b"));
        let panes = names(&["a", "b", "c"]);
        let once = fit(Some(&tree), &panes);
        assert_eq!(fit(once.as_ref(), &panes), once);
        // A tree that already matches is returned as it is.
        assert_eq!(fit(Some(&tree), &names(&["a", "b"])), Some(tree));
    }

    #[test]
    fn a_pane_named_twice_stays_once() {
        let tree = s(SplitDir::Right, 0.5, l("a"), l("a"));
        let fitted = fit(Some(&tree), &names(&["a", "b"])).expect("two panes");
        assert_eq!(leaves(&fitted), ["a", "b"]);
    }

    #[test]
    fn splitting_a_single_pane_makes_two() {
        let tree = add_pane(None, &names(&["a", "n"]), "a", "n", SplitDir::Down);
        assert_eq!(tree, Some(s(SplitDir::Down, 0.5, l("a"), l("n"))));
    }

    #[test]
    fn a_new_pane_can_go_before_the_target() {
        let tree = add_pane_at(None, &names(&["a", "n"]), "a", "n", SplitDir::Right, true);
        assert_eq!(tree, Some(s(SplitDir::Right, 0.5, l("n"), l("a"))));
    }

    #[test]
    fn a_new_pane_before_a_leaf_inside_a_tree_keeps_the_rest() {
        let tree = s(SplitDir::Right, 0.3, l("a"), l("b"));
        let after = add_pane_at(
            Some(&tree),
            &names(&["a", "b", "n"]),
            "b",
            "n",
            SplitDir::Right,
            true,
        );
        assert_eq!(
            after,
            Some(s(
                SplitDir::Right,
                0.3,
                l("a"),
                s(SplitDir::Right, 0.5, l("n"), l("b"))
            ))
        );
    }

    #[test]
    fn splitting_a_leaf_inside_a_tree_keeps_the_rest() {
        let tree = s(SplitDir::Right, 0.3, l("a"), l("b"));
        let after = add_pane(
            Some(&tree),
            &names(&["a", "b", "n"]),
            "b",
            "n",
            SplitDir::Down,
        );
        assert_eq!(
            after,
            Some(s(
                SplitDir::Right,
                0.3,
                l("a"),
                s(SplitDir::Down, 0.5, l("b"), l("n"))
            ))
        );
    }

    #[test]
    fn splitting_an_unknown_pane_adds_the_new_one_at_the_right() {
        let tree = s(SplitDir::Right, 0.5, l("a"), l("b"));
        let after = add_pane(
            Some(&tree),
            &names(&["a", "b", "n"]),
            "ghost",
            "n",
            SplitDir::Down,
        )
        .expect("three panes");
        assert_eq!(leaves(&after), ["a", "b", "n"]);
    }

    #[test]
    fn a_new_pane_already_in_the_tree_is_placed_once() {
        // The tree met the new pane first (it was added at the right); the split then puts it next to the target.
        let tree = s(
            SplitDir::Right,
            0.5,
            s(SplitDir::Right, 0.5, l("a"), l("b")),
            l("n"),
        );
        let after = add_pane(
            Some(&tree),
            &names(&["a", "b", "n"]),
            "a",
            "n",
            SplitDir::Down,
        )
        .expect("three panes");
        assert_eq!(
            after,
            s(
                SplitDir::Right,
                0.5,
                s(SplitDir::Down, 0.5, l("a"), l("n")),
                l("b")
            )
        );
    }

    #[test]
    fn a_closed_pane_hands_the_keyboard_to_its_neighbour() {
        let order = names(&["a", "b", "c", "d"]);
        // The one before it takes over: closing the last of four lands on the third, not on the first.
        let alive: HashSet<&str> = ["a", "b", "c"].into_iter().collect();
        assert_eq!(near_sibling(&order, "d", &alive), Some("c".to_owned()));
        let alive: HashSet<&str> = ["a", "c", "d"].into_iter().collect();
        assert_eq!(near_sibling(&order, "b", &alive), Some("a".to_owned()));
        // The first one has nothing before it: the one after it.
        let alive: HashSet<&str> = ["b", "c", "d"].into_iter().collect();
        assert_eq!(near_sibling(&order, "a", &alive), Some("b".to_owned()));
        // The one right before it is gone too: the nearest before that, then the ones after.
        let alive: HashSet<&str> = ["a", "d"].into_iter().collect();
        assert_eq!(near_sibling(&order, "c", &alive), Some("a".to_owned()));
        let alive: HashSet<&str> = ["c", "d"].into_iter().collect();
        assert_eq!(near_sibling(&order, "b", &alive), Some("c".to_owned()));
    }

    #[test]
    fn a_closed_only_pane_hands_it_to_nobody() {
        let order = names(&["a"]);
        let none: HashSet<&str> = HashSet::new();
        assert_eq!(near_sibling(&order, "a", &none), None);
        // A pane that was never in the group, and a pane that is still alive itself, are not "closed siblings".
        let alive: HashSet<&str> = ["a"].into_iter().collect();
        assert_eq!(near_sibling(&order, "x", &alive), None);
        assert_eq!(near_sibling(&order, "a", &alive), None);
    }

    #[test]
    fn a_path_leads_to_a_subtree() {
        let inner = s(SplitDir::Down, 0.5, l("b"), l("c"));
        let tree = s(SplitDir::Right, 0.5, l("a"), inner.clone());
        assert_eq!(node_at(&tree, &[]), Some(&tree));
        assert_eq!(node_at(&tree, &[Side::Second]), Some(&inner));
        assert_eq!(node_at(&tree, &[Side::Second, Side::First]), Some(&l("b")));
        assert_eq!(node_at(&tree, &[Side::First, Side::First]), None);
    }

    #[test]
    fn a_ratio_is_set_along_the_path() {
        let mut tree = s(
            SplitDir::Right,
            0.5,
            l("a"),
            s(SplitDir::Down, 0.5, l("b"), l("c")),
        );
        assert!(set_ratio(&mut tree, &[], 0.25));
        assert!(set_ratio(&mut tree, &[Side::Second], 0.75));
        assert_eq!(
            tree,
            s(
                SplitDir::Right,
                0.25,
                l("a"),
                s(SplitDir::Down, 0.75, l("b"), l("c"))
            )
        );
        // Wildly large values are held back.
        assert!(set_ratio(&mut tree, &[], 7.0));
        let SplitNode::Split { ratio, .. } = tree else {
            panic!("a split");
        };
        assert!((ratio - 0.95).abs() < 1e-6);
    }

    #[test]
    fn a_bad_path_or_ratio_changes_nothing() {
        let mut tree = s(SplitDir::Right, 0.5, l("a"), l("b"));
        let before = tree.clone();
        assert!(!set_ratio(&mut tree, &[Side::First], 0.3));
        assert!(!set_ratio(&mut tree, &[Side::First, Side::First], 0.3));
        assert!(!set_ratio(&mut tree, &[], f32::NAN));
        assert!(!set_ratio(&mut tree, &[], f32::INFINITY));
        assert_eq!(tree, before);
    }

    #[test]
    fn the_smallest_area_adds_up_along_the_split_direction() {
        assert_eq!(min_size(&l("a")), MIN_LEAF);
        let side = s(SplitDir::Right, 0.5, l("a"), l("b"));
        assert_eq!(min_size(&side), (2.0 * MIN_LEAF.0 + DIVIDER, MIN_LEAF.1));
        let both = s(SplitDir::Down, 0.5, side, l("c"));
        assert_eq!(
            min_size(&both),
            (2.0 * MIN_LEAF.0 + DIVIDER, 2.0 * MIN_LEAF.1 + DIVIDER)
        );
    }

    #[test]
    fn a_ratio_stays_between_the_two_minimums() {
        // 1004 pixels, 1000 usable; both parts need 160: the share lies between 0.16 and 0.84.
        let total = 1000.0 + DIVIDER;
        assert!((clamp_ratio(0.01, total, 160.0, 160.0) - 0.16).abs() < 1e-6);
        assert!((clamp_ratio(0.99, total, 160.0, 160.0) - 0.84).abs() < 1e-6);
        assert!((clamp_ratio(0.5, total, 160.0, 160.0) - 0.5).abs() < 1e-6);
        // A bigger minimum on one side moves the limit.
        assert!((clamp_ratio(0.1, total, 320.0, 160.0) - 0.32).abs() < 1e-6);
    }

    #[test]
    fn a_too_small_area_splits_in_half() {
        assert_eq!(clamp_ratio(0.1, 300.0, 160.0, 160.0), 0.5);
        assert_eq!(clamp_ratio(f32::NAN, 2000.0, 160.0, 160.0), 0.5);
    }

    #[test]
    fn the_pointer_in_the_middle_asks_for_half() {
        // An area from 100 to 1104: the middle is 602.
        assert!((ratio_at(602.0, 100.0, 1004.0) - 0.5).abs() < 1e-6);
        assert!(ratio_at(100.0, 100.0, 1004.0) < 0.01);
    }

    #[test]
    fn a_stored_tree_survives_a_round_trip_through_json() {
        let tree = s(
            SplitDir::Down,
            0.4,
            l("box/t1"),
            s(SplitDir::Right, 0.5, l("box/t2"), l("box/t3")),
        );
        let text = serde_json::to_string(&tree).expect("a tree has a text form");
        let back: SplitNode = serde_json::from_str(&text).expect("the text reads back");
        assert_eq!(back, tree);
        // The same panes, fitted again, give the same tree.
        let panes = names(&["box/t1", "box/t2", "box/t3"]);
        assert_eq!(fit(Some(&back), &panes), Some(tree));
    }

    #[test]
    fn two_panes_swap_places_and_nothing_else_moves() {
        // a | (b over c), with its own ratios.
        let mut tree = s(
            SplitDir::Right,
            0.3,
            l("a"),
            s(SplitDir::Down, 0.7, l("b"), l("c")),
        );
        assert!(swap_leaves(&mut tree, "a", "c"));
        assert_eq!(
            tree,
            s(
                SplitDir::Right,
                0.3,
                l("c"),
                s(SplitDir::Down, 0.7, l("b"), l("a")),
            )
        );
        // Asking in the other order is the same swap, and doing it twice puts everything back.
        assert!(swap_leaves(&mut tree, "a", "c"));
        assert_eq!(
            tree,
            s(
                SplitDir::Right,
                0.3,
                l("a"),
                s(SplitDir::Down, 0.7, l("b"), l("c")),
            )
        );
    }

    #[test]
    fn a_swap_with_itself_or_a_stranger_changes_nothing() {
        let before = s(SplitDir::Right, 0.5, l("a"), l("b"));
        let mut tree = before.clone();
        assert!(!swap_leaves(&mut tree, "a", "a"));
        assert!(!swap_leaves(&mut tree, "a", "zz"));
        assert!(!swap_leaves(&mut tree, "zz", "b"));
        assert!(!swap_leaves(&mut tree, "x", "y"));
        assert_eq!(tree, before);
        // A tree of one leaf has nobody to swap with.
        let mut alone = l("a");
        assert!(!swap_leaves(&mut alone, "a", "b"));
        assert_eq!(alone, l("a"));
    }
}
