//! The page that changes a workspace's folder (the "Change" button of a workspace's details window).
//!
//! It looks like the "new workspace" page: a text field with the folder, and under it the folders the workspace's panes are
//! in now, to pick from with one click. The folder is checked on the machine that owns it (`dogr_hc::folder`) before it is
//! kept. It is kept in `workspace.json` ([`crate::store::Store::set_folder_override`]) and laid over every world that
//! arrives ([`DogrApp::with_folders`]), because the layout document of the core is shared with herdr-app and Dogr never
//! writes it. What a page may accept is decided in [`crate::folder`].
//!
//! Already running terminals stay where they are; new terminals and agents of the card, the git line and the worktrees
//! of the card follow the new folder.
// TEST:folder::tests, store::tests[a_workspaces_own_folder_is_kept_and_written_only_when_it_changes], menu::tests[every_problem_has_words]
use super::*;
use crate::folder::{self, Choice, Refused};
use crate::menu::Problem;
use dogr_shell::Workspace;
use gpui_kit::component::Disableable as _;

/// What the page keeps while it is open.
pub(super) struct FolderForm {
    /// The folder field.
    pub(super) input: Entity<InputState>,
    /// What went wrong the last time Save was pressed, if anything.
    pub(super) problem: Option<Problem>,
    /// Whether the machine is being asked if the folder exists (the Save button waits).
    pub(super) busy: bool,
}

impl DogrApp {
    /// Lays the folders the person gave to workspaces over a world from the core, and remembers the core's own folders so
    /// that "use the original" can bring them back.
    ///
    /// # Parameters
    /// - `world`: the world as the core reports it.
    ///
    /// # Returns
    /// The same world with the person's folders in the spaces that have one.
    // TEST:store::tests[a_workspaces_own_folder_is_kept_and_written_only_when_it_changes]
    pub(super) fn with_folders(&mut self, mut world: World) -> World {
        self.core_folders.clear();
        for machine in &mut world.machines {
            let key = machine_key(machine);
            for space in &mut machine.workspaces {
                let space_id = space.space_id().to_owned();
                if let Some(own) = self.store.folder_override(&key, &space_id) {
                    // The core's folder is kept as text (empty when the core gave none).
                    let core = space.folder.replace(own.to_owned()).unwrap_or_default();
                    self.core_folders.insert((key.clone(), space_id), core);
                }
            }
        }
        world
    }

    /// The folder a workspace has when the person's own folder is taken away: the core's folder, else the folder of its
    /// first pane.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace.
    ///
    /// # Returns
    /// The source folder, without the owner's private display override.
    pub(super) fn original_folder(&self, machine: &str, space: &Workspace) -> String {
        let core = self
            .core_folders
            .get(&(machine.to_owned(), space.space_id().to_owned()))
            .map_or(space.folder_text(), String::as_str);
        workspaces::folder_or_pane(core, space)
    }

