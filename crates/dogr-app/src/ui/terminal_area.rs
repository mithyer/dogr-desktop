//! The terminal column of the main window (step G8 of `docs/design.md`).
//!
//! The column has a thin bar (the quick-command buttons, and the window's own corner when this column is the first one
//! drawn) and, below it, the terminals of the chosen tab group. One pane fills the column; several panes are
//! drawn as a split layout: a binary tree whose leaves are panes and whose nodes divide their room side by side or one
//! above the other, with a draggable divider between the parts. Every pane of the tab group is attached at once, and the
//! one that was clicked last (or chosen in the workspaces column) has the keyboard and a ring in the accent colour.
//!
//! What the tree looks like after panes come and go, how small a part may become and what a divider drag asks for are
//! the pure rules of [`crate::split`]; this file draws the tree, wires the pointer and keeps the stored layouts in step
//! with the panes the core lists. It is a child module of `ui` so that it can reach the private fields of [`DogrApp`].
// TEST:split::tests (the rules); drawing and dragging are checked in a window (see docs/design.md, "As built in G8")
use super::float_area::FloatKind;
use super::*;
use crate::history_io::{self, HistoryRead};
use crate::read_source::{LocalSource, RemoteSource};
use crate::rex_layout;
use crate::size_note;
use crate::split::{self, DIVIDER, Path, Side};
use crate::store::{SplitDir, SplitNode};
use dogr_hc::git;
use dogr_term::paste::Refusal;
use dogr_term::read_pictures::{self, PictureSource};
use dogr_term::view::CopyNote;
use gpui_kit::component::Disableable as _;
use std::time::{Duration, Instant};

/// How long a split waits for its new pane to show up in the world before it is forgotten.
const PENDING_LIFE: Duration = Duration::from_secs(15);

/// The width in pixels of the ring that wraps the focused pane on all four sides. The ring is always laid out, in the
/// accent colour for the focused pane and invisible for the others, so the screens do not shift when the focus moves.
/// The engine only offers fixed border steps, so `leaf_view` writes `border_1`.
const RING: f32 = 1.0;

/// The width in pixels of the empty space between the edge of a pane's box (where the divider's line or the edge of the
/// column is) and its ring.
const GAP: f32 = 3.0;

// TEST:compile-time (a pane keeps 4 px at each side, twice the divider's line, as before the ring was thinned; the ring is the 1 px step `leaf_view` writes)
const _: () = assert!(RING + GAP == 2.0 * DIVIDER && RING == 1.0);

/// The width in pixels of the strip of a divider that the pointer can grab: the thin line and the gap beside it on each
/// side (the strip must stay inside the gap, so a press on it never reaches a pane's own box).
const GRAB: f32 = DIVIDER + 2.0 * GAP;

/// The height in pixels of the line on top of every pane (folder and branch).
const PANE_HEAD: f32 = 22.0;
/// The height in pixels of the pill of buttons at the right end of that line: it shows while the pointer is on the
/// line (the buttons act on the pane the line belongs to).
const HEAD_BUTTON: f32 = 20.0;
/// The side in pixels of one button in that pill (the pill's own 1 px border takes the rest of [`HEAD_BUTTON`]).
const TOOL_SIDE: f32 = 18.0;
/// The least width in pixels the branch keeps on that line (about eight letters) when the folder needs the room.
const BRANCH_MIN: f32 = 56.0;
/// The width in pixels of the menu a right click on a pane opens (up to five buttons, one above the other; the German and
/// Russian names of the splits are the longest).
pub(super) const PANE_MENU_WIDTH: f32 = 190.0;
/// The width in pixels of the menu a right click on a quick terminal opens ("Hide", "Add to right", "Add to left" and
/// "Close"): its rows are longer than the others, in some languages much longer.
pub(super) const QUICK_MENU_WIDTH: f32 = 200.0;
/// How opaque the accent is over a pane that waits to be picked for a swap, at rest and under the pointer, and over
/// the pane the swap started from.
const PICK_REST: f32 = 0.06;
const PICK_HOVER: f32 = 0.18;
const PICK_SOURCE: f32 = 0.22;
/// How opaque the fill of that line is: half, so the screen's own background shows through a little (the owner's
/// choice of 2026-11-28).
const PANE_HEAD_FILL: f32 = 0.5;
/// How long the "Copied" note stays at the bottom of a pane after text was copied.
const COPIED_SHOW: Duration = Duration::from_millis(1600);
/// How long a note about a refused paste stays: it is a sentence to read, so it stays longer than "Copied".
pub(super) const REFUSED_SHOW: Duration = Duration::from_millis(4000);
/// The longest the "Sending the file" note stays when no end of the sending is heard (it ends with the sending).
const SENDING_SHOW: Duration = Duration::from_secs(90);
/// The text key of the note that tells a file is being sent to another machine.
const SENDING_KEY: &str = "desktop.paste.sending";
/// The gap between the "Copied" note and the bottom edge of the pane's screen, in points at 100 %.
const COPIED_GAP: f32 = 14.0;
/// How much of the screen's page colour is laid over a pane that does not have the keyboard (0 = none, 1 = hides it).
const INACTIVE_VEIL: f32 = 0.45;

/// A divider while the pointer carries it.
#[derive(Clone)]
pub(super) struct DividerDrag {
    /// The machine's key in the store.
    machine: String,
    /// The tab's key in the store (see [`store::splits_key`]).
    tab: String,
    /// The way from the root of the tree to the split this divider belongs to.
    path: Path,
}

/// The picture that follows the pointer while a divider is carried: none, the divider itself moves.
pub(super) struct NoGhost;

impl Render for NoGhost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A split the person asked for whose new pane the core has not listed yet.
pub(super) struct PendingSplit {
    /// The machine's key.
    pub(super) machine: String,
    /// The tab's key in the store.
    pub(super) tab: String,
    /// The pane that was split.
    pub(super) focus: String,
    /// The pane the split made.
    pub(super) new: String,
    /// Which way the room was divided.
    pub(super) dir: SplitDir,
    /// Whether the new pane takes the first part (left or above) instead of the second.
    pub(super) before: bool,
    /// When the split was asked for.
    pub(super) since: Instant,
}

/// The tab group the terminal column shows now.
pub(super) struct Shown {
    /// The machine's key.
    pub(super) machine: String,
    /// The tab's key in the store.
    pub(super) key: String,
    /// The addresses of its panes in the core's order.
    pub(super) panes: Vec<String>,
}

/// The text of a path for element ids: `a` for the first part, `b` for the second.
fn path_key(path: &[Side]) -> String {
    path.iter()
        .map(|s| match s {
            Side::First => 'a',
            Side::Second => 'b',
        })
        .collect()
}

/// The name under which the lit swap button of the pane that started a swap notes where it is drawn
/// ([`DogrApp::track`]): the hint of a swap points at it.
const SWAP_BUTTON: &str = "pane-swap-source";

/// The hover group of the terminal column's bar: the quick-command edit button shows while the pointer is anywhere on
/// the bar (see [`DogrApp::quick_bar`]).
pub(super) const TERMINAL_BAR_GROUP: &str = "terminal-bar-group";

/// What a button on a pane's line does to that pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HeadAction {
    /// Opens the find page of the search panel for the pane.
    Find,
    /// Starts the wait of a swap: the next click on a pane changes places with it.
    Swap,
    /// Lifts the pane into the floating window.
    Float,
    /// Splits the pane: a new terminal at its right.
    SplitRight,
    /// Splits the pane: a new terminal below it.
    SplitDown,
    /// Ends the pane's program at once (no question; the details window's "Remove pane" still asks).
    Close,
    /// Gives a lifted pane back its place.
    PutBack,
    /// Hides a quick terminal's window (the program keeps running; its quick button brings the window back).
    Hide,
    /// Makes a quick terminal a pane of the tab, at the right of the pane that was chosen.
    AddRight,
    /// Makes a quick terminal a pane of the tab, at the left of the pane that was chosen.
    AddLeft,
}

impl HeadAction {
    /// The button's element id (without the pane): also the name of its hover hint.
    fn id(self) -> &'static str {
        match self {
            Self::Find => "find",
            Self::Swap => "swap",
            Self::Float => "float",
            Self::SplitRight => "split-right",
            Self::SplitDown => "split-down",
            Self::Close => "close",
            Self::PutBack => "put-back",
            Self::Hide => "hide",
            Self::AddRight => "add-right",
            Self::AddLeft => "add-left",
        }
    }

    /// The command of the commands page that does the same as this button.
    ///
    /// # Returns
    /// The action, or `None` for the buttons of a quick terminal's window (add to right, add to left, hide), which the
    /// page does not offer, and for the find button (the page has its own "Find in terminal" command, see
    /// [`crate::commands::Command::Find`]).
    fn pane_action(self) -> Option<crate::commands::PaneAction> {
        use crate::commands::PaneAction;
        match self {
            Self::Swap => Some(PaneAction::Swap),
            Self::Float => Some(PaneAction::Float),
            Self::SplitRight => Some(PaneAction::SplitRight),
            Self::SplitDown => Some(PaneAction::SplitDown),
            Self::Close => Some(PaneAction::Close),
            Self::PutBack => Some(PaneAction::PutBack),
            Self::Find | Self::Hide | Self::AddRight | Self::AddLeft => None,
        }
    }

    /// The button that does the same as a command of the commands page.
    ///
    /// # Parameters
    /// - `action`: the command's action.
    ///
    /// # Returns
    /// The button's action.
    fn of_pane_action(action: crate::commands::PaneAction) -> Self {
        use crate::commands::PaneAction;
        match action {
            PaneAction::Swap => Self::Swap,
            PaneAction::Float => Self::Float,
            PaneAction::SplitRight => Self::SplitRight,
            PaneAction::SplitDown => Self::SplitDown,
            PaneAction::Close => Self::Close,
            PaneAction::PutBack => Self::PutBack,
        }
    }

    /// The button's picture.
    fn icon(self) -> Icon {
        match self {
            Self::Find => Icon::new(IconName::Search),
            Self::Swap => swap_icon(),
            Self::Float => crate::icons::float_icon(),
            Self::SplitRight | Self::AddRight => Icon::new(IconName::PanelRight),
            Self::SplitDown => Icon::new(IconName::PanelBottom),
            Self::AddLeft => Icon::new(IconName::PanelLeft),
            Self::Close => Icon::new(IconName::Close),
            // Hide has the picture of Put back: both give the window up without ending its program.
            Self::PutBack | Self::Hide => Icon::new(IconName::Undo2),
        }
    }

    /// The localisation key of the button's name (its hover hint).
    fn text_key(self) -> &'static str {
        match self {
            // The text of the commands page's "Find in terminal".
            Self::Find => "desktop.find.placeholder",
            Self::Swap => "desktop.pane.swap",
            Self::Float => "desktop.float.float",
            Self::SplitRight => "desktop.split.right",
            Self::SplitDown => "desktop.split.down",
            Self::Close => "common.close",
            Self::PutBack => "desktop.float.putBack",
            Self::Hide => "desktop.float.hide",
            Self::AddRight => "desktop.float.addRight",
            Self::AddLeft => "desktop.float.addLeft",
        }
    }
}

