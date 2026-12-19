//! Live check of the app's dogr-backend wiring against a scratch dogr-backend: the way the window finds the program
//! (`dgrn_bin::ensure`), the connection thread (`dgrn_link::start`), the first world under the record's connection id,
//! a terminal started through the connection, and the call the add page makes for a machine (`machines::add_machine`).
//!
//! It is everything the window does for a dogr-backend core except drawing, which only a window can show. Nothing here
//! may reach the person's own backend, so the test REFUSES to run unless the environment is a scratch one that the
//! caller made. Run it like this (the build is a local build of dogr-backend; `dgrn` is a link to it in a scratch
//! folder, which is also the only place the finder looks):
//!
//! ```text
//! S=/tmp/dogr-app-dgrn-live; mkdir -p $S/home $S/state $S/config $S/data $S/cache $S/bin
//! ln -sf <path of the dogr-backend program> $S/bin/dgrn
//! env -i PATH=/usr/bin:/bin HOME=$S/home XDG_STATE_HOME=$S/state XDG_CONFIG_HOME=$S/config XDG_DATA_HOME=$S/data \
//!   XDG_CACHE_HOME=$S/cache DOGR_DGRN_DIRS=$S/bin DGRN_SOCKET= DOGR_DGRN_LIVE=1 \
//!   <this test binary> --ignored --nocapture --test-threads=1
//! ```
//!
//! The test stops the scratch session (`dgrn server stop`) when it ends; remove the folder afterwards.
// TEST:dgrn_link::start, dgrn_bin::ensure, machines::add_machine
#![cfg(unix)]

use dogr_app::backend;
use dogr_app::dgrn_hosts::DgrnHost;
use dogr_app::dgrn_link::{self, LinkEvent};
use dogr_hc::machines::{AddRequest, add_machine};
use dogr_shell::live::{Live, StartOptions};
use dogr_shell::{CallOptions, PaneId, World};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long any one thing may take before the test calls it a failure.
const PATIENCE: Duration = Duration::from_secs(30);

/// Where the scratch folder is (the caller made it; its name is checked so that nothing else is ever removed).
const SCRATCH_PREFIX: &str = "/tmp/dogr-app-dgrn-";

/// Stops the scratch session when the test ends, whatever the way.
struct StopSession {
    /// The session name the test used (`DGRN_SESSION`).
    session: String,
}

impl Drop for StopSession {
    fn drop(&mut self) {
        // The environment is the scratch one (checked at the start), so this reaches the scratch session only.
        let _ =
            Command::new(dogr_hc::dgrn_bin::ensure().unwrap_or_else(dogr_hc::dgrn_bin::program))
                .args(["server", "stop"])
                .env("DGRN_SESSION", &self.session)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
    }
}

/// Refuses to go on unless the environment is the scratch one the module text describes.
///
/// # Returns
/// The folder of the `dgrn` link the finder is limited to.
///
/// # Panics
/// When the person's own home, state folder or socket could be reached.
fn scratch_bin_dir() -> PathBuf {
    assert_eq!(
        std::env::var("DOGR_DGRN_LIVE").as_deref(),
        Ok("1"),
        "set DOGR_DGRN_LIVE=1 and a scratch environment (see the module text)"
    );
    let home = std::env::var("HOME").expect("HOME");
    assert!(
        home.starts_with(SCRATCH_PREFIX),
        "HOME must be under {SCRATCH_PREFIX}: {home}"
    );
    let state = std::env::var("XDG_STATE_HOME").expect("XDG_STATE_HOME");
    assert!(
        state.starts_with(SCRATCH_PREFIX),
        "XDG_STATE_HOME must be scratch: {state}"
    );
    assert!(
        std::env::var_os("DGRN_SOCKET").is_none_or(|v| v.is_empty()),
        "DGRN_SOCKET must be empty or unset"
    );
    let dirs = std::env::var_os("DOGR_DGRN_DIRS").expect("DOGR_DGRN_DIRS");
    let dir = std::env::split_paths(&dirs).next().expect("one folder");
    assert!(
        dir.to_string_lossy().starts_with(SCRATCH_PREFIX),
        "DOGR_DGRN_DIRS must be scratch: {dir:?}"
    );
    dir
}

