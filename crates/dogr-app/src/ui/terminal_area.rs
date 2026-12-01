//! The terminal column of the main window (step G8 of `docs/design.md`).
//!
//! The column has a thin bar (where the chosen pane is, the screen / chat switch, and two buttons that split the
//! focused pane) and, below it, the terminals of the chosen tab group. One pane fills the column; several panes are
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
use crate::split::{self, DIVIDER, Path, Side};
use crate::store::{SplitDir, SplitNode};
use dogr_hc::git;
use dogr_term::paste::Refusal;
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
/// The side in pixels of a small button at the right end of that line (the minimize button of a quick terminal's window,
/// the "put back" mark of a lifted pane's window).
const HEAD_BUTTON: f32 = 20.0;
/// The least width in pixels the branch keeps on that line (about eight letters) when the folder needs the room.
const BRANCH_MIN: f32 = 56.0;
/// The width in pixels of the menu a right click on a pane opens (five buttons, one above the other; the German and
/// Russian names of the splits are the longest).
pub(super) const PANE_MENU_WIDTH: f32 = 190.0;
/// The width in pixels of the menu a right click on a quick terminal opens ("Add to right", "Add to left" and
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
const REFUSED_SHOW: Duration = Duration::from_millis(4000);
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

/// The id of the bar's swap button, which is also the name under which it notes where it is drawn
/// ([`DogrApp::track`]): the hint of a swap points at it.
const SWAP_BUTTON: &str = "bar-swap";

/// What a button of the bar does to the chosen pane.
#[derive(Clone, Copy)]
enum BarAction {
    /// Splits the pane (right: side by side, down: one above the other).
    Split(SplitDir),
    /// Starts the wait of a swap: the next click on a pane changes places with it.
    Swap,
    /// Lifts the pane into the floating window.
    Float,
}

/// How a button of the bar looks and whether a click works.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BarState {
    /// Dimmed: a click does nothing.
    Off,
    /// Normal: a click works.
    On,
    /// In the accent: a click works and the button's action is waiting for the next click (a swap).
    Lit,
}

impl BarState {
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

impl DogrApp {
    /// The tab group of the chosen pane, if a pane is chosen.
    pub(super) fn shown(&self) -> Option<Shown> {
        let machine = self.model.selected_machine()?;
        let space = self.model.selected_space()?;
        let tab = self.model.selected_tab()?;
        Some(Shown {
            machine: machine_key(machine).to_owned(),
            key: store::splits_key(&space.id, &tab.id),
            panes: tab.panes.iter().map(|p| p.address.clone()).collect(),
        })
    }

    /// The panes the terminal column draws now: the chosen pane's whole tab group.
    ///
    /// # Returns
    /// Their addresses; just the chosen pane when its tab cannot be found; empty with no pane chosen.
    pub(super) fn shown_panes(&self) -> Vec<String> {
        match self.shown() {
            Some(shown) => shown.panes,
            None => self.model.selection.pane.iter().cloned().collect(),
        }
    }

    /// The addresses of the panes of one tab.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `key`: the tab's key in the store.
    pub(super) fn panes_of(&self, machine: &str, key: &str) -> Vec<String> {
        let Some(machine) = self.model.machine(machine) else {
            return Vec::new();
        };
        machine
            .spaces
            .iter()
            .flat_map(|s| s.tabs.iter().map(move |t| (s, t)))
            .find(|(s, t)| store::splits_key(&s.id, &t.id) == key)
            .map(|(_, t)| t.panes.iter().map(|p| p.address.clone()).collect())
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
        for machine in &self.model.world.machines {
            if !machine.connected() || machine.spaces.is_empty() {
                continue;
            }
            let key = machine_key(machine);
            for (space, tab) in machine
                .spaces
                .iter()
                .flat_map(|s| s.tabs.iter().map(move |t| (s, t)))
            {
                let tab_key = store::splits_key(&space.id, &tab.id);
                let panes: Vec<String> = tab.panes.iter().map(|p| p.address.clone()).collect();
                let fitted = split::fit(self.store.splits(key, &tab_key), &panes);
                if fitted.as_ref() != self.store.splits(key, &tab_key) {
                    changes.push((key.to_owned(), tab_key, fitted));
                }
            }
        }
        for (machine, tab, tree) in changes {
            self.store.set_splits(&machine, &tab, tree, now);
        }
        self.flush_store();
    }

