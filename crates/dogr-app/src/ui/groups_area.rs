//! Machine groups in the window: the round mark of a machine (an emoji or a coloured circle with a letter), the picker
//! that chooses it, the groups section of the machines column, and the windows that make, show, edit and delete a group.
//!
//! The data and the rules live in [`crate::groups`] and [`crate::store`]; this file only draws and wires them. The marks
//! follow the iOS app (`MachineBadge.swift`): an emoji sits on a quiet disc, the automatic mark is a circle in one of the
//! six space colours with the first letter of the name.

use super::drag_area::Slot;
use super::spaces_area::{CardContext, RowTag, info_text_row, selectable};
use super::*;
use crate::groups::{self, EMOJI, Group, Source};
use crate::model::{self, Pick};
use crate::reorder::Container;
use crate::store::Mode;
use crate::workspaces::Card;
use gpui_kit::component::Disableable;

/// Side of one cell of the emoji picker, in logical pixels at a scale of 100 %.
const PICKER_CELL: f32 = 32.0;

/// Side of the mark inside a picker cell, in logical pixels at a scale of 100 %.
const PICKER_MARK: f32 = 24.0;

/// Share of the mark's side that an emoji fills.
const EMOJI_SHARE: f32 = 0.62;

/// Share of the mark's side that the letter of the automatic mark fills.
const LETTER_SHARE: f32 = 0.55;

/// How strongly the quiet disc behind an emoji shows (the text colour at this opacity).
const DISC_OPACITY: f32 = 0.1;

/// Height of the label row above a block of the machines column ("GROUPS", "MACHINES"), at a scale of 100 %.
const SECTION_LINE: f32 = 22.0;

/// Text size of those labels, at a scale of 100 %.
const SECTION_TEXT: f32 = 10.0;

/// Diameter of one mark in the stack on a group card, at a scale of 100 %.
const STACK_MARK: f32 = 18.0;

/// How many marks the stack on a group card shows at most.
const STACK_LIMIT: usize = 3;

/// How far the next mark of the stack starts, as a share of a mark's diameter (the marks overlap).
const STACK_STEP: f32 = 0.6;

/// Width of the ring in the card's colour around each mark of a stack, which separates the overlapping marks.
const STACK_RING: f32 = 2.0;

/// Height of a machine row in the group dialog, at a scale of 100 %.
const PICK_ROW: f32 = 34.0;

/// The anchor key of the plus that makes a group.
const NEW_GROUP_KEY: &str = "new-group";

/// What the dialog that makes or edits a group holds while it is open. Dropped whenever a pop window closes or changes
/// page, so a field never keeps text from an earlier visit.
pub(super) struct GroupForm {
    /// The group being edited; `None` while a new one is made.
    id: Option<String>,
    /// The name field.
    name: Entity<InputState>,
    /// The ticked machines (keys), in the order they were ticked; an existing group keeps its order and new ones go to the end.
    picked: Vec<String>,
}

impl DogrApp {
    /// The round mark of a machine: its emoji on a quiet disc, or a circle with the first letter of its name in a colour
    /// that is fixed by the machine's key (so a rename never changes it).
    ///
    /// The emoji keeps its own colours on every theme (it is artwork, like the pixel dog of the iOS app); the disc and the
    /// letter colour come from the palette.
    ///
    /// # Parameters
    /// - `seed`: the machine's key, which fixes the colour of the automatic mark.
    /// - `name`: the name whose first letter the automatic mark shows.
    /// - `emoji`: the emoji to draw, or `None` for the automatic mark.
    /// - `side`: the diameter in logical pixels at a scale of 100 %.
    ///
    /// # Returns
    /// The round element (it does not shrink).
    // TEST:groups::tests[the_badge_colour_follows_the_machine_and_stays]
    pub(super) fn badge(&self, seed: &str, name: &str, emoji: Option<&str>, side: f32) -> Div {
        let p = &self.palette;
        let shell = div()
            .size(self.ui(side))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full();
        match emoji {
            Some(emoji) => shell
                .bg(p.foreground.opacity(DISC_OPACITY))
                .border_1()
                .border_color(p.border)
                .text_size(px(self.scaled(side * EMOJI_SHARE)))
                .child(emoji.to_owned()),
            None => shell
                .bg(p.space[groups::avatar_slot(seed, p.space.len())])
                // The page colour reads on every one of the six colours, light theme or dark.
                .text_color(p.background)
                .text_size(px(self.scaled(side * LETTER_SHARE)))
                .font_weight(FontWeight::BOLD)
                .child(workspaces::initial(name)),
        }
    }