/// Takes events until one matches, dropping the others (a world event arrives for every change of the core).
///
/// # Parameters
/// - `events`: where the connection thread sends.
/// - `what`: what is waited for (for the failure text).
/// - `pick`: returns `Some` for the event that is wanted.
///
/// # Panics
/// When nothing matches within [`PATIENCE`].
fn wait_for<T>(
    events: &async_channel::Receiver<LinkEvent>,
    what: &str,
    mut pick: impl FnMut(LinkEvent) -> Option<T>,
) -> T {
    let end = Instant::now() + PATIENCE;
    while Instant::now() < end {
        match events.try_recv() {
            Ok(event) => {
                if let Some(found) = pick(event) {
                    return found;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    panic!("waited {PATIENCE:?} for {what}");
}

/// Whether a world holds the pane.
///
/// # Parameters
/// - `world`: a world of the core.
/// - `pane`: the pane's id.
fn has_pane(world: &World, pane: &PaneId) -> bool {
    world
        .machines
        .iter()
        .flat_map(|machine| &machine.workspaces)
        .flat_map(|workspace| &workspace.tabs)
        .any(|tab| tab.panes.iter().any(|candidate| candidate.id == *pane))
}

/// The window's whole path for a core: the program is found, the core connects, its machines carry the record's
/// connection id, a terminal started through the connection shows up in the next world, and adding a machine that
/// cannot be reached ends in an error the add page can show (and never in a hang or a panic).
#[test]
#[ignore = "starts a dogr-backend of its own; run by hand in a scratch environment (see the module text)"]
fn a_core_is_found_connected_and_used_like_the_window_does() {
    let bin_dir = scratch_bin_dir();
    let session = format!("live-{}", std::process::id());
    let _stop = StopSession {
        session: session.clone(),
    };

    // 1. The finder looks only where the caller said, and finds the link.
    let found = dogr_hc::dgrn_bin::ensure().expect("the finder knows the scratch dgrn");
    assert!(
        found.starts_with(&bin_dir),
        "found {found:?}, expected a program under {bin_dir:?}"
    );
    println!("program: {found:?}");

    // 2. The connection thread, the same call the window makes.
    let host = DgrnHost {
        id: "live".to_owned(),
        name: "Scratch core".to_owned(),
        session: session.clone(),
        host_id: None,
        hide_host: false,
    };
    let (out, events) = async_channel::unbounded();
    let _attempt = dgrn_link::start(host.clone(), 1, out, None);
    let (linked, world) = wait_for(&events, "the first world", |event| match event {
        LinkEvent::Linked { linked, world, .. } => Some((linked, world)),
        LinkEvent::Failed { why, .. } => panic!("the connection failed: {why}"),
        _ => None,
    });
    assert!(
        !world.machines.is_empty(),
        "a core has at least its own machine"
    );
    for machine in &world.machines {
        assert_eq!(
            machine.id.connection,
            host.connection_id(),
            "every machine carries the record's connection id"
        );
    }
    println!(
        "machines: {}, host id: {}",
        world.machines.len(),
        linked.host_id
    );
    let machine = world.machines[0].id.clone();

    // 3. A terminal started through the connection (the call a card's plus makes) shows up in the next world.
    let mut options = StartOptions::new();
    options.machine = Some(machine.clone());
    let terminal = linked
        .live
        .start(&options, CallOptions::default())
        .expect("start a terminal on the core");
    let pane = backend::pane_of(&terminal, &machine).expect("a pane of the terminal");
    wait_for(
        &events,
        "the new terminal in a world",
        |event| match event {
            LinkEvent::World { world, .. } if has_pane(&world, &pane) => Some(()),
            LinkEvent::Lost { why, .. } => panic!("the connection was lost: {why}"),
            _ => None,
        },
    );

    // 4. The call of the add page. An address nothing listens on must end in an error with words, in good time.
    let started = Instant::now();
    let refused = add_machine(
        linked.live.as_ref(),
        &AddRequest {
            target: "127.0.0.1:1".to_owned(),
            name: "unreachable".to_owned(),
            session: String::new(),
            via: String::new(),
            temporary: false,
        },
    );
    println!("add answered in {:?}: {refused:?}", started.elapsed());
    assert!(
        refused.is_err(),
        "a machine nobody answers for must not be added"
    );
}
