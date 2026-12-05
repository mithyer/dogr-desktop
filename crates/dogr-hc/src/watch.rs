//! Keeps a [`World`] (machines, spaces, panes) up to date from a core: its event stream says when a terminal or a layout
//! document changed, and a slow tick asks `machine.list` again (machines come and go without an event).
//!
//! The work runs on two plain threads, because the core connection is blocking; screens only read [`Watch::updates`].
// TEST:live[the_watch_follows_terminals_and_documents] (crates/dogr-hc/tests/live.rs)
use crate::layout::Source;
use crate::world::{LAYOUT_DOC, World, build_world};
use crate::{Core, EventLines, Stream};
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

/// How often `machine.list` is asked again when no event came.
const TICK: Duration = Duration::from_secs(3);
/// How long one `doc.get` may take before the machine is shown without its layout.
const DOC_TIMEOUT: Duration = Duration::from_secs(3);

/// What the worker thread is told.
enum Msg {
    /// Bytes of the event stream.
    Events(Vec<u8>),
    /// The event stream ended: the core is gone.
    Ended,
    /// Read everything again now (a machine was added, a login was done).
    Refresh,
    /// The owner dropped the watch.
    Stop,
}

/// A running watch of one core. Dropping it stops both threads.
pub struct Watch {
    /// Each change of the world, newest last. The first value comes right after [`watch`] returns. When the core is lost
    /// the channel closes: the screens show the machine as offline and may start a new watch.
    pub updates: async_channel::Receiver<World>,
    /// Tells the worker thread.
    control: mpsc::Sender<Msg>,
}

impl Watch {
    /// Reads machines, terminals and layouts again at once (after adding a machine, after a login).
    pub fn refresh(&self) {
        let _ = self.control.send(Msg::Refresh);
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.control.send(Msg::Stop);
    }
}

/// Starts following a core.
///
/// # Parameters
/// - `core`: the connection; the watch keeps its own clone.
///
/// # Returns
/// The watch, with the first world already waiting in [`Watch::updates`], or why the event stream could not start.
pub fn watch(core: Arc<Core>) -> Result<Watch> {
    let (channel, events, snapshot) = core.subscribe()?;
    let (control, inbox) = mpsc::channel::<Msg>();
    let (out, updates) = async_channel::unbounded::<World>();

    // The forwarder turns the event stream into messages and hands the core its credit back as bytes are consumed.
    let forward = control.clone();
    let credit_core = core.clone();
    std::thread::spawn(move || {
        while let Ok(item) = events.recv_blocking() {
            match item {
                Stream::Data(bytes) => {
                    credit_core.credit(channel, bytes.len());
                    if forward.send(Msg::Events(bytes)).is_err() {
                        return;
                    }
                }
                Stream::Closed(_) | Stream::Lost => {
                    let _ = forward.send(Msg::Ended);
                    return;
                }
            }
        }
        let _ = forward.send(Msg::Ended);
    });

    // The worker owns the event state and builds the world. The first one is built here, so a caller can read it at once.
    let mut state = State::new(core.clone(), &snapshot);
    state.step(true, &out);
    std::thread::spawn(move || {
        loop {
            let (mut terminals, mut docs, mut everything) = (false, false, false);
            match inbox.recv_timeout(TICK) {
                Ok(Msg::Events(bytes)) => {
                    let pushed = state.lines.push(&bytes);
                    terminals = pushed.terminals;
                    docs = pushed.docs;
                }
                Ok(Msg::Refresh) | Err(mpsc::RecvTimeoutError::Timeout) => everything = true,
                Ok(Msg::Ended | Msg::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if terminals || docs || everything {
                state.step(docs || everything, &out);
            }
            if out.is_closed() {
                break;
            }
        }
        core.detach(channel);
    });
    Ok(Watch { updates, control })
}

/// What the worker keeps between steps.
struct State {
    /// The connection.
    core: Arc<Core>,
    /// The terminals the event stream describes.
    lines: EventLines,
    /// The layout documents read last time, by machine name (the empty name is this machine).
    docs: HashMap<String, Value>,
    /// Dogr's independent document and stable core ID for each machine.
    layouts: HashMap<String, Source>,
    /// The machine list read last time.
    machines: Value,
    /// The world sent last time; a step that changes nothing sends nothing.
    last: Option<World>,
}

impl State {
    /// A fresh state from the subscription's snapshot.
    fn new(core: Arc<Core>, snapshot: &Value) -> State {
        State {
            core,
            lines: EventLines::new(snapshot),
            docs: HashMap::new(),
            layouts: HashMap::new(),
            machines: json!({"machines": []}),
            last: None,
        }
    }

    /// Rebuilds the world and sends it when it differs from the last one.
    ///
    /// # Parameters
    /// - `read_docs`: read the layout documents again (a document event came, or a machine changed).
    /// - `out`: where the world goes.
    fn step(&mut self, read_docs: bool, out: &async_channel::Sender<World>) {
        // A failed `machine.list` keeps the old list: a slow core must not make every machine blink away.
        let mut machines_changed = false;
        if let Ok(list) = self
            .core
            .call_timeout("machine.list", json!({}), DOC_TIMEOUT)
        {
            machines_changed = self.machines != list;
            self.machines = list;
        }
        if read_docs || machines_changed || self.last.is_none() {
            self.layouts = self.read_layouts();
            self.docs = self.read_docs();
        }
        let live = self.lines.live_for(&self.core.hello, &self.machines);
        let terminals = live["terminals"].as_array().cloned().unwrap_or_default();
        let mut world = build_world(&self.core.hello, &self.machines, &terminals, &self.docs);
        world.layouts.clone_from(&self.layouts);
        if self.last.as_ref() != Some(&world) {
            self.last = Some(world.clone());
            let _ = out.try_send(world);
        }
    }

    /// Returns the Dogr documents, keeping the identity of an offline machine but not treating failed reads as empty.
    fn read_layouts(&self) -> HashMap<String, Source> {
        let mut layouts = HashMap::new();
        let mut read = |name: &str, id: &Value, remote: bool, connected: bool| {
            let Some(id) = id.as_str().filter(|id| !id.is_empty()) else {
                return;
            };
            let mut source = Source {
                id: id.to_owned(),
                remote,
                document: None,
            };
            if connected {
                source.document = source.read(&self.core).ok();
            }
            layouts.insert(name.to_owned(), source);
        };
        read("", &self.core.hello["core"]["id"], false, true);
        for machine in self.machines["machines"].as_array().into_iter().flatten() {
            if let Some(name) = machine["name"].as_str().filter(|name| !name.is_empty()) {
                read(name, &machine["id"], true, machine["state"] == "connected");
            }
        }
        layouts
    }

    /// The herdr-app layout document of this machine (empty name) and of each connected one.
    fn read_docs(&self) -> HashMap<String, Value> {
        let mut docs = HashMap::new();
        let mut ask = |name: &str, on: Option<&str>| {
            let mut params = json!({ "name": LAYOUT_DOC });
            if let Some(on) = on {
                params["on"] = on.into();
            }
            if let Ok(answer) = self.core.call_timeout("doc.get", params, DOC_TIMEOUT)
                && !answer["value"].is_null()
            {
                docs.insert(name.to_owned(), answer["value"].clone());
            }
        };
        ask("", None);
        for machine in self.machines["machines"].as_array().into_iter().flatten() {
            if machine["state"] == "connected"
                && let Some(name) = machine["name"].as_str()
            {
                ask(name, Some(name));
            }
        }
        docs
    }
}
