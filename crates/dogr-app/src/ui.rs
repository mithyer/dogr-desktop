//! The main window: three columns (machines, spaces, terminal) like the iPad app's landscape layout, on real data.
//!
//! The columns sit in a resizable group (the dividers drag; the widths start from `layout::columns` and a narrow window
//! hides machines first, then spaces). What is shown comes from the watch of a herdr-core connection
//! (`dogr_hc::watch`): machines (the one the core runs on and the ones added with `hc machine add`), their spaces and
//! panes. What is chosen lives in `model::Model`. Choosing a pane attaches its terminal (once; the screen of an earlier
//! pane stays in memory while it exists) and shows it in the third column. A new space starts a shell with the labels
//! herdr-app and Collie read; an "x" closes a pane; a machine can be added in a panel (`add_panel`) and removed.
//!
//! The "chat" view of a pane is reserved: the switch is drawn but disabled (version 1 is the pure terminal, see
//! AGENTS.md).
//!
//! Every text is a key of the shared table (`i18n`), every colour a token of the theme (`palette`). Words that come
//! from the core or from a program (names, folders, titles, why a machine is unreachable) are shown as they are.
// TEST:model::tests, session::tests, add_panel::tests (the logic here is thin; the behaviour was checked live)
use crate::add_panel::{AddEvent, AddPanel};
use crate::core_io::CoreIo;
use crate::i18n::{t, tf};
use crate::layout::{self, MACHINES_RANGE, SPACES_RANGE};
use crate::model::{Model, machine_key};
use crate::palette::{self, Palette};
use crate::pop_window::{self, PopWindow};
use crate::session::{self, Backend};
use crate::settings::{self, SessionKind, Settings};
use crate::settings_panel::{PanelState, SettingsEvent, SettingsPanel};
use dogr_hc::machines::remove_machine;
use dogr_hc::watch::Watch;
use dogr_hc::world::{AgentStatus, Connection, MachineWorld, Pane, Space, World};
use dogr_hc::{Attached, Core, Stream};
use dogr_term::fonts;
use dogr_term::paint::GridFont;
use dogr_term::view::TerminalView;
use dogr_term::vt::{OptionAsAlt, Theme as TerminalTheme, Vt};
use dogr_theme::catalog::Catalog;
use gpui_kit::component::resizable::{ResizableState, h_resizable, resizable_panel};
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::*;
use serde_json::json;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// Height of the thin bar at the top of each column, in logical pixels.
const BAR_HEIGHT: f32 = 36.0;
/// Space around a terminal's screen, in logical pixels.
const PADDING: f32 = 8.0;

actions!(
    dogr,
    [
        /// Opens the settings panel.
        OpenSettings,
        /// Makes the terminal text one point larger.
        FontLarger,
        /// Makes the terminal text one point smaller.
        FontSmaller,
        /// Puts the terminal text back to the default size.
        FontReset
    ]
);

/// Binds the keys of the window's commands. Called once at start.
///
/// The modifier is Cmd on macOS and Ctrl elsewhere. The plus key is bound twice because it needs Shift on most
/// keyboards, and the plain `=` key is what people press.
///
/// # Parameters
/// - `cx`: the application.
pub fn bind_keys(cx: &mut App) {
    // `KeyBinding::new` wants text that lives for the whole run, so the two spellings are written out.
    let [settings, larger, larger_plus, smaller, reset] = if cfg!(target_os = "macos") {
        ["cmd-,", "cmd-=", "cmd-+", "cmd--", "cmd-0"]
    } else {
        ["ctrl-,", "ctrl-=", "ctrl-+", "ctrl--", "ctrl-0"]
    };
    cx.bind_keys([
        KeyBinding::new(settings, OpenSettings, None),
        KeyBinding::new(larger, FontLarger, None),
        KeyBinding::new(larger_plus, FontLarger, None),
        KeyBinding::new(smaller, FontSmaller, None),
        KeyBinding::new(reset, FontReset, None),
    ]);
    pop_window::bind_keys(cx);
}

/// The key caps of the text size shortcuts (larger, smaller, reset), for the settings panel's hint.
fn shortcut_caps() -> [String; 3] {
    let m = if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    };
    [format!("{m}+="), format!("{m}+-"), format!("{m}+0")]
}

