//! Rex servers in the window: one connection for each server of the person's list, the retries, and the one world that
//! the window shows (the core's machines first, then the servers').
//!
//! The rules of what a card says are in `crate::rex_world` and the connection and its follow-up are in
//! `crate::rex_link` (both plain data or plain threads, tested on their own). This file only wires them to the window:
//! it starts a connection for every record, takes the events they send, keeps what is known about each server
//! ([`HostLink`]), and lays the servers' machines over the core's world ([`DogrApp::with_rex`]).
//!
//! A server that cannot be reached still has its card (with the reason), is tried again every [`RETRY_AFTER`], and
//! never changes the core's machines. A Rex server of this computer that is not running is started (owner's decision of
//! 2026-12-14) at the moments the person can see: when the app opens, when its window comes back to the front, and
//! when they press the card's retry. The timer's retries never start one, so a server stopped on purpose stays stopped
//! while the window is open in the background. A server that answers with another identity than the record kept is not used at
//! all and is not retried: someone has to look at it.
use super::*;
use crate::rex_hosts::{self, RexHost, Seen};
use crate::rex_link::{self, Attempt, LinkEvent, Linked};
use crate::rex_world::{self, Slot};
use crate::version_note::{self, ServerNote};
use std::time::Duration;

/// How long the window waits before it opens a lost or failed connection again.
const RETRY_AFTER: Duration = Duration::from_secs(15);

/// What the window keeps for one server of the list.
pub(super) struct HostLink {
    /// The number of the newest attempt. An event of an older one is dropped.
    attempt: u64,
    /// What is known about the server now; the card is drawn from it.
    slot: Slot,
    /// The running attempt (its thread follows the world after the connection is open); dropping it ends the connection.
    running: Option<Attempt>,
    /// The open connection, for the calls of terminals and layouts (the next steps of the Rex work).
    linked: Option<Linked>,
    /// The timer of the next try after a failure.
    retry: Option<Task<()>>,
    /// When the newest attempt started (the window coming back to the front leaves a fresh attempt alone).
    started: std::time::Instant,
}

/// Every server's link and the channel their threads report on.
pub(super) struct RexState {
    /// By the id of the record ([`RexHost::id`]).
    links: HashMap<String, HostLink>,
    /// The number the next attempt gets (it only grows, so a stale event can never be taken for a new one).
    next_attempt: u64,
    /// Where the threads send their events.
    sender: async_channel::Sender<LinkEvent>,
    /// The other end; taken by the task that reads it ([`DogrApp::start_rex`]).
    receiver: Option<async_channel::Receiver<LinkEvent>>,
    /// Keeps the reading task alive.
    _task: Option<Task<()>>,
}

impl RexState {
    /// A state with no connection yet.
    pub(super) fn new() -> RexState {
        let (sender, receiver) = async_channel::unbounded();
        RexState {
            links: HashMap::new(),
            next_attempt: 1,
            sender,
            receiver: Some(receiver),
            _task: None,
        }
    }
}

