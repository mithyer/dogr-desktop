//! The "Remove this workspace?" page of a workspace card, with its one extra choice: "Also delete the git worktree".
//!
//! The box is shown only for a card whose folder is a linked worktree (made by `git worktree add`) on a machine that can
//! run programs, and it is **off** every time the page opens: ending the programs of a card never touches the files on
//! disk unless the person ticks it. With it ticked, `git worktree remove` runs first, on the machine that owns the
//! repository (`dogr_hc::worktree::remove`), and only when git has removed the folder are the card's programs ended. Git is
//! never forced: a folder with changes, files git does not know or a lock is refused, the card and its programs stay as
//! they were, and git's own sentence is shown on the page. The branch is never deleted.
// TEST:worktree::tests[a_clean_worktree_is_removed_and_a_changed_one_is_refused, the_main_checkout_is_never_removed] (dogr-hc), menu::tests[every_problem_has_words]
use super::*;
use crate::menu::{self, Problem};
use dogr_hc::worktree::{self, RemoveError};
use dogr_shell::Workspace;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::checkbox::Checkbox;

/// What the remove page keeps while it is open.
#[derive(Default)]
pub(super) struct RemovalForm {
    /// The box "Also delete the git worktree" is ticked (off when the page opens).
    pub(super) with_worktree: bool,
    /// `git worktree remove` is running on the machine (the buttons wait).
    pub(super) busy: bool,
    /// Why the worktree was not removed, if git refused or the call failed.
    pub(super) problem: Option<Problem>,
}

impl DogrApp {
    /// The folder of the git worktree behind a workspace, when the page may offer to delete it too.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace.
    ///
    /// # Returns
    /// The top of the worktree (as git tells it), or `None` when the card is not in a linked worktree, git's facts of the
    /// folder are not known (the folder is gone, or has not been asked yet) or the machine cannot run programs.
    // TEST:worktree::tests[the_main_checkout_is_never_removed] (the machine repeats the check)
    fn removable_worktree(&self, machine: &str, space: &Workspace) -> Option<String> {
        if space.implicit {
            return None;
        }
        let id = identity::parse_machine_key(machine)?;
        self.exec_handle(&id)?;
        let facts = self.git.get(machine, &workspaces::space_folder(space))?;
        facts.is_worktree().then(|| facts.top.clone())
    }

    /// Opens the remove page of a workspace's window with the box off and nothing running.
    ///
    /// # Parameters
    /// - `pop`: the window already on its remove page (it is stored as the open window).
    /// - `cx`: the view context.
    pub(super) fn open_remove_page(&mut self, pop: InfoPop, cx: &mut Context<Self>) {
        self.removal = RemovalForm::default();
        self.info_pop = Some(pop);
        cx.notify();
    }

    /// The remove page of a workspace: the question, the box for the worktree, git's refusal if there was one, and the
    /// two buttons.
    ///
    /// # Parameters
    /// - `pop`: the window (on its remove page).
    /// - `machine`: the machine's key.
    /// - `found`: the workspace.
    /// - `cx`: the view context.
    pub(super) fn remove_page(
        &self,
        pop: &InfoPop,
        machine: &str,
        found: &Workspace,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let form = &self.removal;
        let busy = form.busy;
        let back = pop.clone();
        let machine_key = machine.to_owned();
        let space = found.space_id().to_owned();
        let offer = self.removable_worktree(machine, found).is_some();
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("space.remove.confirm.title")),
            )
            .child(div().text_color(p.muted).child(tf(
                "space.remove.confirm.message %lld",
                &[&found.pane_count()],
            )))
            .children(offer.then(|| {
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("remove-worktree")
                            .label(t("desktop.remove.worktree"))
                            .checked(form.with_worktree)
                            .disabled(busy)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.removal.with_worktree = *checked;
                                this.removal.problem = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(p.muted)
                            .child(t("desktop.remove.worktreeHint")),
                    )
            }))
            .children(self.problem_view(&form.problem))
            .children(busy.then(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.remove.working"))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("close-cancel")
                            .disabled(busy)
                            .label(t("common.cancel"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.back_to_details(&back, window, cx);
                            })),
                    )
                    .child(
                        Button::new("close-confirm")
                            .danger()
                            .disabled(busy)
                            .label(t("common.remove"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.confirm_removal(machine_key.clone(), space.clone(), cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The red button of the remove page. Without the box the card's programs end at once. With it, the worktree is
    /// removed first, and the programs end only when git has removed it, so a refusal loses nothing.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `cx`: the view context.
    fn confirm_removal(&mut self, machine: String, space: String, cx: &mut Context<Self>) {
        // A second click while git runs must not start a second removal.
        if self.removal.busy {
            return;
        }
        // The folder is read now, from the world as it is: the card may have changed since the page opened.
        let folder = self
            .model
            .machine(&machine)
            .and_then(|m| m.workspace(&space))
            .and_then(|s| self.removable_worktree(&machine, s));
        let Some(folder) = folder.filter(|_| self.removal.with_worktree) else {
            self.close_pop(cx);
            self.close_space(&machine, &space, cx);
            return;
        };
        let reached = identity::parse_machine_key(&machine)
            .and_then(|id| self.exec_handle(&id).map(|handle| (id, handle)));
        let Some((asked, handle)) = reached else {
            // The box was ticked, so a plain close would leave the worktree behind without saying so.
            self.removal.problem = Some(Problem::Remove(RemoveError::Unknown(
                t("machines.state.offline").to_string(),
            )));
            cx.notify();
            return;
        };
        self.removal.busy = true;
        self.removal.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { worktree::remove(handle.as_ref(), &asked, &folder) })
                .await;
            let _ = this.update(cx, |app, cx| app.finish_removal(machine, space, result, cx));
        })
        .detach();
    }

    /// The end of `git worktree remove` for a card: the card's programs end when the worktree is gone; a refusal stays
    /// on the page (or, when the page was left meanwhile, goes to the status line so it is not lost).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `result`: how the removal ended.
    /// - `cx`: the view context.
    fn finish_removal(
        &mut self,
        machine: String,
        space: String,
        result: Result<(), RemoveError>,
        cx: &mut Context<Self>,
    ) {
        let on_page = matches!(
            &self.info_pop,
            Some(InfoPop::Space { machine: m, space: s, page: Page::Remove }) if *m == machine && *s == space
        );
        match result {
            Ok(()) => {
                // The folder is gone, so the card goes whether or not the person is still looking at the page.
                if on_page {
                    self.close_pop(cx);
                } else {
                    self.removal = RemovalForm::default();
                }
                self.close_space(&machine, &space, cx);
            }
            Err(error) if on_page => {
                self.removal.busy = false;
                self.removal.problem = Some(Problem::Remove(error));
                cx.notify();
            }
            Err(error) => {
                self.removal = RemovalForm::default();
                let words = menu::words(&Problem::Remove(error));
                let mut text = t(words.key).to_string();
                if let Some(detail) = words.detail {
                    text = format!("{text} {detail}");
                }
                self.set_status(text, cx);
            }
        }
    }
}
