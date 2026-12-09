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
use crate::rex_hosts::{self, RexHost, Seen};
use crate::rex_link::{self, Attempt, LinkEvent, Linked};
use crate::rex_world::{self, Slot};
use dogr_shell::live::{Live, StartOptions, Terminal};
use dogr_shell::rex::RexLive;
use dogr_shell::{Size, SizeClaim};
use std::time::Duration;

/// How long the window waits before it opens a lost or failed connection again.
const RETRY_AFTER: Duration = Duration::from_secs(15);

/// How long a new attachment may take to send the state of its terminal (the first thing a Rex terminal sends).
const STATE_WAIT: Duration = Duration::from_secs(20);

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
        // The terminals attached through the old connection end with it; they are attached again through the new one.
        self.forget_rex_terminals(id);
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
                    self.forget_rex_terminals(&host);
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

impl DogrApp {
    /// The connection and the terminal to attach for a pane of a Rex server.
    ///
    /// A Rex terminal is a block of a session, and every call on it needs the session too: the session is the workspace
    /// the pane is in (`dogr_shell::rex::mapping`: a workspace is a session, a pane is a block).
    ///
    /// # Parameters
    /// - `pane`: the pane's id.
    ///
    /// # Returns
    /// `None` while the server is not connected, or when the pane is in no workspace (a block no window shows).
    // TEST:the wiring is checked against a scratch Rex server
    fn rex_terminal(&self, pane: &PaneId) -> Option<(Arc<RexLive>, Terminal)> {
        let host = rex_hosts::host_of(&pane.0.machine)?;
        let linked = self.rex.links.get(host)?.linked.as_ref()?;
        let machine = self
            .model
            .world
            .machines
            .iter()
            .find(|m| m.id == pane.0.machine)?;
        let workspace = machine
            .workspaces
            .iter()
            .find(|w| w.tabs.iter().any(|t| t.panes.iter().any(|p| p.id == *pane)))?;
        Some((
            linked.live.clone(),
            Terminal::Rex {
                session: workspace.id.0.native.clone(),
                block: pane.0.native.clone(),
            },
        ))
    }

    /// Attaches a pane of a Rex server (the job `ensure_attached` does for the core's panes, through the server's own
    /// connection).
    ///
    /// # Parameters
    /// - `key`: the pane's key (it is already in `attaching`).
    /// - `pane`: the pane's id.
    /// - `cx`: the view context.
    pub(super) fn attach_rex_pane(&mut self, key: String, pane: PaneId, cx: &mut Context<Self>) {
        let Some((live, terminal)) = self.rex_terminal(&pane) else {
            // The server is not connected now: the next world, after it is, asks again.
            self.attaching.remove(&key);
            return;
        };
        // Asked for the size the server already gives the terminal, as for the core's terminals.
        let start = session::start_grid(self.core_grid(&key));
        cx.spawn(async move |this, cx| {
            // The calls wait on the server, so they run on the background executor.
            let result = cx
                .background_executor()
                .spawn(async move { attach_rex(live.as_ref(), &terminal, start) })
                .await;
            let _ = this.update(cx, |app, cx| match result {
                Ok((attachment, restore)) => {
                    app.attached(key, Through::Rex(restore), Ok(attachment), start, cx)
                }
                Err(why) => {
                    app.attaching.remove(&key);
                    app.set_status(format!("attach: {why}"), cx);
                }
            });
        })
        .detach();
    }

    /// The open connection of the server a Rex machine belongs to.
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    ///
    /// # Returns
    /// `None` for a machine that is not a Rex server's, or while its server is not connected.
    pub(super) fn rex_live(&self, machine: &ScopedMachineId) -> Option<Arc<RexLive>> {
        let host = rex_hosts::host_of(machine)?;
        Some(self.rex.links.get(host)?.linked.as_ref()?.live.clone())
    }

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
        self.connect_rex_host(&host, cx);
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
        self.connect_rex_host(&id, cx);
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
        self.forget_rex_terminals(&host);
        // Dropping the link ends the attempt: the connection closes (and the `ssh` under it) and its events go stale.
        self.rex.links.remove(&host);
        self.store.remove_rex_host(&host);
        let key = identity::machine_key(machine);
        self.store.forget_machine(&key);
        self.git.forget_machine(&key);
        self.flush_store();
        self.rex_changed(cx);
        true
    }

    /// Closes one terminal of a Rex server (the job `close_pane` does for the core's panes). Only that block closes:
    /// the session and the other blocks in it stay as they are.
    ///
    /// # Parameters
    /// - `pane`: the pane's id.
    /// - `cx`: the view context.
    pub(super) fn close_rex_pane(&mut self, pane: &PaneId, cx: &mut Context<Self>) {
        let Some((live, Terminal::Rex { session, block })) = self.rex_terminal(pane) else {
            return;
        };
        cx.background_executor()
            .spawn(async move {
                // A block that is already gone needs no closing; the world drops its pane when the server says so.
                let _ = live.close_block(&session, &block, CallOptions::default());
            })
            .detach();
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

/// Starts a terminal on a Rex server: a session of its own with one shell. Rex starts its own shell, so no program,
/// folder or labels are sent.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `machine`: the server's machine.
///
/// # Returns
/// The new pane's key, or the server's words.
// TEST:the wiring is checked against a scratch Rex server
pub(super) fn start_rex(live: &RexLive, machine: &ScopedMachineId) -> Result<String, String> {
    let mut options = StartOptions::new();
    options.machine = Some(machine.clone());
    match live.start(&options, CallOptions::default()) {
        Ok(Terminal::Rex { block, .. }) => {
            Ok(identity::pane_key(&PaneId::new(machine.clone(), block)))
        }
        Ok(_) => Err("the server started another kind of terminal".to_owned()),
        // The whole chain of reasons: the outer words alone are only the name of the call.
        Err(why) => Err(format!("{why:#}")),
    }
}

/// Attaches to a Rex terminal and reads the state the server sends first.
///
/// This window takes the size at once (the person is looking at it, as with the core, where the window that was active
/// last decides); the answer is dropped, because an attachment that cannot own the size still shows the terminal.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `terminal`: the terminal (session and block).
/// - `size`: the grid the attach asks for, as (columns, rows).
///
/// # Returns
/// The attachment (its first item, the state, already taken) and that state; or why not, in words that may be shown.
// TEST:the wiring is checked against a scratch Rex server
fn attach_rex(
    live: &RexLive,
    terminal: &Terminal,
    size: (u16, u16),
) -> Result<(dogr_shell::Attachment, dogr_shell::Restore), String> {
    let size = Size {
        cols: size.0,
        rows: size.1,
    };
    let mut attachment = live
        .attach(
            terminal,
            size,
            &core_io::attach_options(),
            CallOptions::default(),
        )
        .map_err(|e| e.to_string())?;
    let _ = attachment.handle().claim_size(SizeClaim::Take);
    match attachment.recv_timeout(STATE_WAIT) {
        Ok(StreamItem::Restore(state)) => Ok((attachment, state)),
        Ok(StreamItem::Ended(reason)) => Err(pump::problem_text(
            &reason,
            attachment.end_note().as_deref(),
        )
        .unwrap_or_else(|| t("desktop.rex.noState").to_string())),
        // Anything else first, a silence, or a closed stream: the server did not start the way it should.
        Ok(_) | Err(_) => Err(t("desktop.rex.noState").to_string()),
    }
}