/// How a button on a pane's line looks and whether a click works.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ToolState {
    /// Dimmed: a click does nothing.
    Off,
    /// Normal: a click works.
    On,
    /// In the accent: a click works and the button's action is waiting for the next click (a swap).
    Lit,
}

impl ToolState {
    /// `On` when `enabled`, else `Off`.
    ///
    /// # Parameters
    /// - `enabled`: whether a click may do something.
    ///
    /// # Returns
    /// The state of an ordinary (never lit) button.
    fn from_enabled(enabled: bool) -> Self {
        if enabled { Self::On } else { Self::Off }
    }
}

/// Where a pane is drawn, which decides its buttons.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PaneRole {
    /// An ordinary pane in its place in the tab's layout.
    Placed,
    /// An ordinary pane that was lifted into the floating window.
    Lifted,
    /// A quick terminal's window.
    Quick,
}

/// How a pane stands to the wait of a swap.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SwapWait {
    /// No swap waits.
    No,
    /// A swap waits and it started from this pane.
    Here,
    /// A swap waits and it started from another pane (this one only waits to be picked).
    Elsewhere,
}

/// What decides which buttons a pane's line has and which of them work.
#[derive(Clone, Copy, Debug)]
struct ToolFacts {
    /// Where the pane is drawn.
    role: PaneRole,
    /// The swap wait.
    swap: SwapWait,
    /// Whether a floating terminal is on the screen over the panes (nothing under it can be swapped, lifted or
    /// split). A hidden window does not cover anything.
    covered: bool,
    /// Whether lifting a pane is refused now: a floating window is on the screen (over any tab), lifted or starting.
    /// Hidden quick windows do not refuse.
    float_blocks_lift: bool,
    /// How many panes the tab group on show has.
    tab_panes: usize,
    /// Whether a split can start a new terminal on the machine of the panes: it answers, and it is not a Rex server
    /// (the library starts a Rex terminal as a session of its own, so it cannot join a tab).
    connected: bool,
    /// Whether a quick terminal is already being made a pane.
    adopting: bool,
}

/// The buttons of a pane's line, left to right, with their state.
///
/// A pane in its place has find, swap, float, split right, split down and close. A lifted pane has find, put back and
/// close. A quick terminal has find, add to right, add to left, hide and close (hide sits next to close). Find comes
/// first: it opens the find page for that pane. While a swap waits only the pane it started from has a button
/// (the lit swap one, which the hint of the wait points at); the others have none.
///
/// # Parameters
/// - `f`: what is known about the pane.
///
/// # Returns
/// The buttons in drawing order.
// TEST:terminal_area::tests[a_pane_in_its_place_has_six_buttons, a_swap_wait_leaves_one_lit_button, a_lifted_pane_and_a_quick_terminal_have_their_own]
fn tools_for(f: &ToolFacts) -> Vec<(HeadAction, ToolState)> {
    use HeadAction::*;
    match (f.swap, f.role) {
        (SwapWait::Elsewhere, _) => Vec::new(),
        (SwapWait::Here, _) => vec![(Swap, ToolState::Lit)],
        (SwapWait::No, PaneRole::Quick) => vec![
            (Find, ToolState::On),
            (AddRight, ToolState::from_enabled(!f.adopting)),
            (AddLeft, ToolState::from_enabled(!f.adopting)),
            (Hide, ToolState::On),
            (Close, ToolState::On),
        ],
        (SwapWait::No, PaneRole::Lifted) => {
            vec![
                (Find, ToolState::On),
                (PutBack, ToolState::On),
                (Close, ToolState::On),
            ]
        }
        (SwapWait::No, PaneRole::Placed) => {
            let free = !f.covered;
            vec![
                // The find page searches the pane that has the keyboard, which a floating window on the screen takes
                // for itself: a pane under a window cannot be searched from its line.
                (Find, ToolState::from_enabled(free)),
                (Swap, ToolState::from_enabled(free && f.tab_panes >= 2)),
                // Lifting only needs no window in the way (hidden quick ones do not count); the others need a free screen.
                (Float, ToolState::from_enabled(!f.float_blocks_lift)),
                (SplitRight, ToolState::from_enabled(free && f.connected)),
                (SplitDown, ToolState::from_enabled(free && f.connected)),
                (Close, ToolState::On),
            ]
        }
    }
}

impl DogrApp {
    /// The tab group of the chosen pane, if a pane is chosen.
    pub(super) fn shown(&self) -> Option<Shown> {
        let machine = self.model.selected_machine()?;
        let space = self.model.selected_space()?;
        let tab = self.model.selected_tab()?;
        Some(Shown {
            machine: machine_key(machine),
            key: store::splits_key(space.space_id(), tab.tab_id()),
            panes: tab.panes.iter().map(PaneView::key).collect(),
        })
    }

    /// The panes the terminal column draws now: the chosen pane's whole tab group.
    ///
    /// # Returns
    /// Their keys; just the chosen pane when its tab cannot be found; empty with no pane chosen.
    pub(super) fn shown_panes(&self) -> Vec<String> {
        match self.shown() {
            Some(shown) => shown.panes,
            None => self.model.selection.pane.iter().cloned().collect(),
        }
    }

    /// The keys of the panes of one tab.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `key`: the tab's key in the store.
    pub(super) fn panes_of(&self, machine: &str, key: &str) -> Vec<String> {
        let Some(machine) = self.model.machine(machine) else {
            return Vec::new();
        };
        machine
            .workspaces
            .iter()
            .flat_map(|s| s.tabs.iter().map(move |t| (s, t)))
            .find(|(s, t)| store::splits_key(s.space_id(), t.tab_id()) == key)
            .map(|(_, t)| t.panes.iter().map(PaneView::key).collect())
            .unwrap_or_default()
    }

    /// Makes the stored layouts match the panes the core lists, and puts a pane the person just split off where it
    /// was asked for. Called whenever a new world arrives.
    pub(super) fn settle_splits(&mut self) {
        let now = store::now_secs();
        // The splits the person asked for come first, so a pane that is listed already is not first put at the right.
        let pending = std::mem::take(&mut self.pending_splits);
        for ask in pending {
            let panes = self.panes_of(&ask.machine, &ask.tab);
            if panes.contains(&ask.new) {
                let tree = split::add_pane_at(
                    self.store.splits(&ask.machine, &ask.tab),
                    &panes,
                    &ask.focus,
                    &ask.new,
                    ask.dir,
                    ask.before,
                );
                self.store.set_splits(&ask.machine, &ask.tab, tree, now);
            } else if ask.since.elapsed() < PENDING_LIFE {
                self.pending_splits.push(ask);
            }
        }
        // Every tab follows its panes. A machine that does not answer lists nothing, and that is not a reason to
        // forget its layouts.
        let mut changes = Vec::new();
        let at = Instant::now();
        for machine in &self.model.world.machines {
            if !machine.connected() || machine.workspaces.is_empty() {
                continue;
            }
            let key = machine_key(machine);
            // A Rex server owns the layout of its windows: its own tree is the one drawn, except while the window waits
            // for the server to show a layout the person just asked for (see `ui/rex_edit_area.rs`).
            let arranged_by_backend = self.handles.arranges(&machine.id);
            for (space, tab) in machine
                .workspaces
                .iter()
                .flat_map(|s| s.tabs.iter().map(move |t| (s, t)))
            {
                let tab_key = store::splits_key(space.space_id(), tab.tab_id());
                let panes: Vec<String> = tab.panes.iter().map(PaneView::key).collect();
                let kept = split::fit(self.store.splits(&key, &tab_key), &panes);
                let fitted = if arranged_by_backend {
                    let server =
                        rex_layout::tree_of(tab).and_then(|tree| split::fit(Some(&tree), &panes));
                    let waiting = self.rex_edit.waiting(&key, &tab_key, server.as_ref(), at);
                    rex_layout::drawn(kept, server, waiting)
                } else {
                    kept
                };
                if fitted.as_ref() != self.store.splits(&key, &tab_key) {
                    changes.push((key.clone(), tab_key, fitted));
                }
            }
        }
        for (machine, tab, tree) in changes {
            self.store.set_splits(&machine, &tab, tree, now);
        }
        self.flush_store();
    }

