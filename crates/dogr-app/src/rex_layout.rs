//! The layout of a Rex tab as the window draws it, and the rules that keep the window's picture and the server's apart
//! while an edit is on its way.
//!
//! With herdr-core the window owns the split layout of a tab (`workspace.json`, see [`crate::split`]). A Rex server owns
//! its layout itself: an edit is a call to the server (`dogr_shell::rex::RexLive::split_block` and its siblings), and the
//! result comes back through the watch as `Tab::layout`. The window keeps drawing from its own tree type
//! ([`SplitNode`]), so everything that draws, drags and swaps keeps working on one kind of tree; for a Rex tab that
//! tree is a copy of the server's, rewritten whenever a new world arrives.
//!
//! Between the person's gesture and the server's answer the window shows its own prediction (a divider follows the
//! pointer, a swap is seen at once). A [`Hold`] keeps the copy from overwriting the prediction until the server shows the
//! same layout, or for [`HOLD_LIFE`] at most, after which the server's picture wins. Nothing here knows about the window.
use std::time::{Duration, Instant};

use dogr_shell::{Axis, LayerKind, LayoutNode, Tab};

use crate::identity;
use crate::split::{self, Side};
use crate::store::{SplitDir, SplitNode};

/// How far two shares may differ and still be the same layout. The server's shares are whole thousandths and the
/// window's come from a pointer, so an exact comparison would never match.
const SAME_RATIO: f32 = 0.002;

/// How long the window keeps its own prediction of a layout while it waits for the server to show the same.
pub const HOLD_LIFE: Duration = Duration::from_secs(3);

/// The tiled layout of a Rex tab as the window's split tree.
///
/// Panes of floating layers are not in it; the window's fitting rules (`split::fit`) put them next to everything else.
///
/// # Parameters
/// - `tab`: a tab of a Rex server's machine.
///
/// # Returns
/// The tree, with a pane's key (`identity::pane_key`) at each leaf; `None` for a tab that has no layout or no tiled
/// layer with a tree.
// TEST:rex_layout::tests[a_tiled_layer_becomes_a_split_tree, shares_and_directions_are_kept, a_tab_without_a_tiled_tree_has_none]
pub fn tree_of(tab: &Tab) -> Option<SplitNode> {
    let layer = tab
        .layout
        .as_ref()?
        .layers
        .iter()
        .find(|layer| layer.kind == LayerKind::Tiled)?;
    layer.tree.as_ref().map(convert)
}

/// One node of the library's tree as a node of the window's tree.
///
/// # Parameters
/// - `node`: the library's node.
fn convert(node: &LayoutNode) -> SplitNode {
    match node {
        LayoutNode::Pane { pane } => SplitNode::Leaf {
            pane: identity::pane_key(pane),
        },
        LayoutNode::Split {
            axis,
            first_permille,
            first,
            second,
        } => SplitNode::Split {
            dir: dir_of(*axis),
            ratio: f32::from(*first_permille) / 1000.0,
            first: Box::new(convert(first)),
            second: Box::new(convert(second)),
        },
    }
}

/// The window's name for a direction of the library.
///
/// # Parameters
/// - `axis`: the library's direction.
// TEST:rex_layout::tests[shares_and_directions_are_kept]
pub fn dir_of(axis: Axis) -> SplitDir {
    match axis {
        Axis::Horizontal => SplitDir::Right,
        Axis::Vertical => SplitDir::Down,
    }
}

/// The library's name for a direction of the window.
///
/// # Parameters
/// - `dir`: the window's direction.
// TEST:rex_layout::tests[shares_and_directions_are_kept]
pub fn axis_of(dir: SplitDir) -> Axis {
    match dir {
        SplitDir::Right => Axis::Horizontal,
        SplitDir::Down => Axis::Vertical,
    }
}

