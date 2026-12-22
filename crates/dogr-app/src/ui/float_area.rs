//! Floating terminals (docs/design.md, "Floating terminals").
//!
//! A floating terminal is a terminal drawn as a window over the whole terminal area of ONE tab, with a veil over the panes
//! below. There is at most one on the screen at a time (the person's decision of 2026-12-01). Quick terminals that are
//! hidden do not count and there may be any number of them, each in [`DogrApp::hidden`]: a pane can be lifted while
//! some are hidden, and a click on a quick button puts its window in the place of the one on the screen, which is
//! hidden in turn (2026-12-02). It comes in two kinds:
//!
//! - **Lifted**: an ordinary pane that the person lifted out of its place with the float button on the pane's line.
//!   The place stays empty while it floats; the floating pane's line has "Put back" and "Close" buttons (seen while the
//!   pointer is on the line, and in the menu of a right click on the pane).
//! - **Quick**: a new terminal that a quick-command button started: a shell, with the command typed into it. It is in no
//!   space and no tab (the core labels it [`FLOAT_LABEL`], which keeps every list from showing it). It stays when the
//!   program ends, so an error can be read; the buttons on its line are "Add to right", "Add to left" (it
//!   becomes a pane next to the pane that was chosen), "Hide" and "Close" (also in the right-click menu).
//!
//! A float belongs to the tab it was made over: the window is only drawn while that tab is shown, and comes back with it.
//! This file is a child module of `ui` so that it reaches the private fields of [`DogrApp`]; the pane line and its buttons
//! are in `terminal_area.rs`, the editor of the quick commands is [`crate::quick_panel`].
// TEST:world::tests[a_floating_terminal_is_kept_out_of_the_spaces]; quick::tests; drawing and clicking are checked in a
// window (docs/design.md, "Floating terminals")
use super::*;
use crate::quick::{self, QuickCommand};
use crate::quick_panel::{QuickEvent, QuickPanel};
use crate::store::SplitDir;
use crate::tools::{self, Verdict};
use dogr_hc::exec;
use dogr_hc::feed::FLOAT_LABEL;
use dogr_hc::git;
use dogr_hc::programs;
use std::time::{Duration, Instant};

/// The space in pixels (at 100 %) between the edge of the terminal area and the floating window.
const FLOAT_MARGIN: f32 = 12.0;
/// How much of the page colour is laid over the panes below a floating window (0 = none, 1 = hides them).
const FLOAT_VEIL: f32 = 0.6;
/// How long a floating terminal may stay out of the core's list after it was asked for before it is forgotten (a start
/// that failed without an answer, or a terminal that ended at once).
const FLOAT_LIFE: Duration = Duration::from_secs(15);
/// The wait after a quick command's screen is attached and before the command is typed: the shell is then ready for it.
const TYPE_DELAY: Duration = Duration::from_millis(350);
/// How long the typing waits for the screen to be attached before it gives up.
const TYPE_PATIENCE: Duration = Duration::from_secs(6);
/// The width in pixels (at 100 %) of the dialog that edits the quick commands.
pub(super) const QUICK_WIDTH: f32 = 520.0;
/// The side in pixels (at 100 %) of the program's small picture on a quick button.
const QUICK_ICON: f32 = 14.0;
/// The widest a quick button's name may be, in pixels at 100 %, before it is cut.
const QUICK_NAME_MAX: f32 = 120.0;

/// What a quick button's click does with a program it knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickRun {
    /// Ask the machine whether the program is there; run the command when it is (or when the question has no answer).
    Check,
    /// Install the program in the floating terminal, then run the command.
    Install,
}

/// Which kind of floating terminal this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FloatKind {
    /// An ordinary pane lifted out of its place.
    Lifted,
    /// A terminal that a quick command started; in no tab.
    Quick,
}

/// The floating terminal, when there is one.
pub(super) struct Float {
    /// The machine's key.
    pub(super) machine: String,
    /// The key of the tab it floats over (see [`store::splits_key`]).
    pub(super) tab: String,
    /// The terminal's address; empty while the core starts a quick terminal.
    pub(super) address: String,
    /// Which kind it is.
    pub(super) kind: FloatKind,
    /// Whether the core's list has shown a quick terminal at least once (one that is gone after that has ended).
    pub(super) seen: bool,
    /// When it was asked for.
    pub(super) since: Instant,
    /// A quick terminal that is being made a pane (its labels are being written): it stays drawn until the world lists
    /// it in the tab.
    pub(super) adopting: bool,
    /// The quick command that made it (a lifted pane has none); while the window is on the screen its button is bold,
    /// while it is hidden its button is underlined, and a click on that button hides or shows the window.
    pub(super) entry: Option<QuickCommand>,
}

/// Whether a floating window has ended, and what the world says about a quick terminal on the way (it marks one the core
/// has listed as seen).
///
/// A lifted pane stays only while the world lists it; a quick terminal that the core listed once and no longer lists has
/// ended (its shell was closed); one that was never listed within [`FLOAT_LIFE`] is forgotten too; one that is being
/// added to the pane area is over once the world lists it as a pane.
///
/// # Parameters
/// - `model`: the world as the app knows it.
/// - `float`: the window to look at (its `seen` flag may change).
///
/// # Returns
/// `true` when the window is over and must be forgotten.
// TEST:world::tests[a_floating_terminal_is_kept_out_of_the_spaces]
fn float_gone(model: &crate::model::Model, float: &mut Float) -> bool {
    let address = float.address.clone();
    let as_pane = model.pane_keys().contains(&address);
    match float.kind {
        // A lifted pane stays only while the world lists it.
        FloatKind::Lifted => !as_pane,
        // The core has not answered the start yet.
        FloatKind::Quick if address.is_empty() => float.since.elapsed() > FLOAT_LIFE,
        FloatKind::Quick => {
            if as_pane && float.adopting {
                // It is a pane now: the window ends and the pane takes its place in the tab.
                true
            } else if model.world.float(&address).is_some() {
                float.seen = true;
                false
            } else {
                // Listed once and gone (its shell ended), or never listed at all.
                float.seen || float.since.elapsed() > FLOAT_LIFE
            }
        }
    }
}

