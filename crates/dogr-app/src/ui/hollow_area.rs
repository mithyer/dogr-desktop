//! Main cards that hold only worktrees: the wiring between the world that arrives, the store and the window.
//!
//! When the last terminal of a main checkout's card is closed while worktree cards hang in it, the core's world no longer
//! lists the space. This file puts the card back (an empty space with the folder Dogr remembered) so that the worktrees
//! stay inside it. What to keep and what to let go is decided in [`crate::hollow`]; the memory is
//! [`crate::store::Store::set_hollow`]. A card that only holds worktrees can be removed from its details window, which
//! lets the worktrees out to the first level.
// TEST:hollow::tests, store::tests[a_hollow_card_is_kept_and_written_only_when_it_changes], workspaces::tests[a_main_card_may_hold_only_worktrees]
use super::*;
use crate::hollow;
use dogr_hc::facts::folder_name;
use dogr_shell::{Workspace, WorkspaceId};

impl DogrApp {
    /// Lays the cards that are kept for their worktrees over a world from the core. It must run before the new world
    /// replaces the old one (the old world says which cards held worktrees) and before [`DogrApp::with_folders`].
    ///
    /// # Parameters
    /// - `world`: the world as the core reports it.
    ///
    /// # Returns
    /// The same world with an empty space for each card that is kept; a machine that cannot be reached is left alone.
    // TEST:hollow::tests[closing_the_last_pane_keeps_the_card_while_a_worktree_is_left, the_last_worktree_going_lets_the_card_go]
    pub(super) fn with_hollow(&mut self, mut world: World) -> World {
        let now = store::now_secs();
        for machine in &mut world.machines {
            if !machine.connected() {
                continue;
            }
            let key = machine_key(machine);
            // The previous world of this machine: which cards held worktrees, which spaces it had, and whether git has
            // answered about all its folders (an absent card is only real then).
            let (mut hosts, old_spaces, settled) = match self.model.machine(&key) {
                Some(old) => (
                    hollow::hosts(&self.machine_cards(old, false)),
                    old.workspaces
                        .iter()
                        .map(|s| s.space_id().to_owned())
                        .collect::<HashSet<_>>(),
                    workspaces::folders_on_screen(old)
                        .iter()
                        .all(|f| self.git.answered(&key, f)),
                ),
                None => (Vec::new(), HashSet::new(), true),
            };
            let marked = self.store.hollow_spaces(&key);
            // A peer's removal wins over the last frame; a stale empty card cannot recreate itself.
            let previous = self.model.machine(&key);
            hosts.retain_mut(|host| {
                if let Some((_, folder)) = marked.iter().find(|(id, _)| *id == host.id) {
                    host.folder.clone_from(folder);
                    return true;
                }
                let Some(space) = previous.and_then(|old| {
                    old.workspaces
                        .iter()
                        .find(|space| space.space_id() == host.id && !space.tabs.is_empty())
                }) else {
                    return false;
                };
                // A private folder override is only a display preference, not the shared empty parent's path.
                host.folder = self.original_folder(&key, space);
                !host.folder.is_empty()
            });
            // A newly connected client already has the explicit links, even before Git has identified the children.
            for (id, folder) in &marked {
                let children: Vec<_> = machine
                    .workspaces
                    .iter()
                    .filter(|space| self.store.parent(&key, space.space_id()) == Some(id.as_str()))
                    .map(|space| space.space_id().to_owned())
                    .collect();
                if children.is_empty() {
                    continue;
                }
                if let Some(host) = hosts.iter_mut().find(|host| host.id == *id) {
                    host.children.extend(children);
                } else {
                    hosts.push(hollow::Host {
                        id: id.clone(),
                        folder: folder.clone(),
                        children,
                    });
                }
            }
            let plan = {
                let old: HashSet<&str> = old_spaces.iter().map(String::as_str).collect();
                let alive: HashSet<&str> = machine
                    .workspaces
                    .iter()
                    .map(WorkspaceView::space_id)
                    .collect();
                hollow::plan(&hosts, &marked, &old, &alive, settled)
            };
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
        }
        world
    }

    /// Lets go of a card that is kept only for its worktrees (its "Remove" does this: there is no terminal to end). The
    /// worktrees stay, as cards of their own.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the space's id.
    /// - `cx`: the view context.
    pub(super) fn drop_hollow(&mut self, machine: &str, space: &str, cx: &mut Context<Self>) {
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
        // The card is closed for good: its folder goes to the "recently closed" list of the new workspace page.
        self.note_closed(&world);
        self.model.apply(world);
        self.flush_shared_layout(cx);
        cx.notify();
    }
}
