//! Live check of the app's Rex wiring against a scratch Rex server: the connection thread (`rex_link`), the start of
//! a terminal (`layout_io`) and the attach (`attached_io::open`), the first state a Rex terminal sends and the terminal screen built from it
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
// TEST:layout_io::{split_terminal, new_window_terminal, resize_split, swap_terminals}, rex_link::start, rex_layout::{tree_of, border_at}
#![cfg(unix)]

// The helper has more than this test needs (a scratch `sshd`, size-limited connections), so unused items are fine.
#[allow(dead_code)]
#[path = "../../../dogr-shell/tests/rexcommon/isolated.rs"]
mod isolated;

use dogr_app::attached_io;
use dogr_app::backend;
use dogr_app::identity;
use dogr_app::layout_io;
use dogr_app::rex_hosts::{Endpoint, RexHost};
use dogr_app::rex_layout;
use dogr_app::rex_link::{self, LinkEvent, Linked};
use dogr_app::rex_world::{self, Slot};
use dogr_app::split::{self, Side};
use dogr_app::store::{SplitDir, SplitNode};
use dogr_shell::live::{Live, StartOptions, Terminal};
use dogr_shell::rex::RexLive;
use dogr_shell::{
    CallOptions, Input, LinkState, MachineId, PaneId, ResizeOutcome, ScopedMachineId, StreamItem,
    World,
};
use dogr_term::restore::RestoreLimits;
use dogr_term::vt::Vt;
use std::time::{Duration, Instant};

/// Starts a terminal on a Rex server the way the window does (`Live::start`, a session of its own with the server's shell)
/// and gives its pane's key.
///
/// # Parameters
/// - `live`: the server's connection.
/// - `machine`: the server's machine.
fn start_terminal(live: &RexLive, machine: &dogr_shell::ScopedMachineId) -> Result<String, String> {
    let mut options = StartOptions::new();
    options.machine = Some(machine.clone());
    let terminal = live
        .start(&options, dogr_shell::CallOptions::default())
        .map_err(|why| format!("{why:#}"))?;
    backend::pane_of(&terminal, machine)
        .map(|pane| identity::pane_key(&pane))
        .ok_or_else(|| "the server started another kind of terminal".to_owned())
}

/// The address of a block of a session, as the library's layout command takes it.
///
/// # Parameters
/// - `session`: the session the block is in.
/// - `block`: the block's id (a pane key is turned into one by [`block_of`]).
fn block(session: &str, block: &str) -> Terminal {
    Terminal::Rex {
        session: session.to_owned(),
        block: block.to_owned(),
    }
}

/// The block id inside a pane key (the window keeps keys, the server wants ids).
///
/// # Parameters
/// - `key`: the pane's key.
fn block_of(key: &str) -> String {
    identity::parse_pane_key(key)
        .map(|pane| pane.0.native)
        .unwrap_or_else(|| "not a key".to_owned())
}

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
    let attempt = rex_link::start(host.clone(), 1, false, out);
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
    let key = start_terminal(live, &machine).expect("the server starts a terminal");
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
    // The window's own attach: a Rex terminal sends its state first and has an explicit owner of its size.
    let opened = attached_io::open(
        linked.live.clone(),
        terminal,
        (100, 30),
        false,
        Default::default(),
    )
    .expect("the terminal attaches with its state");
    assert!(opened.explicit_size, "a Rex terminal's size has an owner");
    assert!(
        opened.upload.is_none(),
        "a Rex terminal takes no pasted file"
    );
    let restore = opened
        .restore
        .expect("a Rex terminal sends its state first");
    let mut attachment = opened.attachment;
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

/// The window's tree of the tab that holds a pane, as `settle_splits` copies it from a world; `None` when the world has
/// no such pane or the tab has no tiled tree.
///
/// # Parameters
/// - `world`: a world of the server.
/// - `pane`: the pane's id.
fn tree_in(world: &World, pane: &PaneId) -> Option<SplitNode> {
    world
        .machines
        .iter()
        .flat_map(|machine| &machine.workspaces)
        .flat_map(|workspace| &workspace.tabs)
        .find(|tab| tab.panes.iter().any(|candidate| candidate.id == *pane))
        .and_then(rex_layout::tree_of)
}

/// How many tabs the workspace (session) of a pane has in a world.
///
/// # Parameters
/// - `world`: a world of the server.
/// - `pane`: a pane of the session.
fn tabs_around(world: &World, pane: &PaneId) -> Option<usize> {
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
        .map(|workspace| workspace.tabs.len())
}

