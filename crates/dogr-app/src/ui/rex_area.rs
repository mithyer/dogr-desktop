//! Rex servers in the window: one connection for each server of the person's list, the retries, and the one world that
//! the window shows (the core's machines first, then the servers').
//!
//! The rules of what a card says are in `crate::rex_world` and the connection and its follow-up are in
//! `crate::rex_link` (both plain data or plain threads, tested on their own). This file only wires them to the window:
//! it starts a connection for every record, takes the events they send, keeps what is known about each server
//! ([`HostLink`]), and lays the servers' machines over the core's world ([`DogrApp::with_rex`]).
//!
//! A server that cannot be reached still has its card (with the reason), is tried again every [`RETRY_AFTER`], and
//! never changes the core's machines. A server that answers with another identity than the record kept is not used at
//! all and is not retried: someone has to look at it.
use super::*;
use crate::rex_hosts::{RexHost, Seen};
use crate::rex_link::{self, Attempt, LinkEvent, Linked};
use crate::rex_world::{self, Slot};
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
            self.connect_rex_host(&id, cx);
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
    /// - `cx`: the view context.
    pub(super) fn connect_rex_host(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(host) = self.store.rex_hosts().iter().find(|h| h.id == id).cloned() else {
            return;
        };
        let attempt = self.rex.next_attempt;
        self.rex.next_attempt += 1;
        let running = rex_link::start(host, attempt, self.rex.sender.clone());
        // Replacing the link drops the old attempt and the old timer: its connection closes and its events go stale.
        self.rex.links.insert(
            id.to_owned(),
            HostLink {
                attempt,
                slot: Slot::Connecting,
                running: Some(running),
                linked: None,
                retry: None,
            },
        );
        self.rex_changed(cx);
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
                } else if let Some(link) = self.rex.links.get_mut(&host) {
                    link.slot = Slot::Live(world);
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
                    app.connect_rex_host(&wait_id, cx);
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
        // The core's world is applied again as it is: the servers are merged into it on the way (`with_rex`).
        let world = self.core_world.clone();
        self.apply_world(world, cx);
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
