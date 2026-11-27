//! The "add a machine" panel: an ssh name or `user@host[:port]`, an optional name and session, and the hosts of the
//! person's `~/.ssh/config` to pick from.
//!
//! The core does the work (`machine.add` runs the system `ssh`, as herdr-app does). Whatever needs a person, such as a
//! password, a new host key or installing `hc` on the other machine, cannot be answered through a call, so the panel
//! offers to run `hc machine add ...` in a terminal pane instead ([`AddEvent::RunInTerminal`]).
//!
//! Every text is a key of the shared table; words that come from the core or from ssh are shown as they are.
// TEST:add_panel::tests (this file)
use crate::i18n::t;
use crate::palette::Palette;
use dogr_hc::Core;
use dogr_hc::machines::{
    AddError, AddRequest, SshHost, add_command, add_machine, ssh_hosts_of_file,
};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;

/// What the panel tells the window.
pub enum AddEvent {
    /// The machine was added; the window closes the panel and reads the machines again.
    Added,
    /// The person closed the panel.
    Cancelled,
    /// Run this program in a terminal on this machine, so the person can answer what ssh asks.
    RunInTerminal {
        /// The program and its arguments.
        argv: Vec<String>,
    },
}

/// The panel's state.
pub struct AddPanel {
    /// The connection to the core that adds the machine.
    core: Arc<Core>,
    /// The colours of the theme.
    palette: Palette,
    /// How ssh reaches the machine.
    target: Entity<InputState>,
    /// What to call it here (optional).
    name: Entity<InputState>,
    /// The `hc` session on that machine (optional).
    session: Entity<InputState>,
    /// The named hosts of `~/.ssh/config`.
    hosts: Vec<SshHost>,
    /// Whether `hc` is installed on the other machine when it is missing (only used by the terminal command).
    install: bool,
    /// A call is running.
    busy: bool,
    /// Why the last try failed.
    error: Option<AddError>,
    /// The running call; dropped with the panel.
    task: Option<Task<()>>,
}

impl EventEmitter<AddEvent> for AddPanel {}

impl AddPanel {
    /// Builds the panel.
    ///
    /// # Parameters
    /// - `core`: the core that adds the machine.
    /// - `palette`: the colours.
    /// - `window`: the window (the inputs need it).
    /// - `cx`: the panel's context.
    pub fn new(
        core: Arc<Core>,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |key: &str, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = t(key);
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let target = field("desktop.add.target", window, cx);
        let name = field("add.field.name", window, cx);
        let session = field("desktop.add.session", window, cx);
        // Enter in any field tries to add the machine.
        for input in [&target, &name, &session] {
            cx.subscribe_in(input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.submit(cx);
                }
            })
            .detach();
        }
        let hosts = std::env::var_os("HOME")
            .map(PathBuf::from)
            .map(|home| ssh_hosts_of_file(&home.join(".ssh/config"), &home))
            .unwrap_or_default();
        let focus = target.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        AddPanel {
            core,
            palette,
            target,
            name,
            session,
            hosts,
            install: true,
            busy: false,
            error: None,
            task: None,
        }
    }

    /// What the inputs say, as a request.
    ///
    /// # Parameters
    /// - `cx`: the context (reads the inputs).
    fn request(&self, cx: &App) -> AddRequest {
        AddRequest {
            target: self.target.read(cx).value().to_string(),
            name: self.name.read(cx).value().to_string(),
            session: self.session.read(cx).value().to_string(),
            ..Default::default()
        }
    }

    /// Adds the machine through the core; the answer arrives later as an event or as an error line.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn submit(&mut self, cx: &mut Context<Self>) {
        let request = self.request(cx);
        if self.busy || request.target.trim().is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let core = self.core.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            // The call waits on ssh, which may take a while: never on the window's thread.
            let result = cx
                .background_executor()
                .spawn(async move { add_machine(&core, &request) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(_) => cx.emit(AddEvent::Added),
                    Err(error) => panel.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    /// Asks the window to run `hc machine add ...` in a terminal.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn run_in_terminal(&mut self, cx: &mut Context<Self>) {
        let request = self.request(cx);
        if request.target.trim().is_empty() {
            return;
        }
        let argv = terminal_command(&request, self.install, &t("desktop.add.pressEnter"));
        cx.emit(AddEvent::RunInTerminal { argv });
    }

    /// Puts a host of the ssh config into the target field.
    ///
    /// # Parameters
    /// - `alias`: the host's alias.
    /// - `window`: the window (the input needs it).
    /// - `cx`: the panel's context.
    fn pick_host(&mut self, alias: &str, window: &mut Window, cx: &mut Context<Self>) {
        let alias = alias.to_owned();
        self.target
            .update(cx, |input, cx| input.set_value(alias, window, cx));
        self.error = None;
        cx.notify();
    }
}

