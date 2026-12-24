//! The two "new" pop-ups of the workspaces column (step G6 of `docs/design.md`).
//!
//! - The plus in the column's header opens [`InfoPop::NewSpace`]: a folder field, the folders the machine's workspaces
//!   already use, and a button that opens a shell in that folder as a new workspace.
//! - The plus on the chosen workspace card opens [`InfoPop::Menu`]: a terminal or one of the machine's coding agents as
//!   a new tab group of that workspace, and two worktree pages (make a worktree from the main checkout, open one that
//!   exists). The make page has two ways, chosen with a two-button strip: a new branch started from a base, or a
//!   branch that exists already, picked from a list. It is a child module of `ui` so that it can reach the private
//!   fields of [`DogrApp`].
//!
//! What is offered, and the words of a problem, are decided by the pure module [`crate::menu`]; the agents come from
//! [`dogr_hc::agents`] and the worktrees from [`dogr_hc::worktree`]. This file draws the pages and wires the clicks.
// TEST:menu::tests (the decisions), dogr_hc tests agents/worktree (the calls)
use super::*;
use crate::menu::{self, Gate, Problem};
use crate::workspaces::space_folder;
use dogr_hc::agents::{self, Known};
use dogr_hc::facts::SHELL_AGENT;
use dogr_hc::git::{self, Worktree};
use dogr_hc::programs::{self, Program};
use dogr_hc::worktree::{self, AddError, BranchState, Source};
use gpui_kit::component::Disableable;
use gpui_kit::component::switch::Switch;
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

/// The two ways the create page makes a worktree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum CreateMode {
    /// A new branch, started from a base (the form with the branch, base and parent fields).
    #[default]
    New,
    /// A branch that exists already, picked from a list (and the parent field).
    Existing,
}

