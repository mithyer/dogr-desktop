//! Editing the layout of a Rex window from the window: split, swap places, move a divider, and a new window in a session.
//!
//! A Rex server owns the layout. The window does not write its own tree for a Rex tab; it asks the server (the calls
//! are in `crate::layout_io`), and the new layout comes back through the watch, where `settle_splits` copies it into the
//! window's own tree ([`crate::rex_layout::tree_of`]). Between a gesture and the answer the window shows what it expects
//! (a divider that follows the pointer, a swap seen at once); a [`Hold`] keeps the copy from putting the old layout back
//! over that until the server agrees or the wait is over.
//!
//! The rules (the tree of a tab, the name of a divider's border, the end of a wait) are plain data in
//! `crate::rex_layout`; this file only wires them to the window.
use super::*;
use crate::rex_layout::{self, Hold};
use crate::split;
use crate::store::{SplitDir, SplitNode};
use dogr_shell::live::Terminal;
use std::time::Instant;

/// A divider of a Rex tab that the pointer is moving.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RexDrag {
    /// The machine's key.
    machine: String,
    /// The tab's layout key ([`store::splits_key`]).
    tab: String,
    /// The way to the split the divider belongs to.
    path: split::Path,
}

/// What the window keeps while it edits the layout of Rex tabs.
#[derive(Default)]
pub(super) struct RexEdit {
    /// The layouts the window expects, by (machine key, tab layout key), until the server shows them.
    holds: HashMap<(String, String), Hold>,
    /// The divider being moved, if it belongs to a Rex tab: its share is sent when the drag is over.
    drag: Option<RexDrag>,
}

impl RexEdit {
    /// Whether the window is waiting for the server to show a layout it expects for a tab.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's layout key.
    /// - `server`: the server's tree of the tab now, fitted to the tab's panes.
    /// - `now`: the time of the check.
    ///
    /// # Returns
    /// `true` while the expectation stands; an expectation that is over is dropped here.
    // TEST:rex_layout::tests[a_hold_ends_when_the_server_agrees_or_after_its_life]
    pub(super) fn waiting(
        &mut self,
        machine: &str,
        tab: &str,
        server: Option<&SplitNode>,
        now: Instant,
    ) -> bool {
        let key = (machine.to_owned(), tab.to_owned());
        match self.holds.get(&key) {
            Some(hold) if !hold.over(server, now) => true,
            Some(_) => {
                self.holds.remove(&key);
                false
            }
            None => false,
        }
    }
}

impl DogrApp {
    /// Whether the backend of a machine (by key) arranges its terminals itself, so that a split, a swap or a divider is a
    /// call to it and the layout drawn is the one it reports (a Rex server). Asked of the open connection, not of the
    /// backend's name (see [`backend::Handles::arranges`]).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    ///
    /// # Returns
    /// `false` for an unknown machine and while its connection is not open.
    pub(super) fn backend_arranges(&self, machine: &str) -> bool {
        self.model
            .machine(machine)
            .is_some_and(|m| self.handles.arranges(&m.id))
    }

    /// The server's own tree of a tab (the tiled layer the watch listed), not fitted to anything.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's layout key ([`store::splits_key`]).
    fn rex_server_tree(&self, machine: &str, tab: &str) -> Option<SplitNode> {
        self.model
            .machine(machine)?
            .workspaces
            .iter()
            .flat_map(|s| s.tabs.iter().map(move |t| (s, t)))
            .find(|(s, t)| store::splits_key(s.space_id(), t.tab_id()) == tab)
            .and_then(|(_, t)| rex_layout::tree_of(t))
    }

    /// Starts expecting a layout for a Rex tab: the window's own picture stands until the server shows the same.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's layout key.
    /// - `expected`: the layout the window now shows.
    pub(super) fn rex_expect(&mut self, machine: &str, tab: &str, expected: SplitNode) {
        self.rex_edit.holds.insert(
            (machine.to_owned(), tab.to_owned()),
            Hold::new(expected, Instant::now()),
        );
    }

    /// Gives up the expectation for a tab and lays the server's layout over the window's again (a call failed).
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's layout key.
    fn rex_forget_expected(&mut self, machine: &str, tab: &str) {
        self.rex_edit
            .holds
            .remove(&(machine.to_owned(), tab.to_owned()));
        self.settle_splits();
    }

    /// Remembers that the divider the pointer moves belongs to a Rex tab (its share is sent when the drag ends), and
    /// keeps the window's picture standing while it moves.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's layout key.
    /// - `path`: the way to the split the divider belongs to.
    /// - `tree`: the layout the pointer made.
    pub(super) fn rex_divider_moved(
        &mut self,
        machine: &str,
        tab: &str,
        path: &split::Path,
        tree: &SplitNode,
    ) {
        if !self.backend_arranges(machine) {
            return;
        }
        self.rex_expect(machine, tab, tree.clone());
        self.rex_edit.drag = Some(RexDrag {
            machine: machine.to_owned(),
            tab: tab.to_owned(),
            path: path.clone(),
        });
    }

