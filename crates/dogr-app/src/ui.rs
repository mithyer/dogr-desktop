//! The main window: three columns (machines, spaces, terminal) like the iPad app's landscape layout.
//!
//! The columns sit in a resizable group (the dividers drag; the widths start from `layout::columns` and a narrow window
//! hides machines first, then spaces). What is chosen lives in `model::Model`. The terminal column shows the real local
//! terminal for the live pane, and a note for a made-up one. The "chat" view of a pane is reserved: the switch is drawn
//! but disabled (version 1 is the pure terminal, see AGENTS.md).
//!
//! Every text is a key of the shared table (`i18n`), every colour a token of the theme (`palette`).
use crate::i18n::{t, tf};
use crate::layout::{self, MACHINES_RANGE, SPACES_RANGE};
use crate::local::LocalTerminal;
use crate::model::{
    Connection, Machine, MachineId, Model, Pane, PaneId, PaneStatus, Space, SpaceId,
};
use crate::palette::Palette;
use dogr_term::view::TerminalView;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

/// Height of the thin bar at the top of each column, in logical pixels.
const BAR_HEIGHT: f32 = 36.0;

/// The root view of the main window.
pub struct DogrApp {
    /// What the columns show and what is chosen.
    model: Model,
    /// The colours of the theme.
    palette: Palette,
    /// The widths of the three columns, which the dividers change.
    columns: Entity<ResizableState>,
    /// The real local terminal behind the live pane, if it started.
    terminal: Option<Entity<TerminalView>>,
    /// Keeps the terminal's reader alive.
    _local: Option<gpui_kit::Task<()>>,
    /// A problem to show over the terminal (a closed or lost connection); empty while fine.
    status: String,
}

impl DogrApp {
    /// Builds the window's content.
    ///
    /// # Parameters
    /// - `model`: what to show.
    /// - `palette`: the colours.
    /// - `local`: the started local terminal, or the reason it did not start.
    /// - `window`: the window (to give the terminal the keyboard focus).
    /// - `cx`: the view context.
    pub fn new(
        model: Model,
        palette: Palette,
        local: Result<LocalTerminal, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (terminal, reader, status) = match local {
            Ok(local) => (Some(local.view), Some(local.reader), String::new()),
            Err(why) => (None, None, why),
        };
        if let Some(view) = &terminal {
            let focus = view.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
        }
        DogrApp {
            model,
            palette,
            columns: cx.new(|_| ResizableState::default()),
            terminal,
            _local: reader,
            status,
        }
    }

    /// Shows a problem over the terminal (the reader of the local terminal calls it when the program ends).
    ///
    /// # Parameters
    /// - `text`: what happened (data from the connection, not a translated text).
    /// - `cx`: the view context (asks for a redraw).
    pub fn set_status(&mut self, text: String, cx: &mut Context<Self>) {
        self.status = text;
        cx.notify();
    }

    /// The thin bar at the top of a column.
    ///
    /// # Parameters
    /// - `title`: the left side.
    /// - `right`: what goes at the right end, if anything.
    fn bar(&self, title: impl IntoElement, right: Option<AnyElement>) -> Div {
        let p = &self.palette;
        h_flex()
            .h(px(BAR_HEIGHT))
            .flex_none()
            .px_3()
            .gap_2()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(p.border)
            .child(title)
            .children(right)
    }

    /// A small coloured dot (status of a pane, state of a machine).
    ///
    /// # Parameters
    /// - `colour`: the dot's colour, a theme colour.
    fn dot(colour: Hsla) -> Div {
        div().size(px(8.0)).flex_none().rounded_full().bg(colour)
    }

    /// The theme colour of a pane's status.
    ///
    /// # Parameters
    /// - `status`: what the pane's program is doing.
    fn status_colour(&self, status: PaneStatus) -> Hsla {
        let p = &self.palette;
        match status {
            PaneStatus::Working => p.working,
            PaneStatus::Blocked => p.blocked,
            PaneStatus::Done => p.done,
            PaneStatus::Idle => p.idle,
        }
    }

