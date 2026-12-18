//! The "add a machine" panel: an ssh name or `user@host[:port]`, an optional name and session, and the hosts of the
//! person's `~/.ssh/config` to pick from.
//!
//! The panel adds three kinds of machine, and herdr-core and dogr-backend are asked the same two questions: where the
//! machine is ("This computer" or "Another computer (ssh)") and then what the kind needs.
//!
//! - **A core of this computer** (herdr-core or dogr-backend) is a record that Dogr keeps and connects, one for each
//!   session, so one computer can have several cards ([`crate::dgrn_hosts::new_herdr_host`], [`crate::dgrn_hosts::new_host`],
//!   [`AddEvent::AddedCore`]). The record is made here and now, with no call. For dogr-backend the panel first looks for
//!   its program ([`DgrnProbe`]); when it is missing, the button "Install dogr-backend" runs its official installer
//!   ([`dogr_hc::install::Installer::official_dgrn`], off the window's thread) and the line to run by hand is shown beside
//!   it; nothing is installed otherwise. For herdr-core nothing is looked for: a core that cannot start shows its own
//!   card and the window's install page.
//! - **Another computer reached over ssh** is added through a connected core of the same kind ([`ThroughCore`]); with
//!   none connected the page says to add the one of this computer first.
//! - **A Rex server** is added here and now, with no call: the panel checks the endpoint and the name
//!   ([`crate::rex_hosts::new_host`]) and hands the finished record to the window ([`AddEvent::AddedRex`]), which keeps
//!   it and connects.
//!
//! For a Rex server on this computer the panel first looks for it ([`crate::rex_probe`]): when the server is running
//! its socket is filled in; when it is not, or Rex is not installed at all, the panel says so and offers what helps:
//! "Start the server" for an installed Rex whose server is off, and for a missing Rex "Install and start" (on macOS:
//! only the small `rex` program is downloaded, [`crate::rex_install`]) and the page that tells how to install it.
//! The panel itself starts a Rex server only after one of those two buttons was pressed (library decisions D25 and
//! D53); a server that is already in the list is also started by the window when it is not running (see
//! [`crate::rex_probe::revive`]). The look, the install and the start run programs, so they run off the window's thread.
//!
//! A server on this computer needs a Unix socket, so a system without them (Windows) cannot keep one: there the choice
//! "This computer" stays in the panel but only says that it is not available, and nothing can be added with it. A Rex
//! server on another computer (ssh) is added on every system, and is what the panel offers first on such a system
//! ([`crate::rex_hosts::usable`], [`crate::rex_hosts::first_kind`]).
//!
//! For a machine over ssh the core does the work (`machine.add` runs the system `ssh`, as herdr-app does). Whatever needs a person, such as a
//! password, a new host key or installing `hc` on the other machine, cannot be answered through a call, so the panel
//! offers to run `hc machine add ...` in a terminal pane instead ([`AddEvent::RunInTerminal`]).
//!
//! Every text is a key of the shared table; words that come from the core or from ssh are shown as they are.
// TEST:add_panel::tests (this file)
use crate::backend::Handle;
use crate::dgrn_hosts::{self, CoreKind, DgrnHost};
use crate::i18n::{t, tf};
use crate::palette::Palette;
use crate::rex_hosts::{
    EndpointError, EndpointKind, NewHostError, RexHost, first_kind, new_host, usable,
};
use crate::rex_install::{self, Problem};
use crate::rex_probe::{self, RexProbe};
use crate::setup::{self, Failure};
use dogr_hc::install::{self as hc_install, InstallError, Installer};
use dogr_hc::machines::{
    AddError, AddRequest, SshHost, add_command, add_command_of, add_machine, ssh_hosts_of_file,
};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::path::PathBuf;

/// What the panel tells the window.
pub enum AddEvent {
    /// The machine was added; the window closes the panel and reads the machines again.
    Added {
        /// The record of the core that added it: the window reads the machines of that core again.
        through: String,
    },
    /// A core of this computer (a herdr-core or a dogr-backend session) was added; the window keeps the record, closes
    /// the panel and connects.
    AddedCore {
        /// The new record (its host id is not known yet).
        host: DgrnHost,
    },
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
    /// A herdr-core: a session of this computer, or another computer that a herdr-core reaches over ssh (the first
    /// choice, as before Rex).
    Core,
    /// A Rex server, on this computer or on another one.
    Rex,
    /// A dogr-backend core of this computer (a session of the `dgrn` program).
    Dgrn,
}

/// A core that is connected now, and so can add a machine over ssh.
#[derive(Clone)]
pub struct ThroughCore {
    /// The record's id ([`DgrnHost::id`]).
    pub id: String,
    /// The program the core is a session of: a machine is added through a core of the kind that was chosen.
    pub kind: CoreKind,
    /// The record's name, as the person sees it in the list.
    pub name: String,
    /// The core's session: it names the core for a terminal that has to answer ssh's questions.
    pub session: String,
    /// The handle of the core's connection, which adds the machine.
    pub handle: Handle,
}

/// What the look for the dogr-backend program found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DgrnProbe {
    /// The look is running.
    Checking,
    /// A program answers as a dogr-backend; this is the line it printed (`dgrn 0.1.23`).
    Found(String),
    /// There is none on this computer.
    Missing,
}

/// Why a dogr-backend core was not added, as the page says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DgrnError(dgrn_hosts::NewHostError);

/// Why a Rex server was not added, as the page says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RexError(NewHostError);

/// What the page is doing, at the person's request, for the Rex of this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RexWork {
    /// Downloading the `rex` program and starting its server.
    Installing,
    /// Starting the server of a program that is installed.
    Starting,
}

/// The sentence for a start that did not end with a running server.
const START_ERROR_KEY: &str = "desktop.add.rex.start.error";