    /// The pointer let go of a divider of a Rex tab: asks the server for the share the divider ended with.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn rex_finish_divider(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.rex_edit.drag.take() else {
            return;
        };
        let local = self
            .store
            .splits(&drag.machine, &drag.tab)
            .and_then(|tree| rex_layout::border_at(tree, &drag.path));
        let server = self.rex_server_tree(&drag.machine, &drag.tab);
        // The server can only find a border whose two panes are both in its own tree (a pane that just came or went
        // leaves the drag without an answer; the next world puts the server's layout back).
        let Some(border) = local.filter(|b| server.as_ref().is_some_and(|tree| b.is_in(tree)))
        else {
            self.rex_forget_expected(&drag.machine, &drag.tab);
            return;
        };
        let (Some((handle, before)), Some((_, after))) = (
            self.layout_terminal(&border.before),
            self.layout_terminal(&border.after),
        ) else {
            self.rex_forget_expected(&drag.machine, &drag.tab);
            return;
        };
        let (machine, tab) = (drag.machine, drag.tab);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::layout_io::resize_split(handle.as_ref(), &before, &after, &border)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(why) = result {
                    app.rex_forget_expected(&machine, &tab);
                    app.set_status(format!("resize: {why}"), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The handle and the terminal of a pane whose backend arranges its terminals itself.
    ///
    /// # Parameters
    /// - `key`: the pane's key.
    ///
    /// # Returns
    /// `None` for a pane whose connection is not open, that is in no workspace, or whose backend does not answer the
    /// layout command (the window then writes the layout itself).
    fn layout_terminal(&self, key: &str) -> Option<(backend::Handle, Terminal)> {
        let pane = identity::parse_pane_key(key)?;
        self.handles
            .terminal(&self.model.world, &pane)
            .filter(|(handle, _)| crate::layout_io::can_edit(handle.as_ref()))
    }

    /// The split buttons of a Rex pane: the server starts a terminal next to the focused one and puts it in the layout.
    ///
    /// # Parameters
    /// - `focus`: the focused pane's key.
    /// - `dir`: right (side by side) or down (one above the other).
    /// - `cx`: the view context.
    // TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
    pub(super) fn rex_split(&mut self, focus: &str, dir: SplitDir, cx: &mut Context<Self>) {
        let Some(pane) = identity::parse_pane_key(focus) else {
            return;
        };
        let Some((handle, anchor)) = self.layout_terminal(focus) else {
            self.set_status(t("desktop.rex.notConnected").to_string(), cx);
            return;
        };
        let machine = pane.0.machine;
        let machine_key = identity::machine_key(&machine);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::layout_io::split_terminal(handle.as_ref(), &machine, &anchor, dir)
                })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(new) => {
                    // The world that lists the new block chooses it, as for any terminal that was just started.
                    app.made_here(&new, cx);
                    app.pending_select = Some((machine_key, new));
                    app.resolve_pending(cx);
                }
                Err(why) => app.set_status(format!("split: {why}"), cx),
            });
        })
        .detach();
    }

    /// Two panes of a Rex tab swap places: the window shows it at once and asks the server to do the same.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `tab`: the tab's layout key.
    /// - `source`: the pane the swap started from.
    /// - `target`: the pane that was clicked.
    /// - `swapped`: the tab's layout after the swap.
    /// - `cx`: the view context.
    // TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
    pub(super) fn rex_swap(
        &mut self,
        machine: &str,
        tab: &str,
        source: &str,
        target: &str,
        swapped: SplitNode,
        cx: &mut Context<Self>,
    ) {
        let (Some((handle, first)), Some((_, second))) =
            (self.layout_terminal(source), self.layout_terminal(target))
        else {
            return;
        };
        self.rex_expect(machine, tab, swapped);
        let (machine, tab) = (machine.to_owned(), tab.to_owned());
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        crate::layout_io::swap_terminals(handle.as_ref(), &first, &second)
                    })
                    .await;
            let _ = this.update(cx, |app, cx| {
                if let Err(why) = result {
                    app.rex_forget_expected(&machine, &tab);
                    app.set_status(format!("swap: {why}"), cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The plus of a Rex session's card: opens a new window in the session, with one shell in it.
    ///
    /// # Parameters
    /// - `machine`: the machine's key.
    /// - `space`: the workspace's id (the session).
    /// - `cx`: the view context.
    // TEST:tests/rex_live.rs[rex_layout_edits_go_through_the_window_calls] (needs a scratch Rex server, run with --ignored)
    pub(super) fn rex_new_window(&mut self, machine: String, space: &str, cx: &mut Context<Self>) {
        let Some(id) = identity::parse_machine_key(&machine) else {
            return;
        };
        // Any terminal of the workspace names the session the window is added to.
        let member = self
            .model
            .machine(&machine)
            .and_then(|m| m.workspace(space))
            .and_then(|w| w.panes().next().map(PaneView::key));
        let Some((handle, member)) = member.and_then(|key| self.layout_terminal(&key)) else {
            self.set_status(t("desktop.rex.notConnected").to_string(), cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn({
                        let id = id.clone();
                        async move {
                            crate::layout_io::new_window_terminal(handle.as_ref(), &id, &member)
                        }
                    })
                    .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(new) => {
                    app.made_here(&new, cx);
                    app.pending_select = Some((machine, new));
                    app.resolve_pending(cx);
                }
                Err(why) => app.set_status(format!("new window: {why}"), cx),
            });
        })
        .detach();
    }
}