/// Whether two trees show the same layout: the same panes in the same places, divided the same way, with shares that
/// differ by no more than a thousandth or two.
///
/// # Parameters
/// - `a`: one tree.
/// - `b`: the other.
// TEST:rex_layout::tests[trees_are_the_same_when_only_the_shares_differ_a_little, trees_differ_in_panes_directions_and_shares]
pub fn same_shape(a: &SplitNode, b: &SplitNode) -> bool {
    match (a, b) {
        (SplitNode::Leaf { pane: x }, SplitNode::Leaf { pane: y }) => x == y,
        (
            SplitNode::Split {
                dir: d1,
                ratio: r1,
                first: f1,
                second: s1,
            },
            SplitNode::Split {
                dir: d2,
                ratio: r2,
                first: f2,
                second: s2,
            },
        ) => d1 == d2 && (r1 - r2).abs() <= SAME_RATIO && same_shape(f1, f2) && same_shape(s1, s2),
        _ => false,
    }
}

/// A border between two parts of a split, named the way the server wants it: one pane on each side.
#[derive(Clone, Debug, PartialEq)]
pub struct Border {
    /// The direction of the split the border belongs to.
    pub axis: Axis,
    /// A pane on the left or upper side, by key.
    pub before: String,
    /// A pane on the right or lower side, by key.
    pub after: String,
    /// The share the left or upper side has.
    pub ratio: f32,
}

impl Border {
    /// Whether both panes are in a tree (the server's own tiled tree, to know it can find the border).
    ///
    /// # Parameters
    /// - `tree`: the tree to look in.
    // TEST:rex_layout::tests[a_border_is_named_by_the_first_pane_of_each_side]
    pub fn is_in(&self, tree: &SplitNode) -> bool {
        let panes = split::leaves(tree);
        panes.contains(&self.before.as_str()) && panes.contains(&self.after.as_str())
    }
}

/// The border of the split a divider belongs to, as the server names it.
///
/// The server takes the innermost split of the direction that has the first pane on its first side and the second pane
/// on its second side. The first pane of each side of the split at `path` is such a pair, and no other split can have
/// both of them on different sides, so the pair names exactly this split.
///
/// # Parameters
/// - `tree`: the window's tree.
/// - `path`: the way to the split (the divider's [`split::Path`]).
///
/// # Returns
/// `None` when the path does not end at a split.
// TEST:rex_layout::tests[a_border_is_named_by_the_first_pane_of_each_side]
pub fn border_at(tree: &SplitNode, path: &[Side]) -> Option<Border> {
    let SplitNode::Split {
        dir,
        ratio,
        first,
        second,
    } = split::node_at(tree, path)?
    else {
        return None;
    };
    Some(Border {
        axis: axis_of(*dir),
        before: (*split::leaves(first).first()?).to_owned(),
        after: (*split::leaves(second).first()?).to_owned(),
        ratio: *ratio,
    })
}

/// The layout of a Rex tab the window draws now.
///
/// # Parameters
/// - `kept`: the window's own tree, fitted to the tab's panes (what it drew before, or what the person's gesture made).
/// - `server`: the server's tree, fitted to the same panes; `None` when the server gave the tab no tiled tree.
/// - `waiting`: whether the window still expects the server to show a layout it asked for ([`Hold::over`] is false).
///
/// # Returns
/// The window's own tree while it waits or the server has none; else the server's.
// TEST:rex_layout::tests[the_servers_layout_wins_unless_the_window_waits_or_it_has_none]
pub fn drawn(
    kept: Option<SplitNode>,
    server: Option<SplitNode>,
    waiting: bool,
) -> Option<SplitNode> {
    if waiting { kept } else { server.or(kept) }
}

/// The window's prediction of a layout, kept until the server shows the same.
#[derive(Clone, Debug)]
pub struct Hold {
    /// The layout the window expects the server to arrive at.
    expected: SplitNode,
    /// When the window last asked for it (a divider that is still moving asks again at every step).
    since: Instant,
}

impl Hold {
    /// Starts holding a prediction.
    ///
    /// # Parameters
    /// - `expected`: the layout the window expects.
    /// - `now`: the time of the gesture.
    pub fn new(expected: SplitNode, now: Instant) -> Hold {
        Hold {
            expected,
            since: now,
        }
    }

