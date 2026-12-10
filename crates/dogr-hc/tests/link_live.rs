//! Live check of how the window reaches herdr-core through the library (`dogr_hc::link`), against a core of its own.
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-hc --test link_live -- --ignored --nocapture --test-threads=1`
//!
//! Isolation (AGENTS.md "Safety"): `dogr_hc::scratch::IsolatedSession` gives the core its own session `test-<pid>`, the
//! four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`; the owner's `default` session and
//! Herdr.app are never touched, and the folder is removed when the test ends.
// TEST:crates/dogr-hc/src/link.rs[connect], crates/dogr-hc/src/compat.rs[check]
use dogr_hc::compat;
use dogr_hc::link;
use dogr_hc::scratch::IsolatedSession;
use dogr_shell::CallOptions;
use dogr_shell::herdr::ConnectionState;
use serde_json::json;
use std::time::Duration;

/// The window starts `hc connect` of a scratch session, the hello fits the app, a call is answered, and a close ends
/// the connection without leaving the child behind.
#[test]
#[ignore = "starts a herdr-core of its own; run by hand with --ignored"]
fn the_window_connects_and_the_core_answers() {
    let session = IsolatedSession::new();
    let connection = link::connect(&session.launch()).expect("connect to the scratch core");
    assert_eq!(
        compat::check(&connection.info()),
        Ok(()),
        "the core must fit this app"
    );
    assert_eq!(connection.state(), ConnectionState::Ready);
    for capability in compat::NEEDS {
        assert!(
            connection.info().supports(*capability),
            "the core lacks {capability:?}"
        );
    }
    // One real call: the list of terminals of a fresh core is empty.
    let reply = connection
        .call("terminal.list", json!({}), CallOptions::default())
        .expect("terminal.list");
    let terminals = reply
        .get("terminals")
        .and_then(|t| t.as_array())
        .expect("terminals array");
    assert!(terminals.is_empty(), "a fresh core runs no terminals");
    connection.close();
    assert!(
        connection.wait_closed(Duration::from_secs(5)).is_some(),
        "the connection ends after close"
    );
}

/// A program that cannot run is the typed error the install page is built on.
#[test]
#[ignore = "kept with the live tests so the whole error path is run by one command"]
fn a_missing_hc_is_the_install_error() {
    let launch = dogr_hc::Launch {
        program: "/nonexistent/dogr-test/hc".into(),
        env: Vec::new(),
    };
    let error = link::connect(&launch)
        .err()
        .expect("no program, no connection");
    assert_eq!(
        error.action,
        Some(dogr_shell::ActionRequired::BackendMissing)
    );
}
