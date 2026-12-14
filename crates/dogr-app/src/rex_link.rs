//! The connection to one Rex server and the thread that follows its world.
//!
//! One server of the person's list ([`RexHost`]) is reached either on a socket of this computer or through one `ssh`
//! forward (the library runs the system `ssh` itself). Opening a connection can take many seconds, so everything here
//! runs on a thread of its own and tells the window by [`LinkEvent`]s. The window decides what to do with them (see
//! `ui/rex_area.rs`); this module never touches a screen.
//!
//! A server on another computer (an `ssh` forward) opens on every system. Where there are no Unix sockets (Windows)
//! the library ends the forward in a port of `127.0.0.1` instead of a socket (library decision D56). A server on this
//! computer is a Unix socket and opens only on Unix; elsewhere [`start`] answers at once that it cannot be reached on
//! this system, so the same list works everywhere and nothing is compiled out of the shared code (rule 6 of
//! `AGENTS.md`: the difference sits in this one module).
// TEST:rex_link::tests (this file)
use crate::rex_hosts::RexHost;
use dogr_shell::live::Live;
use dogr_shell::rex::{RexLive, ServerFacts};
use dogr_shell::watch::{WatchState, WorldWatch};
use dogr_shell::{Error, World};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long a follower waits for a newer world before it looks at the stop flag and at the state of the watch.
const WAIT: Duration = Duration::from_millis(500);

/// The name this app gives itself in the hello of a Rex connection (the server lists it among its clients).
const CLIENT_NAME: &str = "dogr-desktop";

/// An open connection to a Rex server and what the window needs to use it.
#[derive(Clone)]
pub struct Linked {
    /// The connection with the calls both backends share; closing it also ends the forward under it.
    pub live: Arc<RexLive>,
    /// The follow-up of the server's world (the newest world is read from it, a refresh is asked of it).
    pub watch: Arc<dyn WorldWatch>,
    /// What the server said about itself in the handshake (its version and the identity of its host).
    pub facts: ServerFacts,
}

/// What a connection attempt and the follow-up that comes after it tell the window.
///
/// Every event carries the number of the attempt it belongs to, so the window can drop what a replaced attempt still
/// sends (an attempt is replaced when the person retries or the server is removed).
pub enum LinkEvent {
    /// The connection is open and the first world is in `world`.
    Linked {
        /// The id of the server's record ([`RexHost::id`]).
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// The connection.
        linked: Linked,
        /// The first world of the server.
        world: World,
    },
    /// The connection could not be opened; `why` is the library's own words and may be shown as they are.
    Failed {
        /// The id of the server's record.
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// Why not.
        why: String,
    },
    /// A newer world of an open connection.
    World {
        /// The id of the server's record.
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// The newest world.
        world: World,
    },
    /// An open connection ended (the server went away, the line broke or the watch was closed).
    Lost {
        /// The id of the server's record.
        host: String,
        /// The attempt this belongs to.
        attempt: u64,
        /// Why, in the library's words.
        why: String,
    },
}

/// A running attempt: ending it (by dropping it) stops the thread at its next look and closes the connection.
pub struct Attempt {
    /// Set by `Drop`; the thread ends at its next look.
    stop: Arc<AtomicBool>,
    /// The connection once it is open, so that dropping the attempt can close it (and the forward under it).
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
            linked.live.close();
        }
    }
}