    /// Whether the person gave a workspace its own folder.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    pub(super) fn has_own_folder(&self, machine: &str, space: &str) -> bool {
        self.store.folder_override(machine, space).is_some()
    }

    /// Whether the folder of a workspace can be changed: the machine answers (the folder is checked there, which takes a
    /// backend that runs programs) and the space is a real one (the implicit space of terminals without labels has no
    /// folder of its own). A Rex session has no folder, and Rex runs no program for Dogr to check one (`exec_handle`).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace.
    pub(super) fn can_change_folder(&self, machine: &str, space: &Workspace) -> bool {
        !space.implicit
            && self.model.machine(machine).is_some_and(|m| m.connected())
            && identity::parse_machine_key(machine)
                .is_some_and(|id| self.exec_handle(&id).is_some())
    }

    /// The note under the folder of a workspace that has its own folder: where the core's one is.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace.
    ///
    /// # Returns
    /// The note (its words can be selected and copied); `None` when the workspace uses the core's folder.
    pub(super) fn own_folder_note(&self, machine: &str, space: &Workspace) -> Option<Div> {
        if !self.has_own_folder(machine, space.space_id()) {
            return None;
        }
        let original = self.original_folder(machine, space);
        Some(
            div()
                .text_xs()
                .text_color(self.palette.muted)
                // The folder is data: it is put into the sentence as it is.
                .child(super::spaces_area::selectable(
                    "space-folder-note",
                    tf("desktop.folder.changed", &[&original]),
                )),
        )
    }

    /// Opens the change-folder page of a workspace inside its open window: the field holds the folder now and has the
    /// keyboard.
    ///
    /// # Parameters
    /// - `pop`: the workspace's window (it is stored, on the folder page, as the open window).
    /// - `window`: the window (the input needs it).
    /// - `cx`: the view context.
    pub(super) fn open_folder_page(
        &mut self,
        pop: InfoPop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let InfoPop::Space { machine, space, .. } = &pop else {
            return;
        };
        let Some(found) = self.model.machine(machine).and_then(|m| m.workspace(space)) else {
            return;
        };
        let current = workspaces::space_folder(found);
        let original = self.original_folder(machine, found);
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(original);
            state.set_value(current, window, cx);
            state
        });
        // Enter saves, like the Save button.
        let target = pop.with_page(Page::Folder);
        cx.subscribe_in(
            &input,
            window,
            move |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_folder(&target, window, cx);
                }
            },
        )
        .detach();
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.folder_form = Some(FolderForm {
            input,
            problem: None,
            busy: false,
        });
        self.info_pop = Some(pop.with_page(Page::Folder));
        cx.notify();
    }

    /// The change-folder page.
    ///
    /// # Parameters
    /// - `pop`: the window (on its folder page).
    /// - `machine`: the machine's key.
    /// - `found`: the workspace.
    /// - `cx`: the view context.
    pub(super) fn folder_page(
        &self,
        pop: &InfoPop,
        machine: &str,
        found: &Workspace,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let form = self.folder_form.as_ref();
        let busy = form.is_some_and(|f| f.busy);
        let problem = form.and_then(|f| f.problem.clone());
        // One row for each folder a pane of the workspace is in now; a click puts it into the field.
        let rows: Vec<_> = folder::pane_folders(found)
            .into_iter()
            .enumerate()
            .map(|(i, folder)| {
                let fill = folder.clone();
                let hover = p.hover;
                div()
                    .id(("pane-folder", i))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .text_xs()
                    .min_w_0()
                    .truncate()
                    .hover(move |s| s.bg(hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.use_folder(fill.clone(), window, cx);
                    }))
                    // A folder is data: shown as it is.
                    .child(folder)
            })
            .collect();
        let original = self.original_folder(machine, found);
        let back = pop.clone();
        let save = pop.clone();
        let reset = pop.clone();
        let mut page = v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("desktop.folder.title")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.folder.hint")),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("space.details.folder")),
                    )
                    .children(form.map(|f| Input::new(&f.input))),
            );
        if !rows.is_empty() {
            page = page.child(
                v_flex()
                    .gap_1()
                    .child(self.section("desktop.folder.panes"))
                    .child(
                        v_flex()
                            .id("pane-folders")
                            .max_h(px(180.0))
                            .overflow_y_scroll()
                            .children(rows),
                    ),
            );
        }
        page = page.children(self.problem_view(&problem));
        if self.has_own_folder(machine, found.space_id()) && !original.is_empty() {
            page = page.child(
                Button::new("folder-use-original")
                    .outline()
                    .w_full()
                    .icon(IconName::Undo2)
                    .disabled(busy)
                    // The folder is data: put into the label as it is.
                    .label(tf("names.rename.useOriginal %@", &[&original]))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.keep_folder(&reset, None, window, cx);
                    })),
            );
        }
        page.child(
            h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("folder-cancel")
                        .label(t("common.cancel"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.back_to_details(&back, window, cx);
                        })),
                )
                .child(
                    Button::new("folder-save")
                        .primary()
                        .disabled(busy)
                        .label(t("machines.rename.save"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.save_folder(&save, window, cx);
                        })),
                ),
        )
        .into_any_element()
    }

    /// Puts a folder of the list into the field and gives the keyboard to it.
    ///
    /// # Parameters
    /// - `folder`: the folder.
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn use_folder(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.folder_form else {
            return;
        };
        form.problem = None;
        let input = form.input.clone();
        input.update(cx, |state, cx| state.set_value(folder, window, cx));
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Shows (or, with `None`, clears) the problem of the page.
    ///
    /// # Parameters
    /// - `problem`: what went wrong.
    /// - `cx`: the view context.
    fn set_folder_problem(&mut self, problem: Option<Problem>, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.folder_form {
            form.busy = false;
            form.problem = problem;
        }
        cx.notify();
    }

    /// Puts the machine's home folder in place of a leading `~` of a typed folder, then goes on. A folder that does not
    /// start at home goes on at once; the first `~` of a machine asks the machine for its home (an SSH machine has its
    /// own) and keeps the answer for the next ones.
    ///
    /// # Parameters
    /// - `machine`: the machine's key; the folder is a folder of that machine.
    /// - `text`: the folder as typed.
    /// - `window`: the window (the answer arrives in it).
    /// - `cx`: the view context.
    /// - `done`: called on the window's thread with the folder, expanded, or `Err(())` when the machine's home could
    ///   not be read (then `~` cannot be used and the person is asked to type the full path).
    // TEST:folder::tests[a_leading_tilde_becomes_the_home_folder] in dogr-hc (the expansion), the asking is checked in a window
    pub(super) fn with_home(
        &mut self,
        machine: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Result<String, ()>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !dogr_hc::folder::starts_at_home(&text) {
            done(self, Ok(text), window, cx);
            return;
        }
        if let Some(home) = self.homes.get(machine) {
            let expanded = dogr_hc::folder::expand_home(&text, home);
            done(self, Ok(expanded), window, cx);
            return;
        }
        let Some((handle, asked)) = identity::parse_machine_key(machine)
            .and_then(|asked| self.exec_handle(&asked).map(|handle| (handle, asked)))
        else {
            done(self, Err(()), window, cx);
            return;
        };
        let machine = machine.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let home = cx
                .background_executor()
                .spawn(async move { dogr_hc::folder::home_of(handle.as_ref(), &asked) })
                .await;
            let _ = this.update_in(cx, |app, window, cx| match home {
                Ok(home) => {
                    let expanded = dogr_hc::folder::expand_home(&text, &home);
                    app.homes.insert(machine, home);
                    done(app, Ok(expanded), window, cx);
                }
                Err(_) => done(app, Err(()), window, cx),
            });
        })
        .detach();
    }

    /// The Save button (and Enter): reads the field, asks the machine whether the folder exists, and keeps it.
    ///
    /// # Parameters
    /// - `pop`: the workspace's window (on its folder page).
    /// - `window`: the window.
    /// - `cx`: the view context.
    fn save_folder(&mut self, pop: &InfoPop, window: &mut Window, cx: &mut Context<Self>) {
        let InfoPop::Space { machine, space, .. } = pop else {
            return;
        };
        let Some(form) = &self.folder_form else {
            return;
        };
        if form.busy {
            return;
        }
        let text = form.input.read(cx).value().to_string();
        let Some(original) = self
            .model
            .machine(machine)
            .and_then(|m| m.workspace(space))
            .map(|found| self.original_folder(machine, found))
        else {
            return;
        };
        // `~` and `~/work` mean the machine's home; the rest of the page only knows absolute paths.
        let (pop, machine) = (pop.clone(), machine.clone());
        self.with_home(&machine, text, window, cx, move |app, text, window, cx| {
            // The page was left while the machine answered: nothing is kept, nothing is shown.
            if app.info_pop.as_ref() != Some(&pop) {
                return;
            }
            let Ok(text) = text else {
                app.set_folder_problem(Some(Problem::Folder(Refused::Unchecked)), cx);
                return;
            };
            match folder::parse(&text, &original) {
                Err(why) => app.set_folder_problem(Some(Problem::Folder(why)), cx),
                Ok(Choice::Original) => app.keep_folder(&pop, None, window, cx),
                Ok(Choice::Folder(folder)) => app.check_folder(&pop, folder, window, cx),
            }
        });
    }

    /// Asks the machine that owns the workspace whether the folder exists, then keeps it.
    ///
    /// # Parameters
    /// - `pop`: the workspace's window.
    /// - `folder`: the folder to keep (a plain absolute path).
    /// - `window`: the window (the answer arrives in it).
    /// - `cx`: the view context.
    fn check_folder(
        &mut self,
        pop: &InfoPop,
        folder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let InfoPop::Space { machine, .. } = pop else {
            return;
        };
        let Some((handle, on)) = identity::parse_machine_key(machine)
            .and_then(|on| self.exec_handle(&on).map(|handle| (handle, on)))
        else {
            self.set_folder_problem(Some(Problem::Folder(Refused::Unchecked)), cx);
            return;
        };
        if let Some(form) = &mut self.folder_form {
            form.busy = true;
            form.problem = None;
        }
        cx.notify();
        let pop = pop.clone();
        cx.spawn_in(window, async move |this, cx| {
            let asked = folder.clone();
            let found = cx
                .background_executor()
                .spawn(async move { dogr_hc::folder::is_directory(handle.as_ref(), &on, &asked) })
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                // The page was left while the machine answered: nothing is kept, nothing is shown.
                if app.info_pop.as_ref() != Some(&pop) {
                    return;
                }
                match found {
                    Ok(true) => app.keep_folder(&pop, Some(folder), window, cx),
                    Ok(false) => {
                        app.set_folder_problem(Some(Problem::Folder(Refused::Missing)), cx);
                    }
                    Err(_) => {
                        app.set_folder_problem(Some(Problem::Folder(Refused::Unchecked)), cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Keeps the folder of a workspace (or, with `None`, goes back to the core's) and returns to the details.
    ///
    /// # Parameters
    /// - `pop`: the workspace's window.
    /// - `folder`: the folder, or `None` for the core's own.
    /// - `window`: the window (the keyboard goes back to the pop window).
    /// - `cx`: the view context.
    fn keep_folder(
        &mut self,
        pop: &InfoPop,
        folder: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let InfoPop::Space { machine, space, .. } = pop else {
            return;
        };
        if self
            .store
            .set_folder_override(machine, space, folder.as_deref(), store::now_secs())
        {
            self.flush_store();
        }
        // The world in the model changes now, so the cards, the menus and new terminals use the folder at once; the next
        // world from the core gets the same treatment in `with_folders`.
        let key = (machine.clone(), space.clone());
        for m in &mut self.model.world.machines {
            if machine_key(m) != *machine {
                continue;
            }
            for s in m.workspaces.iter_mut().filter(|s| s.space_id() == space) {
                match &folder {
                    Some(own) => {
                        // The first change keeps the core's folder; a second one replaces only the person's.
                        let before = s.folder.replace(own.clone()).unwrap_or_default();
                        self.core_folders.entry(key.clone()).or_insert(before);
                    }
                    None => {
                        if let Some(core) = self.core_folders.remove(&key) {
                            // An empty text is the core giving no folder at all.
                            s.folder = Some(core).filter(|c| !c.is_empty());
                        }
                    }
                }
            }
        }
        // Git is asked about the new folder at once (the branch line, the worktrees under the card).
        self.refresh_git(cx);
        self.back_to_details(pop, window, cx);
    }
}