/// What a click on a quick button leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickClick {
    /// The button's own window is hidden (at this place of [`DogrApp::hidden`]): it takes the place of the one on the
    /// screen.
    Show(usize),
    /// The button's own window is the one on the screen: it is hidden.
    Hide,
    /// The command is not running: start it in a new window, which takes the place of the one on the screen.
    Start,
    /// A window is starting or being added to the pane area and cannot be replaced yet: nothing happens.
    Wait,
}

/// The rule of [`DogrApp::quick_clicked`] without the app.
///
/// # Parameters
/// - `float`: the window that is on the screen (or lifted, or starting), if any.
/// - `hidden`: the hidden quick windows.
/// - `entry`: the quick command whose button was clicked.
///
/// # Returns
/// What the click does. A lifted pane in the way does not stop it: it goes back to its place.
// TEST:float_area::tests[a_click_shows_hides_or_starts, a_window_that_cannot_be_replaced_makes_a_click_wait]
fn quick_click(
    float: Option<&Float>,
    hidden: &[Float],
    entry: Option<&QuickCommand>,
) -> QuickClick {
    if float.is_some_and(Float::in_the_way) {
        return QuickClick::Wait;
    }
    if let Some(at) = hidden
        .iter()
        .position(|f| entry.is_some() && f.entry.as_ref() == entry)
    {
        return QuickClick::Show(at);
    }
    if float
        .is_some_and(|f| f.kind == FloatKind::Quick && entry.is_some() && f.entry.as_ref() == entry)
    {
        return QuickClick::Hide;
    }
    QuickClick::Start
}

/// How a quick button shows the state of the window it made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuickMark {
    /// No window of this button exists: the plain button.
    Idle,
    /// The window is on the screen (a quick terminal drawn over the pane area): the name is bold and dark.
    Shown,
    /// The window is hidden: the name is underlined and dark.
    Hidden,
}

/// What a quick button's name looks like, without the app.
///
/// # Parameters
/// - `float`: the window that is drawn on the screen now (a lifted pane or another button's window counts for nothing).
/// - `hidden`: the hidden quick windows.
/// - `entry`: the quick command of the button.
///
/// # Returns
/// [`QuickMark::Hidden`] when a hidden window was made by this command, [`QuickMark::Shown`] when the window on the
/// screen is a quick terminal made by it, else [`QuickMark::Idle`]. A lifted pane marks no button.
// TEST:float_area::tests[a_button_marks_its_window_hidden_or_shown]
fn quick_mark(float: Option<&Float>, hidden: &[Float], entry: &QuickCommand) -> QuickMark {
    if hidden.iter().any(|f| f.entry.as_ref() == Some(entry)) {
        return QuickMark::Hidden;
    }
    if float.is_some_and(|f| f.kind == FloatKind::Quick && f.entry.as_ref() == Some(entry)) {
        return QuickMark::Shown;
    }
    QuickMark::Idle
}

impl Float {
    /// Whether this window cannot be replaced right now: a quick terminal that the core has not answered yet (it has no
    /// address) or that is being made a pane.
    fn in_the_way(&self) -> bool {
        self.kind == FloatKind::Quick && (self.address.is_empty() || self.adopting)
    }
}

impl DogrApp {
    /// The floating window that is drawn now: the one made over the tab that is shown (a hidden window is in
    /// [`DogrApp::hidden`], not here).
    ///
    /// # Returns
    /// The float, or `None` when there is none or it belongs to another tab.
    pub(super) fn float_here(&self) -> Option<&Float> {
        let shown = self.shown()?;
        self.float
            .as_ref()
            .filter(|f| f.machine == shown.machine && f.tab == shown.key)
    }

    /// Hides the floating window (the Hide button of its line): the terminal goes on running in the background and
    /// stays attached, so what it prints is not lost; its quick button shows the window again.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:checked in a window (docs/design.md, "Hiding a floating window")
    pub(super) fn minimize_float(&mut self, cx: &mut Context<Self>) {
        let Some(float) = self
            .float
            .take_if(|f| f.kind == FloatKind::Quick && !f.address.is_empty())
        else {
            return;
        };
        self.hidden.push(float);
        // The keyboard goes back to the pane that was chosen.
        self.focus_pending = true;
        cx.notify();
    }

    /// Makes room for another window: a lifted pane goes back to its place and a quick terminal is hidden (it goes on
    /// running). Nothing changes while the window cannot be replaced (see [`Float::in_the_way`]).
    ///
    /// # Returns
    /// `true` when no window is on the screen any more.
    fn make_room(&mut self) -> bool {
        if self.float.as_ref().is_some_and(Float::in_the_way) {
            return false;
        }
        match self.float.take() {
            Some(float) if float.kind == FloatKind::Quick => self.hidden.push(float),
            // A lifted pane is only dropped from here: it is in its place again.
            Some(_) | None => {}
        }
        true
    }

    /// Shows a tab: chooses its first pane, unless that tab is the one that is shown already.
    ///
    /// # Parameters
    /// - `machine`: the key of the tab's machine.
    /// - `tab`: the tab's key (see [`store::splits_key`]).
    ///
    /// # Returns
    /// `true` when the tab is shown now; `false` when it has no pane (it is gone), so nothing was chosen.
    fn show_tab(&mut self, machine: &str, tab: &str) -> bool {
        let here = self
            .shown()
            .is_some_and(|s| s.machine == machine && s.key == tab);
        if here {
            return true;
        }
        let Some(first) = self.panes_of(machine, tab).into_iter().next() else {
            return false;
        };
        self.model.select_pane(&first);
        true
    }

