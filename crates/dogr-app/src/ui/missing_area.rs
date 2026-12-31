//! The card of a linked worktree whose folder was deleted outside Dogr (for example by `git worktree remove` in a terminal).
//!
//! Such a card used to turn into a first-level card, because git stopped answering for its folder. Now the app
//!
//! - remembers every linked worktree it sees ([`DogrApp::remember_worktrees`], into `workspace.json`);
//! - asks the machine once in a while whether the remembered folder still exists, whether its branch still exists, and
//!   where the main checkout lives (including git submodules) ([`DogrApp::refresh_gone`]; the rules are in
//!   `crate::missing`);
//! - automatically cleans up empty ("No panes") missing worktree cards when the machine confirms there is no branch
//!   left to restore from (branch deleted or detached head, with `common_dir` still present)
//!   ([`DogrApp::clean_unrestorable_missing`]);
//! - draws remaining cards whose folder is gone grey, inside their main checkout's card as before, and answers a click
//!   on them with one question ([`DogrApp::missing_page`]): restore the worktree from its branch, remove the card, or
//!   cancel and keep it for now.
//!
//! Restoring runs `git worktree add <old folder> <branch>` on the machine (`dogr_hc::worktree::restore`); nothing is forced,
//! and a refusal (the branch is gone, another work tree has it) is shown on the page with git's own sentence. Removing the
//! card ends its panes like any other removal; the branch and every other file stay as they are.
// TEST:missing::tests (crate::missing), worktree::tests[a_deleted_worktree_is_made_again_from_its_branch, a_restore_is_refused_when_the_branch_is_gone_or_taken] (dogr-hc), workspaces::tests[a_deleted_worktree_keeps_its_place_and_is_marked_missing]
use super::*;
use crate::menu::{self, Problem};
use crate::missing;
use dogr_hc::worktree::{self, AddError};
use dogr_shell::Workspace;
use gpui_kit::component::Disableable as _;
use std::time::Instant;

/// What the page of a missing worktree keeps while it is open (or while a restore runs in the background).
#[derive(Default)]
pub(super) struct RestoreForm {
    /// `git worktree add` is running on the machine (the buttons wait).
    pub(super) busy: bool,
    /// The `(machine_key, space_id)` currently running `git worktree add`, so auto-cleanup never drops it mid-restore.
    pub(super) target: Option<(String, String)>,
    /// Why the worktree was not restored, if git refused or the call failed.
    pub(super) problem: Option<Problem>,
}

