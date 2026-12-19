//! The cores in the window: one connection for each core of the person's list (a session of herdr-core or of
//! dogr-backend on this computer), the retries, and the one world that the window shows (the cores' machines first, then
//! the Rex servers').
//!
//! The rules of what a card says are in `crate::dgrn_world` and the connection and its follow-up are in
//! `crate::dgrn_link` (plain data or plain threads, tested on their own). This file only wires them to the window, the
//! same way `ui/rex_area.rs` does for Rex servers: it starts a connection for every record, takes the events they send,
//! keeps what is known about each core ([`HostLink`]), and lays the cores' machines over the world ([`DogrApp::with_dgrn`]).
//!
//! A core is a local session of `hc` or `dgrn`, so a core that cannot be reached is not a different computer: its card
//! carries the reason and the connection is tried again every [`RETRY_AFTER`], and when the window comes back to the
//! front. The timer's retries and the foreground's retries are the same here, because nothing is started by them:
//! `<program> connect` starts the core's session itself, as the person opens it on purpose.
//!
//! A run can be tied to one core by the environment (`DOGR_SESSION`, see `crate::settings::fixed_core`): that core is not
//! a saved record but is listed first like one ([`DogrApp::core_hosts`]), and the herdr-core records of the person's list
//! are left alone for that run, so a test never reaches the person's own cores.
//!
//! Unlike a Rex server, a core also has layout documents (the workspaces' shared names and folders, the records of what
//! each window showed). They are kept per link and joined with herdr-core's by [`DogrApp::all_documents`], so the store
//! and the "seen" marks read every core the same way.
use super::*;
use crate::add_panel::ThroughCore;
use crate::backends;
use crate::dgrn_hosts::{self, CoreKind, DgrnHost};
use crate::dgrn_link::{self, Attempt, LinkEvent, Linked};
use crate::dgrn_world;
use crate::rex_world::{self, Slot};
use crate::session::{CoreVersions, Upgrade};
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
    /// window knows its first world (the cards of the cores, as connecting).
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
        let ids: Vec<String> = self.core_hosts().into_iter().map(|host| host.id).collect();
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

    /// The cores the window shows, in the order of their cards: the one this run is tied to (if any), then the person's
    /// records.
    ///
    /// A run that is tied to one core leaves the herdr-core records of the person's list alone (they would reach the
    /// person's own sessions), but still shows the dogr-backend ones, as it always did.
    ///
    /// # Returns
    /// A copy of each record (they are small).
    // TEST:dgrn_hosts::tests[a_run_tied_to_one_core_leaves_the_herdr_core_records_alone]
    pub(super) fn core_hosts(&self) -> Vec<DgrnHost> {
        dgrn_hosts::listed(self.fixed.as_ref(), self.store.dgrn_hosts())
    }

    /// Whether a record is the core this run is tied to (it is not in the person's list, so it cannot be forgotten).
    ///
    /// # Parameters
    /// - `id`: the record's id.
    pub(super) fn is_fixed_core(&self, id: &str) -> bool {
        self.fixed.as_ref().is_some_and(|fixed| fixed.host.id == id)
    }

    /// The core whose version the settings page and the update button talk about, with its versions.
    ///
    /// Several herdr-core sessions can be connected at once, each with its own version. The one that needs the person's
    /// attention comes first (older than the recommended version, or one the start could not update); else the first
    /// connected one.
    ///
    /// # Returns
    /// The record and what its start learned, or `None` when no herdr-core session is connected.
    // TEST:session::tests[the_core_that_needs_attention_is_the_one_the_settings_talk_about]
    pub(super) fn core_focus(&self) -> Option<(DgrnHost, CoreVersions)> {
        let known: Vec<(DgrnHost, CoreVersions)> = self
            .core_hosts()
            .into_iter()
            .filter_map(|host| {
                let versions = self
                    .dgrn
                    .links
                    .get(&host.id)?
                    .linked
                    .as_ref()?
                    .versions
                    .clone()?;
                Some((host, versions))
            })
            .collect();
        let all: Vec<CoreVersions> = known.iter().map(|(_, versions)| versions.clone()).collect();
        known.into_iter().nth(session::focus_index(&all))
    }

    /// The versions the settings page shows (see [`DogrApp::core_focus`]).
    ///
    /// # Returns
    /// The focus core's versions; while none is connected, only the recommended version is filled in.
    pub(super) fn core_versions(&self) -> CoreVersions {
        self.core_focus().map_or_else(
            || CoreVersions {
                recommended: dogr_hc::update::core_recommended().to_owned(),
                ..CoreVersions::default()
            },
            |(_, versions)| versions,
        )
    }

    /// Opens the connection of one core, replacing what it had (a retry, or a core that was just added).
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `cx`: the view context.
    pub(super) fn connect_dgrn_host(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(host) = self.core_hosts().into_iter().find(|h| h.id == id) else {
            return;
        };
        // A scratch core is reached through the launch made for this run (its own session, `XDG_*` and `HOME`).
        let scratch = self
            .fixed
            .as_ref()
            .filter(|fixed| fixed.host.id == id)
            .and_then(|fixed| fixed.scratch.clone());
        let attempt = self.dgrn.next_attempt;
        self.dgrn.next_attempt += 1;
        // The terminals attached through the old connection end with it; they are attached again through the new one.
        self.handles.remove(&dgrn_hosts::connection_of(id));
        self.forget_dgrn_terminals(id);
        let running = dgrn_link::start(host, attempt, self.dgrn.sender.clone(), scratch);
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
        // A scratch core starts empty: its first connection gets a first shell, so the window never opens blank.
        let mut first_shell = false;
        let mut core_ready_id: Option<String> = None;
        let mut core_failed_info: Option<(CoreKind, String)> = None;
        let mut drop_failed_hidden: Option<String> = None;
        match event {
            LinkEvent::Linked {
                linked,
                world,
                documents,
                ..
            } => {
                first_shell = self.scratch
                    && self.is_fixed_core(&host)
                    && world.machines.iter().all(|m| m.pane_count() == 0);
                // A local core's computer id is adopted when it changes (a core made again gets a new one); the card of the
                // core then takes the new key at the next world.
                if !linked.host_id.is_empty()
                    && self.store.note_dgrn_host_id(&host, &linked.host_id)
                {
                    self.flush_store();
                }
                // A herdr-core that is older than the app expects and could not be updated by itself: say so where the person
                // looks, and where to do it by hand (the settings have the button and the command).
                if let Some(CoreVersions {
                    upgrade: Upgrade::Failed { .. },
                    current,
                    recommended,
                }) = &linked.versions
                {
                    self.status =
                        tf("desktop.core.updateFailedStatus", &[current, recommended]).to_string();
                }
                // A core answers: the page that installs herdr-core is not needed any more.
                self.setup = None;
                if let Some(link) = self.dgrn.links.get_mut(&host) {
                    link.slot = Slot::Live(world);
                    link.documents = Some(documents);
                    // The core's handle joins the others: from now on its panes are asked the same way.
                    self.handles
                        .insert(dgrn_hosts::connection_of(&host), linked.live.clone());
                    link.linked = Some(linked);
                }
                if self
                    .pending_core_add
                    .as_ref()
                    .is_some_and(|(id, _)| id == &host)
                {
                    self.pending_core_add = None;
                    core_ready_id = Some(host.clone());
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
                let said = why.clone();
                if let Some(link) = self.dgrn.links.get_mut(&host) {
                    link.running = None;
                    link.linked = None;
                    link.documents = None;
                    link.slot = Slot::Failed(why);
                }
                self.handles.remove(&dgrn_hosts::connection_of(&host));
                self.forget_dgrn_terminals(&host);
                let pending_match = self
                    .pending_core_add
                    .as_ref()
                    .is_some_and(|(id, _)| id == &host);
                let mut skip_setup_and_retry = false;
                if pending_match && let Some((_, kind)) = self.pending_core_add.take() {
                    core_failed_info = Some((kind, said.clone()));
                    if self.temp_hidden_core.as_deref() == Some(host.as_str()) {
                        self.temp_hidden_core = None;
                        drop_failed_hidden = Some(host.clone());
                        skip_setup_and_retry = true;
                    }
                }
                if !skip_setup_and_retry {
                    // A herdr-core cannot start without herdr-core on this computer: the terminal column offers to
                    // install it (a core that is there but did not answer shows its reason on its card, and is tried
                    // again).
                    if dgrn_hosts::kind_of_id(&host) == CoreKind::HerdrCore
                        && self.setup.is_none()
                        && dogr_hc::core_bin::found().is_none()
                    {
                        self.open_setup(&said);
                    }
                    self.retry_dgrn_later(&host, attempt, cx);
                }
            }
        }
        if let Some(id) = drop_failed_hidden {
            self.drop_dgrn_host_record(&id, cx);
        } else {
            self.dgrn_changed(cx);
        }
        if let Some(id) = core_ready_id
            && let Some(core) = self.through_cores().into_iter().find(|c| c.id == id)
            && let Some(panel) = &self.add
        {
            panel.update(cx, |panel, cx| panel.core_ready(core, cx));
        }
        if let Some((kind, why)) = core_failed_info
            && let Some(panel) = &self.add
        {
            panel.update(cx, |panel, cx| panel.core_failed(kind, why, cx));
        }
        // The owner's own cores are never given a terminal unasked: only the scratch core of a test run is.
        if first_shell {
            let argv = session::shell_argv(self.scratch, false);
            self.start_terminal(String::new(), argv, cx);
        }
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
        // The world is laid out again from the links: the cores are merged into it on the way (`with_dgrn`).
        self.apply_world(cx);
        cx.notify();
    }

    /// Puts the cores' machines after the machines already in the world (see `crate::dgrn_world::merged`). A core with no
    /// link yet is shown as connecting, so the first frame already has its card.
    ///
    /// # Parameters
    /// - `world`: the world so far (empty: the cores are the first machines of the window).
    ///
    /// # Returns
    /// The world with the cores' machines added.
    pub(super) fn with_dgrn(&self, world: World) -> World {
        let connecting = Slot::Connecting;
        let hosts = self.core_hosts();
        let cores: Vec<(&DgrnHost, &Slot)> = hosts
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

    /// The documents of every connection the window reads: those of each core that is connected. The store (the shared
    /// names and folders) and the marks of what was seen read them as one.
    ///
    /// # Returns
    /// The empty base snapshot when no core adds anything (no copy is made), else a snapshot with the cores' entries.
    pub(super) fn all_documents(&self) -> Cow<'_, DocumentSnapshot> {
        let mut joined: Option<DocumentSnapshot> = None;
        for host in self.core_hosts() {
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
        if let Some(host) = dgrn_hosts::host_of(owner) {
            self.refresh_core_feed(host);
        }
    }

    /// Asks the follow-up of one core to read its world again.
    ///
    /// # Parameters
    /// - `core`: the id of the core's record.
    pub(super) fn refresh_core_feed(&self, core: &str) {
        if let Some(linked) = self
            .dgrn
            .links
            .get(core)
            .and_then(|link| link.linked.as_ref())
        {
            linked.feed.refresh();
        }
    }

    /// The cores that can add a machine over ssh: the ones that are connected now, of both programs (the Add panel lists
    /// the ones of the kind that is chosen).
    ///
    /// # Returns
    /// One entry for each connected core, in the order of the cards.
    pub(super) fn through_cores(&self) -> Vec<ThroughCore> {
        self.core_hosts()
            .into_iter()
            .filter_map(|host| {
                let handle = self.handles.get(&host.connection_id())?;
                Some(ThroughCore {
                    kind: host.kind(),
                    // A herdr-core without a name is listed by its program and session, like its card.
                    name: host.title(None),
                    id: host.id,
                    session: host.session,
                    handle,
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

    /// Reveals a hidden core record so its own host card appears in the machines column.
    ///
    /// # Parameters
    /// - `id`: the record's id.
    /// - `name`: optional replacement name typed by the user.
    /// - `cx`: the view context.
    pub(super) fn show_dgrn_host(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        if self.is_fixed_core(id) {
            return;
        }
        if !self.store.show_dgrn_host(id, name) {
            return;
        }
        self.flush_store();
        self.dgrn_changed(cx);
    }

    /// Ensures a connected local core of `kind` is available for the Add panel's remote SSH flow, creating and
    /// connecting a hidden `default` record silently when none exists yet.
    ///
    /// # Parameters
    /// - `kind`: the core kind requested by the Add panel.
    /// - `cx`: the view context.
    pub(super) fn ensure_core_for_add(&mut self, kind: CoreKind, cx: &mut Context<Self>) {
        if let Some(core) = self.through_cores().into_iter().find(|c| c.kind == kind) {
            if let Some(panel) = &self.add {
                panel.update(cx, |panel, cx| panel.core_ready(core, cx));
            }
            return;
        }
        let existing: Vec<DgrnHost> = self
            .core_hosts()
            .into_iter()
            .filter(|h| h.kind() == kind)
            .collect();
        if let Some(host) = existing
            .iter()
            .find(|h| {
                self.dgrn
                    .links
                    .get(&h.id)
                    .is_some_and(|link| matches!(link.slot, Slot::Connecting))
            })
            .or_else(|| existing.first())
        {
            let id = host.id.clone();
            let connecting = self
                .dgrn
                .links
                .get(&id)
                .is_some_and(|link| matches!(link.slot, Slot::Connecting));
            self.pending_core_add = Some((id.clone(), kind));
            if !connecting {
                self.connect_dgrn_host(&id, cx);
            }
            return;
        }
        // Never touch the user's real `default` herdr-core during a `DOGR_SESSION`-isolated run.
        if self.fixed.is_some() && kind == CoreKind::HerdrCore {
            if let Some(panel) = &self.add {
                panel.update(cx, |panel, cx| {
                    panel.core_failed(
                        kind,
                        "this run is tied to a fixed session (DOGR_SESSION)".to_owned(),
                        cx,
                    );
                });
            }
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let host = match dgrn_hosts::silent_host(kind, self.store.dgrn_hosts(), now) {
            Ok(host) => host,
            Err(error) => {
                if let Some(panel) = &self.add {
                    panel.update(cx, |panel, cx| {
                        panel.core_failed(kind, format!("{error:?}"), cx);
                    });
                }
                return;
            }
        };
        let id = host.id.clone();
        if !self.store.add_dgrn_host(host) {
            return;
        }
        self.flush_store();
        self.pending_core_add = Some((id.clone(), kind));
        self.temp_hidden_core = Some(id.clone());
        self.connect_dgrn_host(&id, cx);
    }

    /// Cleans up a temporary hidden core created for the Add panel if the panel closed before any remote machine was
    /// added. Does not stop the underlying daemon (it may have already been running before Dogr opened).
    ///
    /// # Parameters
    /// - `cx`: the view context.
    pub(super) fn cancel_pending_core_add(&mut self, cx: &mut Context<Self>) {
        self.pending_core_add = None;
        let Some(id) = self.temp_hidden_core.take() else {
            return;
        };
        if self.is_fixed_core(&id) {
            return;
        }
        let is_hidden = self
            .store
            .dgrn_hosts()
            .iter()
            .any(|h| h.id == id && h.hide_host);
        if !is_hidden {
            return;
        }
        let has_remote = self.dgrn.links.get(&id).is_some_and(|link| {
            matches!(&link.slot, Slot::Live(world) if world.machines.iter().any(|m| m.origin != Origin::Host))
        });
        if !has_remote {
            self.drop_dgrn_host_record(&id, cx);
        }
    }

    /// Returns `(host_id, kind)` when `machine` is the sole remote machine managed by a non-fixed hidden core.
    ///
    /// # Parameters
    /// - `machine`: the remote machine being removed.
    ///
    /// # Returns
    /// The owning hidden core's id and kind when the removal dialog should offer to stop the background daemon.
    pub(super) fn last_remote_hidden_core(
        &self,
        machine: &ScopedMachineId,
    ) -> Option<(String, CoreKind)> {
        let host_id = dgrn_hosts::host_of(machine)?;
        if self.is_fixed_core(host_id) {
            return None;
        }
        let host = self.store.dgrn_hosts().iter().find(|h| h.id == host_id)?;
        let Slot::Live(world) = &self.dgrn.links.get(host_id)?.slot else {
            return None;
        };
        dgrn_hosts::is_last_remote(host, machine, world).then(|| (host.id.clone(), host.kind()))
    }

    /// Drops a saved core record, its handle, its attached terminals, and its link without touching the daemon.
    ///
    /// # Parameters
    /// - `host`: the core record's id.
    /// - `cx`: the view context.
    pub(super) fn drop_dgrn_host_record(&mut self, host: &str, cx: &mut Context<Self>) {
        self.handles.remove(&dgrn_hosts::connection_of(host));
        self.forget_dgrn_terminals(host);
        // Dropping the link ends the attempt: the connection closes (and the `<program> connect` under it) and its
        // events go stale.
        self.dgrn.links.remove(host);
        self.store.remove_dgrn_host(host);
        self.flush_store();
        self.dgrn_changed(cx);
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
        // The core a run is tied to is not in the person's list: there is nothing to remove, and the card stays.
        if self.is_fixed_core(&host) {
            return true;
        }
        let key = identity::machine_key(machine);
        self.store.forget_machine(&key);
        self.git.forget_machine(&key);
        self.gone.forget_machine(&key);
        self.drop_dgrn_host_record(&host, cx);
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

    /// The dogr-backend cores of the person's list that are connected, each with what its connection says about itself. A
    /// core that is not connected has no version to compare and is left out. The herdr-core sessions are not here: the
    /// window manages their version itself (`session::connect`).
    ///
    /// # Returns
    /// The records and their connections' own words, in the order of the person's list.
    fn dgrn_connections(&self) -> Vec<(DgrnHost, dogr_shell::BackendInfo)> {
        self.core_hosts()
            .into_iter()
            .filter(|host| host.kind() == CoreKind::DogrBackend)
            .filter_map(|host| {
                let info = self.handles.get(&host.connection_id())?.info();
                Some((host, info))
            })
            .collect()
    }

    /// The cores whose open connection says they are older than the version the library was tested with. The reminder in
    /// the corner of the window is made from it (`backend_toast`).
    ///
    /// # Returns
    /// One note for each older core, in the order of the person's list.
    pub(super) fn older_cores(&self) -> Vec<ServerNote> {
        let open: Vec<(String, dogr_shell::BackendInfo)> = self
            .dgrn_connections()
            .into_iter()
            .map(|(host, info)| (host.name, info))
            .collect();
        version_note::notes_for(&open)
    }

    /// The oldest version that a connected dogr-backend core runs, for the backends table (it shows the core that is
    /// behind, not the program on disk, when the core is older).
    ///
    /// # Returns
    /// The version text; empty when no dogr-backend core is connected.
    pub(super) fn dgrn_running(&self) -> String {
        let connections = self.dgrn_connections();
        backends::oldest_of(connections.iter().map(|(_, info)| info.version.as_str()))
    }

    /// The sessions the update of dogr-backend goes through, older cores first (see [`version_note::sessions_to_update`]).
    ///
    /// # Returns
    /// The session names; `default` alone when no dogr-backend core is in the list.
    pub(super) fn dgrn_sessions_to_update(&self) -> Vec<String> {
        let cores: Vec<(String, bool)> = self
            .core_hosts()
            .into_iter()
            .filter(|host| host.kind() == CoreKind::DogrBackend)
            .map(|host| {
                let older = self
                    .handles
                    .get(&host.connection_id())
                    .is_some_and(|handle| {
                        matches!(
                            version_note::reminder_for(&handle.info()),
                            version_note::Reminder::Older { .. }
                        )
                    });
                (host.session, older)
            })
            .collect();
        version_note::sessions_to_update(&cores)
    }
}