/// What the window needs to know from the start of the app, besides the connection.
pub struct Startup {
    /// The saved choices, as read from the settings folder.
    pub settings: Settings,
    /// The settings folder (`None` when the system gives no place for it: then nothing is saved).
    pub config_dir: Option<std::path::PathBuf>,
    /// Set when the settings file could not be read (it was kept as `settings.json.broken`).
    pub settings_broken: bool,
    /// The themes to choose from.
    pub catalog: Catalog,
    /// The colours of the theme in use at the start (the environment can name another than the saved one).
    pub tokens: dogr_theme::Theme,
    /// The session this run uses.
    pub session_in_use: SessionKind,
}

/// A sentence about the settings file that the panel shows in red.
enum Notice {
    /// The file could not be read; the defaults are used.
    Broken,
    /// Saving failed, with the system's reason.
    SaveFailed(String),
}

/// A terminal of a pane that is attached to the window.
struct PaneTerminal {
    /// The view that draws the screen and takes the input.
    view: Entity<TerminalView>,
    /// Keeps the reader task alive.
    _reader: Task<()>,
    /// The connection the terminal is attached through (to leave the channel when the pane goes).
    core: Arc<Core>,
    /// The terminal's channel.
    channel: u32,
    /// Why the terminal ended or was lost, shown over its screen (data from the core, not a translated text).
    problem: Option<String>,
}

impl Drop for PaneTerminal {
    fn drop(&mut self) {
        // Leaving the channel tells the core this viewer is gone; the program keeps running there.
        self.core.detach(self.channel);
    }
}

/// The root view of the main window.
pub struct DogrApp {
    /// What the columns show and what is chosen.
    model: Model,
    /// The colours of the theme.
    palette: Palette,
    /// The colours of the terminals.
    terminal_theme: TerminalTheme,
    /// The widths of the three columns, which the dividers change.
    columns: Entity<ResizableState>,
    /// The connection to the core, if it started.
    core: Option<Arc<Core>>,
    /// The watch of the core; dropping it stops the follow-up. [`Watch::refresh`] reads everything again.
    watch: Option<Watch>,
    /// Whether the core is a scratch one (decides the shell a new space starts).
    scratch: bool,
    /// Keeps the task that applies the watch's worlds alive.
    _world: Option<Task<()>>,
    /// The terminals that are attached, by pane address.
    panes: HashMap<String, PaneTerminal>,
    /// Addresses whose attach is running.
    attaching: HashSet<String>,
    /// A terminal that was just started: choose it (machine key, address) as soon as the world shows it.
    pending_select: Option<(String, String)>,
    /// Give the chosen terminal the keyboard focus at the next frame (a hidden view lost it).
    focus_pending: bool,
    /// The "add a machine" panel while it is open.
    add: Option<Entity<AddPanel>>,
    /// A problem to show over the terminal column (a failed call or a lost connection); empty while fine.
    status: String,
    /// The person's saved choices (the window is the one place that changes them).
    settings: Settings,
    /// Where the settings are kept; `None` means they cannot be saved.
    config_dir: Option<std::path::PathBuf>,
    /// The themes to choose from.
    catalog: Catalog,
    /// The session this run uses (the saved choice applies from the next start).
    session_in_use: SessionKind,
    /// A sentence about the settings file for the settings panel.
    notice: Option<Notice>,
    /// The settings panel while it is open.
    settings_panel: Option<Entity<SettingsPanel>>,
    /// The place the open pop window points at (window coordinates).
    pop_anchor: Point<Pixels>,
    /// The focus of the pop window: the keyboard goes here when it opens, and Esc closes it while the focus is inside.
    pop_focus: FocusHandle,
    /// Where the gear button was last drawn (the shortcut opens the settings pointing at it).
    gear_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Where the "add a machine" button was last drawn.
    add_bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl DogrApp {
    /// Builds the window's content.
    ///
    /// # Parameters
    /// - `backend`: the started connection, or the reason it did not start.
    /// - `startup`: the settings, the theme list and the theme in use.
    /// - `cx`: the view context.
    pub fn new(backend: Result<Backend, String>, startup: Startup, cx: &mut Context<Self>) -> Self {
        let palette = Palette::new(&startup.tokens);
        let terminal_theme = palette::terminal_theme(&startup.tokens);
        let mut app = DogrApp {
            model: Model::default(),
            palette,
            terminal_theme,
            columns: cx.new(|_| ResizableState::default()),
            core: None,
            watch: None,
            scratch: true,
            _world: None,
            panes: HashMap::new(),
            attaching: HashSet::new(),
            pending_select: None,
            focus_pending: true,
            add: None,
            status: String::new(),
            settings: startup.settings,
            config_dir: startup.config_dir,
            catalog: startup.catalog,
            session_in_use: startup.session_in_use,
            notice: startup.settings_broken.then_some(Notice::Broken),
            settings_panel: None,
            pop_anchor: Point::default(),
            pop_focus: cx.focus_handle(),
            gear_bounds: Rc::new(Cell::new(Bounds::default())),
            add_bounds: Rc::new(Cell::new(Bounds::default())),
        };
        match backend {
            Ok(backend) => {
                app.model = Model::new(backend.first);
                app.model.select_first_pane();
                app.core = Some(backend.core);
                app.scratch = backend.scratch;
                let updates = backend.watch.updates.clone();
                app.watch = Some(backend.watch);
                // Each change of the world arrives here; the channel closes when the core is lost.
                app._world = Some(cx.spawn(async move |this, cx| {
                    while let Ok(world) = updates.recv().await {
                        if this
                            .update(cx, |app, cx| app.apply_world(world, cx))
                            .is_err()
                        {
                            return;
                        }
                    }
                    let _ = this.update(cx, |app, cx| {
                        app.set_status(t("machines.state.offline").to_string(), cx)
                    });
                }));
                app.ensure_attached(cx);
                // A scratch core starts empty: give the window a first shell so it never opens blank. The owner's own
                // core is never given a terminal unasked.
                if app.scratch && app.model.world.machines.iter().all(|m| m.pane_count() == 0) {
                    app.new_space(cx);
                }
            }
            Err(why) => app.status = why,
        }
        app
    }

    /// Shows a problem over the terminal column.
    ///
    /// # Parameters
    /// - `text`: what happened (data from the connection or a translated text).
    /// - `cx`: the view context (asks for a redraw).
    pub fn set_status(&mut self, text: String, cx: &mut Context<Self>) {
        self.status = text;
        cx.notify();
    }

    /// Takes a new world from the watch: keeps the choice while it exists, lets go of terminals whose pane is gone,
    /// attaches the chosen pane.
    ///
    /// # Parameters
    /// - `world`: the newest world.
    /// - `cx`: the view context.
    fn apply_world(&mut self, world: World, cx: &mut Context<Self>) {
        self.model.apply(world);
        self.resolve_pending(cx);
        // With no pane chosen (the first world, or the chosen pane was closed) the window shows a terminal at once.
        self.model.select_first_pane();
        let alive: HashSet<String> = self
            .model
            .addresses()
            .into_iter()
            .map(str::to_owned)
            .collect();
        self.panes.retain(|address, _| alive.contains(address));
        self.ensure_attached(cx);
        cx.notify();
    }

    /// Chooses the terminal that was just started once the world shows it.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn resolve_pending(&mut self, cx: &mut Context<Self>) {
        let Some((machine, address)) = self.pending_select.clone() else {
            return;
        };
        let present = self.model.machine(&machine).is_some_and(|m| {
            m.spaces
                .iter()
                .flat_map(Space::panes)
                .any(|p| p.address == address)
        });
        if !present {
            return;
        }
        self.pending_select = None;
        self.model.select_machine(&machine);
        self.model.select_pane(&address);
        self.focus_pending = true;
        self.status.clear();
        self.ensure_attached(cx);
        cx.notify();
    }

