//! Cards that hold no terminal: the wiring between the world that arrives, the store and the window.
//!
//! When the last terminal of a workspace is closed (or its shell ends), the core's world no longer lists the space. The
//! person decided (2026-12-09) that the card must stay, as a Rex session does on its server. This file puts the card back
//! into every world that arrives (an empty space with the folder Dogr remembered), so it shows its worktrees, if any, and
//! its plus menu can start a terminal in it again. What to keep and what to let go is decided in [`crate::hollow`]; the
//! memory is [`crate::store::Store::set_hollow`]. A card goes when the person removes it from its details window
//! ([`DogrApp::drop_hollow`], or [`DogrApp::close_space`] for a card that still had terminals) or when a terminal of the
//! same space comes back.
// TEST:hollow::tests, store::tests[a_hollow_card_is_kept_and_written_only_when_it_changes], workspaces::tests[a_main_card_may_hold_only_worktrees, a_card_kept_without_a_terminal_is_drawn_empty]
use super::*;
use crate::hollow;
use dogr_hc::facts::folder_name;
use dogr_shell::{Workspace, WorkspaceId};

impl DogrApp {
    /// Lays the cards that are kept without a terminal over a world from the core. It must run before the new world
    /// replaces the old one (the old world says which spaces had terminals) and before [`DogrApp::with_folders`].
    ///
    /// # Parameters
    /// - `world`: the world as the core reports it.
    ///
    /// # Returns
    /// The same world with an empty space for each card that is kept; a machine that cannot be reached is left alone.
    // TEST:hollow::tests[closing_the_last_pane_keeps_the_card, a_card_closed_on_purpose_goes, an_empty_world_keeps_every_card]
    pub(super) fn with_hollow(&mut self, mut world: World) -> World {
        let now = store::now_secs();
        for machine in &mut world.machines {
            if !machine.connected() {
                continue;
            }
            let key = machine_key(machine);
            let marked = self.store.hollow_spaces(&key);
            // The spaces of the previous world that had a terminal: the ones that may have just lost their last one. A
            // private folder override is only a display preference, so the core's own folder is what is remembered; a
            // space the core gave no folder (made by a terminal with labels only) falls back to its first pane's folder,
            // as the card's git line does. A space with no folder cannot start anything, and an implicit space (a
            // terminal with no workspace label) is no card the person can start again, so neither is kept.
            let hosts: Vec<hollow::Host> = self
                .model
                .machine(&key)
                .map(|old| {
                    old.workspaces
                        .iter()
                        .filter(|space| !space.tabs.is_empty() && !space.implicit)
                        .map(|space| hollow::Host {
                            id: space.space_id().to_owned(),
                            folder: workspaces::folder_or_pane(
                                &self.original_folder(&key, space),
                                space,
                            ),
                        })
                        .filter(|host| !host.folder.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            let alive: HashSet<&str> = machine
                .workspaces
                .iter()
                .map(WorkspaceView::space_id)
                .collect();
            // The cards the person is removing right now: their last terminal going is not "closed", it is "removed".
            let leaving: HashSet<&str> = self
                .leaving
                .iter()
                .filter(|(m, _)| *m == key)
                .map(|(_, space)| space.as_str())
                .collect();
            let plan = hollow::plan(&hosts, &marked, &alive, &leaving);
            // A removal is done once its space has left the world: the note is not needed any more (and a space of the
            // same id that comes back later is an ordinary card).
            let gone: Vec<(String, String)> = self
                .leaving
                .iter()
                .filter(|(m, space)| *m == key && !alive.contains(space.as_str()))
                .cloned()
                .collect();
            for id in &plan.clear {
                self.store.set_hollow(&key, id, None, now);
            }
            for (id, folder) in plan.keep {
                self.store.set_hollow(&key, &id, Some(&folder), now);
                // A kept card has no terminal, so the core's world has no space for it: an empty one stands in.
                // It is named by nobody (`name: None`), so its label is the folder's own name.
                machine.workspaces.push(Workspace {
                    id: WorkspaceId::new(machine.id.clone(), id),
                    name: None,
                    label: folder_name(&folder),
                    implicit: false,
                    folder: Some(folder),
                    tabs: Vec::new(),
                });
            }
            for note in gone {
                self.leaving.remove(&note);
            }
        }
        world
    }

    /// Lets go of a card that is kept without a terminal (its "Remove" does this: there is no terminal to end). Its
    /// worktrees, if it has any, stay as cards of their own.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `cx`: the view context.
    pub(super) fn drop_hollow(&mut self, machine: &str, space: &str, cx: &mut Context<Self>) {
        self.drop_hollow_with(machine, space, true, cx);
    }

    /// Lets go of a hollow card, optionally recording its folder in the "recently closed" list.
    ///
    /// Manual removals pass `record_closed = true`; automatic cleanup of deleted, un-restorable worktrees passes
    /// `record_closed = false` so nonexistent folders do not pollute "recently closed".
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `record_closed`: whether to note the removed card's folder in the "recently closed" list.
    /// - `cx`: the view context.
    pub(super) fn drop_hollow_with(
        &mut self,
        machine: &str,
        space: &str,
        record_closed: bool,
        cx: &mut Context<Self>,
    ) {
        self.store
            .set_hollow(machine, space, None, store::now_secs());
        // The empty space leaves the world at once; the next world does not bring it back because the memory is gone.
        let mut world = self.model.world.clone();
        for m in world
            .machines
            .iter_mut()
            .filter(|m| machine_key(m) == machine)
        {
            m.workspaces
                .retain(|s| !(s.space_id() == space && s.tabs.is_empty()));
        }
        if record_closed {
            // The card is closed for good: its folder goes to the "recently closed" list of the new workspace page.
            self.note_closed(&world);
        }
        self.model.apply(world);
        self.flush_shared_layout(cx);
        cx.notify();
    }
}
