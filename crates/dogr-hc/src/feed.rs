//! Carries what the library's watch learns to a screen: the newest [`World`] and the newest [`DocumentSnapshot`] of Dogr's
//! own documents, each as soon as it changes.
//!
//! The library's [`Watch`] keeps the newest values in a shared slot and wakes a reader that waits for something newer. The
//! screens want an `async_channel` they can await on the executor, so two small threads wait on the slot and forward what
//! they find. They never touch the screens, only send; the channel closing is how a screen learns that the core is gone.
// TEST:feed::tests (this file), live[the_watch_follows_terminals_and_documents] (crates/dogr-hc/tests/live.rs)
use dogr_shell::herdr::{Connection, DocumentSnapshot, Watch, WatchConfig, WatchState};
use dogr_shell::{ConnectionId, Error, World};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The name of Dogr's own layout document on every machine (what `store::layout` reads and writes).
pub const DOCUMENT: &str = "dogr-workspaces";

/// The name of Dogr's document of "who looked at which terminal" on every machine (what `seen_share` reads and writes):
/// the one thing every window that follows the same core agrees on, so a finished turn that one window showed is not news
/// in the others. It is a document of its own, not a field of [`DOCUMENT`], because an older Dogr reads that one strictly
/// and would take a new field for a format it cannot use.
pub const SEEN_DOCUMENT: &str = "dogr-seen";

/// The name of the document in which dogr-pi-commander says which space of a machine has a commander, and in which terminal it
/// runs. Its start command `dgrm` writes it; the window only reads it (`commander` in dogr-app). The name is the other
/// project's (`CLAIMS` in its `src/scope.ts`).
pub const COMMANDER_DOCUMENT: &str = "dogr-pi-commander";

/// The label that names a terminal's space (herdr-app's own). The library reads it to put a terminal in a workspace; the
/// window writes it onto the terminals it starts.
pub const SPACE_LABEL: &str = "herdr.space";

/// The label that names a terminal's tab (herdr-app's own), written like [`SPACE_LABEL`].
pub const TAB_LABEL: &str = "herdr.tab";

/// The label that marks a floating terminal (see `docs/design.md`, "Floating terminals"): the library lists such a terminal
/// in `Machine::unplaced`, in no workspace and no tab, so no list shows it. Its value is the number of the process of the app
/// that made it, so that a terminal left behind by an app that is gone can be told; an empty value means it is a floating
/// terminal no more.
pub const FLOAT_LABEL: &str = "dogr.float";

/// How long a forwarder waits for something newer before it looks at the stop flag and at the state of the watch.
const WAIT: Duration = Duration::from_millis(500);

/// One change the screens are told about.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// A newer world: machines, workspaces, tabs and panes.
    World(World),
    /// A newer set of Dogr's own documents (the layout of each machine).
    Documents(DocumentSnapshot),
}

/// A running watch of one core with its two forwarders. Dropping it stops all of them.
pub struct Feed {
    /// Each change, newest last. The first world and the first documents are NOT in it: [`Feed::start`] returns them. When
    /// the core is lost the channel closes: the screens show the machines as offline and may start a new feed.
    pub updates: async_channel::Receiver<Update>,
    /// The library's watch; the forwarders hold it too, so it lives until the last of them has seen the stop flag.
    watch: Arc<Watch>,
    /// Set by `Drop`: the forwarders end at their next look.
    stop: Arc<AtomicBool>,
}

impl Feed {
    /// Starts following a core.
    ///
    /// # Parameters
    /// - `connection`: the connection; the watch keeps its own clone.
    /// - `epoch`: the incarnation of this feed. A caller that opens a new connection after the old one was lost passes a
    ///   higher number, so a late world of the old feed can be told and dropped.
    ///
    /// # Returns
    /// The feed with the first world and the first documents, or why the watch could not start.
    ///
    /// # Errors
    /// `Unsupported` for a core without an event stream, and the errors of opening the event channel.
    // TEST:live[the_watch_follows_terminals_and_documents]
    pub fn start(
        connection: &Connection,
        epoch: u64,
    ) -> Result<(Feed, World, DocumentSnapshot), Error> {
        Self::start_for(connection, crate::link::connection_id(), epoch)
    }

