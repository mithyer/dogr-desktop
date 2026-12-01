//! The dialog that edits the quick commands: a list of rows (button name, command) with a remove button each, and an Add
//! button. It only shows and asks; every change is sent to the window as a [`QuickEvent`], which cleans and saves the list.
//!
//! Every text is a key of the shared table; the words a person typed are data.
// TEST:quick (the pure part of the list lives in `quick.rs`)
use crate::i18n::t;
use crate::palette::Palette;
use crate::quick::{MAX_QUICK, QuickCommand};
use crate::tools;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{Disableable, IconName, h_flex, v_flex};
use gpui_kit::*;

/// What the dialog tells the window.
pub enum QuickEvent {
    /// The list changed (a letter typed, a row added or removed). The entries are as typed: the window cleans them.
    Changed(Vec<QuickCommand>),
}

/// One row of the dialog: the two fields.
struct Row {
    /// The field for the button's name.
    name: Entity<InputState>,
    /// The field for the command line.
    command: Entity<InputState>,
}

/// The dialog's content.
pub struct QuickPanel {
    /// The colours of the theme.
    palette: Palette,
    /// The rows, in the order of the buttons.
    rows: Vec<Row>,
    /// Whether the small menu under the Add button is open (it offers the built-in commands and a custom one).
    add_open: bool,
}

impl EventEmitter<QuickEvent> for QuickPanel {}

impl QuickPanel {
    /// Builds the dialog with the saved commands (and one empty row when there are none, so that typing can start at once).
    ///
    /// # Parameters
    /// - `list`: the saved quick commands.
    /// - `palette`: the colours.
    /// - `window`: the window (the fields need it).
    /// - `cx`: the panel's context.
    pub fn new(
        list: &[QuickCommand],
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> QuickPanel {
        let mut panel = QuickPanel {
            palette,
            rows: Vec::new(),
            add_open: false,
        };
        for entry in list {
            panel.add_row(entry, window, cx);
        }
        if panel.rows.is_empty() {
            panel.add_row(&QuickCommand::default(), window, cx);
        }
        panel
    }

    /// Adds a row with two fields filled in.
    ///
    /// # Parameters
    /// - `entry`: the texts to start with.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn add_row(&mut self, entry: &QuickCommand, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(t("desktop.quick.name"));
            input.set_value(entry.name.clone(), window, cx);
            input
        });
        let command = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(t("desktop.quick.command"));
            input.set_value(entry.command.clone(), window, cx);
            input
        });
        // Every letter is kept at once, so a list left with Esc or a click outside is not lost.
        for field in [&name, &command] {
            cx.subscribe_in(field, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changed(cx);
                }
            })
            .detach();
        }
        self.rows.push(Row { name, command });
    }

    /// Whether a row already runs this program (a built-in command is offered once).
    ///
    /// # Parameters
    /// - `program`: the program's name.
    /// - `cx`: the panel's context (the fields are read).
    fn has_program(&self, program: &str, cx: &App) -> bool {
        self.rows.iter().any(|row| {
            QuickCommand {
                name: String::new(),
                command: row.command.read(cx).value().to_string(),
            }
            .program()
                == program
        })
    }

    /// Adds the row of a built-in command (lazygit, yazi) and closes the small menu.
    ///
    /// # Parameters
    /// - `program`: the built-in command's program.
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    // TEST:tools::tests[the_built_in_buttons_are_the_known_programs]
    fn add_built_in(&mut self, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.add_open = false;
        if self.rows.len() < MAX_QUICK
            && let Some(entry) = tools::builtins()
                .into_iter()
                .find(|b| b.program() == program)
        {
            self.add_row(&entry, window, cx);
            self.changed(cx);
        }
        cx.notify();
    }

    /// Adds an empty row for a command of the person's own and closes the small menu.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn add_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_open = false;
        if self.rows.len() < MAX_QUICK {
            self.add_row(&QuickCommand::default(), window, cx);
        }
        cx.notify();
    }

    /// Tells the window the list as it is now.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let list = self
            .rows
            .iter()
            .map(|row| QuickCommand {
                name: row.name.read(cx).value().to_string(),
                command: row.command.read(cx).value().to_string(),
            })
            .collect();
        cx.emit(QuickEvent::Changed(list));
    }
}

impl Render for QuickPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let full = self.rows.len() >= MAX_QUICK;
        // The small menu under Add: the built-in commands (off when a row has one already) and a custom one.
        let known: Vec<(&'static str, bool)> = tools::all()
            .iter()
            .map(|tool| (tool.program, self.has_program(tool.program, cx)))
            .collect();
        let panel = cx.entity();
        let for_open = panel.clone();
        let rows = self.rows.iter().enumerate().map(|(i, row)| {
            h_flex()
                .gap_2()
                .items_center()
                .child(div().w(rems(7.5)).child(Input::new(&row.name)))
                .child(div().flex_1().min_w_0().child(Input::new(&row.command)))
                .child(
                    Button::new(SharedString::from(format!("quick-remove-{i}")))
                        .outline()
                        .icon(IconName::Close)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if i < this.rows.len() {
                                this.rows.remove(i);
                                this.changed(cx);
                                cx.notify();
                            }
                        })),
                )
        });
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.foreground)
                    .child(t("desktop.quick.title")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.quick.hint")),
            )
            .children(rows)
            .child(
                h_flex().child(
                    Popover::new("quick-add-menu")
                        .open(self.add_open && !full)
                        .appearance(true)
                        .p_1()
                        .on_open_change(move |open, _, cx| {
                            let open = *open;
                            for_open.update(cx, |panel, cx| {
                                panel.add_open = open;
                                cx.notify();
                            });
                        })
                        .trigger(
                            Button::new("quick-add")
                                .outline()
                                .icon(IconName::Plus)
                                .label(t("common.add"))
                                .disabled(full),
                        )
                        .content(move |_, _, _| {
                            let built_in = known.iter().map(|(program, taken)| {
                                let (panel, program) = (panel.clone(), *program);
                                Button::new(SharedString::from(format!("quick-add-{program}")))
                                    .outline()
                                    .w_full()
                                    .label(SharedString::from(program))
                                    .disabled(*taken)
                                    .on_click(move |_, window, cx| {
                                        panel.update(cx, |panel, cx| {
                                            panel.add_built_in(program, window, cx)
                                        });
                                    })
                            });
                            let custom = panel.clone();
                            v_flex().gap_1().w(rems(9.0)).children(built_in).child(
                                Button::new("quick-add-custom")
                                    .outline()
                                    .w_full()
                                    .label(t("desktop.quick.add.custom"))
                                    .on_click(move |_, window, cx| {
                                        custom.update(cx, |panel, cx| panel.add_custom(window, cx));
                                    }),
                            )
                        }),
                ),
            )
    }
}