impl DogrApp {
    /// Asks every connected machine, for each space whose remembered worktree git no longer answers for, whether that
    /// folder still exists, whether its branch still exists, and where its main checkout lives. One round per machine
    /// runs at a time, and its answer cleans up empty un-restorable cards and redraws the column.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:missing::tests[a_fresh_answer_is_not_asked_again, one_round_runs_per_machine, auto_clean_picks_only_empty_unrestorable_missing_worktrees]
    pub(super) fn refresh_gone(&mut self, cx: &mut Context<Self>) {
        // Clean up any card that just lost its last pane while already known to be un-restorable.
        self.clean_unrestorable_missing(cx);
        let now = Instant::now();
        for machine in &self.model.world.machines {
            // A backend that runs no program for us (a Rex server) has nothing to ask.
            let Some(handle) = self.exec_handle(&machine.id) else {
                continue;
            };
            if !machine.connected() {
                continue;
            }
            let key = machine_key(machine).to_owned();
            let candidates = missing::candidates(machine, &key, &self.store, &|f| {
                self.git.get(&key, f).cloned()
            });
            self.gone.retain(&key, &candidates);
            let due = self.gone.due(&key, &candidates, now);
            // One round at a time per machine: `begin` says no while the last one runs.
            if due.is_empty() || !self.gone.begin(&key) {
                continue;
            }
            let on = machine.id.clone();
            cx.spawn(async move |this, cx| {
                let answers = cx
                    .background_executor()
                    .spawn(async move {
                        due.into_iter()
                            .map(|candidate| {
                                // Only a clear probe answer updates the state; a failed call is `None` (unknown).
                                let probe = worktree::probe_missing(
                                    handle.as_ref(),
                                    &on,
                                    &candidate.top,
                                    &candidate.common_dir,
                                    candidate.branch_to_check(),
                                )
                                .ok();
                                (candidate, probe)
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    app.gone.finish(&key, &answers, Instant::now());
                    app.clean_unrestorable_missing(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Automatically removes empty ("No panes") missing worktree cards whose repository confirmed there is no branch
    /// left to restore from (branch deleted or detached head, with `common_dir` still present).
    ///
    /// Live panes are never closed automatically, and nonexistent folders are not added to "recently closed".
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:missing::tests[auto_clean_picks_only_empty_unrestorable_missing_worktrees]
    fn clean_unrestorable_missing(&mut self, cx: &mut Context<Self>) {
        let mut doomed: Vec<(String, String)> = Vec::new();
        for machine in &self.model.world.machines {
            if !machine.connected() {
                continue;
            }
            let key = machine_key(machine).to_owned();
            let restoring = self
                .restoring
                .target
                .as_ref()
                .filter(|(m, _)| *m == key)
                .map(|(_, s)| s.as_str());
            for space in missing::auto_cleanable(machine, &key, &self.store, &self.gone, restoring)
            {
                doomed.push((key.clone(), space));
            }
        }
        if doomed.is_empty() {
            return;
        }
        let now = store::now_secs();
        for (machine, space) in doomed {
            let pop_on_card = matches!(
                &self.info_pop,
                Some(InfoPop::Space { machine: m, space: s, .. }) if *m == machine && *s == space
            );
            if pop_on_card {
                self.close_pop(cx);
            }
            self.store.set_worktree_memory(&machine, &space, None, now);
            self.gone.forget(&machine, &space);
            self.drop_hollow_with(&machine, &space, false, cx);
        }
    }

    /// Writes down, for the machine with this key, which of its spaces git now says are linked worktrees (and clears the
    /// note of a space that is a main checkout now), so that a card survives its folder being deleted.
    ///
    /// # Parameters
    /// - `key`: the machine's key.
    // TEST:missing::tests[a_git_answer_makes_or_clears_the_memory]
    pub(super) fn remember_worktrees(&mut self, key: &str) {
        let Some(machine) = self.model.machine(key) else {
            return;
        };
        let found = missing::memories(machine, &|f| self.git.get(key, f).cloned());
        let now = store::now_secs();
        let mut changed = false;
        for (space, memory) in found {
            changed |= self.store.set_worktree_memory(key, &space, memory, now);
        }
        if changed {
            self.flush_store();
        }
    }

    /// Opens the question of a missing worktree's card.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the card's space id.
    /// - `anchor`: where the card's header was drawn.
    /// - `window`: the window.
    /// - `cx`: the view context.
    pub(super) fn open_missing_page(
        &mut self,
        machine: &str,
        space: &str,
        anchor: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.restoring.busy {
            self.restoring = RestoreForm::default();
        }
        let pop = InfoPop::Space {
            machine: machine.to_owned(),
            space: space.to_owned(),
            page: Page::Missing,
        };
        self.open_info(pop, anchor, window, cx);
    }

    /// The page of a worktree whose folder is gone: what happened, what Dogr remembers of it, git's refusal if a restore
    /// was refused, and the three answers.
    ///
    /// # Parameters
    /// - `pop`: the window (on its missing page).
    /// - `machine`: the machine's key.
    /// - `found`: the workspace.
    /// - `cx`: the view context.
    pub(super) fn missing_page(
        &self,
        _pop: &InfoPop,
        machine: &str,
        found: &Workspace,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &self.palette;
        let form = &self.restoring;
        let busy = form.busy;
        let memory = self.store.worktree_memory(machine, found.space_id());
        let panes = found.pane_count();
        let branch_gone = self.gone.is_branch_gone(machine, found.space_id());
        // The main checkout is where `git worktree add` runs (supports both normal repos and git submodules); without
        // it or without a live branch a restore cannot be tried.
        let restorable = memory.and_then(|m| {
            if branch_gone || m.detached || m.branch.is_empty() {
                return None;
            }
            let main = missing::resolve_main_checkout(
                self.model.machine(machine),
                machine,
                found.space_id(),
                m,
                &self.gone,
                &|f| self.git.get(machine, f).cloned(),
            )?;
            Some((main, m.branch.clone(), m.top.clone()))
        });
        let why_not = match (memory, &restorable) {
            (Some(m), None) if m.detached => Some("desktop.missing.detached"),
            (_, None) if branch_gone => Some("desktop.missing.branchGone"),
            (_, None) => Some("desktop.missing.noMain"),
            _ => None,
        };
        let message_key = if panes > 0 {
            "desktop.missing.message"
        } else {
            "desktop.missing.messageEmpty"
        };
        let restore_key = machine.to_owned();
        let restore_space = found.space_id().to_owned();
        let delete_key = machine.to_owned();
        let delete_space = found.space_id().to_owned();
        let mut rows = Vec::new();
        if let Some(memory) = memory {
            rows.push(super::spaces_area::info_text_row(
                p,
                t("worktree.details.folder"),
                memory.top.clone(),
            ));
            if !memory.detached {
                rows.push(super::spaces_area::info_text_row(
                    p,
                    t("pane.details.branch"),
                    memory.branch.clone(),
                ));
            }
        }
        v_flex()
            .gap_3()
            .p_4()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("desktop.missing.title")),
            )
            .child(div().text_color(p.muted).child(t(message_key)))
            .children(rows)
            .children(why_not.map(|key| div().text_xs().text_color(p.muted).child(t(key))))
            .children(restorable.is_some().then(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.missing.restoreHint"))
            }))
            .children((panes > 0).then(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(tf("desktop.missing.deleteHint %lld", &[&panes]))
            }))
            .children(self.problem_view(&form.problem))
            .children(busy.then(|| {
                div()
                    .text_xs()
                    .text_color(p.muted)
                    .child(t("desktop.missing.restoring"))
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    // Cancel keeps the card as it is (grey): nothing is touched.
                    .child(
                        Button::new("missing-cancel")
                            .disabled(busy)
                            .label(t("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_pop(cx))),
                    )
                    .child(
                        Button::new("missing-delete")
                            .danger()
                            .disabled(busy)
                            .label(t("desktop.missing.delete"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_missing(&delete_key, &delete_space, cx);
                            })),
                    )
                    .child(
                        Button::new("missing-restore")
                            .primary()
                            .disabled(busy || restorable.is_none())
                            .label(t("desktop.missing.restore"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.restore_missing(
                                    restore_key.clone(),
                                    restore_space.clone(),
                                    cx,
                                );
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The "Remove card" button: forgets what was remembered of the worktree and ends the card's panes. The branch and
    /// every other file stay as they are (the folder is gone already).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `cx`: the view context.
    fn delete_missing(&mut self, machine: &str, space: &str, cx: &mut Context<Self>) {
        // A second click while a restore runs must not remove the card under it.
        if self.restoring.busy {
            return;
        }
        self.close_pop(cx);
        // Forgotten first: a card that is not a worktree any more must not come back grey after its panes are gone.
        if self
            .store
            .set_worktree_memory(machine, space, None, store::now_secs())
        {
            self.flush_store();
        }
        self.gone.forget(machine, space);
        self.close_space(machine, space, cx);
    }

    /// The "Restore from branch" button: makes the worktree again on the machine, in its old folder, from its branch.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `cx`: the view context.
    // TEST:worktree::tests[a_deleted_worktree_is_made_again_from_its_branch] (dogr-hc)
    fn restore_missing(&mut self, machine: String, space: String, cx: &mut Context<Self>) {
        // A second click while git runs must not start a second restore.
        if self.restoring.busy {
            return;
        }
        let remembered = self
            .store
            .worktree_memory(&machine, &space)
            .filter(|m| !m.detached && !m.branch.is_empty())
            .cloned();
        let Some(memory) = remembered else {
            return;
        };
        let Some(main) = missing::resolve_main_checkout(
            self.model.machine(&machine),
            &machine,
            &space,
            &memory,
            &self.gone,
            &|f| self.git.get(&machine, f).cloned(),
        ) else {
            return;
        };
        let reached = identity::parse_machine_key(&machine)
            .and_then(|id| self.exec_handle(&id).map(|handle| (id, handle)));
        let Some((asked, handle)) = reached else {
            self.restoring.problem = Some(Problem::Add(AddError::Unknown(
                t("machines.state.offline").to_string(),
            )));
            cx.notify();
            return;
        };
        self.restoring.busy = true;
        self.restoring.target = Some((machine.clone(), space.clone()));
        self.restoring.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    worktree::restore(handle.as_ref(), &asked, &main, &memory.branch, &memory.top)
                })
                .await;
            let _ = this.update(cx, |app, cx| app.finish_restore(machine, space, result, cx));
        })
        .detach();
    }

    /// The end of the restore: on success the card is whole again (the next round of git facts shows it as before); a
    /// refusal stays on the page, or, when the page was left meanwhile, goes to the status line so it is not lost.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id.
    /// - `result`: the worktree's folder, or why it was not made again.
    /// - `cx`: the view context.
    fn finish_restore(
        &mut self,
        machine: String,
        space: String,
        result: Result<String, AddError>,
        cx: &mut Context<Self>,
    ) {
        let on_page = matches!(
            &self.info_pop,
            Some(InfoPop::Space { machine: m, space: s, page: Page::Missing }) if *m == machine && *s == space
        );
        match result {
            Ok(folder) => {
                self.restoring = RestoreForm::default();
                if on_page {
                    self.close_pop(cx);
                }
                // Ask again at once, so the card stops being grey without waiting for the next round.
                self.gone.forget(&machine, &space);
                self.git.forget_folder(&machine, &folder);
                self.refresh_git(cx);
                self.refresh_gone(cx);
            }
            Err(error) if on_page => {
                self.restoring.busy = false;
                self.restoring.target = None;
                self.restoring.problem = Some(Problem::Add(error));
                cx.notify();
            }
            Err(error) => {
                self.restoring = RestoreForm::default();
                let words = menu::words(&Problem::Add(error));
                let mut text = t(words.key).to_string();
                if let Some(detail) = words.detail {
                    text = format!("{text} {detail}");
                }
                self.set_status(text, cx);
            }
        }
    }
}
