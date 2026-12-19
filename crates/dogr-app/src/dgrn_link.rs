//! The connection to one core of the person's list and the thread that follows its world.
//!
//! One core of the person's list ([`DgrnHost`]) is a session of herdr-core (`hc connect` with `HC_SESSION` set) or of
//! dogr-backend (`dgrn connect` with `DGRN_SESSION` set) on THIS computer. The window speaks the herdr protocol over its
//! pipes and follows the core with a [`Feed`] (machines, terminals and the window's own documents). A herdr-core
//! session is also checked for its version and updated when it is older, as the window always did for its one core. Opening a connection
//! can take a while (the program may have to start the core), so everything here runs on a thread of its own and tells
//! the window by [`LinkEvent`]s. The window decides what to do with them (see `ui/dgrn_area.rs`); this module never
//! touches a screen.
//!
//! It is the same shape as `crate::rex_link` on purpose: a core is one more connection beside herdr-core and the Rex
//! servers, kept in the same way (an attempt number on every event, an [`Attempt`] whose drop ends everything).
// TEST:dgrn_link::tests (this file), dgrn_live (crates/dogr-hc/tests/dgrn_live.rs)
use crate::backend;
use crate::dgrn_hosts::{CoreKind, DgrnHost};
use crate::session::{self, CoreVersions};
use dogr_hc::compat::{self, Mismatch};
use dogr_hc::feed::{Feed, Update};
use dogr_hc::{Launch, link};
use dogr_shell::herdr::{DocumentSnapshot, HerdrLive, OpenOptions};
use dogr_shell::live::Live;
use dogr_shell::{BackendKind, World};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// An open connection to a dogr-backend core and what the window needs to use it.
#[derive(Clone)]
pub struct Linked {
    /// The connection with the calls every backend shares; closing it ends the watch and the `dgrn connect` process.
    pub live: Arc<HerdrLive>,
    /// The follow-up of the core (refreshing it after a write is asked of it).
    pub feed: Arc<Feed>,
    /// The id of the computer the core runs on (its own machine's id): the record keeps it for the card of a core that is
    /// not connected.
    pub host_id: String,
    /// The core's version, the recommended one and what the start did about an older core. `Some` for a herdr-core
    /// session only (dogr-backend versions are not managed by the window).
    pub versions: Option<CoreVersions>,
}

/// What a connection attempt and the follow-up that comes after it tell the window.
///
/// Every event carries the number of the attempt it belongs to, so the window can drop what a replaced attempt still
/// sends (an attempt is replaced when the person retries or the core is removed).
pub enum LinkEvent {
    /// The connection is open; the first world and the first documents are in the event.
    Linked {
        /// The id of the core's record ([`DgrnHost::id`]).
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// The connection.
        linked: Linked,
        /// The first world of the core.
        world: World,
        /// The first documents of the core (the layout of each machine).
        documents: DocumentSnapshot,
    },
    /// The connection could not be opened; `why` may be shown as it is (the library's words, or ours for a refusal).
    Failed {
        /// The id of the core's record.
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// Why not.
        why: String,
    },
    /// A newer world of an open connection.
    World {
        /// The id of the core's record.
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// The newest world.
        world: World,
    },
    /// Newer documents of an open connection.
    Documents {
        /// The id of the core's record.
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// The newest documents.
        documents: DocumentSnapshot,
    },
    /// An open connection ended (the core went away, the line broke or the connection was closed).
    Lost {
        /// The id of the core's record.
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// Why, in the library's words.
        why: String,
    },
}

/// A running attempt: ending it (by dropping it) stops the thread and closes the connection.
pub struct Attempt {
    /// Set by `Drop`; the thread ends at its next look.
    stop: Arc<AtomicBool>,
    /// The connection once it is open, so that dropping the attempt can close it (which also ends the follow-up).
    linked: Arc<std::sync::Mutex<Option<Linked>>>,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // A poisoned lock only means a thread died while holding it: the connection is closed all the same.
        let linked = self
            .linked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(linked) = linked {
            // Closing ends the watch, which closes the feed's channel, which ends the follower thread.
            linked.live.close();
        }
    }
}