#[test]
#[ignore = "needs a scratch Rex server: set DOGR_SHELL_REX to the rex program"]
fn rex_layout_edits_go_through_the_window_calls() {
    let mut rex = isolated::IsolatedRex::start();
    let host = RexHost {
        id: "live2".to_owned(),
        name: "scratch".to_owned(),
        endpoint: Endpoint::Local {
            socket: rex.socket.display().to_string(),
        },
        host_id: None,
    };
    let (out, events) = async_channel::unbounded();
    let attempt = rex_link::start(host.clone(), 1, false, out);
    let (linked, first): (Linked, World) =
        wait_for(&events, "the connection", |event| match event {
            LinkEvent::Linked {
                host: id,
                attempt: 1,
                linked,
                world,
            } if id == "live2" => Some((linked, world)),
            LinkEvent::Failed { why, .. } => panic!("the connection failed: {why}"),
            _ => None,
        });
    let machine: ScopedMachineId = rex_world::machines_of(&host, &Slot::Live(first))[0]
        .id
        .clone();
    let live: &RexLive = linked.live.as_ref();

    // What the views ask instead of the backend's name: the server arranges its own windows and applies no folder.
    let mut handles = backend::Handles::new();
    let handle: backend::Handle = linked.live.clone();
    handles.insert(dogr_app::rex_hosts::connection_of("live2"), handle);
    assert!(handles.arranges(&machine));
    assert!(!handles.start_support(&machine).expect("open").folder);
    assert_eq!(backend::kind_of(&machine), dogr_shell::BackendKind::Rex);

    // The header plus: a session with one terminal, a tree that is just that pane.
    let a_key = start_terminal(live, &machine).expect("the server starts a terminal");
    let a = identity::parse_pane_key(&a_key).expect("a key");
    let (session, _) = wait_for(&events, "the terminal in the world", |event| match event {
        LinkEvent::World { world, .. } => session_of(&world, &a).map(|s| (s, world)),
        _ => None,
    });

    // Split right: the server starts the terminal and lays it out; the world shows the pair side by side.
    let b_key = layout_io::split_terminal(
        live,
        &machine,
        &block(&session, &a.0.native),
        SplitDir::Right,
    )
    .expect("the server splits");
    let b = identity::parse_pane_key(&b_key).expect("a key");
    let tree = wait_for(&events, "the split in the world", |event| match event {
        LinkEvent::World { world, .. } => {
            tree_in(&world, &a).filter(|tree| split::leaves(tree).contains(&b_key.as_str()))
        }
        _ => None,
    });
    let SplitNode::Split { dir, ratio, .. } = &tree else {
        panic!("a split, got {tree:?}");
    };
    assert_eq!(*dir, SplitDir::Right);
    assert!((ratio - 0.5).abs() < 0.01, "an even split, got {ratio}");
    println!("LIVE split: {a_key} | {b_key}");

    // Move the divider the way the window does: name the border by one pane on each side, ask for 70 %.
    let border = rex_layout::border_at(&tree, &[]).expect("the root split has a border");
    assert!(border.is_in(&tree));
    // The window sends the share its pointer ended with; here it is 70 %.
    let border = rex_layout::Border {
        ratio: 0.7,
        ..border
    };
    layout_io::resize_split(
        live,
        &block(&session, &block_of(&border.before)),
        &block(&session, &block_of(&border.after)),
        &border,
    )
    .expect("the server resizes");
    let tree = wait_for(&events, "the new share in the world", |event| match event {
        LinkEvent::World { world, .. } => tree_in(&world, &a).filter(
            |tree| matches!(tree, SplitNode::Split { ratio, .. } if (ratio - 0.7).abs() < 0.01),
        ),
        _ => None,
    });
    println!("LIVE resized: {tree:?}");

    // Swap places: the panes change sides and the share stays with the place.
    layout_io::swap_terminals(
        live,
        &block(&session, &block_of(&a_key)),
        &block(&session, &block_of(&b_key)),
    )
    .expect("the server swaps");
    let swapped = wait_for(&events, "the swap in the world", |event| match event {
        LinkEvent::World { world, .. } => {
            tree_in(&world, &a).filter(|tree| split::leaves(tree).first() == Some(&b_key.as_str()))
        }
        _ => None,
    });
    let SplitNode::Split { ratio, .. } = &swapped else {
        panic!("a split, got {swapped:?}");
    };
    assert!((ratio - 0.7).abs() < 0.01, "the share stays with the place");
    // The window's own swap gives the same picture, so its wait for the server ends at once.
    let mut local = tree.clone();
    assert!(split::swap_leaves(&mut local, &a_key, &b_key));
    assert!(
        rex_layout::same_shape(&local, &swapped),
        "the window's prediction {local:?} and the server's {swapped:?} must be the same layout"
    );

    // Split the first pane down: three panes in one tab; the new one is in the lower half of the first place.
    let c_key = layout_io::split_terminal(
        live,
        &machine,
        &block(&session, &b.0.native),
        SplitDir::Down,
    )
    .expect("the server splits again");
    let three = wait_for(
        &events,
        "the second split in the world",
        |event| match event {
            LinkEvent::World { world, .. } => {
                tree_in(&world, &a).filter(|tree| split::leaves(tree).contains(&c_key.as_str()))
            }
            _ => None,
        },
    );
    assert_eq!(split::leaves(&three).len(), 3);
    // The border of the inner split is found by the first pane of each side, as the window names it.
    let inner =
        rex_layout::border_at(&three, &[Side::First]).expect("the inner split has a border");
    assert_eq!(inner.before, b_key);
    assert_eq!(inner.after, c_key);
    println!("LIVE three panes: {three:?}");

    // A plus on the card: a second window in the session, with its own terminal.
    let d_key = layout_io::new_window_terminal(live, &machine, &block(&session, &a.0.native))
        .expect("the server opens a window");
    let d = identity::parse_pane_key(&d_key).expect("a key");
    wait_for(
        &events,
        "the second window in the world",
        |event| match event {
            LinkEvent::World { world, .. } => (tabs_around(&world, &d) == Some(2)).then_some(()),
            _ => None,
        },
    );
    println!("LIVE new window: {d_key}");

    // Refused input comes back as words, and nothing changes.
    let refused = layout_io::swap_terminals(
        live,
        &block(&session, &block_of(&a_key)),
        &block(&session, &block_of(&a_key)),
    );
    assert!(refused.is_err(), "a pane cannot swap with itself");
    let nobody = layout_io::swap_terminals(
        live,
        &block(&session, &block_of(&a_key)),
        &block(&session, &block_of("not a key")),
    );
    assert!(nobody.is_err(), "a pane key that cannot be read is refused");

    drop(attempt);
    drop(linked);
    let left = rex.shutdown();
    assert!(left.is_empty(), "processes left behind: {left:?}");
}