impl DogrApp {
    /// Opens the connection of every server of the list and starts reading what they report. Call it once, after the
    /// core is known (a window with no core shows the install page and no servers).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn start_rex(&mut self, cx: &mut Context<Self>) {
        let Some(receiver) = self.rex.receiver.take() else {
            return;
        };
        self.rex._task = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                if this.update(cx, |app, cx| app.rex_event(event, cx)).is_err() {
                    return;
                }
            }
        }));
        let ids: Vec<String> = self
            .store
            .rex_hosts()
            .iter()
            .map(|host| host.id.clone())
            .collect();
        for id in ids {
            // The app is opening: a Rex server of this computer that is not running is started now.
            self.connect_rex_host(&id, true, cx);
        }
        // No connection may be left behind when the window goes: the ones that run `ssh` would keep its process.
        cx.on_app_quit(|this, _| {
            this.rex.links.clear();
            async {}
        })
        .detach();
    }

    /// Opens the connection of one server, replacing what it had (a retry, or a server that was just added).
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `revive`: whether a Rex server of this computer that is not running may be started (the app opening, the
    ///   window coming back to the front, the person's own retry); the timer's retries pass `false`.
    /// - `cx`: the view context.
    pub(super) fn connect_rex_host(&mut self, id: &str, revive: bool, cx: &mut Context<Self>) {
        let Some(host) = self.store.rex_hosts().iter().find(|h| h.id == id).cloned() else {
            return;
        };
        let attempt = self.rex.next_attempt;
        self.rex.next_attempt += 1;
        // The terminals attached through the old connection end with it; they are attached again through the new one.
        self.handles.remove(&rex_hosts::connection_of(id));
        self.forget_rex_terminals(id);
        let running = rex_link::start(host, attempt, revive, self.rex.sender.clone());
        // Replacing the link drops the old attempt and the old timer: its connection closes and its events go stale.
        self.rex.links.insert(
            id.to_owned(),
            HostLink {
                attempt,
                slot: Slot::Connecting,
                running: Some(running),
                linked: None,
                retry: None,
                started: std::time::Instant::now(),
            },
        );
        self.rex_changed(cx);
    }

    /// Starts watching the window: tracks whether it is in front (so unseen marks and notifications pause looking
    /// while the window is in the background, and clear shown panes when it comes back) and retries connections that
    /// were lost meanwhile ([`DogrApp::rex_foreground`], and [`DogrApp::dgrn_foreground`] for the dogr-backend cores).
    /// Call it once, when the window is made.
    ///
    /// # Parameters
    /// - `window`: the window to watch.
    /// - `cx`: the view context.
    pub fn watch_foreground(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.window_active = window.is_window_active();
        self._foreground = Some(cx.observe_window_activation(window, |app, window, cx| {
            let active = window.is_window_active();
            let changed = app.window_active != active;
            app.window_active = active;
            if active {
                app.rex_foreground(cx);
                app.dgrn_foreground(cx);
            }
            if changed {
                // Redraw when focus changes so returning to the front clears shown panes (and starts their idle fade)
                // and leaving the front stops treating the chosen pane as looked at.
                cx.notify();
            }
        }));
    }

    /// The window came back to the front: every server that is lost or could not be reached is opened again now (and a
    /// Rex server of this computer that is not running is started), instead of the person waiting for the timer. A
    /// server whose connection is open is left alone: its follow-up already knows when the line breaks.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:rex_world::tests[coming_back_retries_only_a_failed_server_after_a_gap]; the wiring is checked against a scratch Rex server
    pub(super) fn rex_foreground(&mut self, cx: &mut Context<Self>) {
        let due: Vec<String> = self
            .rex
            .links
            .iter()
            .filter(|(_, link)| rex_world::retry_on_return(&link.slot, link.started.elapsed()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            self.connect_rex_host(&id, true, cx);
        }
    }

    /// Takes one report of a connection thread.
    ///
    /// # Parameters
    /// - `event`: what the thread reported.
    /// - `cx`: the view context.
    // TEST:rex_world::tests (what a card says in each state); the wiring is checked against a scratch Rex server
    fn rex_event(&mut self, event: LinkEvent, cx: &mut Context<Self>) {
        let (host, attempt) = match &event {
            LinkEvent::Linked { host, attempt, .. }
            | LinkEvent::Failed { host, attempt, .. }
            | LinkEvent::World { host, attempt, .. }
            | LinkEvent::Lost { host, attempt, .. } => (host.clone(), *attempt),
        };
        // A report of an attempt that was replaced (or of a server that was removed) says nothing about the link now.
        if self
            .rex
            .links
            .get(&host)
            .is_none_or(|link| link.attempt != attempt)
        {
            return;
        }
        match event {
            LinkEvent::Linked { linked, world, .. } => {
                // The first connection keeps the server's identity; a later one must find the same one.
                let seen = self.store.note_rex_host_id(&host, &linked.facts.host_id);
                self.flush_store();
                if seen == Some(Seen::Other) {
                    let name = self.rex_host_name(&host);
                    if let Some(link) = self.rex.links.get_mut(&host) {
                        // Nothing of the other server is used, and it is not tried again by itself.
                        link.running = None;
                        link.linked = None;
                        link.slot =
                            Slot::Other(tf("desktop.rex.otherServer", &[&name]).to_string());
                    }
                    self.handles.remove(&rex_hosts::connection_of(&host));
                    self.forget_rex_terminals(&host);
                } else if let Some(link) = self.rex.links.get_mut(&host) {
                    link.slot = Slot::Live(world);
                    // The server's handle joins the core's: from now on its panes are asked the same way.
                    self.handles
                        .insert(rex_hosts::connection_of(&host), linked.live.clone());
                    link.linked = Some(linked);
                }
            }
            LinkEvent::World { world, .. } => {
                if let Some(link) = self.rex.links.get_mut(&host) {
                    link.slot = Slot::Live(world);
                }
            }
            LinkEvent::Failed { why, .. } | LinkEvent::Lost { why, .. } => {
                if let Some(link) = self.rex.links.get_mut(&host) {
                    link.running = None;
                    link.linked = None;
                    link.slot = Slot::Failed(why);
                }
                self.handles.remove(&rex_hosts::connection_of(&host));
                self.forget_rex_terminals(&host);
                self.retry_rex_later(&host, attempt, cx);
            }
        }
        self.rex_changed(cx);
    }

    /// Opens the connection again after [`RETRY_AFTER`], unless something replaced it in the meantime.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `attempt`: the attempt that failed; a newer one (the person's own retry) cancels this timer.
    /// - `cx`: the view context.
    fn retry_rex_later(&mut self, id: &str, attempt: u64, cx: &mut Context<Self>) {
        let id = id.to_owned();
        let wait_id = id.clone();
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY_AFTER).await;
            let _ = this.update(cx, |app, cx| {
                let current = app
                    .rex
                    .links
                    .get(&wait_id)
                    .is_some_and(|link| link.attempt == attempt);
                if current {
                    // The timer never starts a server: one that was stopped on purpose stays stopped.
                    app.connect_rex_host(&wait_id, false, cx);
                }
            });
        });
        if let Some(link) = self.rex.links.get_mut(&id) {
            link.retry = Some(timer);
        }
    }

    /// The name of a server's record, for texts.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    fn rex_host_name(&self, id: &str) -> String {
        self.store
            .rex_hosts()
            .iter()
            .find(|host| host.id == id)
            .map(|host| host.name.clone())
            .unwrap_or_default()
    }

    /// Lays the world out again because a server's state changed.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn rex_changed(&mut self, cx: &mut Context<Self>) {
        // The cores' worlds are applied again as they are: the servers are merged into them on the way (`with_rex`).
        self.apply_world(cx);
        cx.notify();
    }

    /// Puts the servers' machines after the core's (see `crate::rex_world::merged`). A server with no link yet is shown
    /// as connecting, so the first frame already has its card.
    ///
    /// # Parameters
    /// - `world`: the core's world.
    ///
    /// # Returns
    /// The world the window shows.
    pub(super) fn with_rex(&self, world: World) -> World {
        let connecting = Slot::Connecting;
        let servers: Vec<(&RexHost, &Slot)> = self
            .store
            .rex_hosts()
            .iter()
            .map(|host| {
                let slot = self
                    .rex
                    .links
                    .get(&host.id)
                    .map_or(&connecting, |link| &link.slot);
                (host, slot)
            })
            .collect();
        rex_world::merged(&world, &servers)
    }
}