/// The words for a core that this app cannot work with.
///
/// # Parameters
/// - `mismatch`: what [`compat::check_abilities`] found.
///
/// # Returns
/// The English sentence (data for the card, like the other connection errors).
// TEST:dgrn_link::tests[a_core_that_does_not_fit_is_refused_in_words]
pub fn refusal(mismatch: &Mismatch) -> String {
    match mismatch {
        Mismatch::Newer { generation } => format!(
            "this dogr-backend speaks generation {generation} of the protocol, which this Dogr does not know yet: update Dogr"
        ),
        Mismatch::Missing(methods) => format!(
            "this dogr-backend lacks what Dogr calls ({}): update dogr-backend",
            methods.join(", ")
        ),
        Mismatch::TooOld { have, need } => {
            format!("this dogr-backend ({have}) is older than {need}: update dogr-backend")
        }
    }
}

/// Starts opening a core's connection on a thread of its own and following its world after that.
///
/// # Parameters
/// - `host`: the core's record (a copy is kept by the thread).
/// - `attempt`: the number of this attempt; a retry uses a higher one. It is also the epoch of the core's watch.
/// - `out`: where the events go; the thread ends when every receiver is gone.
/// - `scratch`: the launch of a scratch core (an isolated herdr-core session made for a test run) when this record stands
///   for one; its core is never updated by the window. `None` for the person's own cores.
///
/// # Returns
/// The running attempt. Keep it for as long as the connection is wanted; dropping it ends everything.
// TEST:dgrn_link::tests[a_missing_program_is_a_failed_attempt, a_missing_program_is_told_in_words, a_herdr_core_is_launched_by_its_session]
pub fn start(
    host: DgrnHost,
    attempt: u64,
    out: async_channel::Sender<LinkEvent>,
    scratch: Option<Launch>,
) -> Attempt {
    let session = host.session.clone();
    let is_scratch = scratch.is_some();
    let make: MakeLaunch = match (host.kind(), scratch) {
        (_, Some(launch)) => Box::new(move || Ok(launch)),
        (CoreKind::HerdrCore, None) => Box::new(move || Ok(Launch::session(&session))),
        // The program is looked for on the thread of the attempt: the look runs programs and, last, the person's login
        // shell.
        (CoreKind::DogrBackend, None) => {
            Box::new(move || launch_after(dogr_hc::dgrn_bin::ensure(), &session))
        }
    };
    spawn_link(host, make, attempt, out, is_scratch)
}

/// The sentence for a computer where no dogr-backend program was found (data for the card, like the other errors).
const PROGRAM_MISSING: &str =
    "the dogr-backend program (dgrn) was not found on this computer: install it, then try again";

/// The launch of a core's session once the program was looked for.
///
/// # Parameters
/// - `found`: what [`dogr_hc::dgrn_bin::ensure`] answered.
/// - `session`: the core's session.
///
/// # Returns
/// The launch (the program is the one `ensure` kept), or the sentence that says there is none.
// TEST:dgrn_link::tests[a_missing_program_is_told_in_words]
fn launch_after(found: Option<std::path::PathBuf>, session: &str) -> Result<Launch, String> {
    found
        .map(|_| Launch::dogr_backend_session(session))
        .ok_or_else(|| PROGRAM_MISSING.to_owned())
}

/// [`start`] with the launch given (a test passes a program that cannot run, or an isolated session).
///
/// # Parameters
/// - `host`: the core's record (a copy is kept by the thread).
/// - `launch`: how to start `dgrn connect`.
/// - `attempt`: the number of this attempt.
/// - `out`: where the events go.
///
/// # Returns
/// The running attempt.
pub fn start_with(
    host: DgrnHost,
    launch: Launch,
    attempt: u64,
    out: async_channel::Sender<LinkEvent>,
) -> Attempt {
    spawn_link(host, Box::new(move || Ok(launch)), attempt, out, false)
}

/// How a thread of an attempt gets its launch: at once, or after it looked for the program.
type MakeLaunch = Box<dyn FnOnce() -> Result<Launch, String> + Send>;

