//! The workspaces column of the main window (step G5 of `docs/design.md`).
//!
//! It draws the header with its three switches, the tree of workspace cards (worktrees inside their main checkout,
//! other cards folded to a row of dots when the fold switch is on), the flat urgency list, and the small windows of a
//! workspace and of a pane (details, rename, close). It also keeps the git facts of the folders on screen fresh.
//!
//! What a card shows is decided by the pure module [`crate::workspaces`]; this file only draws it and wires clicks.
//! It is a child module of `ui` so that it can reach the private fields of [`DogrApp`].
use super::drag_area::Slot;
use super::tree_area::{Trunk, row_line_key, stopped_key};
use super::*;
use crate::card_lines;
use crate::reorder::Container;
use crate::status_dot::{DOT_SIDE, DotLook, DotShape};
use crate::store::Mode;
use crate::workspaces::Lead;
use dogr_hc::{git, programs};
use dogr_shell::{LinkState, Machine, Tab, Workspace};
use gpui_kit::base::SelectableText;
use gpui_kit::component::switch::Switch;
use std::time::{Duration, Instant};

/// How often the git facts are looked at (a fact is only fetched again when it is older than [`git::LIFE`]).
const GIT_TICK: Duration = Duration::from_secs(2);

/// How often the window is drawn again so that the times on the pane rows (`<1m`, `5m`, `2h`) move on. Same as herdr-app's
/// agents list (30 s): the times count whole minutes, so half a minute is the most one can be behind.
const AGE_TICK: Duration = Duration::from_secs(30);

/// The anchor key of the plus in the column's header (the pop-up of a new workspace points at it).
pub(super) const NEW_SPACE_KEY: &str = "new-space";

/// The height of one line of a card's header: the mark and the plus are centred on it, and a name of two lines starts at
/// its top.
const HEADER_LINE: f32 = 22.0;
/// The size of a worktree card's title at a scale of 100 %, in logical pixels: one less than the 14 of the window's own
/// text (`text_sm`), which the title of a first-level card keeps.
const WORKTREE_TITLE_SIZE: f32 = 13.0;

/// The line height of the two count lines of the header, in logical pixels at a scale of 100 % (two lines make 24 and
/// fit the bar).
pub(super) const COUNT_LINE: f32 = 12.0;

/// The gap a tagged first-level card leaves above its header so that the tag in its corner does not cover the header and
/// the top of the card does not look squeezed (the tag is about 18 px high, the card's own padding is 8 px).
const TAG_SPACER: f32 = 16.0;

/// The side of the space's square mark at the start of the first line of a pane row of the urgency list (at a scale of
/// 100 %), in logical pixels.
const ROW_MARK: f32 = 14.0;

/// How strong the card or row of a machine that cannot be reached is drawn (its last facts, faded).
const AWAY_OPACITY: f32 = 0.5;

/// How much of the accent lies behind the box of a commander inside a card.
const COMMANDER_TINT: f32 = 0.10;

/// The same while the pointer is on it.
const COMMANDER_HOVER: f32 = 0.16;

/// The same when it is the chosen pane.
const COMMANDER_CHOSEN: f32 = 0.24;

/// How strong the outline of that box is; the chosen one has the full accent.
const COMMANDER_EDGE: f32 = 0.45;

/// The side of the commander's badge inside a card, at 100 %: as high as the two lines beside it.
const BADGE_SIDE: f32 = 30.0;

/// The side of pi's picture in front of the dots of the agents a commander directs, at 100 %.
const DIRECTED_ICON: f32 = 12.0;

/// The height of the second line of a commander's box at 100 %: that of a line of its text, so that the box is as high with
/// dots in it as with words.
const COMMANDER_LINE: f32 = 19.5;

/// The ring in the ground's colour around the status dot on the commander's badge, which keeps the two apart.
const COMMANDER_RING: f32 = 2.0;

/// How faded the card of a worktree whose folder was deleted outside Dogr is drawn (grey, but still readable).
const MISSING_OPACITY: f32 = 0.55;

/// The start of the anchor key of the plus on a workspace card (`card-plus:<machine>:<space>`).
const CARD_PLUS_KEY: &str = "card-plus";

/// The page a workspace or pane pop window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    /// The facts about the workspace or pane, with the buttons to rename and close it.
    Details,
    /// The page that renames it (a local alias, see [`crate::store`]); the field is [`DogrApp::rename_input`].
    Rename,
    /// The question "Close it?" before the panes end.
    Remove,
    /// The page that changes a workspace's folder (a form; see `ui/folder_area.rs`; only workspaces have it).
    Folder,
    /// The question of a worktree card whose folder was deleted outside Dogr: restore it from its branch, remove the
    /// card, or leave it (see `ui/missing_area.rs`).
    Missing,
}

impl InfoPop {
    /// The same window on another page.
    ///
    /// # Parameters
    /// - `page`: the page to show.
    ///
    /// # Returns
    /// The window of a workspace or pane on that page; any other window is returned unchanged.
    pub(super) fn with_page(&self, page: Page) -> InfoPop {
        match self {
            InfoPop::Space { machine, space, .. } => InfoPop::Space {
                machine: machine.clone(),
                space: space.clone(),
                page,
            },
            InfoPop::Pane { address, .. } => InfoPop::Pane {
                address: address.clone(),
                page,
            },
            other => other.clone(),
        }
    }
}

/// What every card of one draw has in common.
pub(super) struct CardContext {
    /// The machine's key.
    pub(super) machine: String,
    /// Whether the cards that are not chosen fold to a row of dots.
    pub(super) fold: bool,
    /// The chosen space.
    pub(super) chosen: Option<String>,
    /// Whether cards and tab groups can be dragged (the tree is whole: the filter is off).
    pub(super) reorder: bool,
    /// Whether a first-level card carries the machine's tag in its corner (the merged list of a group of machines).
    pub(super) tagged: bool,
    /// Whether the card's machine cannot be reached: the card shows the last facts, faded.
    pub(super) away: bool,
}

/// The machine a pane row of a merged list belongs to, drawn as the tag in the top-left corner of the row's card (the same
/// tag a first-level card of the merged tree carries, [`DogrApp::corner_tag`]).
pub(super) struct RowTag<'a> {
    /// The machine.
    pub(super) machine: &'a Machine,
    /// Whether it cannot be reached (the row is faded).
    pub(super) away: bool,
}

/// The current time in milliseconds since the Unix epoch (the unit of the core's status times).
pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// A run of text the person can select with the mouse and copy (drag, double click for a word, triple click for a line,
/// then Cmd+C). The details windows draw all their words with it, so nothing in them needs a "Copy" button.
///
/// The window's selection layer is the root of the window (`gpui_kit::open_window`), so nothing else is needed. Each run
/// owns its selection; the text takes its size, colour and weight from the element it is put in.
///
/// # Parameters
/// - `id`: the run's identity. Two runs under the same parent must not share one, or they would share their selection;
///   a page names each of its runs (`space-folder`, `info-value-<label>`, ...).
/// - `text`: the words.
///
/// # Returns
/// The element to put where a plain text child would go.
pub(super) fn selectable(
    id: impl Into<SharedString>,
    text: impl Into<SharedString>,
) -> SelectableText {
    SelectableText::new(ElementId::Name(id.into()), text)
}

/// A quiet label above its value: one fact of a details page. The label can be selected and copied; the value is drawn
/// by the caller (use [`info_text_row`] when it is plain text, so that it can be selected too).
///
/// # Parameters
/// - `palette`: the colours.
/// - `label`: what the fact is.
/// - `value`: the fact.
pub(super) fn info_row(palette: &Palette, label: SharedString, value: AnyElement) -> Div {
    let id = format!("info-label-{label}");
    v_flex()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(palette.muted)
                .child(selectable(id, label)),
        )
        .child(div().min_w_0().child(value))
}

/// A quiet label above a plain-text value, both of which can be selected and copied.
///
/// # Parameters
/// - `palette`: the colours.
/// - `label`: what the fact is. It also names the value's run, so a page must not have two rows with the same label.
/// - `value`: the fact, as words.
///
/// Selecting needs a real window (the selection layer is the window's root), so it is checked by hand, not by a test.
pub(super) fn info_text_row(
    palette: &Palette,
    label: SharedString,
    value: impl Into<SharedString>,
) -> Div {
    let id = format!("info-value-{label}");
    info_row(palette, label, selectable(id, value).into_any_element())
}

/// The key of the text that names a level of urgency ("Waiting for you", "Working", ...).
///
/// # Parameters
/// - `level`: how urgent the agent is.
fn level_text(level: Level) -> &'static str {
    match level {
        Level::Needs => "triage.needs",
        Level::Ready => "triage.ready",
        Level::Working => "triage.working",
        Level::Recent => "triage.recent",
    }
}