impl DogrApp {
    /// The Rex servers whose open connection says they are older than the version the library was tested with, for the
    /// settings page. A server that is not connected has no version to compare and is not listed.
    ///
    /// # Returns
    /// One note for each older server, in the order of the person's list.
    pub(super) fn older_servers(&self) -> Vec<ServerNote> {
        let open: Vec<(String, dogr_shell::BackendInfo)> = self
            .store
            .rex_hosts()
            .iter()
            .filter_map(|host| {
                let handle = self.handles.get(&host.connection_id())?;
                Some((host.name.clone(), handle.info()))
            })
            .collect();
        version_note::notes_for(&open)
    }
}

impl DogrApp {
    /// Opens a Rex machine's connection again now: the person's retry, instead of the timer's.
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the machine is a Rex server's and the work is done here; `false` for any other machine.
    pub(super) fn reconnect_rex_machine(
        &mut self,
        machine: &ScopedMachineId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(host) = rex_hosts::host_of(machine).map(str::to_owned) else {
            return false;
        };
        // The person pressed retry: they want it connected, so a missing local server is started.
        self.connect_rex_host(&host, true, cx);
        true
    }

    /// Keeps a Rex server the person just added and connects to it (the add page made the record, and checked that its
    /// endpoint is new).
    ///
    /// # Parameters
    /// - `host`: the new record.
    /// - `cx`: the view context.
    // TEST:rex_hosts::tests[a_new_host_is_named_and_checked_against_the_list]; the wiring is checked against a scratch Rex server
    pub(super) fn add_rex_host(&mut self, host: RexHost, cx: &mut Context<Self>) {
        let id = host.id.clone();
        if !self.store.add_rex_host(host) {
            return;
        }
        self.flush_store();
        self.connect_rex_host(&id, true, cx);
    }

    /// Removes a Rex server from the list: its record, its connection and everything the window kept for its machine.
    /// The terminals keep running on the server.
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the machine is a Rex server's and the work is done here; `false` for any other machine.
    pub(super) fn remove_rex_machine(
        &mut self,
        machine: &ScopedMachineId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(host) = rex_hosts::host_of(machine).map(str::to_owned) else {
            return false;
        };
        self.handles.remove(&rex_hosts::connection_of(&host));
        self.forget_rex_terminals(&host);
        // Dropping the link ends the attempt: the connection closes (and the `ssh` under it) and its events go stale.
        self.rex.links.remove(&host);
        self.store.remove_rex_host(&host);
        let key = identity::machine_key(machine);
        self.store.forget_machine(&key);
        self.git.forget_machine(&key);
        self.gone.forget_machine(&key);
        self.flush_store();
        self.rex_changed(cx);
        true
    }

    /// Lets go of the terminals that were attached through a server's connection (it was replaced or lost): dropping a
    /// pane leaves its terminal, and the next `ensure_attached` attaches the panes again through the new connection.
    ///
    /// # Parameters
    /// - `host`: the server record's id.
    fn forget_rex_terminals(&mut self, host: &str) {
        let of_host = |key: &String| {
            identity::parse_pane_key(key)
                .is_some_and(|pane| rex_hosts::host_of(&pane.0.machine) == Some(host))
        };
        self.panes.retain(|key, _| !of_host(key));
        self.attaching.retain(|key| !of_host(key));
    }
}
