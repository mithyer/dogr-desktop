//! The "add a machine" panel: an ssh name or `user@host[:port]`, an optional name and session, and the hosts of the
//! person's `~/.ssh/config` to pick from.
//!
//! The panel adds two kinds of machine. A machine of herdr-core is added through the core (below). A Rex server is
//! added here and now, with no call: the panel checks the endpoint and the name ([`crate::rex_hosts::new_host`]) and
//! hands the finished record to the window ([`AddEvent::AddedRex`]), which keeps it and connects. Dogr never starts a
//! Rex server (library decision D25), so there is nothing to wait for and nothing that needs a terminal.
//!
//! For a Rex server on this computer the panel first looks for it ([`crate::rex_probe`]): when the server is running
//! its socket is filled in; when it is not, or Rex is not installed at all, the panel says so, and for a missing Rex
//! offers the page that tells how to install it. The look runs the `rex` program, so it runs off the window's thread.
//!
//! For herdr-core the core does the work (`machine.add` runs the system `ssh`, as herdr-app does). Whatever needs a person, such as a
//! password, a new host key or installing `hc` on the other machine, cannot be answered through a call, so the panel
//! offers to run `hc machine add ...` in a terminal pane instead ([`AddEvent::RunInTerminal`]).
//!
//! Every text is a key of the shared table; words that come from the core or from ssh are shown as they are.
// TEST:add_panel::tests (this file)
use crate::backend::Handle;
use crate::i18n::t;
use crate::palette::Palette;
use crate::rex_hosts::{EndpointError, EndpointKind, NewHostError, RexHost, new_host};
use crate::rex_probe::{self, RexProbe};
use dogr_hc::machines::{
    AddError, AddRequest, SshHost, add_command, add_machine, ssh_hosts_of_file,
};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::path::PathBuf;

/// What the panel tells the window.
pub enum AddEvent {
    /// The machine was added; the window closes the panel and reads the machines again.
    Added,
    /// A Rex server was added; the window keeps the record, closes the panel and connects to the server.
    AddedRex {
        /// The new record (its id is new and its identity is not known yet).
        host: RexHost,
    },
    /// The person closed the panel.
    Cancelled,
    /// Run this program in a terminal on this machine, so the person can answer what ssh asks.
    RunInTerminal {
        /// The program and its arguments.
        argv: Vec<String>,
    },
}

/// Which kind of machine the panel adds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    /// A machine that herdr-core reaches over ssh (the first choice, as before Rex).
    Core,
    /// A Rex server, on this computer or on another one.
    Rex,
}

/// Why a Rex server was not added, as the page says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RexError(NewHostError);