    /// Saves a layout a divider drag changed, once the drag is over (called from the frame). A divider of a Rex tab
    /// also tells its server the share it ended with.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn finish_divider_drag(&mut self, cx: &mut Context<Self>) {
        if self.divider_dirty {
            self.divider_dirty = false;
            self.flush_store();
            self.rex_finish_divider(cx);
        }
    }

    /// The two buttons of the bar: starts a new terminal next to the focused pane.
    ///
    /// # Parameters
    /// - `dir`: right (side by side) or down (one above the other).
    /// - `cx`: the view context.
    pub(super) fn split_focused(&mut self, dir: SplitDir, cx: &mut Context<Self>) {
        let (Some(shown), Some(machine), Some(focus)) = (
            self.shown(),
            self.model.selected_machine(),
            self.model.selected_pane(),
        ) else {
            return;
        };
        if !machine.connected() {
            return;
        }
        // A Rex server starts the terminal and puts it in the layout in one call.
        if self.handles.arranges(&machine.id) {
            let focus = focus.key();
            self.rex_split(&focus, dir, cx);
            return;
        }
        let machine_key = shown.machine.clone();
        // The folder of the focused pane when git could be asked about it; else the machine's own home.
        let cwd = Some(focus.facts().cwd.to_owned()).filter(|c| git::askable(c));
        let focus = focus.key();
        let (Some(space), Some(tab)) = (
            self.model.selected_space().map(|s| s.space_id().to_owned()),
            self.model.selected_tab().map(|t| t.tab_id().to_owned()),
        ) else {
            return;
        };
        let launch = Launch {
            argv: session::shell_argv(
                self.scratch,
                launch_is_remote(&self.model.world, &machine_key),
            ),
            machine: machine_key.clone(),
            cwd,
            // The focused pane's own space and tab: the core then lists the new terminal in the same tab group.
            labels: session::labels_in(&space, &tab),
        };
        self.launch_terminal(launch, cx, move |app, result, cx| match result {
            Ok(new) => {
                app.pending_splits.push(PendingSplit {
                    machine: machine_key,
                    tab: shown.key,
                    focus,
                    new,
                    dir,
                    before: false,
                    since: Instant::now(),
                });
                app.settle_splits();
                cx.notify();
            }
            Err(why) => app.set_status(format!("split: {why}"), cx),
        });
    }

    /// A divider drag: the pointer asks for a share, which is limited by the room the two parts need.
    ///
    /// # Parameters
    /// - `drag`: the divider that is carried.
    /// - `pointer`: where the pointer is, in window pixels.
    /// - `bounds`: the area of the split the divider belongs to.
    /// - `cx`: the view context.
    fn drag_divider(
        &mut self,
        drag: &DividerDrag,
        pointer: Point<Pixels>,
        bounds: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let panes = self.panes_of(&drag.machine, &drag.tab);
        let Some(mut tree) = split::fit(self.store.splits(&drag.machine, &drag.tab), &panes) else {
            return;
        };
        let Some(SplitNode::Split {
            dir, first, second, ..
        }) = split::node_at(&tree, &drag.path)
        else {
            return;
        };
        let (first_min, second_min) = (split::min_size(first), split::min_size(second));
        let (at, origin, total, first_min, second_min) = match dir {
            SplitDir::Right => (
                pointer.x,
                bounds.origin.x,
                bounds.size.width,
                first_min.0,
                second_min.0,
            ),
            SplitDir::Down => (
                pointer.y,
                bounds.origin.y,
                bounds.size.height,
                first_min.1,
                second_min.1,
            ),
        };
        let total = f32::from(total);
        let wanted = split::ratio_at(f32::from(at), f32::from(origin), total);
        let ratio = split::clamp_ratio(wanted, total, first_min, second_min);
        if split::set_ratio(&mut tree, &drag.path, ratio) {
            // A Rex server is asked for the share when the drag is over; until it shows it, this picture stands.
            self.rex_divider_moved(&drag.machine, &drag.tab, &drag.path, &tree);
            // Kept in memory while the divider moves; written when the drag is over.
            self.store
                .set_splits(&drag.machine, &drag.tab, Some(tree), store::now_secs());
            self.divider_dirty = true;
            cx.notify();
        }
    }

    /// What decides the buttons of one pane's line (see [`tools_for`]).
    ///
    /// # Parameters
    /// - `address`: the pane (a quick terminal's address too).
    ///
    /// # Returns
    /// The facts about the pane and the window it is drawn in.
    fn tool_facts(&self, address: &str) -> ToolFacts {
        let role = match self.float_kind_of(address) {
            Some(FloatKind::Quick) => PaneRole::Quick,
            Some(FloatKind::Lifted) => PaneRole::Lifted,
            None => PaneRole::Placed,
        };
        let swap = match self.swapping.as_deref() {
            None => SwapWait::No,
            Some(source) if source == address => SwapWait::Here,
            Some(_) => SwapWait::Elsewhere,
        };
        ToolFacts {
            role,
            swap,
            // A hidden quick window is not on the screen, so it leaves the other panes' buttons working.
            covered: self.float_here().is_some(),
            float_blocks_lift: !self.can_lift(),
            tab_panes: self.shown_panes().len(),
            connected: self
                .model
                .selected_machine()
                .is_some_and(MachineView::connected),
            adopting: self.float.as_ref().is_some_and(|f| f.adopting),
        }
    }

    /// The pill of small buttons at the right end of a pane's line (the right-click menu, [`Self::pane_menu_pop`], has
    /// the same buttons). It is only seen while the pointer is on the line (the line's group is hovered), except
    /// the lit swap button of the pane a swap started from, which stays on so the hint of the wait has something to
    /// point at. A press on the pill never reaches the folder or branch text under it.
    ///
    /// # Parameters
    /// - `address`: the pane (a quick terminal's address too); every button acts on it.
    /// - `group`: the name of the line's hover group.
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The pill; `None` when the pane has no button now (another pane started a swap).
    // TEST:terminal_area::tests (which buttons and their state); shown and clicked in a window (docs/design.md, "Pane buttons on the line")
    fn head_toolbar(
        &self,
        address: &str,
        group: &SharedString,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let p = &self.palette;
        let facts = self.tool_facts(address);
        let tools = tools_for(&facts);
        if tools.is_empty() {
            return None;
        }
        let bar = div()
            .id(SharedString::from(format!("pane-tools-{address}")))
            .absolute()
            .top(self.ui(1.0))
            .right(self.ui(2.0))
            .h(self.ui(HEAD_BUTTON))
            .flex()
            .items_center()
            .gap_0p5()
            .px_0p5()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            // Opaque, so the folder text under the pill does not show through.
            .bg(p.chrome)
            // The pill is not `occlude`d (that would take the pointer from the line and hide the pill again), so it
            // stops the press itself: the text links under it never see it.
            .on_mouse_down(MouseButton::Left, |_: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
            })
            .on_mouse_up(MouseButton::Left, |_: &MouseUpEvent, _, cx| {
                cx.stop_propagation();
            });
        let mut bar = if facts.swap == SwapWait::Here {
            bar
        } else {
            bar.invisible()
                .group_hover(group.clone(), |style| style.visible())
        };
        for (action, state) in tools {
            let id = format!("pane-{}-{address}", action.id());
            let target = address.to_owned();
            let button = div()
                .id(SharedString::from(id.clone()))
                .relative()
                .size(self.ui(TOOL_SIDE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .tip(self, cx, id, t(action.text_key()));
            let button = match state {
                ToolState::Off => button.text_color(p.dim),
                ToolState::Lit => button
                    .bg(p.accent)
                    .text_color(p.accent_foreground)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.run_head_action(action, &target, cx);
                    })),
                ToolState::On => button
                    .text_color(if action == HeadAction::Close {
                        p.blocked
                    } else {
                        p.muted
                    })
                    .hover(|s| s.bg(p.hover).text_color(p.foreground))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        cx.stop_propagation();
                        this.run_head_action(action, &target, cx);
                    })),
            };
            // The lit swap button is where the hint of the wait points; no other swap button may take that name.
            let button = if state == ToolState::Lit {
                button.child(self.track(SWAP_BUTTON))
            } else {
                button
            };
            bar = bar.child(button.child(action.icon().size_3p5()));
        }
        Some(bar)
    }

    /// Opens the menu of a pane at the pointer: what a right click anywhere on the pane (its line and its screen) does.
    /// The pane is chosen first (as a left click does), so the menu acts on the pane that was clicked.
    ///
    /// # Parameters
    /// - `address`: the pane that was clicked.
    /// - `at`: where the pointer is, in window coordinates (the menu's arrow points there).
    /// - `window`: the window (the keyboard goes to the menu, so Esc works).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the menu was opened; `false` when the pane has no button now (another pane started a swap), so the
    /// right click is left alone.
    // TEST:terminal_area::tests[a_swap_wait_leaves_one_lit_button]
    fn open_pane_menu(
        &mut self,
        address: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.tool_facts(address).swap != SwapWait::No {
            return false;
        }
        // A quick terminal is in no space: there is nothing to choose.
        if self.float_kind_of(address) != Some(FloatKind::Quick)
            && self.model.selection.pane.as_deref() != Some(address)
        {
            self.model.select_pane(address);
        }
        self.clear_hover(cx);
        let pop = InfoPop::PaneMenu {
            address: address.to_owned(),
        };
        self.open_info(pop, pop_window::around(at), window, cx);
        true
    }

    /// Whether the program of a pane would take a right click at the pointer's place, so that the window keeps its own
    /// menu back (see [`leaf_view_in`](Self::leaf_view_in)).
    ///
    /// # Parameters
    /// - `address`: the pane that was clicked.
    /// - `ev`: the press (its position and the modifier keys).
    /// - `cx`: the view context (the pane's view is read).
    ///
    /// # Returns
    /// `true` when the program tracks the mouse and the click is on its screen without Shift; `false` when the pane has
    /// no terminal yet.
    // TEST:input::tests[a_program_takes_the_mouse_only_on_its_screen_without_shift]; the click is checked in a real window
    fn program_takes_right_click(
        &self,
        address: &str,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        self.panes.get(address).is_some_and(|terminal| {
            terminal
                .view
                .read(cx)
                .takes_mouse(ev.position, ev.modifiers)
        })
    }

    /// The menu a right click on a pane opens: the same buttons, in the same order and with the same state, as the pill
    /// on the pane's line ([`tools_for`]), but each as a bordered button with its picture and its name, one above the
    /// other. "Close" has the red fill of the details window's "Remove pane" button. A button that cannot work now is
    /// drawn disabled.
    ///
    /// # Parameters
    /// - `pop`: the window (a [`InfoPop::PaneMenu`]).
    /// - `cx`: the view context.
    // TEST:terminal_area::tests[a_pane_in_its_place_has_six_buttons, a_lifted_pane_and_a_quick_terminal_have_their_own]
    pub(super) fn pane_menu_pop(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        let InfoPop::PaneMenu { address } = pop else {
            return div().into_any_element();
        };
        let mut menu = v_flex().p_2().gap_2();
        for (action, state) in tools_for(&self.tool_facts(address)) {
            let target = address.clone();
            let button = Button::new(SharedString::from(format!("pane-menu-{}", action.id())))
                .icon(action.icon())
                .label(t(action.text_key()))
                .disabled(state == ToolState::Off)
                .on_click(cx.listener(move |this, _, _, cx| {
                    // The window closes first (it gives the keyboard back to the terminal), then the action runs.
                    this.close_pop(cx);
                    this.run_head_action(action, &target, cx);
                }));
            menu = menu.child(if action == HeadAction::Close {
                // The same fill as "Remove pane"; the border is the red of the text, so both buttons have one.
                button
                    .danger()
                    .border_1()
                    .border_color(self.palette.blocked)
            } else {
                button.outline()
            });
        }
        menu.into_any_element()
    }

    /// Does what a button on a pane's line asks, to that pane.
    ///
    /// # Parameters
    /// - `action`: what to do.
    /// - `address`: the pane whose line the button is on.
    /// - `cx`: the view context.
    // TEST:split::tests[two_panes_swap_places_and_nothing_else_moves]
    fn run_head_action(&mut self, action: HeadAction, address: &str, cx: &mut Context<Self>) {
        match action {
            HeadAction::Find => {
                // The find page searches the pane that has the keyboard, so the pane whose line was used is chosen first
                // (a quick terminal is in no tab and is the target of the page by itself). A panel that is open on
                // another pane closes first, so the new page starts for this pane.
                if self.float_kind_of(address) != Some(FloatKind::Quick)
                    && self.model.selection.pane.as_deref() != Some(address)
                {
                    self.model.select_pane(address);
                }
                self.close_search(cx);
                self.ask_find(address, cx);
            }
            HeadAction::Swap => self.start_swap(address, cx),
            HeadAction::Float => self.lift_pane(address, cx),
            HeadAction::SplitRight | HeadAction::SplitDown => {
                // A split goes next to the chosen pane, so the pane whose line was used is chosen first.
                if self.model.selection.pane.as_deref() != Some(address) {
                    self.model.select_pane(address);
                }
                let dir = if action == HeadAction::SplitRight {
                    SplitDir::Right
                } else {
                    SplitDir::Down
                };
                self.split_focused(dir, cx);
            }
            // A quick terminal is in no tab: its close ends the floating terminal, not a pane of the world.
            HeadAction::Close if self.float_kind_of(address) == Some(FloatKind::Quick) => {
                self.close_float(cx);
            }
            HeadAction::Close => self.close_pane(address.to_owned(), cx),
            HeadAction::PutBack => self.put_back(cx),
            HeadAction::Hide => self.minimize_float(cx),
            HeadAction::AddRight => self.add_float_to_tab(false, cx),
            HeadAction::AddLeft => self.add_float_to_tab(true, cx),
        }
        cx.notify();
    }

    /// The buttons of the top line of the pane that has the keyboard that work now, as the commands page offers them.
    ///
    /// # Returns
    /// The actions; empty when no pane has the keyboard. Buttons that are dimmed (a swap with one pane, a split while a
    /// floating window covers the panes) are left out, so the page never offers what the buttons refuse.
    // TEST:terminal_area::tests (which buttons and their state); commands[the_list_follows_the_state_of_the_window]
    pub(super) fn pane_actions(&self) -> Vec<crate::commands::PaneAction> {
        let Some(address) = self.find_target() else {
            return Vec::new();
        };
        tools_for(&self.tool_facts(&address))
            .into_iter()
            .filter(|(_, state)| *state == ToolState::On)
            .filter_map(|(action, _)| action.pane_action())
            .collect()
    }

    /// Does what a command of the commands page says to the pane that has the keyboard.
    ///
    /// # Parameters
    /// - `action`: what to do.
    /// - `cx`: the view context.
    pub(super) fn run_pane_action(
        &mut self,
        action: crate::commands::PaneAction,
        cx: &mut Context<Self>,
    ) {
        if let Some(address) = self.find_target() {
            self.run_head_action(HeadAction::of_pane_action(action), &address, cx);
        }
    }

    /// The terminal column: a bar with the quick-command buttons (on the left) and the terminals of the chosen tab
    /// group below. What is known about a pane (its folder and branch) and what can be done to it (swap, float, split,
    /// close) is on the pane's own top line, see [`Self::pane_header`].
    ///
    /// The iOS app has one more button in its bar, the switch between the screen and the chat. It is left out until the
    /// chat view exists (the desktop has only the screen in this version).
    ///
    /// # Parameters
    /// - `window`: the current window, for the native Windows caption controls.
    /// - `cx`: the view context.
    ///
    /// Returns the terminal column including its toolbar.
    pub(super) fn terminal_column(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let pane = self.model.selected_pane();
        let shown = self.shown();
        // A quick command needs a chosen pane and a machine that answers.
        let can_start = self.quick_can_start();
        // Windows owns the caption buttons on this row; the existing gear placement stays the same elsewhere.
        let buttons = h_flex()
            .h_full()
            .flex_none()
            .gap_1()
            // The clipboard and the magnifier stand first, so the gear and the caption buttons keep the corner as they had it.
            .child(self.clipboard_button(cx))
            .child(self.search_button(cx))
            .children(self.terminal_bar_gear(cx))
            .children(self.terminal_caption_buttons(window, cx))
            .into_any_element();
        let content: AnyElement = match &shown {
            Some(shown) => self.tab_content(shown, cx),
            // No core to talk to: the page that installs it.
            None if self.setup.is_some() => self
                .setup_page(cx)
                .unwrap_or_else(|| self.blank(t("blank.terminal.machine"))),
            // A pane is chosen but its tab group cannot be found (the world changed under the choice).
            None if pane.is_some() => self.blank(t("common.loading")),
            None if self.model.selection.machine.is_none() => {
                self.blank(t("blank.terminal.machine"))
            }
            None => self.blank(t("blank.terminal.pane")),
        };
        // A problem of the whole connection, in the corner over the screen (a pane's own problem is drawn on the pane).
        let own = pane
            .and_then(|pn| self.panes.get(&pn.key()))
            .is_some_and(|terminal| terminal.problem.is_some());
        let status = (!own && !self.status.is_empty()).then(|| self.status.clone());
        v_flex()
            .size_full()
            .bg(p.background)
            // The left of the bar is empty (it drags the window on macOS, and holds the window buttons, the app's picture
            // and its name when the other columns are folded away): the buttons are the whole bar.
            .child(
                self.bar(self.terminal_title(can_start, cx), Some(buttons), cx)
                    .group(TERMINAL_BAR_GROUP),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(content)
                    // The floating terminal, when there is one over this tab: a window over the whole area.
                    .children(self.float_overlay(cx))
                    .children(status.map(|problem| {
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .p_1()
                            .text_xs()
                            .text_color(p.blocked)
                            .child(problem)
                    })),
            )
            .into_any_element()
    }

    /// The left part of the bar: room for the window buttons (when this column is the first), then the quick-command
    /// buttons and the edit button, left-aligned; its empty area drags the window on macOS and Windows.
    ///
    /// # Parameters
    /// - `can_start`: whether a quick command can start now.
    /// - `cx`: the view context.
    fn terminal_title(&self, can_start: bool, cx: &mut Context<Self>) -> Div {
        h_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap_2()
            .child(self.terminal_bar_start(cx))
            .child(self.quick_bar(can_start, cx))
            .child(self.terminal_caption_drag(div().flex_1().h_full(), cx))
    }

    /// The terminals of a tab group: one pane alone, or the split layout.
    ///
    /// # Parameters
    /// - `shown`: the tab group.
    /// - `cx`: the view context.
    fn tab_content(&self, shown: &Shown, cx: &mut Context<Self>) -> AnyElement {
        let tree = split::fit(self.store.splits(&shown.machine, &shown.key), &shown.panes);
        match (tree, shown.panes.first()) {
            (Some(tree), _) => self.node_view(&tree, &mut Vec::new(), shown, cx),
            (None, Some(only)) => self.leaf_view(only, false, cx),
            (None, None) => self.blank(t("blank.terminal.pane")),
        }
    }

    /// Starts a swap: the pane waits for the person to click the pane it should change places with.
    ///
    /// # Parameters
    /// - `address`: the pane whose "Swap" row was chosen.
    /// - `cx`: the view context.
    // TEST:split::tests[two_panes_swap_places_and_nothing_else_moves]
    fn start_swap(&mut self, address: &str, cx: &mut Context<Self>) {
        self.swapping = Some(address.to_owned());
        // The wait covers the panes with its own boxes: a picture shown big would only be in the way.
        self.close_preview_now();
        cx.notify();
    }

    /// Ends the wait of a swap without changing anything.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn cancel_swap(&mut self, cx: &mut Context<Self>) {
        if self.swapping.take().is_some() {
            cx.notify();
        }
    }

    /// Ends the wait of a swap with a click on a pane: that pane and the one the swap started from change places in
    /// the tab's layout (the sizes stay with the places), and the layout is saved. A click on the starting pane itself
    /// only ends the wait.
    ///
    /// # Parameters
    /// - `target`: the pane that was clicked.
    /// - `cx`: the view context.
    // TEST:split::tests[two_panes_swap_places_and_nothing_else_moves, a_swap_with_itself_or_a_stranger_changes_nothing]
    fn finish_swap(&mut self, target: &str, cx: &mut Context<Self>) {
        let Some(source) = self.swapping.take() else {
            return;
        };
        if source != target
            && let Some(shown) = self.shown()
            && let Some(mut tree) =
                split::fit(self.store.splits(&shown.machine, &shown.key), &shown.panes)
            && split::swap_leaves(&mut tree, &source, target)
        {
            // A Rex server swaps the places itself; the window shows the swap at once and waits for the server's.
            if self.backend_arranges(&shown.machine) {
                self.rex_swap(
                    &shown.machine,
                    &shown.key,
                    &source,
                    target,
                    tree.clone(),
                    cx,
                );
            }
            self.store
                .set_splits(&shown.machine, &shown.key, Some(tree), store::now_secs());
            self.flush_store();
        }
        // The terminals only moved; the chosen one gets the keyboard back at the next frame.
        self.focus_pending = true;
        cx.notify();
    }

    /// Shows "Copied" at the bottom of a pane for a moment: the pane's terminal put a selection on the clipboard (the
    /// mouse button went up with copy-on-select on, or Cmd+C was pressed).
    ///
    /// # Parameters
    /// - `address`: the pane that copied.
    /// - `cx`: the view context (the wait runs on it; a newer copy replaces it and so starts a full turn again).
    // TEST: none; checked in a real window (docs/design.md, "Keys and copying")
    pub(super) fn show_copied(&mut self, address: &str, cx: &mut Context<Self>) {
        self.show_note(address, "common.copied", COPIED_SHOW, cx);
    }

    /// Shows why a copy of the stored history could not be done (the clipboard was left as it was).
    ///
    /// # Parameters
    /// - `address`: the pane that copied.
    /// - `note`: the news from the terminal view.
    /// - `cx`: the view context.
    // TEST:terminal_area::tests[every_copy_note_has_its_own_text]; checked in a real window (docs/design.md, "Step 2, a selection beyond the window")
    pub(super) fn show_copy_note(&mut self, address: &str, note: CopyNote, cx: &mut Context<Self>) {
        self.show_note(address, copy_note_key(note), REFUSED_SHOW, cx);
    }

    /// Shows a short note at the bottom of a pane (a small dark bubble) and takes it away after `hold`.
    ///
    /// # Parameters
    /// - `address`: the pane that shows it; one note at a time on the whole window, the newest wins.
    /// - `key`: the localisation key of the text.
    /// - `hold`: how long it stays.
    /// - `cx`: the view context (the wait runs on it).
    pub(super) fn show_note(
        &mut self,
        address: &str,
        key: &'static str,
        hold: Duration,
        cx: &mut Context<Self>,
    ) {
        self.note = Some((address.to_owned(), key));
        self.note_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(hold).await;
            let _ = this.update(cx, |app, cx| {
                app.note = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Shows what became of a paste of files or a picture: a note while a file is being sent to another machine
    /// (it ends with the sending), and the reason when something was not pasted.
    ///
    /// # Parameters
    /// - `address`: the pane that pasted.
    /// - `note`: the news from the terminal view.
    /// - `cx`: the view context.
    // TEST:terminal_area::tests[every_refusal_has_its_own_text]; checked in a real window (docs/design.md, "Pasting files and pictures")
    pub(super) fn show_paste_note(
        &mut self,
        address: &str,
        note: PasteNote,
        cx: &mut Context<Self>,
    ) {
        match note {
            PasteNote::Sending => self.show_note(address, SENDING_KEY, SENDING_SHOW, cx),
            PasteNote::Done => {
                // Only the sending note ends here; a "Copied" or a refusal that came meanwhile stays its time.
                let sending = self
                    .note
                    .as_ref()
                    .is_some_and(|(pane, key)| pane == address && *key == SENDING_KEY);
                if sending {
                    self.note = None;
                    self.note_task = None;
                    cx.notify();
                }
            }
            PasteNote::Refused(why) => self.show_note(address, refusal_key(why), REFUSED_SHOW, cx),
        }
    }

    /// The grid the core says a terminal has now: its pane in a space, or a floating terminal.
    ///
    /// # Parameters
    /// - `key`: the terminal's pane key.
    ///
    /// # Returns
    /// Columns and rows, or `None` when the terminal is not listed or the core gave no size.
    pub(super) fn core_grid(&self, key: &str) -> Option<(u16, u16)> {
        let facts = self.listed_pane(key)?.facts();
        (facts.cols > 0 && facts.rows > 0).then_some((facts.cols, facts.rows))
    }

    /// A terminal as the core lists it: its pane in a space, or a floating terminal.
    ///
    /// # Parameters
    /// - `key`: the terminal's pane key.
    ///
    /// # Returns
    /// The pane, or `None` when the terminal is not listed.
    fn listed_pane(&self, key: &str) -> Option<&Pane> {
        // A pane in a space and a terminal in no space are both found by the key.
        self.model.world.terminal(key).map(|(_, pane)| pane)
    }

    /// Tells a terminal's view where its program runs, so that a path in its text opens on a Cmd-click: the program's
    /// folder on this computer (the core writes `~` for home), and whether the program runs on another machine
    /// (then only addresses open, see `dogr_term::links::opens_here`). Called at every frame; it asks for no redraw.
    ///
    /// # Parameters
    /// - `address`: the terminal's address.
    /// - `cx`: the view context.
    // TEST:links::tests[the_folder_of_a_pane_expands_home]; the Cmd-click is checked in a real window
    fn set_link_context(&self, address: &str, cx: &mut Context<Self>) {
        let Some(terminal) = self.panes.get(address) else {
            return;
        };
        // A program runs on another machine when its machine is reached through the core's own link. The host of a
        // dogr-backend core is this computer too (the core is a session of the local `dgrn`), so its paths open here.
        let remote = self
            .model
            .world
            .terminal(address)
            .is_some_and(|(machine, _)| !machine.is_on_this_computer());
        // The folder of a program on another machine names a place over there: no use for it here.
        let folder = self
            .listed_pane(address)
            .filter(|_| !remote)
            .and_then(|pane| {
                dogr_term::links::folder_of(pane.facts().cwd, std::env::home_dir().as_deref())
            });
        terminal
            .view
            .update(cx, |view, _| view.set_link_context(folder, remote));
    }

    /// Tells a terminal's view whether it may draw the small pictures beside an agent's `read` lines, and where the files
    /// are: on this computer's disk, or on the machine the program runs on (asked through the core's `machine.exec`). The
    /// pictures are on only for an agent whose `read` line is known (`read_pictures::AGENTS`), only while the setting is
    /// on, and for another machine only when its backend can run a program for us. Called at every frame.
    ///
    /// # Parameters
    /// - `address`: the terminal's address.
    /// - `cx`: the view context.
    // TEST:read_source::tests, read_pictures::tests (dogr-term); the wiring is checked in a real window
    fn set_read_context(&self, address: &str, cx: &mut Context<Self>) {
        let Some(terminal) = self.panes.get(address) else {
            return;
        };
        let source = self
            .model
            .world
            .terminal(address)
            .filter(|_| self.settings.read_pictures)
            .filter(|(_, pane)| read_pictures::AGENTS.contains(&pane.facts().agent))
            .and_then(|(machine, _)| -> Option<Arc<dyn PictureSource>> {
                // The host of a dogr-backend core keeps its files on this computer's disk as well.
                if machine.is_on_this_computer() {
                    Some(Arc::new(LocalSource::new()))
                } else {
                    let handle = self.exec_handle(&machine.id)?;
                    Some(Arc::new(RemoteSource::new(handle, machine.id.clone())))
                }
            });
        // The core's own text for the folder (`~` for home); a program on another machine names a place over there, which
        // the source of that machine understands.
        let folder = source
            .as_ref()
            .and_then(|_| self.listed_pane(address))
            .map(|pane| pane.facts().cwd.trim().to_owned())
            .filter(|cwd| !cwd.is_empty());
        terminal
            .view
            .update(cx, |view, cx| view.set_read_pictures(source, folder, cx));
    }

    /// Tells a terminal's view where its far history can be read from: the stored history of the terminal's backend, when
    /// the backend pages it (the library's `history` call, the `PagedHistory` ability), so that a scroll back past the live
    /// screen's own lines reads it instead of stopping there. A backend that does not page it leaves the view as it was.
    /// Called at every frame; the view makes its source only when the connection changes.
    ///
    /// # Parameters
    /// - `address`: the terminal's address.
    /// - `cx`: the view context.
    // TEST:history_io::tests (the rows); the wiring is checked in a real window against a scratch dogr-backend
    fn set_history_context(&self, address: &str, cx: &mut Context<Self>) {
        let Some(terminal) = self.panes.get(address) else {
            return;
        };
        let found = identity::parse_pane_key(address)
            .and_then(|pane| self.handles.terminal(&self.model.world, &pane))
            .filter(|(handle, _)| history_io::can_page(handle.as_ref()));
        // The connection's own object names it: a new connection (a reconnect) is a new key, so its source is made again.
        let key = found
            .as_ref()
            .map(|(handle, _)| Arc::as_ptr(handle).cast::<()>() as usize);
        terminal.view.update(cx, |view, cx| {
            view.set_history(
                key,
                || {
                    let (handle, address) =
                        found.expect("a key is made only from a found terminal");
                    Arc::new(HistoryRead::new(handle, address))
                },
                cx,
            )
        });
    }

    /// Compares the size the core gives each terminal on show with the grid of this window's view, once per frame
    /// (see [`crate::size_note`]), and makes sure the window is drawn again when a difference has lasted long enough
    /// for its note to show.
    ///
    /// # Parameters
    /// - `cx`: the view context (the wait runs on it).
    // TEST:size_note::tests (the rule); drawn and clicked in a real window (docs/design.md, "Several windows on one terminal")
    pub(super) fn look_at_sizes(&mut self, cx: &mut Context<Self>) {
        let mut addresses = self.shown_panes();
        addresses.extend(self.model.world.floats().iter().map(|f| f.pane.key()));
        let looks: Vec<_> = addresses
            .into_iter()
            .filter_map(|address| {
                let core = self.core_grid(&address);
                // The view itself treats the pointer and the wheel in another way while another window has the size.
                let here = self.panes.get(&address)?.view.update(cx, |view, _| {
                    let here = (view.vt.cols, view.vt.rows);
                    view.set_size_elsewhere(size_note::elsewhere(core, here));
                    here
                });
                Some((address, core, here))
            })
            .collect();
        let Some(wait) = self.size_notes.look(looks, Instant::now()) else {
            return;
        };
        // A wait that is already set and ends sooner stays: when it ends the window is drawn and this runs again.
        let due = Instant::now() + wait;
        if self.size_wake.as_ref().is_some_and(|(at, _)| *at <= due) {
            return;
        }
        self.size_wake = Some((
            due,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |app, cx| {
                    app.size_wake = None;
                    cx.notify();
                });
            }),
        ));
    }

    /// A terminal's view gained the keyboard focus, also because the window came to the front: the program is told, unless
    /// another window has set the terminal's size.
    ///
    /// herdr-core gives the size to a viewer that gains the focus and has no way to ask who has it, so there the sizes
    /// decide: when they agree, the news changes nothing. (dogr-backend says who has the size, and the library sends nothing
    /// for a viewer that has not.)
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context.
    // TEST:size_note::tests[only_a_known_other_size_is_elsewhere] (the rule); checked with two windows
    pub(super) fn focus_gained(&mut self, address: &str, cx: &mut Context<Self>) {
        let core = self.core_grid(address);
        let Some(pane) = self.panes.get(address) else {
            return;
        };
        let view = pane.view.read(cx);
        if !size_note::elsewhere(core, (view.vt.cols, view.vt.rows)) {
            view.tell_focus();
        }
    }

    /// The person clicked the note "another window sets the size": this window's grid is told to the program, which
    /// gives this window the size, and the note goes away at once.
    ///
    /// # Parameters
    /// - `address`: the pane that showed the note.
    /// - `cx`: the view context.
    // TEST:size_note::tests[forgetting_a_pane_hides_its_note_and_restarts_the_wait]; clicked in a real window
    fn take_pane_size(&mut self, address: &str, cx: &mut Context<Self>) {
        if let Some(terminal) = self.panes.get(address) {
            terminal.view.update(cx, |view, _| view.take_size());
        }
        self.size_notes.forget(address);
        cx.notify();
    }

    /// Ends the wait of a swap when it cannot go on: the pane it started from is no longer on screen (another tab or
    /// space was chosen, the pane closed) or the tab has fewer than two panes. Called at every frame.
    pub(super) fn settle_swap(&mut self) {
        if let Some(source) = &self.swapping {
            let panes = self.shown_panes();
            if panes.len() < 2 || !panes.contains(source) {
                self.swapping = None;
            }
        }
    }

    /// The hint of a swap: a bubble under the lit swap button on the line of the pane the swap started from, with an
    /// arrow that points at the button. It takes no click, so the click that picks the other pane (or ends the wait)
    /// goes through it, and it goes away with the wait.
    ///
    /// # Returns
    /// The hint, or `None` when no swap waits or the button is not on screen.
    pub(super) fn swap_hint(&self) -> Option<Hint> {
        self.swapping.as_deref()?;
        let anchor = *self.anchors.borrow().get(SWAP_BUTTON)?;
        (anchor.size.width > px(0.0))
            .then(|| Hint::new(anchor, self.palette.clone(), t("desktop.swap.tip")))
    }

    /// The line on top of a pane: its whole folder (cut at the start, `…/dogr-desktop`, when the line is too narrow),
    /// a dot, and its branch. The line itself is not a button: only the folder
    /// text and the branch text are clickable (underlined under the pointer) and open the pane's details (the same
    /// window as a right click on its row in the workspace list); a click on the rest of the line only chooses the
    /// pane, like a click anywhere in it. At the right end the line has a pill of buttons for the pane (swap, float, split
    /// right, split down, close; a floating window's pane has its own set), which is only seen while the pointer is on
    /// the line, see [`Self::head_toolbar`].
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The line; `None` when the pane is not in the world (it has just gone).
    // TEST:hover_tip::tests[a_text_is_cut_when_the_drawn_text_differs]
    fn pane_header(&self, address: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = &self.palette;
        // A quick terminal is in no space: its machine and folder come from the floating terminal itself, and its
        // folder and branch open no details window (there is no pane to describe).
        let quick = self.float_kind_of(address) == Some(FloatKind::Quick);
        let (machine, pane) = if quick {
            let float = self.float.as_ref()?;
            (float.machine.clone(), self.model.world.float(address)?.pane)
        } else {
            let (machine, _, _, pane) = self.find_pane(address)?;
            (machine_key(machine), pane)
        };
        let cwd = pane.facts().cwd;
        let facts = spaces_area::askable_facts(self, &machine, cwd);
        let branch = workspaces::git_branch(facts);
        // The whole folder: the line gives it all the room it has, and a folder that does not fit loses its start.
        let path = cwd.trim().to_owned();
        let key = format!("pane-head:{address}");
        // What a click on the folder or on the branch does: opens the details, pointing at the line. The line notes
        // where it is drawn (`key`), so the window's arrow has something to point at. Each text gets its own handler.
        let (path_target, path_key) = (address.to_owned(), key.clone());
        let open_path = cx.listener(move |this, _: &ClickEvent, window, cx| {
            if quick {
                return;
            }
            let pop = InfoPop::Pane {
                address: path_target.clone(),
                page: Page::Details,
            };
            let anchor = this.trigger(&path_key, window);
            this.open_info(pop, anchor, window, cx);
        });
        let (branch_target, branch_key) = (address.to_owned(), key.clone());
        let open_branch = cx.listener(move |this, _: &ClickEvent, window, cx| {
            if quick {
                return;
            }
            let pop = InfoPop::Pane {
                address: branch_target.clone(),
                page: Page::Details,
            };
            let anchor = this.trigger(&branch_key, window);
            this.open_info(pop, anchor, window, cx);
        });
        // The buttons for the pane sit at the right end of the line and show while the pointer is on the line: the
        // line and the pill share a hover group. The pane's role (placed, lifted, quick) says which set it has.
        let group = SharedString::from(format!("pane-head-group-{address}"));
        let toolbar = self.head_toolbar(address, &group, cx);
        Some(
            h_flex()
                .id(SharedString::from(format!("pane-head-{address}")))
                .group(group)
                .relative()
                .h(self.ui(PANE_HEAD))
                .flex_none()
                .px_2()
                .gap_1()
                .items_center()
                .border_b_1()
                .border_color(p.border)
                .bg(p.chrome.opacity(PANE_HEAD_FILL))
                .text_xs()
                .text_color(p.muted)
                .child(self.track(key.clone()))
                // The folder and the branch each give way (are cut) when the pane is narrow; the folder keeps the room it
                // needs and the branch is cut first, down to [`BRANCH_MIN`]. Together they take what the buttons of a
                // floating window leave.
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .items_center()
                        .child(
                            self.clipped_head(
                                cx,
                                format!("pane-path:{address}"),
                                path,
                                (!quick).then(|| t("pane.details.openHint")),
                            )
                            .link_if(!quick)
                            .on_click(open_path),
                        )
                        .children(branch.as_ref().map(|_| div().flex_none().child("\u{b7}")))
                        .children(branch.map(|b| {
                            let mut branch = self
                                .clipped(
                                    cx,
                                    format!("pane-branch:{address}"),
                                    b,
                                    1,
                                    (!quick).then(|| t("pane.details.openHint")),
                                )
                                .link_if(!quick)
                                .on_click(open_branch)
                                .min_w(self.ui(BRANCH_MIN));
                            // The folder has the room; the branch gives way eight times as fast (down to a short
                            // stub, so it never vanishes), because the folder tells more about where the pane is.
                            branch.style().flex_shrink = Some(8.0);
                            branch
                        })),
                )
                .children(toolbar)
                .into_any_element(),
        )
    }

    /// One pane of the layout: the line on top, its terminal (or a loading hint), a ring that shows whether it has the
    /// keyboard, and the pane's own problem in a corner. A click on it chooses the pane.
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `ring`: whether to draw the ring (not for a pane that is alone).
    /// - `cx`: the view context.
    fn leaf_view(&self, address: &str, ring: bool, cx: &mut Context<Self>) -> AnyElement {
        self.leaf_view_in(address, ring, false, cx)
    }

    /// [`Self::leaf_view`] in a place that says whether it is the floating window.
    ///
    /// A pane that floats leaves its place in the tab empty (the same terminal view is drawn in the window, never twice).
    ///
    /// # Parameters
    /// - `address`: the pane (a quick terminal's address too, in the window).
    /// - `ring`: whether to draw the ring (not for a pane that is alone, nor in the floating window).
    /// - `in_float`: whether this is the floating window's drawing of the pane.
    /// - `cx`: the view context.
    pub(super) fn leaf_view_in(
        &self,
        address: &str,
        ring: bool,
        in_float: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        // The place of a lifted pane: empty, with the page colour (the pane itself is in the floating window).
        if !in_float && self.is_lifted(address) {
            return div()
                .id(SharedString::from(format!("lifted-{address}")))
                .size_full()
                .bg(p.background)
                .into_any_element();
        }
        // A quick terminal is in no space: a click on it chooses nothing.
        let quick = self.float_kind_of(address) == Some(FloatKind::Quick);
        self.set_link_context(address, cx);
        self.set_read_context(address, cx);
        self.set_history_context(address, cx);
        let terminal = self.panes.get(address);
        let screen: AnyElement = match terminal {
            Some(terminal) => div()
                .size_full()
                .child(terminal.view.clone())
                .into_any_element(),
            None => self.blank(t("common.loading")),
        };
        let header = self.pane_header(address, cx);
        let focused = self.model.selection.pane.as_deref() == Some(address);
        let chosen = address.to_owned();
        let menu_target = address.to_owned();
        // The leaf holds two boxes laid over each other, both placed by their distance from the leaf's edges: the
        // content (the screen, what a click chooses) is `GAP + RING` px in, the outline is `GAP` px in. The gap and the
        // outline take no click, so the grab strip of a divider can lie over them without choosing a pane. A pane that
        // is alone has no outline and no gap.
        let leaf = div()
            .id(SharedString::from(format!("leaf-{address}")))
            .size_full()
            .relative()
            .overflow_hidden();
        let content = if ring {
            let inset = px(GAP + RING);
            div()
                .absolute()
                .top(inset)
                .left(inset)
                .right(inset)
                .bottom(inset)
        } else {
            div().size_full().relative()
        }
        // The line on top and the screen under it, one above the other.
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _window, cx| {
                // The terminal view takes the keyboard itself; the window only learns which pane is chosen.
                if !quick && this.model.selection.pane.as_deref() != Some(chosen.as_str()) {
                    this.model.select_pane(&chosen);
                    cx.notify();
                }
            }),
        )
        // A right click anywhere on the pane (its line and its screen) opens the pane's menu, with all the buttons of the
        // line's pill. It is taken in the capture phase, before the terminal view sees it, so an agent that asks for
        // mouse reports does not get the right button (the owner's choice: the menu is on any area). A quick terminal
        // is different: it runs a program with a mouse logic of its own (a file manager that edits on a right click), so
        // while that program tracks the mouse and the click is on its screen, the click goes to it and the menu only
        // opens elsewhere (the pane's line, a program that does not track the mouse) or with Shift held. While a swap
        // waits, the cover over the pane hides this box from the pointer, so the right click only ends the wait.
        .capture_any_mouse_down(cx.listener(
            move |this, ev: &MouseDownEvent, window, cx| {
                if ev.button != MouseButton::Right {
                    return;
                }
                if quick && this.program_takes_right_click(&menu_target, ev, cx) {
                    return;
                }
                if this.open_pane_menu(&menu_target, ev.position, window, cx) {
                    cx.stop_propagation();
                }
            },
        ));
        // A pane without the keyboard is veiled with the screen's own page colour, so the focused one stands out even
        // where the accent is pale. The veil takes no mouse events, so a click still reaches the terminal.
        // The "Copied" note: a small dark bubble at the bottom centre of the screen, only on the pane that copied. It has
        // no handlers, so a click goes through it to the screen. The colours are the hover hints' (rule 5: from the theme).
        let copied = self
            .note
            .as_ref()
            .filter(|(pane, _)| pane == address)
            .map(|(_, key)| {
                let (fill, ink) = crate::hover_tip::bubble_colours(p.background, p.foreground);
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(self.ui(COPIED_GAP))
                    .px_3()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .max_w_full()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(fill)
                            .text_color(ink)
                            .text_sm()
                            .child(t(key)),
                    )
            });
        // The note "another window sets the size": a small bubble at the bottom right of the screen. The strip around it
        // takes no click (as the "Copied" note); the bubble itself does, and a click gives this window the size. The colours are the hover hints' (rule 5: from the theme).
        let size_note = terminal
            .and_then(|_| self.size_notes.shown(address, Instant::now()))
            .map(|(cols, rows)| {
                let (fill, ink) = crate::hover_tip::bubble_colours(p.background, p.foreground);
                let pane = address.to_owned();
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(self.ui(COPIED_GAP))
                    .px_2()
                    .flex()
                    .justify_end()
                    .child(
                        div()
                            .id(SharedString::from(format!("size-note-{address}")))
                            // In a narrow pane the sentence takes more lines; without this its start would be cut off.
                            .min_w_0()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(fill)
                            .text_color(ink)
                            .text_sm()
                            .cursor_pointer()
                            .occlude()
                            .child(tf("desktop.pane.sizeElsewhere", &[&cols, &rows]))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.take_pane_size(&pane, cx);
                                }),
                            ),
                    )
            });
        // The veil lies under the pane's line, not over it: the buttons on the line must keep their own colours (a veiled
        // close mark would look grey and a veiled button disabled).
        let veil = (ring && !focused).then(|| {
            div()
                .absolute()
                .top(self.ui(PANE_HEAD))
                .left_0()
                .right_0()
                .bottom_0()
                .bg(p.background.opacity(INACTIVE_VEIL))
        });
        // The outline is a rounded border without a fill, painted after the content: a rounded border cannot clip
        // the terminal inside it (the engine's clip is a rectangle), but nothing of the terminal reaches the corners
        // (its own padding is wider than the gap) and the outline covers the corners of the content's box. It is
        // always laid out and only its colour changes (the accent for the pane that has the keyboard, nothing visible
        // for the others). `rounded_md` is 6 px.
        let outline = ring.then(|| {
            let inset = px(GAP);
            div()
                .absolute()
                .top(inset)
                .left(inset)
                .right(inset)
                .bottom(inset)
                .rounded_md()
                .border_1()
                .border_color(if focused {
                    p.accent
                } else {
                    p.background.opacity(0.0)
                })
        });
        // While a swap waits, every pane of the tab is covered by a box that takes the click: the starting pane ends
        // the wait (a click on itself cancels), another pane swaps places with it. The box is only a faint accent
        // tint (stronger on the starting pane and under the pointer), so the screens stay readable; it lies over the
        // content's box and takes the click away from the terminal.
        let pick = self.swapping.as_ref().filter(|_| ring).map(|source| {
            let (from, to) = (source == address, address.to_owned());
            let inset = px(GAP + RING);
            let cover = div()
                .id(SharedString::from(format!("swap-pick-{address}")))
                .absolute()
                .top(inset)
                .left(inset)
                .right(inset)
                .bottom(inset)
                .occlude()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.finish_swap(&to, cx);
                    }),
                )
                // A right click on a pane only ends the wait, as it does anywhere else.
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.cancel_swap(cx);
                    }),
                );
            if from {
                cover.bg(p.accent.opacity(PICK_SOURCE))
            } else {
                cover
                    .bg(p.accent.opacity(PICK_REST))
                    .hover(|s| s.bg(p.accent.opacity(PICK_HOVER)))
            }
        });
        leaf.child(
            content
                .children(header)
                // The terminal fills what the line leaves; its problem sits in the corner of the screen, under the line.
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(screen)
                        // Over the screen and under the notes: the button in the corner, or the panel it opened.
                        .children(self.conversation_button(address, cx))
                        .children(self.conversation_view(address, cx))
                        .children(copied)
                        .children(size_note)
                        .children(terminal.and_then(|terminal| terminal.problem.clone()).map(
                            |problem| {
                                div()
                                    .absolute()
                                    .top_0()
                                    .right_0()
                                    .p_1()
                                    .text_xs()
                                    .text_color(p.blocked)
                                    .child(problem)
                            },
                        )),
                )
                .children(veil),
        )
        .children(outline)
        .children(pick)
        .into_any_element()
    }

    /// A part of the layout: a pane, or two parts with a divider between them.
    ///
    /// # Parameters
    /// - `node`: the part.
    /// - `path`: the way from the root to this part (filled in while going down).
    /// - `shown`: the tab group.
    /// - `cx`: the view context.
    fn node_view(
        &self,
        node: &SplitNode,
        path: &mut Path,
        shown: &Shown,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let (dir, ratio, first, second) = match node {
            SplitNode::Leaf { pane } => return self.leaf_view(pane, true, cx),
            SplitNode::Split {
                dir,
                ratio,
                first,
                second,
            } => (*dir, *ratio, first, second),
        };
        let here: Path = path.clone();
        path.push(Side::First);
        let a = self.node_view(first, path, shown, cx);
        path.pop();
        path.push(Side::Second);
        let b = self.node_view(second, path, shown, cx);
        path.pop();
        let side_by_side = dir == SplitDir::Right;
        // The share is a flex factor: the two factors add up to 1000, so the parts fill the room however the ratio
        // rounds (a sum below 1 would leave part of it empty).
        let part = |child: AnyElement, grow: f32, min: (f32, f32)| {
            let part = div()
                .flex_1()
                .flex_grow(grow * 1000.0)
                .min_w(px(min.0))
                .min_h(px(min.1))
                .overflow_hidden();
            if side_by_side {
                part.h_full()
            } else {
                part.w_full()
            }
            .child(child)
        };
        let drag = DividerDrag {
            machine: shown.machine.clone(),
            tab: shown.key.clone(),
            path: here.clone(),
        };
        let key = path_key(&here);
        // The divider takes `DIVIDER` px between the two parts. The strip the pointer can grab is `GRAB` px wide and
        // centred on it, so it reaches a little into the rings beside it; the line inside it is drawn in the
        // divider's own width and turns accent while the strip is under the pointer.
        let name = SharedString::from(format!("divider-{key}"));
        let overhang = (GRAB - DIVIDER) / 2.0;
        let line = div()
            .absolute()
            .bg(p.border)
            .group_hover(name.clone(), |s| s.bg(p.accent));
        let strip = div()
            .id(name.clone())
            .group(name)
            .absolute()
            .on_drag(drag.clone(), |_, _, _, cx| cx.new(|_| NoGhost));
        let divider = div().flex_none().relative();
        let divider = if side_by_side {
            divider.w(px(DIVIDER)).h_full().child(
                strip
                    .top_0()
                    .h_full()
                    .left(px(-overhang))
                    .w(px(GRAB))
                    .cursor_col_resize()
                    .child(line.top_0().h_full().left(px(overhang)).w(px(DIVIDER))),
            )
        } else {
            divider.h(px(DIVIDER)).w_full().child(
                strip
                    .left_0()
                    .w_full()
                    .top(px(-overhang))
                    .h(px(GRAB))
                    .cursor_row_resize()
                    .child(line.left_0().w_full().top(px(overhang)).h(px(DIVIDER))),
            )
        };
        let container = if side_by_side { h_flex() } else { v_flex() };
        container
            .id(SharedString::from(format!("split-{key}")))
            .size_full()
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<DividerDrag>, _window, cx| {
                    // Every split hears every divider drag: only the one the divider belongs to answers.
                    let carried = event.drag(cx).clone();
                    if carried.machine == drag.machine
                        && carried.tab == drag.tab
                        && carried.path == drag.path
                    {
                        this.drag_divider(&carried, event.event.position, event.bounds, cx);
                    }
                },
            ))
            .child(part(a, ratio, split::min_size(first)))
            .child(divider)
            .child(part(b, 1.0 - ratio, split::min_size(second)))
            .into_any_element()
    }
}