/// The panel's state.
pub struct AddPanel {
    /// The cores that are connected (they can add a machine over ssh; the kind that was chosen is listed).
    cores: Vec<ThroughCore>,
    /// The core that adds a machine over ssh: an index of `cores`, `None` while no core of the chosen kind is connected.
    through: Option<usize>,
    /// For the herdr-core and dogr-backend choices: whether the machine to add is another computer reached over ssh
    /// (`true`) or a core of this computer (`false`). The other computer is added through a connected core of the same
    /// kind (`remote_form`).
    remote: bool,
    /// The cores that are kept already, of both kinds (a second record of the same session of a program is refused).
    dgrn_hosts: Vec<DgrnHost>,
    /// Why the last try to add a core of this computer failed.
    dgrn_error: Option<DgrnError>,
    /// What the look for the dogr-backend program found; `None` until it was asked.
    dgrn_probe: Option<DgrnProbe>,
    /// The running look; replaced by the next one and dropped with the panel.
    dgrn_task: Option<Task<()>>,
    /// Whether the install of dogr-backend that the person asked for is running. While it runs no look is made and the
    /// whole panel is held by the veil. Closing the panel does not stop the script; it ends by itself.
    dgrn_installing: bool,
    /// Why the last install of dogr-backend did not work (shown in the error colour, under the state).
    dgrn_note: Option<Failure>,
    /// Whether the program that was found came from the install button just now (the page then says so).
    dgrn_installed_now: bool,
    /// The session of a core of this computer, herdr-core or dogr-backend (empty: the usual one).
    dgrn_session: Entity<InputState>,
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
    /// The install or start that the person asked for and that is running now. While it runs no look is made and the
    /// buttons are away. Closing the panel does not stop a program that is already running; it ends by itself.
    rex_work: Option<RexWork>,
    /// The key of the sentence that says why the last install or start did not work (shown in the error colour).
    rex_note: Option<&'static str>,
    /// Whether the server that was found came from the install button just now (the page then says so).
    rex_installed_now: bool,
    /// The running install or start; dropped with the panel.
    work_task: Option<Task<()>>,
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
    /// - `cores`: the cores that are connected now (each can add a machine over ssh).
    /// - `rex_hosts`: the Rex servers that are kept already.
    /// - `dgrn_hosts`: the cores that are kept already (herdr-core and dogr-backend records).
    /// - `palette`: the colours.
    /// - `window`: the window (the inputs need it).
    /// - `cx`: the panel's context.
    pub fn new(
        cores: Vec<ThroughCore>,
        rex_hosts: Vec<RexHost>,
        dgrn_hosts: Vec<DgrnHost>,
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
        let dgrn_session = field("desktop.add.dgrn.session", window, cx);
        // Enter in any field tries to add the machine.
        for input in [&target, &socket, &name, &session, &dgrn_session] {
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
        // The panel starts on herdr-core / "This computer", whose first field is the session name (`dgrn_session`), so that
        // is the field that takes the keys at once; focusing the ssh target here would send the first typing to a field
        // that is not on the screen (found in a window check, 2026-12-18).
        let focus = dgrn_session.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        AddPanel {
            cores,
            through: None,
            remote: false,
            dgrn_hosts,
            dgrn_error: None,
            dgrn_probe: None,
            dgrn_task: None,
            dgrn_installing: false,
            dgrn_note: None,
            dgrn_installed_now: false,
            dgrn_session,
            palette,
            base: Base::Core,
            // On a system that cannot keep a server of this computer the panel starts at the kind that works.
            rex_kind: first_kind(rex_probe::SUPPORTED),
            rex_hosts,
            rex_error: None,
            rex_probe: None,
            rex_filled: None,
            probe_task: None,
            rex_work: None,
            rex_note: None,
            rex_installed_now: false,
            work_task: None,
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

    /// Whether the form is the one of a machine that a core adds over ssh (target, name, session): the "Another
    /// computer" choice of herdr-core and of dogr-backend.
    ///
    /// # Returns
    /// `true` when the machine is added through a core by `add_machine`, `false` for a record kept here (Rex, or a core
    /// of this computer).
    // TEST:add_panel::tests[the_other_computer_of_a_core_is_added_through_a_connected_core_of_its_kind]
    fn remote_form(&self) -> bool {
        self.base != Base::Rex && self.remote
    }

    /// The program the chosen kind is a session of.
    ///
    /// # Returns
    /// [`CoreKind::DogrBackend`] for the dogr-backend choice, else [`CoreKind::HerdrCore`] (the Rex choice never asks).
    fn wanted_kind(&self) -> CoreKind {
        if self.base == Base::Dgrn {
            CoreKind::DogrBackend
        } else {
            CoreKind::HerdrCore
        }
    }

    /// The core that adds a machine over ssh now.
    ///
    /// # Returns
    /// The chosen connected core, or `None` while no core of the chosen kind is connected.
    fn chosen_core(&self) -> Option<&ThroughCore> {
        self.through.and_then(|i| self.cores.get(i))
    }

    /// Puts `through` on a connected core of the chosen kind (the first one when the earlier choice is another kind).
    fn pick_through(&mut self) {
        let kinds: Vec<CoreKind> = self.cores.iter().map(|core| core.kind).collect();
        self.through = remote_through(&kinds, self.wanted_kind(), self.through);
    }

    /// Whether an install or a start of Rex, or an install of dogr-backend, is running. The window keeps the panel open
    /// meanwhile: a click outside or Esc does not close it (`DogrApp::close_pop`), and the panel itself blocks every
    /// control (see `render`).
    ///
    /// # Returns
    /// `true` from the press of "Install and start", "Start the server" or "Install dogr-backend" until its result is
    /// taken.
    // No automatic test: the workspace has no window test harness yet (see docs/design.md, "The lock while it runs").
    pub fn is_working(&self) -> bool {
        self.rex_work.is_some() || self.dgrn_installing
    }

    /// Adds the machine through the core; the answer arrives later as an event or as an error line.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn submit(&mut self, cx: &mut Context<Self>) {
        // Enter in a field reaches here too, so the lock cannot rest on the overlay alone.
        if self.is_working() {
            return;
        }
        match self.base {
            Base::Rex => {
                self.submit_rex(cx);
                return;
            }
            Base::Core | Base::Dgrn if !self.remote => {
                self.submit_core(cx);
                return;
            }
            // The other computer is added through a connected core of the chosen kind.
            Base::Core | Base::Dgrn => {}
        }
        let request = self.request(cx);
        // Without a connected core of the kind nothing adds the machine: the page says so and the button is dead, so
        // Enter in a field must not get round it.
        let Some(core) = self.chosen_core() else {
            return;
        };
        if self.busy || request.target.trim().is_empty() {
            return;
        }
        let (connection, through) = (core.handle.clone(), core.id.clone());
        self.busy = true;
        self.error = None;
        cx.notify();
        self.task = Some(cx.spawn(async move |this, cx| {
            // The call waits on ssh, which may take a while: never on the window's thread.
            let result = cx
                .background_executor()
                .spawn(async move { add_machine(connection.as_ref(), &request) })
                .await;
            let _ = this.update(cx, |panel, cx| {
                panel.busy = false;
                match result {
                    Ok(_) => cx.emit(AddEvent::Added { through }),
                    Err(error) => panel.error = Some(error),
                }
                cx.notify();
            });
        }));
    }

    /// Makes the record of a core of this computer out of the inputs; the window keeps it and connects. Nothing is
    /// called, so the answer is at once: the event, or the words under the inputs. A dogr-backend whose program was not
    /// found makes no record (the page says so; the button is dead then, and Enter in a field must not get round it).
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    // TEST:dgrn_hosts::tests[a_new_host_is_named_and_checked_against_the_list, a_new_herdr_core_is_a_record_of_its_own_kind]
    fn submit_core(&mut self, cx: &mut Context<Self>) {
        let kind = self.wanted_kind();
        if kind == CoreKind::DogrBackend && !matches!(self.dgrn_probe, Some(DgrnProbe::Found(_))) {
            return;
        }
        let session = self.dgrn_session.read(cx).value().to_string();
        let name = self.name.read(cx).value().to_string();
        let made = match kind {
            CoreKind::HerdrCore => {
                dgrn_hosts::new_herdr_host(&session, &name, &self.dgrn_hosts, nanos_now())
            }
            CoreKind::DogrBackend => {
                dgrn_hosts::new_host(&session, &name, &self.dgrn_hosts, nanos_now())
            }
        };
        match made {
            Ok(host) => cx.emit(AddEvent::AddedCore { host }),
            Err(error) => {
                self.dgrn_error = Some(DgrnError(error));
                cx.notify();
            }
        }
    }

    /// Looks for the dogr-backend program of this computer. Called when the dogr-backend choice is made and by the
    /// "Check again" button, so a program installed meanwhile is found. The program that is found is kept for the
    /// connections the window opens ([`dogr_hc::dgrn_bin::ensure`]). Nothing is started by the look except the program's
    /// own `--version`.
    ///
    /// # Parameters
    /// - `window`: the window (the answer is taken through it).
    /// - `cx`: the panel's context.
    // TEST:dgrn_bin::tests (the look itself)
    fn check_dgrn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // An install that is running ends with its own look; one made now would answer about the time before it.
        if self.dgrn_installing {
            return;
        }
        self.dgrn_probe = Some(DgrnProbe::Checking);
        // What the earlier install said is about the time before this look.
        self.dgrn_note = None;
        self.dgrn_installed_now = false;
        cx.notify();
        // Replacing the task drops the earlier look, so a slow old answer never overwrites a newer one.
        self.dgrn_task = Some(cx.spawn_in(window, async move |this, cx| {
            // The look runs programs and, last, the person's login shell: never on the window's thread.
            let found = cx
                .background_executor()
                .spawn(async move {
                    let bin = dogr_hc::dgrn_bin::ensure()?;
                    dogr_hc::dgrn_bin::version(&bin)
                })
                .await;
            let _ = this.update_in(cx, |panel, _window, cx| {
                panel.dgrn_probe = Some(found.map_or(DgrnProbe::Missing, DgrnProbe::Found));
                panel.dgrn_task = None;
                cx.notify();
            });
        }));
    }

    /// Installs dogr-backend with its official installer. Only the button "Install dogr-backend" calls this: nothing is
    /// installed otherwise. The script downloads a program of some megabytes, so it runs off the window's thread; the
    /// panel is held by the veil meanwhile. A program that ends up there and answers as a dogr-backend is remembered for
    /// the connections the window opens ([`dogr_hc::dgrn_bin::use_program`]), so a folder outside the usual places works.
    ///
    /// # Parameters
    /// - `window`: the window (the answer is taken through it).
    /// - `cx`: the panel's context.
    // TEST:install::tests[the_dogr_backend_installer_takes_its_own_names_only] (the install itself)
    fn install_dgrn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_working() || !hc_install::can_install_dgrn_here() {
            return;
        }
        self.dgrn_installing = true;
        self.dgrn_note = None;
        self.dgrn_installed_now = false;
        // A look that is still on its way would answer about the time before the install.
        self.dgrn_task = None;
        cx.notify();
        self.work_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let home = home_folder().ok_or_else(|| {
                        InstallError::Script("the home folder is not known".to_owned())
                    })?;
                    let bin = Installer::official_dgrn(&home).run()?;
                    // The installer checked that the program runs; the line it printed is what the page shows.
                    let line = dogr_hc::dgrn_bin::version(&bin).ok_or(InstallError::NotFound)?;
                    Ok::<_, InstallError>((bin, line))
                })
                .await;
            let _ = this.update_in(cx, |panel, _window, cx| {
                panel.dgrn_installing = false;
                panel.work_task = None;
                match result {
                    Ok((bin, line)) => {
                        dogr_hc::dgrn_bin::use_program(bin);
                        panel.dgrn_probe = Some(DgrnProbe::Found(line));
                        panel.dgrn_installed_now = true;
                    }
                    // Nothing counts as installed: the look before the install (missing) stands, with the reason.
                    Err(error) => panel.dgrn_note = Some(setup::dgrn_failure_of(&error)),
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
    // TEST:rex_hosts::tests[a_new_host_is_named_and_checked_against_the_list, a_local_server_needs_a_system_with_unix_sockets]
    fn submit_rex(&mut self, cx: &mut Context<Self>) {
        // Enter in a field reaches here too, so the disabled button is not the only guard: a server of this computer
        // is never kept where this system cannot dial it.
        if !usable(self.rex_kind, rex_probe::SUPPORTED) {
            return;
        }
        let endpoint = match self.rex_kind {
            EndpointKind::Local => self.socket.read(cx).value().to_string(),
            EndpointKind::Ssh => self.target.read(cx).value().to_string(),
        };
        let name = self.name.read(cx).value().to_string();
        // An empty field is not an error to shout about: it does nothing, as the herdr-core form does.
        if endpoint.trim().is_empty() {
            return;
        }
        match new_host(
            self.rex_kind,
            &endpoint,
            &name,
            &self.rex_hosts,
            nanos_now(),
        ) {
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
        if self.is_working() {
            return;
        }
        self.base = base;
        self.rex_error = None;
        self.dgrn_error = None;
        // What the other core said about an earlier try is no answer for this kind.
        self.error = None;
        // The other computer is added by a connected core of the kind that was chosen: a core picked for the other kind
        // does not stay.
        if self.remote_form() {
            self.pick_through();
        }
        self.focus_first(window, cx);
        if base == Base::Rex && self.rex_kind == EndpointKind::Local {
            self.check_rex(window, cx);
        }
        // The program is looked for each time the choice is made, so one installed meanwhile is found. The other
        // computer does not need it on this one: the cores that are connected are what adds the machine.
        if base == Base::Dgrn && !self.remote {
            self.check_dgrn(window, cx);
        }
        cx.notify();
    }

    /// Chooses, for the herdr-core and dogr-backend kinds, between a core of this computer and another computer reached
    /// over ssh.
    ///
    /// # Parameters
    /// - `remote`: `true` for another computer, `false` for this one.
    /// - `window`: the window (focus needs it).
    /// - `cx`: the panel's context.
    // TEST:add_panel::tests[the_other_computer_of_a_core_is_added_through_a_connected_core_of_its_kind]
    fn choose_remote(&mut self, remote: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_working() {
            return;
        }
        self.remote = remote;
        self.error = None;
        self.dgrn_error = None;
        if remote {
            // Only a connected core of the kind can add the machine: the first one is the default.
            self.pick_through();
        } else if self.base == Base::Dgrn {
            // The program of a dogr-backend is looked for again, so one installed meanwhile is found.
            self.check_dgrn(window, cx);
        }
        self.focus_first(window, cx);
        cx.notify();
    }

    /// Chooses which core adds a machine over ssh.
    ///
    /// # Parameters
    /// - `through`: an index of `cores` (a connected core of the chosen kind).
    /// - `cx`: the panel's context.
    fn choose_through(&mut self, through: usize, cx: &mut Context<Self>) {
        if self.is_working() {
            return;
        }
        self.through = Some(through);
        // What the other core said about an earlier try is no answer for this one.
        self.error = None;
        cx.notify();
    }

    /// Chooses where a Rex server is and puts the cursor in the field that needs the text.
    ///
    /// # Parameters
    /// - `kind`: this computer or another one.
    /// - `window`: the window (focus needs it).
    /// - `cx`: the panel's context.
    fn choose_rex_kind(&mut self, kind: EndpointKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_working() {
            return;
        }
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
        // A look beside a running install or start would answer "not installed" in the middle of it.
        if !rex_probe::SUPPORTED || self.rex_work.is_some() {
            return;
        }
        self.rex_note = None;
        self.rex_installed_now = false;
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

    /// Downloads the `rex` program, puts it into `~/.local/bin` and starts its server. Only the button "Install and
    /// start" calls this: nothing is installed or started otherwise.
    ///
    /// # Parameters
    /// - `window`: the window (the answer fills an input, which needs it).
    /// - `cx`: the panel's context.
    // TEST:rex_install::tests (the install itself)
    fn install_and_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rex_work.is_some() || !rex_install::SUPPORTED {
            return;
        }
        self.begin_work(RexWork::Installing, cx);
        self.work_task = Some(cx.spawn_in(window, async move |this, cx| {
            // Downloading, unpacking and starting take seconds: never on the window's thread.
            let result = cx
                .background_executor()
                .spawn(async move {
                    let home = std::env::var_os("HOME")
                        .filter(|home| !home.is_empty())
                        .map(PathBuf::from)
                        .ok_or(Problem::Folder)?;
                    let source = rex_install::Source::official().ok_or(Problem::Download)?;
                    rex_install::install(&home, &source)?;
                    Ok::<RexProbe, Problem>(rex_probe::start_here())
                })
                .await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.finish_work(result, true, window, cx);
            });
        }));
    }

    /// Starts the Rex server of the installed program. Only the button "Start the server" calls this.
    ///
    /// # Parameters
    /// - `window`: the window (the answer fills an input, which needs it).
    /// - `cx`: the panel's context.
    fn start_rex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rex_work.is_some() {
            return;
        }
        self.begin_work(RexWork::Starting, cx);
        self.work_task = Some(cx.spawn_in(window, async move |this, cx| {
            // `rex server start` may take a moment: never on the window's thread.
            let found = cx
                .background_executor()
                .spawn(async move { rex_probe::start_here() })
                .await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.finish_work(Ok(found), false, window, cx);
            });
        }));
    }

    /// Marks that the person's install or start is running: no look runs beside it, the earlier sentences go.
    ///
    /// # Parameters
    /// - `work`: what is starting.
    /// - `cx`: the panel's context.
    fn begin_work(&mut self, work: RexWork, cx: &mut Context<Self>) {
        self.rex_work = Some(work);
        self.rex_note = None;
        self.rex_installed_now = false;
        self.rex_error = None;
        // A look that is still on its way would answer about the time before the work.
        self.probe_task = None;
        cx.notify();
    }

    /// Takes the end of an install or a start: the page then says what is true now.
    ///
    /// # Parameters
    /// - `result`: the answer of the start after the work, or why the install did not happen (in that case nothing
    ///   was installed and the earlier answer of the look stands).
    /// - `installed`: whether the program came from the install button just now.
    /// - `window`: the window (setting an input's text needs it).
    /// - `cx`: the panel's context.
    fn finish_work(
        &mut self,
        result: Result<RexProbe, Problem>,
        installed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.rex_work = None;
        self.work_task = None;
        match result {
            Err(problem) => {
                self.rex_note = Some(problem.key());
                cx.notify();
            }
            Ok(probe) => {
                // A server that is not there after the start is said in words of its own, next to the state.
                self.rex_note = matches!(probe, RexProbe::NotRunning | RexProbe::Failed)
                    .then_some(START_ERROR_KEY);
                self.rex_installed_now = installed && matches!(probe, RexProbe::Found(_));
                self.finish_probe(probe, window, cx);
            }
        }
    }

    /// What the page says under the "This computer" / "Another computer" choice for a Rex server on this computer: the
    /// result of the look (or of the install or start that is running), the sentence for what did not work, and the
    /// buttons that help.
    ///
    /// # Parameters
    /// - `p`: the colours.
    /// - `cx`: the panel's context (the buttons listen through it).
    fn rex_local_notice(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        // A system that cannot dial a Unix socket (Windows) has nothing to look for, install or start: say it plainly
        // and point at the choice that works, with none of the buttons below.
        if !rex_probe::SUPPORTED {
            return v_flex().gap_1().child(
                div()
                    .text_xs()
                    .text_color(p.blocked)
                    .child(t("desktop.add.rex.local.unavailable")),
            );
        }
        let idle = self.rex_work.is_none();
        let words = match (self.rex_work, &self.rex_probe) {
            (Some(RexWork::Installing), _) => t("desktop.add.rex.install.busy"),
            (Some(RexWork::Starting), _) => t("desktop.add.rex.start.busy"),
            (None, Some(RexProbe::Checking)) => t("desktop.add.rex.probe.checking"),
            (None, Some(RexProbe::Found(_))) if self.rex_installed_now => {
                t("desktop.add.rex.install.done")
            }
            (None, Some(RexProbe::Found(_))) => t("desktop.add.rex.probe.found"),
            (None, Some(RexProbe::NotRunning)) => t("desktop.add.rex.probe.notRunning"),
            (None, Some(RexProbe::NotInstalled)) => t("desktop.add.rex.probe.missing"),
            (None, Some(RexProbe::Failed)) => t("desktop.add.rex.probe.failed"),
            // Not asked (a system that cannot ask): the plain hint, as before the look existed.
            (None, None) => t("desktop.add.rex.hint.local"),
        };
        let missing = idle && self.rex_probe == Some(RexProbe::NotInstalled);
        // The install is offered only where the small program can be fetched (see `rex_install`).
        let can_install =
            missing && rex_install::SUPPORTED && rex_install::Source::official().is_some();
        let can_start = idle && self.rex_probe == Some(RexProbe::NotRunning);
        let can_again = idle
            && matches!(
                self.rex_probe,
                Some(RexProbe::NotRunning | RexProbe::NotInstalled | RexProbe::Failed)
            );
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(p.muted).child(words))
            // Before anything is downloaded the page says what the button will do and from where.
            .children(can_install.then(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.add.rex.install.note"))
            }))
            .children(
                self.rex_note
                    .map(|key| div().text_xs().text_color(p.blocked).child(t(key))),
            )
            .children((can_install || can_start || missing || can_again).then(|| {
                h_flex()
                    .gap_2()
                    .children(can_install.then(|| {
                        Button::new("rex-install")
                            .primary()
                            .small()
                            .label(t("desktop.add.rex.install.run"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.install_and_start(window, cx);
                            }))
                    }))
                    .children(can_start.then(|| {
                        Button::new("rex-start")
                            .primary()
                            .small()
                            .label(t("desktop.add.rex.start.run"))
                            .on_click(cx.listener(|this, _, window, cx| this.start_rex(window, cx)))
                    }))
                    .children(missing.then(|| {
                        let button = Button::new("rex-get")
                            .small()
                            .label(t("desktop.add.rex.probe.install"))
                            .on_click(cx.listener(|_, _, _, _| {
                                // The system opens the page in the person's browser.
                                dogr_term::links::open(&dogr_term::links::Target::Url(
                                    rex_probe::INSTALL_URL.to_owned(),
                                ));
                            }));
                        // Where the program cannot be installed from here, this page is the main way.
                        if can_install {
                            button
                        } else {
                            button.primary()
                        }
                    }))
                    .children(can_again.then(|| {
                        Button::new("rex-again")
                            .small()
                            .label(t("desktop.add.rex.probe.again"))
                            .on_click(cx.listener(|this, _, window, cx| this.check_rex(window, cx)))
                    }))
            }))
    }

    /// The question which core adds a machine over ssh: one of the connected cores of the chosen kind (several sessions of
    /// one computer can be connected at once). It is asked only for the other computer.
    ///
    /// # Parameters
    /// - `p`: the colours.
    /// - `cx`: the panel's context (the choices listen through it).
    ///
    /// # Returns
    /// The row, or `None` when there is no question (not the other computer, or no core of the kind is connected).
    fn through_row(&self, p: &Palette, cx: &mut Context<Self>) -> Option<Div> {
        if !self.remote_form() {
            return None;
        }
        let wanted = self.wanted_kind();
        let chips: Vec<_> = self
            .cores
            .iter()
            .enumerate()
            .filter(|(_, core)| core.kind == wanted)
            .map(|(i, core)| {
                // The name is the person's own text (or the program's name), shown as it is.
                chip(
                    ("add-through", i),
                    SharedString::from(core.name.clone()),
                    self.through == Some(i),
                    p,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.choose_through(i, cx)))
            })
            .collect();
        if chips.is_empty() {
            return None;
        }
        Some(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(p.muted)
                        .child(t("desktop.add.through")),
                )
                .child(h_flex().flex_wrap().gap_1().children(chips)),
        )
    }

    /// What the page says for a dogr-backend core: what it is, what the look for its program found, and what helps when
    /// the program is missing: "Install dogr-backend" (where its installer runs), the line to run by hand with a copy
    /// button, and the button that looks again.
    ///
    /// # Parameters
    /// - `p`: the colours.
    /// - `cx`: the panel's context (the buttons listen through it).
    fn dgrn_notice(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        // While the install runs the veil covers the panel and the state is not asked again.
        let missing = !self.dgrn_installing && self.dgrn_probe == Some(DgrnProbe::Missing);
        // The install is offered only where an installer script of dogr-backend can run (macOS, Linux and Windows).
        let can_install = missing && hc_install::can_install_dgrn_here();
        let words = match &self.dgrn_probe {
            None | Some(DgrnProbe::Checking) => t("desktop.add.dgrn.probe.checking"),
            Some(DgrnProbe::Found(_)) if self.dgrn_installed_now => {
                t("desktop.add.dgrn.install.done")
            }
            Some(DgrnProbe::Found(_)) => t("desktop.add.dgrn.probe.found"),
            // With a button the sentence only says what is true; without one it also says what to do.
            Some(DgrnProbe::Missing) if hc_install::can_install_dgrn_here() => {
                t("desktop.add.dgrn.probe.absent")
            }
            Some(DgrnProbe::Missing) => t("desktop.add.dgrn.probe.missing"),
        };
        // What the installer would do, from the same value the button uses, so the page never names another folder.
        let installer = can_install.then(|| {
            let home = home_folder().unwrap_or_default();
            (Installer::official_dgrn(&home), home)
        });
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.add.dgrn.hint")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(if missing { p.blocked } else { p.muted })
                    .child(words),
            )
            // The program's own line (`dgrn 0.1.23`), shown as it is.
            .children(match &self.dgrn_probe {
                Some(DgrnProbe::Found(line)) => Some(
                    div()
                        .text_xs()
                        .text_color(p.muted)
                        .child(SharedString::from(line.clone())),
                ),
                _ => None,
            })
            // Before anything is downloaded the page says what the button will do and where it puts the program.
            .children(installer.as_ref().map(|(installer, home)| {
                let place = setup::place_text(&installer.bin_dir, home);
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(tf("desktop.add.dgrn.install.note", &[&place]))
            }))
            // Why the last install did not work: the sentence, and under it what the computer said (data, shown as it is).
            .children(self.dgrn_note.as_ref().filter(|_| missing).map(|failure| {
                v_flex()
                    .gap_0p5()
                    .text_xs()
                    .text_color(p.blocked)
                    .child(t(failure.key))
                    .children(
                        failure
                            .detail
                            .clone()
                            .map(|detail| div().min_w_0().child(detail)),
                    )
            }))
            .children(missing.then(|| {
                h_flex()
                    .gap_2()
                    .children(can_install.then(|| {
                        Button::new("dgrn-install")
                            .primary()
                            .small()
                            .label(t("desktop.add.dgrn.install.run"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.install_dgrn(window, cx);
                            }))
                    }))
                    .child({
                        let again = Button::new("dgrn-again")
                            .small()
                            .label(t("desktop.add.rex.probe.again"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.check_dgrn(window, cx)),
                            );
                        // Where nothing can be installed from here, looking again after a hand install is the main button.
                        if can_install { again } else { again.primary() }
                    })
            }))
            // The same installation by hand, with a copy button, for a person who wants to see the line first.
            .children(installer.map(|(installer, _)| {
                let line = installer.shell_line();
                let shown = SharedString::from(line.clone());
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.add.dgrn.install.manual")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(p.border)
                                    .bg(p.chrome)
                                    .text_xs()
                                    // The command, exactly as it runs: data, not a sentence.
                                    .child(shown),
                            )
                            .child(
                                Button::new("dgrn-copy")
                                    .outline()
                                    .small()
                                    .icon(IconName::Copy)
                                    .label(t("common.copy"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            line.clone(),
                                        ));
                                    })),
                            ),
                    )
            }))
    }

    /// Puts the cursor in the first field of what is being added.
    ///
    /// # Parameters
    /// - `window`: the window.
    /// - `cx`: the panel's context.
    fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = match self.base {
            Base::Rex if self.rex_kind == EndpointKind::Local => &self.socket,
            Base::Core | Base::Dgrn if !self.remote => &self.dgrn_session,
            Base::Core | Base::Rex | Base::Dgrn => &self.target,
        };
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// Asks the window to run `hc machine add ...` in a terminal.
    ///
    /// # Parameters
    /// - `cx`: the panel's context.
    fn run_in_terminal(&mut self, cx: &mut Context<Self>) {
        if self.is_working() {
            return;
        }
        let request = self.request(cx);
        if request.target.trim().is_empty() {
            return;
        }
        let press_enter = t("desktop.add.pressEnter");
        // The core that failed is the one that is asked again, in its own program and session.
        let Some(core) = self.chosen_core() else {
            return;
        };
        let argv = match core.kind {
            CoreKind::DogrBackend => dgrn_terminal_command(
                &request,
                self.install,
                &dogr_hc::dgrn_bin::program().to_string_lossy(),
                &core.session,
                &press_enter,
            ),
            CoreKind::HerdrCore => {
                herdr_terminal_command(&request, self.install, &core.session, &press_enter)
            }
        };
        cx.emit(AddEvent::RunInTerminal { argv });
    }

    /// Puts a host of the ssh config into the target field.
    ///
    /// # Parameters
    /// - `alias`: the host's alias.
    /// - `window`: the window (the input needs it).
    /// - `cx`: the panel's context.
    fn pick_host(&mut self, alias: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_working() {
            return;
        }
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
        // A core of this computer, as a record kept here: a dogr-backend (it needs its program) or a herdr-core (the
        // record is made at once; a core that cannot start shows it on its own card). The other computer is a machine
        // added through a core (`core`) and takes the other form.
        let dgrn = self.base == Base::Dgrn && !self.remote;
        let herdr_local = self.base == Base::Core && !self.remote;
        let remote = self.remote_form();
        // Which of the three kinds shows as chosen: exactly one (herdr-core was shown as chosen beside dogr-backend before).
        let chosen = chosen_bases(self.base);
        // A machine added through a core (a connected herdr-core or dogr-backend), as against a record kept here.
        let core = remote;
        // What is said under the inputs: the core's answer for a machine of a core, our own sentence for the others.
        let (words, verbatim) = if rex {
            (self.rex_error.map(rex_error_key), None)
        } else if dgrn || herdr_local {
            (
                self.dgrn_error
                    .map(|error| dgrn_error_key(error, self.base)),
                None,
            )
        } else {
            self.error.as_ref().map_or((None, None), error_words)
        };
        let needs_person = core && self.error.as_ref().is_some_and(AddError::needs_person);
        // The ssh config helps wherever an ssh target is typed: a core, and a Rex server on another computer.
        let wants_target = core || (rex && self.rex_kind == EndpointKind::Ssh);
        let first_input = if wants_target {
            &self.target
        } else if dgrn || herdr_local {
            &self.dgrn_session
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
        // While an install or a start runs, every control is dead: the inputs are disabled, the buttons too, and a veil
        // over the whole panel takes the clicks. Closing is held back by the window (`DogrApp::close_pop`).
        let working = self.is_working();
        // The choice "This computer" on a system that cannot keep it: the fields and the add button stay dead.
        let blocked = (rex && !usable(self.rex_kind, rex_probe::SUPPORTED))
            // A dogr-backend core is kept only when its program was found: a record without one could not connect.
            || (dgrn && !matches!(self.dgrn_probe, Some(DgrnProbe::Found(_))))
            // The other computer is added by a connected core of the kind: with none, there is nothing to add it.
            || (remote && self.through.is_none());
        // The words of what is running: a Rex install or start, or the install of dogr-backend.
        let busy_words = match (self.rex_work, self.dgrn_installing) {
            (Some(RexWork::Installing), _) => Some(t("desktop.add.rex.install.busy")),
            (Some(RexWork::Starting), _) => Some(t("desktop.add.rex.start.busy")),
            (None, true) => Some(t("desktop.add.dgrn.install.busy")),
            (None, false) => None,
        };
        let veil = busy_words.map(|words| {
            div()
                .absolute()
                .inset_0()
                // `occlude` is what stops the clicks and the hover of everything under the veil.
                .occlude()
                .bg(p.popover.opacity(0.8))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(Spinner::new().large().color(p.accent))
                .child(div().text_sm().text_color(p.foreground).child(words))
        });
        // Only the content: the pop window (`pop_window.rs`) draws the border, the background, the scroll and the arrow.
        v_flex()
            .relative()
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
                        chip("add-base-core", t("desktop.add.base.core"), chosen[0], &p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.choose_base(Base::Core, window, cx);
                            }),
                        ),
                    )
                    .child(
                        chip("add-base-rex", t("desktop.add.base.rex"), chosen[1], &p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.choose_base(Base::Rex, window, cx);
                            }),
                        ),
                    )
                    .child(
                        chip("add-base-dgrn", t("desktop.add.base.dgrn"), chosen[2], &p).on_click(
                            cx.listener(|this, _, window, cx| {
                                this.choose_base(Base::Dgrn, window, cx);
                            }),
                        ),
                    ),
            )
            // herdr-core and dogr-backend ask first where the machine is: this computer, or another one reached over ssh.
            .children((self.base != Base::Rex).then(|| {
                let herdr = self.base == Base::Core;
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
                                chip("add-core-local", t("desktop.add.rex.local"), !remote, &p)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_remote(false, window, cx);
                                    })),
                            )
                            .child(
                                chip("add-core-ssh", t("desktop.add.rex.ssh"), remote, &p)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_remote(true, window, cx);
                                    })),
                            ),
                    )
                    .children(remote.then(|| {
                        div()
                            .text_xs()
                            // With no connected core the sentence says what to do first, in the error colour.
                            .text_color(if self.through.is_none() {
                                p.blocked
                            } else {
                                p.muted
                            })
                            .child(match (self.through.is_none(), herdr) {
                                (true, true) => t("desktop.add.core.remote.none"),
                                (true, false) => t("desktop.add.dgrn.remote.none"),
                                (false, true) => t("desktop.add.core.remote.hint"),
                                (false, false) => t("desktop.add.dgrn.remote.hint"),
                            })
                    }))
                    // What a herdr-core of this computer is: a session, one card for each.
                    .children(herdr_local.then(|| {
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.add.core.local.hint"))
                    }))
            }))
            .children(self.through_row(&p, cx))
            .children(dgrn.then(|| self.dgrn_notice(&p, cx)))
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
            .child(Input::new(first_input).disabled(working || blocked))
            .child(Input::new(&self.name).disabled(working || blocked))
            // A Rex server has no session to name here: the server's own sessions are what its card lists. A core of this
            // computer has its own session field, the first one above; this one names the session on the other computer.
            .children(core.then(|| Input::new(&self.session).disabled(working)))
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
                            .disabled(working)
                            .label(t("common.cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(AddEvent::Cancelled))),
                    )
                    .child(
                        Button::new("add-submit")
                            .primary()
                            .label(if self.busy && core {
                                t("common.working")
                            } else {
                                t("common.add")
                            })
                            .loading(self.busy && core)
                            .disabled(working || blocked)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            // Last, so that it lies over everything above.
            .children(veil)
    }
}