/// The thread of one attempt: makes the launch, opens the connection and follows the core.
///
/// # Parameters
/// - `host`: the core's record.
/// - `make_launch`: makes the launch on the thread (its failure is the attempt's failure).
/// - `attempt`: the number of this attempt.
/// - `out`: where the events go.
/// - `scratch`: whether the core is a scratch one (a herdr-core of that kind is never updated).
///
/// # Returns
/// The running attempt.
fn spawn_link(
    host: DgrnHost,
    make_launch: MakeLaunch,
    attempt: u64,
    out: async_channel::Sender<LinkEvent>,
    scratch: bool,
) -> Attempt {
    let failure_out = out.clone();
    let failure_host = host.id.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let linked_slot: Arc<std::sync::Mutex<Option<Linked>>> = Arc::new(std::sync::Mutex::new(None));
    let thread_stop = stop.clone();
    let thread_slot = linked_slot.clone();
    let spawned = std::thread::Builder::new()
        .name("dogr-dgrn-link".to_owned())
        .spawn(move || {
            let id = host.id.clone();
            match make_launch().and_then(|launch| connect(&host, &launch, attempt, scratch)) {
                Err(why) => {
                    let _ = out.send_blocking(LinkEvent::Failed {
                        host: id,
                        attempt,
                        why,
                    });
                }
                Ok((linked, world, documents)) => {
                    // The attempt may have been dropped while the connection was opening: close it at once.
                    if thread_stop.load(Ordering::SeqCst) {
                        linked.live.close();
                        return;
                    }
                    // Keep a copy where `Attempt::drop` can reach it before anything else can fail.
                    *thread_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(linked.clone());
                    let feed = linked.feed.clone();
                    if out
                        .send_blocking(LinkEvent::Linked {
                            host: id.clone(),
                            attempt,
                            linked,
                            world,
                            documents,
                        })
                        .is_err()
                    {
                        return;
                    }
                    follow(&id, attempt, &feed, &thread_stop, &out);
                }
            }
        });
    if let Err(error) = spawned {
        // Without the thread nothing could ever be heard of this core: say so the way a failed attempt does.
        let _ = failure_out.send_blocking(LinkEvent::Failed {
            host: failure_host,
            attempt,
            why: error.to_string(),
        });
    }
    Attempt {
        stop,
        linked: linked_slot,
    }
}

/// Stops the local background daemon (`hc` or `dgrn`) backing a saved core record.
///
/// # Parameters
/// - `host`: the core record whose session daemon should be stopped.
///
/// # Returns
/// `Ok(())` when `<program> server stop` succeeds, or an error string if the binary is missing or the stop fails.
pub fn stop_core(host: &DgrnHost) -> Result<(), String> {
    let launch = match host.kind() {
        CoreKind::HerdrCore => Launch::session(&host.session),
        CoreKind::DogrBackend => launch_after(dogr_hc::dgrn_bin::ensure(), &host.session)?,
    };
    link::stop_server(&launch)
}

/// Opens the connection: starts `hc connect` or `dgrn connect`, checks what the core reports, and starts the feed under
/// the record's connection id.
///
/// # Parameters
/// - `host`: the core's record.
/// - `launch`: how to start `<program> connect`.
/// - `attempt`: the attempt's number (the feed's epoch).
/// - `scratch`: whether the core is a scratch one (an older herdr-core of that kind is not updated).
///
/// # Returns
/// The open connection with the first world and documents, or the words of why not (the connection is closed again).
fn connect(
    host: &DgrnHost,
    launch: &Launch,
    attempt: u64,
    scratch: bool,
) -> Result<(Linked, World, DocumentSnapshot), String> {
    let (connection, versions) = match host.kind() {
        // The window's old way with its one core: update an older one, refuse one that does not fit.
        CoreKind::HerdrCore => {
            let (connection, versions) = session::open_core(launch, scratch)?;
            (connection, Some(versions))
        }
        CoreKind::DogrBackend => {
            let connection =
                link::connect_as(launch, OpenOptions::default(), BackendKind::DogrBackend)
                    .map_err(|error| error.message)?;
            if let Err(mismatch) = compat::check_abilities(&connection.info()) {
                let _ = connection.close();
                return Err(refusal(&mismatch));
            }
            (connection, None)
        }
    };
    // Whatever goes wrong from here on, the process behind the connection must not be left running.
    let refuse = |why: String| {
        let _ = connection.close();
        why
    };
    let id = host.connection_id();
    let (feed, world, documents) =
        Feed::start_for(&connection, id.clone(), attempt).map_err(|error| refuse(error.message))?;
    let live = backend::herdr_handle(&connection, id.clone(), &world).map_err(&refuse)?;
    // The computer the core runs on: the record keeps its id for the card of a core that is not connected.
    let host_id = backend::host_machine(&world, &id)
        .map(|machine| machine.machine.as_str().to_owned())
        .unwrap_or_default();
    Ok((
        Linked {
            live,
            feed: Arc::new(feed),
            host_id,
            versions,
        },
        world,
        documents,
    ))
}