    /// The round mark of a machine as the person chose it.
    ///
    /// # Parameters
    /// - `machine`: the machine.
    /// - `side`: the diameter in logical pixels at a scale of 100 %.
    ///
    /// # Returns
    /// The round element.
    pub(super) fn machine_badge(&self, machine: &Machine, side: f32) -> Div {
        let key = machine_key(machine);
        self.badge(
            &key,
            &self.machine_title(machine),
            self.store.emoji(&key),
            side,
        )
    }

    /// The grid that picks the mark of a machine on the rename page: "Automatic" first, then the emoji of the shared list.
    /// A click changes [`DogrApp::rename_emoji`]; the page's Save button keeps it.
    ///
    /// # Parameters
    /// - `machine`: the machine being marked (its key and name draw the automatic cell).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The grid element.
    // TEST:groups::tests[only_the_listed_pictures_are_kept]
    pub(super) fn emoji_picker(&self, machine: &Machine, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let key = machine_key(machine);
        let name = self.machine_title(machine);
        let chosen = self.rename_emoji;
        let cells = std::iter::once(None).chain(EMOJI.iter().copied().map(Some));
        h_flex()
            .flex_wrap()
            .gap_1()
            .children(cells.enumerate().map(|(index, emoji)| {
                div()
                    .id(("emoji-choice", index))
                    .size(self.ui(PICKER_CELL))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_2()
                    // The chosen mark has a ring in the accent colour.
                    .border_color(if chosen == emoji {
                        p.accent
                    } else {
                        transparent_black()
                    })
                    .hover(|s| s.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.rename_emoji = emoji;
                        cx.notify();
                    }))
                    .child(self.badge(&key, &name, emoji, PICKER_MARK))
            }))
            .into_any_element()
    }
}

impl DogrApp {
    /// The groups to show now: the built-in group of all machines first (as soon as there is a machine), then the person's
    /// own groups, each with the machines that are in the world now.
    ///
    /// # Returns
    /// The groups, in the order of the column.
    // TEST:store::tests[the_built_in_group_comes_first_and_a_group_shows_only_present_machines]
    pub(super) fn visible_groups(&self) -> Vec<Group> {
        let present: Vec<String> = self.model.world.machines.iter().map(machine_key).collect();
        self.store.visible_groups(&present)
    }

    /// The name a group is shown under: the person's own name, or the translated name of the built-in group.
    ///
    /// # Parameters
    /// - `group`: the group.
    ///
    /// # Returns
    /// The name to show.
    pub(super) fn group_name(&self, group: &Group) -> SharedString {
        if group.is_built_in() {
            t("machines.group.all")
        } else {
            SharedString::from(group.name.clone())
        }
    }

    /// The first-level cards of one machine, as its list draws them (the machine's own order, the git facts the app knows).
    ///
    /// # Parameters
    /// - `machine`: the machine.
    /// - `only_needs`: whether the rows are cut down to the panes that need the person.
    ///
    /// # Returns
    /// The cards.
    pub(super) fn machine_cards(&self, machine: &Machine, only_needs: bool) -> Vec<Card> {
        let key = machine_key(machine);
        let facts = |folder: &str| self.git.get(&key, folder).cloned();
        // A space whose worktree folder was deleted outside Dogr stays a worktree card (grey), see `missing`.
        let gone = |space: &str| self.gone.is_gone(&key, space);
        workspaces::build(&workspaces::Inputs {
            machine,
            store: &self.store,
            unseen: &self.unseen,
            commanders: &self.commanders,
            git: &facts,
            gone: &gone,
            now_ms: super::spaces_area::now_ms(),
            only_needs,
        })
    }

    /// The data of a group's machines for a merged list: each machine's cards and whether it can be reached.
    ///
    /// # Parameters
    /// - `members`: the machines' keys, in the group's order.
    /// - `only_needs`: whether each machine's rows are cut down to the panes that need the person.
    ///
    /// # Returns
    /// One source for each machine that is in the world.
    pub(super) fn group_sources(&self, members: &[String], only_needs: bool) -> Vec<Source> {
        members
            .iter()
            .filter_map(|key| self.model.machine(key))
            .map(|machine| Source {
                machine: machine_key(machine),
                cards: self.machine_cards(machine, only_needs),
                away: groups::is_away(machine),
            })
            .collect()
    }

    /// What a group opens with: the first card of its merged list and that space's first pane. A group of one machine opens
    /// as the machine does (the caller takes that machine's first pane), so it has no default here.
    ///
    /// # Parameters
    /// - `group`: the group.
    ///
    /// # Returns
    /// The space (and pane) to choose, or `None` when there is nothing to open.
    // TEST:groups::tests[the_tree_follows_the_groups_own_order_and_new_cards_go_to_the_end]
    fn group_default(&self, group: &Group) -> Option<Pick> {
        if !group.is_merged() {
            return None;
        }
        let sources = self.group_sources(&group.machines, false);
        let listing = self.store.listing(&group.id);
        let cards = groups::merged_cards(&sources, &listing);
        let first = cards.first()?;
        let rows = workspaces::tree_rows(std::slice::from_ref(first.card));
        Some(match rows.first() {
            Some(r) => Pick {
                machine: first.key.machine.clone(),
                space: r.space.clone(),
                pane: Some(r.row.key.clone()),
            },
            None => Pick {
                machine: first.key.machine.clone(),
                space: first.card.id.clone(),
                pane: None,
            },
        })
    }