/// The core that adds the other computer. Only a connected core of the chosen kind can (the kinds do not mix: a herdr-core
/// adds with `hc`, a dogr-backend with `dgrn`), so a missing choice, or one of the other kind, becomes the first core of
/// the kind.
///
/// # Parameters
/// - `kinds`: the kind of each connected core, in the order of the panel's list.
/// - `wanted`: the kind that was chosen.
/// - `current`: the index chosen before (an earlier choice of the panel), if any.
///
/// # Returns
/// `current` when it points at a core of the kind, else the first core of the kind, else `None` when none is connected.
// TEST:add_panel::tests[the_other_computer_of_a_core_is_added_through_a_connected_core_of_its_kind]
fn remote_through(kinds: &[CoreKind], wanted: CoreKind, current: Option<usize>) -> Option<usize> {
    match current {
        Some(i) if kinds.get(i) == Some(&wanted) => Some(i),
        _ => kinds.iter().position(|kind| *kind == wanted),
    }
}

/// Which of the three kinds of machine shows as chosen.
///
/// # Parameters
/// - `base`: the kind that is being added.
///
/// # Returns
/// The flags of herdr-core, Rex and dogr-backend in this order; exactly one is `true`. herdr-core used to be told by
/// "not Rex", so it stayed filled beside dogr-backend.
// TEST:add_panel::tests[exactly_one_kind_shows_as_chosen]
fn chosen_bases(base: Base) -> [bool; 3] {
    [base == Base::Core, base == Base::Rex, base == Base::Dgrn]
}