/// The picture that goes before the text of a menu row.
pub(super) enum RowIcon {
    /// A program's own picture (a terminal, an agent).
    Program(&'static Program),
    /// A plain line icon of the toolkit, drawn in the text colour.
    Plain(IconName),
    /// The commander's picture (the dog's head), in its own colours.
    Commander,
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
    /// Which way the create page works now ([`CreateMode`]).
    mode: CreateMode,
    /// The new worktree's branch ([`CreateMode::New`]).
    branch: Option<Entity<InputState>>,
    /// The words that narrow the list of branches ([`CreateMode::Existing`]).
    filter: Option<Entity<InputState>>,
    /// The branch clicked in the list ([`CreateMode::Existing`]); it counts only while the list still shows it
    /// ([`menu::chosen_branch`]).
    picked: Option<String>,
    /// The branch or ref the new worktree starts from (empty: the main checkout's own head).
    base: Option<Entity<InputState>>,
    /// The list of existing branches under the base field is open ([`DogrApp::base_list`]). It opens when the base
    /// field gets the keyboard, is clicked or is typed in, and shuts when a branch is picked or another field gets the
    /// keyboard.
    base_open: bool,
    /// The branch a click put into the base field. While the field holds exactly it the list stays shut (the choice
    /// is made), so the edit and the focus events of the click itself do not open it again.
    base_clicked: Option<String>,
    /// The folder that will hold the new worktree's folder (empty: the default place).
    parent: Option<Entity<InputState>>,
    /// The path of the worktree to open.
    path: Option<Entity<InputState>>,
    /// A call is running: the button waits and Enter is ignored.
    busy: bool,
    /// The switch of the header page: the first terminal of the new space is its commander.
    commander: bool,
    /// What went wrong the last time, shown above the button.
    problem: Option<Problem>,
    /// The typed parent folder that does not exist on the machine, while the create page asks whether to make it
    /// ([`DogrApp::parent_question`]). `None` shows the form as usual.
    ask_parent: Option<String>,
    /// The repository's worktrees (the open page, and the new-worktree page for its branch hint).
    trees: Trees,
    /// The repository's local branches (the new-worktree page only); `None` until they are read or when that failed.
    /// The new-branch way then shows no hint (the machine still refuses a taken name) and the existing-branch way
    /// says the list could not be read.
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
    /// Opens the header page "new workspace" for a machine. A backend that applies no folder (a Rex server) has no page:
    /// it starts its own shell, so the plus starts a terminal at once.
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
        // The page asks for a folder; a backend that applies none has nothing to ask (its answer comes from the open
        // connection, never from its name).
        let takes_folder = launch_target(&self.model.world, &machine)
            .and_then(|id| self.handles.start_support(&id))
            .is_none_or(|support| support.folder);
        if !takes_folder {
            self.start_terminal(machine, Vec::new(), cx);
            return;
        }
        // The same button closes the page again.
        if matches!(&self.info_pop, Some(InfoPop::NewSpace { machine: m }) if *m == machine) {
            self.close_pop(cx);
            return;
        }
        self.open_info(
            InfoPop::NewSpace {
                machine: machine.clone(),
            },
            anchor,
            window,
            cx,
        );
        let folder = self.make_input(t("manage.folder.placeholder"), window, cx);
        self.focus_input(&folder, window, cx);
        self.new_form = Some(NewForm {
            folder: Some(folder),
            ..NewForm::default()
        });
        // The page says what a commander would need on this machine.
        self.ensure_agents(&machine, cx);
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
        let Some(asked) = identity::parse_machine_key(machine) else {
            return;
        };
        // A backend that cannot run a program (a Rex server) cannot run the check, and its menu does not offer agents.
        let Some(handle) = self.exec_handle(&asked) else {
            return;
        };
        if !self.agents.begin(machine, Instant::now()) {
            return;
        }
        let machine = machine.to_owned();
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { agents::probe(handle.as_ref(), &asked).ok() })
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
        cx.subscribe_in(
            &input,
            window,
            |this, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                // The page reads the words while it draws (the branch hint, the branch lists): draw again on every edit.
                InputEvent::Change => {
                    this.base_field_edited(input, cx);
                    cx.notify();
                }
                InputEvent::Focus => this.input_focused(input, cx),
                _ => {}
            },
        )
        .detach();
        input
    }

    /// An input of the page got the keyboard: the list of branches belongs to the base field, so it opens for that field
    /// and shuts for any other. The click that picked a branch hands the keyboard back to the field; the list stays
    /// shut then, because the choice is made.
    ///
    /// # Parameters
    /// - `input`: the field that got the keyboard.
    /// - `cx`: the view context.
    fn input_focused(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        let Some(form) = &mut self.new_form else {
            return;
        };
        let is_base = form.base.as_ref() == Some(input);
        let chosen = form.base_clicked.as_deref() == Some(input.read(cx).value().as_ref());
        let open = is_base && !chosen;
        if form.base_open != open {
            form.base_open = open;
            cx.notify();
        }
    }

    /// The base field was edited: typing opens the list again (it narrows as the words grow), except for the edit
    /// that is the text a click on a branch has just put there.
    ///
    /// # Parameters
    /// - `input`: the field that changed.
    /// - `cx`: the view context.
    // TEST:menu::tests[the_base_list_offers_the_branches_that_match_what_is_typed] (the rows only)
    fn base_field_edited(&mut self, input: &Entity<InputState>, cx: &mut Context<Self>) {
        let Some(form) = &mut self.new_form else {
            return;
        };
        if form.base.as_ref() != Some(input) {
            return;
        }
        if form.base_clicked.as_deref() != Some(input.read(cx).value().as_ref()) {
            form.base_clicked = None;
            form.base_open = true;
        }
    }

    /// A click on a branch of the list under the base field: it is written into the field, the list shuts, and the
    /// keyboard stays in the field (Enter then makes the worktree).
    ///
    /// # Parameters
    /// - `name`: the branch.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn pick_base(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.new_form else {
            return;
        };
        // Order matters: the memory comes first, so the edit and focus events of the lines below see a choice made.
        form.base_clicked = Some(name.clone());
        form.base_open = false;
        form.problem = None;
        if let Some(input) = form.base.clone() {
            input.update(cx, |state, cx| state.set_value(name, window, cx));
            self.focus_input(&input, window, cx);
        }
        cx.notify();
    }

    /// A click inside the base field opens the list again (the field may already have the keyboard, which gives no
    /// focus event).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn open_base_list(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.new_form
            && !form.base_open
        {
            form.base_open = true;
            cx.notify();
        }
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
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.info_pop.clone() {
            Some(InfoPop::NewSpace { .. }) => self.create_space_here(window, cx),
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
            .and_then(|m| m.workspace(space))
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
                let filter = self.make_input(t("desktop.menu.branches.search"), window, cx);
                first = Some(branch.clone());
                form.branch = Some(branch);
                form.base = Some(base);
                form.parent = Some(parent);
                form.filter = Some(filter);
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

    /// Reads the repository's worktrees for the open page, and for the create page also its local branches (the new
    /// branch way tells, while typing, that a name is taken; the existing branch way lists them).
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
        let Gate::Ready { top, .. } = gate else {
            return;
        };
        let Some(asked) = identity::parse_machine_key(machine) else {
            return;
        };
        let Some(handle) = self.exec_handle(&asked) else {
            return;
        };
        let (machine, space, top) = (machine.to_owned(), space.to_owned(), top.clone());
        cx.spawn(async move |this, cx| {
            let folder = top;
            let (listed, branches) = cx
                .background_executor()
                .spawn(async move {
                    let listed = git::list_worktrees(handle.as_ref(), &asked, &folder).ok();
                    let branches = (page == MenuPage::Create)
                        .then(|| git::list_branches(handle.as_ref(), &asked, &folder).ok())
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
        // Whether it is another machine comes from the machine, not from its key (this computer's key is not empty).
        session::shell_argv(self.scratch, launch_is_remote(&self.model.world, machine))
    }

    /// The header page's button: opens a shell in the typed folder (the machine's home when it is empty) as a new
    /// workspace.
    ///
    /// A `~` at the start of the folder is the machine's home (see `with_home`).
    ///
    /// # Parameters
    /// - `window`: the window (the machine may be asked for its home folder).
    /// - `cx`: the view context.
    fn create_space_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        let commander = form.commander;
        if let Some(form) = &mut self.new_form {
            form.busy = true;
            form.problem = None;
        }
        cx.notify();
        let asked = machine.clone();
        self.with_home(&asked, folder, window, cx, move |app, folder, _, cx| {
            let Ok(folder) = folder else {
                // `~` needs the machine's home; without it the person types the full path.
                app.settle(
                    |pop| matches!(pop, InfoPop::NewSpace { machine: m } if *m == machine),
                    Some(Problem::StartFailed(
                        "the home folder of this machine could not be read".to_owned(),
                    )),
                    cx,
                );
                return;
            };
            // The id is made here, because a commander is remembered with its space. With one, the space's first terminal
            // is the commander itself, so it sits in the first tab group.
            let space = session::fresh_id("sp");
            let local = can_set_up_on(&app.model.world, &machine);
            let argv = if commander {
                commander::start_argv(local)
            } else {
                app.shell_for(&machine)
            };
            let launch = Launch {
                argv,
                machine: machine.clone(),
                cwd: (!folder.is_empty()).then_some(folder),
                labels: session::labels_in(&space, &session::fresh_id("tb")),
            };
            app.launch_terminal(launch, cx, move |app, result, cx| {
                if commander && result.is_ok() {
                    app.store
                        .set_commander(&machine, &space, true, store::now_secs());
                    app.flush_store();
                }
                let problem = result.err().map(Problem::StartFailed);
                app.settle(
                    |pop| matches!(pop, InfoPop::NewSpace { machine: m } if *m == machine),
                    problem,
                    cx,
                );
            });
        });
    }

    /// Starts a program as a new tab group of a workspace, in the workspace's folder, and closes the menu.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `argv`: the program; empty means the machine's own shell.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The id of the new tab group.
    fn start_in_space(
        &mut self,
        machine: &str,
        space: &str,
        argv: Vec<String>,
        cx: &mut Context<Self>,
    ) -> String {
        let cwd = self
            .model
            .machine(machine)
            .and_then(|m| m.workspace(space))
            .map(space_folder)
            .filter(|f| !f.is_empty());
        // The workspace's folder is only a convenience (see `default_folder`).
        let cwd = self.default_folder(machine, cwd);
        let tab = session::fresh_id("tb");
        let launch = Launch {
            machine: machine.to_owned(),
            argv,
            cwd,
            // The workspace's own id with a new tab id: the core shows it as one more tab group of that workspace.
            labels: session::labels_in(space, &tab),
        };
        self.close_pop(cx);
        self.launch_terminal(launch, cx, |app, result, cx| {
            if let Err(why) = result {
                app.set_status(format!("new terminal: {why}"), cx);
            }
        });
        tab
    }

    /// Starts the commander of a space in a new first tab group and remembers that the space has one. On this computer
    /// the setup runs first and installs what is missing after a yes (see [`commander::start_argv`]). A commander that
    /// was there before goes on with its conversation.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `cx`: the view context.
    pub(super) fn start_commander(&mut self, machine: &str, space: &str, cx: &mut Context<Self>) {
        let local = can_set_up_on(&self.model.world, machine);
        let now = store::now_secs();
        self.store.set_commander(machine, space, true, now);
        let tab = self.start_in_space(machine, space, commander::start_argv(local), cx);
        self.store
            .put_tab_first(machine, space, workspaces::tab_key(&tab), now);
        self.flush_store();
        cx.notify();
    }

    /// Takes the commander of a space away: its terminal is closed and the card stops asking for it. The agents it
    /// started stay, and so does its conversation.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `cx`: the view context.
    fn remove_commander(&mut self, machine: &str, space: &str, cx: &mut Context<Self>) {
        // The one that runs, else the setup that is still asking or installing.
        let pane = self.commander_of(machine, space).or_else(|| {
            self.model
                .machine(machine)
                .and_then(|m| commander::on_its_way(m, space))
        });
        if self
            .store
            .set_commander(machine, space, false, store::now_secs())
        {
            self.flush_store();
        }
        if let Some(pane) = pane {
            self.close_pane(pane, cx);
        }
        self.close_pop(cx);
        cx.notify();
    }

    /// The commander's rows of the card menu: go to it, start it or set it up, and take it away.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `found`: what the check of the machine found; `None` while it is not known.
    /// - `cx`: the view context.
    fn commander_rows(
        &self,
        machine: &str,
        space: &str,
        found: Option<&[&'static agents::Agent]>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // A setup or a `dgrm` that has not claimed the space yet: a second start would only be refused.
        let starting = self
            .model
            .machine(machine)
            .is_some_and(|m| commander::on_its_way(m, space).is_some());
        let local = can_set_up_on(&self.model.world, machine);
        let pane = self.commander_of(machine, space);
        let found = found.filter(|_| !starting);
        let mut rows = Vec::new();
        let start = |label: SharedString, cx: &mut Context<Self>| {
            let (machine, space) = (machine.to_owned(), space.to_owned());
            self.menu_row(
                "menu-commander",
                Some(RowIcon::Commander),
                label,
                true,
                move |this, _, cx| this.start_commander(&machine, &space, cx),
                cx,
            )
            .into_any_element()
        };
        match commander::offer(pane, found, local, space) {
            commander::Offer::Open(pane) => rows.push(
                self.menu_row(
                    "menu-commander",
                    Some(RowIcon::Commander),
                    t("desktop.menu.commander.open"),
                    true,
                    move |this, _, cx| {
                        this.close_pop(cx);
                        this.model.select_pane(&pane);
                        this.focus_pending = true;
                        this.ensure_attached(cx);
                        cx.notify();
                    },
                    cx,
                )
                .into_any_element(),
            ),
            commander::Offer::Start => rows.push(start(t("desktop.menu.commander.start"), cx)),
            commander::Offer::Install(lacks) => {
                rows.push(start(t("desktop.menu.commander.setup"), cx));
                let text = tf("desktop.menu.commander.missing %@", &[&lacks.join(", ")]);
                rows.push(self.note(text).px_0p5().into_any_element());
            }
            commander::Offer::Unsupported => rows.push(
                self.note(t("desktop.menu.commander.unsupported"))
                    .px_0p5()
                    .into_any_element(),
            ),
            commander::Offer::Nothing => {}
        }
        if self.store.has_commander(machine, space) {
            let (machine, space) = (machine.to_owned(), space.to_owned());
            rows.push(
                self.menu_row(
                    "menu-commander-remove",
                    Some(RowIcon::Plain(IconName::Close)),
                    t("desktop.menu.commander.remove"),
                    true,
                    move |this, _, cx| this.remove_commander(&machine, &space, cx),
                    cx,
                )
                .into_any_element(),
            );
        }
        rows
    }

    /// The switch of the header page that makes the new space's first terminal its commander, with what that needs.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `on`: how the switch stands.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// Nothing for a machine on which no program can be run (a Rex server).
    fn commander_switch(
        &self,
        machine: &str,
        on: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.exec_handle(&identity::parse_machine_key(machine)?)?;
        let local = can_set_up_on(&self.model.world, machine);
        // On this computer the setup installs what is missing, so the switch is never off limits there; another machine
        // must have both programs already, which is only known after the check.
        let (allowed, note) = match self.agents.known(machine) {
            Known::Ready(found) => match commander::offer(None, Some(&found), local, "") {
                commander::Offer::Start => (true, None),
                commander::Offer::Install(lacks) => (
                    true,
                    Some(tf(
                        "desktop.menu.commander.missing %@",
                        &[&lacks.join(", ")],
                    )),
                ),
                _ => (false, Some(t("desktop.menu.commander.unsupported"))),
            },
            Known::Loading => (local, Some(t("desktop.menu.loading"))),
            Known::Failed => (local, Some(t("manage.workspaceMenu.loadFailed"))),
        };
        Some(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        // The same picture as on the card, pale while the switch is off limits.
                        .child(
                            div()
                                .flex_none()
                                .opacity(if allowed { 1.0 } else { 0.5 })
                                .child(commander_icon(self.ui(f32::from(ROW_SIDE)))),
                        )
                        .child(
                            Switch::new("new-space-commander")
                                .checked(on)
                                .disabled(!allowed)
                                .label(t("desktop.commander.switch"))
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(form) = &mut this.new_form {
                                        form.commander = *checked;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .child(self.note(t("desktop.commander.switch.hint")))
                .children(note.map(|text| self.note(text)))
                .into_any_element(),
        )
    }

    /// Switches the create page to the other way and puts the keyboard in that way's first field.
    ///
    /// # Parameters
    /// - `mode`: the way to show.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn set_mode(&mut self, mode: CreateMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.new_form else {
            return;
        };
        // A running call keeps its page; the same way again changes nothing.
        if form.busy || form.mode == mode {
            return;
        }
        form.mode = mode;
        // A refusal belongs to the way it came from.
        form.problem = None;
        let input = match mode {
            CreateMode::New => form.branch.clone(),
            CreateMode::Existing => form.filter.clone(),
        };
        if let Some(input) = input {
            self.focus_input(&input, window, cx);
        }
        cx.notify();
    }

    /// A click on a free branch of the list: it becomes the one the Create button uses.
    ///
    /// # Parameters
    /// - `name`: the branch.
    /// - `cx`: the view context.
    fn pick_branch(&mut self, name: String, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.new_form {
            form.picked = Some(name);
            form.problem = None;
        }
        cx.notify();
    }

    /// The "Use it" button under a taken name: moves to the existing branch way with that branch picked and shown.
    ///
    /// # Parameters
    /// - `name`: the branch name that was typed.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn use_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.new_form else {
            return;
        };
        if form.busy {
            return;
        }
        form.mode = CreateMode::Existing;
        form.problem = None;
        form.picked = Some(name.clone());
        // The list is narrowed to the name, so the picked row is the one in sight.
        if let Some(filter) = form.filter.clone() {
            filter.update(cx, |state, cx| state.set_value(name, window, cx));
        }
        cx.notify();
    }

    /// The branch the existing-branch way would use now, from what is clicked and typed.
    ///
    /// # Parameters
    /// - `form`: the page's state.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The branch, or `None` while the list is not read or nothing is chosen.
    // TEST:menu::tests[the_existing_branch_list_filters_and_puts_the_used_ones_last]
    fn chosen_branch(form: &NewForm, cx: &Context<Self>) -> Option<String> {
        let branches = form.branches.as_ref()?;
        let trees: &[Worktree] = match &form.trees {
            Trees::Ready(list) => list,
            _ => &[],
        };
        let rows = menu::branch_rows(&Self::text_of(&form.filter, cx), branches, trees);
        menu::chosen_branch(form.picked.as_deref(), &rows).map(str::to_owned)
    }

    /// The make-a-worktree button: the first try. A typed parent folder that is missing does not end in an error line:
    /// the page asks whether to make it ([`DogrApp::ask_parent`]) and the answer starts the second try.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn create_worktree(&mut self, cx: &mut Context<Self>) {
        self.start_worktree(false, cx);
    }

    /// Checks what was chosen or typed, runs `git worktree add` on the machine and, when the worktree is there, opens
    /// a shell in it as a new workspace. A new branch also remembers which branch it started from; an existing
    /// branch has no base to remember.
    ///
    /// # Parameters
    /// - `make_parent`: the owner said yes to making the typed parent folder, so the machine makes it (and what is
    ///   missing above it) before the worktree. Never `true` on the first try: a folder is only made after the
    ///   question.
    /// - `cx`: the view context.
    // TEST:menu::tests[a_missing_parent_asks_once]
    fn start_worktree(&mut self, make_parent: bool, cx: &mut Context<Self>) {
        let Some((machine, space, MenuPage::Create)) = self.menu_state() else {
            return;
        };
        let Gate::Ready { top, branch: head } = self.gate_of(&machine, &space) else {
            return;
        };
        let Some(asked) = identity::parse_machine_key(&machine) else {
            return;
        };
        let Some(handle) = self.exec_handle(&asked) else {
            return;
        };
        let Some(form) = &self.new_form else {
            return;
        };
        // While the question shows, Enter must not start a try: only its two buttons answer.
        if form.busy || form.ask_parent.is_some() {
            return;
        }
        let existing = form.mode == CreateMode::Existing;
        // An empty field means the person's default folder of the settings (empty too: the built-in place).
        let parent = menu::effective_parent(
            &Self::text_of(&form.parent, cx),
            &self.settings.worktree_parent,
        );
        // The folder the try uses, kept for the question (the script call takes `parent`).
        let typed_parent = parent.clone();
        let (branch, base) = if existing {
            // Nothing chosen yet: the button is dim and Enter does nothing.
            let Some(branch) = Self::chosen_branch(form, cx) else {
                return;
            };
            (branch, String::new())
        } else {
            (
                Self::text_of(&form.branch, cx),
                Self::text_of(&form.base, cx),
            )
        };
        // The same rules the machine applies, checked here first so a typo does not wait for a round trip.
        let taken = !existing
            && form
                .branches
                .as_ref()
                .is_some_and(|all| all.contains(&branch));
        let invalid = if !worktree::ref_ok(&branch) {
            Some(AddError::Branch)
        } else if !base.is_empty() && !worktree::ref_ok(&base) {
            Some(AddError::Base)
        } else if !worktree::parent_ok(&parent) {
            Some(AddError::Parent)
        } else if taken {
            // A name that is a branch already is never used by a "new branch": the page offers the other way.
            Some(AddError::BranchExists)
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
        // What a new branch starts from, for the details page: the base typed, or the main checkout's own head. An
        // existing branch has no base to remember, see `open_made_worktree`.
        let started_from = (!existing).then(|| if base.is_empty() { head } else { base.clone() });
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let from = if existing {
                        Source::Existing
                    } else {
                        Source::New(&base)
                    };
                    worktree::add(handle.as_ref(), &asked, &top, &branch, from, &parent, make_parent)
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(folder) => app.open_made_worktree(machine, space, folder, started_from, cx),
                // A missing parent is a question, not an error; after a yes it is an error like any other.
                Err(error) if menu::asks_for_parent(&error, make_parent) => {
                    app.ask_parent(machine, space, typed_parent, cx);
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

    /// Turns the create page into the question "make this parent folder?", when the page that started the try is
    /// still the one on show. If it was left meanwhile the plain "missing" line goes to the status line instead, as
    /// any other late problem does ([`DogrApp::settle`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace whose menu made the try.
    /// - `parent`: the parent folder as typed.
    /// - `cx`: the view context.
    fn ask_parent(
        &mut self,
        machine: String,
        space: String,
        parent: String,
        cx: &mut Context<Self>,
    ) {
        let on_show = matches!(
            self.menu_state(),
            Some((m, s, MenuPage::Create)) if m == machine && s == space
        );
        if !on_show {
            let same = move |pop: &InfoPop| matches!(pop, InfoPop::Menu { machine: m, space: s, .. } if *m == machine && *s == space);
            self.settle(same, Some(Problem::Add(AddError::ParentMissing)), cx);
            return;
        }
        if let Some(form) = &mut self.new_form {
            form.busy = false;
            form.problem = None;
            form.ask_parent = Some(parent);
        }
        cx.notify();
    }

    /// The answer to the question "make this parent folder?".
    ///
    /// # Parameters
    /// - `make`: `true` for yes: the second try makes the folder. `false` for no: the form comes back with what was
    ///   typed, so the folder can be corrected.
    /// - `cx`: the view context.
    fn answer_parent(&mut self, make: bool, cx: &mut Context<Self>) {
        let Some(form) = &mut self.new_form else {
            return;
        };
        // No question open (a double click, a late click): nothing to answer.
        if form.ask_parent.take().is_none() {
            return;
        }
        if make {
            self.start_worktree(true, cx);
        } else {
            cx.notify();
        }
    }

    /// Opens a shell in a worktree that was just made, as a new workspace, and remembers its base branch.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace whose menu made the worktree (the menu closes when the shell is up).
    /// - `folder`: the new worktree's folder.
    /// - `base`: the branch it started from; `None` for an existing branch (nothing is kept then, and the details page
    ///   shows no base).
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
            self.flush_shared_layout(cx);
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
            .and_then(|m| menu::space_in(&m.workspaces, &path))
            .map(|s| s.space_id().to_owned());
        if let Some(id) = existing {
            // Opened from this card's menu: a worktree that is open already moves into this card.
            if self
                .store
                .set_parent(machine, &id, space, store::now_secs())
            {
                self.flush_shared_layout(cx);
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
            self.flush_shared_layout(cx);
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
            RowIcon::Commander => commander_icon(self.ui(f32::from(ROW_SIDE))),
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
    pub(super) fn section(&self, key: &'static str) -> Div {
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
    pub(super) fn problem_view(&self, problem: &Option<Problem>) -> Option<Div> {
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
            .map(|m| menu::known_folders(&m.workspaces))
            .unwrap_or_default();
        // The folders of workspaces that were closed lately, except the ones that are open (those are listed above).
        let recent = menu::recent_closed(
            self.store.closed_folders(machine),
            &folders,
            menu::RECENT_SHOWN,
        );
        // Both lists are built now, one after the other: each row's click handler needs the view context.
        let rows: Vec<AnyElement> = folders
            .into_iter()
            .enumerate()
            .map(|(i, folder)| self.folder_row(("known-folder", i), folder, cx))
            .collect();
        let recent_rows: Vec<AnyElement> = recent
            .into_iter()
            .enumerate()
            .map(|(i, folder)| self.folder_row(("closed-folder", i), folder, cx))
            .collect();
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
            // Only when something was closed lately: the section is not drawn empty.
            .children((!recent_rows.is_empty()).then(|| {
                v_flex()
                    .gap_1()
                    .child(self.section("desktop.menu.recentFolders"))
                    .child(v_flex().children(recent_rows))
            }))
            .children(self.commander_switch(machine, form.commander, cx))
            .children(self.problem_view(&form.problem))
            .child(
                h_flex().justify_end().child(
                    Button::new("new-space-go")
                        .primary()
                        .disabled(busy)
                        .label(t("manage.newSpace"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.create_space_here(window, cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    /// One folder of the header page's lists: a row that puts the folder into the input when clicked.
    ///
    /// # Parameters
    /// - `id`: the row's element id (a name and the row's number, so two lists never share one).
    /// - `folder`: the folder, shown as it is (data) and written into the input on a click.
    /// - `cx`: the view context.
    fn folder_row(
        &self,
        id: (&'static str, usize),
        folder: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fill = folder.clone();
        let hover = self.palette.hover;
        div()
            .id(id)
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
            .into_any_element()
    }

    /// Keeps, for the header page, the folders of the workspaces that left a machine's world since the last one, and
    /// forgets the folders that workspaces are in again. It must run before the new world replaces the old one (the old
    /// world says what left). A machine that cannot be reached is left alone: its list says nothing about its spaces.
    ///
    /// # Parameters
    /// - `world`: the world that is about to replace the model's.
    // TEST:menu::tests[workspaces_that_left_are_told_by_their_folders], store::tests[closed_folders_are_kept_latest_first_and_written_only_when_they_change]
    pub(super) fn note_closed(&mut self, world: &World) {
        for machine in world.machines.iter().filter(|m| m.connected()) {
            let key = machine_key(machine);
            // The first world of a machine, and one after a break in the line, have nothing to compare with.
            let left = self
                .model
                .machine(&key)
                .filter(|old| old.connected())
                .map(|old| menu::left_folders(&old.workspaces, &machine.workspaces))
                .unwrap_or_default();
            let open = menu::known_folders(&machine.workspaces);
            self.store.update_closed(&key, &left, &open);
        }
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
        // A space has at most one commander, so it is no row among the agents (see `commander_rows`).
        let (found, known) = match self.agents.known(machine) {
            Known::Ready(found) => {
                let others = commander::without_commander(&found);
                (Some(found), Known::Ready(others))
            }
            other => (None, other),
        };
        match known {
            Known::Loading => starts = starts.child(self.note(t("desktop.menu.loading")).px_0p5()),
            Known::Failed => {
                starts = starts.child(self.note(t("manage.workspaceMenu.loadFailed")).px_0p5());
            }
            Known::Ready(list) if list.is_empty() => {
                starts = starts.child(self.note(t("desktop.menu.agents.none")).px_0p5());
            }
            Known::Ready(list) => {
                // The most started agent comes first (the shell row above stays first); ties keep the check's order.
                let list = menu::agents_by_use(&list, self.store.agent_uses());
                for (i, agent) in list.iter().enumerate() {
                    let (machine, space, run) = (machine.to_owned(), space.to_owned(), agent.run);
                    let key = agent.key;
                    // The agent's name is a name, not language: shown as it is.
                    starts = starts.child(self.menu_row(
                        ("menu-agent", i),
                        programs::program_for(agent.key).map(RowIcon::Program),
                        SharedString::from(agent.name),
                        true,
                        move |this, _, cx| {
                            // Counted when it is chosen, so the next menu already lists it higher.
                            if this.store.count_agent_use(key) {
                                this.flush_store();
                            }
                            this.start_in_space(&machine, &space, agents::launch_argv(run), cx);
                        },
                        cx,
                    ));
                }
            }
        }
        // When two windows start one at the same moment, `dgrm` refuses the second and says so in its terminal.
        starts = starts.children(self.commander_rows(machine, space, found.as_deref(), cx));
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

    /// The red lines under the branch field of the new-branch way, shown when the typed name cannot start a new branch:
    /// a branch of that name exists (with a button that moves to the existing-branch way with it picked), or a work tree
    /// has it checked out (git would refuse a second one, so there is no button).
    ///
    /// # Parameters
    /// - `form`: the page's state (its branches and worktrees, once read).
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// The lines, or `None` for a free name, an empty field and a page whose lists are not read.
    // TEST:worktree::tests[a_typed_branch_is_new_existing_or_in_use] (dogr-hc, the rule behind the lines)
    fn branch_hint(&self, form: &NewForm, cx: &mut Context<Self>) -> Option<Div> {
        let p = &self.palette;
        let branches = form.branches.as_ref()?;
        let trees: &[Worktree] = match &form.trees {
            Trees::Ready(list) => list,
            _ => &[],
        };
        let typed = Self::text_of(&form.branch, cx);
        let (key, detail, can_use) = match worktree::branch_state(&typed, branches, trees) {
            BranchState::New => return None,
            BranchState::Existing => ("desktop.menu.branchExists", None, true),
            BranchState::InUse(path) => ("desktop.menu.branchInUse", Some(path), false),
        };
        let button = can_use.then(|| {
            h_flex().child(
                Button::new("branch-use")
                    .outline()
                    .small()
                    .label(t("desktop.menu.useBranch"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_branch(typed.clone(), window, cx)
                    })),
            )
        });
        Some(
            v_flex()
                .gap_1()
                .text_xs()
                .text_color(p.blocked)
                .child(t(key))
                // The folder that has the branch is data, shown as it is.
                .children(detail.map(|path| div().min_w_0().child(path)))
                .children(button),
        )
    }

    /// The two-button strip that chooses the way of the create page.
    ///
    /// # Parameters
    /// - `mode`: the way that is shown now (its button is the filled one).
    /// - `cx`: the view context.
    fn mode_strip(&self, mode: CreateMode, cx: &mut Context<Self>) -> Div {
        let button = |id: &'static str,
                      key: &'static str,
                      way: CreateMode,
                      cx: &mut Context<Self>| {
            let button = Button::new(id).small().label(t(key));
            let button = if way == mode {
                button.primary()
            } else {
                button.outline()
            };
            button.on_click(cx.listener(move |this, _, window, cx| this.set_mode(way, window, cx)))
        };
        h_flex()
            .gap_1()
            .child(button(
                "mode-new",
                "desktop.menu.mode.new",
                CreateMode::New,
                cx,
            ))
            .child(button(
                "mode-existing",
                "desktop.menu.mode.existing",
                CreateMode::Existing,
                cx,
            ))
    }

    /// The list of the existing-branch way: the branches the typed words keep, the ones a work tree has checked out
    /// last, dim and with their folder, and not to be clicked.
    ///
    /// # Parameters
    /// - `form`: the page's state (its branches and worktrees, once read).
    /// - `chosen`: the branch the Create button will use now, drawn filled.
    /// - `cx`: the view context.
    // TEST:menu::tests[the_existing_branch_list_filters_and_puts_the_used_ones_last] (the rows and the choice)
    fn branch_list(
        &self,
        form: &NewForm,
        chosen: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        if matches!(form.trees, Trees::Loading) {
            return self.note(t("desktop.menu.loading")).into_any_element();
        }
        let Some(branches) = &form.branches else {
            return self
                .note(t("manage.workspaceMenu.loadFailed"))
                .into_any_element();
        };
        let trees: &[Worktree] = match &form.trees {
            Trees::Ready(list) => list,
            _ => &[],
        };
        let rows = menu::branch_rows(&Self::text_of(&form.filter, cx), branches, trees);
        if rows.is_empty() {
            return self
                .note(t("desktop.menu.branches.none"))
                .into_any_element();
        }
        let rows = rows.into_iter().enumerate().map(|(i, (name, state))| {
            let mut row = div().id(("branch-row", i)).px_2().py_1().rounded_sm();
            let folder = match &state {
                BranchState::InUse(path) => Some(path.clone()),
                _ => None,
            };
            if folder.is_some() {
                // Taken by a work tree: shown so the person knows, but there is nothing to click.
                row = row.text_color(p.dim);
            } else {
                let pick = name.clone();
                let hover = p.hover;
                row = row.cursor_pointer().on_click(
                    cx.listener(move |this, _, _, cx| this.pick_branch(pick.clone(), cx)),
                );
                row = if chosen == Some(name.as_str()) {
                    row.bg(p.accent).text_color(p.accent_foreground)
                } else {
                    row.hover(move |s| s.bg(hover))
                };
            }
            row.child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().min_w_0().truncate().child(name))
                    .children(folder.as_ref().map(|_| {
                        div()
                            .flex_none()
                            .text_xs()
                            .child(t("desktop.menu.branches.inUse"))
                    })),
            )
            // The folder that has the branch is data, shown as it is.
            .children(folder.map(|path| div().text_xs().min_w_0().truncate().child(path)))
        });
        v_flex()
            .id("branch-list")
            .max_h(px(200.0))
            .overflow_y_scroll()
            .children(rows)
            .into_any_element()
    }

    /// The branches under the base field, as a small list to click: the local branches the typed words keep. Nothing
    /// is drawn while the list is shut, while the branches are not read, or when nothing is left to pick.
    ///
    /// # Parameters
    /// - `form`: the page's state (its branches, once read, and whether the list is open).
    /// - `cx`: the view context.
    // TEST:menu::tests[the_base_list_offers_the_branches_that_match_what_is_typed] (the rows)
    fn base_list(&self, form: &NewForm, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !form.base_open {
            return None;
        }
        let branches = form.branches.as_ref()?;
        let rows = menu::base_choices(&Self::text_of(&form.base, cx), branches);
        if rows.is_empty() {
            return None;
        }
        let p = &self.palette;
        let hover = p.hover;
        let rows =
            rows.into_iter().enumerate().map(|(i, name)| {
                let pick = name.clone();
                div()
                    .id(("base-row", i))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_base(pick.clone(), window, cx)
                    }))
                    .child(div().text_sm().min_w_0().truncate().child(name))
            });
        Some(
            v_flex()
                .id("base-list")
                .max_h(px(160.0))
                .overflow_y_scroll()
                .border_1()
                .border_color(p.border)
                .rounded_md()
                .children(rows)
                .into_any_element(),
        )
    }

    /// The base field of the new-branch way: its label, the input, and under it the list of existing branches while that
    /// is open. A click inside the input opens the list (caught before the input uses it, so the input keeps working).
    ///
    /// # Parameters
    /// - `form`: the page's state.
    /// - `cx`: the view context.
    fn base_field(&self, form: &NewForm, cx: &mut Context<Self>) -> Div {
        let list = self.base_list(form, cx);
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(self.palette.muted)
                    .child(t("manage.workspaceMenu.base")),
            )
            .children(form.base.as_ref().map(|input| {
                div()
                    .id("base-field")
                    .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.open_base_list(cx)))
                    .child(Input::new(input))
            }))
            .children(list)
    }

    /// The form that makes a worktree: a strip that chooses the way, then that way's fields.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `cx`: the view context.
    fn create_page(&self, machine: &str, space: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        let empty = NewForm::default();
        let form = self.new_form.as_ref().unwrap_or(&empty);
        // The machine said the typed parent is missing: ask before anything is made.
        if let Some(parent) = &form.ask_parent {
            return self.parent_question(parent, cx);
        }
        // The main checkout's head, and the folder a worktree goes into when the parent is left empty (the machine's
        // `~`, with this repository's folder name): the page shows both, so nothing is made in an unknown place.
        let (head, default_folder) = match self.gate_of(machine, space) {
            Gate::Ready { branch, top } => (
                Some(branch),
                Some(menu::shown_default_parent(
                    &self.settings.worktree_parent,
                    &top,
                )),
            ),
            _ => (None, None),
        };
        // The default folder under the parent field of both ways: a label, then the folder as data.
        let default_line = |p: &Palette| -> AnyElement {
            default_folder.clone().map_or_else(
                || div().into_any_element(),
                |folder| {
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(p.muted)
                        .child(t("desktop.menu.defaultFolder"))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(p.foreground)
                                .child(folder),
                        )
                        .into_any_element()
                },
            )
        };
        let existing = form.mode == CreateMode::Existing;
        // The Create button of the existing-branch way waits until a branch is chosen.
        let chosen = existing.then(|| Self::chosen_branch(form, cx)).flatten();
        let ways: Vec<AnyElement> = if existing {
            vec![
                form.filter.as_ref().map_or_else(
                    || div().into_any_element(),
                    |filter| Input::new(filter).into_any_element(),
                ),
                self.branch_list(form, chosen.as_deref(), cx),
                self.labelled("manage.workspaceMenu.parent", &form.parent)
                    .into_any_element(),
                default_line(p),
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.menu.parentForms"))
                    .into_any_element(),
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.menu.defaultParent"))
                    .into_any_element(),
            ]
        } else {
            vec![
                self.labelled("manage.workspaceMenu.branch", &form.branch)
                    .into_any_element(),
                self.branch_hint(form, cx)
                    .map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
                self.base_field(form, cx).into_any_element(),
                head.map_or_else(
                    || div().into_any_element(),
                    |branch| {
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
                            .into_any_element()
                    },
                ),
                self.labelled("manage.workspaceMenu.parent", &form.parent)
                    .into_any_element(),
                default_line(p),
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.menu.parentForms"))
                    .into_any_element(),
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("manage.workspaceMenu.defaults"))
                    .into_any_element(),
            ]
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
            .child(self.mode_strip(form.mode, cx))
            .children(ways)
            .children(self.problem_view(&form.problem))
            .child(
                h_flex().justify_end().child(
                    Button::new("worktree-create")
                        .primary()
                        .disabled(form.busy || (existing && chosen.is_none()))
                        .label(t("manage.workspaceMenu.create"))
                        .on_click(cx.listener(|this, _, _, cx| this.create_worktree(cx))),
                ),
            )
            .into_any_element()
    }

    /// The question that replaces the create page when the typed parent folder does not exist on the machine: what
    /// is asked, the folder as typed, and the two answers.
    ///
    /// # Parameters
    /// - `parent`: the parent folder as typed (data, shown as it is).
    /// - `cx`: the view context.
    // TEST:menu::tests[a_missing_parent_asks_once] (the rule for when it shows)
    fn parent_question(&self, parent: &str, cx: &mut Context<Self>) -> AnyElement {
        let p = &self.palette;
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("desktop.menu.parentAsk.title")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.menu.parentAsk.body")),
            )
            // The folder is data: shown as typed, and allowed to break when it is long.
            .child(
                div()
                    .min_w_0()
                    .text_color(p.foreground)
                    .child(parent.to_owned()),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("parent-cancel")
                            .outline()
                            .label(t("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.answer_parent(false, cx))),
                    )
                    .child(
                        Button::new("parent-make")
                            .primary()
                            .label(t("desktop.menu.parentAsk.create"))
                            .on_click(cx.listener(|this, _, _, cx| this.answer_parent(true, cx))),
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
            .map(|m| m.workspaces.as_slice())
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

/// Whether Dogr can set the commander up on a machine: it is this computer, and not a Windows one, because the setup is a POSIX
/// script (see [`commander::start_argv`]). Any other machine only runs a `dgrm` it already has.
///
/// # Parameters
/// - `world`: the machines the window knows.
/// - `machine`: the machine's key.
fn can_set_up_on(world: &World, machine: &str) -> bool {
    !cfg!(windows) && launch_is_on_this_computer(world, machine)
}