    /// Whether the window may let go of its prediction: the server shows the same layout, or the wait is over (a call
    /// that failed, or a server that arrived somewhere else, ends with the server's picture).
    ///
    /// # Parameters
    /// - `server`: the server's tree for the tab, fitted to the tab's panes the same way the window fits its own.
    /// - `now`: the time of the check.
    // TEST:rex_layout::tests[a_hold_ends_when_the_server_agrees_or_after_its_life]
    pub fn over(&self, server: Option<&SplitNode>, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= HOLD_LIFE
            || server.is_some_and(|tree| same_shape(tree, &self.expected))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{machine_id, tab};
    use dogr_shell::{Layer, Layout, PaneId};

    /// A leaf of the library's tree for a pane of the machine `box`.
    fn node(native: &str) -> LayoutNode {
        LayoutNode::Pane {
            pane: PaneId::new(machine_id("box"), native),
        }
    }

    /// A split of the library's tree.
    fn split_of(axis: Axis, permille: u16, first: LayoutNode, second: LayoutNode) -> LayoutNode {
        LayoutNode::Split {
            axis,
            first_permille: permille,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// A tab whose layout has these layers.
    fn tab_with(layers: Vec<Layer>) -> Tab {
        let mut tab = tab("tab", vec![]);
        tab.layout = Some(Layout { layers });
        tab
    }

    /// A tiled layer with a tree.
    fn tiled(tree: LayoutNode) -> Layer {
        Layer {
            kind: LayerKind::Tiled,
            minimized: false,
            zoomed: None,
            bounds: None,
            tree: Some(tree),
        }
    }

    /// The window's key of a pane of the machine `box`.
    fn key(native: &str) -> String {
        crate::testing::pane_key("box", native)
    }

    /// A leaf of the window's tree.
    fn leaf(native: &str) -> SplitNode {
        SplitNode::Leaf { pane: key(native) }
    }

    /// A split of the window's tree.
    fn cut(dir: SplitDir, ratio: f32, first: SplitNode, second: SplitNode) -> SplitNode {
        SplitNode::Split {
            dir,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    #[test]
    fn a_tiled_layer_becomes_a_split_tree() {
        let tab = tab_with(vec![tiled(split_of(
            Axis::Horizontal,
            500,
            node("b1"),
            split_of(Axis::Vertical, 300, node("b2"), node("b3")),
        ))]);
        assert_eq!(
            tree_of(&tab),
            Some(cut(
                SplitDir::Right,
                0.5,
                leaf("b1"),
                cut(SplitDir::Down, 0.3, leaf("b2"), leaf("b3"))
            ))
        );
    }

    #[test]
    fn shares_and_directions_are_kept() {
        assert_eq!(dir_of(Axis::Horizontal), SplitDir::Right);
        assert_eq!(dir_of(Axis::Vertical), SplitDir::Down);
        assert_eq!(axis_of(SplitDir::Right), Axis::Horizontal);
        assert_eq!(axis_of(SplitDir::Down), Axis::Vertical);
        let tab = tab_with(vec![tiled(split_of(
            Axis::Vertical,
            125,
            node("b1"),
            node("b2"),
        ))]);
        let Some(SplitNode::Split { dir, ratio, .. }) = tree_of(&tab) else {
            panic!("a split");
        };
        assert_eq!(dir, SplitDir::Down);
        assert!((ratio - 0.125).abs() < f32::EPSILON);
    }

    #[test]
    fn a_tab_without_a_tiled_tree_has_none() {
        // No layout at all (a tab of herdr-core).
        assert_eq!(tree_of(&tab("tab", vec![])), None);
        // Only a floating layer, and a tiled layer that holds nothing.
        let floating = Layer {
            kind: LayerKind::Floating,
            ..tiled(node("b1"))
        };
        let empty = Layer {
            tree: None,
            ..tiled(node("b1"))
        };
        assert_eq!(tree_of(&tab_with(vec![floating.clone()])), None);
        assert_eq!(tree_of(&tab_with(vec![empty])), None);
        // The tiled layer is found when a floating one comes first.
        let tab = tab_with(vec![floating, tiled(node("b2"))]);
        assert_eq!(tree_of(&tab), Some(leaf("b2")));
    }

    #[test]
    fn trees_are_the_same_when_only_the_shares_differ_a_little() {
        let a = cut(SplitDir::Right, 0.5, leaf("b1"), leaf("b2"));
        let b = cut(SplitDir::Right, 0.501, leaf("b1"), leaf("b2"));
        assert!(same_shape(&a, &b));
        assert!(same_shape(&a, &a));
    }

    #[test]
    fn trees_differ_in_panes_directions_and_shares() {
        let a = cut(SplitDir::Right, 0.5, leaf("b1"), leaf("b2"));
        // Another share.
        assert!(!same_shape(
            &a,
            &cut(SplitDir::Right, 0.6, leaf("b1"), leaf("b2"))
        ));
        // Another direction.
        assert!(!same_shape(
            &a,
            &cut(SplitDir::Down, 0.5, leaf("b1"), leaf("b2"))
        ));
        // The same panes in the other order (a swap).
        assert!(!same_shape(
            &a,
            &cut(SplitDir::Right, 0.5, leaf("b2"), leaf("b1"))
        ));
        // A pane against a split.
        assert!(!same_shape(&leaf("b1"), &a));
    }

    #[test]
    fn a_border_is_named_by_the_first_pane_of_each_side() {
        // H(b1, V(b2, b3)): the left-right border is b1 | b2, the top-bottom one is b2 | b3.
        let tree = cut(
            SplitDir::Right,
            0.4,
            leaf("b1"),
            cut(SplitDir::Down, 0.3, leaf("b2"), leaf("b3")),
        );
        let outer = border_at(&tree, &[]).unwrap();
        assert_eq!(
            outer,
            Border {
                axis: Axis::Horizontal,
                before: key("b1"),
                after: key("b2"),
                ratio: 0.4
            }
        );
        let inner = border_at(&tree, &[Side::Second]).unwrap();
        assert_eq!(inner.axis, Axis::Vertical);
        assert_eq!(
            (inner.before.as_str(), inner.after.as_str()),
            (key("b2").as_str(), key("b3").as_str())
        );
        // A leaf, and a way that leaves the tree, have no border.
        assert_eq!(border_at(&tree, &[Side::First]), None);
        assert_eq!(border_at(&tree, &[Side::Second, Side::Second]), None);
        // The server can find the border only when both panes are in its tree.
        let server = cut(SplitDir::Right, 0.4, leaf("b1"), leaf("b2"));
        assert!(outer.is_in(&server));
        assert!(!inner.is_in(&server));
    }

    #[test]
    fn a_hold_ends_when_the_server_agrees_or_after_its_life() {
        let start = Instant::now();
        let expected = cut(SplitDir::Right, 0.7, leaf("b1"), leaf("b2"));
        let hold = Hold::new(expected.clone(), start);
        let before = cut(SplitDir::Right, 0.5, leaf("b1"), leaf("b2"));
        // The server still shows the old layout: the window keeps its own.
        assert!(!hold.over(Some(&before), start + Duration::from_millis(500)));
        assert!(!hold.over(None, start + Duration::from_millis(500)));
        // The server shows the layout that was asked for (a thousandth off is the same).
        let close = cut(SplitDir::Right, 0.699, leaf("b1"), leaf("b2"));
        assert!(hold.over(Some(&close), start + Duration::from_millis(500)));
        // A server that never arrives there loses the window's patience.
        assert!(hold.over(Some(&before), start + HOLD_LIFE));
    }

    #[test]
    fn the_servers_layout_wins_unless_the_window_waits_or_it_has_none() {
        let mine = cut(SplitDir::Right, 0.7, leaf("b1"), leaf("b2"));
        let theirs = cut(SplitDir::Right, 0.5, leaf("b1"), leaf("b2"));
        // Nothing asked for: the server's picture is the one drawn.
        assert_eq!(
            drawn(Some(mine.clone()), Some(theirs.clone()), false),
            Some(theirs.clone())
        );
        // A gesture on its way to the server: the window's own picture stands.
        assert_eq!(
            drawn(Some(mine.clone()), Some(theirs.clone()), true),
            Some(mine.clone())
        );
        // A tab the server gave no tree for keeps what the window had.
        assert_eq!(drawn(Some(mine.clone()), None, false), Some(mine));
        assert_eq!(drawn(None, None, false), None);
    }
}