/// The panel's state.
pub struct AddPanel {
    /// The handle of the core's connection, which adds the machine.
    connection: Handle,
    /// The colours of the theme.
    palette: Palette,
    /// Which kind of machine is being added.
    base: Base,
    /// For a Rex server: whether it is on this computer or on another one.
    rex_kind: EndpointKind,
    /// The Rex servers that are kept already (a second record of the same endpoint is refused).
    rex_hosts: Vec<RexHost>,
    /// Why the last Rex try failed.
    rex_error: Option<RexError>,
    /// What the look for the Rex server of this computer found. `None` until it was asked, and always `None` on a
    /// system that cannot ask ([`rex_probe::SUPPORTED`]), where the page keeps its plain hint.
    rex_probe: Option<RexProbe>,
    /// The socket path that the look put into the field. A later look replaces only this text, never the person's own.
    rex_filled: Option<String>,
    /// The running look; replaced by the next one and dropped with the panel.
    probe_task: Option<Task<()>>,
    /// The path of a Rex server's socket on this computer.
    socket: Entity<InputState>,
    /// How ssh reaches the machine (herdr-core, or a Rex server on another computer).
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
    /// - `connection`: the handle of the core's connection, which adds the machine.
    /// - `rex_hosts`: the Rex servers that are kept already.
    /// - `palette`: the colours.
    /// - `window`: the window (the inputs need it).
    /// - `cx`: the panel's context.
    pub fn new(
        connection: Handle,
        rex_hosts: Vec<RexHost>,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |key: &str, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = t(key);
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let target = field("desktop.add.target", window, cx);
        let socket = field("desktop.add.rex.socket", window, cx);
        let name = field("add.field.name", window, cx);
        let session = field("desktop.add.session", window, cx);
        // Enter in any field tries to add the machine.
        for input in [&target, &socket, &name, &session] {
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
            connection,
            palette,
            base: Base::Core,
            rex_kind: EndpointKind::Local,
            rex_hosts,
            rex_error: None,
            rex_probe: None,
            rex_filled: None,
            probe_task: None,
            socket,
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
        if self.base == Base::Rex {
            self.submit_rex(cx);
            return;
        }
        let request = self.request(cx);
        if self.busy || request.target.trim().is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let connection = self.connection.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            // The call waits on ssh, which may take a while: never on the window's thread.
            let result = cx
                .background_executor()
                .spawn(async move { add_machine(connection.as_ref(), &request) })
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

    /// Makes the record of a Rex server out of the inputs; the window keeps it and connects. Nothing is called, so the
    /// answer is at once: the event, or the words under the inputs.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    // TEST:rex_hosts::tests[a_new_host_is_named_and_checked_against_the_list]
    fn submit_rex(&mut self, cx: &mut Context<Self>) {
        let endpoint = match self.rex_kind {
            EndpointKind::Local => self.socket.read(cx).value().to_string(),
            EndpointKind::Ssh => self.target.read(cx).value().to_string(),
        };
        let name = self.name.read(cx).value().to_string();
        // An empty field is not an error to shout about: it does nothing, as the herdr-core form does.
        if endpoint.trim().is_empty() {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        match new_host(self.rex_kind, &endpoint, &name, &self.rex_hosts, now) {
            Ok(host) => cx.emit(AddEvent::AddedRex { host }),
            Err(error) => {
                self.rex_error = Some(RexError(error));
                cx.notify();
            }
        }
    }

    /// Chooses the kind of machine to add and puts the cursor in the field that kind needs first.
    ///
    /// # Parameters
    /// - `base`: the kind chosen.
    /// - `window`: the window (focus needs it).
    /// - `cx`: the panel's context.
    fn choose_base(&mut self, base: Base, window: &mut Window, cx: &mut Context<Self>) {
        self.base = base;
        self.rex_error = None;
        self.focus_first(window, cx);
        if base == Base::Rex && self.rex_kind == EndpointKind::Local {
            self.check_rex(window, cx);
        }
        cx.notify();
    }

    /// Chooses where a Rex server is and puts the cursor in the field that needs the text.
    ///
    /// # Parameters
    /// - `kind`: this computer or another one.
    /// - `window`: the window (focus needs it).
    /// - `cx`: the panel's context.
    fn choose_rex_kind(&mut self, kind: EndpointKind, window: &mut Window, cx: &mut Context<Self>) {
        self.rex_kind = kind;
        self.rex_error = None;
        self.focus_first(window, cx);
        if kind == EndpointKind::Local {
            self.check_rex(window, cx);
        }
        cx.notify();
    }

    /// Looks for the Rex server of this computer: where the `rex` program is and, when it is, where its server
    /// listens. Called each time "Rex" on "This computer" is chosen and by the "Check again" button, so a server
    /// started meanwhile is found. Nothing is started by the look (see [`crate::rex_probe`]).
    ///
    /// # Parameters
    /// - `window`: the window (the answer fills an input, which needs it).
    /// - `cx`: the panel's context.
    // TEST:rex_probe::tests (the look itself)
    fn check_rex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !rex_probe::SUPPORTED {
            return;
        }
        self.rex_probe = Some(RexProbe::Checking);
        cx.notify();
        // Replacing the task drops the earlier look, so a slow old answer never overwrites a newer one.
        self.probe_task = Some(cx.spawn_in(window, async move |this, cx| {
            // The look runs the `rex` program, which may take a moment: never on the window's thread.
            let found = cx
                .background_executor()
                .spawn(async move { rex_probe::probe_here() })
                .await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.finish_probe(found, window, cx)
            });
        }));
    }