    /// Chooses a group: the list shows its machines, and its first space and pane open.
    ///
    /// # Parameters
    /// - `id`: the group's id.
    /// - `cx`: the view context.
    // TEST:model::tests[tapping_a_group_chooses_it_and_keeps_a_pane_of_its_machines, tapping_a_group_with_one_machine_chooses_that_machine]
    fn open_group(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(group) = self.visible_groups().into_iter().find(|g| g.id == id) else {
            return;
        };
        let default = self.group_default(&group);
        self.model.select_group(&group.id, &group.machines, default);
        // A group of one machine opens as the machine does: its first pane.
        self.model.select_first_pane();
        self.focus_pending = true;
        self.ensure_attached(cx);
        cx.notify();
    }

    /// Brings the choice of a group in line with the groups that exist now: a group that is gone is left, and a group whose
    /// machines changed (one was added, removed or taken out) passes the news on. Called at every frame; it does nothing
    /// while no group is chosen.
    // TEST:model::tests[a_deleted_group_is_left_and_its_pane_stays, a_machine_that_left_the_group_takes_its_pane_away]
    pub(super) fn sync_group_selection(&mut self) {
        let Some(id) = self.model.selection.group.clone() else {
            return;
        };
        let members = self
            .visible_groups()
            .into_iter()
            .find(|g| g.id == id)
            .map(|g| g.machines);
        self.model.group_changed(&id, members.as_deref());
    }