    /// The machines column.
    ///
    /// # Parameters
    /// - `cx`: the view context (the cards' click handlers).
    fn machines_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let cards: Vec<_> = self
            .model
            .machines
            .iter()
            .map(|machine| self.machine_card(machine, cx))
            .collect();
        v_flex()
            .size_full()
            .bg(p.popover)
            .child(
                self.bar(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("stage.machines")),
                        )
                        .child(
                            div()
                                .text_color(p.muted)
                                .child(self.model.machines.len().to_string()),
                        ),
                    None,
                ),
            )
            .child(
                v_flex()
                    .id("machines-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .gap_2()
                    .children(cards),
            )
            .into_any_element()
    }

    /// One machine's card: its name, how far it can be reached, and its counts.
    ///
    /// # Parameters
    /// - `machine`: the machine.
    /// - `cx`: the view context (the click handler).
    fn machine_card(&self, machine: &Machine, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        let chosen = self.model.selection.machine == Some(machine.id);
        let id: MachineId = machine.id;
        let (state_text, state_colour) = match machine.connection {
            Connection::Online => (t("machines.state.online"), p.accent),
            Connection::Connecting => (t("machines.state.connecting"), p.working),
            Connection::Offline => (t("machines.state.offline"), p.idle),
        };
        // A made-up machine says so; a real one shows its counts.
        let detail: SharedString = if machine.sample {
            t("machines.demo.line")
        } else {
            tf(
                "machines.counts %lld %lld",
                &[&machine.spaces.len(), &machine.pane_count()],
            )
        };
        let attention = machine.attention_count();
        v_flex()
            .id(("machine", id as usize))
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(if chosen { p.accent } else { p.border })
            .bg(if chosen { p.selected } else { p.raised })
            .hover(|s| s.bg(p.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.model.select_machine(id);
                cx.notify();
            }))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Self::dot(state_colour))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(machine.name.clone()),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .truncate()
                    .child(state_text),
            )
            .child(div().text_xs().text_color(p.muted).truncate().child(detail))
            .children((attention > 0).then(|| {
                div()
                    .text_xs()
                    .text_color(p.blocked)
                    .child(tf("machines.attention %lld", &[&attention]))
            }))
    }

    /// The spaces column: the chosen machine's spaces with their panes.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    fn spaces_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let machine = self.model.selected_machine();
        let count = machine.map_or(0, |m| m.spaces.len());
        let body: AnyElement = match machine {
            None => self.blank(t("blank.workspaces")),
            Some(machine) if machine.spaces.is_empty() => self.blank(t("overview.empty.title")),
            Some(machine) => {
                let cards: Vec<_> = machine
                    .spaces
                    .iter()
                    .map(|space| self.space_card(space, cx))
                    .collect();
                v_flex()
                    .id("spaces-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .gap_2()
                    .children(cards)
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .bg(p.chrome)
            .child(
                self.bar(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("stage.workspaces")),
                        )
                        .child(div().text_color(p.muted).child(count.to_string())),
                    None,
                ),
            )
            .child(body)
            .into_any_element()
    }

    /// One space's card: its name and one row for each pane.
    ///
    /// # Parameters
    /// - `space`: the space.
    /// - `cx`: the view context (the click handlers).
    fn space_card(&self, space: &Space, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        let chosen = self.model.selection.space == Some(space.id);
        let id: SpaceId = space.id;
        let rows: Vec<_> = space
            .panes
            .iter()
            .map(|pane| self.pane_row(pane, cx))
            .collect();
        v_flex()
            .id(("space", id as usize))
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(if chosen { p.accent } else { p.border })
            .bg(p.popover)
            .child(
                div()
                    .id(("space-name", id as usize))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.select_space(id);
                        cx.notify();
                    }))
                    .child(space.name.clone()),
            )
            .children(rows)
            .children(space.panes.is_empty().then(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("workspaces.noPanes"))
            }))
    }

    /// One pane's row inside a space card: a status dot and the program's name.
    ///
    /// # Parameters
    /// - `pane`: the pane.
    /// - `cx`: the view context (the click handler).
    fn pane_row(&self, pane: &Pane, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        let chosen = self.model.selection.pane == Some(pane.id);
        let id: PaneId = pane.id;
        let live = pane.live;
        h_flex()
            .id(("pane", id as usize))
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(if chosen { p.selected } else { p.popover })
            .hover(|s| s.bg(p.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.model.select_pane(id);
                // A hidden terminal lost the keyboard focus when it left the window; give it back.
                if live && let Some(view) = &this.terminal {
                    let focus = view.read(cx).focus_handle().clone();
                    window.focus(&focus, cx);
                }
                cx.notify();
            }))
            .child(Self::dot(self.status_colour(pane.status)))
            .child(div().flex_1().truncate().child(pane.title.clone()))
    }

    /// The terminal column: a bar with the pane's place and the view switch, and the terminal below.
    ///
    /// # Parameters
    /// - `_cx`: the view context.
    fn terminal_column(&self, _cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let pane = self.model.selected_pane();
        // Where the pane is: data, not language, so it is shown as it is.
        let place: String = match (
            self.model.selected_machine(),
            self.model.selected_space(),
            pane,
        ) {
            (Some(m), Some(s), Some(pn)) => format!("{} / {} \u{b7} {}", m.name, s.name, pn.title),
            (Some(m), _, _) => m.name.clone(),
            _ => String::new(),
        };
        // The screen / chat switch: only the screen exists in version 1, the chat is kept for later.
        let switch = h_flex()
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
            )
            .into_any_element();
        let content: AnyElement = match (pane, &self.terminal) {
            (Some(pane), Some(terminal)) if pane.live => {
                div().size_full().child(terminal.clone()).into_any_element()
            }
            (Some(_), _) => self.blank(t("machines.demo.line")),
            (None, _) if self.model.selection.machine.is_none() => {
                self.blank(t("blank.terminal.machine"))
            }
            (None, _) => self.blank(t("blank.terminal.pane")),
        };
        v_flex()
            .size_full()
            .bg(p.background)
            .child(self.bar(
                div().flex_1().truncate().text_color(p.muted).child(place),
                pane.map(|_| switch),
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(content)
                    // A problem of the connection, in the corner, over the screen.
                    .children((!self.status.is_empty()).then(|| {
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .p_1()
                            .text_xs()
                            .text_color(p.blocked)
                            .child(self.status.clone())
                    })),
            )
            .into_any_element()
    }

    /// A centred hint for an empty column.
    ///
    /// # Parameters
    /// - `text`: the hint (a translated text).
    fn blank(&self, text: SharedString) -> AnyElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .text_center()
            .text_color(self.palette.muted)
            .child(text)
            .into_any_element()
    }
}

impl Render for DogrApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = layout::columns(f32::from(window.viewport_size().width));
        let p = self.palette.clone();
        div()
            .size_full()
            .bg(p.canvas)
            .text_color(p.foreground)
            .text_sm()
            .child(
                h_resizable("columns")
                    .with_state(&self.columns)
                    .child(
                        resizable_panel()
                            .visible(columns.machines.is_some())
                            .size(px(columns.machines.unwrap_or(MACHINES_RANGE.0)))
                            .size_range(px(MACHINES_RANGE.0)..px(MACHINES_RANGE.1))
                            .child(self.machines_column(cx)),
                    )
                    .child(
                        resizable_panel()
                            .visible(columns.spaces.is_some())
                            .size(px(columns.spaces.unwrap_or(SPACES_RANGE.0)))
                            .size_range(px(SPACES_RANGE.0)..px(SPACES_RANGE.1))
                            .child(self.spaces_column(cx)),
                    )
                    .child(self.terminal_column(cx)),
            )
    }
}
