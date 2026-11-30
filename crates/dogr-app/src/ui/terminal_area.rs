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
use super::*;
use crate::split::{self, DIVIDER, Path, Side};
use crate::store::{SplitDir, SplitNode};
use dogr_hc::git;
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
/// The side in pixels of the "more" (three dots) button at the right end of that line.
const MORE_BUTTON: f32 = 20.0;
/// The width in pixels of the small window the "more" button opens (two buttons, one above the other).
pub(super) const PANE_MENU_WIDTH: f32 = 150.0;
/// How opaque the accent is over a pane that waits to be picked for a swap, at rest and under the pointer, and over
/// the pane the swap started from.
const PICK_REST: f32 = 0.06;
const PICK_HOVER: f32 = 0.18;
const PICK_SOURCE: f32 = 0.22;
/// How opaque the fill of that line is: half, so the screen's own background shows through a little (the owner's
/// choice of 2026-11-28).
const PANE_HEAD_FILL: f32 = 0.5;
/// Space left free around a picture's preview, on every side, in px.
const PREVIEW_MARGIN: f32 = 12.0;
/// How much of the page colour covers the screen behind a preview (the text stays faintly readable).
const PREVIEW_VEIL: f32 = 0.7;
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
    machine: String,
    /// The tab's key in the store.
    tab: String,
    /// The pane that was split.
    focus: String,
    /// The pane the split made.
    new: String,
    /// Which way the room was divided.
    dir: SplitDir,
    /// When the split was asked for.
    since: Instant,
}

