//! dogr-backend cores in the window: one connection for each core of the person's list, the retries, and the one world
//! that the window shows (herdr-core's machines first, then the Rex servers', then the cores').
//!
//! The rules of what a card says are in `crate::dgrn_world` and the connection and its follow-up are in
//! `crate::dgrn_link` (plain data or plain threads, tested on their own). This file only wires them to the window, the
//! same way `ui/rex_area.rs` does for Rex servers: it starts a connection for every record, takes the events they send,
//! keeps what is known about each core ([`HostLink`]), and lays the cores' machines over the world ([`DogrApp::with_dgrn`]).
//!
//! A core is a local session of `dgrn`, so a core that cannot be reached is not a different computer: its card carries the
//! reason and the connection is tried again every [`RETRY_AFTER`], and when the window comes back to the front. The
//! timer's retries and the foreground's retries are the same here, because nothing is started by them: `dgrn connect`
//! starts the core's session itself, as the person opens it on purpose.
//!
//! Unlike a Rex server, a core also has layout documents (the workspaces' shared names and folders, the records of what
//! each window showed). They are kept per link and joined with herdr-core's by [`DogrApp::all_documents`], so the store
//! and the "seen" marks read every core the same way.
use super::*;
use crate::add_panel::ThroughCore;
use crate::dgrn_hosts::{self, DgrnHost};
use crate::dgrn_link::{self, Attempt, LinkEvent, Linked};
use crate::dgrn_world;
use crate::rex_world::{self, Slot};
use crate::version_note::{self, ServerNote};
use std::borrow::Cow;
use std::time::Duration;

/// How long the window waits before it opens a lost or failed connection again.
const RETRY_AFTER: Duration = Duration::from_secs(15);

/// What the window keeps for one core of the list.
pub(super) struct HostLink {
    /// The number of the newest attempt. An event of an older one is dropped.
    attempt: u64,
    /// What is known about the core now; the card is drawn from it.
    slot: Slot,
    /// The running attempt (its thread follows the world after the connection is open); dropping it ends the connection.
    running: Option<Attempt>,
    /// The open connection, for refreshing its follow-up after a write.
    linked: Option<Linked>,
    /// The core's newest documents (its machines' layouts), joined with herdr-core's by [`DogrApp::all_documents`].
    documents: Option<DocumentSnapshot>,
    /// The timer of the next try after a failure.
    retry: Option<Task<()>>,
    /// When the newest attempt started (the window coming back to the front leaves a fresh attempt alone).
    started: std::time::Instant,
}

/// Every core's link and the channel their threads report on.
pub(super) struct DgrnState {
    /// By the id of the record ([`DgrnHost::id`]).
    links: HashMap<String, HostLink>,
    /// The number the next attempt gets (it only grows, so a stale event can never be taken for a new one).
    next_attempt: u64,
    /// Where the threads send their events.
    sender: async_channel::Sender<LinkEvent>,
    /// The other end; taken by the task that reads it ([`DogrApp::start_dgrn`]).
    receiver: Option<async_channel::Receiver<LinkEvent>>,
    /// Keeps the reading task alive.
    _task: Option<Task<()>>,
}

impl DgrnState {
    /// A state with no connection yet.
    pub(super) fn new() -> DgrnState {
        let (sender, receiver) = async_channel::unbounded();
        DgrnState {
            links: HashMap::new(),
            next_attempt: 1,
            sender,
            receiver: Some(receiver),
            _task: None,
        }
    }
}