    /// Saves a layout a divider drag changed, once the drag is over (called from the frame).
    pub(super) fn finish_divider_drag(&mut self) {
        if self.divider_dirty {
            self.divider_dirty = false;
            self.flush_store();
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
        let machine_key = shown.machine.clone();
        // The folder of the focused pane when git could be asked about it; else the machine's own home.
        let cwd = Some(focus.cwd.clone()).filter(|c| git::askable(c));
        let focus = focus.address.clone();
        let (Some(space), Some(tab)) = (
            self.model.selected_space().map(|s| s.id.clone()),
            self.model.selected_tab().map(|t| t.id.clone()),
        ) else {
            return;
        };
        let launch = Launch {
            argv: session::shell_argv(self.scratch, !machine_key.is_empty()),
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
            // Kept in memory while the divider moves; written when the drag is over.
            self.store
                .set_splits(&drag.machine, &drag.tab, Some(tree), store::now_secs());
            self.divider_dirty = true;
            cx.notify();
        }
    }

    /// One of the small icon buttons of the bar: swap, float, split right and split down. Each acts on the chosen pane.
    /// The button notes where it is drawn under its id ([`DogrApp::track`]), so a hint can point at it.
    ///
    /// # Parameters
    /// - `id`: the element's id (also its name in the anchor book).
    /// - `icon`: the picture.
    /// - `tip`: the tooltip text.
    /// - `state`: whether a click does anything, and whether the button is drawn in the accent (its action is waiting
    ///   for the next click).
    /// - `action`: what a click does.
    /// - `cx`: the view context.
    // TEST:split::tests[two_panes_swap_places_and_nothing_else_moves]
    fn bar_button(
        &self,
        id: &'static str,
        icon: Icon,
        tip: SharedString,
        state: BarState,
        action: BarAction,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let base = div()
            .id(id)
            .relative()
            .size(self.ui(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .tip(self, cx, id, tip);
        if state != BarState::Off {
            let base = if state == BarState::Lit {
                base.bg(p.accent).text_color(p.accent_foreground)
            } else {
                base.text_color(p.muted)
                    .hover(|s| s.bg(p.hover).text_color(p.foreground))
            };
            base.cursor_pointer()
                .on_click(cx.listener(move |this, _, _window, cx| {
                    cx.stop_propagation();
                    this.run_bar_action(action, cx);
                }))
        } else {
            base.text_color(p.dim)
        }
        .child(icon.size_4())
        .child(self.track(id))
    }

    /// Does what a button of the bar asks, to the chosen pane.
    ///
    /// # Parameters
    /// - `action`: what to do.
    /// - `cx`: the view context.
    fn run_bar_action(&mut self, action: BarAction, cx: &mut Context<Self>) {
        let Some(address) = self.model.selected_pane().map(|p| p.address.clone()) else {
            return;
        };
        match action {
            BarAction::Split(dir) => self.split_focused(dir, cx),
            BarAction::Swap => self.start_swap(&address, cx),
            BarAction::Float => self.lift_pane(&address, cx),
        }
    }

    /// The terminal column: a bar with only the function buttons (swap, float and the two split buttons, all acting on
    /// the chosen pane) and the terminals of the chosen tab group below. What is known about a pane (its folder and branch) is on the pane's own top line, see
    /// [`Self::pane_header`].
    ///
    /// The iOS app has one more button in its bar, the switch between the screen and the chat. It is left out until the
    /// chat view exists (the desktop has only the screen in this version); it would be one more button here.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn terminal_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let pane = self.model.selected_pane();
        let shown = self.shown();
        // A split and a quick command need a chosen pane and a machine that answers.
        let can_start = shown.is_some()
            && self
                .model
                .selected_machine()
                .is_some_and(MachineWorld::connected);
        // A floating terminal covers the panes: nothing can be split, swapped or lifted under it.
        let free = self.float.is_none();
        let can_split = can_start && free;
        // Swap and float act on the chosen pane when it is in the tab group on show; a swap needs a second pane.
        let chosen_in_tab = pane
            .zip(shown.as_ref())
            .is_some_and(|(pn, shown)| shown.panes.contains(&pn.address));
        let can_float = chosen_in_tab && free;
        let can_swap = can_float && shown.as_ref().is_some_and(|s| s.panes.len() >= 2);
        let buttons = h_flex()
            .flex_none()
            .gap_1()
            // The settings gear, when the terminal column is the first one drawn (see `ui/chrome_area.rs`).
            .children(self.terminal_bar_gear(cx))
            // Swap is lit (accent) while its wait for the next click lasts; the hint of the wait points at it.
            .child(self.bar_button(
                SWAP_BUTTON,
                swap_icon(),
                t("desktop.pane.swap"),
                if self.swapping.is_some() {
                    BarState::Lit
                } else {
                    BarState::from_enabled(can_swap)
                },
                BarAction::Swap,
                cx,
            ))
            .child(self.bar_button(
                "bar-float",
                crate::icons::float_icon(),
                t("desktop.float.float"),
                BarState::from_enabled(can_float),
                BarAction::Float,
                cx,
            ))
            .child(self.bar_button(
                "split-right",
                Icon::new(IconName::PanelRight),
                t("desktop.split.right"),
                BarState::from_enabled(can_split),
                BarAction::Split(SplitDir::Right),
                cx,
            ))
            .child(self.bar_button(
                "split-down",
                Icon::new(IconName::PanelBottom),
                t("desktop.split.down"),
                BarState::from_enabled(can_split),
                BarAction::Split(SplitDir::Down),
                cx,
            ))
            .into_any_element();
        let content: AnyElement = match &shown {
            Some(shown) => self.tab_content(shown, cx),
            // A pane is chosen but its tab group cannot be found (the world changed under the choice).
            None if pane.is_some() => self.blank(t("common.loading")),
            None if self.model.selection.machine.is_none() => {
                self.blank(t("blank.terminal.machine"))
            }
            None => self.blank(t("blank.terminal.pane")),
        };
        // A problem of the whole connection, in the corner over the screen (a pane's own problem is drawn on the pane).
        let own = pane
            .and_then(|pn| self.panes.get(&pn.address))
            .is_some_and(|terminal| terminal.problem.is_some());
        let status = (!own && !self.status.is_empty()).then(|| self.status.clone());
        v_flex()
            .size_full()
            .bg(p.background)
            // The left of the bar is empty (it drags the window on macOS, and holds the window buttons, the app's picture
            // and its name when the other columns are folded away): the buttons are the whole bar.
            .child(self.bar(self.terminal_title(can_start, cx), Some(buttons), cx))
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
    /// buttons and the edit button, left-aligned; the rest of it drags the window on macOS.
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
            .child(self.drag_handle(div().flex_1().h_full(), cx))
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

    /// Shows a short note at the bottom of a pane (a small dark bubble) and takes it away after `hold`.
    ///
    /// # Parameters
    /// - `address`: the pane that shows it; one note at a time on the whole window, the newest wins.
    /// - `key`: the localisation key of the text.
    /// - `hold`: how long it stays.
    /// - `cx`: the view context (the wait runs on it).
    fn show_note(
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
    /// - `address`: the terminal's address.
    ///
    /// # Returns
    /// Columns and rows, or `None` when the terminal is not listed or the core gave no size.
    fn core_grid(&self, address: &str) -> Option<(u16, u16)> {
        let world = &self.model.world;
        let pane = world.pane(address).or_else(|| {
            world
                .floats
                .iter()
                .map(|f| &f.pane)
                .find(|p| p.address == address)
        })?;
        (pane.cols > 0 && pane.rows > 0).then_some((pane.cols, pane.rows))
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
        addresses.extend(
            self.model
                .world
                .floats
                .iter()
                .map(|f| f.pane.address.clone()),
        );
        let looks: Vec<_> = addresses
            .into_iter()
            .filter_map(|address| {
                let view = self.panes.get(&address)?.view.read(cx);
                let here = (view.vt.cols, view.vt.rows);
                let core = self.core_grid(&address);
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

    /// The person clicked the note "another window sets the size": this window's grid is told to the program, which
    /// makes this window the one the core follows, and the note goes away at once.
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

    /// Opens the menu of a pane at the pointer: what a right click anywhere on the pane does. The pane is chosen first
    /// (as a left click does), so the menu and the bar's buttons act on the same pane.
    ///
    /// # Parameters
    /// - `address`: the pane that was clicked.
    /// - `at`: where the pointer is, in window coordinates (the menu's arrow points there).
    /// - `window`: the window (the keyboard goes to the menu, so Esc works).
    /// - `cx`: the view context.
    fn open_pane_menu(
        &mut self,
        address: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
    }

    /// The menu a right click on a pane opens: five bordered buttons, one above the other, each with a picture and its
    /// name. "Swap" starts the wait of a swap and shows its hint (it needs a second pane in the tab), "Float" lifts the
    /// pane into the floating window (a lifted pane has "Put back" in its place), "Split right" and "Split down"
    /// split the pane, and "Close" (in the colour of the details window's "Remove pane" button) ends the pane's
    /// program at once (no question; the details window's "Remove pane" still asks). A button that cannot work now
    /// (no second pane, a floating terminal over the panes, the machine is not reachable) is drawn disabled. A quick
    /// terminal has its own three buttons instead (it is in no tab).
    ///
    /// # Parameters
    /// - `pop`: the window (a [`InfoPop::PaneMenu`]).
    /// - `cx`: the view context.
    // TEST:split::tests[two_panes_swap_places_and_nothing_else_moves]
    pub(super) fn pane_menu_pop(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        let InfoPop::PaneMenu { address } = pop else {
            return div().into_any_element();
        };
        // A quick terminal has its own menu: it is in no tab, so it can be added to one or closed.
        if self.float_kind_of(address) == Some(FloatKind::Quick) {
            let adopting = self.float.as_ref().is_some_and(|f| f.adopting);
            return v_flex()
                .p_2()
                .gap_2()
                .child(
                    Button::new("float-add-right")
                        .outline()
                        .icon(IconName::PanelRight)
                        .label(t("desktop.float.addRight"))
                        .disabled(adopting)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_pop(cx);
                            this.add_float_to_tab(false, cx);
                        })),
                )
                .child(
                    Button::new("float-add-left")
                        .outline()
                        .icon(IconName::PanelLeft)
                        .label(t("desktop.float.addLeft"))
                        .disabled(adopting)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_pop(cx);
                            this.add_float_to_tab(true, cx);
                        })),
                )
                .child(
                    Button::new("float-close")
                        .danger()
                        .border_1()
                        .border_color(self.palette.blocked)
                        .icon(IconName::Close)
                        .label(t("common.close"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_pop(cx);
                            this.close_float(cx);
                        })),
                )
                .into_any_element();
        }
        // Swapping needs a second pane in the same tab group, and no floating terminal over them.
        let panes = self.shown_panes();
        let free = self.float.is_none();
        let can_swap = panes.len() >= 2 && panes.contains(address) && free;
        // Only one terminal floats at a time.
        let can_float = panes.contains(address) && free;
        // A split starts a terminal on the pane's machine; the chosen pane is this one (the right click chose it).
        let can_split = can_float
            && self.model.selection.pane.as_deref() == Some(address.as_str())
            && self
                .model
                .selected_machine()
                .is_some_and(MachineWorld::connected);
        let lifted = self.is_lifted(address);
        let (swap, close, lift) = (address.clone(), address.clone(), address.clone());
        v_flex()
            .p_2()
            .gap_2()
            .child(
                Button::new("pane-menu-swap")
                    .outline()
                    .icon(swap_icon())
                    .label(t("desktop.pane.swap"))
                    .disabled(!can_swap)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // The window closes first (it gives the keyboard back to the terminal), then the wait starts.
                        this.close_pop(cx);
                        this.start_swap(&swap, cx);
                    })),
            )
            .child(if lifted {
                // The pane already floats: the button gives it back its place.
                Button::new("pane-menu-float")
                    .outline()
                    .icon(IconName::Close)
                    .label(t("desktop.float.putBack"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_pop(cx);
                        this.put_back(cx);
                    }))
            } else {
                Button::new("pane-menu-float")
                    .outline()
                    .icon(crate::icons::float_icon())
                    .label(t("desktop.float.float"))
                    .disabled(!can_float)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_pop(cx);
                        this.lift_pane(&lift, cx);
                    }))
            })
            .child(
                Button::new("pane-menu-split-right")
                    .outline()
                    .icon(IconName::PanelRight)
                    .label(t("desktop.split.right"))
                    .disabled(!can_split)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_pop(cx);
                        this.split_focused(SplitDir::Right, cx);
                    })),
            )
            .child(
                Button::new("pane-menu-split-down")
                    .outline()
                    .icon(IconName::PanelBottom)
                    .label(t("desktop.split.down"))
                    .disabled(!can_split)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_pop(cx);
                        this.split_focused(SplitDir::Down, cx);
                    })),
            )
            .child(
                Button::new("pane-menu-close")
                    .danger()
                    // The same fill as "Remove pane"; the border is the red of the text, so both buttons have one.
                    .border_1()
                    .border_color(self.palette.blocked)
                    .icon(IconName::Close)
                    .label(t("common.close"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_pop(cx);
                        this.close_pane(close.clone(), cx);
                    })),
            )
            .into_any_element()
    }

    /// The hint of a swap: a bubble under the bar's swap button, with an arrow that points at the button. It takes no
    /// click, so the click that picks the other pane (or ends the wait) goes through it, and it goes away with the wait.
    ///
    /// # Returns
    /// The hint, or `None` when no swap waits or the button is not on screen (its column is folded away).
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
    /// pane, like a click anywhere in it. The line has no button of its own (the actions are the bar's buttons and the
    /// menu of a right click on the pane, see [`Self::pane_menu_pop`]); only a floating window's pane has one at the
    /// right end (minimize, or put back).
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The line; `None` when the pane is not in the world (it has just gone).
    // TEST:hover_tip::tests[a_text_is_cut_when_the_drawn_text_differs]
    fn pane_header(
        &self,
        address: &str,
        in_float: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = &self.palette;
        // A quick terminal is in no space: its machine and folder come from the floating terminal itself, and its
        // folder and branch open no details window (there is no pane to describe).
        let quick = self.float_kind_of(address) == Some(FloatKind::Quick);
        let (machine, pane) = if quick {
            let float = self.float.as_ref()?;
            (
                float.machine.clone(),
                &self.model.world.float(address)?.pane,
            )
        } else {
            let (machine, _, _, pane) = self.find_pane(address)?;
            (machine_key(machine).to_owned(), pane)
        };
        let facts = spaces_area::askable_facts(self, &machine, &pane.cwd);
        let branch = workspaces::git_branch(facts);
        // The whole folder: the line gives it all the room it has, and a folder that does not fit loses its start.
        let path = pane.cwd.trim().to_owned();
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
        // A pane has no button on its line: its actions are the bar's buttons and the menu of a right click
        // ([`Self::pane_menu_pop`]). Only the window of a floating terminal has one, at the right end of the line.
        // A lifted pane, drawn in the floating window, has a close mark: it puts the pane back.
        let put_back = in_float && self.float_kind_of(address) == Some(FloatKind::Lifted);
        // A quick terminal's window has a minus button: it hides the window (the terminal keeps running) and its quick
        // button brings it back.
        let minimize =
            (in_float && self.float_kind_of(address) == Some(FloatKind::Quick)).then(|| {
                div()
                    .id(SharedString::from(format!("pane-minimize-{address}")))
                    .size(self.ui(HEAD_BUTTON))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_color(p.muted)
                    .hover(|s| s.bg(p.hover).text_color(p.foreground))
                    .tip(
                        self,
                        cx,
                        format!("pane-minimize-{address}"),
                        t("desktop.float.minimize"),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.minimize_float(cx);
                    }))
                    .child(Icon::new(IconName::Minus).size_4())
            });
        let put_back_button = put_back.then(|| {
            div()
                .id(SharedString::from(format!("pane-put-back-{address}")))
                .size(self.ui(HEAD_BUTTON))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .cursor_pointer()
                .text_color(p.muted)
                .hover(|s| s.bg(p.hover).text_color(p.foreground))
                .tip(
                    self,
                    cx,
                    format!("pane-put-back-{address}"),
                    t("desktop.float.putBack"),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.put_back(cx);
                }))
                .child(Icon::new(IconName::Close).size_4())
        });
        Some(
            h_flex()
                .id(SharedString::from(format!("pane-head-{address}")))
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
                .children(minimize)
                .children(put_back_button)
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
        let terminal = self.panes.get(address);
        let screen: AnyElement = match terminal {
            Some(terminal) => div()
                .size_full()
                .child(terminal.view.clone())
                .into_any_element(),
            None => self.blank(t("common.loading")),
        };
        let header = self.pane_header(address, in_float, cx);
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
        // A right click anywhere on the pane (its top line and its screen) opens the pane's menu. It is taken in the
        // capture phase, before the terminal view sees it, so a program that asks for mouse reports does not get
        // the right button (the owner's choice: the menu is on any area). While a swap waits, the cover over the pane
        // hides this box from the pointer, so the right click only ends the wait.
        .capture_any_mouse_down(cx.listener(
            move |this, ev: &MouseDownEvent, window, cx| {
                if ev.button == MouseButton::Right {
                    cx.stop_propagation();
                    this.open_pane_menu(&menu_target, ev.position, window, cx);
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
                    .flex()
                    .justify_center()
                    .child(
                        div()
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
        // takes no click (as the "Copied" note); the bubble itself does, and a click makes this window the one the
        // core follows. The colours are the hover hints' (rule 5: from the theme).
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
        let veil = (ring && !focused).then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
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
    use super::{Refusal, refusal_key};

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