/// The tab group the terminal column shows now.
struct Shown {
    /// The machine's key.
    machine: String,
    /// The tab's key in the store.
    key: String,
    /// The addresses of its panes in the core's order.
    panes: Vec<String>,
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

/// The name under which a pane's "more" button notes where it is drawn ([`DogrApp::track`]): the small window it opens
/// and the hint of a swap point at it.
///
/// # Parameters
/// - `address`: the pane.
fn more_key(address: &str) -> String {
    format!("pane-more:{address}")
}

impl DogrApp {
    /// The tab group of the chosen pane, if a pane is chosen.
    fn shown(&self) -> Option<Shown> {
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
    fn panes_of(&self, machine: &str, key: &str) -> Vec<String> {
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
                let tree = split::add_pane(
                    self.store.splits(&ask.machine, &ask.tab),
                    &panes,
                    &ask.focus,
                    &ask.new,
                    ask.dir,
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

    /// One of the two small icon buttons of the bar.
    ///
    /// # Parameters
    /// - `id`: the element's id.
    /// - `icon`: the picture.
    /// - `tip`: the tooltip text.
    /// - `enabled`: whether a click does anything.
    /// - `dir`: which split a click makes.
    /// - `cx`: the view context.
    fn split_button(
        &self,
        id: &'static str,
        icon: IconName,
        tip: SharedString,
        enabled: bool,
        dir: SplitDir,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let base = div()
            .id(id)
            .size(self.ui(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .tip(self, cx, id, tip);
        if enabled {
            base.text_color(p.muted)
                .hover(|s| s.bg(p.hover).text_color(p.foreground))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _window, cx| {
                    cx.stop_propagation();
                    this.split_focused(dir, cx);
                }))
        } else {
            base.text_color(p.dim)
        }
        .child(Icon::new(icon).size_4())
    }

    /// The terminal column: a bar with only the function buttons (the two split buttons) and the terminals of the chosen
    /// tab group below. What is known about a pane (its folder and branch) is on the pane's own top line, see
    /// [`Self::pane_header`].
    ///
    /// The iOS app has one more button in its bar, the switch between the screen and the chat. It is left out until the
    /// chat view exists (the desktop has only the screen in this version); it would be the third button here.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn terminal_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let pane = self.model.selected_pane();
        let shown = self.shown();
        // A split needs a chosen pane and a machine that answers.
        let can_split = shown.is_some()
            && self
                .model
                .selected_machine()
                .is_some_and(MachineWorld::connected);
        let buttons = h_flex()
            .flex_none()
            .gap_1()
            .child(self.split_button(
                "split-right",
                IconName::PanelRight,
                t("desktop.split.right"),
                can_split,
                SplitDir::Right,
                cx,
            ))
            .child(self.split_button(
                "split-down",
                IconName::PanelBottom,
                t("desktop.split.down"),
                can_split,
                SplitDir::Down,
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
            // The left of the bar stays empty: the buttons are the whole bar.
            .child(self.bar(div(), Some(buttons)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(content)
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
        self.preview = None;
        cx.notify();
    }

    /// Shows a picture the person clicked in a terminal, big, in the middle of that pane.
    ///
    /// # Parameters
    /// - `address`: the pane whose terminal was clicked.
    /// - `clicked`: the picture, its size on the screen and the room the screen has.
    /// - `cx`: the view context.
    // TEST:images::tests[the_preview_is_twice_as_big_unless_the_pane_is_too_small]
    pub(super) fn show_preview(
        &mut self,
        address: &str,
        clicked: &PictureClicked,
        cx: &mut Context<Self>,
    ) {
        // The pane is chosen by the same click (the terminal takes the keyboard), the preview follows it.
        self.preview = Some(Preview {
            address: address.to_owned(),
            image: clicked.image.clone(),
            size: preview_size(clicked.size, clicked.area, PREVIEW_MARGIN),
        });
        cx.notify();
    }

    /// A click on the preview: it ends.
    fn close_preview(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // The click was for the preview, not for the pane under it.
        cx.stop_propagation();
        self.preview = None;
        cx.notify();
    }

    /// Ends the preview of a pane that is no longer on screen (closed, or its tab was left), so it does not come back
    /// when the pane is shown again.
    pub(super) fn settle_preview(&mut self) {
        if let Some(preview) = &self.preview
            && !self.shown_panes().contains(&preview.address)
        {
            self.preview = None;
        }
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

    /// The small window of a pane's "more" button: two bordered buttons, one above the other, each with a picture and
    /// its name: "Swap" (only when the tab has another pane to change places with), which starts the wait of a swap
    /// and shows its hint, and "Close" (in the colour of the details window's "Remove pane" button), which ends the
    /// pane's program at once (no question; the details window's "Remove pane" still asks).
    ///
    /// # Parameters
    /// - `pop`: the window (a [`InfoPop::PaneMore`]).
    /// - `cx`: the view context.
    // TEST:split::tests[two_panes_swap_places_and_nothing_else_moves]
    pub(super) fn pane_more_pop(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        let InfoPop::PaneMore { address } = pop else {
            return div().into_any_element();
        };
        // Swapping needs a second pane in the same tab group.
        let panes = self.shown_panes();
        let can_swap = panes.len() >= 2 && panes.contains(address);
        let (swap, close) = (address.clone(), address.clone());
        v_flex()
            .p_2()
            .gap_2()
            .children(can_swap.then(|| {
                Button::new("pane-more-swap")
                    .outline()
                    .icon(swap_icon())
                    .label(t("desktop.pane.swap"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // The window closes first (it gives the keyboard back to the terminal), then the wait starts.
                        this.close_pop(cx);
                        this.start_swap(&swap, cx);
                    }))
            }))
            .child(
                Button::new("pane-more-close")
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

    /// The hint of a swap: a bubble under the "more" button of the pane the swap started from, with an arrow that
    /// points at the button. It takes no click, so the click that picks the other pane (or ends the wait) goes through
    /// it, and it goes away with the wait.
    ///
    /// # Returns
    /// The hint, or `None` when no swap waits or the button is not on screen (its column is folded away).
    pub(super) fn swap_hint(&self) -> Option<Hint> {
        let source = self.swapping.as_deref()?;
        let anchor = *self.anchors.borrow().get(&more_key(source))?;
        (anchor.size.width > px(0.0))
            .then(|| Hint::new(anchor, self.palette.clone(), t("desktop.swap.tip")))
    }

    /// The line on top of a pane: its folder, a dot, and its branch. The line itself is not a button: only the folder
    /// text and the branch text are clickable (underlined under the pointer) and open the pane's details (the same
    /// window as a right click on its row in the workspace list); a click on the rest of the line only chooses the
    /// pane, like a click anywhere in it. The right end of the line holds the "more" button (three dots), which opens a
    /// small window with "Swap" (only in a tab with other panes) and "Close", see [`Self::pane_more_pop`].
    ///
    /// # Parameters
    /// - `address`: the pane.
    /// - `cx`: the view context (the click handlers).
    ///
    /// # Returns
    /// The line; `None` when the pane is not in the world (it has just gone).
    // TEST:workspaces[the_pane_line_keeps_the_end_of_the_path]
    fn pane_header(&self, address: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = &self.palette;
        let (machine, _, _, pane) = self.find_pane(address)?;
        let facts = spaces_area::askable_facts(self, machine_key(machine), &pane.cwd);
        let branch = workspaces::git_branch(facts);
        let path = workspaces::path_label(&pane.cwd);
        let key = format!("pane-head:{address}");
        // What a click on the folder or on the branch does: opens the details, pointing at the line. The line notes
        // where it is drawn (`key`), so the window's arrow has something to point at. Each text gets its own handler.
        let (path_target, path_key) = (address.to_owned(), key.clone());
        let open_path = cx.listener(move |this, _: &ClickEvent, window, cx| {
            let pop = InfoPop::Pane {
                address: path_target.clone(),
                page: Page::Details,
            };
            let anchor = this.trigger(&path_key, window);
            this.open_info(pop, anchor, window, cx);
        });
        let (branch_target, branch_key) = (address.to_owned(), key.clone());
        let open_branch = cx.listener(move |this, _: &ClickEvent, window, cx| {
            let pop = InfoPop::Pane {
                address: branch_target.clone(),
                page: Page::Details,
            };
            let anchor = this.trigger(&branch_key, window);
            this.open_info(pop, anchor, window, cx);
        });
        // The "more" button: a small square at the right end, lit (accent) while its small window is open or while its
        // pane waits for the other pane of a swap. Its click stops here, so it does not also open the details the line
        // opens. The element notes where it is drawn (`more_key`): the small window and the hint of a swap point at it.
        let more_key = more_key(address);
        let open_more = more_key.clone();
        let menu_open = matches!(
            &self.info_pop,
            Some(InfoPop::PaneMore { address: open }) if open == address
        );
        let lit = menu_open || self.swapping.as_deref() == Some(address);
        let more_button = {
            let tip = t("desktop.pane.more");
            let start = address.to_owned();
            let button = div()
                .id(SharedString::from(format!("pane-more-{address}")))
                .relative()
                .size(self.ui(MORE_BUTTON))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .cursor_pointer()
                .tip(self, cx, format!("pane-more-{address}"), tip)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let pop = InfoPop::PaneMore {
                        address: start.clone(),
                    };
                    let anchor = this.trigger(&open_more, window);
                    this.open_info(pop, anchor, window, cx);
                }))
                .child(self.track(more_key));
            if lit {
                button
                    .bg(p.accent)
                    .text_color(p.accent_foreground)
                    .child(Icon::new(IconName::Ellipsis).size_4())
            } else {
                button
                    .text_color(p.muted)
                    .hover(|s| s.bg(p.hover).text_color(p.foreground))
                    .child(Icon::new(IconName::Ellipsis).size_4())
            }
        };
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
                // The folder and the branch each give way (are cut) when the pane is narrow, neither pushes the other out;
                // together they take what the "more" button leaves.
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .items_center()
                        .child(
                            self.clipped(
                                cx,
                                format!("pane-path:{address}"),
                                path,
                                1,
                                Some(t("pane.details.openHint")),
                            )
                            .link()
                            .on_click(open_path),
                        )
                        .children(branch.as_ref().map(|_| div().flex_none().child("\u{b7}")))
                        .children(branch.map(|b| {
                            self.clipped(
                                cx,
                                format!("pane-branch:{address}"),
                                b,
                                1,
                                Some(t("pane.details.openHint")),
                            )
                            .link()
                            .on_click(open_branch)
                        })),
                )
                .child(more_button)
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
        let p = &self.palette;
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
                if this.model.selection.pane.as_deref() != Some(chosen.as_str()) {
                    this.model.select_pane(&chosen);
                    cx.notify();
                }
            }),
        );
        // A pane without the keyboard is veiled with the screen's own page colour, so the focused one stands out even
        // where the accent is pale. The veil takes no mouse events, so a click still reaches the terminal.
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
        // A picture that was clicked in this pane's terminal: the screen is veiled and the picture lies in the middle of
        // it at twice its size (smaller when the screen is small). The box takes every click, so nothing reaches the
        // terminal under it, and a click on it (left or right) closes it.
        let preview = self
            .preview
            .as_ref()
            .filter(|preview| preview.address == address)
            .map(|preview| {
                div()
                    .id(SharedString::from(format!("preview-{address}")))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(p.background.opacity(PREVIEW_VEIL))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::close_preview))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::close_preview))
                    .child(
                        div()
                            .border_1()
                            .border_color(p.border)
                            .bg(p.background)
                            .child(
                                img(preview.image.clone())
                                    // The shape of the screen's copy, as the program asked for it (a picture
                                    // that was stretched to a cell box stays stretched), not the data's shape.
                                    .object_fit(ObjectFit::Fill)
                                    .w(preview.size.width)
                                    .h(preview.size.height),
                            ),
                    )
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
                        ))
                        .children(preview),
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