impl DogrApp {
    /// Opens the connection of every core of the list and starts reading what they report. Call it once, after the
    /// window knows its first world (a window with no herdr-core shows the install page and no cores).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn start_dgrn(&mut self, cx: &mut Context<Self>) {
        let Some(receiver) = self.dgrn.receiver.take() else {
            return;
        };
        self.dgrn._task = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                if this
                    .update(cx, |app, cx| app.dgrn_event(event, cx))
                    .is_err()
                {
                    return;
                }
            }
        }));
        let ids: Vec<String> = self
            .store
            .dgrn_hosts()
            .iter()
            .map(|host| host.id.clone())
            .collect();
        for id in ids {
            self.connect_dgrn_host(&id, cx);
        }
        // No connection may be left behind when the window goes: each one holds a `dgrn connect` process.
        cx.on_app_quit(|this, _| {
            this.dgrn.links.clear();
            async {}
        })
        .detach();
    }

    /// Opens the connection of one core, replacing what it had (a retry, or a core that was just added).
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `cx`: the view context.
    pub(super) fn connect_dgrn_host(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(host) = self.store.dgrn_hosts().iter().find(|h| h.id == id).cloned() else {
            return;
        };
        let attempt = self.dgrn.next_attempt;
        self.dgrn.next_attempt += 1;
        // The terminals attached through the old connection end with it; they are attached again through the new one.
        self.handles.remove(&dgrn_hosts::connection_of(id));
        self.forget_dgrn_terminals(id);
        let running = dgrn_link::start(host, attempt, self.dgrn.sender.clone());
        // Replacing the link drops the old attempt and the old timer: its connection closes and its events go stale.
        self.dgrn.links.insert(
            id.to_owned(),
            HostLink {
                attempt,
                slot: Slot::Connecting,
                running: Some(running),
                linked: None,
                documents: None,
                retry: None,
                started: std::time::Instant::now(),
            },
        );
        self.dgrn_changed(cx);
    }

    /// The window came back to the front: every core that is lost or could not be reached is opened again now, instead of
    /// the person waiting for the timer. A core whose connection is open is left alone: its follow-up already knows when
    /// the line breaks.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    // TEST:rex_world::tests[coming_back_retries_only_a_failed_server_after_a_gap]; the wiring is checked against a scratch dogr-backend session
    pub(super) fn dgrn_foreground(&mut self, cx: &mut Context<Self>) {
        let due: Vec<String> = self
            .dgrn
            .links
            .iter()
            .filter(|(_, link)| rex_world::retry_on_return(&link.slot, link.started.elapsed()))
            .map(|(id, _)| id.clone())
            .collect();
        for id in due {
            self.connect_dgrn_host(&id, cx);
        }
    }

    /// Takes one report of a connection thread.
    ///
    /// # Parameters
    /// - `event`: what the thread reported.
    /// - `cx`: the view context.
    // TEST:dgrn_world::tests (what a card says in each state); the wiring is checked against a scratch dogr-backend session
    fn dgrn_event(&mut self, event: LinkEvent, cx: &mut Context<Self>) {
        let (host, attempt) = match &event {
            LinkEvent::Linked { host, attempt, .. }
            | LinkEvent::Failed { host, attempt, .. }
            | LinkEvent::World { host, attempt, .. }
            | LinkEvent::Documents { host, attempt, .. }
            | LinkEvent::Lost { host, attempt, .. } => (host.clone(), *attempt),
        };
        // A report of an attempt that was replaced (or of a core that was removed) says nothing about the link now.
        if self
            .dgrn
            .links
            .get(&host)
            .is_none_or(|link| link.attempt != attempt)
        {
            return;
        }
        match event {
            LinkEvent::Linked {
                linked,
                world,
                documents,
                ..
            } => {
                // A local core's computer id is adopted when it changes (a core made again gets a new one); the card of the
                // core then takes the new key at the next world.
                if !linked.host_id.is_empty()
                    && self.store.note_dgrn_host_id(&host, &linked.host_id)
                {
                    self.flush_store();
                }
                if let Some(link) = self.dgrn.links.get_mut(&host) {
                    link.slot = Slot::Live(world);
                    link.documents = Some(documents);
                    // The core's handle joins the others: from now on its panes are asked the same way.
                    self.handles
                        .insert(dgrn_hosts::connection_of(&host), linked.live.clone());
                    link.linked = Some(linked);
                }
            }
            LinkEvent::World { world, .. } => {
                if let Some(link) = self.dgrn.links.get_mut(&host) {
                    link.slot = Slot::Live(world);
                }
            }
            LinkEvent::Documents { documents, .. } => {
                if let Some(link) = self.dgrn.links.get_mut(&host) {
                    link.documents = Some(documents);
                }
            }
            LinkEvent::Failed { why, .. } | LinkEvent::Lost { why, .. } => {
                if let Some(link) = self.dgrn.links.get_mut(&host) {
                    link.running = None;
                    link.linked = None;
                    link.documents = None;
                    link.slot = Slot::Failed(why);
                }
                self.handles.remove(&dgrn_hosts::connection_of(&host));
                self.forget_dgrn_terminals(&host);
                self.retry_dgrn_later(&host, attempt, cx);
            }
        }
        self.dgrn_changed(cx);
    }

    /// Opens the connection again after [`RETRY_AFTER`], unless something replaced it in the meantime.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `attempt`: the attempt that failed; a newer one (the person's own retry) cancels this timer.
    /// - `cx`: the view context.
    fn retry_dgrn_later(&mut self, id: &str, attempt: u64, cx: &mut Context<Self>) {
        let id = id.to_owned();
        let wait_id = id.clone();
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY_AFTER).await;
            let _ = this.update(cx, |app, cx| {
                let current = app
                    .dgrn
                    .links
                    .get(&wait_id)
                    .is_some_and(|link| link.attempt == attempt);
                if current {
                    app.connect_dgrn_host(&wait_id, cx);
                }
            });
        });
        if let Some(link) = self.dgrn.links.get_mut(&id) {
            link.retry = Some(timer);
        }
    }

    /// Lays the world out again because a core's state changed.
    ///
    /// # Parameters
    /// - `cx`: the view context.
    fn dgrn_changed(&mut self, cx: &mut Context<Self>) {
        // herdr-core's world is applied again as it is: the cores are merged into it on the way (`with_dgrn`).
        let world = self.core_world.clone();
        self.apply_world(world, cx);
        cx.notify();
    }

    /// Puts the cores' machines after the machines already in the world (see `crate::dgrn_world::merged`). A core with no
    /// link yet is shown as connecting, so the first frame already has its card.
    ///
    /// # Parameters
    /// - `world`: the world so far (herdr-core's).
    ///
    /// # Returns
    /// The world with the cores' machines added.
    pub(super) fn with_dgrn(&self, world: World) -> World {
        let connecting = Slot::Connecting;
        let cores: Vec<(&DgrnHost, &Slot)> = self
            .store
            .dgrn_hosts()
            .iter()
            .map(|host| {
                let slot = self
                    .dgrn
                    .links
                    .get(&host.id)
                    .map_or(&connecting, |link| &link.slot);
                (host, slot)
            })
            .collect();
        dgrn_world::merged(&world, &cores)
    }

    /// The documents of every connection the window reads: herdr-core's, and those of each core that is connected. The
    /// store (the shared names and folders) and the marks of what was seen read them as one.
    ///
    /// # Returns
    /// herdr-core's own snapshot when no core adds anything (no copy is made), else a snapshot with the cores' entries
    /// after it.
    pub(super) fn all_documents(&self) -> Cow<'_, DocumentSnapshot> {
        let mut joined: Option<DocumentSnapshot> = None;
        for host in self.store.dgrn_hosts() {
            let Some(link) = self.dgrn.links.get(&host.id) else {
                continue;
            };
            if !matches!(link.slot, Slot::Live(_)) {
                continue;
            }
            let Some(documents) = &link.documents else {
                continue;
            };
            joined
                .get_or_insert_with(|| self.documents.clone())
                .entries
                .extend(documents.entries.iter().cloned());
        }
        joined.map_or(Cow::Borrowed(&self.documents), Cow::Owned)
    }

    /// Reads again what the connection that owns a machine follows, after a write that machine's documents or list.
    ///
    /// # Parameters
    /// - `owner`: the machine the write was about.
    pub(super) fn refresh_feed_of(&self, owner: &ScopedMachineId) {
        self.refresh_core_feed(dgrn_hosts::host_of(owner));
    }

    /// Asks the follow-up of one core to read its world again.
    ///
    /// # Parameters
    /// - `core`: the id of the dogr-backend record, or `None` for herdr-core.
    pub(super) fn refresh_core_feed(&self, core: Option<&str>) {
        match core {
            Some(host) => {
                if let Some(linked) = self
                    .dgrn
                    .links
                    .get(host)
                    .and_then(|link| link.linked.as_ref())
                {
                    linked.feed.refresh();
                }
            }
            None => {
                if let Some(feed) = &self.feed {
                    feed.refresh();
                }
            }
        }
    }

    /// The cores that can add a machine over ssh besides herdr-core: the dogr-backend cores that are connected now.
    ///
    /// # Returns
    /// One entry for each connected core, in the order of the person's list.
    pub(super) fn through_cores(&self) -> Vec<ThroughCore> {
        self.store
            .dgrn_hosts()
            .iter()
            .filter_map(|host| {
                Some(ThroughCore {
                    id: host.id.clone(),
                    name: host.name.clone(),
                    session: host.session.clone(),
                    handle: self.handles.get(&host.connection_id())?,
                })
            })
            .collect()
    }

    /// The id of the record whose own card a machine is: the machine the core runs on, as against the machines that were
    /// added into the core (they have the core's connection too, but are reached and forgotten through it).
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    ///
    /// # Returns
    /// The record's id, or `None` for any other machine.
    pub(super) fn dgrn_core_card(&self, machine: &ScopedMachineId) -> Option<String> {
        let host = dgrn_hosts::host_of(machine)?;
        let card = self
            .model
            .world
            .machines
            .iter()
            .find(|m| &m.id == machine)?;
        (card.origin == Origin::Host).then(|| host.to_owned())
    }

    /// Opens a core's connection again now: the person's retry, instead of the timer's.
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the machine is a core's own card and the work is done here; `false` for any other machine (a machine
    /// that was added into a core is dialled through the core).
    pub(super) fn reconnect_dgrn_machine(
        &mut self,
        machine: &ScopedMachineId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(host) = self.dgrn_core_card(machine) else {
            return false;
        };
        self.connect_dgrn_host(&host, cx);
        true
    }

    /// Keeps a core the person just added and connects to it (the add page made the record, and checked that its session
    /// is new).
    ///
    /// # Parameters
    /// - `host`: the new record.
    /// - `cx`: the view context.
    // TEST:dgrn_hosts::tests[a_new_host_is_named_and_checked_against_the_list]; the wiring is checked against a scratch dogr-backend session
    pub(super) fn add_dgrn_host(&mut self, host: DgrnHost, cx: &mut Context<Self>) {
        let id = host.id.clone();
        if !self.store.add_dgrn_host(host) {
            return;
        }
        self.flush_store();
        self.connect_dgrn_host(&id, cx);
    }

    /// Removes a core from the list: its record, its connection and everything the window kept for its card. The core's
    /// session and its terminals keep running.
    ///
    /// # Parameters
    /// - `machine`: the machine's id.
    /// - `cx`: the view context.
    ///
    /// # Returns
    /// `true` when the machine is a core's own card and the work is done here; `false` for any other machine (a machine
    /// that was added into a core is forgotten through the core).
    pub(super) fn remove_dgrn_machine(
        &mut self,
        machine: &ScopedMachineId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(host) = self.dgrn_core_card(machine) else {
            return false;
        };
        self.handles.remove(&dgrn_hosts::connection_of(&host));
        self.forget_dgrn_terminals(&host);
        // Dropping the link ends the attempt: the connection closes (and the `dgrn connect` under it) and its events go stale.
        self.dgrn.links.remove(&host);
        self.store.remove_dgrn_host(&host);
        let key = identity::machine_key(machine);
        self.store.forget_machine(&key);
        self.git.forget_machine(&key);
        self.gone.forget_machine(&key);
        self.flush_store();
        self.dgrn_changed(cx);
        true
    }

    /// Lets go of the terminals that were attached through a core's connection (it was replaced or lost): dropping a pane
    /// leaves its terminal, and the next `ensure_attached` attaches the panes again through the new connection.
    ///
    /// # Parameters
    /// - `host`: the core record's id.
    fn forget_dgrn_terminals(&mut self, host: &str) {
        let of_host = |key: &String| {
            identity::parse_pane_key(key)
                .is_some_and(|pane| dgrn_hosts::host_of(&pane.0.machine) == Some(host))
        };
        self.panes.retain(|key, _| !of_host(key));
        self.attaching.retain(|key| !of_host(key));
    }

    /// The cores whose open connection says they are older than the version the library was tested with, for the settings
    /// page. A core that is not connected has no version to compare and is not listed.
    ///
    /// # Returns
    /// One note for each older core, in the order of the person's list.
    pub(super) fn older_cores(&self) -> Vec<ServerNote> {
        let open: Vec<(String, dogr_shell::BackendInfo)> = self
            .store
            .dgrn_hosts()
            .iter()
            .filter_map(|host| {
                let handle = self.handles.get(&host.connection_id())?;
                Some((host.name.clone(), handle.info()))
            })
            .collect();
        version_note::notes_for(&open)
    }
}