    /// Keeps the answer of the look and, when a server was found, puts its socket into the field.
    ///
    /// # Parameters
    /// - `found`: what the look found.
    /// - `window`: the window (setting an input's text needs it).
    /// - `cx`: the panel's context.
    fn finish_probe(&mut self, found: RexProbe, window: &mut Window, cx: &mut Context<Self>) {
        if let RexProbe::Found(socket) = &found {
            let typed = self.socket.read(cx).value().to_string();
            // Only an empty field or the text that an earlier look put there is replaced: what the person typed stays.
            if typed.trim().is_empty() || self.rex_filled.as_deref() == Some(typed.as_str()) {
                let socket = socket.clone();
                self.rex_filled = Some(socket.clone());
                self.socket
                    .update(cx, |input, cx| input.set_value(socket, window, cx));
                self.rex_error = None;
            }
        }
        self.rex_probe = Some(found);
        self.probe_task = None;
        cx.notify();
    }

    /// What the page says under the "This computer" / "Another computer" choice for a Rex server on this computer: the
    /// result of the look, and the buttons that help with it.
    ///
    /// # Parameters
    /// - `p`: the colours.
    /// - `cx`: the panel's context (the buttons listen through it).
    fn rex_local_notice(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let (words, install, again) = match &self.rex_probe {
            Some(RexProbe::Checking) => (t("desktop.add.rex.probe.checking"), false, false),
            Some(RexProbe::Found(_)) => (t("desktop.add.rex.probe.found"), false, false),
            Some(RexProbe::NotRunning) => (t("desktop.add.rex.probe.notRunning"), false, true),
            Some(RexProbe::NotInstalled) => (t("desktop.add.rex.probe.missing"), true, true),
            Some(RexProbe::Failed) => (t("desktop.add.rex.probe.failed"), false, true),
            // Not asked (a system that cannot ask): the plain hint, as before the look existed.
            None => (t("desktop.add.rex.hint.local"), false, false),
        };
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(p.muted).child(words))
            .children((install || again).then(|| {
                h_flex()
                    .gap_2()
                    .children(install.then(|| {
                        Button::new("rex-get")
                            .primary()
                            .small()
                            .label(t("desktop.add.rex.probe.install"))
                            .on_click(cx.listener(|_, _, _, _| {
                                // The system opens the page in the person's browser.
                                dogr_term::links::open(&dogr_term::links::Target::Url(
                                    rex_probe::INSTALL_URL.to_owned(),
                                ));
                            }))
                    }))
                    .children(again.then(|| {
                        Button::new("rex-again")
                            .small()
                            .label(t("desktop.add.rex.probe.again"))
                            .on_click(cx.listener(|this, _, window, cx| this.check_rex(window, cx)))
                    }))
            }))
    }

    /// Puts the cursor in the first field of what is being added.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = if self.base == Base::Rex && self.rex_kind == EndpointKind::Local {
            &self.socket
        } else {
            &self.target
        };
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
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
        self.rex_error = None;
        cx.notify();
    }
}