/// One choice of a row of choices: a small box, filled when it is the chosen one. The caller adds the click.
///
/// # Parameters
/// - `id`: the element id (unique in the panel).
/// - `label`: the words in the box.
/// - `chosen`: whether this is the chosen one.
/// - `p`: the colours.
fn chip(
    id: impl Into<ElementId>,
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
            EndpointError::Empty
            | EndpointError::ControlCharacter
            | EndpointError::TooLong
            | EndpointError::BadEscape,
        ) => "desktop.add.rex.error.badSocket",
        NewHostError::Endpoint(EndpointError::BadTarget) => "desktop.add.rex.error.badTarget",
    }
}

/// The person's home folder, where the installers of the backends put their programs.
///
/// # Returns
/// `HOME`, or `USERPROFILE` on Windows (which has no `HOME`); `None` when neither is set or both are empty.
fn home_folder() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|home| !home.is_empty()))
        .map(PathBuf::from)
}

/// The key of the sentence that says why a core of this computer was not added.
///
/// # Parameters
/// - `error`: what [`dgrn_hosts::new_host`] or [`dgrn_hosts::new_herdr_host`] answered.
/// - `base`: the kind that was being added (the sentence names its program).
///
/// # Returns
/// The key of our own sentence.
// TEST:add_panel::tests[every_dogr_backend_failure_has_a_sentence]
fn dgrn_error_key(error: DgrnError, base: Base) -> &'static str {
    match (error.0, base) {
        (dgrn_hosts::NewHostError::AlreadyAdded, Base::Core) => {
            "desktop.add.core.error.alreadyAdded"
        }
        (dgrn_hosts::NewHostError::AlreadyAdded, _) => "desktop.add.dgrn.error.alreadyAdded",
        (dgrn_hosts::NewHostError::Session(_), _) => "desktop.add.dgrn.error.session",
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

/// The program that runs `hc machine add ...` in a terminal in the session of a herdr-core and then waits for Enter, so
/// the person can read what it printed before the terminal closes.
///
/// # Parameters
/// - `request`: what to add.
/// - `install`: also copy `hc` to the other machine when it is missing or too old.
/// - `session`: the core's session, passed as `HC_SESSION` so the machine is added to that core.
/// - `press_enter`: the sentence that tells the person to press Enter (a translated text).
///
/// # Returns
/// The program and arguments for `terminal.run`.
// TEST:add_panel::tests[the_herdr_core_terminal_command_names_its_session, the_terminal_command_waits_for_enter]
pub fn herdr_terminal_command(
    request: &AddRequest,
    install: bool,
    session: &str,
    press_enter: &str,
) -> Vec<String> {
    terminal_script(
        &add_command(request, install),
        Some(("HC_SESSION", session)),
        press_enter,
    )
}

/// The program that runs `dgrn machine add ...` in a terminal in the session of a dogr-backend core, and then waits for
/// Enter ([`herdr_terminal_command`] is the same for herdr-core).
///
/// # Parameters
/// - `request`: what to add.
/// - `install`: also copy `dgrn` to the other machine when it is missing or too old.
/// - `program`: the `dgrn` program (the one that connected, so the terminal runs the same one).
/// - `session`: the core's session, passed as `DGRN_SESSION` so the machine is added to that core.
/// - `press_enter`: the sentence that tells the person to press Enter (a translated text).
///
/// # Returns
/// The program and arguments for `terminal.run`.
// TEST:add_panel::tests[the_dogr_backend_terminal_command_names_its_session]
pub fn dgrn_terminal_command(
    request: &AddRequest,
    install: bool,
    program: &str,
    session: &str,
    press_enter: &str,
) -> Vec<String> {
    terminal_script(
        &add_command_of(program, request, install),
        Some(("DGRN_SESSION", session)),
        press_enter,
    )
}

/// The shell line of a terminal that adds a machine and then waits for Enter.
///
/// # Parameters
/// - `add`: the program and its words (each is quoted, so no word can break out).
/// - `env`: a variable to set for that program, as name and value.
/// - `press_enter`: the sentence that tells the person to press Enter.
///
/// # Returns
/// `/bin/sh -c <line>`.
fn terminal_script(add: &[String], env: Option<(&str, &str)>, press_enter: &str) -> Vec<String> {
    let words = add
        .iter()
        .map(|word| shell_quote(word))
        .collect::<Vec<_>>()
        .join(" ");
    // A quoted value after a plain name is still an assignment for the one command that follows.
    let set = env.map_or_else(String::new, |(name, value)| {
        format!("{name}={} ", shell_quote(value))
    });
    let script = format!(
        "{set}{words}; printf '\\n%s\\n' {}; read _",
        shell_quote(press_enter)
    );
    vec!["/bin/sh".to_owned(), "-c".to_owned(), script]
}

/// The time now in nanoseconds since 1970, for the id of a new record.
///
/// # Returns
/// The nanoseconds, or 0 when the clock is before 1970 (the id is made unique against the others all the same).
fn nanos_now() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
}