/// The text key of the note that tells why a copy of the stored history failed.
///
/// # Parameters
/// - `note`: the news from the terminal view.
// TEST:terminal_area::tests[every_copy_note_has_its_own_text]
fn copy_note_key(note: CopyNote) -> &'static str {
    match note {
        CopyNote::TooBig => "desktop.copy.tooBig",
        CopyNote::Failed => "desktop.copy.failed",
    }
}

/// The text key of the note that tells why a paste of files or a picture left something out.
///
/// # Parameters
/// - `why`: the reason the terminal view gave.
// TEST:terminal_area::tests[every_refusal_has_its_own_text]
fn refusal_key(why: Refusal) -> &'static str {
    match why {
        Refusal::Unsafe => "desktop.paste.unsafe",
        Refusal::Folder => "desktop.paste.folder",
        Refusal::TooBig => "desktop.paste.tooBig",
        Refusal::Failed => "desktop.paste.failed",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CopyNote, HeadAction, PaneRole, Refusal, SwapWait, ToolFacts, ToolState, copy_note_key,
        refusal_key, tools_for,
    };

    /// A pane in its place in a tab of three panes, on a machine that answers, with nothing floating or waiting.
    fn placed() -> ToolFacts {
        ToolFacts {
            role: PaneRole::Placed,
            swap: SwapWait::No,
            covered: false,
            float_blocks_lift: false,
            tab_panes: 3,
            connected: true,
            adopting: false,
        }
    }

    /// The actions of a list of buttons, in order.
    fn actions(tools: &[(HeadAction, ToolState)]) -> Vec<HeadAction> {
        tools.iter().map(|(a, _)| *a).collect()
    }

    #[test]
    fn a_pane_in_its_place_has_six_buttons() {
        use HeadAction::*;
        let tools = tools_for(&placed());
        assert_eq!(
            actions(&tools),
            [Find, Swap, Float, SplitRight, SplitDown, Close]
        );
        assert!(tools.iter().all(|(_, state)| *state == ToolState::On));
        // A lone pane has nobody to swap with (finding still works).
        let lone = tools_for(&ToolFacts {
            tab_panes: 1,
            ..placed()
        });
        assert_eq!(lone[0], (Find, ToolState::On));
        assert_eq!(lone[1], (Swap, ToolState::Off));
        // A machine that does not answer cannot start a terminal; swapping and lifting still work.
        let offline = tools_for(&ToolFacts {
            connected: false,
            ..placed()
        });
        assert_eq!(offline[0], (Find, ToolState::On));
        assert_eq!(offline[2], (Float, ToolState::On));
        assert_eq!(offline[3], (SplitRight, ToolState::Off));
        assert_eq!(offline[4], (SplitDown, ToolState::Off));
        // A floating terminal over the panes: only closing works (a pane under a window cannot be searched from its
        // line either, the find page would search the window).
        let covered = tools_for(&ToolFacts {
            covered: true,
            float_blocks_lift: true,
            ..placed()
        });
        let working: Vec<_> = covered
            .iter()
            .filter(|(_, s)| *s == ToolState::On)
            .map(|(a, _)| *a)
            .collect();
        assert_eq!(working, [Close]);
    }

    #[test]
    fn a_hidden_float_leaves_the_other_buttons_working() {
        use HeadAction::*;
        // A hidden quick window is not on the screen (`covered` is false) and does not refuse a lift either (see
        // `DogrApp::can_lift`): every button of a pane in its place works.
        let tools = tools_for(&placed());
        assert_eq!(tools[0], (Find, ToolState::On));
        assert_eq!(tools[1], (Swap, ToolState::On));
        assert_eq!(tools[2], (Float, ToolState::On));
        assert_eq!(tools[3], (SplitRight, ToolState::On));
        assert_eq!(tools[4], (SplitDown, ToolState::On));
        assert_eq!(tools[5], (Close, ToolState::On));
    }

    #[test]
    fn a_window_in_the_way_dims_only_float() {
        use HeadAction::*;
        // Lifting is refused (a window is starting, or one floats over another tab) while the screen is free.
        let tools = tools_for(&ToolFacts {
            float_blocks_lift: true,
            ..placed()
        });
        assert_eq!(tools[1], (Swap, ToolState::On));
        assert_eq!(tools[2], (Float, ToolState::Off));
        assert_eq!(tools[3], (SplitRight, ToolState::On));
    }

    #[test]
    fn a_swap_wait_leaves_one_lit_button() {
        use HeadAction::*;
        // The pane the swap started from keeps one lit button (the hint points at it); the others have none.
        let here = tools_for(&ToolFacts {
            swap: SwapWait::Here,
            ..placed()
        });
        assert_eq!(here, [(Swap, ToolState::Lit)]);
        let elsewhere = tools_for(&ToolFacts {
            swap: SwapWait::Elsewhere,
            ..placed()
        });
        assert!(elsewhere.is_empty());
    }

    #[test]
    fn a_lifted_pane_and_a_quick_terminal_have_their_own() {
        use HeadAction::*;
        let lifted = tools_for(&ToolFacts {
            role: PaneRole::Lifted,
            covered: true,
            ..placed()
        });
        assert_eq!(
            lifted,
            [
                (Find, ToolState::On),
                (PutBack, ToolState::On),
                (Close, ToolState::On)
            ]
        );
        let quick = tools_for(&ToolFacts {
            role: PaneRole::Quick,
            covered: true,
            ..placed()
        });
        assert_eq!(actions(&quick), [Find, AddRight, AddLeft, Hide, Close]);
        assert!(quick.iter().all(|(_, state)| *state == ToolState::On));
        // While another terminal is being added to the tab, adding this one waits.
        let busy = tools_for(&ToolFacts {
            role: PaneRole::Quick,
            adopting: true,
            ..placed()
        });
        assert_eq!(busy[0], (Find, ToolState::On));
        assert_eq!(busy[1], (AddRight, ToolState::Off));
        assert_eq!(busy[2], (AddLeft, ToolState::Off));
        assert_eq!(busy[3], (Hide, ToolState::On));
    }

    #[test]
    fn every_button_has_a_text_and_an_id_of_its_own() {
        use HeadAction::*;
        let all = [
            Find, Swap, Float, SplitRight, SplitDown, Close, PutBack, Hide, AddRight, AddLeft,
        ];
        for (i, a) in all.iter().enumerate() {
            assert!(!all[..i].iter().any(|b| b.id() == a.id()), "{a:?} id");
            assert!(crate::i18n::t(a.text_key()) != a.text_key(), "{a:?} text");
        }
    }

    #[test]
    fn every_copy_note_has_its_own_text() {
        let keys = [CopyNote::TooBig, CopyNote::Failed].map(copy_note_key);
        for (i, key) in keys.iter().enumerate() {
            assert!(key.starts_with("desktop.copy."));
            assert!(!keys[..i].contains(key), "{key} is used twice");
            assert!(crate::i18n::t(key) != *key, "{key} has a text");
        }
    }

    #[test]
    fn every_refusal_has_its_own_text() {
        let keys = [
            Refusal::Unsafe,
            Refusal::Folder,
            Refusal::TooBig,
            Refusal::Failed,
        ]
        .map(refusal_key);
        for (i, key) in keys.iter().enumerate() {
            assert!(key.starts_with("desktop.paste."));
            assert!(!keys[..i].contains(key), "{key} is used twice");
        }
    }
}
