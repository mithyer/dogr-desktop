//! Live check of the way a pasted file reaches the machine of a terminal: `terminal.put` on a real `hc`
//! (herdr-core), through [`dogr_app::core_io::put_file`].
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-app --test put_file -- --ignored --nocapture`
//!
//! Isolation (AGENTS.md "Safety when testing"): `dogr_hc::scratch::IsolatedSession` gives the core its own session
//! `test-<pid>`, the four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`; the owner's `default`
//! session and Dogr are never touched, and the folder is removed when the test ends. The terminal is on this
//! computer, so the file lands on the same disk; what a terminal on another machine adds is only the transfer,
//! which the core does behind the same call.
use dogr_app::core_io::put_file;
use dogr_hc::Core;
use dogr_hc::scratch::IsolatedSession;
use serde_json::json;

#[test]
#[ignore = "starts a herdr-core session (needs `hc` on PATH)"]
fn a_file_put_beside_a_terminal_lands_with_its_bytes() {
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let core = Core::connect(&scratch.launch()).expect("connect to the scratch core");
    let address = core
        .run(
            vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 60".to_owned()],
            None,
            json!({}),
            None,
            Some((80, 24)),
            json!({}),
        )
        .expect("terminal.run");

    // A name with a space and a non-ASCII letter, and bytes that are not text.
    let local = scratch.root.join("home").join("my picture 图.png");
    let bytes: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
    std::fs::write(&local, &bytes).unwrap();

    let there = put_file(&core, &address, &local).expect("terminal.put");
    eprintln!("landed at {there}");
    // The core cleans the name (a space and a non-ASCII letter become `_`) and keeps the extension, so `.png`
    // stays `.png`; the path it returns is the one to paste, never the local name.
    assert!(
        there.ends_with("my_picture__.png"),
        "the name is cleaned, the extension kept: {there}"
    );
    assert_eq!(std::fs::read(&there).unwrap(), bytes);

    // The same name again never replaces the first file.
    let again = put_file(&core, &address, &local).expect("terminal.put again");
    assert_ne!(again, there);
    assert_eq!(std::fs::read(&there).unwrap(), bytes);

    // A terminal that does not exist is an error, not a path.
    assert!(put_file(&core, "t99999", &local).is_err());
}