/// Forwards what the feed reports until it ends, the screens are gone or the attempt is dropped.
///
/// # Parameters
/// - `host`: the id of the core's record.
/// - `attempt`: the attempt's number.
/// - `feed`: the follow-up of the core.
/// - `stop`: set when the attempt is dropped.
/// - `out`: where the events go.
fn follow(
    host: &str,
    attempt: u64,
    feed: &Feed,
    stop: &AtomicBool,
    out: &async_channel::Sender<LinkEvent>,
) {
    // The blocking read ends when the feed's channel closes: that happens when the watch ends, which closing the
    // connection (`Attempt::drop`) or the core's end causes.
    while let Ok(update) = feed.updates.recv_blocking() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let event = match update {
            Update::World(world) => LinkEvent::World {
                host: host.to_owned(),
                attempt,
                world,
            },
            Update::Documents(documents) => LinkEvent::Documents {
                host: host.to_owned(),
                attempt,
                documents,
            },
        };
        // A closed channel means the screens are gone: nothing is left to tell.
        if out.send_blocking(event).is_err() {
            return;
        }
    }
    if !stop.load(Ordering::SeqCst) {
        let why = feed.ended().map_or_else(
            || "the connection to the dogr-backend ended".to_owned(),
            |error| error.message,
        );
        let _ = out.send_blocking(LinkEvent::Lost {
            host: host.to_owned(),
            attempt,
            why,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A core record.
    fn host() -> DgrnHost {
        DgrnHost {
            id: "a1".to_owned(),
            name: "core a1".to_owned(),
            session: "default".to_owned(),
            host_id: None,
            hide_host: false,
        }
    }

    /// A program that does not exist is a failed attempt that says so, and the event names the record and the attempt.
    // TEST:dgrn_link::tests[a_missing_program_is_a_failed_attempt]
    #[test]
    fn a_missing_program_is_a_failed_attempt() {
        let (out, events) = async_channel::unbounded();
        let launch = Launch {
            program: PathBuf::from("/tmp/dogr-no-such-dgrn-program"),
            env: Vec::new(),
        };
        let _attempt = start_with(host(), launch, 7, out);
        let event = events
            .recv_blocking()
            .expect("the attempt reports a failure");
        match event {
            LinkEvent::Failed { host, attempt, why } => {
                assert_eq!((host.as_str(), attempt), ("a1", 7));
                assert!(!why.is_empty(), "the reason is told");
            }
            _ => panic!("a program that cannot run fails the attempt"),
        }
        // Nothing else follows a failed attempt: the thread ended, so the channel is closed.
        assert!(
            events.recv_blocking().is_err(),
            "no event after the failure"
        );
    }

    /// A herdr-core session is launched through `hc` with `HC_SESSION`; a given scratch launch is used as it is.
    // TEST:dgrn_link::tests[a_herdr_core_is_launched_by_its_session]
    #[test]
    fn a_herdr_core_is_launched_by_its_session() {
        let launch = Launch::session("work");
        assert_eq!(launch.env, vec![("HC_SESSION".into(), "work".into())]);
        // The record decides the kind, so the same session text can be either kind of core.
        let herdr = crate::dgrn_hosts::legacy_host("work");
        assert_eq!(herdr.kind(), CoreKind::HerdrCore);
        assert_eq!(host().kind(), CoreKind::DogrBackend);
    }

    /// No program found is a sentence that names `dgrn`; a found one makes the launch of the core's own session.
    // TEST:dgrn_link::tests[a_missing_program_is_told_in_words]
    #[test]
    fn a_missing_program_is_told_in_words() {
        // `Launch` has no `Debug`, so `expect_err` is not there: take the sentence by hand.
        let Err(why) = launch_after(None, "default") else {
            panic!("no program, no launch");
        };
        assert!(why.contains("dgrn") && why.contains("install"));
        let launch =
            launch_after(Some(PathBuf::from("/x/dgrn")), "work").expect("a program makes a launch");
        assert_eq!(launch.env, vec![("DGRN_SESSION".into(), "work".into())]);
    }

    /// Each way a core can be refused has its own sentence, naming the program the person has to update.
    // TEST:dgrn_link::tests[a_core_that_does_not_fit_is_refused_in_words]
    #[test]
    fn a_core_that_does_not_fit_is_refused_in_words() {
        let newer = refusal(&Mismatch::Newer { generation: 9 });
        assert!(newer.contains("generation 9") && newer.contains("update Dogr"));
        let lacking = refusal(&Mismatch::Missing(vec!["Documents".to_owned()]));
        assert!(lacking.contains("Documents") && lacking.contains("update dogr-backend"));
    }
}
