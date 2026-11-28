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
use gpui_kit::component::tooltip::Tooltip;
use std::time::{Duration, Instant};

/// How long a split waits for its new pane to show up in the world before it is forgotten.
const PENDING_LIFE: Duration = Duration::from_secs(15);

/// The width in pixels of the ring that wraps the focused pane on all four sides (as wide as the line of a divider).
/// The ring is always laid out, in the accent colour for the focused pane and invisible for the others, so the screens
/// do not shift when the focus moves. The engine only offers fixed steps, so `leaf_view` writes `border_2`.
const RING: f32 = 2.0;

/// The width in pixels of the empty space between the edge of a pane's box (where the divider's line or the edge of the
/// column is) and its ring. The engine only offers fixed steps, so `leaf_view` writes `p_0p5` (2 px).
const GAP: f32 = 2.0;

// TEST:compile-time (the ring and the gap are as wide as the divider's line, and they are the 2 px steps `leaf_view` writes)
const _: () = assert!(RING == DIVIDER && GAP == DIVIDER && RING == 2.0);

/// The width in pixels of the strip of a divider that the pointer can grab: the thin line and a little of the gap
/// beside it (never as much as the ring and the gap together, so a press on the ring box still reaches no pane).
const GRAB: f32 = 8.0;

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
struct NoGhost;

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
            .size(px(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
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

    /// The terminal column: a bar with the pane's place, the view switch and the split buttons, and the terminals of
    /// the chosen tab group below.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn terminal_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let pane = self.model.selected_pane();
        // Where the pane is: data, not language, so it is shown as it is.
        let place: String = match (
            self.model.selected_machine(),
            self.model.selected_space(),
            pane,
        ) {
            (Some(m), Some(s), Some(pn)) => {
                format!(
                    "{} / {} \u{b7} {}",
                    self.machine_title(m),
                    s.label,
                    pn.agent
                )
            }
            (Some(m), _, _) => self.machine_title(m),
            _ => String::new(),
        };
        // The screen / chat switch: only the screen exists in version 1, the chat is kept for later.
        let switch = h_flex()
            .flex_none()
            .gap_1()
            .child(
                div()
                    .px_2()
                    .rounded_sm()
                    .bg(p.selected)
                    .text_xs()
                    .child(t("pane.mode.screen")),
            )
            .child(
                div()
                    .px_2()
                    .rounded_sm()
                    .text_xs()
                    .text_color(p.dim)
                    .child(t("pane.mode.chat")),
            );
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
        let title = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_center()
            .child(div().min_w_0().truncate().text_color(p.muted).child(place))
            .children(pane.map(|_| switch));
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
            .child(self.bar(title, Some(buttons)))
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

    /// One pane of the layout: its terminal (or a loading hint), a ring that shows whether it has the keyboard, and the
    /// pane's own problem in a corner. A click on it chooses the pane.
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
        let focused = self.model.selection.pane.as_deref() == Some(address);
        let chosen = address.to_owned();
        // Boxes inside each other: the leaf leaves `GAP` px between the divider (or the column's edge) and the ring;
        // the shell keeps `RING` px free for the ring; the content is what a click chooses (the gap and the ring take
        // no click, so the grab strip of a divider can lie over them without choosing a pane).
        let leaf = div()
            .id(SharedString::from(format!("leaf-{address}")))
            .size_full()
            .relative()
            .overflow_hidden();
        let leaf = if ring { leaf.p_0p5() } else { leaf };
        let shell = div().size_full().relative();
        let shell = if ring { shell.p_0p5() } else { shell };
        let content = div().size_full().relative().on_mouse_down(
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
        // The ring is drawn last, over the shell's whole box, as a rounded border without a fill: a rounded border
        // cannot clip the terminal inside it (the engine's clip is a rectangle), but nothing of the terminal reaches
        // the corners (its own padding is wider than the ring), and the ring covers the square corners of its box.
        // It is always laid out and only its colour changes (the accent for the pane that has the keyboard, nothing
        // visible for the others), so the screens do not shift when the focus moves. `rounded_md` is 6 px.
        let outline = ring.then(|| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded_md()
                .border_2()
                .border_color(if focused {
                    p.accent
                } else {
                    p.background.opacity(0.0)
                })
        });
        leaf.child(
            shell
                .child(
                    content.child(screen).children(veil).children(
                        terminal
                            .and_then(|terminal| terminal.problem.clone())
                            .map(|problem| {
                                div()
                                    .absolute()
                                    .top_0()
                                    .right_0()
                                    .p_1()
                                    .text_xs()
                                    .text_color(p.blocked)
                                    .child(problem)
                            }),
                    ),
                )
                .children(outline),
        )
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