impl DogrApp {
    /// Starts the timer that keeps the git facts of the folders on screen fresh.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn start_git_timer(&mut self, cx: &mut Context<Self>) {
        self._git_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(GIT_TICK).await;
                if this
                    .update(cx, |app, cx| {
                        app.refresh_git(cx);
                        app.refresh_gone(cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    /// Starts the timer that draws the window again every [`AGE_TICK`] so that the times on the pane rows do not stand
    /// still while nothing else changes.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn start_age_timer(&mut self, cx: &mut Context<Self>) {
        self._age_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGE_TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    /// Starts the timer that makes a working status dot blink: every [`status_dot::BLINK_STEP`] it asks for a redraw, but
    /// only when a working dot was drawn since the last step, so a window with no working agent stays idle.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:status_dot[a_drawn_working_dot_asks_for_the_next_frame_once]
    pub(super) fn start_blink_timer(&mut self, cx: &mut Context<Self>) {
        self._blink_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(crate::status_dot::BLINK_STEP)
                    .await;
                if crate::status_dot::take_blink_asked()
                    && this.update(cx, |_, cx| cx.notify()).is_err()
                {
                    return;
                }
            }
        }));
    }

    /// Asks every connected machine for the git facts of the folders its cards show, when the last answer is old.
    /// One question per machine runs at a time and its answer redraws the column.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:workspaces[git_line_hides_what_the_title_says]
    pub(super) fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        for machine in &self.model.world.machines {
            // A backend that runs no program for us (a Rex server) has no folders to ask git about.
            let Some(handle) = self.exec_handle(&machine.id) else {
                continue;
            };
            if !machine.connected() {
                continue;
            }
            let key = machine_key(machine).to_owned();
            let folders = workspaces::folders_on_screen(machine);
            self.git.retain(&key, &folders);
            let due = self.git.due(&key, &folders, now);
            // One question at a time per machine: `begin` says no while the last one runs.
            if due.is_empty() || !self.git.begin(&key) {
                continue;
            }
            let on = machine.id.clone();
            cx.spawn(async move |this, cx| {
                let asked = due.clone();
                let found = cx
                    .background_executor()
                    .spawn(async move { git::fetch(handle.as_ref(), &on, &due).ok() })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    app.git.finish(&key, &asked, found, Instant::now());
                    // A linked worktree seen now is remembered, so that its card survives the folder being deleted.
                    app.remember_worktrees(&key);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The workspaces column: the header and the list of the chosen machine.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    pub(super) fn spaces_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        // A group of several machines is one merged list; a group of one machine is that machine's own list.
        let merged = self.merged_group();
        let machine = if merged.is_some() {
            None
        } else {
            self.model.selected_machine()
        };
        let key = machine.map(machine_key).unwrap_or_default().to_owned();
        let group_id = merged.as_ref().map(|g| g.id.clone());
        let has_list = merged.is_some() || machine.is_some();
        let count: usize = match &merged {
            Some(group) => group
                .machines
                .iter()
                .filter_map(|k| self.model.machine(k))
                .map(|m| m.workspaces.len())
                .sum(),
            None => machine.map_or(0, |m| m.workspaces.len()),
        };
        // The panes of all those spaces, for the second line of the header.
        let pane_total: usize = match &merged {
            Some(group) => group
                .machines
                .iter()
                .filter_map(|k| self.model.machine(k))
                .map(MachineView::pane_count)
                .sum(),
            None => machine.map_or(0, MachineView::pane_count),
        };
        // The mode and the fold belong to the group's own listing, or to the machine.
        let (mode, fold) = self.scope_listing(group_id.as_deref(), &key);
        let body: AnyElement = match machine {
            None if merged.is_some() => {
                let group = merged.as_ref().expect("checked just above");
                self.group_body(group, mode, fold, cx)
            }
            None => self.blank(t("blank.workspaces")),
            Some(m) if m.workspaces.is_empty() => {
                // A machine is connecting while its link says so.
                let connecting = m.link == LinkState::Connecting;
                self.blank(t(if connecting {
                    "overview.connecting"
                } else {
                    "overview.empty.title"
                }))
            }
            Some(m) => self.spaces_body(m, &key, mode, fold, cx),
        };
        // A space can only be made on a machine that can be reached: the chosen machine, or one of the group's.
        let usable: Vec<String> = match &merged {
            Some(group) => group
                .machines
                .iter()
                .filter_map(|k| self.model.machine(k))
                .filter(|m| m.connected())
                .map(|m| machine_key(m).to_owned())
                .collect(),
            None => machine
                .filter(|m| m.connected())
                .map(|m| machine_key(m).to_owned())
                .into_iter()
                .collect(),
        };
        // The switches, from the left: fold the cards (the tree only), the order of the list, and the filter for what
        // needs you.
        let mut right = h_flex().items_center();
        if has_list {
            let tint = p.blocked;
            let filter_key = key.clone();
            let mode_group = group_id.clone();
            // Only the tree has cards to fold.
            if mode == Mode::Tree {
                let fold_key = key.clone();
                let fold_group = group_id.clone();
                right = right.child(self.header_switch(
                    "fold-cards",
                    IconName::Minimize,
                    fold,
                    p.accent,
                    t("workspaces.fold"),
                    move |this, _, cx| {
                        let next = !this.scope_listing(fold_group.as_deref(), &fold_key).1;
                        this.set_scope_fold(fold_group.as_deref(), &fold_key, next);
                        this.flush_store();
                        cx.notify();
                    },
                    cx,
                ));
            }
            right = right
                .child(self.header_switch(
                    "list-mode",
                    if mode == Mode::Tree {
                        IconName::Menu
                    } else {
                        IconName::SortDescending
                    },
                    false,
                    p.foreground,
                    t(if mode == Mode::Tree {
                        "workspaces.mode.tree"
                    } else {
                        "workspaces.mode.urgency"
                    }),
                    move |this, _, cx| {
                        let next = if this.scope_listing(mode_group.as_deref(), &filter_key).0
                            == Mode::Tree
                        {
                            Mode::Urgency
                        } else {
                            Mode::Tree
                        };
                        this.set_scope_mode(mode_group.as_deref(), &filter_key, next);
                        this.flush_store();
                        cx.notify();
                    },
                    cx,
                ))
                .child(self.header_switch(
                    "needs-filter",
                    IconName::Bell,
                    self.only_needs,
                    tint,
                    t("overview.needsYou"),
                    |this, _, cx| {
                        this.only_needs = !this.only_needs;
                        cx.notify();
                    },
                    cx,
                ));
        }
        // The plus sits right after the count (not at the far end of the bar). The page opens below it and asks for a
        // folder.
        let plus = (!usable.is_empty()).then(|| {
            self.icon_button(
                "new-space",
                IconName::Plus,
                t("manage.newSpace"),
                move |this, window, cx| {
                    let anchor = this.trigger(NEW_SPACE_KEY, window);
                    this.start_new_space(&usable, anchor, window, cx);
                },
                cx,
            )
            .child(self.track(NEW_SPACE_KEY))
        });
        // As on the phone, a chosen machine (or group) turns the title into its two counts, one above the other, in
        // letters when the words would not fit; with nothing chosen the title stays.
        let heading: AnyElement = if has_list {
            let switches = if mode == Mode::Tree { 3 } else { 2 };
            let (spaces_line, panes_line) = (
                tf("machines.count.spaces %lld", &[&count]),
                tf("machines.count.panes %lld", &[&pane_total]),
            );
            let words = layout::counts_fit(
                self.side_widths.spaces,
                self.side_widths.scale,
                switches,
                [&spaces_line, &panes_line],
            );
            let counts: AnyElement = if words {
                v_flex()
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(p.muted)
                    .text_size(self.ui(layout::COUNT_TEXT))
                    .line_height(self.ui(COUNT_LINE))
                    .child(self.clipped(cx, "spaces-count-spaces", spaces_line, 1, None))
                    .child(self.clipped(cx, "spaces-count-panes", panes_line, 1, None))
                    .into_any_element()
            } else {
                self.clipped(
                    cx,
                    "spaces-count-letters",
                    SharedString::from(format!("S{count}\u{b7}P{pane_total}")),
                    1,
                    None,
                )
                .text_color(p.muted)
                .text_size(self.ui(layout::COUNT_TEXT))
                .font_weight(FontWeight::SEMIBOLD)
                .into_any_element()
            };
            h_flex()
                .gap_1()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .child(counts)
                .children(plus)
                .into_any_element()
        } else {
            self.clipped(cx, "spaces-title", t("desktop.stage.spaces"), 1, None)
                .font_weight(FontWeight::SEMIBOLD)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .bg(p.chrome)
            // The strip with the window buttons, when this is the first column drawn (macOS, machines folded away).
            .children(self.window_strip(layout::First::Spaces, cx))
            .child(self.bar(
                // The counts give way (and are cut) before the buttons are pushed out of the narrow column.
                heading,
                has_list.then(|| right.flex_none().into_any_element()),
                cx,
            ))
            .child(body)
            .into_any_element()
    }

    /// A small icon button of the header that is on or off, with a tooltip.
    ///
    /// # Parameters
    /// - `id`: the element's id.
    /// - `icon`: the picture.
    /// - `on`: whether the switch is on (it is then drawn in `tint` on a lifted background).
    /// - `tint`: the colour of the picture while it is on.
    /// - `tip`: the tooltip text.
    /// - `action`: what a click does.
    /// - `cx`: the view context.
    #[allow(clippy::too_many_arguments)]
    fn header_switch(
        &self,
        id: &'static str,
        icon: IconName,
        on: bool,
        tint: Hsla,
        tip: SharedString,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let base = div()
            .id(id)
            .size(self.ui(20.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .cursor_pointer();
        let base = if on {
            base.bg(p.hover).text_color(tint)
        } else {
            base.text_color(p.muted)
        };
        base.hover(|s| s.bg(p.hover))
            .tip(self, cx, id, tip)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                action(this, window, cx);
            }))
            .child(Icon::new(icon).size_4())
    }

    /// The list under the header: the cards of the tree, or the flat urgency list.
    ///
    /// # Parameters
    /// - `machine`: the chosen machine (it has spaces).
    /// - `key`: its key.
    /// - `mode`: the order the person chose.
    /// - `fold`: whether cards that are not chosen fold.
    /// - `cx`: the view context.
    fn spaces_body(
        &self,
        machine: &Machine,
        key: &str,
        mode: Mode,
        fold: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let facts = |folder: &str| self.git.get(key, folder).cloned();
        // A space whose worktree folder was deleted outside Dogr stays a worktree card (grey), see `missing`.
        let gone = |space: &str| self.gone.is_gone(key, space);
        let cards = workspaces::build(&Inputs {
            machine,
            store: &self.store,
            unseen: &self.unseen,
            commanders: &self.commanders,
            git: &facts,
            gone: &gone,
            now_ms: now_ms(),
            only_needs: self.only_needs,
        });
        if cards.is_empty() {
            return self.blank(t(if self.only_needs {
                "overview.empty.needsYou"
            } else {
                "overview.empty.title"
            }));
        }
        match mode {
            Mode::Tree => {
                let context = CardContext {
                    machine: key.to_owned(),
                    fold,
                    chosen: self.model.selection.space.clone(),
                    // A filtered tree shows only some of the cards: moving among them would be a guess.
                    reorder: !self.only_needs,
                    tagged: false,
                    away: false,
                };
                let siblings: Rc<Vec<String>> =
                    Rc::new(cards.iter().map(|c| c.id.clone()).collect());
                let cards: Vec<AnyElement> = cards
                    .iter()
                    .map(|card| {
                        let slot = context.reorder.then(|| Slot {
                            machine: context.machine.clone(),
                            container: Container::Machine,
                            key: card.id.clone(),
                            siblings: Rc::clone(&siblings),
                            label: card.title.clone(),
                        });
                        self.card_view(card, &context, slot.as_ref(), cx)
                    })
                    .collect();
                Self::tree_list(cards)
            }
            Mode::Urgency => {
                // While the pointer rests over the list its order is held, so a row does not move away under a click;
                // rows that appear meanwhile go to the end. Left alone, the list follows the live order.
                let held = self.held_order();
                let rows: Vec<UrgentRow> = workspaces::urgent(&cards, held.as_deref());
                *self.held.borrow_mut() = workspaces::keys(&rows);
                let items: Vec<AnyElement> = rows
                    .iter()
                    .map(|r| {
                        // The second line is the branch alone, as in a row of a tree card (owner, 2026-12-19): the space
                        // is told by its mark at the start of the first line.
                        self.pane_row(
                            &r.row,
                            Some((r.slot, r.initial.as_str())),
                            None,
                            true,
                            false,
                            cx,
                        )
                        .into_any_element()
                    })
                    .collect();
                self.urgency_list(items, cx)
            }
        }
    }

    /// The scrolling list of cards of the tree.
    ///
    /// # Parameters
    /// - `cards`: the drawn cards.
    pub(super) fn tree_list(cards: Vec<AnyElement>) -> AnyElement {
        // A scroll bar sits at the list's right edge (shown while it scrolls, see `palette::apply_to_toolkit`).
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_2()
            // Room under the last card for the corner buttons.
            .pb(px(super::columns_area::CORNER_ROOM))
            .gap_2()
            .children(cards)
            .into_any_element()
    }

    /// The scrolling flat list of the urgency order. While the pointer rests on it the order is held (see
    /// [`DogrApp::held_order`]).
    ///
    /// # Parameters
    /// - `items`: the drawn rows.
    /// - `cx`: the view context (the hover handler).
    pub(super) fn urgency_list(
        &self,
        items: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        v_flex()
            .id("urgent-list")
            // The hover handler goes first: the scroll wrapper below no longer takes one.
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.list_hover.set(*hovered);
                // Leaving the list lets the held order go: draw the live one.
                if !*hovered {
                    cx.notify();
                }
            }))
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .p_2()
            // Room under the last row for the corner buttons.
            .pb(px(super::columns_area::CORNER_ROOM))
            .gap_1()
            .children(items)
            .into_any_element()
    }

    /// Offers the branch bar of a hovered card or pane row for this frame: it is kept when it is more exact than the one
    /// offered before (a row beats its card), see `workspaces::Bar::replaces`.
    ///
    /// # Parameters
    /// - `bar`: the bar of the hovered thing, or `None` when it has nothing to say.
    // TEST:workspaces[the_most_exact_bar_wins]
    pub(super) fn offer_bar(&self, bar: Option<workspaces::Bar>) {
        if let Some(bar) = bar {
            let mut chosen = self.bar.borrow_mut();
            if bar.replaces(chosen.as_ref()) {
                *chosen = Some(bar);
            }
        }
    }

    /// The branch bar of the thing the pointer is on in the compact tree: a bubble at the right of the card or row, over
    /// the terminal area, with the branch picture and the branch, and for a row how long its status has lasted. It takes
    /// no click (see `pop_window::Hint`), and nothing in the list moves for it.
    ///
    /// # Returns
    /// The bubble, or `None` when the pointer is on no card or row, or the thing is not on screen.
    pub(super) fn branch_bar(&self) -> Option<Hint> {
        let bar = self.bar.borrow().clone()?;
        let anchor = *self.anchors.borrow().get(&bar.anchor)?;
        (anchor.size.width > px(0.0)).then(|| {
            Hint::branch(
                anchor,
                self.palette.clone(),
                bar.branch.map(SharedString::from),
                bar.age.map(SharedString::from),
            )
        })
    }

    /// Notes that the pointer came onto or left a card or a pane row, and draws again when that changes what is known.
    ///
    /// # Parameters
    /// - `key`: the name of the card or row (`workspaces::card_hover_key`, `workspaces::row_hover_key`).
    /// - `on`: whether the pointer is on it now.
    /// - `cx`: the view context.
    pub(super) fn set_hover(&mut self, key: String, on: bool, cx: &mut Context<Self>) {
        let changed = if on {
            self.hovered.insert(key)
        } else {
            self.hovered.remove(&key)
        };
        if changed {
            cx.notify();
        }
    }

    /// The order the urgency list is held in while the pointer rests over it, if it is.
    ///
    /// # Returns
    /// The pane addresses in the held order, or `None` when the list follows the live order.
    pub(super) fn held_order(&self) -> Option<Vec<String>> {
        let held = self.held.borrow().clone();
        (self.list_hover.get() && !held.is_empty()).then_some(held)
    }

    /// The coloured square with a space's first letter.
    ///
    /// # Parameters
    /// - `slot`: the colour slot (0 to 5), see [`Palette::space`].
    /// - `initial`: the letter.
    /// - `size`: the side of the square in pixels.
    pub(super) fn avatar(&self, slot: usize, initial: &str, size: f32) -> Div {
        let p = &self.palette;
        div()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(size * 0.28))
            .bg(p.space[slot % p.space.len()])
            // The page colour reads on every one of the six theme colours, light theme or dark.
            .text_color(p.background)
            .text_size(px(size * 0.58))
            .font_weight(FontWeight::BOLD)
            .child(initial.to_owned())
    }

    /// The dots of some agents: one per agent while they fit, else one count per level. The idle dots of a row are
    /// stacked (each covers half of the one before it, drawn as plain light colours so that the overlap shows no dot
    /// through another); the others stand apart. A commander's dot is a square.
    ///
    /// # Parameters
    /// - `dots`: the agents.
    /// - `per_row`: dots in a row.
    /// - `max_rows`: rows before the dots turn into counts.
    /// - `surfaces`: the layers the dots lie on, bottom one first (the column, then the card), which the plain idle colour is
    ///   worked out from.
    ///
    /// # Returns
    /// The element, or `None` when there is no agent.
    // TEST:agent_dots[a_row_is_filled_before_the_next_one_starts, a_full_plan_turns_into_counts, idle_dots_are_stacked_and_take_less_room]
    pub(super) fn dots_view(
        &self,
        dots: &[Dot],
        per_row: usize,
        max_rows: usize,
        surfaces: &[Hsla],
    ) -> Option<AnyElement> {
        if dots.is_empty() {
            return None;
        }
        let p = &self.palette;
        Some(match agent_dots::plan(dots, per_row, max_rows) {
            // Rows start at the left edge, as the iOS app draws them.
            DotPlan::Dots(rows) => v_flex()
                .gap_1()
                .items_start()
                .children(rows.into_iter().map(|row| {
                    // The idle dots are the end of a row (the plan sorts them last): each covers half of the one before
                    // it, as one stack, while every other dot keeps its own place. The plan counted the room this way.
                    let stack_from = row.iter().position(|dot| dot.stacks()).unwrap_or(row.len());
                    let (apart, idle) = row.split_at(stack_from);
                    let overlap = px(-(DOT_SIDE * (1.0 - agent_dots::STACK_STEP)));
                    let ring = crate::status_dot::backdrop(surfaces);
                    // `flex_wrap` is a safety net: a row that the estimate of the room let be one dot too long wraps
                    // instead of running out of the card.
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(apart.iter().map(|dot| {
                            Self::dot(
                                self.level_colour(dot.level),
                                DotLook::of_level(dot.level),
                                DotShape::of(dot.commander),
                            )
                        }))
                        .children((!idle.is_empty()).then(|| {
                            h_flex().children(idle.iter().enumerate().map(|(i, dot)| {
                                // A plain light colour, not the transparent idle look: where two dots overlap, a
                                // transparent one would show the other through it.
                                let dot = Self::dot(
                                    crate::status_dot::idle_on(
                                        self.level_colour(dot.level),
                                        surfaces,
                                    ),
                                    DotLook::Still,
                                    DotShape::Round,
                                );
                                // Later dots are drawn over the earlier ones. Every dot of the stack has the thin ring
                                // in the background's colour around it, the first one too (owner, 2026-12-08), so they
                                // look alike and a dot keeps the one it lies over apart (otherwise the strip would be
                                // one bar); only the later dots are pulled over the one before.
                                let dot = dot.shadow(vec![BoxShadow {
                                    color: ring,
                                    offset: point(px(0.0), px(0.0)),
                                    blur_radius: px(0.0),
                                    spread_radius: px(1.0),
                                    inset: false,
                                }]);
                                if i == 0 { dot } else { dot.ml(overlap) }
                            }))
                        }))
                }))
                .into_any_element(),
            DotPlan::Counts(counts) => h_flex()
                .gap_2()
                .flex_wrap()
                .children(counts.into_iter().map(|(level, count)| {
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(Self::dot(
                            self.level_colour(level),
                            DotLook::of_level(level),
                            DotShape::Round,
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.muted)
                                .child(format!("\u{d7}{count}")),
                        )
                }))
                .into_any_element(),
        })
    }

    /// Chooses a workspace card that is not chosen yet: its most urgent pane, or the space itself when it has no pane.
    /// A folded card opens because it then holds the chosen space.
    ///
    /// # Parameters
    /// - `machine`: the machine the card belongs to (space ids repeat between machines).
    /// - `space`: the card's space id.
    /// - `target`: the address of the pane to choose (the one chosen last in the card, else its most urgent pane), if it
    ///   has one.
    /// - `cx`: the view context.
    fn choose_card(
        &mut self,
        machine: &str,
        space: &str,
        target: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        match target {
            Some(address) => self.model.select_pane(address),
            None => self.model.select_space_in(machine, space),
        }
        // A hidden terminal lost the keyboard focus when it left the window; give it back.
        self.focus_pending = true;
        self.ensure_attached(cx);
        cx.notify();
    }

    /// One workspace card: its mark and name, its git line, and its tab groups and worktrees (or, folded, one row of
    /// dots).
    ///
    /// An open first-level card shows its branch (the full branch, with the branch picture) in its own line only while the
    /// header's fold switch is off; with the switch on the pointer on a card, a folded one included (or on a worktree box
    /// inside it) shows the branch in a bubble at its right instead (`DogrApp::branch_bar`, owner 2026-12-08). On the chosen card the line is a
    /// button for its details.
    ///
    /// The name is a button (underlined while the pointer is on it): on a card that is not chosen it chooses the pane that
    /// was chosen last in the card (the most urgent pane when none was), on the chosen card it opens the details; a right click opens the details too. A folded card is
    /// one button as a whole: a click anywhere on it chooses it, which opens it, and a right click opens the details.
    ///
    /// # Parameters
    /// - `card`: the card.
    /// - `context`: what every card of this draw shares.
    /// - `slot`: the card's place in its list when it can be dragged (press its name and move), else `None`.
    /// - `cx`: the view context.
    pub(super) fn card_view(
        &self,
        card: &Card,
        context: &CardContext,
        slot: Option<&Slot>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let chosen = context.chosen.as_deref() == Some(card.id.as_str());
        let holds_chosen = chosen
            || card.children.iter().any(|c| {
                matches!(c, Child::Worktree(k) if context.chosen.as_deref() == Some(k.id.as_str()))
            });
        // A worktree is drawn inside an open card, so it is always open; a first-level card folds unless it holds the
        // chosen space.
        let open = !context.fold || holds_chosen || card.nested;
        // With the fold switch on (the compact tree) a card and its rows have a hover state: the pointer on them shows the
        // branch bubble and nothing in the list changes (owner, 2026-12-08). With it off there is none: every card is open
        // and the branch lines are always there.
        let hover_state = context.fold;
        let space = card.id.clone();
        let machine = context.machine.clone();
        // A worktree whose folder was deleted outside Dogr: its click asks what to do instead of opening the card.
        let missing = card.missing;
        // The pane that was chosen last in this card; the most urgent one when none was (or it is gone).
        let target = card.target().map(|r| r.key.clone());
        let menu = (machine.clone(), space.clone());
        // Ids repeat between machines, so a card is chosen with its machine.
        let pick_machine = machine.clone();
        // The folded card as a whole does what the unchosen header does.
        let fold_target = target.clone();
        let fold_machine = machine.clone();
        let fold_space = space.clone();
        let fold_menu = menu.clone();
        // The header is the trigger of the details pop-up: its arrow points at the middle of the header.
        let title_key = format!("card-title:{machine}:{space}");
        let menu_title_key = title_key.clone();
        let menu_anchor = title_key.clone();
        let fold_anchor = title_key.clone();
        // The card is a hover group: the plus in its header shows while the pointer is anywhere on the card, except on a
        // worktree box inside it (that box blocks the pointer, see the end of this function). Ids repeat between
        // machines, so the machine is part of the name.
        let card_group = SharedString::from(format!("card-group-{machine}-{}", card.id));
        let mut header = h_flex()
            .id(SharedString::from(format!("card-title-{}", card.id)))
            .gap_2()
            .items_start()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                if missing {
                    // The folded card around the header must not take the click again.
                    cx.stop_propagation();
                    let anchor = this.trigger(&title_key, window);
                    this.open_missing_page(&pick_machine, &space, anchor, window, cx);
                } else if chosen {
                    let pop = InfoPop::Space {
                        machine: machine.clone(),
                        space: space.clone(),
                        page: Page::Details,
                    };
                    let anchor = this.trigger(&title_key, window);
                    this.open_info(pop, anchor, window, cx);
                } else {
                    // The folded card around the header must not take the click again.
                    cx.stop_propagation();
                    this.choose_card(&pick_machine, &space, target.as_deref(), cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    // The folded card around the header must not open the same window again.
                    cx.stop_propagation();
                    let pop = InfoPop::Space {
                        machine: menu.0.clone(),
                        space: menu.1.clone(),
                        page: Page::Details,
                    };
                    let anchor = this.trigger(&menu_title_key, window);
                    this.open_info(pop, anchor, window, cx);
                }),
            )
            .child(self.track(format!("card-title:{}:{}", context.machine, card.id)))
            // The mark sits beside the first line of the name, which may take two.
            .child(
                div()
                    .h(self.ui(HEADER_LINE))
                    .flex_none()
                    .flex()
                    .items_center()
                    .child(if card.nested {
                        // A worktree grows out of the card it sits in: the fork picture (one stem splitting in two,
                        // not the branch picture, which marks a git branch) in the card's colour, not a letter.
                        fork_icon(self.ui(16.0), p.space[card.slot % p.space.len()])
                    } else {
                        self.avatar(card.slot, &card.initial, self.scaled(18.0))
                            .into_any_element()
                    }),
            )
            // The name takes two lines at most, then is cut with an ellipsis.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(self.ui(HEADER_LINE))
                    .flex()
                    .items_center()
                    .child({
                        // A click on the chosen card's header opens its details, on another card it opens the card.
                        let mut name = self
                            .clipped(
                                cx,
                                format!("card-name:{}:{}", context.machine, card.id),
                                card.title.clone(),
                                2,
                                Some(if chosen {
                                    t("space.details.openHint")
                                } else {
                                    t("desktop.hint.openSpace")
                                }),
                            )
                            .font_weight(FontWeight::SEMIBOLD);
                        // A worktree card's title is one point smaller than a first-level card's (13 instead of 14 at
                        // a scale of 100 %; the window text is `text_sm`), so the box inside a card reads as the lesser.
                        if card.nested {
                            name = name.text_size(self.ui(WORKTREE_TITLE_SIZE));
                        }
                        // Underlined only on the chosen card, where a click opens a window (its details); on another
                        // card a click only chooses it.
                        name.link_if(chosen)
                    }),
            );
        // An open card shows the commander in its pane row; a folded card has no rows, so its header carries the mark.
        if !open && self.commander_of(&context.machine, &card.id).is_some() {
            header = header.child(
                h_flex()
                    .h(self.ui(HEADER_LINE))
                    .flex_none()
                    .child(self.commander_mark()),
            );
        }
        // The plus adds a terminal, an agent or a worktree to that workspace. Every card has it, a worktree card too. It
        // is on screen only on the chosen card, on a card the pointer is on, and on the card whose plus menu is open (so
        // the menu's arrow keeps its button); it keeps its room when hidden, so nothing moves. On a worktree the menu's
        // two worktree rows say why they are off.
        // A backend that arranges its own windows (a Rex session) has no menu to open: its plus opens a new window in the
        // session with one terminal (the header plus of the machine starts a session of its own).
        let new_window_card = self.backend_arranges(&context.machine);
        if !card.missing
            && self
                .model
                .machine(&context.machine)
                .is_some_and(MachineView::connected)
        {
            let plus_key = format!("{CARD_PLUS_KEY}:{}:{}", context.machine, card.id);
            let (plus_machine, plus_space, key) =
                (context.machine.clone(), card.id.clone(), plus_key.clone());
            let menu_open = matches!(
                &self.info_pop,
                Some(InfoPop::Menu { machine: m, space: s, .. })
                    if *m == context.machine && *s == card.id
            );
            let plus = self
                .icon_button(
                    SharedString::from(format!("card-plus-{}", card.id)),
                    IconName::Plus,
                    if new_window_card {
                        t("manage.workspaceMenu.terminal")
                    } else {
                        t("manage.workspaceMenu.title")
                    },
                    move |this, window, cx| {
                        if new_window_card {
                            this.rex_new_window(plus_machine.clone(), &plus_space, cx);
                            return;
                        }
                        let anchor = this.trigger(&key, window);
                        this.open_card_menu(
                            plus_machine.clone(),
                            plus_space.clone(),
                            anchor,
                            window,
                            cx,
                        );
                    },
                    cx,
                )
                .child(self.track(plus_key));
            header = header.child(if chosen || menu_open {
                plus
            } else {
                // Hidden until the pointer is on the card (the card is the hover group, see `outer` below).
                plus.invisible()
                    .group_hover(card_group.clone(), |style| style.visible())
            });
        }
        // Pressing the name and moving carries the whole card.
        if let Some(slot) = slot {
            header = self.reorder_source(header, slot);
        }
        // In the merged list of a group a first-level card carries its machine's tag in its top-left corner; the column
        // starts lower so the header does not sit under the tag.
        let tag = (context.tagged && !card.nested)
            .then(|| self.model.machine(&context.machine))
            .flatten();
        let mut column = v_flex().gap_1();
        if tag.is_some() {
            column = column.child(div().h(self.ui(TAG_SPACER)));
        }
        // The chosen thing inside the card is joined to the card's title by a line that replaces an outline around it (see
        // `tree_area`): it comes out of the title's mark and passes the items above the chosen one. In a card with a commander
        // the lines say whom it directs instead, and only the ground of the row tells what is chosen (`card_lines`).
        let to_choice = card.lead == Lead::Nobody;
        let line_end = (open && to_choice)
            .then(|| {
                card.line_end(
                    self.model.selection.pane.as_deref(),
                    context.chosen.as_deref(),
                )
            })
            .flatten();
        // What an item of the column at `at` does with the line when it is not where the line ends: rows and worktree
        // cards count from 1, `(i, 0)` is what stands above the child `i` (see `Card::line_end`).
        let passes = |at: (usize, usize)| {
            if line_end.is_some_and(|end| at < end) {
                Trunk::Pass
            } else {
                Trunk::Off
            }
        };
        if line_end.is_some() {
            // At a chosen worktree's title the parent's line already ends with a dot, and the line goes on from there.
            let from_mark = !(card.nested && chosen);
            header = header
                .relative()
                .child(self.trunk_start(HEADER_LINE / 2.0, from_mark));
        }
        let mut column = column.child(header);
        // The subtitle of a folded card is the name of the pane that was chosen last in it, in place of the git line (nothing
        // when none was chosen yet or that pane is gone): the click on the card goes back to that pane. Only a folded card
        // changes; an open card keeps its git line or branch.
        // A worktree's card (a linked worktree, nested in its main checkout's card or first-level when that is not open)
        // has no subtitle at all: not this line, not the git line and not the chosen card's branch line below. The pane
        // rows inside it keep their second line, and the main checkout's card is unchanged.
        // TEST:workspaces[a_worktree_hangs_inside_its_main_checkout, a_worktree_card_stays_a_worktree_card_without_its_main_checkout]
        let no_subtitle = card.is_worktree;
        if !open
            && !no_subtitle
            && let Some(row) = card.remembered()
        {
            column = column.child(
                self.clipped(
                    cx,
                    format!("card-last:{}:{}", context.machine, card.id),
                    row.title.clone(),
                    1,
                    None,
                )
                .text_xs()
                .text_color(p.muted),
            );
        }
        // The branch line of an open first-level card (the full branch, `main` too) is there only with the fold switch off,
        // where every card is open and nothing hides (owner, 2026-12-07); with it on, the branch is in the bubble at the
        // right (the branch bar) while the pointer is on the card. No branch line for a worktree's card.
        // `None` makes the match fall through to nothing.
        let branch = if no_subtitle || hover_state || !open {
            &None
        } else {
            &card.git_branch
        };
        match (branch, chosen && !card.nested) {
            // The chosen first-level card shows its branch under the whole header row: it wraps and takes two lines at
            // most, then is cut with an ellipsis. A click opens the space's details window (the full branch is there),
            // pointing at this line.
            (Some(branch), true) => {
                let branch_key = format!("card-branch:{}:{}", context.machine, card.id);
                let pop = InfoPop::Space {
                    machine: context.machine.clone(),
                    space: card.id.clone(),
                    page: Page::Details,
                };
                let click_key = branch_key.clone();
                column = column.child(
                    self.trunk_lane(
                        passes((0, 0)),
                        h_flex()
                            .id(SharedString::from(format!("card-branch-{}", card.id)))
                            .gap_1()
                            .items_start()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                let anchor = this.trigger(&click_key, window);
                                this.open_info(pop.clone(), anchor, window, cx);
                            }))
                            .child(self.track(branch_key))
                            .child(div().mt(px(2.0)).child(branch_icon(self.ui(12.0), p.muted)))
                            .child(
                                self.clipped(
                                    cx,
                                    format!("card-branch-text:{}:{}", context.machine, card.id),
                                    branch.clone(),
                                    2,
                                    Some(t("space.details.openHint")),
                                )
                                .flex_1()
                                .text_xs()
                                .text_color(p.muted)
                                .link(),
                            ),
                    ),
                );
            }
            // Another card the pointer is on shows its branch the same way, as plain text: a click on it is a click on the card.
            (Some(branch), false) => {
                column = column.child(
                    self.trunk_lane(
                        passes((0, 0)),
                        h_flex()
                            .gap_1()
                            .items_start()
                            .child(div().mt(px(2.0)).child(branch_icon(self.ui(12.0), p.muted)))
                            .child(
                                self.clipped(
                                    cx,
                                    format!("card-branch-text:{}:{}", context.machine, card.id),
                                    branch.clone(),
                                    2,
                                    None,
                                )
                                .flex_1()
                                .text_xs()
                                .text_color(p.muted),
                            ),
                    ),
                );
            }
            _ => {}
        }
        if open {
            // The space has a commander that was closed or ended: the card says so where its row would be.
            if card.lead == Lead::Stopped {
                let row = self.commander_stopped_row(&context.machine, &card.id, cx);
                column = column.child(self.trunk_lane(passes((0, 0)), row));
            }
            // The tab groups and worktrees of this card are one list for dragging.
            let siblings: Rc<Vec<String>> = Rc::new(card.children.iter().map(Child::key).collect());
            let child_slot = |child: &Child, label: String| {
                context.reorder.then(|| Slot {
                    machine: context.machine.clone(),
                    container: Container::Card(card.id.clone()),
                    key: child.key(),
                    siblings: Rc::clone(&siblings),
                    label,
                })
            };
            for (i, child) in card.children.iter().enumerate() {
                match child {
                    Child::Tab(group) => {
                        // A thin line tells one tab's panes from the next tab's.
                        if card_lines::divided(card, i) {
                            column =
                                column.child(self.trunk_lane(
                                    passes((i, 0)),
                                    div().h(px(1.0)).mx_2().bg(p.border),
                                ));
                        }
                        // A tab group has no order inside it (that is the split layout): any of its rows carries the
                        // whole group, named after its first row.
                        let label = match group.rows.as_slice() {
                            [] => group.label.clone(),
                            [only] => only.title.clone(),
                            [first, rest @ ..] => format!("{} +{}", first.title, rest.len()),
                        };
                        let group_slot = child_slot(child, label);
                        // The commander stays the first of its card, so it cannot be carried away; others can be dropped at it.
                        let carried = !(i == 0 && card.lead == Lead::Here);
                        let rows: Vec<AnyElement> = group
                            .rows
                            .iter()
                            .enumerate()
                            .map(|(j, r)| {
                                let row =
                                    self.pane_row(r, None, None, !context.fold, to_choice, cx);
                                let row = match &group_slot {
                                    Some(slot) if carried => self.reorder_source(row, slot),
                                    _ => row,
                                };
                                // The chosen row draws the corner of the line itself.
                                self.trunk_lane(passes((i, j + 1)), row).into_any_element()
                            })
                            .collect();
                        let mut block = v_flex()
                            .id(SharedString::from(format!("tab-group-{}", group.id)))
                            .children(rows);
                        if let Some(slot) = &group_slot {
                            block = self.reorder_target(block, slot, cx);
                        }
                        column = column.child(block);
                    }
                    Child::Worktree(kid) => {
                        let slot = child_slot(child, kid.title.clone());
                        // The corner turns at the middle of the worktree card's title: its padding and half a title line.
                        let trunk = if line_end == Some((i, 1)) {
                            Trunk::Elbow(4.0 + HEADER_LINE / 2.0)
                        } else {
                            passes((i, 1))
                        };
                        column = column.child(
                            self.trunk_lane(trunk, self.card_view(kid, context, slot.as_ref(), cx)),
                        );
                    }
                }
            }
            if card.children.is_empty() {
                column = column.child(
                    self.trunk_lane(
                        Trunk::Off,
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("workspaces.noPanes")),
                    ),
                );
            }
        } else {
            // The card's room: the column minus its border and the padding of the list and of the card (two of each).
            let per_row = self.dots_in_row(self.column_px.1 - 1.0, 32.0);
            column = column.children(self.dots_view(
                &card.fold_dots(),
                per_row,
                agent_dots::MAX_ROWS,
                // The column's colour and the card's own background over it (see `outer` below).
                &[p.chrome, if card.nested { p.raised } else { p.popover }],
            ));
        }
        // The pointer's presence is kept in the app (`DogrApp::hovered`); the card under it offers its branch bar, pointing
        // at its header (a worktree's card ranks before the card around it, a row before both).
        // TEST:workspaces[the_most_exact_bar_wins]
        let hover_key = workspaces::card_hover_key(&context.machine, &card.id);
        if hover_state && self.hovered.contains(&hover_key) {
            let rank = if card.nested {
                workspaces::BAR_WORKTREE
            } else {
                workspaces::BAR_CARD
            };
            self.offer_bar(workspaces::Bar::new(
                rank,
                format!("card-title:{}:{}", context.machine, card.id),
                card.git_branch.as_deref().unwrap_or_default(),
                None,
            ));
        }
        let outer = v_flex()
            .id(SharedString::from(format!("card-{}", card.id)))
            .group(card_group)
            .relative()
            .p_2()
            .rounded_md()
            .bg(if card.nested { p.raised } else { p.popover })
            .child(column)
            .children(tag.map(|machine| self.corner_tag(machine, cx)))
            .children(open.then(|| card_lines::of(card)).flatten().map(|lines| {
                self.commander_lines_layer(&context.machine, &card.id, HEADER_LINE / 2.0, &lines)
            }));
        // With the fold switch on every card has a hover state, a folded one included (owner, 2026-12-08: the pointer on a
        // folded card shows its branch too); see `hover_state` above.
        let outer = if hover_state {
            outer.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(hover_key.clone(), *hovered, cx);
            }))
        } else {
            outer
        };
        // A folded card is one button: a click anywhere on it (the dots, the empty space, the git line) chooses it,
        // which opens it, and a right click opens its details. The header and the plus stop their own clicks, so
        // nothing runs twice.
        let outer = if open {
            outer
        } else {
            outer
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if missing {
                        let anchor = this.trigger(&fold_anchor, window);
                        this.open_missing_page(&fold_machine, &fold_space, anchor, window, cx);
                    } else {
                        this.choose_card(&fold_machine, &fold_space, fold_target.as_deref(), cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        let pop = InfoPop::Space {
                            machine: fold_menu.0.clone(),
                            space: fold_menu.1.clone(),
                            page: Page::Details,
                        };
                        let anchor = this.trigger(&menu_anchor, window);
                        this.open_info(pop, anchor, window, cx);
                    }),
                )
        };
        // A machine that cannot be reached shows its last facts faded (it can still be chosen).
        let outer = if context.away {
            outer.opacity(AWAY_OPACITY)
        } else {
            outer
        };
        // A worktree whose folder was deleted outside Dogr is grey: nothing can be added to it, its click asks what to do.
        let outer = if card.missing {
            outer.opacity(MISSING_OPACITY)
        } else {
            outer
        };
        // A first-level card has a 1 px border (the accent when it is the chosen space). A worktree card and the pane rows
        // have no outline: the chosen one is joined to the title above it by the line of `tree_area`.
        let outer = if card.nested {
            outer
        } else {
            outer
                .border_1()
                .border_color(if chosen { p.accent } else { p.border })
        };
        // Any card of the same list can take a dropped card or tab group.
        let outer = match slot {
            Some(slot) => self.reorder_target(outer, slot, cx),
            None => outer,
        };
        // A worktree is a box inside the card of its main checkout: tighter, on a lifted background. It blocks the
        // pointer from the card below it, so the main card's hover group (and with it that card's plus) is not
        // hovered while the pointer is on the worktree; the drag of a card is not affected (it reads the pointer's
        // position, not the hover).
        if card.nested {
            // The left padding is a first-level card's: the card's own line runs in it (see `tree_area`).
            outer.p_1().pl_2().rounded_sm().occlude().into_any_element()
        } else {
            outer.into_any_element()
        }
    }

    /// One pane's row, in two lines: the space's mark (urgency list only), the program's picture, the title and the status
    /// dot (at the right end); then the second line (from the row's left edge: the branch picture and the text) and how
    /// long ago the status changed (at the right end, under the dot).
    ///
    /// A row inside a card (`mark` is `None`) has its second line (branch icon, branch, age) only while the fold switch
    /// is off (`full`); with the switch on the row stays one line high and the pointer on it shows the branch and the age
    /// in a bubble at its right instead (`DogrApp::branch_bar`, owner 2026-12-08). A row of the urgency list always has
    /// both lines, and its second line looks the same as a card row's (owner, 2026-12-19).
    ///
    /// The commander of a space is no such row inside its card but a box of its own ([`Self::commander_lines`]).
    ///
    /// # Parameters
    /// - `row`: the pane.
    /// - `mark`: the workspace's colour slot and letter, shown at the start of the first line in the urgency list; `None`
    ///   in a card.
    /// - `tag`: the machine of the row in the merged list of a group; `None` otherwise. The row's card then carries the
    ///   machine's tag in its top-left corner and its content starts under the tag.
    /// - `full`: whether a row inside a card shows its second line (the header's fold switch is off: every card is open
    ///   and nothing is hidden); the rows of the urgency list always do. With `false` the line is left out and the
    ///   hovered row offers the bubble instead.
    /// - `to_choice`: whether the line of its card leads to the chosen row; not in a card with a commander.
    /// - `cx`: the view context (the click handlers).
    pub(super) fn pane_row(
        &self,
        row: &PaneRow,
        mark: Option<(usize, &str)>,
        tag: Option<RowTag>,
        full: bool,
        to_choice: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let chosen = self.model.selection.pane.as_deref() == Some(row.key.as_str());
        let address = row.key.clone();
        let menu_address = row.key.clone();
        // The row is the trigger of the pane's details pop-up: its arrow points at the middle of the row.
        let row_key = format!("pane-row:{}", row.key);
        let menu_row_key = row_key.clone();
        // Only an agent that is working blinks and only an idle one is dimmed; a failed one shows its red solid.
        let (dot, look) = self.pane_dot(row.status, row.failed);
        // The commander of the space is marked, so that it is not taken for one of the agents it directs.
        let commander = row.commander;
        // The space's square mark (urgency list only) leads the first line (owner, 2026-12-19; it sat at the left of both
        // lines before, and a merged list stacked the machine's round mark over it: the machine is now the card's corner
        // tag). `None` means a row inside a card.
        let space_mark: Option<AnyElement> = mark.map(|(slot, initial)| {
            div()
                .flex_none()
                .child(self.avatar(slot, initial, self.scaled(ROW_MARK)))
                .into_any_element()
        });
        // A row inside a card has its second line only while the fold switch is off (`full`); with the switch on it is one
        // line high and the pointer on it shows a bubble at its right (owner, 2026-12-08). A row of the urgency list (it has
        // a mark) always has both lines.
        // TEST:workspaces[hover_names_tell_cards_and_rows_apart, the_most_exact_bar_wins]
        let in_card = space_mark.is_none();
        let hover_state = in_card && !full;
        let hot = !hover_state;
        // Inside its card the commander is a box of its own look, not one more row among the agents it directs.
        let console = commander && in_card;
        let title = match commander::given_title(&row.title, &row.folder) {
            None if commander => t("desktop.commander.switch"),
            _ => row.title.clone().into(),
        };
        // Two lines. The first: the space's mark (urgency list only), the program's picture, the title, and the status dot
        // at the right end (only an agent has a status; a plain shell row has no dot). The second: the text starts at the
        // row's left edge (under the first picture) and the time sits at the right end, under the dot.
        let text = if console {
            self.commander_lines(row, title, chosen, cx)
        } else {
            let second = row.branch.clone();
            let mut text = v_flex().flex_1().min_w_0().child(
                h_flex()
                    // The corner of the card's line is placed against this line, to turn at its middle.
                    .relative()
                    .gap_2()
                    .items_center()
                    .children((in_card && chosen && to_choice).then(|| self.row_corner()))
                    .children(in_card.then(|| self.track(row_line_key(&row.key))))
                    .children(space_mark)
                    // The commander has its own picture: for the core it is only the shell that `dgrm` was started from.
                    .child(if commander {
                        self.commander_mark()
                    } else {
                        div().flex_none().child(program_icon(
                            row.program,
                            self.ui(f32::from(ROW_SIDE)),
                            p.foreground,
                        ))
                    })
                    .child(
                        self.clipped(
                            cx,
                            format!("pane-title:{}", row.key),
                            title,
                            1,
                            Some(t(if commander {
                                "desktop.hint.commander"
                            } else {
                                "desktop.hint.openPane"
                            })),
                        )
                        .flex_1()
                        .font_weight(if commander {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        }),
                    )
                    .children(row.level.is_some().then(|| {
                        // Keyed by the pane, so that a dot that turns idle fades into the dim look (3 s) instead of
                        // jumping to it; every other change is instant (see `status_dot::DotFades`).
                        div()
                            .flex_none()
                            .child(crate::status_dot::status_dot_fading(
                                &row.key,
                                dot,
                                look,
                                DotShape::of(commander),
                            ))
                    })),
            );
            if hot {
                // The branch has its picture in front (a card row: owner, 2026-12-08; the urgency list: owner, 2026-12-19); the
                // "~" of a folder that is not a repository and a blank text have none.
                let picture = !second.trim().is_empty() && second.trim() != workspaces::NO_BRANCH;
                let line = h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .items_center()
                            .children(picture.then(|| {
                                div().flex_none().child(branch_icon(self.ui(11.0), p.muted))
                            }))
                            .child(
                                self.clipped(
                                    cx,
                                    format!("pane-second:{}", row.key),
                                    second,
                                    1,
                                    Some(t("desktop.hint.openPane")),
                                )
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(p.muted),
                            ),
                    )
                    .children(
                        row.age
                            .clone()
                            .map(|age| div().flex_none().text_xs().text_color(p.dim).child(age)),
                    );
                text = text.child(line);
            }
            text
        };
        let hover = if console {
            p.accent.opacity(COMMANDER_HOVER)
        } else {
            p.hover
        };
        let row_box = h_flex()
            .id(SharedString::from(format!("pane-{}", row.key)))
            .relative()
            .hover(move |s| s.bg(hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.model.select_pane(&address);
                // A hidden terminal lost the keyboard focus when it left the window; give it back.
                this.focus_pending = true;
                this.ensure_attached(cx);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    let pop = InfoPop::Pane {
                        address: menu_address.clone(),
                        page: Page::Details,
                    };
                    let anchor = this.trigger(&menu_row_key, window);
                    this.open_info(pop, anchor, window, cx);
                }),
            )
            .child(self.track(row_key));
        // With the fold switch on, a row inside a card tells the app when the pointer is on it: the app then shows the
        // bubble with the row's branch and age at its right (`offer_bar`, `branch_bar`).
        let row_box = if hover_state {
            let hover_key = workspaces::row_hover_key(&row.key);
            if self.hovered.contains(&hover_key) {
                self.offer_bar(workspaces::Bar::new(
                    workspaces::BAR_ROW,
                    format!("pane-row:{}", row.key),
                    &row.branch,
                    row.age.clone(),
                ));
            }
            row_box.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_hover(hover_key.clone(), *hovered, cx);
            }))
        } else {
            row_box
        };
        let row_box = if !in_card {
            // The urgency list: each row is a card of its own, drawn as a first-level card of the tree holding a pane row
            // (owner, 2026-11-30): the card has a 1 px border. It is the only box: the chosen pane's card has the accent
            // border and the chosen fill, and nothing is framed inside it (owner, 2026-12-24).
            let inner = h_flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .px_2()
                .py_1()
                .child(text);
            // In a merged list the machine's tag sits in the card's top-left corner, as on a first-level card of the merged
            // tree (owner, 2026-12-19); the row starts the same spacer lower, so the tag covers nothing. The card's 4 px
            // padding plus the row's 4 px make the 8 px of a tree card, so the spacer of the tree fits here too.
            let column = v_flex()
                .flex_1()
                .min_w_0()
                .children(tag.is_some().then(|| div().h(self.ui(TAG_SPACER))))
                .child(inner);
            row_box
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(if chosen { p.accent } else { p.border })
                // `selected` is see-through: laid over the card's own ground it is the colour of a chosen row in the tree.
                .bg(if chosen {
                    p.popover.blend(p.selected)
                } else {
                    p.popover
                })
                .child(column)
                .children(tag.as_ref().map(|t| self.corner_tag(t.machine, cx)))
        } else if console {
            self.commander_box(row_box)
                .border_color(if chosen {
                    p.accent
                } else {
                    p.accent.opacity(COMMANDER_EDGE)
                })
                .bg(p.accent.opacity(if chosen {
                    COMMANDER_CHOSEN
                } else {
                    COMMANDER_TINT
                }))
                .child(text)
        } else {
            // A row inside a card stays clear unless chosen, so the card's ground shows.
            row_box
                .gap_2()
                .items_center()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(if chosen {
                    p.selected
                } else {
                    transparent_black()
                })
                .child(text)
        };
        // A row of a machine that cannot be reached is faded (it can still be chosen).
        row_box.opacity(if tag.as_ref().is_some_and(|t| t.away) {
            AWAY_OPACITY
        } else {
            1.0
        })
    }

    /// The commander of a space, if one runs there now.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    ///
    /// # Returns
    /// The key of the commander's pane.
    // TEST:commander::tests[a_claim_names_the_pane_of_its_space, a_claim_that_was_left_behind_does_not_count]
    pub(super) fn commander_of(&self, machine: &str, space: &str) -> Option<String> {
        self.commanders.pane_of(self.model.machine(machine)?, space)
    }

    /// The row of an open card whose commander is not running: a click brings it back with its conversation.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `cx`: the view context.
    fn commander_stopped_row(
        &self,
        machine: &str,
        space: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let hover = p.accent.opacity(COMMANDER_HOVER);
        let id = SharedString::from(format!("commander-stopped-{machine}-{space}"));
        let key = stopped_key(machine, space);
        let (machine, space) = (machine.to_owned(), space.to_owned());
        // The box of the running commander, empty: a dashed outline, no ground and a pale badge.
        self.commander_box(h_flex().id(id))
            .border_dashed()
            .border_color(p.accent.opacity(COMMANDER_EDGE))
            .relative()
            .child(self.track(key))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .child(self.commander_badge().opacity(0.45))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.muted)
                            .truncate()
                            .child(t("desktop.commander.switch")),
                    )
                    .child(
                        h_flex()
                            .min_h(self.ui(COMMANDER_LINE))
                            .items_center()
                            .gap_1p5()
                            // A click anywhere on the box starts it; the picture says so. It stands where the running commander
                            // has pi's picture, because beside the title it would take the room of the word in a narrow column.
                            .child(
                                Icon::new(IconName::Play)
                                    .size(self.ui(DIRECTED_ICON))
                                    .flex_none()
                                    .text_color(p.accent),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .child(t("desktop.commander.stopped")),
                            ),
                    ),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.start_commander(&machine, &space, cx);
            }))
    }

    /// Gives a row the measures of a commander's box inside a card, running or not. The caller colours it.
    ///
    /// # Parameters
    /// - `row`: the element.
    fn commander_box(&self, row: Stateful<Div>) -> Stateful<Div> {
        // The outline is taken off the padding of a pane row, so that what is in the box stands where a row's content does.
        let edge = px(1.0);
        row.items_center()
            .px(self.ui(8.0) - edge)
            .py(self.ui(4.0) - edge)
            .gap_2()
            .border_1()
            .rounded_md()
    }

    /// The badge of the commander inside a card: its picture on a solid square in the accent colour.
    fn commander_badge(&self) -> Div {
        let p = &self.palette;
        div()
            .size(self.ui(BADGE_SIDE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(self.ui(BADGE_SIDE * 0.24))
            .bg(p.accent)
            .child(commander_icon(
                self.ui(BADGE_SIDE * 0.66),
                p.accent_foreground,
            ))
    }

    /// What the box of a running commander holds: its badge with the dot of its own status, its title, and under the title how
    /// the pi agents it directs are doing, behind pi's picture: it directs nothing else, and not a pi the user started either.
    /// The branch is left out: the card's own header has it, and the commander changes no files.
    ///
    /// # Parameters
    /// - `row`: the commander's pane.
    /// - `title`: its title.
    /// - `chosen`: whether it is the chosen pane.
    /// - `cx`: the view context.
    fn commander_lines(
        &self,
        row: &PaneRow,
        title: SharedString,
        chosen: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &self.palette;
        let (dot, look) = self.pane_dot(row.status, row.failed);
        let directs = self
            .find_pane(&row.key)
            .map(|(machine, space, _, _)| {
                commander::directed(machine, space.space_id(), &self.unseen)
            })
            .unwrap_or_default();
        let directs: Vec<Dot> = directs.into_iter().map(Dot::agent).collect();
        // The room of a card less the box around the dots, the badge beside them and pi's picture in front of them.
        let per_row = self.dots_in_row(
            self.column_px.1 - 1.0,
            32.0 + 20.0 + BADGE_SIDE + 8.0 + DIRECTED_ICON + 6.0,
        );
        let ground = p.accent.opacity(if chosen {
            COMMANDER_CHOSEN
        } else {
            COMMANDER_TINT
        });
        // How the commander itself is doing; one that reports nothing has no dot. It sits on the badge's corner: beside the title
        // it would cut "Commander" at the usual width of the column, and below it it would look like one of the agents.
        let badge = div()
            .relative()
            .flex_none()
            .child(self.commander_badge())
            .children(row.level.is_some().then(|| {
                div()
                    .absolute()
                    .top(px(-COMMANDER_RING * 1.5))
                    .right(px(-COMMANDER_RING * 1.5))
                    .p(px(COMMANDER_RING))
                    // The ring follows the shape of the dot in it.
                    .rounded(px(DotShape::Square.corner() + COMMANDER_RING))
                    .bg(p.popover.blend(ground))
                    .child(crate::status_dot::status_dot_fading(
                        &row.key,
                        dot,
                        look,
                        DotShape::Square,
                    ))
            }));
        // One row of dots, then counts: the box keeps its height however many agents there are.
        let agents = self
            .dots_view(&directs, per_row, 1, &[p.chrome, p.popover, ground])
            .unwrap_or_else(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.commander.noAgents"))
                    .into_any_element()
            });
        h_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .gap_2()
            .items_center()
            .child(self.track(row_line_key(&row.key)))
            .child(badge)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        self.clipped(
                            cx,
                            format!("pane-title:{}", row.key),
                            title,
                            1,
                            Some(t("desktop.hint.commander")),
                        )
                        .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        h_flex()
                            .min_h(self.ui(COMMANDER_LINE))
                            .items_center()
                            .gap_1p5()
                            .children(
                                programs::program_for("pi").map(|pi| {
                                    program_icon(pi, self.ui(DIRECTED_ICON), p.foreground)
                                }),
                            )
                            .child(agents),
                    ),
            )
    }

    /// The small picture of the commander: in the urgency list, on a folded card and next to the switch of the create page.
    pub(super) fn commander_mark(&self) -> Div {
        div().flex_none().child(commander_icon(
            self.ui(f32::from(ROW_SIDE)),
            self.palette.accent,
        ))
    }

    /// Finds a pane by its key, with the machine, space and tab that hold it.
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    pub(super) fn find_pane(&self, key: &str) -> Option<(&Machine, &Workspace, &Tab, &Pane)> {
        self.model.world.machines.iter().find_map(|m| {
            m.workspaces.iter().find_map(|s| {
                s.tabs
                    .iter()
                    .find_map(|t| t.panes.iter().find(|p| p.key_is(key)).map(|p| (m, s, t, p)))
            })
        })
    }

    /// Whether what a workspace or pane pop window is about still exists (it closes itself when it does not).
    ///
    /// # Parameters
    /// - `pop`: the open window.
    pub(super) fn pop_target_exists(&self, pop: &InfoPop) -> bool {
        match pop {
            InfoPop::Space { machine, space, .. } => self
                .model
                .machine(machine)
                .is_some_and(|m| m.workspaces.iter().any(|s| s.space_id() == space)),
            InfoPop::Pane { address, .. } => self.find_pane(address).is_some(),
            InfoPop::Menu { machine, space, .. } => self
                .model
                .machine(machine)
                .is_some_and(|m| m.workspaces.iter().any(|s| s.space_id() == space)),
            InfoPop::NewSpace { machine } => self.model.machine(machine).is_some(),
            InfoPop::Group { id } | InfoPop::GroupDelete { id } => {
                self.visible_groups().iter().any(|g| g.id == *id)
            }
            InfoPop::GroupMachine => self.merged_group().is_some(),
            // The command must still be in the list (and still run a known program) on a machine that is still there.
            InfoPop::QuickInstall { index, machine } => {
                self.model.machine(machine).is_some()
                    && self
                        .settings
                        .quick
                        .get(*index)
                        .and_then(crate::tools::tool_of)
                        .is_some()
            }
            _ => true,
        }
    }

    /// Ends every program of a workspace (the core kills the terminals; the world then loses the space, and the card with
    /// it: the space is noted in `leaving` so that it is not kept empty). A card that is kept without a terminal has no
    /// program: it is let go instead (see `ui/hollow_area.rs`).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `cx`: the view context.
    pub(super) fn close_space(&mut self, machine: &str, space: &str, cx: &mut Context<Self>) {
        let hollow = self
            .model
            .machine(machine)
            .and_then(|m| m.workspace(space))
            .is_some_and(|s| s.tabs.is_empty());
        if hollow {
            self.drop_hollow(machine, space, cx);
            return;
        }
        let keys: Vec<String> = self
            .model
            .machine(machine)
            .and_then(|m| m.workspace(space))
            .map(|s| s.panes().map(PaneView::key).collect())
            .unwrap_or_default();
        // The person removes the whole card: its last terminal going must not leave an empty card behind (see
        // `ui/hollow_area.rs`). A session of a backend that arranges its own windows is not kept by Dogr, so it needs no
        // note.
        if !self.backend_arranges(machine) {
            self.leaving.insert((machine.to_owned(), space.to_owned()));
        }
        for key in keys {
            self.close_pane(key, cx);
        }
    }

    /// Opens the rename page of a workspace or pane inside its open window, with the field filled with the current
    /// alias and the keyboard in it.
    ///
    /// # Parameters
    /// - `pop`: the window to put on the rename page (it is stored as the open window).
    /// - `current`: the alias now (empty when there is none).
    /// - `placeholder`: the name the core gives it (shown in the empty field).
    /// - `window`: the window (the input needs it).
    /// - `cx`: the view context.
    fn open_name_page(
        &mut self,
        pop: InfoPop,
        current: String,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(placeholder);
            state.set_value(current, window, cx);
            state
        });
        // Enter saves, like the Save button.
        let target = pop.clone();
        cx.subscribe_in(
            &input,
            window,
            move |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_name(&target, window, cx);
                }
            },
        )
        .detach();
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.rename_input = Some(input);
        self.info_pop = Some(pop);
        cx.notify();
    }

    /// Keeps the name typed in the rename page as the alias of the workspace or pane (an empty field gives the core's
    /// name back) and returns to the details.
    ///
    /// # Parameters
    /// - `pop`: the window that is on its rename page.
    /// - `window`: the window (the keyboard goes back to the pop window).
    /// - `cx`: the view context.
    fn save_name(&mut self, pop: &InfoPop, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .rename_input
            .as_ref()
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default();
        self.set_alias(pop, &text, cx);
        self.back_to_details(pop, window, cx);
    }

    /// Writes (or, with an empty text, removes) the alias a window is about.
    ///
    /// # Parameters
    /// - `pop`: the window of a workspace or pane.
    /// - `text`: the alias.
    /// - `cx`: the window context that schedules a shared workspace write.
    fn set_alias(&mut self, pop: &InfoPop, text: &str, cx: &mut Context<Self>) {
        let now = store::now_secs();
        match pop {
            InfoPop::Space { machine, space, .. } => {
                self.store.set_space_alias(machine, space, text, now);
                self.flush_shared_layout(cx);
            }
            InfoPop::Pane { address, .. } => {
                self.store.set_pane_alias(address, text, now);
                // A terminal's title is shared with the other windows of the same core (and the phone).
                self.flush_shared_layout(cx);
            }
            _ => {}
        }
    }

    /// Leaves the rename or close page for the details of the same workspace or pane.
    ///
    /// # Parameters
    /// - `pop`: the window that is on another page.
    /// - `window`: the window (the keyboard goes back to the pop window, so that Esc still closes it).
    /// - `cx`: the view context.
    pub(super) fn back_to_details(
        &mut self,
        pop: &InfoPop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rename_input = None;
        self.folder_form = None;
        self.removal = super::remove_area::RemovalForm::default();
        self.restoring = super::missing_area::RestoreForm::default();
        window.focus(&self.pop_focus, cx);
        self.info_pop = Some(pop.with_page(Page::Details));
        self.focus_pending = true;
        cx.notify();
    }

    /// The rename page of a workspace or pane.
    ///
    /// # Parameters
    /// - `pop`: the window (on its rename page).
    /// - `title`: the key of the page's title.
    /// - `original`: the name the core gives it, which "use the core's name" brings back.
    /// - `cx`: the view context.
    fn name_page(
        &self,
        pop: &InfoPop,
        title: &'static str,
        original: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let save = pop.clone();
        let reset = pop.clone();
        let back = pop.clone();
        v_flex()
            .gap_3()
            .p_4()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t(title)))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("machines.rename.field")),
                    )
                    .children(self.rename_input.as_ref().map(Input::new)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.names.rename.hint")),
            )
            .child(
                Button::new("name-use-original")
                    .outline()
                    .w_full()
                    .icon(IconName::Undo2)
                    .label(tf("names.rename.useOriginal %@", &[&original]))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_alias(&reset, "", cx);
                        this.back_to_details(&reset, window, cx);
                    })),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("name-cancel")
                            .label(t("common.cancel"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.back_to_details(&back, window, cx);
                            })),
                    )
                    .child(
                        Button::new("name-save")
                            .primary()
                            .label(t("machines.rename.save"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_name(&save, window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The content of a workspace's or a pane's small window.
    ///
    /// # Parameters
    /// - `pop`: the window (a [`InfoPop::Space`] or [`InfoPop::Pane`]).
    /// - `cx`: the view context.
    pub(super) fn workspace_pop(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        match pop {
            InfoPop::Space {
                machine,
                space,
                page,
            } => self.space_pop(pop, machine, space, *page, cx),
            InfoPop::Pane { address, page } => self.pane_pop(pop, address, *page, cx),
            _ => div().into_any_element(),
        }
    }

    /// The top of a details window: what kind of thing it is (a quiet small line) above its name.
    ///
    /// # Parameters
    /// - `kind`: the kind ("Workspace", "Worktree" or "Pane"), a localised text.
    /// - `title`: the name shown under it.
    ///
    /// # Returns
    /// A column that takes the room the rename button leaves; both lines can be selected and copied.
    fn details_title(&self, kind: SharedString, title: impl Into<SharedString>) -> Div {
        v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_xs()
                    .text_color(self.palette.muted)
                    .child(selectable("details-kind", kind)),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(selectable("details-title", title)),
            )
    }

    /// The pages of a workspace's window.
    ///
    /// # Parameters
    /// - `pop`: the window.
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `page`: the page to show.
    /// - `cx`: the view context.
    fn space_pop(
        &self,
        pop: &InfoPop,
        machine: &str,
        space: &str,
        page: Page,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let Some(found) = self.model.machine(machine).and_then(|m| m.workspace(space)) else {
            return div().into_any_element();
        };
        let title = self.store.space_title(machine, found);
        let panes = found.pane_count();
        match page {
            Page::Rename => self.name_page(
                pop,
                "names.rename.space.title",
                self.store.original_name(machine, found),
                cx,
            ),
            Page::Folder => self.folder_page(pop, machine, found, cx),
            // The question, with the box that also deletes the git worktree (see `ui/remove_area.rs`).
            Page::Remove => self.remove_page(pop, machine, found, cx),
            Page::Missing => self.missing_page(pop, machine, found, cx),
            Page::Details => {
                let folder = workspaces::space_folder(found);
                // A worktree whose folder was deleted outside Dogr has no git facts any more: its details show what was
                // remembered of it (see `missing`).
                let facts = self.git.get(machine, &folder).cloned().or_else(|| {
                    self.gone
                        .is_gone(machine, space)
                        .then(|| self.store.worktree_memory(machine, space))
                        .flatten()
                        .map(workspaces::remembered_facts)
                });
                // A linked worktree (made by `git worktree add`) says so in its details even when its main checkout is
                // not a space of this machine and it therefore stands as a card of its own.
                let is_worktree = facts.as_ref().is_some_and(|f| f.is_worktree());
                let mut rows = Vec::new();
                if !folder.is_empty() {
                    let change = pop.with_page(Page::Folder);
                    // The folder is selected and copied like any other text of the window (there is no "Copy" button).
                    // The button sits under the folder: the window is narrow and a long folder needs the whole width.
                    let change_button = self.can_change_folder(machine, found).then(|| {
                        h_flex().gap_2().items_center().child(
                            Button::new("space-change-folder")
                                .outline()
                                .small()
                                .icon(pencil_icon())
                                .label(t("desktop.folder.change"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_folder_page(change.clone(), window, cx);
                                })),
                        )
                    });
                    rows.push(info_row(
                        p,
                        t("space.details.folder"),
                        v_flex()
                            .gap_1p5()
                            // The whole folder: it wraps (a long name breaks between characters) and is never cut.
                            .child(
                                div()
                                    .min_w_0()
                                    .child(selectable("space-folder", folder.clone())),
                            )
                            .children(change_button)
                            .children(self.own_folder_note(machine, found))
                            .into_any_element(),
                    ));
                }
                if let Some(facts) = facts {
                    let branch = if facts.detached {
                        "detached".to_owned()
                    } else {
                        facts.branch.clone()
                    };
                    rows.push(info_text_row(p, t("pane.details.branch"), branch));
                }
                rows.push(info_text_row(
                    p,
                    t("space.details.contents"),
                    tf(
                        "space.details.counts %lld %lld",
                        &[&found.tabs.len(), &panes],
                    ),
                ));
                rows.push(info_text_row(
                    p,
                    t("pane.details.id"),
                    found.space_id().to_owned(),
                ));
                let rename = pop.with_page(Page::Rename);
                let remove = pop.with_page(Page::Remove);
                let current = self
                    .store
                    .space_alias(machine, space)
                    .unwrap_or_default()
                    .to_owned();
                let original = self.store.original_name(machine, found);
                v_flex()
                    .gap_3()
                    .p_4()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(self.details_title(
                                t(if is_worktree {
                                    "desktop.details.kind.worktree"
                                } else {
                                    "desktop.details.kind.space"
                                }),
                                title,
                            ))
                            .child(
                                Button::new("space-rename")
                                    .outline()
                                    .small()
                                    .icon(pencil_icon())
                                    .label(t("machines.rename"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_name_page(
                                            rename.clone(),
                                            current.clone(),
                                            original.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .children(rows)
                    .child(
                        Button::new("space-remove")
                            .danger()
                            .label(t("space.details.remove"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // The box starts off every time the page opens.
                                this.open_remove_page(remove.clone(), cx);
                            })),
                    )
                    .into_any_element()
            }
        }
    }

    /// The switch in the details of a commander that keeps the agents it directs quiet, with a note on what it does. It is on
    /// until the person changes it.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the id of the commander's space.
    /// - `cx`: the view context.
    // TEST:store::tests[the_agents_of_a_commander_are_quiet_until_the_person_wants_them]
    fn commander_notify(&self, machine: &str, space: &str, cx: &mut Context<Self>) -> Div {
        let (key, id) = (machine.to_owned(), space.to_owned());
        v_flex()
            .gap_1()
            .child(
                Switch::new("commander-notify")
                    .checked(!self.store.agents_notify(machine, space))
                    .label(t("desktop.commander.notifyOnly"))
                    .on_click(cx.listener(move |this, only: &bool, _, cx| {
                        let now = store::now_secs();
                        if this.store.set_agents_notify(&key, &id, !*only, now) {
                            this.flush_store();
                        }
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(self.palette.muted)
                    .child(t("desktop.commander.notifyOnly.hint")),
            )
    }

    /// The pages of a pane's window.
    ///
    /// # Parameters
    /// - `pop`: the window.
    /// - `pane_key`: the pane's key.
    /// - `page`: the page to show.
    /// - `cx`: the view context.
    fn pane_pop(
        &self,
        pop: &InfoPop,
        pane_key: &str,
        page: Page,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let Some((machine, space, tab, pane)) = self.find_pane(pane_key) else {
            return div().into_any_element();
        };
        let key = machine_key(machine);
        let facts = pane.facts();
        let original = row_title_original(pane, tab);
        let title = workspaces::row_title(pane, tab, self.store.pane_alias(pane_key));
        // The commander is an agent too, but a core may see only a shell in its terminal.
        let commander = self.commanders.marks(machine, pane_key);
        let title = match commander::given_title(&title, facts.cwd) {
            None if commander => t("desktop.commander.switch").to_string(),
            _ => title,
        };
        match page {
            Page::Rename => self.name_page(pop, "names.rename.pane.title", original, cx),
            // A pane has no "remove" question any more: the button of its details window closes it at once (below), so
            // that page is never asked for; it falls back to the details if it ever is.
            Page::Details | Page::Remove | Page::Folder | Page::Missing => {
                let git_facts = askable_facts(self, &key, facts.cwd);
                let agent = commander::agent_name(facts.agent, commander);
                let status = match self.unseen.level(pane) {
                    Some(level) => Some(t(level_text(level))),
                    // An agent whose state the core does not know (the commander): the word for a plain terminal would be wrong.
                    None if agent.is_some() => None,
                    None => Some(t("stage.terminal")),
                };
                let mut rows: Vec<_> = status
                    .map(|status| info_text_row(p, t("pane.details.status"), status))
                    .into_iter()
                    .collect();
                if let Some(agent) = agent {
                    rows.push(info_text_row(p, t("pane.details.agent"), agent.to_owned()));
                }
                if !facts.cwd.is_empty() {
                    // The whole folder, wrapped: the details window is where the full text is read (and copied).
                    rows.push(info_text_row(
                        p,
                        t("pane.details.path"),
                        facts.cwd.to_owned(),
                    ));
                }
                if let Some(git_facts) = git_facts {
                    let branch = if git_facts.detached {
                        "detached".to_owned()
                    } else {
                        git_facts.branch.clone()
                    };
                    rows.push(info_text_row(p, t("pane.details.branch"), branch));
                }
                let space_title = self.store.space_title(&key, space);
                rows.push(info_text_row(p, t("pane.details.workspace"), space_title));
                if let Some(age) = workspaces::exact_age_text(now_ms(), facts.since_ms) {
                    rows.push(info_text_row(p, t("pane.details.lastActive"), age));
                }
                rows.push(info_text_row(
                    p,
                    t("pane.details.id"),
                    facts.address.to_owned(),
                ));
                let notify = commander.then(|| self.commander_notify(&key, space.space_id(), cx));
                let rename = pop.with_page(Page::Rename);
                // The pane to close, kept for the button's handler.
                let closing = pane_key.to_owned();
                let current = self
                    .store
                    .pane_alias(pane_key)
                    .unwrap_or_default()
                    .to_owned();
                v_flex()
                    .gap_3()
                    .p_4()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(self.details_title(t("desktop.details.kind.pane"), title))
                            .child(
                                Button::new("pane-rename")
                                    .outline()
                                    .small()
                                    .icon(pencil_icon())
                                    .label(t("machines.rename"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_name_page(
                                            rename.clone(),
                                            current.clone(),
                                            original.clone(),
                                            window,
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .children(rows)
                    .children(notify)
                    .child(
                        // "Close" ends the pane's program at once, with no question, like the pane's own "..." menu.
                        Button::new("pane-close")
                            .danger()
                            .label(t("common.close"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_pop(cx);
                                this.close_pane(closing.clone(), cx);
                            })),
                    )
                    .into_any_element()
            }
        }
    }
}

/// The title a pane has without the person's own name (what "use the core's name" brings back).
///
/// # Parameters
/// - `pane`: the pane.
/// - `tab`: the tab that holds it.
fn row_title_original(pane: &Pane, tab: &Tab) -> String {
    workspaces::row_title(pane, tab, None)
}

/// The git facts of a pane's folder, when the folder can be asked about and the answer is there.
///
/// # Parameters
/// - `app`: the window state (it holds the git book).
/// - `machine`: the machine's key.
/// - `folder`: the pane's folder.
pub(super) fn askable_facts<'a>(
    app: &'a DogrApp,
    machine: &str,
    folder: &str,
) -> Option<&'a git::GitFacts> {
    git::askable(folder)
        .then(|| app.git.get(machine, folder))
        .flatten()
}
