//! The two "new" pop-ups of the workspaces column (step G6 of `docs/design.md`).
//!
//! - The plus in the column's header opens [`InfoPop::NewSpace`]: a folder field, the folders the machine's workspaces
//!   already use, and a button that opens a shell in that folder as a new workspace.
//! - The plus on the chosen workspace card opens [`InfoPop::Menu`]: a terminal or one of the machine's coding agents as
//!   a new tab group of that workspace, and two worktree pages (make a worktree from the main checkout, open one that
//!   exists). It is a child module of `ui` so that it can reach the private fields of [`DogrApp`].
//!
//! What is offered, and the words of a problem, are decided by the pure module [`crate::menu`]; the agents come from
//! [`dogr_hc::agents`] and the worktrees from [`dogr_hc::worktree`]. This file draws the pages and wires the clicks.
// TEST:menu::tests (the decisions), dogr_hc tests agents/worktree (the calls)
use super::*;
use crate::menu::{self, Gate, Problem};
use crate::workspaces::space_folder;
use dogr_hc::agents::{self, Known};
use dogr_hc::git::{self, Worktree};
use dogr_hc::programs::{self, Program};
use dogr_hc::worktree::{self, AddError};
use dogr_hc::world::SHELL_AGENT;
use gpui_kit::component::Disableable;
use std::time::Instant;

/// The page the card menu shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuPage {
    /// The first page: terminal, agents, and the two worktree rows.
    Start,
    /// The form that makes a new worktree.
    Create,
    /// The list and the field that open a worktree that exists.
    Open,
}

/// The picture that goes before the text of a menu row.
pub(super) enum RowIcon {
    /// A program's own picture (a terminal, an agent).
    Program(&'static Program),
    /// A plain line icon of the toolkit, drawn in the text colour.
    Plain(IconName),
}

/// What the open-worktree page knows about the repository's worktrees.
#[derive(Default)]
pub(super) enum Trees {
    /// The question is on its way.
    #[default]
    Loading,
    /// The list could not be read.
    Failed,
    /// The repository's work trees, as git lists them.
    Ready(Vec<Worktree>),
}

/// The inputs and the state of the page that is open (one of the two pop-ups). Dropped whenever a pop-up closes or
/// changes page, so a field never keeps text from an earlier visit.
#[derive(Default)]
pub(super) struct NewForm {
    /// The folder of the header page.
    folder: Option<Entity<InputState>>,
    /// The new worktree's branch.
    branch: Option<Entity<InputState>>,
    /// The branch or ref the new worktree starts from (empty: the main checkout's own head).
    base: Option<Entity<InputState>>,
    /// The folder that will hold the new worktree's folder (empty: the default place).
    parent: Option<Entity<InputState>>,
    /// The path of the worktree to open.
    path: Option<Entity<InputState>>,
    /// A call is running: the button waits and Enter is ignored.
    busy: bool,
    /// What went wrong the last time, shown above the button.
    problem: Option<Problem>,
    /// The repository's worktrees (the open page, and the new-worktree page for its branch hint).
    trees: Trees,
    /// The repository's local branches (the new-worktree page only); `None` until they are read or when that failed,
    /// and then the page shows no hint (the machine still uses an existing branch as it is).
    branches: Option<Vec<String>>,
}

/// A text input of the pages, to fill from a list row.
#[derive(Clone, Copy)]
enum Field {
    /// The header page's folder.
    Folder,
    /// The open page's path.
    Path,
}

impl DogrApp {
    /// Opens the header page "new workspace" for a machine.
    ///
    /// # Parameters
    /// - `machine`: the machine's key (see [`machine_key`]).
    /// - `anchor`: the plus button ([`DogrApp::trigger`]).
    /// - `window`: the window (the input needs it).
    /// - `cx`: the view context.
    pub(super) fn open_new_space(
        &mut self,
        machine: String,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The same button closes the page again.
        if matches!(&self.info_pop, Some(InfoPop::NewSpace { machine: m }) if *m == machine) {
            self.close_pop(cx);
            return;
        }
        self.open_info(InfoPop::NewSpace { machine }, anchor, window, cx);
        let folder = self.make_input(t("manage.folder.placeholder"), window, cx);
        self.focus_input(&folder, window, cx);
        self.new_form = Some(NewForm {
            folder: Some(folder),
            ..NewForm::default()
        });
    }