/// Starts opening a server's connection on a thread of its own and following its world after that.
///
/// # Parameters
/// - `host`: the server's record (a copy is kept by the thread).
/// - `attempt`: the number of this attempt; a retry uses a higher one. It is also the epoch of the world's watch.
/// - `revive`: whether a Rex server of this computer that is not running may be started before the attempt gives up.
///   Only the moments the person can see (the app opening, its window coming back to the front, the person's own
///   retry) say yes; the timer of the automatic retries says no, so a server the person stopped on purpose is not
///   started again behind their back. It has no effect on a server of another computer.
/// - `out`: where the events go; the thread ends when every receiver is gone.
///
/// # Returns
/// The running attempt. Keep it for as long as the connection is wanted; dropping it ends everything.
// TEST:rex_link::tests[an_unreachable_socket_is_a_failed_attempt]
pub fn start(
    host: RexHost,
    attempt: u64,
    revive: bool,
    out: async_channel::Sender<LinkEvent>,
) -> Attempt {
    let failure_out = out.clone();
    let failure_host = host.id.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let linked_slot: Arc<std::sync::Mutex<Option<Linked>>> = Arc::new(std::sync::Mutex::new(None));
    let thread_stop = stop.clone();
    let thread_slot = linked_slot.clone();
    let spawned = std::thread::Builder::new()
        .name("dogr-rex-link".to_owned())
        .spawn(move || {
            let id = host.id.clone();
            match connect(&host, attempt, revive) {
                Err(error) => {
                    let _ = out.send_blocking(LinkEvent::Failed {
                        host: id,
                        attempt,
                        why: error.message,
                    });
                }
                Ok(linked) => {
                    // The attempt may have been dropped while the connection was opening: close it at once.
                    if thread_stop.load(Ordering::SeqCst) {
                        linked.live.close();
                        return;
                    }
                    let world = linked.watch.world();
                    // Keep a copy where `Attempt::drop` can reach it before anything else can fail.
                    *thread_slot
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(linked.clone());
                    let watch = linked.watch.clone();
                    if out
                        .send_blocking(LinkEvent::Linked {
                            host: id.clone(),
                            attempt,
                            linked,
                            world: world.clone(),
                        })
                        .is_err()
                    {
                        return;
                    }
                    follow(&id, attempt, watch.as_ref(), &world, &thread_stop, &out);
                }
            }
        });
    if let Err(error) = spawned {
        // Without the thread nothing could ever be heard of this server: say so the way a failed attempt does.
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

/// Waits for newer worlds and forwards them until the watch ends, the screens are gone or the attempt is dropped.
///
/// # Parameters
/// - `host`: the id of the server's record.
/// - `attempt`: the attempt's number.
/// - `watch`: the follow-up of the server's world.
/// - `first`: the world that was already sent with [`LinkEvent::Linked`].
/// - `stop`: set when the attempt is dropped.
/// - `out`: where the events go.
fn follow(
    host: &str,
    attempt: u64,
    watch: &dyn WorldWatch,
    first: &World,
    stop: &AtomicBool,
    out: &async_channel::Sender<LinkEvent>,
) {
    let mut seen = Some((first.epoch, first.seq));
    while !stop.load(Ordering::SeqCst) {
        match watch.wait_newer(seen, WAIT) {
            Some(world) => {
                seen = Some((world.epoch, world.seq));
                let event = LinkEvent::World {
                    host: host.to_owned(),
                    attempt,
                    world,
                };
                // A closed channel means the screens are gone: nothing is left to tell.
                if out.send_blocking(event).is_err() {
                    return;
                }
            }
            // Nothing newer within the wait: the connection is over only when the watch says so.
            None => {
                if let WatchState::Ended(error) = watch.state() {
                    if !stop.load(Ordering::SeqCst) {
                        let _ = out.send_blocking(LinkEvent::Lost {
                            host: host.to_owned(),
                            attempt,
                            why: error.message,
                        });
                    }
                    return;
                }
            }
        }
    }
}

/// Opens the connection to a server and starts the follow-up of its world. Blocks, so only a thread of its own calls it.
///
/// # Parameters
/// - `host`: the server's record.
/// - `epoch`: the epoch the world's watch carries.
/// - `revive`: whether a missing Rex server of this computer may be started (see [`start`]).
///
/// # Returns
/// The open connection, its watch and what the server said about itself.
///
/// # Errors
/// The library's errors: the address could not be used, `ssh` could not log in (an unknown or changed host key
/// included), no Rex server answers there, or the server is of a revision this app does not speak. A server on this
/// computer on a system without Unix sockets is an `Unsupported` error (see [`open_local`]).
// TEST:rex_link::tests[an_unreachable_socket_is_a_failed_attempt]
fn connect(host: &RexHost, epoch: u64, revive: bool) -> Result<Linked, Error> {
    use crate::rex_hosts::Endpoint;
    use dogr_shell::rex::{self, RemoteSocket, TunnelOptions};
    use dogr_shell::ssh::SshTarget;
    let options = rex::OpenOptions {
        client_name: CLIENT_NAME.to_owned(),
        client_version: env!("CARGO_PKG_VERSION").to_owned(),
        ..rex::OpenOptions::default()
    };
    let id = host.connection_id();
    let live = match &host.endpoint {
        Endpoint::Local { socket } => RexLive::new(
            // A server of this computer that is not running is started once, then the socket is dialled again.
            open_or_revive(
                || open_local(socket, options.clone()),
                || revive && crate::rex_probe::revive_here(),
            )?,
            id,
        ),
        Endpoint::Ssh { target } => {
            let target = SshTarget::parse(target)?;
            // The user's own `ssh` configuration and keys; the remote socket is found by asking the server's own tool.
            // `local_end` stays `Auto`: the library ends the forward in a socket on Unix and in a port of 127.0.0.1
            // where there are no Unix sockets (Windows). The port is open to every process of this computer while the
            // forward lives (library decision D56); the window shows nothing of it and never writes it to a file.
            let tunnel = TunnelOptions {
                remote: RemoteSocket::Discover,
                ..TunnelOptions::default()
            };
            RexLive::over_ssh(rex::open_over_ssh(&target, tunnel, options)?, id)
        }
    }
    .with_machine_name(host.name.clone());
    let facts = live.connection().facts().clone();
    let watch: Arc<dyn WorldWatch> = match live.watch(epoch) {
        Ok(watch) => Arc::from(watch),
        Err(error) => {
            // Do not leave the forward running behind a connection nobody follows.
            live.close();
            return Err(error);
        }
    };
    Ok(Linked {
        live: Arc::new(live),
        watch,
        facts,
    })
}

/// Opens something, and when that fails tries to bring the server back and opens it once more.
///
/// # Parameters
/// - `open`: opens the connection (called a second time only after a revival).
/// - `revive`: tries to start the missing server; `true` when one was started now.
///
/// # Returns
/// The opened thing. When nothing was revived the error is the first one; after a revival it is the error of the second
/// try, because that is the one that is about the server as it is now.
///
/// # Errors
/// The errors of `open`.
// TEST:rex_link::tests[a_revived_server_is_dialled_again, a_server_that_cannot_be_revived_is_dialled_once]
fn open_or_revive<T>(
    mut open: impl FnMut() -> Result<T, Error>,
    revive: impl FnOnce() -> bool,
) -> Result<T, Error> {
    match open() {
        Ok(opened) => Ok(opened),
        Err(first) => {
            if revive() {
                open()
            } else {
                Err(first)
            }
        }
    }
}

/// Opens the connection to the Rex server on this computer, which listens on a Unix socket.
///
/// # Parameters
/// - `socket`: the path as the record keeps it (a record that an earlier build saved percent-encoded is repaired here,
///   without rewriting the file).
/// - `options`: what the handshake says about this app.
///
/// # Returns
/// The open connection.
///
/// # Errors
/// The library's errors: nothing listens on the socket, or the server speaks another revision.
// TEST:rex_link::tests[an_unreachable_socket_is_a_failed_attempt]
#[cfg(unix)]
fn open_local(
    socket: &str,
    options: dogr_shell::rex::OpenOptions,
) -> Result<dogr_shell::rex::RexConnection, Error> {
    let socket = crate::rex_hosts::socket_to_dial(socket);
    dogr_shell::rex::RexConnection::open(
        Arc::new(dogr_shell::rex::UnixDialer::new(socket)),
        options,
    )
}

/// The system has no Unix sockets, so a Rex server on this computer cannot be reached (the add page says so and does not
/// keep such a server; this answer is for a record that came from somewhere else).
///
/// # Errors
/// Always, with a text that says so.
// TEST:rex_link::tests[an_unreachable_socket_is_a_failed_attempt]
#[cfg(not(unix))]
fn open_local(
    _socket: &str,
    _options: dogr_shell::rex::OpenOptions,
) -> Result<dogr_shell::rex::RexConnection, Error> {
    Err(Error::new(
        dogr_shell::ErrorKind::Unsupported,
        crate::i18n::t("desktop.rex.unavailable").to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rex_hosts::Endpoint;

    /// A server that cannot be reached is a failed attempt with the library's words, not a hang or a panic, and the
    /// attempt can be dropped afterwards.
    // TEST:rex_link::tests[an_unreachable_socket_is_a_failed_attempt]
    #[test]
    fn an_unreachable_socket_is_a_failed_attempt() {
        let (out, events) = async_channel::unbounded();
        let host = RexHost {
            id: "t1".to_owned(),
            name: "none".to_owned(),
            endpoint: Endpoint::Local {
                socket: "/tmp/dogr-no-such-rex-socket".to_owned(),
            },
            host_id: None,
        };
        let attempt = start(host, 7, false, out);
        let event = events
            .recv_blocking()
            .expect("the thread must tell what happened");
        match event {
            LinkEvent::Failed {
                host,
                attempt: number,
                why,
            } => {
                assert_eq!(host, "t1");
                assert_eq!(number, 7);
                assert!(!why.is_empty());
            }
            _ => panic!("expected a failed attempt"),
        }
        drop(attempt);
    }

    /// After a revival the connection is opened a second time, and its answer is the one that counts.
    // TEST:rex_link::tests[a_revived_server_is_dialled_again]
    #[test]
    fn a_revived_server_is_dialled_again() {
        let mut tries = 0;
        let opened = open_or_revive(
            || {
                tries += 1;
                if tries == 1 {
                    Err(Error::new(
                        dogr_shell::ErrorKind::Transport,
                        "nobody listens",
                    ))
                } else {
                    Ok(tries)
                }
            },
            || true,
        );
        assert_eq!(opened.ok(), Some(2));
    }

    /// Without a revival the connection is dialled once and the first error stays; a connection that opens at the first
    /// try never asks for a revival.
    // TEST:rex_link::tests[a_server_that_cannot_be_revived_is_dialled_once]
    #[test]
    fn a_server_that_cannot_be_revived_is_dialled_once() {
        let mut tries = 0;
        let failed: Result<u32, Error> = open_or_revive(
            || {
                tries += 1;
                Err(Error::new(
                    dogr_shell::ErrorKind::Transport,
                    "nobody listens",
                ))
            },
            || false,
        );
        assert_eq!(tries, 1);
        assert_eq!(
            failed.err().map(|error| error.message),
            Some("nobody listens".to_owned())
        );
        let opened: Result<u32, Error> =
            open_or_revive(|| Ok(1), || panic!("revived an open connection"));
        assert_eq!(opened.ok(), Some(1));
    }
}
