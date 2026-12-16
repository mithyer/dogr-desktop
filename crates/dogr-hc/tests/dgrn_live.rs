//! Live check of a dogr-backend as a core of the window: the scratch session is its own world, the window connects to it
//! through `dogr_hc::link::connect_as` and the backend answers the calls the window needs.
//!
//! Run by hand (it starts a dogr-backend, so it is ignored by default). `DOGR_DGRN_BIN` must name the absolute path of
//! the dogr-backend program of a LOCAL BUILD (there is no default: a `dgrn` on `PATH` could be the owner's own):
//! `DOGR_DGRN_BIN=<build>/debug/dogr-backend cargo test -p dogr-hc --test dgrn_live -- --ignored --nocapture --test-threads=1`
//!
//! Isolation (AGENTS.md "Safety"): `IsolatedSession::new_dogr_backend` gives the backend its own session `test-<pid>`,
//! the four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-dgrn-test-<pid>`, and an empty `DGRN_SOCKET`; the
//! owner's `default` session is never touched, and the folder is removed when the test ends.
// TEST:crates/dogr-hc/src/scratch.rs[new_dogr_backend], crates/dogr-hc/src/link.rs[connect_as]
use dogr_hc::feed::Feed;
use dogr_hc::link;
use dogr_hc::scratch::IsolatedSession;
use dogr_shell::herdr::{ConnectionState, OpenOptions};
use dogr_shell::{BackendKind, CallOptions, ConnectionId};
use serde_json::json;
use std::time::Duration;

/// The window starts `dgrn connect` of a scratch session, the connection is labelled as a dogr-backend, the hello
/// carries what the window needs, a call is answered, and a close ends the connection.
#[test]
#[ignore = "starts a dogr-backend of its own; run by hand with --ignored and DOGR_DGRN_BIN"]
fn the_window_connects_to_a_dogr_backend() {
    let session = IsolatedSession::new_dogr_backend();
    let connection = link::connect_as(
        &session.launch(),
        OpenOptions::default(),
        BackendKind::DogrBackend,
    )
    .expect("connect to the scratch dogr-backend");
    assert_eq!(connection.state(), ConnectionState::Ready);
    let info = connection.info();
    assert_eq!(info.kind, BackendKind::DogrBackend);
    println!("dogr-backend says: version {:?}", info.version);
    // One real call: the list of terminals of a fresh backend is empty.
    let reply = connection
        .call("terminal.list", json!({}), CallOptions::default())
        .expect("terminal.list");
    let terminals = reply
        .get("terminals")
        .and_then(|t| t.as_array())
        .expect("terminals array");
    assert!(terminals.is_empty(), "a fresh backend runs no terminals");
    connection.close();
    assert!(
        connection.wait_closed(Duration::from_secs(5)).is_some(),
        "the connection ends after close"
    );
}

/// The scratch session is its own world: its socket is under its own folder, and nothing of it is left once it is dropped.
#[test]
#[ignore = "starts a dogr-backend of its own; run by hand with --ignored and DOGR_DGRN_BIN"]
fn the_scratch_session_is_its_own_world() {
    let root;
    {
        let session = IsolatedSession::new_dogr_backend();
        root = session.root.clone();
        // `dgrn server start` runs the backend of the scratch session only.
        assert!(
            session.hc(&["server", "start"]),
            "the scratch backend starts"
        );
        let state = root.join("state/dogr-backend");
        assert!(
            state.exists(),
            "the backend keeps its state under the scratch folder: {state:?}"
        );
        assert!(session.hc(&["server", "stop"]), "the scratch backend stops");
    }
    assert!(
        !root.exists(),
        "the scratch folder is removed with the session"
    );
}

/// The window follows a dogr-backend under a connection id of its own: every machine of the world carries it, so the
/// keys of this core never meet those of herdr-core (`local-core`), and the first world holds this computer.
#[test]
#[ignore = "starts a dogr-backend of its own; run by hand with --ignored and DOGR_DGRN_BIN"]
fn the_feed_follows_a_dogr_backend_under_its_own_connection_id() {
    let session = IsolatedSession::new_dogr_backend();
    let connection = link::connect_as(
        &session.launch(),
        OpenOptions::default(),
        BackendKind::DogrBackend,
    )
    .expect("connect to the scratch dogr-backend");
    let id = ConnectionId::new("dgrn-scratch");
    let (feed, world, documents) =
        Feed::start_for(&connection, id.clone(), 1).expect("start the feed");
    assert!(
        !world.machines.is_empty(),
        "a backend has at least its own machine"
    );
    for machine in &world.machines {
        assert_eq!(machine.id.connection, id, "every machine carries the id");
    }
    println!(
        "machines: {}, document epoch {}",
        world.machines.len(),
        documents.epoch
    );
    drop(feed);
    connection.close();
    let _ = connection.wait_closed(Duration::from_secs(5));
}

/// The version check of the finder accepts the local build and refuses herdr-core (it only runs `--version`, no core
/// is started).
#[test]
#[ignore = "needs DOGR_DGRN_BIN; run by hand with --ignored"]
fn the_finder_knows_a_dogr_backend_by_its_version_line() {
    let bin = std::path::PathBuf::from(std::env::var_os("DOGR_DGRN_BIN").expect("DOGR_DGRN_BIN"));
    let line = dogr_hc::dgrn_bin::version(&bin).expect("the local build answers as dgrn");
    assert!(line.starts_with("dgrn "), "{line}");
    // herdr-core answers `hc ...`, so it is not taken for a dogr-backend.
    if let Some(hc) = dogr_hc::core_bin::found().or_else(|| dogr_hc::core_bin::find(None)) {
        assert_eq!(dogr_hc::dgrn_bin::version(&hc), None);
    }
}