    /// The label row above a block of the machines column: a small upper-case word and the plus of the block.
    ///
    /// # Parameters
    /// - `title`: the word (already translated; it is drawn in capitals).
    /// - `plus`: the plus button.
    /// - `cx`: the view context (the hover hint of a word that is cut).
    ///
    /// # Returns
    /// The row.
    pub(super) fn section_label(
        &self,
        title: SharedString,
        plus: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = &self.palette;
        h_flex()
            .h(self.ui(SECTION_LINE))
            .flex_none()
            .items_center()
            .justify_between()
            .px_0p5()
            .child(
                self.clipped(
                    cx,
                    format!("section-{title}"),
                    title.to_uppercase(),
                    1,
                    None,
                )
                .text_size(px(self.scaled(SECTION_TEXT)))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.muted),
            )
            .child(plus)
    }

    /// The "GROUPS" block of the machines column: its label with the plus that makes a group, and one card for each group.
    ///
    /// # Parameters
    /// - `groups`: the groups to show (none: the block is left out).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The elements to put in the list, in order.
    pub(super) fn groups_block(&self, groups: &[Group], cx: &mut Context<Self>) -> Vec<AnyElement> {
        if groups.is_empty() {
            return Vec::new();
        }
        let plus = self
            .icon_button(
                "new-group",
                IconName::Plus,
                t("machines.group.new"),
                |this, window, cx| {
                    let anchor = this.trigger(NEW_GROUP_KEY, window);
                    this.open_group_form(None, anchor, window, cx);
                },
                cx,
            )
            .child(self.track(NEW_GROUP_KEY));
        let mut items = vec![
            self.section_label(t("machines.groups.title"), plus, cx)
                .into_any_element(),
        ];
        items.extend(
            groups
                .iter()
                .enumerate()
                .map(|(index, group)| self.group_card(index, group, cx).into_any_element()),
        );
        items
    }

    /// The stack of marks of a group: the marks of its first machines, overlapping, the first one on top.
    ///
    /// # Parameters
    /// - `members`: the machines of the group, in its order; only the first few are drawn.
    /// - `ring`: the colour of the card the stack is on (the ring that separates the marks).
    ///
    /// # Returns
    /// The element.
    fn group_stack(&self, members: &[&Machine], ring: Hsla) -> Div {
        let shown: Vec<&&Machine> = members.iter().take(STACK_LIMIT).collect();
        let step = STACK_MARK * STACK_STEP;
        let full = STACK_MARK + 2.0 * STACK_RING;
        let width = full + step * shown.len().saturating_sub(1) as f32;
        let mut stack = div()
            .relative()
            .flex_none()
            .w(self.ui(width))
            .h(self.ui(full));
        // The last mark is added first, so the first one is painted over the others.
        for (index, machine) in shown.iter().enumerate().rev() {
            stack = stack.child(
                div()
                    .absolute()
                    .top_0()
                    .left(self.ui(step * index as f32))
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .child(self.machine_badge(machine, STACK_MARK)),
            );
        }
        stack
    }

    /// One group's card: its name, how many machines it has, how many panes of them need the person, and the stack of
    /// their marks. A click chooses the group; a click on its name (underlined while the pointer is on it) or a right click
    /// opens its window.
    ///
    /// # Parameters
    /// - `index`: the card's place in the block (for the element id).
    /// - `group`: the group.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The card.
    fn group_card(&self, index: usize, group: &Group, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        let id = group.id.clone();
        let chosen = self.model.selection.group.as_deref() == Some(id.as_str());
        let members: Vec<&Machine> = group
            .machines
            .iter()
            .filter_map(|key| self.model.machine(key))
            .collect();
        let attention: usize = members.iter().map(|m| model::attention_count(m)).sum();
        let ground = if chosen { p.selected } else { p.raised };
        let open_id = id.clone();
        let menu_id = id.clone();
        let info_id = id.clone();
        v_flex()
            .id(("group", index))
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(if chosen { p.accent } else { p.border })
            .bg(ground)
            .hover(|s| s.bg(p.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_group(&open_id, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    // A right click anywhere on the card points at the middle of the whole card.
                    let anchor = this.trigger(&format!("group-card:{menu_id}"), window);
                    this.open_info(
                        InfoPop::Group {
                            id: menu_id.clone(),
                        },
                        anchor,
                        window,
                        cx,
                    );
                }),
            )
            .child(self.track(format!("group-card:{id}")))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    // The name takes two lines at most, then is cut with an ellipsis. A click on it (underlined while the
                    // pointer is on it) opens the group's details; the card's own click, which chooses the group, does
                    // not run.
                    .child(
                        self.clipped(
                            cx,
                            format!("group-name:{id}"),
                            self.group_name(group),
                            2,
                            Some(t("desktop.hint.openGroupDetails")),
                        )
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .link()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            let anchor = this.trigger(&format!("group-info:{info_id}"), window);
                            this.open_info(
                                InfoPop::Group {
                                    id: info_id.clone(),
                                },
                                anchor,
                                window,
                                cx,
                            );
                        }))
                        .child(self.track(format!("group-info:{id}"))),
                    ),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .child(self.group_stack(&members, ground))
                    .child(
                        self.clipped(
                            cx,
                            format!("group-count:{id}"),
                            tf("machines.group.count %lld", &[&group.machines.len()]),
                            1,
                            Some(t("desktop.hint.openGroup")),
                        )
                        .flex_1()
                        .text_xs()
                        .text_color(p.muted),
                    )
                    // Panes that wait for the person, over all machines of the group.
                    .children((attention > 0).then(|| {
                        h_flex()
                            .flex_none()
                            .gap_0p5()
                            .items_center()
                            .text_xs()
                            .text_color(p.blocked)
                            .child(Icon::new(IconName::Bell).size_3())
                            .child(attention.to_string())
                    })),
            )
    }

    /// Opens the dialog that makes a group (`id` is `None`) or edits one.
    ///
    /// # Parameters
    /// - `id`: the group to edit, or `None` for a new one.
    /// - `anchor`: what the click was on (the dialog is in the middle of the window; this only keeps the call alike the others).
    /// - `window`: the window (the input needs it).
    /// - `cx`: the view context.
    // TEST:store::tests[a_group_needs_a_name_and_a_machine, groups_are_added_edited_and_removed]
    fn open_group_form(
        &mut self,
        id: Option<String>,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, picked) = match id.as_deref().and_then(|i| self.store.group(i)) {
            Some(group) => (group.name, group.machines),
            None => (String::new(), Vec::new()),
        };
        // Opening a window closes the forms of the one before, so the form is made after it.
        self.open_info(InfoPop::GroupEdit, anchor, window, cx);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(t("machines.group.name"));
            state.set_value(name, window, cx);
            state
        });
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, window, cx| match event {
                // Enter saves, like the Save button; every change may switch the button on or off.
                InputEvent::PressEnter { .. } => this.save_group(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.group_form = Some(GroupForm {
            id,
            name: input,
            picked,
        });
        cx.notify();
    }

    /// Whether the group dialog can save: it has a name and at least one machine.
    ///
    /// # Parameters
    /// - `form`: the open dialog.
    /// - `cx`: the view context (the name is read from the field).
    fn group_form_valid(form: &GroupForm, cx: &App) -> bool {
        !form.name.read(cx).value().trim().is_empty() && !form.picked.is_empty()
    }

    /// Keeps the group of the dialog (a new one is added, an existing one changed) and closes it.
    ///
    /// # Parameters
    /// - `window`: the window (unused by the store; kept so the Enter key and the button call it the same way).
    /// - `cx`: the view context.
    fn save_group(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.group_form else {
            return;
        };
        if !Self::group_form_valid(form, cx) {
            return;
        }
        let name = form.name.read(cx).value().to_string();
        let picked = form.picked.clone();
        let id = form.id.clone();
        match &id {
            Some(id) => {
                if self.store.edit_group(id, &name, &picked) {
                    // A chosen group that lost machines takes its choice away from them.
                    self.model.group_changed(id, Some(&picked));
                }
            }
            None => {
                self.store.add_group(&name, &picked);
            }
        }
        self.flush_store();
        self.close_pop(cx);
    }

    /// Deletes a group (its machines stay) and leaves it when it was the chosen one.
    ///
    /// # Parameters
    /// - `id`: the group's id.
    /// - `cx`: the view context.
    fn delete_group(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.store.remove_group(id) {
            self.model.group_changed(id, None);
            // The window goes back to a terminal of a machine when nothing was chosen below the group.
            self.model.select_first_pane();
            self.ensure_attached(cx);
        }
        self.flush_store();
        self.close_pop(cx);
    }

    /// The content of the windows of a group: its details, the dialog that makes or edits it, and the question before it goes.
    ///
    /// # Parameters
    /// - `pop`: the open window (one of the group variants).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The content; empty when the group is gone (the window closes it at the next frame).
    pub(super) fn group_pop(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let panel = v_flex().gap_3().p_4();
        match pop {
            InfoPop::Group { id } => {
                let Some(group) = self.visible_groups().into_iter().find(|g| g.id == *id) else {
                    return div().into_any_element();
                };
                let names: Vec<String> = group
                    .machines
                    .iter()
                    .filter_map(|key| self.model.machine(key))
                    .map(|m| self.machine_title(m))
                    .collect();
                let built_in = group.is_built_in();
                let delete_id = id.clone();
                let edit_id = id.clone();
                // Every word of the details can be selected and copied (see `spaces_area::selectable`).
                panel
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(selectable("group-title", t("machines.group.details.title"))),
                    )
                    // The group of all machines can be neither edited nor deleted: the window only says so.
                    .children(built_in.then(|| {
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(selectable("group-notice", t("machines.group.all.notice")))
                    }))
                    .child(info_text_row(
                        p,
                        t("machines.group.name"),
                        self.group_name(&group),
                    ))
                    .child(info_text_row(
                        p,
                        t("machines.group.members"),
                        names.join(", "),
                    ))
                    .children((!built_in).then(|| {
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("group-delete")
                                    .danger()
                                    .label(t("machines.group.delete"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.info_pop = Some(InfoPop::GroupDelete {
                                            id: delete_id.clone(),
                                        });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("group-edit")
                                    .outline()
                                    .icon(pencil_icon())
                                    .label(t("machines.group.edit.title"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let anchor = this.pop_anchor;
                                        this.open_group_form(
                                            Some(edit_id.clone()),
                                            anchor,
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                    }))
                    .into_any_element()
            }
            InfoPop::GroupDelete { id } => {
                let id = id.clone();
                let back = id.clone();
                panel
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("machines.group.delete.title")),
                    )
                    .child(
                        div()
                            .text_color(p.muted)
                            .child(t("machines.group.delete.message")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("group-delete-cancel")
                                    .label(t("common.cancel"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.info_pop = Some(InfoPop::Group { id: back.clone() });
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("group-delete-confirm")
                                    .danger()
                                    .label(t("machines.group.delete"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.delete_group(&id, cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            InfoPop::GroupEdit => self.group_form_pop(cx),
            InfoPop::GroupMachine => self.group_machine_pop(cx),
            _ => div().into_any_element(),
        }
    }

    /// The dialog that makes or edits a group: its name and the machines it holds.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The content; empty when no form is open.
    fn group_form_pop(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let Some(form) = &self.group_form else {
            return div().into_any_element();
        };
        let valid = Self::group_form_valid(form, cx);
        let rows: Vec<AnyElement> = self
            .model
            .world
            .machines
            .iter()
            .enumerate()
            .map(|(index, machine)| {
                let key = machine_key(machine);
                let picked = form.picked.contains(&key);
                h_flex()
                    .id(("group-pick", index))
                    .w_full()
                    .h(self.ui(PICK_ROW))
                    .gap_2()
                    .items_center()
                    .px_2p5()
                    .rounded_md()
                    .border_1()
                    .border_color(if picked { p.accent } else { p.border })
                    .bg(if picked { p.selected } else { p.raised })
                    .hover(|s| s.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(form) = this.group_form.as_mut() {
                            // Unticking removes it; ticking puts it at the end, so the order is the order of the ticks.
                            match form.picked.iter().position(|k| *k == key) {
                                Some(at) => {
                                    form.picked.remove(at);
                                }
                                None => form.picked.push(key.clone()),
                            }
                        }
                        cx.notify();
                    }))
                    .child(self.machine_badge(machine, 22.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.machine_title(machine)),
                    )
                    .child(if picked {
                        Icon::new(IconName::CircleCheck)
                            .size_4()
                            .text_color(p.accent)
                            .into_any_element()
                    } else {
                        // Keeps the rows alike: an empty place where the tick would be.
                        div().size(self.ui(16.0)).into_any_element()
                    })
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t(if form.id.is_some() {
                        "machines.group.edit.title"
                    } else {
                        "machines.group.new"
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("machines.group.hint")),
            )
            .child(Input::new(&form.name))
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("machines.group.pickMachines").to_uppercase()),
            )
            .child(v_flex().gap_1p5().children(rows))
            .children(form.picked.is_empty().then(|| {
                div()
                    .text_xs()
                    .text_color(p.blocked)
                    .child(t("machines.group.needMachine"))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("group-cancel")
                            .label(t("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_pop(cx))),
                    )
                    .child(
                        Button::new("group-save")
                            .primary()
                            .disabled(!valid)
                            .label(t("machines.group.save"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_group(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

/// The side of the machine mark in a card's corner tag.
const TAG_MARK: f32 = 14.0;
/// The size of the machine name in a card's corner tag.
const TAG_TEXT: f32 = 10.5;
/// How strong the fill of a tag is: the text colour at this opacity over the card.
const TAG_FILL: f32 = 0.08;
/// The most of its card's width the name in a corner tag may take (the rest of the tag is the mark).
const TAG_WIDTH_SHARE: f32 = 0.8;

impl DogrApp {
    /// The chosen group when it holds several machines (so the workspaces column is one merged list); `None` for no
    /// group, for a group of one machine (that machine's own list) and for a group that is gone.
    ///
    /// # Returns
    /// The group.
    // TEST:groups::tests[the_tree_follows_the_groups_own_order_and_new_cards_go_to_the_end]
    pub(super) fn merged_group(&self) -> Option<Group> {
        let id = self.model.selection.group.as_deref()?;
        self.visible_groups()
            .into_iter()
            .find(|g| g.id == id && g.is_merged())
    }

    /// The mode and the fold of the list the workspaces column shows: the group's own listing, or the machine's.
    ///
    /// # Parameters
    /// - `group`: the merged group's id, or `None` for a machine's list.
    /// - `machine`: the machine's key (used without a group).
    ///
    /// # Returns
    /// `(mode, fold)`.
    pub(super) fn scope_listing(&self, group: Option<&str>, machine: &str) -> (Mode, bool) {
        match group {
            Some(id) => {
                let listing = self.store.listing(id);
                (listing.mode, listing.fold)
            }
            None => (self.store.mode(machine), self.store.fold(machine)),
        }
    }

    /// Sets the mode of the list the workspaces column shows (see [`DogrApp::scope_listing`]).
    ///
    /// # Parameters
    /// - `group`: the merged group's id, or `None` for a machine's list.
    /// - `machine`: the machine's key (used without a group).
    /// - `mode`: the new mode.
    pub(super) fn set_scope_mode(&mut self, group: Option<&str>, machine: &str, mode: Mode) {
        match group {
            Some(id) => {
                self.store.change_listing(id, |l| {
                    l.mode = mode;
                    true
                });
            }
            None => self.store.set_mode(machine, mode),
        }
    }

    /// Sets the fold of the list the workspaces column shows (see [`DogrApp::scope_listing`]).
    ///
    /// # Parameters
    /// - `group`: the merged group's id, or `None` for a machine's list.
    /// - `machine`: the machine's key (used without a group).
    /// - `fold`: whether cards that are not chosen fold.
    pub(super) fn set_scope_fold(&mut self, group: Option<&str>, machine: &str, fold: bool) {
        match group {
            Some(id) => {
                self.store.change_listing(id, |l| {
                    l.fold = fold;
                    true
                });
            }
            None => self.store.set_fold(machine, fold),
        }
    }

    /// The list of a merged group: the first-level cards of all its machines in the group's own order (a card nobody
    /// placed yet goes to the end, machine by machine), or the flat urgency list over all of them. Every card or row
    /// says which machine it is on.
    ///
    /// # Parameters
    /// - `group`: the group (several machines).
    /// - `mode`: the order the person chose.
    /// - `fold`: whether cards that are not chosen fold.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The list, or a blank notice when there is nothing to list.
    // TEST:groups::tests[the_tree_follows_the_groups_own_order_and_new_cards_go_to_the_end, the_urgency_list_puts_unreachable_machines_last]
    pub(super) fn group_body(
        &self,
        group: &Group,
        mode: Mode,
        fold: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sources = self.group_sources(&group.machines, self.only_needs);
        let listing = self.store.listing(&group.id);
        let cards = groups::merged_cards(&sources, &listing);
        // A machine that cannot be reached has no spaces to list: the core forgets what ran there, so a row at the top
        // says so (the iOS app does the same for a machine it never got data from).
        let away = self.away_rows(group, cx);
        if cards.is_empty() && away.is_empty() {
            return self.blank(t(if self.only_needs {
                "overview.empty.needsYou"
            } else {
                "overview.empty.title"
            }));
        }
        match mode {
            Mode::Tree => {
                // Every first-level card can be carried to any place of the list, also between machines: the group keeps
                // its own order. The list is named by the group's id and a card by its machine and space together,
                // because space ids repeat between machines.
                let siblings: Rc<Vec<String>> =
                    Rc::new(cards.iter().map(|gc| gc.key.token()).collect());
                let items: Vec<AnyElement> = cards
                    .iter()
                    .map(|gc| {
                        // Ids repeat between machines: a card is the chosen one only on the machine that holds it.
                        let on_chosen_machine = self.model.selection.machine.as_deref()
                            == Some(gc.key.machine.as_str());
                        let context = CardContext {
                            machine: gc.key.machine.clone(),
                            fold,
                            chosen: on_chosen_machine
                                .then(|| self.model.selection.space.clone())
                                .flatten(),
                            // What is inside a card is still ordered by its own machine.
                            reorder: !self.only_needs,
                            tagged: true,
                            away: gc.away,
                        };
                        // A filtered list shows only some of the cards: moving among them would be a guess.
                        let slot = context.reorder.then(|| Slot {
                            machine: group.id.clone(),
                            container: Container::Group(group.id.clone()),
                            key: gc.key.token(),
                            siblings: Rc::clone(&siblings),
                            label: gc.card.title.clone(),
                        });
                        self.card_view(gc.card, &context, slot.as_ref(), cx)
                    })
                    .collect();
                Self::tree_list(away.into_iter().chain(items).collect())
            }
            Mode::Urgency => {
                let held = self.held_order();
                let rows = groups::merged_urgent(&sources, held.as_deref());
                *self.held.borrow_mut() = rows.iter().map(|r| r.row.row.key.clone()).collect();
                let items: Vec<AnyElement> = rows
                    .iter()
                    .filter_map(|r| {
                        let machine = self.model.machine(&r.machine)?;
                        // The second line is the branch alone and the machine is the card's corner tag (owner,
                        // 2026-12-19), the same row as in the urgency list of one machine.
                        Some(
                            self.pane_row(
                                &r.row.row,
                                Some((r.row.slot, r.row.initial.as_str())),
                                Some(RowTag {
                                    machine,
                                    away: r.away,
                                }),
                                true,
                                false,
                                cx,
                            )
                            .into_any_element(),
                        )
                    })
                    .collect();
                self.urgency_list(away.into_iter().chain(items).collect(), cx)
            }
        }
    }

    /// The rows of the machines of a group that cannot be reached and have nothing to list: the machine's mark and name,
    /// the state in a word, and (when asking again can help) a button that dials the machine now.
    ///
    /// # Parameters
    /// - `group`: the group.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// One row for each such machine, in the group's order (none when every machine answers or has data).
    // TEST:groups::tests[only_an_offline_or_unpaired_machine_is_away]
    fn away_rows(&self, group: &Group, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = &self.palette;
        group
            .machines
            .iter()
            .filter_map(|key| self.model.machine(key))
            .filter(|m| groups::is_away(m) && m.workspaces.is_empty())
            .enumerate()
            .map(|(index, machine)| {
                let name = machine_key(machine);
                let (icon, word, tint) = self.machine_state(machine);
                // A machine that waits for a login cannot be helped by dialling again: the person has to log in.
                let can_retry = machine.link == LinkState::Unreachable;
                v_flex()
                    .id(("group-away", index))
                    .w_full()
                    .gap_1p5()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.raised)
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(self.machine_badge(machine, self.scaled(MACHINE_BADGE)))
                            .child(
                                self.clipped(
                                    cx,
                                    format!("away-name:{name}"),
                                    self.machine_title(machine),
                                    1,
                                    None,
                                )
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .text_xs()
                            .text_color(tint)
                            .child(Icon::new(icon).size_3())
                            .child(word),
                    )
                    .children(can_retry.then(|| {
                        Button::new(("group-away-retry", index))
                            .outline()
                            .small()
                            .w_full()
                            .label(t("problem.retry"))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.reconnect_machine(name.clone(), cx);
                            }))
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// Asks the core to dial a machine now instead of at its next retry, then reads the machines again.
    ///
    /// # Parameters
    /// - `key`: the machine's key.
    /// - `cx`: the view context.
    fn reconnect_machine(&mut self, key: String, cx: &mut Context<Self>) {
        let Some(machine) = identity::parse_machine_key(&key) else {
            return;
        };
        // A Rex server and a dogr-backend core are dialled again by this window, not by herdr-core.
        if self.reconnect_rex_machine(&machine, cx) || self.reconnect_dgrn_machine(&machine, cx) {
            return;
        }
        let Some(handle) = self.handles.of_machine(&machine) else {
            return;
        };
        // The connection that owns the machine reads its list again.
        let owner = machine.clone();
        cx.spawn(async move |this, cx| {
            // The call waits for the dial, so it runs on the background executor.
            let result = cx
                .background_executor()
                .spawn(async move {
                    handle
                        .machine_connect(machine.machine.as_str(), CallOptions::default())
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(_) => app.refresh_feed_of(&owner),
                    Err(why) => app.status = format!("connect machine: {why}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The tag in the top-left corner of a first-level card of a merged list: the machine's mark and name, on a fill that
    /// follows the card's rounded corner and is cut straight below and to the right. The card leaves room for it
    /// ([`DogrApp::card_view`] puts a spacer above the header).
    ///
    /// # Parameters
    /// - `machine`: the machine.
    /// - `cx`: the view context (the hover hint of a name that is cut).
    ///
    /// # Returns
    /// The tag (an absolutely placed element; its card must be `relative`).
    pub(super) fn corner_tag(&self, machine: &Machine, cx: &mut Context<Self>) -> Div {
        let p = &self.palette;
        h_flex()
            .absolute()
            .top_0()
            .left_0()
            .max_w(relative(TAG_WIDTH_SHARE))
            .gap_1p5()
            .items_center()
            .pl_1p5()
            .pr_2()
            .py_0p5()
            // The card's own corner is 6 px: the tag's top-left follows it, its other corners are only a little round.
            .rounded_tl(self.ui(6.0))
            .rounded_br(self.ui(6.0))
            .bg(p.foreground.opacity(TAG_FILL))
            .child(self.machine_badge(machine, self.scaled(TAG_MARK)))
            .child(
                self.clipped(
                    cx,
                    format!("tag-name:{}", machine_key(machine)),
                    self.machine_title(machine),
                    1,
                    None,
                )
                .text_size(self.ui(TAG_TEXT))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.muted),
            )
    }
}

impl DogrApp {
    /// What the plus of the workspaces header does: with one machine to make the space on, the page of the new workspace
    /// opens for it; with several (a merged list) a small window asks which machine first.
    ///
    /// # Parameters
    /// - `usable`: the keys of the machines that can be reached, in the group's order (not empty).
    /// - `anchor`: the plus button ([`DogrApp::trigger`]).
    /// - `window`: the window.
    /// - `cx`: the view context.
    // TEST:ui[pop_windows_are_centred_by_what_they_ask]
    pub(super) fn start_new_space(
        &mut self,
        usable: &[String],
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match usable {
            [] => {}
            [only] => self.open_new_space(only.clone(), anchor, window, cx),
            _ => {
                // The same button closes the window again.
                if self.info_pop == Some(InfoPop::GroupMachine) {
                    self.close_pop(cx);
                } else {
                    self.open_info(InfoPop::GroupMachine, anchor, window, cx);
                }
            }
        }
    }

    /// The small window that asks which machine of the chosen group gets the new workspace: a line of text and one button
    /// for each machine (mark and name). A machine that cannot be reached is quiet and does nothing.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The content; empty when the group is gone (the window closes itself at the next frame).
    fn group_machine_pop(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let Some(group) = self.merged_group() else {
            return div().into_any_element();
        };
        let rows: Vec<AnyElement> = group
            .machines
            .iter()
            .filter_map(|key| self.model.machine(key))
            .enumerate()
            .map(|(index, machine)| {
                let key = machine_key(machine);
                let ready = machine.connected();
                let row = h_flex()
                    .id(("group-machine", index))
                    .w_full()
                    .h(self.ui(PICK_ROW))
                    .gap_2()
                    .items_center()
                    .px_2p5()
                    .rounded_md()
                    .border_1()
                    .child(self.machine_badge(machine, 22.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.machine_title(machine)),
                    );
                if ready {
                    let (hover, accent) = (p.hover, p.accent);
                    row.border_color(p.border)
                        .hover(move |s| s.bg(hover).border_color(accent))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            // The page of the new workspace is a dialog; it replaces this small window.
                            let anchor = this.pop_anchor;
                            this.open_new_space(key.clone(), anchor, window, cx);
                        }))
                        .into_any_element()
                } else {
                    // Away or still connecting: the row says so and does nothing.
                    row.border_color(p.border.opacity(0.5))
                        .text_color(p.muted)
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .child(self.machine_state(machine).1),
                        )
                        .into_any_element()
                }
            })
            .collect();
        v_flex()
            .gap_2()
            .p_3()
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("groups.newSpace.hint")),
            )
            .child(v_flex().gap_1p5().children(rows))
            .into_any_element()
    }
}