#[cfg(test)]
mod tests {
    // Named imports on purpose: `use super::*` would pull GPUI's `test` macro in and break `#[test]`.
    use super::{
        Base, DgrnError, Problem, RexError, START_ERROR_KEY, chosen_bases, dgrn_error_key,
        dgrn_terminal_command, error_words, herdr_terminal_command, remote_through, rex_error_key,
        shell_quote,
    };
    use crate::dgrn_hosts::{CoreKind, NewHostError as DgrnNewHostError, SessionError};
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
            NewHostError::Endpoint(EndpointError::BadEscape),
            NewHostError::Endpoint(EndpointError::BadTarget),
        ] {
            let key = rex_error_key(RexError(error));
            // A key that is missing from the table would be shown as the key itself.
            crate::i18n::twelve_texts(key).unwrap_or_else(|why| panic!("{error:?}: {why}"));
        }
        // The hints are chosen in an `if`, which the scan of literal calls does not see.
        for key in [
            "desktop.add.rex.hint.local",
            "desktop.add.rex.hint.ssh",
            // Shown instead of the hint where this computer's server cannot be kept (Windows).
            "desktop.add.rex.local.unavailable",
        ] {
            crate::i18n::twelve_texts(key).unwrap();
        }
    }

    /// The other computer is added by one of the connected cores of the chosen kind: a choice that points at no core of
    /// the kind becomes the first one of it, and with none connected there is none (the page says so).
    // TEST:add_panel[remote_through]
    #[test]
    fn the_other_computer_of_a_core_is_added_through_a_connected_core_of_its_kind() {
        use CoreKind::{DogrBackend, HerdrCore};
        let kinds = [HerdrCore, DogrBackend, HerdrCore];
        // No choice yet: the first core of the kind.
        assert_eq!(remote_through(&kinds, HerdrCore, None), Some(0));
        assert_eq!(remote_through(&kinds, DogrBackend, None), Some(1));
        // A choice that points at a core of the kind stays (several sessions of one kind can be connected).
        assert_eq!(remote_through(&kinds, HerdrCore, Some(2)), Some(2));
        // A choice of the other kind (the person changed the kind) falls back to the first core of the new one.
        assert_eq!(remote_through(&kinds, DogrBackend, Some(0)), Some(1));
        // A choice beyond the list (a core gone) falls back to the first one.
        assert_eq!(remote_through(&kinds, HerdrCore, Some(9)), Some(0));
        // With no connected core of the kind there is nothing to add the machine.
        assert_eq!(remote_through(&[HerdrCore], DogrBackend, Some(0)), None);
        assert_eq!(remote_through(&[], HerdrCore, None), None);
        // The sentences of the page are in the table in all twelve languages (the two hints are chosen in a `match`,
        // which the scan of literal calls does not see).
        for key in [
            "desktop.add.dgrn.remote.hint",
            "desktop.add.dgrn.remote.none",
            "desktop.add.core.remote.hint",
            "desktop.add.core.remote.none",
            "desktop.add.core.local.hint",
        ] {
            crate::i18n::twelve_texts(key).unwrap();
        }
    }

    /// Whatever kind is being added, exactly one chip shows as chosen, and it is the one of that kind (herdr-core stayed
    /// filled beside dogr-backend before).
    // TEST:add_panel[chosen_bases]
    #[test]
    fn exactly_one_kind_shows_as_chosen() {
        assert_eq!(chosen_bases(Base::Core), [true, false, false]);
        assert_eq!(chosen_bases(Base::Rex), [false, true, false]);
        assert_eq!(chosen_bases(Base::Dgrn), [false, false, true]);
    }

    /// Each way a core of this computer can be refused has a sentence in all twelve languages, and a herdr-core and a
    /// dogr-backend that are already in the list are not told in the other's name.
    #[test]
    fn every_dogr_backend_failure_has_a_sentence() {
        for base in [Base::Core, Base::Dgrn] {
            for error in [
                DgrnNewHostError::AlreadyAdded,
                DgrnNewHostError::Session(SessionError::TooLong),
                DgrnNewHostError::Session(SessionError::BadCharacter),
            ] {
                let key = dgrn_error_key(DgrnError(error), base);
                crate::i18n::twelve_texts(key).unwrap_or_else(|why| panic!("{error:?}: {why}"));
            }
        }
        assert_eq!(
            dgrn_error_key(DgrnError(DgrnNewHostError::AlreadyAdded), Base::Core),
            "desktop.add.core.error.alreadyAdded"
        );
        assert_eq!(
            dgrn_error_key(DgrnError(DgrnNewHostError::AlreadyAdded), Base::Dgrn),
            "desktop.add.dgrn.error.alreadyAdded"
        );
    }

    #[test]
    fn every_rex_install_problem_has_twelve_texts() {
        // The install's sentences come from `Problem::key` and the start's from a constant: neither is a literal call
        // of `t`, so the scan of the sources does not see them.
        for problem in [
            Problem::Download,
            Problem::Damaged,
            Problem::Unpack,
            Problem::Unrunnable,
            Problem::Folder,
            Problem::Exists,
        ] {
            crate::i18n::twelve_texts(problem.key())
                .unwrap_or_else(|why| panic!("{problem:?}: {why}"));
        }
        crate::i18n::twelve_texts(START_ERROR_KEY).unwrap();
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

    /// A dogr-backend core is added by its own program and in its own session; the words are the same as for `hc`.
    #[test]
    fn the_dogr_backend_terminal_command_names_its_session() {
        let request = AddRequest {
            target: "me@box".into(),
            ..Default::default()
        };
        let argv = dgrn_terminal_command(&request, false, "/x/dgrn", "work", "Press Enter.");
        assert_eq!(&argv[..2], ["/bin/sh", "-c"]);
        assert_eq!(
            argv[2],
            "DGRN_SESSION='work' '/x/dgrn' 'machine' 'add' 'me@box'; printf '\\n%s\\n' 'Press Enter.'; read _"
        );
        // A quote in the session cannot end the value early.
        let odd = dgrn_terminal_command(&request, false, "dgrn", "a'b", "x");
        assert!(odd[2].starts_with("DGRN_SESSION='a'\\''b' 'dgrn'"));
    }

    /// A herdr-core is run by `hc` in its own session, and the terminal waits for Enter so the answer can be read.
    #[test]
    fn the_herdr_core_terminal_command_names_its_session() {
        let request = AddRequest {
            target: "me@box:2222".into(),
            name: "box".into(),
            ..Default::default()
        };
        let argv = herdr_terminal_command(&request, true, "work", "Press Enter to close.");
        assert_eq!(&argv[..2], ["/bin/sh", "-c"]);
        assert_eq!(
            argv[2],
            "HC_SESSION='work' 'hc' 'machine' 'add' 'me@box:2222' '--name' 'box' '--install'; printf '\\n%s\\n' 'Press Enter to close.'; read _"
        );
    }

    #[test]
    fn the_terminal_command_waits_for_enter() {
        let request = AddRequest {
            target: "me@box".into(),
            ..Default::default()
        };
        let argv = herdr_terminal_command(&request, false, "default", "Press Enter to close.");
        assert!(argv[2].ends_with("printf '\\n%s\\n' 'Press Enter to close.'; read _"));
    }
}
