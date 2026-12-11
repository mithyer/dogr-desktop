//! Live check of "Install and start" of the add page against Rex's real release server (macOS): the real list, the real
//! zip (about 17 MB), the real `rex` program, a real server start and stop. It touches only a scratch home folder.
//!
//! It must run with a scratch `HOME`, because the start of the server (`rex_probe::start_here`) reads `HOME` and `PATH`
//! like the app does, and the person's own Rex must never be reached. The test refuses to run when `HOME` is not a
//! folder of `/tmp/dogr-rex-install-*`. Cargo itself needs the real `HOME`, so build the test first and run the
//! binary directly:
//!
//! ```text
//! cargo test -p dogr-app --test rex_install_live --no-run      # prints the path of the test binary
//! mkdir -p /tmp/dogr-rex-install-home
//! HOME=/tmp/dogr-rex-install-home PATH=/usr/bin:/bin <binary> --ignored --nocapture
//! rm -rf /tmp/dogr-rex-install-home
//! ```
// TEST:rex_install::{install}, rex_probe::{start_here, probe_here}
#![cfg(target_os = "macos")]

use dogr_app::rex_install::{self, Problem};
use dogr_app::rex_probe::{self, RexProbe};
use std::path::PathBuf;

/// The scratch home, or a panic when `HOME` could reach the person's own files.
fn scratch_home() -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME is not set"));
    let ok = home
        .to_str()
        .is_some_and(|text| text.starts_with("/tmp/dogr-rex-install-"));
    assert!(ok, "refusing to run with HOME={}", home.display());
    home
}

/// The whole path of the button: nothing found, install, the server runs, a second install is refused, stop.
#[test]
#[ignore = "downloads the real Rex program; needs a scratch HOME, see the file's header"]
fn install_start_find_and_stop() {
    let home = scratch_home();
    // PATH must not hold another `rex` (the run line above keeps it to the system folders), and this computer has no
    // Rex.app, whose own copy of the program would be found as a fallback.
    assert_eq!(rex_probe::probe_here(), RexProbe::NotInstalled);

    let source = rex_install::Source::official().expect("this processor has a zip");
    let program = rex_install::install(&home, &source).expect("the install works");
    assert_eq!(program, home.join(".local/bin/rex"));
    // No staging folder and no zip are left beside the program.
    let names: Vec<_> = std::fs::read_dir(home.join(".local/bin"))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["rex".to_owned()]);

    // The install starts nothing: the program is found, and its server is off until the button's next step.
    assert_eq!(rex_probe::probe_here(), RexProbe::NotRunning);
    let started = rex_probe::start_here();
    let RexProbe::Found(socket) = started else {
        panic!("expected a running server, got {started:?}");
    };
    assert!(socket.starts_with(home.to_str().unwrap()), "{socket}");
    // The path must be the plain one. Rex prints its endpoint as a URL (`Application%20Support`), and a path left
    // encoded names a file that does not exist: the first version of this button saved it so and the new machine was
    // offline with "entity not found" (2026-12-11). `starts_with(home)` above could not see that, because the encoded
    // path starts with the home folder too. On macOS the real path always holds a space (`Application Support`).
    assert!(!socket.contains('%'), "{socket}");
    assert!(socket.contains("Application Support"), "{socket}");
    let meta = std::fs::metadata(&socket).expect("the socket file is there");
    assert!(std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()));
    // And the connection really opens through it, the way the window dials a saved record.
    {
        use dogr_shell::rex::{OpenOptions, RexConnection, UnixDialer};
        let options = OpenOptions {
            client_name: "dogr-live-test".to_owned(),
            client_version: "0".to_owned(),
            ..OpenOptions::default()
        };
        let dialled = dogr_app::rex_hosts::socket_to_dial(&socket);
        assert_eq!(dialled, socket, "a plain path is dialled as it is");
        RexConnection::open(std::sync::Arc::new(UnixDialer::new(&socket)), options)
            .expect("a connection opens through the saved path");
    }
    assert_eq!(rex_probe::probe_here(), RexProbe::Found(socket));

    // A second install never replaces the program.
    assert_eq!(rex_install::install(&home, &source), Err(Problem::Exists));

    // Stop the scratch server again.
    let stopped = std::process::Command::new(&program)
        .args(["server", "stop"])
        .status()
        .unwrap();
    assert!(stopped.success());
    assert_eq!(rex_probe::probe_here(), RexProbe::NotRunning);
}