    /// Starts following a core under a connection id of the caller's choosing: the id is part of every machine key the
    /// world carries, so each connection of the window (herdr-core, a dogr-backend record) needs its own.
    ///
    /// # Parameters
    /// - `connection`: the connection; the watch keeps its own clone.
    /// - `id`: the connection id the world's machines are made under (`local-core` for the window's herdr-core).
    /// - `epoch`: as for [`Feed::start`].
    ///
    /// # Returns
    /// As [`Feed::start`].
    ///
    /// # Errors
    /// As [`Feed::start`].
    // TEST:dgrn_live[the_feed_follows_a_dogr_backend_under_its_own_connection_id]
    pub fn start_for(
        connection: &Connection,
        id: ConnectionId,
        epoch: u64,
    ) -> Result<(Feed, World, DocumentSnapshot), Error> {
        let mut config = WatchConfig::new(id, epoch);
        config.unplaced_label = Some(FLOAT_LABEL.to_owned());
        config.documents = [DOCUMENT, SEEN_DOCUMENT, COMMANDER_DOCUMENT]
            .map(str::to_owned)
            .to_vec();
        let watch = Arc::new(Watch::start(connection, config)?);
        let world = watch.world();
        let documents = watch.documents();
        let (out, updates) = async_channel::unbounded();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = (world.epoch, world.seq);
        spawn_forwarder(
            "dogr-feed-world",
            watch.clone(),
            stop.clone(),
            out.clone(),
            Some(seen),
            |watch, seen| {
                watch
                    .wait_newer(seen, WAIT)
                    .map(|world| ((world.epoch, world.seq), Update::World(world)))
            },
        );
        let seen = (documents.epoch, documents.seq);
        spawn_forwarder(
            "dogr-feed-documents",
            watch.clone(),
            stop.clone(),
            out,
            Some(seen),
            |watch, seen| {
                watch.wait_documents_newer(seen, WAIT).map(|documents| {
                    (
                        (documents.epoch, documents.seq),
                        Update::Documents(documents),
                    )
                })
            },
        );
        Ok((
            Feed {
                updates,
                watch,
                stop,
            },
            world,
            documents,
        ))
    }

    /// Reads machines, terminals and documents again at once (after adding a machine, after a login).
    pub fn refresh(&self) {
        self.watch.refresh();
    }

    /// The newest world, read from the slot (the screens use [`Feed::updates`]; this is for a check that wants the value now).
    pub fn world(&self) -> World {
        self.watch.world()
    }

    /// Why the watch is over, for a screen whose [`Feed::updates`] channel has closed and that wants to tell the person.
    ///
    /// # Returns
    /// The library's error when the core is gone, the stream broke or the connection was closed; `None` while the watch
    /// still follows its core.
    // TEST:dgrn_live[the_feed_follows_a_dogr_backend_under_its_own_connection_id]
    pub fn ended(&self) -> Option<Error> {
        match self.watch.status().state {
            WatchState::Ended(error) => Some(error),
            WatchState::Live => None,
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// What a forwarder waits with: the watch and the numbers of what the caller holds; the answer is the numbers of
/// something newer and its update, or nothing when the wait ended without a change.
type WaitFn = fn(&Watch, Option<(u64, u64)>) -> Option<((u64, u64), Update)>;

/// Starts one forwarder thread.
///
/// # Parameters
/// - `name`: the thread's name.
/// - `watch`: the watch to wait on.
/// - `stop`: set when the feed is dropped.
/// - `out`: where the changes go; the thread ends when every receiver is gone.
/// - `seen`: `(epoch, seq)` of what the caller already holds.
/// - `wait`: waits up to [`WAIT`] for something newer than `seen` and returns its numbers and the update.
fn spawn_forwarder(
    name: &str,
    watch: Arc<Watch>,
    stop: Arc<AtomicBool>,
    out: async_channel::Sender<Update>,
    mut seen: Option<(u64, u64)>,
    wait: WaitFn,
) {
    let spawned = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match wait(&watch, seen) {
                    Some((numbers, update)) => {
                        seen = Some(numbers);
                        // A closed channel means the screens are gone: nothing is left to tell.
                        if out.send_blocking(update).is_err() {
                            return;
                        }
                    }
                    // Nothing newer within the wait: end only when the watch has ended too (the core is gone). The
                    // `out` of this thread is dropped then, and the channel closes once the other forwarder ends.
                    None => {
                        if watch.status().state != WatchState::Live {
                            return;
                        }
                    }
                }
            }
        });
    if let Err(error) = spawned {
        // Without a forwarder the screens would never hear of a change; ending the channel is the honest signal.
        eprintln!("dogr: cannot start a feed thread: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_float_label_and_the_document_name_are_the_ones_the_files_use() {
        // These texts are written into the owner's core (a label on a terminal, two document names): changing them would
        // strand what is already there.
        assert_eq!(FLOAT_LABEL, "dogr.float");
        assert_eq!(DOCUMENT, "dogr-workspaces");
        assert_eq!(SEEN_DOCUMENT, "dogr-seen");
        assert_eq!(COMMANDER_DOCUMENT, "dogr-pi-commander");
    }
}