    /// Attaches the chosen pane's terminal when it is not attached yet. The call waits on the core, so it runs on the
    /// background executor; the view is built when the answer is back.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn ensure_attached(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(address)) = (self.core.clone(), self.model.selection.pane.clone())
        else {
            return;
        };
        if self.panes.contains_key(&address) || !self.attaching.insert(address.clone()) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let (size_core, target) = (core.clone(), address.clone());
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (cols, rows) = session::START_SIZE;
                    size_core
                        .attach(&target, cols, rows, json!({}))
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |app, cx| app.attached(address, core, result, cx));
        })
        .detach();
    }

    /// The answer of an attach: builds the terminal view and starts feeding it.
    ///
    /// # Parameters
    /// - `address`: the pane's address.
    /// - `core`: the connection it was attached through.
    /// - `result`: the attach, or why it failed.
    /// - `cx`: the view context.
    fn attached(
        &mut self,
        address: String,
        core: Arc<Core>,
        result: Result<Attached, String>,
        cx: &mut Context<Self>,
    ) {
        self.attaching.remove(&address);
        let Attached {
            channel, stream, ..
        } = match result {
            Ok(attached) => attached,
            Err(why) => {
                self.set_status(format!("attach: {why}"), cx);
                return;
            }
        };
        // The pane went away while the call was running: leave the channel again.
        if !self.model.addresses().contains(&address.as_str()) {
            core.detach(channel);
            return;
        }
        let (cols, rows) = session::START_SIZE;
        let mut vt = Vt::new(cols, rows);
        // The Mac default composes characters with Option; a shell user wants Alt (word jumps), so both Option keys send Alt.
        vt.option_as_alt = OptionAsAlt::Both;
        let io = Rc::new(CoreIo {
            core: core.clone(),
            channel,
        });
        let font = GridFont {
            family: fonts::FAMILY,
            size: self.settings.font_size,
        };
        let theme = self.terminal_theme.clone();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(vt, io, font, PADDING, cx);
            view.set_theme(theme, cx);
            view
        });
        let screen = view.downgrade();
        let key = address.clone();
        let reader = cx.spawn(async move |app, cx| {
            while let Ok(item) = stream.recv().await {
                let problem = match item {
                    Stream::Data(bytes) => {
                        // The view is gone (the pane closed): nothing left to feed.
                        if screen.update(cx, |v, cx| v.feed(&bytes, cx)).is_err() {
                            break;
                        }
                        continue;
                    }
                    Stream::Closed(why) => format!("terminal closed: {why}"),
                    Stream::Lost => "connection to the core lost".to_owned(),
                };
                let _ = app.update(cx, |app, cx| {
                    if let Some(pane) = app.panes.get_mut(&key) {
                        pane.problem = Some(problem);
                    }
                    cx.notify();
                });
                break;
            }
        });
        self.panes.insert(
            address,
            PaneTerminal {
                view,
                _reader: reader,
                core,
                channel,
                problem: None,
            },
        );
        self.focus_pending = true;
        cx.notify();
    }

    /// The view of the chosen pane's terminal, once it is attached.
    fn chosen_view(&self) -> Option<&Entity<TerminalView>> {
        let address = self.model.selection.pane.as_ref()?;
        self.panes.get(address).map(|pane| &pane.view)
    }

    /// Starts a program in a new terminal (a new space with one tab) and chooses it when it shows up.
    ///
    /// # Parameters
    /// - `machine`: the machine's key (empty for the one the core runs on).
    /// - `argv`: the program; empty means the machine's own shell.
    /// - `cx`: the view context.
    fn start_terminal(&mut self, machine: String, argv: Vec<String>, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let on = (!machine.is_empty()).then(|| machine.clone());
        let labels = session::new_space_labels();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    core.run(
                        argv,
                        None,
                        labels,
                        on.as_deref(),
                        Some(session::START_SIZE),
                        json!({}),
                    )
                    .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(address) => {
                    app.pending_select = Some((machine, address));
                    // The world may already show it.
                    app.resolve_pending(cx);
                }
                Err(why) => app.set_status(format!("new space: {why}"), cx),
            });
        })
        .detach();
    }

    /// Starts a shell in a new space on the chosen machine.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn new_space(&mut self, cx: &mut Context<Self>) {
        let machine = self.model.selection.machine.clone().unwrap_or_default();
        let argv = session::shell_argv(self.scratch, !machine.is_empty());
        self.start_terminal(machine, argv, cx);
    }

    /// Ends a pane's program (the core kills the terminal; the world then loses the pane).
    ///
    /// # Parameters
    /// - `address`: the pane's address.
    /// - `cx`: the view context.
    fn close_pane(&mut self, address: String, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                let _ = core.call("terminal.kill", json!({ "terminal": address }));
            })
            .detach();
    }

    /// Makes the core forget a machine (its terminals keep running there) and reads the machines again.
    ///
    /// # Parameters
    /// - `name`: the machine's name.
    /// - `cx`: the view context.
    fn remove_machine(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { remove_machine(&core, &name).map_err(|e| e.to_string()) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match result {
                    Ok(()) => {
                        if let Some(watch) = &app.watch {
                            watch.refresh();
                        }
                    }
                    Err(why) => app.status = format!("remove machine: {why}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What the settings panel shows now.
    fn panel_state(&self) -> PanelState {
        let notice = self.notice.as_ref().map(|n| match n {
            Notice::Broken => t("desktop.settings.broken").to_string(),
            Notice::SaveFailed(why) => tf("desktop.settings.saveFailed", &[why]).to_string(),
        });
        PanelState {
            settings: self.settings.clone(),
            session_in_use: self.session_in_use,
            themes: self
                .catalog
                .entries()
                .iter()
                .map(|e| e.id.clone())
                .collect(),
            problems: self.catalog.problems().to_vec(),
            themes_dir: self.catalog.user_dir().map(|d| d.display().to_string()),
            config_dir: self.config_dir.as_ref().map(|d| d.display().to_string()),
            notice,
            shortcuts: shortcut_caps(),
        }
    }

    /// Opens the settings panel (also closes the "add a machine" panel: only one panel is open at a time).
    ///
    /// # Parameters
    /// - `anchor`: the place the pop window points at, in window coordinates.
    /// - `window`: the window (the panel's drop-downs need it).
    /// - `cx`: the view context.
    fn open_settings(
        &mut self,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_panel.is_some() {
            return;
        }
        self.add = None;
        self.pop_anchor = anchor;
        // The settings page has no input of its own that takes the keyboard, so the pop window does (Esc works then).
        window.focus(&self.pop_focus, cx);
        let (state, palette) = (self.panel_state(), self.palette.clone());
        let panel = cx.new(|cx| SettingsPanel::new(state, palette, window, cx));
        cx.subscribe_in(
            &panel,
            window,
            |this, _, event: &SettingsEvent, window, cx| {
                this.on_settings_event(event, window, cx);
            },
        )
        .detach();
        self.settings_panel = Some(panel);
        cx.notify();
    }

    /// Sends the current state to the open settings panel (after a choice was applied).
    ///
    /// # Parameters
    /// - `window`: the window (the panel's drop-downs need it).
    /// - `cx`: the view context.
    fn refresh_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.settings_panel.clone() else {
            return;
        };
        let (state, palette) = (self.panel_state(), self.palette.clone());
        panel.update(cx, |panel, cx| panel.show(state, palette, window, cx));
    }

    /// Does what the person chose in the settings panel.
    ///
    /// # Parameters
    /// - `event`: the choice.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn on_settings_event(
        &mut self,
        event: &SettingsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SettingsEvent::Theme(name) => self.apply_theme(name, cx),
            SettingsEvent::Language(code) => {
                self.settings.language = code.clone();
                crate::i18n::set_from_setting(code);
                self.save_settings();
            }
            SettingsEvent::FontSize(size) => self.set_font_size(*size, cx),
            SettingsEvent::Session(kind) => {
                self.settings.session = *kind;
                self.save_settings();
            }
            SettingsEvent::ReloadThemes => {
                self.catalog.reload();
                // A changed file of the theme in use shows at once.
                let name = self.settings.theme.clone();
                self.apply_theme(&name, cx);
            }
            SettingsEvent::Restart => self.restart(cx),
        }
        self.refresh_settings(window, cx);
        cx.notify();
    }

    /// Switches to another theme: the window, the toolkit's controls and every open terminal. Saves the choice.
    ///
    /// # Parameters
    /// - `name`: the theme's name; an unknown name changes nothing.
    /// - `cx`: the view context.
    fn apply_theme(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(tokens) = self.catalog.theme(name) else {
            return;
        };
        self.palette = Palette::new(&tokens);
        self.terminal_theme = palette::terminal_theme(&tokens);
        palette::apply_to_toolkit(&tokens, cx);
        for pane in self.panes.values() {
            let theme = self.terminal_theme.clone();
            pane.view.update(cx, |view, cx| view.set_theme(theme, cx));
        }
        if self.settings.theme != name {
            self.settings.theme = name.to_owned();
            self.save_settings();
        }
        cx.notify();
    }

    /// Changes the terminal text size of every open terminal and of the ones opened later. Saves the choice.
    ///
    /// # Parameters
    /// - `size`: points; it is brought into the allowed range.
    /// - `cx`: the view context.
    fn set_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        let size = settings::clamp_font_size(size);
        if (size - self.settings.font_size).abs() < f32::EPSILON {
            return;
        }
        self.settings.font_size = size;
        for pane in self.panes.values() {
            pane.view
                .update(cx, |view, cx| view.set_font_size(size, cx));
        }
        self.save_settings();
        cx.notify();
    }

    /// Writes the settings file; a failure is shown in the settings panel instead of being lost.
    fn save_settings(&mut self) {
        let Some(dir) = &self.config_dir else {
            return;
        };
        match self.settings.save(dir) {
            Ok(()) => {
                if matches!(self.notice, Some(Notice::SaveFailed(_))) {
                    self.notice = None;
                }
            }
            Err(why) => self.notice = Some(Notice::SaveFailed(why.to_string())),
        }
    }

    /// Starts the app again with the same arguments and environment, then quits this one. The new one reads the saved
    /// settings, which is how a changed session takes effect. If it cannot start, this one stays and says why.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn restart(&mut self, cx: &mut Context<Self>) {
        let started = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
        });
        match started {
            // Quitting drops the scratch session of this run (see `main`).
            Ok(_) => cx.quit(),
            Err(why) => self.notice = Some(Notice::SaveFailed(why.to_string())),
        }
    }

    /// Opens the "add a machine" panel.
    ///
    /// # Parameters
    /// - `anchor`: the place the pop window points at, in window coordinates.
    /// - `window`: the window (the panel's inputs need it).
    /// - `cx`: the view context.
    fn open_add(&mut self, anchor: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if self.add.is_some() {
            return;
        }
        self.settings_panel = None;
        self.pop_anchor = anchor;
        let palette = self.palette.clone();
        let panel = cx.new(|cx| AddPanel::new(core, palette, window, cx));
        cx.subscribe(&panel, |this, _, event: &AddEvent, cx| match event {
            AddEvent::Added => {
                this.close_add(cx);
                if let Some(watch) = &this.watch {
                    watch.refresh();
                }
            }
            AddEvent::Cancelled => this.close_add(cx),
            AddEvent::RunInTerminal { argv } => {
                this.close_add(cx);
                // Runs on the machine the core runs on, where `hc` is.
                this.start_terminal(String::new(), argv.clone(), cx);
            }
        })
        .detach();
        self.add = Some(panel);
        cx.notify();
    }

    /// Closes the "add a machine" panel and gives the keyboard back to the terminal.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn close_add(&mut self, cx: &mut Context<Self>) {
        self.add = None;
        self.focus_pending = true;
        cx.notify();
    }

    /// Closes whatever pop window is open (a click outside it, or Esc).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn close_pop(&mut self, cx: &mut Context<Self>) {
        self.add = None;
        self.settings_panel = None;
        self.focus_pending = true;
        cx.notify();
    }

    /// The pop window that holds the open panel, if one is open.
    ///
    /// # Parameters
    /// - `cx`: the view context (the closing handler needs this window's entity).
    ///
    /// # Returns
    /// The element to put over the screen, or `None` when no panel is open.
    fn pop_window(&self, cx: &mut Context<Self>) -> Option<PopWindow> {
        let (content, width) = if let Some(add) = &self.add {
            (add.clone().into_any_element(), 480.0)
        } else if let Some(settings) = &self.settings_panel {
            (settings.clone().into_any_element(), 520.0)
        } else {
            return None;
        };
        let app = cx.entity();
        Some(
            PopWindow::new(
                self.pop_anchor,
                self.palette.clone(),
                self.pop_focus.clone(),
                move |_, cx| app.update(cx, |this, cx| this.close_pop(cx)),
                content,
            )
            .width(width),
        )
    }

    /// A canvas that notes where the element around it is drawn, so a pop window can point at it.
    ///
    /// # Parameters
    /// - `cell`: where to write the bounds (window coordinates).
    fn track_bounds(cell: Rc<Cell<Bounds<Pixels>>>) -> impl IntoElement {
        canvas(move |bounds, _, _| cell.set(bounds), |_, (), _, _| {})
            .absolute()
            .size_full()
    }

    /// The place a pop window points at when it belongs to a button: the middle of the button's lower edge, a little
    /// below it.
    ///
    /// # Parameters
    /// - `bounds`: where the button was last drawn (empty when it is not on screen: its column is folded away).
    /// - `window`: the window (the fallback is under its top bar, in the middle).
    fn below(bounds: &Cell<Bounds<Pixels>>, window: &Window) -> Point<Pixels> {
        let b = bounds.get();
        if b.size.width <= px(0.0) {
            return point(window.viewport_size().width / 2.0, px(BAR_HEIGHT));
        }
        point(b.origin.x + b.size.width / 2.0, b.bottom() + px(2.0))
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

    /// A small square button with a symbol (a plus, a cross). The symbol is a drawing, not language, so it is not a key.
    ///
    /// # Parameters
    /// - `id`: the element's id.
    /// - `glyph`: the symbol.
    /// - `action`: what a click does.
    /// - `cx`: the view context (the click handler).
    fn glyph_button(
        &self,
        id: impl Into<ElementId>,
        glyph: &'static str,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        div()
            .id(id)
            .size(px(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                // The card below a button must not take the click as its own.
                cx.stop_propagation();
                action(this, window, cx);
            }))
            .child(glyph)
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
    fn status_colour(&self, status: AgentStatus) -> Hsla {
        let p = &self.palette;
        match status {
            AgentStatus::Working => p.working,
            AgentStatus::Blocked => p.blocked,
            AgentStatus::Done => p.done,
            AgentStatus::Idle | AgentStatus::Unknown => p.idle,
        }
    }

    /// The machines column.
    ///
    /// # Parameters
    /// - `cx`: the view context (the click handlers).
    fn machines_column(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let cards: Vec<_> = self
            .model
            .world
            .machines
            .iter()
            .enumerate()
            .map(|(index, machine)| self.machine_card(index, machine, cx))
            .collect();
        let add = self
            .glyph_button(
                "add-machine",
                "+",
                |this, window, cx| {
                    let anchor = Self::below(&this.add_bounds, window);
                    this.open_add(anchor, window, cx);
                },
                cx,
            )
            .child(Self::track_bounds(self.add_bounds.clone()));
        // The gear opens the settings panel (also Cmd+, / Ctrl+,).
        let gear = div()
            .id("open-settings")
            .size(px(22.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                let anchor = Self::below(&this.gear_bounds, window);
                this.open_settings(anchor, window, cx);
            }))
            .child(Icon::new(IconName::Settings).size_4())
            .child(Self::track_bounds(self.gear_bounds.clone()));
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
                                .child(self.model.world.machines.len().to_string()),
                        ),
                    Some(h_flex().gap_1().child(gear).child(add).into_any_element()),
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
    /// - `index`: the card's place in the column (for the element id).
    /// - `machine`: the machine.
    /// - `cx`: the view context (the click handlers).
    fn machine_card(
        &self,
        index: usize,
        machine: &MachineWorld,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let key = machine_key(machine).to_owned();
        let chosen = self.model.selection.machine.as_deref() == Some(key.as_str());
        // The machine the core runs on has no connection line: it is always here.
        let (state_text, state_colour) = match machine.info.as_ref().map(|i| &i.connection) {
            None | Some(Connection::Connected) => (t("machines.state.online"), p.accent),
            Some(Connection::Connecting) => (t("machines.state.connecting"), p.working),
            Some(Connection::NeedsLogin) => (t("desktop.machines.state.needsLogin"), p.blocked),
            Some(Connection::Unreachable | Connection::Other(_)) => {
                (t("machines.state.offline"), p.idle)
            }
        };
        // How to reach it and why it cannot be reached: words of the core, shown as they are.
        let target = machine
            .info
            .as_ref()
            .map(|i| i.target.clone())
            .filter(|s| !s.is_empty());
        let why = machine
            .info
            .as_ref()
            .filter(|i| !matches!(i.connection, Connection::Connected))
            .map(|i| i.why.clone())
            .filter(|s| !s.is_empty());
        let counts = tf(
            "machines.counts %lld %lld",
            &[&machine.spaces.len(), &machine.pane_count()],
        );
        let attention = crate::model::attention_count(machine);
        let removable = chosen.then(|| machine.name.clone()).flatten();
        let select_key = key.clone();
        v_flex()
            .id(("machine", index))
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(if chosen { p.accent } else { p.border })
            .bg(if chosen { p.selected } else { p.raised })
            .hover(|s| s.bg(p.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.model.select_machine(&select_key);
                this.model.select_first_pane();
                this.focus_pending = true;
                this.ensure_attached(cx);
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
                            .child(machine.display.clone()),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .truncate()
                    .child(state_text),
            )
            .children(
                target.map(|target| div().text_xs().text_color(p.muted).truncate().child(target)),
            )
            .children(why.map(|why| div().text_xs().text_color(p.blocked).child(why)))
            .child(div().text_xs().text_color(p.muted).truncate().child(counts))
            .children((attention > 0).then(|| {
                div()
                    .text_xs()
                    .text_color(p.blocked)
                    .child(tf("machines.attention %lld", &[&attention]))
            }))
            .children(removable.map(|name| {
                div()
                    .id(("remove-machine", index))
                    .text_xs()
                    .text_color(p.muted)
                    .underline()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.remove_machine(name.clone(), cx);
                    }))
                    .child(t("machines.forget"))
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
                    .enumerate()
                    .map(|(index, space)| self.space_card(index, space, cx))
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
        // A space can only be made on a machine that can be reached.
        let can_make = machine.is_some_and(MachineWorld::connected);
        let new_space = can_make.then(|| {
            self.glyph_button("new-space", "+", |this, _, cx| this.new_space(cx), cx)
                .into_any_element()
        });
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
                    new_space,
                ),
            )
            .child(body)
            .into_any_element()
    }

    /// One space's card: its name and one row for each pane.
    ///
    /// # Parameters
    /// - `index`: the card's place in the column (for the element id).
    /// - `space`: the space.
    /// - `cx`: the view context (the click handlers).
    fn space_card(&self, index: usize, space: &Space, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        let chosen = self.model.selection.space.as_deref() == Some(space.id.as_str());
        let id = space.id.clone();
        let rows: Vec<_> = space.panes().map(|pane| self.pane_row(pane, cx)).collect();
        v_flex()
            .id(("space", index))
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(if chosen { p.accent } else { p.border })
            .bg(p.popover)
            .child(
                div()
                    .id(("space-name", index))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.model.select_space(&id);
                        cx.notify();
                    }))
                    .child(space.label.clone()),
            )
            .children(rows)
            .children(space.pane_count().eq(&0).then(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("workspaces.noPanes"))
            }))
    }

    /// One pane's row inside a space card: a status dot, the program's name and a cross that closes it.
    ///
    /// # Parameters
    /// - `pane`: the pane.
    /// - `cx`: the view context (the click handlers).
    fn pane_row(&self, pane: &Pane, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = &self.palette;
        let chosen = self.model.selection.pane.as_deref() == Some(pane.address.as_str());
        let address = pane.address.clone();
        let close_address = pane.address.clone();
        // The title the program printed says more than its name; a program that printed none shows its kind.
        let label: String = if pane.title.is_empty() {
            pane.agent.to_owned()
        } else {
            pane.title.clone()
        };
        h_flex()
            .id(SharedString::from(format!("pane-{}", pane.address)))
            .gap_2()
            .items_center()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(if chosen { p.selected } else { p.popover })
            .hover(|s| s.bg(p.hover))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.model.select_pane(&address);
                // A hidden terminal lost the keyboard focus when it left the window; give it back.
                this.focus_pending = true;
                this.ensure_attached(cx);
                cx.notify();
            }))
            .child(Self::dot(self.status_colour(pane.status)))
            .child(div().flex_1().truncate().child(label))
            .children(chosen.then(|| {
                self.glyph_button(
                    SharedString::from(format!("close-{}", pane.address)),
                    "\u{d7}",
                    move |this, _, cx| this.close_pane(close_address.clone(), cx),
                    cx,
                )
            }))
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
            (Some(m), Some(s), Some(pn)) => {
                format!("{} / {} \u{b7} {}", m.display, s.label, pn.agent)
            }
            (Some(m), _, _) => m.display.clone(),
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
        let attached = pane.and_then(|pane| self.panes.get(&pane.address));
        let content: AnyElement = match (pane, attached) {
            (Some(_), Some(terminal)) => div()
                .size_full()
                .child(terminal.view.clone())
                .into_any_element(),
            (Some(_), None) => self.blank(t("common.loading")),
            (None, _) if self.model.selection.machine.is_none() => {
                self.blank(t("blank.terminal.machine"))
            }
            (None, _) => self.blank(t("blank.terminal.pane")),
        };
        // A problem of this terminal, or else of the whole connection.
        let problem = attached
            .and_then(|terminal| terminal.problem.clone())
            .or_else(|| (!self.status.is_empty()).then(|| self.status.clone()));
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
                    // A problem, in the corner, over the screen.
                    .children(problem.map(|problem| {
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
        // Give the chosen terminal the keyboard once it exists; while the add panel is open its inputs keep it.
        if self.focus_pending
            && self.add.is_none()
            && self.settings_panel.is_none()
            && let Some(view) = self.chosen_view()
        {
            let focus = view.read(cx).focus_handle().clone();
            window.focus(&focus, cx);
            self.focus_pending = false;
        }
        let columns = layout::columns(f32::from(window.viewport_size().width));
        // A folded machines column draws no buttons: forget where they were so a pop window does not point at the air.
        if columns.machines.is_none() {
            self.gear_bounds.set(Bounds::default());
            self.add_bounds.set(Bounds::default());
        }
        let p = self.palette.clone();
        div()
            .size_full()
            .relative()
            .key_context("DogrApp")
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| {
                let anchor = Self::below(&this.gear_bounds, window);
                this.open_settings(anchor, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FontLarger, window, cx| {
                this.set_font_size(this.settings.font_size + 1.0, cx);
                this.refresh_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FontSmaller, window, cx| {
                this.set_font_size(this.settings.font_size - 1.0, cx);
                this.refresh_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FontReset, window, cx| {
                this.set_font_size(settings::DEFAULT_FONT_SIZE, cx);
                this.refresh_settings(window, cx);
            }))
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
            .children(self.pop_window(cx))
    }
}