impl Render for AddPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let (words, verbatim) = self.error.as_ref().map_or((None, None), error_words);
        let needs_person = self.error.as_ref().is_some_and(AddError::needs_person);
        let hosts: Vec<_> = self
            .hosts
            .iter()
            .enumerate()
            .map(|(i, host)| {
                let alias = host.alias.clone();
                let detail = [host.user.as_deref(), host.hostname.as_deref()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("@");
                div()
                    .id(("ssh-host", i))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(p.border)
                    .bg(p.raised)
                    .hover(|s| s.bg(p.hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_host(&alias, window, cx);
                    }))
                    .child(div().text_xs().child(host.alias.clone()))
                    .child(div().text_xs().text_color(p.muted).child(detail))
            })
            .collect();
        let card = v_flex()
            .w(px(480.0))
            .max_h(px(560.0))
            .gap_3()
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .bg(p.popover)
            .text_color(p.foreground)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("add.title")),
            )
            .children((!hosts.is_empty()).then(|| {
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.add.hosts")),
                    )
                    .child(
                        h_flex()
                            .id("ssh-hosts")
                            .flex_wrap()
                            .max_h(px(120.0))
                            .overflow_y_scroll()
                            .gap_1()
                            .children(hosts),
                    )
            }))
            .child(Input::new(&self.target))
            .child(Input::new(&self.name))
            .child(Input::new(&self.session))
            .children(words.map(|key| div().text_xs().text_color(p.blocked).child(t(key))))
            .children(verbatim.map(|text| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(SharedString::from(text))
            }))
            .children(needs_person.then(|| {
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        Checkbox::new("install-hc")
                            .label(t("desktop.add.install"))
                            .checked(self.install)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.install = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("run-in-terminal")
                            .label(t("desktop.add.openTerminal"))
                            .on_click(cx.listener(|this, _, _, cx| this.run_in_terminal(cx))),
                    )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("add-cancel")
                            .label(t("common.cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(AddEvent::Cancelled))),
                    )
                    .child(
                        Button::new("add-submit")
                            .primary()
                            .label(if self.busy {
                                t("common.working")
                            } else {
                                t("common.add")
                            })
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            );
        // A dimmed layer over the window, the card in the middle. A click on the layer is swallowed so nothing below
        // it reacts while the panel is open.
        div()
            .id("add-panel")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.canvas.opacity(0.7))
            .occlude()
            .child(card)
    }
}

/// How to say a failure: the key of our own sentence (if there is one) and the words that came from the core or ssh,
/// to be shown as they are.
///
/// # Parameters
/// - `error`: what `machine.add` answered.
///
/// # Returns
/// `(key of a sentence, the core's words)`; either may be `None`.
pub fn error_words(error: &AddError) -> (Option<&'static str>, Option<String>) {
    match error {
        AddError::NameTaken => (Some("desktop.add.error.nameTaken"), None),
        AddError::AlreadyAdded => (Some("desktop.add.error.alreadyAdded"), None),
        AddError::Unreachable(why) => (Some("desktop.add.error.unreachable"), Some(why.clone())),
        AddError::HcMissing | AddError::Incompatible => (Some("desktop.add.needsPerson"), None),
        AddError::NeedsLogin(why) => (Some("desktop.add.needsPerson"), Some(why.clone())),
        AddError::Invalid(why) | AddError::Other(why) => (None, Some(why.clone())),
    }
}

/// The text of a shell word: inside single quotes, with each `'` closed, escaped and opened again.
///
/// # Parameters
/// - `text`: any text.
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The program that runs `hc machine add ...` in a terminal and then waits for Enter, so the person can read what it
/// printed before the terminal closes.
///
/// # Parameters
/// - `request`: what to add.
/// - `install`: also copy `hc` to the other machine when it is missing or too old.
/// - `press_enter`: the sentence that tells the person to press Enter (a translated text).
///
/// # Returns
/// The program and arguments for `terminal.run`.
pub fn terminal_command(request: &AddRequest, install: bool, press_enter: &str) -> Vec<String> {
    let add = add_command(request, install)
        .iter()
        .map(|word| shell_quote(word))
        .collect::<Vec<_>>()
        .join(" ");
    let script = format!(
        "{add}; printf '\\n%s\\n' {}; read _",
        shell_quote(press_enter)
    );
    vec!["/bin/sh".to_owned(), "-c".to_owned(), script]
}

#[cfg(test)]
mod tests {
    // Named imports on purpose: `use super::*` would pull GPUI's `test` macro in and break `#[test]`.
    use super::{error_words, shell_quote, terminal_command};
    use dogr_hc::machines::{AddError, AddRequest};

    #[test]
    fn words_of_the_core_are_shown_as_they_are() {
        assert_eq!(
            error_words(&AddError::NameTaken),
            (Some("desktop.add.error.nameTaken"), None)
        );
        assert_eq!(
            error_words(&AddError::Unreachable("no route".into())),
            (
                Some("desktop.add.error.unreachable"),
                Some("no route".into())
            )
        );
        assert_eq!(
            error_words(&AddError::Invalid("no target".into())),
            (None, Some("no target".into()))
        );
        assert_eq!(
            error_words(&AddError::HcMissing),
            (Some("desktop.add.needsPerson"), None)
        );
    }

    #[test]
    fn a_quote_in_a_word_cannot_break_out() {
        assert_eq!(shell_quote("plain"), "'plain'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("a b;c"), "'a b;c'");
    }

    #[test]
    fn the_terminal_command_waits_for_enter() {
        let request = AddRequest {
            target: "me@box:2222".into(),
            name: "box".into(),
            ..Default::default()
        };
        let argv = terminal_command(&request, true, "Press Enter to close.");
        assert_eq!(&argv[..2], ["/bin/sh", "-c"]);
        assert_eq!(
            argv[2],
            "'hc' 'machine' 'add' 'me@box:2222' '--name' 'box' '--install'; printf '\\n%s\\n' 'Press Enter to close.'; read _"
        );
    }
}