    /// Shows a hidden window: it takes the place of the window that is on the screen (which is hidden in turn, or put back
    /// when it is a lifted pane). When the window was made over another tab, that tab is shown first (its first pane is
    /// chosen), because a window only ever floats over its own tab.
    ///
    /// # Parameters
    /// - `at`: the window's place in [`DogrApp::hidden`].
    /// - `cx`: the view context.
    fn show_hidden(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some((machine, tab)) = self
            .hidden
            .get(at)
            .map(|f| (f.machine.clone(), f.tab.clone()))
        else {
            return;
        };
        if self.float.as_ref().is_some_and(Float::in_the_way) {
            return;
        }
        // A tab that is gone has no first pane: the window stays hidden (the next world clears it, see `settle_float`).
        if !self.show_tab(&machine, &tab) {
            return;
        }
        if self.make_room() {
            self.float = Some(self.hidden.remove(at));
            self.close_preview_now();
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// What a click on a quick button does (see [`quick_click`]): shows the hidden window that this very button made, hides
    /// the window of this button when it is the one on the screen, or starts the command; a window that is on the screen
    /// is replaced.
    ///
    /// # Parameters
    /// - `index`: which quick command (its place in the settings list).
    /// - `cx`: the view context.
    // TEST:float_area::tests[a_click_shows_hides_or_starts, a_window_that_cannot_be_replaced_makes_a_click_wait]
    pub(super) fn quick_clicked(&mut self, index: usize, cx: &mut Context<Self>) {
        match quick_click(
            self.float.as_ref(),
            &self.hidden,
            self.settings.quick.get(index),
        ) {
            QuickClick::Show(at) => self.show_hidden(at, cx),
            QuickClick::Hide => self.minimize_float(cx),
            QuickClick::Start => self.start_quick(index, cx),
            QuickClick::Wait => {}
        }
    }

    /// Whether the window on the screen was made by this quick button (also when it is of another tab than the shown
    /// one, so it is not drawn: the button still hides it).
    ///
    /// # Parameters
    /// - `index`: which quick command (its place in the settings list).
    fn owns_shown_float(&self, index: usize) -> bool {
        self.settings.quick.get(index).is_some_and(|entry| {
            self.float
                .as_ref()
                .is_some_and(|f| f.kind == FloatKind::Quick && f.entry.as_ref() == Some(entry))
        })
    }

    /// Whether this terminal is the floating one (whatever tab is shown). Its screen is kept attached.
    ///
    /// # Parameters
    /// - `address`: the terminal's address.
    pub(super) fn is_float_address(&self, address: &str) -> bool {
        self.float
            .iter()
            .chain(self.hidden.iter())
            .any(|f| !f.address.is_empty() && f.address == address)
    }

    /// Whether this pane is the one that was lifted: its place in the tab stays empty meanwhile.
    ///
    /// # Parameters
    /// - `address`: the pane's address.
    pub(super) fn is_lifted(&self, address: &str) -> bool {
        self.float
            .as_ref()
            .is_some_and(|f| f.kind == FloatKind::Lifted && f.address == address)
    }

    /// Which kind of floating terminal this address is, if it is the floating one.
    ///
    /// # Parameters
    /// - `address`: the terminal's address.
    pub(super) fn float_kind_of(&self, address: &str) -> Option<FloatKind> {
        self.float
            .as_ref()
            .filter(|f| !f.address.is_empty() && f.address == address)
            .map(|f| f.kind)
    }

    /// Lifts a pane out of its place: it floats over the whole terminal area (called from the pane's "Float" row).
    ///
    /// # Parameters
    /// - `address`: the pane (it must be in the tab that is shown).
    /// - `cx`: the view context.
    pub(super) fn lift_pane(&mut self, address: &str, cx: &mut Context<Self>) {
        if !self.can_lift() {
            return;
        }
        let Some(shown) = self.shown() else {
            return;
        };
        if !shown.panes.iter().any(|a| a == address) {
            return;
        }
        // The lifted pane is the chosen one, so the keyboard and the "chosen" look stay with it.
        self.model.select_pane(address);
        // Hidden quick terminals stay as they are (alive, attached, in `hidden`); only a window on the screen stops a lift.
        self.float = Some(Float {
            machine: shown.machine,
            tab: shown.key,
            address: address.to_owned(),
            kind: FloatKind::Lifted,
            seen: true,
            since: Instant::now(),
            adopting: false,
            entry: None,
        });
        self.swapping = None;
        self.close_preview_now();
        self.focus_pending = true;
        cx.notify();
    }

    /// Puts a lifted pane back in its place (the close mark of its line). A quick terminal is not put back by this: it has
    /// no place; its menu closes it or adds it to the pane area.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn put_back(&mut self, cx: &mut Context<Self>) {
        if self
            .float
            .as_ref()
            .is_some_and(|f| f.kind == FloatKind::Lifted)
        {
            self.float = None;
            self.close_preview_now();
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Whether a pane may be lifted now: no window is on the screen, lifted or starting (hidden quick terminals do not
    /// count).
    ///
    /// # Returns
    /// `true` when [`Self::lift_pane`] would lift.
    // TEST:terminal_area::tests[a_window_in_the_way_dims_only_float]
    pub(super) fn can_lift(&self) -> bool {
        self.float.is_none()
    }

    /// Starts a quick command from its button: a new shell in a floating window over the shown tab, with the command typed
    /// into it. A command that runs a known program (lazygit, yazi) is first checked on the machine; when the program is
    /// missing, the person is asked whether to install it ([`DogrApp::tool_missing`]).
    ///
    /// # Parameters
    /// - `index`: which quick command (its place in the settings list).
    /// - `cx`: the view context.
    pub(super) fn start_quick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.run_quick(index, QuickRun::Check, cx);
    }

    /// Starts a quick command by installing its program first, in the floating terminal, where the person can follow the
    /// installation and type a password if the package manager asks for one; the command runs after a good installation.
    ///
    /// # Parameters
    /// - `index`: which quick command (its place in the settings list).
    /// - `cx`: the view context.
    pub(super) fn install_quick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.run_quick(index, QuickRun::Install, cx);
    }

    /// Opens the floating window, starts the shell and, once its screen is attached, types the line into it.
    ///
    /// The shell starts in the chosen pane's folder when git can be asked about it (the same rule as a split); what the
    /// line prints, an error too, stays on the screen.
    ///
    /// # Parameters
    /// - `index`: which quick command (its place in the settings list).
    /// - `mode`: whether to check the program first, or to install it.
    /// - `cx`: the view context.
    // TEST:tools::tests (the check and the install line)
    fn run_quick(&mut self, index: usize, mode: QuickRun, cx: &mut Context<Self>) {
        let Some(entry) = self.settings.quick.get(index).cloned() else {
            return;
        };
        let (Some(shown), Some(machine)) = (self.shown(), self.model.selected_machine()) else {
            return;
        };
        if !machine.connected() {
            return;
        }
        let cwd = self
            .model
            .selected_pane()
            .map(|p| p.facts().cwd.to_owned())
            .filter(|c| git::askable(c));
        let machine_key = shown.machine.clone();
        // The machine the terminal starts on (a machine that vanished meanwhile starts nothing).
        let Some(target) = launch_target(&self.model.world, &machine_key) else {
            return;
        };
        // The machine's own connection starts it (a connection that is not open starts nothing).
        let Some(handle) = self.handles.of_machine(&target) else {
            return;
        };
        // The pane's folder is only a convenience: a backend that has no folders starts its shell where it starts it.
        let cwd = cwd.filter(|_| handle.start_support().folder);
        let remote = launch_is_remote(&self.model.world, &machine_key);
        // `dgrs` is found in terminals of this computer only (the first call makes the folder, a few file calls).
        let path = (!remote)
            .then(dgrs_tool::path_for_local_terminals)
            .flatten();
        let argv = session::shell_argv(self.scratch, remote);
        // Only the local core has a known OS; an SSH target need not run the same OS as the UI.
        let local_windows = cfg!(windows) && !remote;
        // The label's value is this app's process number: a terminal left behind by an app that is gone is told by it.
        let labels = vec![(FLOAT_LABEL.to_owned(), std::process::id().to_string())];
        // What is typed, and what is asked of the machine first: a known program is checked unless it is being installed.
        let (line, probe) = match (mode, tools::tool_of(&entry)) {
            (QuickRun::Install, Some(tool)) if !local_windows => {
                (quick::typed(&tool.install_line(&entry.command)), None)
            }
            (QuickRun::Check, Some(tool)) => (
                quick::typed(&entry.command),
                Some(tool.probe_argv(local_windows)),
            ),
            _ => (quick::typed(&entry.command), None),
        };
        // A window on the screen gives way (a quick terminal is hidden, a lifted pane goes back); one that is still starting
        // cannot, and then nothing is started.
        if !self.make_room() {
            return;
        }
        // The window shows at once (empty, "loading") so that a second click cannot start a second one.
        self.float = Some(Float {
            machine: machine_key.clone(),
            tab: shown.key,
            address: String::new(),
            kind: FloatKind::Quick,
            seen: false,
            since: Instant::now(),
            adopting: false,
            entry: Some(entry.clone()),
        });
        self.swapping = None;
        self.close_preview_now();
        cx.spawn(async move |this, cx| {
            if let Some(probe) = probe {
                // The probe asks the same connection that starts the terminal; a backend with no `exec` gives no verdict.
                let (asked, probe_target) = (handle.clone(), target.clone());
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        let result = exec::exec(
                            asked.as_ref(),
                            &probe_target,
                            &probe,
                            None,
                            tools::PROBE_TIMEOUT,
                        );
                        // A call that failed, ran out of time or was ended by a signal gives no verdict.
                        tools::verdict(result.ok().filter(|r| !r.timed_out).and_then(|r| r.code))
                    })
                    .await;
                if found == Verdict::Missing {
                    let _ = this.update(cx, |app, cx| app.tool_missing(index, cx));
                    return;
                }
                // The wait for the check is over: the clock for the core's start begins now.
                let _ = this.update(cx, |app, _| {
                    if let Some(float) = app.float.as_mut() {
                        float.since = Instant::now();
                    }
                });
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    let options = session::start_options(
                        handle.start_support(),
                        target.clone(),
                        argv,
                        cwd,
                        labels,
                        path,
                    );
                    handle
                        .run(&options, CallOptions::default())
                        .map_err(|e| format!("{e:#}"))
                        .and_then(|terminal| {
                            backend::pane_of(&terminal, &target)
                                .map(|pane| identity::pane_key(&pane))
                                .ok_or_else(|| {
                                    "the backend started a terminal this window cannot show"
                                        .to_owned()
                                })
                        })
                })
                .await;
            let _ = this.update(cx, |app, cx| app.quick_started(result, line, cx));
        })
        .detach();
        cx.notify();
    }

    /// The check found that a quick command's program is not on the machine: the window that waited is closed and the
    /// person is asked whether to install it.
    ///
    /// # Parameters
    /// - `index`: which quick command.
    /// - `cx`: the view context.
    fn tool_missing(&mut self, index: usize, cx: &mut Context<Self>) {
        let machine = self.float.as_ref().map(|f| f.machine.clone());
        // Only the placeholder window is taken away; nothing else can have replaced it in the meantime.
        if self
            .float
            .as_ref()
            .is_some_and(|f| f.kind == FloatKind::Quick && f.address.is_empty())
        {
            self.float = None;
        }
        if let Some(machine) = machine {
            self.add = None;
            self.settings_panel = None;
            self.quick_panel = None;
            self.rename_input = None;
            self.new_form = None;
            self.group_form = None;
            self.info_pop = Some(InfoPop::QuickInstall { index, machine });
            // The question takes the keyboard at the next frame (this runs without a window at hand).
            self.pop_focus_pending = true;
        }
        cx.notify();
    }

    /// The page that asks whether to install a missing program.
    ///
    /// # Parameters
    /// - `pop`: the open window; only [`InfoPop::QuickInstall`] is drawn.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The page; empty when the command or the machine is gone (the window closes at the next frame).
    pub(super) fn quick_install_pop(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let InfoPop::QuickInstall { index, machine } = pop else {
            return div().into_any_element();
        };
        let index = *index;
        let (Some(tool), Some(machine)) = (
            self.settings.quick.get(index).and_then(tools::tool_of),
            self.model.machine(machine),
        ) else {
            return div().into_any_element();
        };
        let where_ = self.machine_title(machine);
        // On Windows, show a command for Windows Terminal rather than running a package manager from Dogr.
        // (The host of a dogr-backend core runs on this computer, so Windows applies to it as well.)
        let windows = cfg!(windows) && machine.is_on_this_computer();
        let manual = windows.then_some(tool.windows_install).flatten();
        let body = if windows {
            "desktop.quick.install.windows"
        } else {
            "desktop.quick.install.body"
        };
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tf("desktop.quick.install.title", &[&tool.program])),
            )
            .child(
                div()
                    .text_color(p.muted)
                    .child(tf(body, &[&tool.program, &where_])),
            )
            .children(manual.map(|(_, command)| div().text_sm().child(SharedString::from(command))))
            // The page that tells how to install by hand, as text (the app opens no web pages itself).
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(SharedString::from(manual.map_or(tool.url, |(url, _)| url))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("quick-install-cancel")
                            .label(t("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_pop(cx))),
                    )
                    .children(manual.map(|(_, command)| {
                        Button::new("quick-install-copy")
                            .primary()
                            .label(t("common.copy"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()))
                            })
                    }))
                    .children((!windows).then(|| {
                        Button::new("quick-install-go")
                            .primary()
                            .label(t("desktop.quick.install.button"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_pop(cx);
                                this.install_quick(index, cx);
                            }))
                    })),
            )
            .into_any_element()
    }

    /// The core answered the start of a quick terminal.
    ///
    /// # Parameters
    /// - `result`: its pane key, or the core's words.
    /// - `line`: what to type into the shell (the command, or the installation and then the command).
    /// - `cx`: the view context.
    fn quick_started(
        &mut self,
        result: Result<String, String>,
        line: Vec<u8>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(address) => {
                // The float was closed in the meantime (nothing can do that yet, but a late answer must not leak a terminal).
                let waiting = self
                    .float
                    .as_ref()
                    .is_some_and(|f| f.kind == FloatKind::Quick && f.address.is_empty());
                if !waiting {
                    self.close_pane(address, cx);
                    return;
                }
                if let Some(float) = self.float.as_mut() {
                    float.address = address.clone();
                }
                self.made_here(&address, cx);
                self.ensure_attached(cx);
                self.type_when_ready(address, line, cx);
            }
            Err(why) => {
                self.float = None;
                self.set_status(format!("float: {why}"), cx);
            }
        }
        cx.notify();
    }

    /// Types a line into a quick terminal once its screen is attached (and the shell has had a moment to start).
    ///
    /// # Parameters
    /// - `address`: the quick terminal.
    /// - `line`: the bytes to type, as made by [`quick::typed`].
    /// - `cx`: the view context.
    // TEST:quick::tests[a_command_is_typed_on_one_line_and_run]
    fn type_when_ready(&mut self, address: String, line: Vec<u8>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let step = Duration::from_millis(100);
            let mut waited = Duration::ZERO;
            // The attach runs on the core's connection; the typing waits for the screen it makes.
            while waited < TYPE_PATIENCE {
                cx.background_executor().timer(step).await;
                waited += step;
                let ready = this
                    .update(cx, |app, _| app.panes.contains_key(&address))
                    .unwrap_or(false);
                if ready {
                    break;
                }
            }
            cx.background_executor().timer(TYPE_DELAY).await;
            let _ = this.update(cx, |app, _| {
                if let Some(pane) = app.panes.get(&address) {
                    // An attachment that ended refuses input; its pane already shows why, so the refusal is dropped.
                    let _ = pane.handle.send(dogr_shell::Input::Bytes(line));
                }
            });
        })
        .detach();
    }

    /// Closes the floating terminal: a quick one is ended (its program too), a lifted pane goes back.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn close_float(&mut self, cx: &mut Context<Self>) {
        let Some(float) = self.float.take() else {
            return;
        };
        if float.kind == FloatKind::Quick && !float.address.is_empty() {
            self.panes.remove(&float.address);
            self.close_pane(float.address, cx);
        }
        self.close_preview_now();
        self.focus_pending = true;
        cx.notify();
    }

    /// Makes the quick terminal a pane: it gets the labels of the tab it floats over (and loses the float label), and the
    /// tab's layout puts it next to the pane that is chosen, on its right or on its left.
    ///
    /// # Parameters
    /// - `left`: `true` puts the new pane at the left of the chosen pane, `false` at its right.
    /// - `cx`: the view context.
    // TEST:split::tests[a_new_pane_can_go_before_the_target, a_new_pane_before_a_leaf_inside_a_tree_keeps_the_rest]
    pub(super) fn add_float_to_tab(&mut self, left: bool, cx: &mut Context<Self>) {
        let (Some(shown), Some(space), Some(tab), Some(focus)) = (
            self.shown(),
            self.model.selected_space().map(|s| s.space_id().to_owned()),
            self.model.selected_tab().map(|t| t.tab_id().to_owned()),
            self.model.selected_pane().map(PaneView::key),
        ) else {
            return;
        };
        let Some(float) = self.float.as_mut() else {
            return;
        };
        if float.kind != FloatKind::Quick
            || float.address.is_empty()
            || float.adopting
            || float.machine != shown.machine
            || float.tab != shown.key
        {
            return;
        }
        float.adopting = true;
        let address = float.address.clone();
        let Some(pane) = identity::parse_pane_key(&address) else {
            float.adopting = false;
            return;
        };
        // The labels are set through the connection of the pane's own machine: the window's core, or a dogr-backend's.
        let Some((handle, terminal)) = self.handles.terminal(&self.model.world, &pane) else {
            if let Some(float) = self.float.as_mut() {
                float.adopting = false;
            }
            return;
        };
        // An empty value removes a label: the float label goes, the space and the tab come.
        let mut labels = session::labels_in(&space, &tab);
        labels.push((FLOAT_LABEL.to_owned(), String::new()));
        let (machine, key) = (shown.machine, shown.key);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    handle
                        .label(&terminal, &labels, CallOptions::default())
                        .map_err(|e| format!("{e:#}"))
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(()) => {
                    app.pending_splits.push(PendingSplit {
                        machine: machine.clone(),
                        tab: key,
                        focus,
                        new: address.clone(),
                        dir: SplitDir::Right,
                        before: left,
                        since: Instant::now(),
                    });
                    // The new pane is chosen as soon as the world lists it.
                    app.pending_select = Some((machine, address));
                    app.settle_splits();
                    app.resolve_pending(cx);
                    cx.notify();
                }
                Err(why) => {
                    if let Some(float) = app.float.as_mut() {
                        float.adopting = false;
                    }
                    app.set_status(format!("add to pane area: {why}"), cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Keeps the floating terminal in step with the world, and ends terminals that an earlier run left behind. Called
    /// whenever a new world arrives.
    ///
    /// A lifted pane that is gone from the world is forgotten; a quick terminal that the core listed once and no longer
    /// lists has ended (its shell was closed); one that was never listed within [`FLOAT_LIFE`] is forgotten too; one that
    /// is being added to the pane area is forgotten once the world lists it as a pane.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn settle_float(&mut self, cx: &mut Context<Self>) {
        // A float made by an app that no longer runs has no window to show it: end it.
        if self.float.is_none() {
            let left: Vec<String> = self
                .model
                .world
                .floats()
                .iter()
                .filter(|f| {
                    f.owner
                        .parse::<u32>()
                        .is_ok_and(|pid| !dogr_platform::process::alive(pid))
                })
                .map(|f| f.pane.key())
                .collect();
            for address in left {
                self.close_pane(address, cx);
            }
        }
        self.settle_hidden(cx);
        // A quick window can outlive its tab (the tab was closed meanwhile): nothing could show it again, so it ends
        // with its terminal. A machine that is away is not a closed tab.
        let tab_gone = self.float.as_ref().is_some_and(|f| {
            f.kind == FloatKind::Quick
                && !f.adopting
                && self.model.machine(&f.machine).is_some()
                && self.panes_of(&f.machine, &f.tab).is_empty()
        });
        if tab_gone {
            self.close_float(cx);
            return;
        }
        let Some(float) = self.float.as_mut() else {
            return;
        };
        if float_gone(&self.model, float) {
            self.float = None;
            self.focus_pending = true;
            cx.notify();
        }
    }

    /// Keeps the hidden quick terminals in step with the world: one whose tab is gone ends with its terminal (nothing could
    /// show it again, a closed tab also ends the terminal), and one whose shell has ended is forgotten.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn settle_hidden(&mut self, cx: &mut Context<Self>) {
        if self.hidden.is_empty() {
            return;
        }
        let before = self.hidden.len();
        let mut kept = Vec::with_capacity(before);
        let mut closed = Vec::new();
        for mut float in std::mem::take(&mut self.hidden) {
            let tab_gone = !float.adopting
                && self.model.machine(&float.machine).is_some()
                && self.panes_of(&float.machine, &float.tab).is_empty();
            if tab_gone {
                closed.push(float.address);
            } else if !float_gone(&self.model, &mut float) {
                kept.push(float);
            }
        }
        let changed = kept.len() != before;
        self.hidden = kept;
        for address in closed {
            self.panes.remove(&address);
            self.close_pane(address, cx);
        }
        if changed {
            cx.notify();
        }
    }

    /// The window of the floating terminal, laid over the terminal area while its tab is shown.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The overlay, or `None` when there is no float or it belongs to another tab.
    pub(super) fn float_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let float = self.float_here()?;
        let p = &self.palette;
        let inner = if float.address.is_empty() {
            self.blank(t("common.loading"))
        } else {
            self.leaf_view_in(&float.address, false, true, cx)
        };
        // The veil takes every mouse event: the panes below cannot be reached while a window floats.
        Some(
            div()
                .id("float-veil")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(p.background.opacity(FLOAT_VEIL))
                .p(self.ui(FLOAT_MARGIN))
                .child(
                    div()
                        .id("float-window")
                        .size_full()
                        .relative()
                        .overflow_hidden()
                        .rounded_md()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.background)
                        .shadow_lg()
                        .child(inner),
                )
                .into_any_element(),
        )
    }

    /// Whether a new quick command can start now: a pane is shown on a machine that answers.
    ///
    /// # Returns
    /// `true` when there is a pane to start over and its machine is connected.
    pub(super) fn quick_can_start(&self) -> bool {
        self.shown().is_some()
            && self
                .model
                .selected_machine()
                .is_some_and(MachineView::connected)
    }

    /// Whether a click on the quick command's button (or its row in the search panel) does something: the window of a
    /// command that exists (hidden, or on the screen) can always be used; a new one needs a pane on a machine that
    /// answers; and nothing works while a window is starting or being made a pane, as it cannot be replaced yet.
    ///
    /// # Parameters
    /// - `index`: which quick command (its place in the settings list).
    /// - `entry`: the command.
    /// - `can_run`: whether a new command can start now ([`DogrApp::quick_can_start`]).
    ///
    /// # Returns
    /// `true` when the button works.
    pub(super) fn quick_usable(&self, index: usize, entry: &QuickCommand, can_run: bool) -> bool {
        let waiting = self.float.as_ref().is_some_and(Float::in_the_way);
        let mark = quick_mark(self.float_here(), &self.hidden, entry);
        let exists = mark != QuickMark::Idle || self.owns_shown_float(index);
        !waiting && (exists || can_run)
    }

    /// Opens a quick command from the search panel: the same as its button, except that a window that is already on the
    /// screen is kept (the button hides it; a person who looked for the command wants to be in it), and its tab is shown
    /// when it floats over another tab than the shown one. The keyboard goes to the floating terminal once it is there.
    ///
    /// # Parameters
    /// - `index`: which quick command (its place in the settings list).
    /// - `cx`: the view context.
    // TEST: none; checked in a real window (docs/design.md, "The search panel")
    pub(super) fn quick_open(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.owns_shown_float(index) {
            // The window may float over another tab than the one that is shown (it is only drawn over its own tab),
            // so that tab is shown first; otherwise the keyboard would go to an ordinary pane and nothing would show.
            if let Some((machine, tab)) = self
                .float
                .as_ref()
                .map(|f| (f.machine.clone(), f.tab.clone()))
            {
                self.show_tab(&machine, &tab);
            }
        } else {
            self.quick_clicked(index, cx);
        }
        self.focus_pending = true;
        cx.notify();
    }

    /// The small picture of a quick command: the program's own picture, a branch for git tools, a folder for file
    /// managers, a terminal for the rest. Used by the bar's buttons and by the rows of the search panel.
    ///
    /// # Parameters
    /// - `entry`: the command.
    /// - `side`: the picture's side.
    /// - `ink`: the colour of the picture.
    ///
    /// # Returns
    /// The picture.
    pub(super) fn quick_picture(
        &self,
        entry: &QuickCommand,
        side: Pixels,
        ink: Hsla,
    ) -> AnyElement {
        match programs::program_for(entry.program()) {
            Some(program) => crate::icons::program_icon(program, side, ink),
            // The two built-in tools have no program picture of their own: the branch (git) and a folder (files).
            None => match entry.program() {
                "lazygit" => crate::icons::branch_icon(side, ink),
                "yazi" => Icon::new(IconName::Folder).size(side).into_any_element(),
                _ => Icon::new(IconName::SquareTerminal)
                    .size(side)
                    .into_any_element(),
            },
        }
    }

    /// The left of the terminal bar: one button per quick command, then the edit button. The edit button is only
    /// drawn while the pointer is on the bar (the bar carries the group [`super::terminal_area::TERMINAL_BAR_GROUP`]) or the edit dialog is
    /// open; its place stays reserved, so the bar does not shift when it appears.
    ///
    /// # Parameters
    /// - `can_run`: whether a quick command can start now (a pane is shown on a machine that answers).
    /// - `cx`: the view context.
    pub(super) fn quick_bar(&self, can_run: bool, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        // Built before the edit button: each one borrows the view context for its handlers.
        let buttons: Vec<_> = self
            .settings
            .quick
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let mark = quick_mark(self.float_here(), &self.hidden, entry);
                self.quick_button(
                    index,
                    entry,
                    self.quick_usable(index, entry, can_run),
                    mark,
                    cx,
                )
            })
            .collect();
        let edit = div()
            .id("quick-edit")
            .size(self.ui(24.0))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_sm()
            .text_color(p.muted)
            .hover(|s| s.bg(p.hover).text_color(p.foreground))
            .cursor_pointer()
            .tip(self, cx, "quick-edit", t("desktop.quick.edit"))
            .on_click(cx.listener(|this, _, window, cx| {
                let anchor = this.trigger("quick-edit", window);
                this.open_quick(anchor, window, cx);
            }))
            .child(crate::icons::pencil_icon().size_4())
            .child(self.track("quick-edit"));
        // Hidden (not removed) until the pointer is over the bar; the open dialog keeps it, so it does not vanish
        // under the pointer when the dialog takes the hover away.
        let edit = if self.quick_panel.is_some() {
            edit
        } else {
            edit.invisible()
                .group_hover(super::terminal_area::TERMINAL_BAR_GROUP, |style| {
                    style.visible()
                })
        };
        h_flex()
            .flex_none()
            .gap_1()
            .items_center()
            .children(buttons)
            .child(edit)
            .into_any_element()
    }

    /// One quick button: the program's small picture (a terminal picture for a program with none) and the name.
    ///
    /// # Parameters
    /// - `index`: its place in the list.
    /// - `entry`: the command.
    /// - `enabled`: whether a click works (see [`DogrApp::quick_clicked`]).
    /// - `mark`: the state of the window this button made: bold and dark while it is on the screen (a click hides it),
    ///   underlined and dark while it is hidden (a click shows it), plain when there is none.
    /// - `cx`: the view context.
    fn quick_button(
        &self,
        index: usize,
        entry: &QuickCommand,
        enabled: bool,
        mark: QuickMark,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let id = format!("quick-{index}");
        // The hint shows the whole command (it may be cut on the button).
        let tip = SharedString::from(entry.command.clone());
        let ink = if mark != QuickMark::Idle {
            p.foreground
        } else if enabled {
            p.muted
        } else {
            p.dim
        };
        let side = self.ui(QUICK_ICON);
        let picture = self.quick_picture(entry, side, ink);
        let name = div()
            .max_w(self.ui(QUICK_NAME_MAX))
            .truncate()
            .child(entry.label());
        let base = div()
            .id(SharedString::from(id.clone()))
            .h(self.ui(24.0))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .rounded_sm()
            .text_xs()
            .text_color(ink)
            .tip(self, cx, id, tip)
            .child(picture)
            .child(match mark {
                // The window is on the screen: bold, in the dark colour.
                QuickMark::Shown => name.font_weight(FontWeight::SEMIBOLD),
                // The window is hidden: underlined, in the dark colour.
                QuickMark::Hidden => name.underline(),
                QuickMark::Idle => name,
            });
        if enabled {
            base.hover(|s| s.bg(p.hover).text_color(p.foreground))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.quick_clicked(index, cx);
                }))
        } else {
            base
        }
    }

    /// Opens the dialog that edits the quick commands (a dialog in the middle of the window, like the settings).
    ///
    /// # Parameters
    /// - `anchor`: the element that was used (the dialog is centred; the anchor is only kept for the pop window).
    /// - `window`: the window (the fields need it).
    /// - `cx`: the view context.
    pub(super) fn open_quick(
        &mut self,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.quick_panel.is_some() {
            return;
        }
        self.add = None;
        self.settings_panel = None;
        self.info_pop = None;
        self.pop_anchor = anchor;
        window.focus(&self.pop_focus, cx);
        let (list, palette) = (self.settings.quick.clone(), self.palette.clone());
        let panel = cx.new(|cx| QuickPanel::new(&list, palette, window, cx));
        // Every change is kept at once, so a list left with Esc or a click outside is not lost.
        cx.subscribe(&panel, |this, _, event: &QuickEvent, cx| match event {
            QuickEvent::Changed(list) => {
                this.settings.quick = quick::clean(list.clone());
                this.save_settings();
                cx.notify();
            }
        })
        .detach();
        self.quick_panel = Some(panel);
        cx.notify();
    }

    /// Ends a floating quick terminal when the app quits, so that it is not left running with no window to show it.
    ///
    /// # Parameters
    /// - `cx`: the view context (the hook belongs to this window).
    pub(super) fn end_float_on_quit(cx: &mut Context<Self>) {
        cx.on_app_quit(|this, _| {
            // The window on the screen and every hidden one: none may be left running with no window to show it.
            let targets: Vec<String> = this
                .float
                .iter()
                .chain(this.hidden.iter())
                .filter(|f| f.kind == FloatKind::Quick && !f.address.is_empty())
                .map(|f| f.address.clone())
                .collect();
            // Each terminal is ended through the connection of its own machine (the core's, or a dogr-backend's).
            let ends: Vec<_> = targets
                .iter()
                .filter_map(|key| identity::parse_pane_key(key))
                .filter_map(|pane| this.handles.terminal(&this.model.world, &pane))
                .collect();
            async move {
                for (handle, terminal) in ends {
                    let _ = handle.kill(&terminal, CallOptions::default());
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Float, FloatKind, QuickClick, QuickMark, quick_click, quick_mark};
    use crate::quick::QuickCommand;
    use std::time::Instant;

    /// A quick command with this name (its command is the name too).
    fn command(name: &str) -> QuickCommand {
        QuickCommand {
            name: name.to_owned(),
            command: name.to_owned(),
        }
    }

    /// A floating window of the given kind, address and quick command, for the click rule.
    fn window(kind: FloatKind, address: &str, entry: Option<&QuickCommand>) -> Float {
        Float {
            machine: String::new(),
            tab: "tab".to_owned(),
            address: address.to_owned(),
            kind,
            seen: true,
            since: Instant::now(),
            adopting: false,
            entry: entry.cloned(),
        }
    }

    // TEST:float_area::quick_click
    #[test]
    fn a_click_shows_hides_or_starts() {
        let (yazi, lazygit) = (command("yazi"), command("lazygit"));
        // Nothing runs: a click starts.
        assert_eq!(quick_click(None, &[], Some(&yazi)), QuickClick::Start);
        // Two windows are hidden: each button shows its own, wherever it is in the list.
        let hidden = [
            window(FloatKind::Quick, "t1", Some(&yazi)),
            window(FloatKind::Quick, "t2", Some(&lazygit)),
        ];
        assert_eq!(quick_click(None, &hidden, Some(&yazi)), QuickClick::Show(0));
        assert_eq!(
            quick_click(None, &hidden, Some(&lazygit)),
            QuickClick::Show(1)
        );
        // Another command starts while one is hidden (a hidden window no longer blocks the others).
        assert_eq!(
            quick_click(None, &hidden[..1], Some(&lazygit)),
            QuickClick::Start
        );
        // A window on the screen is replaced by the other buttons and hidden by its own.
        let shown = window(FloatKind::Quick, "t3", Some(&yazi));
        assert_eq!(
            quick_click(Some(&shown), &hidden[1..], Some(&lazygit)),
            QuickClick::Show(0)
        );
        assert_eq!(
            quick_click(Some(&shown), &[], Some(&lazygit)),
            QuickClick::Start
        );
        assert_eq!(
            quick_click(Some(&shown), &[], Some(&yazi)),
            QuickClick::Hide
        );
        // A lifted pane in the way goes back to its place: the click works as if there were none.
        let lifted = window(FloatKind::Lifted, "t4", None);
        assert_eq!(
            quick_click(Some(&lifted), &[], Some(&yazi)),
            QuickClick::Start
        );
        assert_eq!(
            quick_click(Some(&lifted), &hidden, Some(&yazi)),
            QuickClick::Show(0)
        );
    }

    // TEST:float_area::quick_mark
    #[test]
    fn a_button_marks_its_window_hidden_or_shown() {
        let (yazi, lazygit) = (command("yazi"), command("lazygit"));
        let hidden = [window(FloatKind::Quick, "t1", Some(&yazi))];
        let shown = window(FloatKind::Quick, "t2", Some(&lazygit));
        // Nothing exists: plain.
        assert_eq!(quick_mark(None, &[], &yazi), QuickMark::Idle);
        // Its own hidden window: underlined; the other button stays plain.
        assert_eq!(quick_mark(None, &hidden, &yazi), QuickMark::Hidden);
        assert_eq!(quick_mark(None, &hidden, &lazygit), QuickMark::Idle);
        // Its own window on the screen: bold, also while another button's window is hidden.
        assert_eq!(
            quick_mark(Some(&shown), &hidden, &lazygit),
            QuickMark::Shown
        );
        assert_eq!(quick_mark(Some(&shown), &hidden, &yazi), QuickMark::Hidden);
        // A lifted pane on the screen marks no button.
        let lifted = window(FloatKind::Lifted, "t3", None);
        assert_eq!(quick_mark(Some(&lifted), &[], &yazi), QuickMark::Idle);
    }

    // TEST:float_area::quick_click
    #[test]
    fn a_window_that_cannot_be_replaced_makes_a_click_wait() {
        let yazi = command("yazi");
        // A quick window the core has not answered yet has no address.
        let starting = window(FloatKind::Quick, "", Some(&yazi));
        assert_eq!(
            quick_click(Some(&starting), &[], Some(&yazi)),
            QuickClick::Wait
        );
        // One that is being made a pane.
        let mut adopting = window(FloatKind::Quick, "t1", Some(&yazi));
        adopting.adopting = true;
        assert_eq!(
            quick_click(Some(&adopting), &[], Some(&command("lazygit"))),
            QuickClick::Wait
        );
        // A button whose command is gone from the list does nothing but start nothing either.
        assert_eq!(quick_click(None, &[], None), QuickClick::Start);
    }
}
