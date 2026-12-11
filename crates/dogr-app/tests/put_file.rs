//! Live check of the way a pasted file reaches the machine of a terminal: `terminal.put` on a real `hc`
//! (herdr-core), through [`dogr_app::attached_io::put_file`].
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-app --test put_file -- --ignored --nocapture`
//!
//! Isolation (AGENTS.md "Safety when testing"): `dogr_hc::scratch::IsolatedSession` gives the core its own session
//! `test-<pid>`, the four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`; the owner's `default`
//! session and Dogr are never touched, and the folder is removed when the test ends. The terminal is on this
//! computer, so the file lands on the same disk; what a terminal on another machine adds is only the transfer,
//! which the core does behind the same call.
use dogr_app::attached_io::put_file;
use dogr_app::session::start_options;
use dogr_hc::link;
use dogr_hc::scratch::IsolatedSession;
use dogr_shell::herdr::HerdrLive;
use dogr_shell::live::{Live, Route, Terminal};
use dogr_shell::{CallOptions, MachineAdmin, Origin, PaneId};

#[test]
#[ignore = "starts a herdr-core session (needs `hc` on PATH)"]
fn a_file_put_beside_a_terminal_lands_with_its_bytes() {
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    // The machine the scratch core runs on: the only one a fresh core lists.
    let machines = connection
        .list(&link::connection_id(), CallOptions::default())
        .expect("machine.list");
    let this = machines
        .iter()
        .find(|m| m.origin == Origin::Host)
        .expect("the core lists its own machine");
    // The window's own handle of this connection: the file goes through the library's `Terminals::put`.
    let live = std::sync::Arc::new(HerdrLive::with_host(
        connection.clone(),
        link::connection_id(),
        this.id.clone(),
        Route::UNIX_SOCKET,
    ));
    // What the views ask instead of the backend's name: herdr-core keeps its layout as a document the window writes and
    // applies every field of a start.
    let mut handles = dogr_app::backend::Handles::new();
    handles.insert(link::connection_id(), live.clone());
    assert!(!handles.arranges(&this.id));
    assert!(handles.start_support(&this.id).expect("open").folder);
    assert_eq!(
        dogr_app::backend::kind_of(&this.id),
        dogr_shell::BackendKind::Herdr
    );
    let options = start_options(
        live.start_support(),
        this.id.clone(),
        vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 60".to_owned()],
        None,
        Vec::new(),
        None,
    );
    let terminal = live
        .start(&options, CallOptions::default())
        .expect("terminal.run");
    let Terminal::Herdr(pane) = terminal else {
        panic!("a herdr-core start gives a herdr-core terminal");
    };

    // A name with a space and a non-ASCII letter, and bytes that are not text.
    let local = scratch.root.join("home").join("my picture 图.png");
    let bytes: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
    std::fs::write(&local, &bytes).unwrap();

    let there =
        put_file(live.as_ref(), &Terminal::Herdr(pane.clone()), &local).expect("terminal.put");
    eprintln!("landed at {there}");
    // The core cleans the name (a space and a non-ASCII letter become `_`) and keeps the extension, so `.png`
    // stays `.png`; the path it returns is the one to paste, never the local name.
    assert!(
        there.ends_with("my_picture__.png"),
        "the name is cleaned, the extension kept: {there}"
    );
    assert_eq!(std::fs::read(&there).unwrap(), bytes);

    // The same name again never replaces the first file.
    let again = put_file(live.as_ref(), &Terminal::Herdr(pane.clone()), &local)
        .expect("terminal.put again");
    assert_ne!(again, there);
    assert_eq!(std::fs::read(&there).unwrap(), bytes);

    // A terminal that does not exist is an error, not a path.
    let missing = PaneId::new(this.id.clone(), "t99999");
    assert!(put_file(live.as_ref(), &Terminal::Herdr(missing), &local).is_err());
    connection.close();
}