    /// Opens the menu of a workspace card's plus, and asks the machine which agents it has when that is not known.
    ///
    /// # Parameters
    /// - `machine`: the machine's key (see [`machine_key`]).
    /// - `space`: the workspace's id.
    /// - `anchor`: the plus button ([`DogrApp::trigger`]).
    /// - `window`: the window.
    /// - `cx`: the view context.
    pub(super) fn open_card_menu(
        &mut self,
        machine: String,
        space: String,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The same button closes the menu again.
        if matches!(&self.info_pop, Some(InfoPop::Menu { machine: m, space: s, .. }) if *m == machine && *s == space)
        {
            self.close_pop(cx);
            return;
        }
        self.open_info(
            InfoPop::Menu {
                machine: machine.clone(),
                space,
                page: MenuPage::Start,
            },
            anchor,
            window,
            cx,
        );
        self.new_form = Some(NewForm::default());
        self.ensure_agents(&machine, cx);
    }

    /// Asks a machine which coding agents it has, unless that is known (the answer is kept for a minute) or being asked.
    /// The question runs a shell on the machine, so it goes to the background executor.
    ///
    /// # Parameters
    /// - `machine`: the machine's key (see [`machine_key`]).
    /// - `cx`: the view context.
    fn ensure_agents(&mut self, machine: &str, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if !self.agents.begin(machine, Instant::now()) {
            return;
        }
        let machine = machine.to_owned();
        cx.spawn(async move |this, cx| {
            let asked = machine.clone();
            let found = cx
                .background_executor()
                .spawn(async move { agents::probe(&core, &asked).ok() })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.agents.finish(&machine, found, Instant::now());
                cx.notify();
            });
        })
        .detach();
    }

    /// Makes a text input whose Enter key acts like the page's main button.
    ///
    /// # Parameters
    /// - `placeholder`: the grey text of the empty field.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn make_input(
        &mut self,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(cx);
            }
        })
        .detach();
        input
    }

    /// Gives the keyboard to an input.
    ///
    /// # Parameters
    /// - `input`: the field.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn focus_input(&self, input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) {
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// The trimmed text of an input (empty when there is none).
    ///
    /// # Parameters
    /// - `input`: the field.
    /// - `cx`: the view context.
    fn text_of(input: &Option<Entity<InputState>>, cx: &Context<Self>) -> String {
        input
            .as_ref()
            .map(|i| i.read(cx).value().trim().to_owned())
            .unwrap_or_default()
    }

    /// What the Enter key does on the page that is open: the same as its main button.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.info_pop.clone() {
            Some(InfoPop::NewSpace { .. }) => self.create_space_here(cx),
            Some(InfoPop::Menu {
                page: MenuPage::Create,
                ..
            }) => self.create_worktree(cx),
            Some(InfoPop::Menu {
                page: MenuPage::Open,
                ..
            }) => self.open_worktree(cx),
            _ => {}
        }
    }

    /// Writes a text into one of the page's inputs (a click on a list row).
    ///
    /// # Parameters
    /// - `field`: which input.
    /// - `value`: the text.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn fill(&mut self, field: Field, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.new_form else {
            return;
        };
        let input = match field {
            Field::Folder => form.folder.clone(),
            Field::Path => form.path.clone(),
        };
        if let Some(input) = input {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
            self.focus_input(&input, window, cx);
        }
    }

    /// The machine, workspace and page of the card menu, when it is the window that is open.
    fn menu_state(&self) -> Option<(String, String, MenuPage)> {
        match &self.info_pop {
            Some(InfoPop::Menu {
                machine,
                space,
                page,
            }) => Some((machine.clone(), space.clone(), *page)),
            _ => None,
        }
    }

    /// Whether the card menu of that workspace is still open on that page (an answer from the background may arrive
    /// after the person has gone elsewhere).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `page`: the page the question was asked from.
    fn menu_is(&self, machine: &str, space: &str, page: MenuPage) -> bool {
        self.menu_state()
            .is_some_and(|(m, s, p)| m == machine && s == space && p == page)
    }

    /// What a workspace may do about worktrees, from the git facts of its folder.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    fn gate_of(&self, machine: &str, space: &str) -> Gate {
        let folder = self
            .model
            .machine(machine)
            .and_then(|m| m.spaces.iter().find(|s| s.id == space))
            .map(space_folder)
            .unwrap_or_default();
        menu::gate(self.git.get(machine, &folder))
    }

    /// Goes to another page of the card menu with fresh inputs.
    ///
    /// # Parameters
    /// - `page`: the page to show.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn go_page(&mut self, page: MenuPage, window: &mut Window, cx: &mut Context<Self>) {
        let Some((machine, space, _)) = self.menu_state() else {
            return;
        };
        let gate = self.gate_of(&machine, &space);
        let mut form = NewForm::default();
        let mut first = None;
        match page {
            MenuPage::Start => {}
            MenuPage::Create => {
                let branch = self.make_input(t("manage.workspaceMenu.branch"), window, cx);
                // An empty base means the main checkout's own head: its name is the grey text.
                let head = match &gate {
                    Gate::Ready { branch, .. } => branch.clone(),
                    _ => String::new(),
                };
                let base = self.make_input(SharedString::from(head), window, cx);
                let parent = self.make_input(t("manage.workspaceMenu.parent"), window, cx);
                first = Some(branch.clone());
                form.branch = Some(branch);
                form.base = Some(base);
                form.parent = Some(parent);
                self.load_worktrees(&machine, &space, &gate, MenuPage::Create, cx);
            }
            MenuPage::Open => {
                let path = self.make_input(t("manage.workspaceMenu.path"), window, cx);
                first = Some(path.clone());
                form.path = Some(path);
                self.load_worktrees(&machine, &space, &gate, MenuPage::Open, cx);
            }
        }
        self.new_form = Some(form);
        self.info_pop = Some(InfoPop::Menu {
            machine,
            space,
            page,
        });
        match first {
            Some(input) => self.focus_input(&input, window, cx),
            None => window.focus(&self.pop_focus, cx),
        }
        cx.notify();
    }

    /// Reads the repository's worktrees for the open page, and for the new-worktree page also its local branches (they
    /// tell the person, while typing, that a branch exists and will be used).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `gate`: what the workspace may do (only a main checkout is asked).
    /// - `page`: the page that asks ([`MenuPage::Open`] or [`MenuPage::Create`]); an answer that arrives after the person
    ///   went to another page is dropped.
    /// - `cx`: the view context.
    fn load_worktrees(
        &mut self,
        machine: &str,
        space: &str,
        gate: &Gate,
        page: MenuPage,
        cx: &mut Context<Self>,
    ) {
        let (Some(core), Gate::Ready { top, .. }) = (self.core.clone(), gate) else {
            return;
        };
        let (machine, space, top) = (machine.to_owned(), space.to_owned(), top.clone());
        cx.spawn(async move |this, cx| {
            let (asked, folder) = (machine.clone(), top);
            let (listed, branches) = cx
                .background_executor()
                .spawn(async move {
                    let listed = git::list_worktrees(&core, &asked, &folder).ok();
                    let branches = (page == MenuPage::Create)
                        .then(|| git::list_branches(&core, &asked, &folder).ok())
                        .flatten();
                    (listed, branches)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !app.menu_is(&machine, &space, page) {
                    return;
                }
                if let Some(form) = &mut app.new_form {
                    form.trees = listed.map_or(Trees::Failed, Trees::Ready);
                    form.branches = branches;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ends a try of one of the pages: closes the pop-up on success, shows the problem and lets the person try again
    /// otherwise. A problem that arrives after the pop-up was left goes to the status line, so it is not lost.
    ///
    /// # Parameters
    /// - `same`: whether the pop-up that is open is the one the try started from.
    /// - `problem`: what went wrong, or `None` for success.
    /// - `cx`: the view context.
    fn settle(
        &mut self,
        same: impl Fn(&InfoPop) -> bool,
        problem: Option<Problem>,
        cx: &mut Context<Self>,
    ) {
        let open = self.info_pop.as_ref().is_some_and(same);
        match (open, problem) {
            (true, None) => self.close_pop(cx),
            (true, Some(problem)) => {
                if let Some(form) = &mut self.new_form {
                    form.busy = false;
                    form.problem = Some(problem);
                }
                cx.notify();
            }
            (false, Some(problem)) => {
                let words = menu::words(&problem);
                let mut text = t(words.key).to_string();
                if let Some(detail) = words.detail {
                    text = format!("{text} {detail}");
                }
                self.set_status(text, cx);
            }
            (false, None) => {}
        }
    }

    /// The shell to start in a new workspace: the machine's own shell (a plain one in a scratch session).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    fn shell_for(&self, machine: &str) -> Vec<String> {
        session::shell_argv(self.scratch, !machine.is_empty())
    }

    /// The header page's button: opens a shell in the typed folder (the machine's home when it is empty) as a new
    /// workspace.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn create_space_here(&mut self, cx: &mut Context<Self>) {
        let Some(InfoPop::NewSpace { machine }) = self.info_pop.clone() else {
            return;
        };
        let Some(form) = &self.new_form else {
            return;
        };
        if form.busy {
            return;
        }
        let folder = Self::text_of(&form.folder, cx);
        if let Some(form) = &mut self.new_form {
            form.busy = true;
            form.problem = None;
        }
        cx.notify();
        let launch = Launch {
            argv: self.shell_for(&machine),
            machine: machine.clone(),
            cwd: (!folder.is_empty()).then_some(folder),
            labels: session::new_space_labels(),
        };
        self.launch_terminal(launch, cx, move |app, result, cx| {
            let problem = result.err().map(Problem::StartFailed);
            app.settle(
                |pop| matches!(pop, InfoPop::NewSpace { machine: m } if *m == machine),
                problem,
                cx,
            );
        });
    }

    /// Starts a program as a new tab group of a workspace, in the workspace's folder, and closes the menu.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `argv`: the program; empty means the machine's own shell.
    /// - `cx`: the view context.
    fn start_in_space(
        &mut self,
        machine: &str,
        space: &str,
        argv: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let cwd = self
            .model
            .machine(machine)
            .and_then(|m| m.spaces.iter().find(|s| s.id == space))
            .map(space_folder)
            .filter(|f| !f.is_empty());
        let launch = Launch {
            machine: machine.to_owned(),
            argv,
            cwd,
            // The workspace's own id with a new tab id: the core shows it as one more tab group of that workspace.
            labels: session::labels_in(space, &session::fresh_id("tb")),
        };
        self.close_pop(cx);
        self.launch_terminal(launch, cx, |app, result, cx| {
            if let Err(why) = result {
                app.set_status(format!("new terminal: {why}"), cx);
            }
        });
    }

    /// The make-a-worktree button: checks the words typed, runs `git worktree add` on the machine and, when the
    /// worktree is there, opens a shell in it as a new workspace and remembers which branch it started from.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn create_worktree(&mut self, cx: &mut Context<Self>) {
        let Some((machine, space, MenuPage::Create)) = self.menu_state() else {
            return;
        };
        let (Some(core), Gate::Ready { top, branch: head }) =
            (self.core.clone(), self.gate_of(&machine, &space))
        else {
            return;
        };
        let Some(form) = &self.new_form else {
            return;
        };
        if form.busy {
            return;
        }
        let branch = Self::text_of(&form.branch, cx);
        let base = Self::text_of(&form.base, cx);
        let parent = Self::text_of(&form.parent, cx);
        // The same rules the machine applies, checked here first so a typo does not wait for a round trip.
        let invalid = if !worktree::ref_ok(&branch) {
            Some(AddError::Branch)
        } else if !base.is_empty() && !worktree::ref_ok(&base) {
            Some(AddError::Base)
        } else if !worktree::parent_ok(&parent) {
            Some(AddError::Parent)
        } else {
            None
        };
        if let Some(form) = &mut self.new_form {
            form.problem = invalid.clone().map(Problem::Add);
            form.busy = invalid.is_none();
        }
        cx.notify();
        if invalid.is_some() {
            return;
        }
        // What the worktree starts from, for the details page: the base typed, or the main checkout's own head. Unknown
        // when the branch existed already (the base was not used), see `open_made_worktree`.
        let started_from = if base.is_empty() { head } else { base.clone() };
        cx.spawn(async move |this, cx| {
            let asked = machine.clone();
            let result = cx
                .background_executor()
                .spawn(async move { worktree::add(&core, &asked, &top, &branch, &base, &parent) })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(made) => {
                    let base = (!made.reused_branch).then_some(started_from);
                    app.open_made_worktree(machine, space, made.folder, base, cx)
                }
                Err(error) => {
                    let same = move |pop: &InfoPop| {
                        matches!(pop, InfoPop::Menu { machine: m, space: s, .. } if *m == machine && *s == space)
                    };
                    app.settle(same, Some(Problem::Add(error)), cx);
                }
            });
        })
        .detach();
    }

    /// Opens a shell in a worktree that was just made, as a new workspace, and remembers its base branch.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace whose menu made the worktree (the menu closes when the shell is up).
    /// - `folder`: the new worktree's folder.
    /// - `base`: the branch it started from; `None` when it used a branch that existed (nothing is kept then, and the
    ///   details page shows no base).
    /// - `cx`: the view context.
    fn open_made_worktree(
        &mut self,
        machine: String,
        space: String,
        folder: String,
        base: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // The id is made here, not by the core, so the base can be filed under it before the workspace shows up.
        let new_space = session::fresh_id("sp");
        // The worktree hangs in the card whose menu made it, also when other cards hold the same repository. Kept
        // before the shell starts, so the card never shows up under another one first.
        if self
            .store
            .set_parent(&machine, &new_space, &space, store::now_secs())
        {
            self.flush_store();
        }
        let launch = Launch {
            argv: self.shell_for(&machine),
            machine: machine.clone(),
            cwd: Some(folder),
            labels: session::labels_in(&new_space, &session::fresh_id("tb")),
        };
        self.launch_terminal(launch, cx, move |app, result, cx| {
            let problem = match result {
                Ok(_) => {
                    if let Some(base) = &base {
                        app.store
                            .set_base(&machine, &new_space, base, store::now_secs());
                        app.flush_store();
                    }
                    None
                }
                // The folder exists now; pressing the button again finds it and only starts the shell.
                Err(why) => Some(Problem::CreatedNoShell(why)),
            };
            app.settle(
                |pop| matches!(pop, InfoPop::Menu { machine: m, space: s, .. } if *m == machine && *s == space),
                problem,
                cx,
            );
        });
    }

    /// The open-worktree button: opens the typed worktree as a workspace, or chooses the workspace that already has it.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn open_worktree(&mut self, cx: &mut Context<Self>) {
        let Some((machine, space, MenuPage::Open)) = self.menu_state() else {
            return;
        };
        let Gate::Ready { top, .. } = self.gate_of(&machine, &space) else {
            return;
        };
        let Some(form) = &self.new_form else {
            return;
        };
        if form.busy {
            return;
        }
        let typed = Self::text_of(&form.path, cx);
        let typed = typed.trim_end_matches('/');
        // Only a path git lists for this repository opens: the page is for worktrees, not for any folder.
        let chosen = match &form.trees {
            Trees::Ready(list) => menu::openable(list, &top)
                .into_iter()
                .find(|w| w.path.trim_end_matches('/') == typed)
                .map(|w| w.path.clone()),
            _ => None,
        };
        let Some(path) = chosen else {
            if let Some(form) = &mut self.new_form {
                form.problem = Some(Problem::NotWorktree);
            }
            cx.notify();
            return;
        };
        self.open_folder(&machine, &space, path, cx);
    }

    /// Chooses the workspace of a folder when the machine has one, or opens a shell in it as a new workspace.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace whose menu is open (it closes when the shell is up).
    /// - `path`: the folder.
    /// - `cx`: the view context.
    fn open_folder(&mut self, machine: &str, space: &str, path: String, cx: &mut Context<Self>) {
        let existing = self
            .model
            .machine(machine)
            .and_then(|m| menu::space_in(&m.spaces, &path))
            .map(|s| s.id.clone());
        if let Some(id) = existing {
            // Opened from this card's menu: a worktree that is open already moves into this card.
            if self
                .store
                .set_parent(machine, &id, space, store::now_secs())
            {
                self.flush_store();
            }
            self.model.reach_machine(machine);
            self.model.select_space(&id);
            self.close_pop(cx);
            self.ensure_attached(cx);
            return;
        }
        if let Some(form) = &mut self.new_form {
            form.busy = true;
            form.problem = None;
        }
        cx.notify();
        // The id is made here so that the card it hangs in can be filed under it (see `open_made_worktree`).
        let new_space = session::fresh_id("sp");
        if self
            .store
            .set_parent(machine, &new_space, space, store::now_secs())
        {
            self.flush_store();
        }
        let launch = Launch {
            argv: self.shell_for(machine),
            machine: machine.to_owned(),
            cwd: Some(path),
            labels: session::labels_in(&new_space, &session::fresh_id("tb")),
        };
        let (machine, space) = (machine.to_owned(), space.to_owned());
        self.launch_terminal(launch, cx, move |app, result, cx| {
            let problem = result.err().map(Problem::StartFailed);
            app.settle(
                |pop| matches!(pop, InfoPop::Menu { machine: m, space: s, .. } if *m == machine && *s == space),
                problem,
                cx,
            );
        });
    }

    /// Draws the page of one of the two "new" windows.
    ///
    /// # Parameters
    /// - `pop`: the window (a [`InfoPop::NewSpace`] or [`InfoPop::Menu`]).
    /// - `cx`: the view context.
    pub(super) fn new_pop(&self, pop: &InfoPop, cx: &mut Context<Self>) -> AnyElement {
        match pop {
            InfoPop::NewSpace { machine } => self.new_space_page(machine, cx),
            InfoPop::Menu {
                machine,
                space,
                page: MenuPage::Start,
            } => self.start_page(machine, space, cx),
            InfoPop::Menu {
                machine,
                space,
                page: MenuPage::Create,
            } => self.create_page(machine, space, cx),
            InfoPop::Menu {
                machine,
                space,
                page: MenuPage::Open,
            } => self.open_page(machine, space, cx),
            _ => div().into_any_element(),
        }
    }

    /// A row of a menu, drawn as a button: a full-width outlined box with a picture, the text, and room at its end
    /// for a mark that tells more is behind it. A row that is not available is quiet (the text and the outline are
    /// faint, nothing lights up) and does nothing.
    ///
    /// # Parameters
    /// - `id`: the row's element id.
    /// - `icon`: the picture that goes before the text, if any.
    /// - `label`: the row's text.
    /// - `enabled`: whether a click does anything.
    /// - `action`: what a click does.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The row; the caller may add a mark after the text (it is pushed to the right end).
    fn menu_row(
        &self,
        id: impl Into<ElementId>,
        icon: Option<RowIcon>,
        label: SharedString,
        enabled: bool,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = &self.palette;
        let lead = icon.map(|icon| match icon {
            RowIcon::Program(program) => {
                program_icon(program, self.ui(f32::from(ROW_SIDE)), p.foreground)
            }
            RowIcon::Plain(name) => Icon::new(name).size_4().into_any_element(),
        });
        let row = h_flex()
            .id(id)
            .w_full()
            .h_8()
            .gap_2()
            .items_center()
            .px_2p5()
            .rounded_md()
            .border_1()
            .border_color(p.border)
            .text_sm()
            .children(lead)
            // The text takes the room that is left, so a mark added by the caller sits at the right end.
            .child(div().flex_1().min_w_0().truncate().child(label));
        if enabled {
            let (hover, accent) = (p.hover, p.accent);
            row.hover(move |s| s.bg(hover).border_color(accent))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| action(this, window, cx)))
        } else {
            row.text_color(p.muted).border_color(p.border.opacity(0.5))
        }
    }

    /// The mark at the right end of a menu row that opens another page.
    fn opens_mark(&self) -> Icon {
        Icon::new(IconName::ChevronRight)
            .size_4()
            .text_color(self.palette.muted)
    }

    /// A quiet one-line note in a menu.
    ///
    /// # Parameters
    /// - `text`: the note.
    fn note(&self, text: SharedString) -> Div {
        div()
            .px_2()
            .text_xs()
            .text_color(self.palette.muted)
            .child(text)
    }

    /// The small label above a group of rows.
    ///
    /// # Parameters
    /// - `key`: the text's key.
    fn section(&self, key: &'static str) -> Div {
        div()
            .px_2()
            .text_xs()
            .text_color(self.palette.muted)
            .child(t(key))
    }

    /// A labelled text field.
    ///
    /// # Parameters
    /// - `key`: the key of the label above the field.
    /// - `input`: the field.
    fn labelled(&self, key: &'static str, input: &Option<Entity<InputState>>) -> Div {
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(self.palette.muted).child(t(key)))
            .children(input.as_ref().map(Input::new))
    }

    /// What went wrong, in the colour of a blocked thing; nothing when all is well.
    ///
    /// # Parameters
    /// - `problem`: what went wrong, if anything.
    fn problem_view(&self, problem: &Option<Problem>) -> Option<Div> {
        let words = menu::words(problem.as_ref()?);
        Some(
            v_flex()
                .gap_0p5()
                .text_xs()
                .text_color(self.palette.blocked)
                .child(t(words.key))
                .children(words.more.map(|key| div().child(t(key))))
                // A path or git's own sentence: data, shown as it is.
                .children(words.detail.map(|d| div().min_w_0().child(d))),
        )
    }

    /// The header page: where the new workspace starts.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `cx`: the view context.
    fn new_space_page(&self, machine: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let empty = NewForm::default();
        let form = self.new_form.as_ref().unwrap_or(&empty);
        let folders = self
            .model
            .machine(machine)
            .map(|m| menu::known_folders(&m.spaces))
            .unwrap_or_default();
        let rows = folders.into_iter().enumerate().map(|(i, folder)| {
            let fill = folder.clone();
            let hover = p.hover;
            div()
                .id(("known-folder", i))
                .px_2()
                .py_1()
                .rounded_sm()
                .text_xs()
                .min_w_0()
                .truncate()
                .hover(move |s| s.bg(hover))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.fill(Field::Folder, fill.clone(), window, cx);
                }))
                .child(folder)
        });
        let busy = form.busy;
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("manage.newSpace")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("manage.folder.hint")),
            )
            .children(form.folder.as_ref().map(Input::new))
            .child(
                v_flex()
                    .gap_1()
                    .child(self.section("manage.folder.existing"))
                    .child(
                        v_flex()
                            .id("known-folders")
                            .max_h(px(180.0))
                            .overflow_y_scroll()
                            .children(rows),
                    ),
            )
            .children(self.problem_view(&form.problem))
            .child(
                h_flex().justify_end().child(
                    Button::new("new-space-go")
                        .primary()
                        .disabled(busy)
                        .label(t("manage.newSpace"))
                        .on_click(cx.listener(|this, _, _, cx| this.create_space_here(cx))),
                ),
            )
            .into_any_element()
    }

    /// The first page of a card's menu: a terminal, the machine's agents, and the worktree rows.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `cx`: the view context.
    fn start_page(&self, machine: &str, space: &str, cx: &mut Context<Self>) -> AnyElement {
        let gate = self.gate_of(machine, space);
        let terminal = {
            let (machine, space) = (machine.to_owned(), space.to_owned());
            self.menu_row(
                "menu-terminal",
                Some(RowIcon::Program(programs::program_of(SHELL_AGENT, ""))),
                t("manage.workspaceMenu.terminal"),
                true,
                move |this, _, cx| {
                    let shell = this.shell_for(&machine);
                    this.start_in_space(&machine, &space, shell, cx);
                },
                cx,
            )
        };
        let mut starts = v_flex().gap_1p5().child(terminal);
        match self.agents.known(machine) {
            Known::Loading => starts = starts.child(self.note(t("desktop.menu.loading")).px_0p5()),
            Known::Failed => {
                starts = starts.child(self.note(t("manage.workspaceMenu.loadFailed")).px_0p5());
            }
            Known::Ready(list) if list.is_empty() => {
                starts = starts.child(self.note(t("desktop.menu.agents.none")).px_0p5());
            }
            Known::Ready(list) => {
                for (i, agent) in list.iter().enumerate() {
                    let (machine, space, run) = (machine.to_owned(), space.to_owned(), agent.run);
                    // The agent's name is a name, not language: shown as it is.
                    starts = starts.child(self.menu_row(
                        ("menu-agent", i),
                        programs::program_for(agent.key).map(RowIcon::Program),
                        SharedString::from(agent.name),
                        true,
                        move |this, _, cx| {
                            this.start_in_space(&machine, &space, agents::launch_argv(run), cx);
                        },
                        cx,
                    ));
                }
            }
        }
        let ready = matches!(gate, Gate::Ready { .. });
        // The two rows open a page of their own, so each ends with a mark that says so (only while it can be opened).
        let mut trees = v_flex()
            .gap_1p5()
            .child(
                self.menu_row(
                    "menu-new-worktree",
                    Some(RowIcon::Plain(IconName::Plus)),
                    t("manage.workspaceMenu.newWorktree"),
                    ready,
                    |this, window, cx| this.go_page(MenuPage::Create, window, cx),
                    cx,
                )
                .children(ready.then(|| self.opens_mark())),
            )
            .child(
                self.menu_row(
                    "menu-open-worktree",
                    Some(RowIcon::Plain(IconName::FolderOpen)),
                    t("manage.workspaceMenu.openWorktree"),
                    ready,
                    |this, window, cx| this.go_page(MenuPage::Open, window, cx),
                    cx,
                )
                .children(ready.then(|| self.opens_mark())),
            );
        // The reason a row is not available is told, not left to be guessed.
        match gate {
            Gate::NoRepo => {
                trees = trees.child(
                    self.note(t("manage.workspaceMenu.worktree.noRepo"))
                        .px_0p5(),
                );
            }
            Gate::IsWorktree => {
                trees = trees.child(
                    self.note(t("manage.workspaceMenu.worktree.isWorktree"))
                        .px_0p5(),
                );
            }
            Gate::Ready { .. } => {}
        }
        v_flex()
            .gap_2()
            .p_3()
            .child(
                div()
                    .px_0p5()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("manage.workspaceMenu.title")),
            )
            .child(self.section("manage.workspaceMenu.section.start").px_0p5())
            .child(starts)
            .child(
                self.section("manage.workspaceMenu.section.worktree")
                    .px_0p5(),
            )
            .child(trees)
            .into_any_element()
    }

    /// The back button of the two worktree pages.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn back_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("menu-back")
            .outline()
            .small()
            .icon(IconName::ChevronLeft)
            .label(t("manage.workspaceMenu.back"))
            .on_click(cx.listener(|this, _, window, cx| this.go_page(MenuPage::Start, window, cx)))
    }

    /// The line under the branch field that says what the typed name will do: an existing branch is used as it is (the
    /// base is not used), and a branch that another worktree has checked out cannot be used.
    ///
    /// # Parameters
    /// - `form`: the page's state (its branches and worktrees, once read).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The line, or `None` for a new branch, an empty field and a page whose lists are not read.
    // TEST:worktree::tests[a_typed_branch_is_new_existing_or_in_use] (dogr-hc, the rule behind the line)
    fn branch_hint(&self, form: &NewForm, cx: &Context<Self>) -> Option<Div> {
        let p = &self.palette;
        let branches = form.branches.as_ref()?;
        let trees: &[Worktree] = match &form.trees {
            Trees::Ready(list) => list,
            _ => &[],
        };
        let typed = Self::text_of(&form.branch, cx);
        let (key, colour, detail) = match worktree::branch_state(&typed, branches, trees) {
            worktree::BranchState::New => return None,
            worktree::BranchState::Existing => ("desktop.menu.branchExists", p.muted, None),
            worktree::BranchState::InUse(path) => {
                ("desktop.menu.branchInUse", p.blocked, Some(path))
            }
        };
        Some(
            v_flex()
                .gap_0p5()
                .text_xs()
                .text_color(colour)
                .child(t(key))
                // The folder that has the branch is data, shown as it is.
                .children(detail.map(|path| div().min_w_0().child(path))),
        )
    }

    /// The form that makes a worktree.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `cx`: the view context.
    fn create_page(&self, machine: &str, space: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let empty = NewForm::default();
        let form = self.new_form.as_ref().unwrap_or(&empty);
        let head = match self.gate_of(machine, space) {
            Gate::Ready { branch, .. } => Some(branch),
            _ => None,
        };
        v_flex()
            .gap_3()
            .p_4()
            .child(h_flex().child(self.back_button(cx)))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("manage.workspaceMenu.newWorktree")),
            )
            .child(self.labelled("manage.workspaceMenu.branch", &form.branch))
            .children(self.branch_hint(form, cx))
            .child(self.labelled("manage.workspaceMenu.base", &form.base))
            .children(head.map(|branch| {
                // The branch is data; the words around it are language.
                h_flex()
                    .gap_1()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("manage.workspaceMenu.defaultBase"))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(p.foreground)
                            .child(branch),
                    )
            }))
            .child(self.labelled("manage.workspaceMenu.parent", &form.parent))
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("manage.workspaceMenu.defaults")),
            )
            .children(self.problem_view(&form.problem))
            .child(
                h_flex().justify_end().child(
                    Button::new("worktree-create")
                        .primary()
                        .disabled(form.busy)
                        .label(t("manage.workspaceMenu.create"))
                        .on_click(cx.listener(|this, _, _, cx| this.create_worktree(cx))),
                ),
            )
            .into_any_element()
    }

    /// The page that opens a worktree that exists.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `cx`: the view context.
    fn open_page(&self, machine: &str, space: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let empty = NewForm::default();
        let form = self.new_form.as_ref().unwrap_or(&empty);
        let top = match self.gate_of(machine, space) {
            Gate::Ready { top, .. } => top,
            _ => String::new(),
        };
        let spaces = self
            .model
            .machine(machine)
            .map(|m| m.spaces.as_slice())
            .unwrap_or_default();
        let list: AnyElement = match &form.trees {
            Trees::Loading => self.note(t("desktop.menu.loading")).into_any_element(),
            Trees::Failed => self
                .note(t("manage.workspaceMenu.loadFailed"))
                .into_any_element(),
            Trees::Ready(trees) => {
                let rows = menu::openable(trees, &top)
                    .into_iter()
                    .enumerate()
                    .map(|(i, tree)| {
                        let open_id = menu::space_in(spaces, &tree.path).map(|s| s.id.clone());
                        let path = tree.path.clone();
                        let name = tree.branch.clone().unwrap_or_else(|| {
                            // A detached worktree has no branch: its folder's name stands in.
                            path.rsplit('/').next().unwrap_or_default().to_owned()
                        });
                        let (machine, space) = (machine.to_owned(), space.to_owned());
                        let hover = p.hover;
                        let (fill, open) = (path.clone(), open_id.is_some());
                        div()
                            .id(("worktree-row", i))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .hover(move |s| s.bg(hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if open {
                                    // A workspace has it already: go there.
                                    this.open_folder(&machine, &space, fill.clone(), cx);
                                } else {
                                    this.fill(Field::Path, fill.clone(), window, cx);
                                }
                            }))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(div().text_sm().min_w_0().truncate().child(name))
                                    .children(open_id.map(|_| {
                                        div()
                                            .flex_none()
                                            .text_xs()
                                            .text_color(p.accent)
                                            .child(t("manage.workspaceMenu.alreadyOpen"))
                                    })),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.muted)
                                    .min_w_0()
                                    .truncate()
                                    .child(path),
                            )
                    });
                v_flex()
                    .id("worktree-list")
                    .max_h(px(200.0))
                    .overflow_y_scroll()
                    .children(rows)
                    .into_any_element()
            }
        };
        v_flex()
            .gap_3()
            .p_4()
            .child(h_flex().child(self.back_button(cx)))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("manage.workspaceMenu.openWorktree")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.menu.open.hint")),
            )
            .child(list)
            .child(self.labelled("manage.workspaceMenu.path", &form.path))
            .children(self.problem_view(&form.problem))
            .child(
                h_flex().justify_end().child(
                    Button::new("worktree-open")
                        .primary()
                        .disabled(form.busy)
                        .label(t("manage.workspaceMenu.open"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_worktree(cx))),
                ),
            )
            .into_any_element()
    }
}