impl Render for AddPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette.clone();
        let rex = self.base == Base::Rex;
        // What is said under the inputs: the core's answer for a machine of herdr-core, our own sentence for Rex.
        let (words, verbatim) = if rex {
            (self.rex_error.map(rex_error_key), None)
        } else {
            self.error.as_ref().map_or((None, None), error_words)
        };
        let needs_person = !rex && self.error.as_ref().is_some_and(AddError::needs_person);
        // The ssh config helps wherever an ssh target is typed: herdr-core, and a Rex server on another computer.
        let wants_target = !rex || self.rex_kind == EndpointKind::Ssh;
        let first_input = if wants_target {
            &self.target
        } else {
            &self.socket
        };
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
        // Only the content: the pop window (`pop_window.rs`) draws the border, the background, the scroll and the arrow.
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("add.title")),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        chip("add-base-core", t("desktop.add.base.core"), !rex, &p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.choose_base(Base::Core, window, cx);
                            }),
                        ),
                    )
                    .child(
                        chip("add-base-rex", t("desktop.add.base.rex"), rex, &p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.choose_base(Base::Rex, window, cx);
                            }),
                        ),
                    ),
            )
            .children(rex.then(|| {
                let ssh = self.rex_kind == EndpointKind::Ssh;
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                chip("add-rex-local", t("desktop.add.rex.local"), !ssh, &p)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_rex_kind(EndpointKind::Local, window, cx);
                                    })),
                            )
                            .child(
                                chip("add-rex-ssh", t("desktop.add.rex.ssh"), ssh, &p).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.choose_rex_kind(EndpointKind::Ssh, window, cx);
                                    }),
                                ),
                            ),
                    )
                    .child(if ssh {
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.add.rex.hint.ssh"))
                    } else {
                        self.rex_local_notice(&p, cx)
                    })
            }))
            .children((wants_target && !hosts.is_empty()).then(|| {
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
            .child(Input::new(first_input))
            .child(Input::new(&self.name))
            // A Rex server has no session to name here: the server's own sessions are what its card lists.
            .children((!rex).then(|| Input::new(&self.session)))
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
                            .label(if self.busy && !rex {
                                t("common.working")
                            } else {
                                t("common.add")
                            })
                            .loading(self.busy && !rex)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}

/// One choice of a row of choices: a small box, filled when it is the chosen one. The caller adds the click.
///
/// # Parameters
/// - `id`: the element id (unique in the panel).
/// - `label`: the words in the box.
/// - `chosen`: whether this is the chosen one.
/// - `p`: the colours.
fn chip(
    id: &'static str,
    label: impl Into<SharedString>,
    chosen: bool,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(if chosen { p.accent } else { p.border })
        .bg(if chosen { p.selected } else { p.raised })
        .hover(|s| s.bg(p.hover))
        .cursor_pointer()
        .text_xs()
        .child(label.into())
}

/// The key of the sentence that says why a Rex server was not added.
///
/// # Parameters
/// - `error`: what [`new_host`] answered.
///
/// # Returns
/// The key of our own sentence.
// TEST:add_panel::tests[every_rex_failure_has_a_sentence]
fn rex_error_key(error: RexError) -> &'static str {
    match error.0 {
        NewHostError::AlreadyAdded => "desktop.add.error.alreadyAdded",
        NewHostError::Endpoint(EndpointError::NotAbsolute) => "desktop.add.rex.error.notAbsolute",
        // An empty text never gets here (the page does nothing then); it is said like the other bad paths all the same.
        NewHostError::Endpoint(
            EndpointError::Empty | EndpointError::ControlCharacter | EndpointError::TooLong,
        ) => "desktop.add.rex.error.badSocket",
        NewHostError::Endpoint(EndpointError::BadTarget) => "desktop.add.rex.error.badTarget",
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
    use super::{RexError, error_words, rex_error_key, shell_quote, terminal_command};
    use crate::rex_hosts::{EndpointError, NewHostError};
    use dogr_hc::machines::{AddError, AddRequest};

    #[test]
    fn every_rex_failure_has_a_sentence() {
        for error in [
            NewHostError::AlreadyAdded,
            NewHostError::Endpoint(EndpointError::Empty),
            NewHostError::Endpoint(EndpointError::NotAbsolute),
            NewHostError::Endpoint(EndpointError::ControlCharacter),
            NewHostError::Endpoint(EndpointError::TooLong),
            NewHostError::Endpoint(EndpointError::BadTarget),
        ] {
            let key = rex_error_key(RexError(error));
            // A key that is missing from the table would be shown as the key itself.
            crate::i18n::twelve_texts(key).unwrap_or_else(|why| panic!("{error:?}: {why}"));
        }
        // The two hints are chosen in an `if`, which the scan of literal calls does not see.
        for key in ["desktop.add.rex.hint.local", "desktop.add.rex.hint.ssh"] {
            crate::i18n::twelve_texts(key).unwrap();
        }
    }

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
