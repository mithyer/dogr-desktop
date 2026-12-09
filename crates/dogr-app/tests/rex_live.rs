//! Live check of the app's Rex wiring against a scratch Rex server: the connection thread (`rex_link`), the start of
//! a terminal and the attach (`rex_io`), the first state a Rex terminal sends and the terminal screen built from it
//! (`dogr_term::vt::Vt::restore`), typing and reading output, the size, and closing one terminal.
//!
//! It is everything the window does for a Rex machine except drawing, which only a window can show. The scratch server
//! is the library's own helper (`dogr-shell/tests/rexcommon/isolated.rs`): a clean environment, a socket inside
//! `/tmp/dsr-<pid>`, and nothing of the person's Rex server or home reachable. Run it with
//!
//! ```text
//! DOGR_SHELL_REX=/path/to/rex cargo test -p dogr-app --test rex_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Clear `HC_SESSION` and `HC_SOCKET` first (nothing here uses herdr-core, but the rule is the project's).
// TEST:rex_io::{start_terminal, attach}, rex_link::start
#![cfg(unix)]

// The helper has more than this test needs (a scratch `sshd`, size-limited connections), so unused items are fine.
#[allow(dead_code)]
#[path = "../../../dogr-shell/tests/rexcommon/isolated.rs"]
mod isolated;

use dogr_app::identity;
use dogr_app::rex_hosts::{Endpoint, RexHost};
use dogr_app::rex_io;
use dogr_app::rex_link::{self, LinkEvent, Linked};
use dogr_app::rex_world::{self, Slot};
use dogr_shell::live::Terminal;
use dogr_shell::rex::RexLive;
use dogr_shell::{
    CallOptions, Input, LinkState, MachineId, PaneId, ResizeOutcome, ScopedMachineId, StreamItem,
    World,
};
use dogr_term::restore::RestoreLimits;
use dogr_term::vt::Vt;
use std::time::{Duration, Instant};

/// How long any one thing may take before the test calls it a failure.
const PATIENCE: Duration = Duration::from_secs(20);

/// Takes events until one matches, dropping the others (a world event arrives for every change of the server).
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

/// The session of a pane in a world (the workspace that holds it), when the world has the pane.
///
/// # Parameters
/// - `world`: a world of the server.
/// - `pane`: the pane's id.
fn session_of(world: &World, pane: &PaneId) -> Option<String> {
    world
        .machines
        .iter()
        .flat_map(|machine| &machine.workspaces)
        .find(|workspace| {
            workspace
                .tabs
                .iter()
                .any(|tab| tab.panes.iter().any(|candidate| candidate.id == *pane))
        })
        .map(|workspace| workspace.id.0.native.clone())
}

/// The text on a terminal screen (all of it, rows joined), through the selection the window's copy uses.
///
/// # Parameters
/// - `vt`: the screen.
fn screen_text(vt: &mut Vt) -> String {
    vt.select_all();
    vt.selection_text().unwrap_or_default()
}

