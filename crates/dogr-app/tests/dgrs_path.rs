//! Live check that a terminal started on this computer finds the `dgrs` command: the terminal folder holds a link to the
//! app's program, the `PATH` built by [`dogr_app::dgrs_tool::terminal_path`] reaches the terminal through a real `hc`
//! (herdr-core), and the program run under the name `dgrs` is the command line of the library and not the window.
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-app --test dgrs_path -- --ignored --nocapture`
//!
//! Isolation (AGENTS.md "Safety when testing"): `dogr_hc::scratch::IsolatedSession` gives the core its own session
//! `test-<pid>`, the four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`; the owner's `default`
//! session and Dogr are never touched, and the folder is removed when the test ends. The terminal folder is made inside
//! that scratch folder too, never in the owner's settings folder.
// TEST:dgrs_tool::tests (the unit tests of the same module)
#![cfg(unix)]
use dogr_app::dgrs_tool::{prepare_terminal_folder, terminal_path};
use dogr_app::session::start_options;
use dogr_hc::link;
use dogr_hc::scratch::IsolatedSession;
use dogr_shell::herdr::HerdrLive;
use dogr_shell::live::{Live, Route};
use dogr_shell::{CallOptions, MachineAdmin, Origin};
use std::path::Path;
use std::time::{Duration, Instant};

#[test]
#[ignore = "starts a herdr-core session (needs `hc` on PATH)"]
fn a_terminal_of_this_computer_finds_the_dgrs_command() {
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    let machines = connection
        .list(&link::connection_id(), CallOptions::default())
        .expect("machine.list");
    let this = machines
        .iter()
        .find(|m| m.origin == Origin::Host)
        .expect("the core lists its own machine");
    let live = HerdrLive::with_host(
        connection.clone(),
        link::connection_id(),
        this.id.clone(),
        Route::UNIX_SOCKET,
    );

    // The folder of the terminals and the PATH made from it, as the window makes them (here in the scratch folder).
    let exe = Path::new(env!("CARGO_BIN_EXE_dogr-app"));
    let folder =
        prepare_terminal_folder(&scratch.root.join("config"), exe).expect("terminal folder");
    let path = terminal_path(&folder, std::env::var_os("PATH").as_deref()).expect("a path in text");

    // The terminal writes what it finds into a file; its own `PATH` is the one it was started with.
    let out = scratch.root.join("dgrs-out.txt");
    let script = format!(
        "{{ command -v dgrs; dgrs version; }} > '{}'",
        out.to_str().unwrap()
    );
    let options = start_options(
        live.start_support(),
        this.id.clone(),
        vec!["/bin/sh".to_owned(), "-c".to_owned(), script],
        None,
        Vec::new(),
        Some(path),
    );
    live.start(&options, CallOptions::default())
        .expect("terminal.run");

    // The program ends by itself; wait for its file (the core starts it a moment after the call returns).
    let began = Instant::now();
    let text = loop {
        match std::fs::read_to_string(&out) {
            Ok(text) if text.lines().count() >= 2 => break text,
            _ if began.elapsed() > Duration::from_secs(15) => {
                panic!("the terminal wrote nothing in 15 seconds")
            }
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    eprintln!("terminal said:\n{text}");
    let mut lines = text.lines();
    // The command is found through the folder of the link, not through some other `dgrs` on this computer.
    assert_eq!(
        lines.next(),
        Some(folder.join("dgrs").to_str().unwrap()),
        "the folder is first in the terminal's PATH"
    );
    // And it is the command line of the library: its version answers as JSON, no window opened.
    assert!(
        lines
            .next()
            .is_some_and(|l| l.contains("\"tool\":{\"name\":\"dgrs\"")),
        "the program answered as dgrs"
    );
    connection.close();
}