#[test]
#[ignore = "needs a scratch Rex server: set DOGR_SHELL_REX to the rex program"]
fn a_rex_server_is_connected_started_attached_typed_into_and_closed() {
    let mut rex = isolated::IsolatedRex::start();
    let host = RexHost {
        id: "live1".to_owned(),
        name: "scratch".to_owned(),
        endpoint: Endpoint::Local {
            socket: rex.socket.display().to_string(),
        },
        host_id: None,
    };

    // 1. The connection thread opens the server and reports its first world.
    let (out, events) = async_channel::unbounded();
    let attempt = rex_link::start(host.clone(), 1, out);
    let (linked, first): (Linked, World) =
        wait_for(&events, "the connection", |event| match event {
            LinkEvent::Linked {
                host: id,
                attempt: 1,
                linked,
                world,
            } if id == "live1" => Some((linked, world)),
            LinkEvent::Failed { why, .. } => panic!("the connection failed: {why}"),
            _ => None,
        });
    let host_id = linked.facts.host_id.clone();
    assert!(!host_id.is_empty(), "the server must say who it is");
    println!(
        "LIVE connected: rex {} on {}, host_id {host_id}",
        linked.facts.rex_version, linked.facts.platform
    );

    // 2. What the window would show for it: the card of the connected server, with the record's connection in its key.
    let machines = rex_world::machines_of(&host, &Slot::Live(first));
    assert_eq!(machines.len(), 1, "one card for one server");
    let machine: ScopedMachineId = machines[0].id.clone();
    // The card says the server is connected, so the header plus and the "New space" command are offered for it.
    assert_eq!(machines[0].link, LinkState::Connected);
    println!("LIVE card: {:?} {:?}", machines[0].name, machines[0].link);
    assert_eq!(
        machine,
        ScopedMachineId::new(host.connection_id(), MachineId::new(host_id.clone())),
        "the card is keyed by the record's connection and the server's own identity"
    );

    // 3. Start a terminal the way the header plus does, then wait until the world lists it.
    let live: &RexLive = linked.live.as_ref();
    let key = rex_io::start_terminal(live, &machine).expect("the server starts a terminal");
    let pane = identity::parse_pane_key(&key).expect("the key of the new pane can be read back");
    assert_eq!(pane.0.machine, machine);
    let (session, world) = wait_for(
        &events,
        "the new terminal in the world",
        |event| match event {
            LinkEvent::World { world, .. } => session_of(&world, &pane).map(|s| (s, world)),
            _ => None,
        },
    );
    println!("LIVE started: pane {key} in session {session}");
    // The new session holds just that terminal, in one workspace of the card.
    let machine_world = world
        .machines
        .iter()
        .find(|m| m.id == machine)
        .expect("the machine stays in the world");
    assert_eq!(machine_world.workspaces.len(), 1);

    // 4. Attach: the first item is the state, and a screen is built from it.
    let terminal = Terminal::Rex {
        session: session.clone(),
        block: pane.0.native.clone(),
    };
    let (mut attachment, restore) =
        rex_io::attach(live, &terminal, (100, 30)).expect("the terminal attaches with its state");
    let mut vt = Vt::restore(&restore.bytes, &RestoreLimits::default())
        .expect("the state of a Rex terminal can be read");
    let handle = attachment.handle().clone();

    // 5. Type a calculation and read its result in the screen: the echo of the command has `$((`, the result does not.
    handle
        .send(Input::Bytes(b"echo dogr-$((20+22))\r".to_vec()))
        .expect("the input is accepted");
    let end = Instant::now() + PATIENCE;
    let mut seen = false;
    while Instant::now() < end && !seen {
        if let Ok(StreamItem::Output(bytes)) = attachment.recv_timeout(Duration::from_millis(200)) {
            vt.write(&bytes);
            handle.acknowledge(bytes.len());
            seen = screen_text(&mut vt).contains("dogr-42");
        }
    }
    assert!(
        seen,
        "the result of the typed command never reached the screen"
    );
    println!("LIVE typed: the result reached the screen");

    // 6. The window owns the size after attach (it takes it at once): a resize is accepted and comes back as a size.
    let outcome = handle
        .resize(90, 25)
        .expect("a resize is accepted by the call");
    assert_eq!(
        outcome,
        ResizeOutcome::Accepted,
        "this window owns the size"
    );
    let end = Instant::now() + PATIENCE;
    let mut resized = false;
    while Instant::now() < end && !resized {
        match attachment.recv_timeout(Duration::from_millis(200)) {
            Ok(StreamItem::Resize {
                cols: 90, rows: 25, ..
            }) => resized = true,
            Ok(StreamItem::Output(bytes)) => {
                vt.write(&bytes);
                handle.acknowledge(bytes.len());
            }
            _ => {}
        }
    }
    assert!(resized, "the server never confirmed the new size");
    println!("LIVE resized: 90x25 confirmed");

    // 7. Close only this terminal: the world stops listing it, and the stream says it is over.
    live.close_block(&session, &pane.0.native, CallOptions::default())
        .expect("one block closes");
    wait_for(
        &events,
        "the terminal gone from the world",
        |event| match event {
            LinkEvent::World { world, .. } => session_of(&world, &pane).is_none().then_some(()),
            _ => None,
        },
    );
    println!("LIVE closed: the world no longer lists the terminal");

    // 8. Dropping the attempt closes the connection; nothing of the scratch server may be left after the stop.
    drop(attachment);
    drop(attempt);
    drop(linked);
    let left = rex.shutdown();
    assert!(left.is_empty(), "processes left behind: {left:?}");
}
