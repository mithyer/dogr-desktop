//! Live check against a real `hc` (herdr-core): a real shell behind `hc connect`, its bytes fed into
//! `dogr_term::vt::Vt`, and a typed command read back from the screen.
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-hc --test live -- --ignored --nocapture --test-threads=1`
//! (one thread: the session and its folder are named from the process id, so tests that run side by side share them)
//!
//! Isolation (AGENTS.md "Safety"): `dogr_hc::scratch::IsolatedSession` gives the core its own session
//! `test-<pid>`, the four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`; the owner's
//! `default` session and Herdr.app are never touched, and the folder is removed when the test ends.

use dogr_hc::git::{fetch, list_worktrees};
use dogr_hc::machines::{AddRequest, add_machine, remove_machine};
use dogr_hc::scratch::IsolatedSession;
use dogr_hc::watch::{Watch, watch};
use dogr_hc::worktree::Source;
use dogr_hc::world::{AgentStatus, Connection, World};
use dogr_hc::{Core, Stream};
use dogr_hc::{agents, worktree};
use dogr_term::vt::Vt;
use serde_json::json;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The text of every row of the screen, trailing blanks cut.
fn screen_lines(vt: &mut Vt) -> Vec<String> {
    vt.frame()
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|c| {
                    if c.text.is_empty() {
                        " "
                    } else {
                        c.text.as_str()
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// Feeds what the core sends into `vt` until `done` is true for the screen, or the time is up.
///
/// # Parameters
/// - `core`, `attached`: the connection and the terminal channel to read.
/// - `vt`: the screen the bytes go into; its replies (to terminal queries) are sent back as automatic input.
/// - `done`: the condition on the screen lines.
/// - `what`: named in the failure message.
///
/// # Returns
/// The screen lines when `done` held; panics with the last screen otherwise.
fn pump_until(
    core: &Core,
    attached: &dogr_hc::Attached,
    vt: &mut Vt,
    done: impl Fn(&[String]) -> bool,
    what: &str,
) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match attached.stream.try_recv() {
            Ok(Stream::Data(bytes)) => {
                vt.write(&bytes);
                core.credit(attached.channel, bytes.len());
                let replies = vt.take_replies();
                if !replies.is_empty() {
                    core.automatic_input(attached.channel, &replies);
                }
            }
            Ok(Stream::Closed(why)) => panic!("terminal closed while waiting for {what}: {why}"),
            Ok(Stream::Lost) => panic!("connection lost while waiting for {what}"),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
        let lines = screen_lines(vt);
        if done(&lines) {
            return lines;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}; screen:\n{}",
            lines.join("\n")
        );
    }
}

/// A real shell: the output of a typed command reaches the screen, a resize reaches the program, and the
/// terminal can be killed. The command is written as `$((6*7))` so only the shell's output can contain `dogr-42`.
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH"]
fn a_typed_command_shows_its_output_on_the_screen() {
    if !Command::new("hc")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        panic!("`hc` is not on PATH; install herdr-core to run this check");
    }
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let core = Core::connect(&scratch.launch()).expect("connect to the scratch core");
    eprintln!(
        "connected to session {}: core {}",
        scratch.session, core.hello["version"]
    );

    let shell = if Path::new("/bin/zsh").exists() {
        "/bin/zsh"
    } else {
        "/bin/sh"
    };
    let argv = vec![
        shell.to_owned(),
        if shell.ends_with("zsh") {
            "-f".to_owned()
        } else {
            "-i".to_owned()
        },
    ];
    let address = core
        .run(argv, None, json!({}), None, Some((80, 24)), json!({}))
        .expect("terminal.run");
    let attached = core
        .attach(&address, 80, 24, json!({}))
        .expect("terminal.attach");
    let mut vt = Vt::new(80, 24);
    vt.resize(80, 24, 8, 18);

    // Wait for the prompt: any text on the screen means the shell started.
    pump_until(
        &core,
        &attached,
        &mut vt,
        |lines| lines.iter().any(|l| !l.is_empty()),
        "the first prompt",
    );

    core.input(attached.channel, b"echo dogr-$((6*7))\r");
    let lines = pump_until(
        &core,
        &attached,
        &mut vt,
        |lines| lines.iter().any(|l| l == "dogr-42"),
        "the output `dogr-42`",
    );
    assert!(
        lines.iter().any(|l| l.contains("dogr-$((6*7))")),
        "the typed command is echoed as typed:\n{}",
        lines.join("\n")
    );

    // A resize goes to the program: `stty size` prints rows and columns as the program sees them.
    core.resize(attached.channel, 100, 30);
    vt.resize(100, 30, 8, 18);
    core.input(attached.channel, b"stty size\r");
    pump_until(
        &core,
        &attached,
        &mut vt,
        |lines| lines.iter().any(|l| l == "30 100"),
        "`30 100` from stty size",
    );

    core.call("terminal.kill", json!({ "terminal": address }))
        .expect("terminal.kill");
}

/// Fails the test unless `hc` runs.
fn need_hc() {
    if !Command::new("hc")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        panic!("`hc` is not on PATH; install herdr-core to run this check");
    }
}

/// A program that writes far more than the core keeps for a viewer, in one burst (what Pi does when the window
/// is resized: it writes its whole transcript, pictures included, again), reaches a viewer that handles
/// it a little slower than the program writes. Before the viewer asked for a wide credit window the core's backlog ran
/// over its 4 MB limit and replaced the burst with a text repaint, so pictures vanished after a resize.
///
/// The count of `z` is the count of lines: a repaint holds a few thousand lines at most, the burst 324,324.
// TEST:hc_live[a_burst_bigger_than_the_cores_backlog_arrives_whole]
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH"]
fn a_burst_bigger_than_the_cores_backlog_arrives_whole() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let core = Core::connect(&scratch.launch()).expect("connect to the scratch core");
    let go = std::env::temp_dir().join(format!("dogr-burst-{}", std::process::id()));
    let _ = std::fs::remove_file(&go);
    // The program waits for the viewer, so nothing is written before the attach.
    let program = format!(
        "while [ ! -e {0} ]; do sleep 0.02; done; \
         yes 0123456789abcdefghijklmnopqrstuvwxyz | head -c 12000000; printf DOGR_DONE; sleep 30",
        go.display()
    );
    let address = core
        .run(
            vec!["sh".into(), "-c".into(), program],
            None,
            json!({}),
            None,
            Some((80, 24)),
            json!({}),
        )
        .expect("terminal.run");
    let attached = core
        .attach(&address, 80, 24, json!({}))
        .expect("terminal.attach");
    std::fs::write(&go, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    let (mut lines, mut received, mut tail) = (0usize, 0usize, Vec::<u8>::new());
    loop {
        assert!(
            Instant::now() < deadline,
            "the end of the burst never arrived ({received} bytes, {lines} lines)"
        );
        match attached.stream.try_recv() {
            Ok(Stream::Data(bytes)) => {
                received += bytes.len();
                lines += bytes.iter().filter(|b| **b == b'z').count();
                tail.extend_from_slice(&bytes);
                // A slow reader: every chunk costs a little time, as drawing and parsing do in the app.
                std::thread::sleep(Duration::from_micros(300));
                core.credit(attached.channel, bytes.len());
                if tail.windows(9).any(|w| w == b"DOGR_DONE") {
                    break;
                }
                let keep = tail.len().saturating_sub(8);
                tail.drain(..keep);
            }
            Ok(Stream::Closed(why)) => panic!("terminal closed: {why}"),
            Ok(Stream::Lost) => panic!("connection lost"),
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    let _ = core.call("terminal.kill", json!({ "terminal": address }));
    let _ = std::fs::remove_file(&go);
    assert_eq!(
        lines, 324_324,
        "the burst was cut: {lines} of 324,324 lines arrived in {received} bytes"
    );
}

/// Reads the watch until `done` is true of a world, or fails after 20 seconds.
///
/// # Parameters
/// - `watch`: the watch to read.
/// - `done`: whether this world is the one waited for.
/// - `what`: what is waited for, for the failure message.
///
/// # Returns
/// The world that satisfied `done`.
fn world_until(watch: &Watch, done: impl Fn(&World) -> bool, what: &str) -> World {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut last = None;
    while Instant::now() < deadline {
        while let Ok(world) = watch.updates.try_recv() {
            if done(&world) {
                return world;
            }
            last = Some(world);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("timed out waiting for {what}; the last world was {last:#?}");
}

/// The watch shows a terminal as a pane of a space, takes the name and order of the space from the layout document
/// (the one herdr-app and Collie write), follows a new terminal and a removed one, and calls the shell of a terminal
/// without an agent a shell.
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH"]
fn the_watch_follows_terminals_and_documents() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let core = Core::connect(&scratch.launch()).expect("connect to the scratch core");
    // The installed core must serve this app: the window refuses a core of a newer generation or one that lacks a method
    // it calls (`session::connect`), so a core that fails here would keep every person out.
    assert_eq!(
        dogr_hc::compat::check(&core.hello),
        Ok(()),
        "the installed core fits this app"
    );
    let sleeper = || vec!["/bin/sleep".to_owned(), "600".to_owned()];
    let labels = |space: &str, tab: &str| json!({"herdr.space": space, "herdr.tab": tab});
    let first = core
        .run(sleeper(), None, labels("sp1", "tb1"), None, None, json!({}))
        .expect("terminal.run");

    let watch = watch(core.clone()).expect("start the watch");
    // Without a document the space is named after the folder of the terminal (or its id) and is not "named".
    let world = world_until(&watch, |w| w.pane(&first).is_some(), "the first terminal");
    assert_eq!(world.machines.len(), 1, "only this machine is known");
    let space = &world.machines[0].spaces[0];
    assert_eq!(space.id, "sp1");
    assert!(!space.named);
    assert_eq!(space.pane_count(), 1);
    let pane = world.pane(&first).expect("the pane");
    assert_eq!(pane.agent, "shell");
    // Like Collie: a program that reports no status is `unknown`, not `idle`.
    assert_eq!(pane.status, AgentStatus::Unknown);

    // A second space and a document that names and orders both.
    let second = core
        .run(sleeper(), None, labels("sp2", "tb2"), None, None, json!({}))
        .expect("terminal.run");
    let version = core
        .call("doc.get", json!({"name": "herdr-app"}))
        .expect("doc.get")["version"]
        .as_u64()
        .unwrap_or(0);
    core.call(
        "doc.set",
        json!({"name": "herdr-app", "version": version, "value": {"spaces": [
            {"id": "sp2", "name": "second", "folder": "/tmp", "tabs": [{"id": "tb2", "name": "work"}]},
            {"id": "sp1", "name": "first", "folder": "/tmp", "tabs": [{"id": "tb1", "name": ""}]},
        ]}}),
    )
    .expect("doc.set");
    let world = world_until(
        &watch,
        |w| {
            let spaces = &w.machines[0].spaces;
            spaces.len() == 2 && spaces[0].id == "sp2" && spaces[0].named
        },
        "the document to name and order the spaces",
    );
    let spaces = &world.machines[0].spaces;
    assert_eq!(
        (spaces[0].label.as_str(), spaces[1].label.as_str()),
        ("second", "first")
    );
    assert_eq!(spaces[0].tabs[0].label, "work");
    assert!(world.pane(&second).is_some());

    // A killed terminal leaves its space; an empty space is dropped.
    core.call("terminal.kill", json!({"terminal": second}))
        .expect("terminal.kill");
    let world = world_until(
        &watch,
        |w| w.pane(&second).is_none(),
        "the removal of the second terminal",
    );
    assert_eq!(world.machines[0].spaces.len(), 1);
    core.call("terminal.kill", json!({"terminal": first}))
        .expect("terminal.kill");
    world_until(
        &watch,
        |w| w.machines[0].spaces.is_empty(),
        "no spaces left",
    );
    // Dropping the watch ends its threads; the scratch session goes with `scratch`.
    drop(watch);
}

/// Runs `hc` in the scratch environment but in another session, and reports whether it succeeded.
fn hc_in_session(scratch: &IsolatedSession, session: &str, args: &[&str]) -> bool {
    Command::new("hc")
        .args(args)
        .envs(scratch.launch().env.iter().map(|(k, v)| (k, v)))
        .env("HC_SESSION", session)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Stops the second scratch session even if a layout assertion fails before the normal teardown.
struct ScratchPeer<'a> {
    /// The isolated environment containing both sessions.
    scratch: &'a IsolatedSession,
    /// The separate session name, never a production one.
    session: &'a str,
    /// Whether the explicit stop still needs a fallback on drop.
    armed: bool,
}

impl Drop for ScratchPeer<'_> {
    /// Stops only the test's second session in the test's own environment.
    fn drop(&mut self) {
        if self.armed {
            hc_in_session(self.scratch, self.session, &["server", "stop"]);
        }
    }
}

/// A machine is added through the core's own call, listed with its connection, gets a terminal that the watch shows
/// under that machine, answers a wrong target with a word we can act on, and is forgotten again. The "other machine"
/// is a second scratch session reached through `sh -c` (`--via`), so no network and no real computer are touched.
#[test]
#[ignore = "starts isolated herdr-core sessions and needs `hc` on PATH"]
fn a_machine_is_added_listed_used_and_removed() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let core = Core::connect(&scratch.launch()).expect("connect to the scratch core");
    let other = format!("other-{}", std::process::id());
    let mut peer = ScratchPeer {
        scratch: &scratch,
        session: &other,
        armed: true,
    };
    let watch = watch(core.clone()).expect("start the watch");

    let request = AddRequest {
        name: "loop".into(),
        session: other.clone(),
        via: "sh -c".into(),
        ..Default::default()
    };
    let info = add_machine(&core, &request).expect("machine.add through sh -c");
    assert_eq!(info.name, "loop");
    watch.refresh();
    let world = world_until(
        &watch,
        |w| {
            w.machines.len() == 2
                && w.machines[1]
                    .info
                    .as_ref()
                    .is_some_and(|i| i.connection == Connection::Connected)
        },
        "the machine to show as connected",
    );
    assert_eq!(world.machines[1].name.as_deref(), Some("loop"));

    // A terminal started on that machine appears under it, in a space of its own.
    let address = core
        .run(
            vec!["/bin/sleep".into(), "600".into()],
            None,
            json!({"herdr.space": "spr", "herdr.tab": "tbr"}),
            Some("loop"),
            None,
            json!({}),
        )
        .expect("terminal.run on the machine");
    assert!(
        address.starts_with("loop/"),
        "a remote terminal is addressed `machine/tN`: {address}"
    );
    let world = world_until(
        &watch,
        |w| w.machines.get(1).is_some_and(|m| m.pane_count() == 1),
        "the remote terminal under its machine",
    );
    assert_eq!(
        world.machines[0].pane_count(),
        0,
        "it does not appear on this machine"
    );
    assert!(world.pane(&address).is_some());
    let remote = &world.layouts["loop"];
    let before = remote
        .document
        .as_ref()
        .expect("read the remote Dogr document");
    assert_eq!(before.version, 0);
    assert!(before.value.is_null());
    assert_ne!(
        remote.id, world.layouts[""].id,
        "separate core sessions have separate owners"
    );

    // A direct client on the owning core and one connected through another core see the same document.
    let mut direct_launch = scratch.launch();
    direct_launch.env.retain(|(key, _)| key != "HC_SESSION");
    direct_launch
        .env
        .push(("HC_SESSION".into(), other.clone().into()));
    let direct =
        Core::connect(&direct_launch).expect("connect directly to the remote scratch core");
    let direct_watch = dogr_hc::watch::watch(direct.clone()).expect("watch the owner directly");
    assert_eq!(direct.hello["core"]["id"], remote.id);
    let value = json!({"schema": 1, "layout": {"order": ["main"], "cards": {
        "main": {"alias": "Main checkout", "hollow": "/scratch/main"},
        "spr": {"parent": "main"}
    }}});
    let saved = remote
        .write(&core, before.version, value)
        .expect("write to owner by ID");
    let local = world.layouts[""]
        .read(&core)
        .expect("read the local Dogr document");
    assert_eq!(
        local.version, 0,
        "the connecting core's own document was not written"
    );
    for (watch, key) in [(&watch, "loop"), (&direct_watch, "")] {
        world_until(
            watch,
            |w| {
                w.layouts
                    .get(key)
                    .and_then(|source| source.document.as_ref())
                    == Some(&saved)
            },
            "both watches to see the owning core's Dogr document",
        );
    }
    let conflict = remote
        .write(&core, before.version, json!({}))
        .expect_err("reject a stale write");
    assert_eq!(dogr_hc::error_kind(&conflict), Some("conflict"));
    assert_eq!(remote.read(&core).expect("reread"), saved);
    assert!(
        direct
            .call("doc.get", json!({"name": "herdr-app"}))
            .expect("read herdr-app")["value"]
            .is_null()
    );
    drop(direct_watch);
    drop(direct);

    // The same name again, and a target that cannot be reached, answer with words the screen can act on.
    let again = add_machine(&core, &request).expect_err("the name is taken");
    assert!(
        matches!(
            again,
            dogr_hc::machines::AddError::NameTaken | dogr_hc::machines::AddError::AlreadyAdded
        ),
        "{again:?}"
    );
    let nowhere = AddRequest {
        target: "dogr@127.0.0.1:1".into(),
        name: "nowhere".into(),
        ..Default::default()
    };
    let refused = add_machine(&core, &nowhere).expect_err("nothing listens on port 1");
    eprintln!("a refused target answers: {refused:?}");

    core.call("terminal.kill", json!({"terminal": address}))
        .expect("terminal.kill");
    remove_machine(&core, "loop").expect("machine.rm");
    watch.refresh();
    world_until(
        &watch,
        |w| w.machines.len() == 1,
        "the machine to be forgotten",
    );
    drop(watch);
    // The other session was started by the add; stop it too (the scratch folder holds both).
    assert!(
        hc_in_session(&scratch, &other, &["server", "stop"]),
        "stop the other scratch session"
    );
    peer.armed = false;
}

/// Runs `git` in a folder without any user or system configuration; panics when it fails.
///
/// # Parameters
/// - `home`: a scratch folder used as `HOME`.
/// - `folder`: where git runs.
/// - `args`: the git arguments.
fn run_git(home: &Path, folder: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(folder)
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {folder:?}");
}

/// The git facts of folders are read through `machine.exec`, for this computer and for an added machine (the "other
/// machine" is a second scratch session reached through `sh -c`, as above), in one call each; an unknown machine and a
/// folder that is not a repository give words the screen can act on; the worktree list names both work trees. Nothing
/// is typed into any terminal.
#[test]
#[ignore = "starts isolated herdr-core sessions and needs `hc` and `git` on PATH"]
fn git_facts_come_from_the_machine_that_owns_the_folders() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let core = Core::connect(&scratch.launch()).expect("connect to the scratch core");
    let other = format!("other-{}", std::process::id());
    let request = AddRequest {
        name: "loop".into(),
        session: other.clone(),
        via: "sh -c".into(),
        ..Default::default()
    };
    add_machine(&core, &request).expect("machine.add through sh -c");

    // `canonicalize`: on macOS /tmp is a link and git prints the real folder.
    let base = std::env::temp_dir().join(format!("dogr-git-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let app = base.join("app");
    std::fs::create_dir_all(&app).unwrap();
    run_git(&base, &app, &["init", "-q", "-b", "main"]);
    run_git(&base, &app, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let tree = base.join("app-fix");
    run_git(
        &base,
        &app,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "fix/login",
            tree.to_str().unwrap(),
        ],
    );
    let plain = base.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let folders: Vec<String> = [&app, &tree, &plain]
        .iter()
        .map(|p| p.to_str().unwrap().to_owned())
        .collect();

    // The same answer from this computer and from the added machine.
    for machine in ["", "loop"] {
        let facts = fetch(&core, machine, &folders)
            .unwrap_or_else(|e| panic!("git facts on {machine:?}: {e:#}"));
        assert_eq!(facts.len(), 2, "{machine:?}: the plain folder has no facts");
        let main = facts.iter().find(|f| f.folder == folders[0]).unwrap();
        let linked = facts.iter().find(|f| f.folder == folders[1]).unwrap();
        assert_eq!((main.branch.as_str(), main.is_worktree()), ("main", false));
        assert_eq!(
            (linked.branch.as_str(), linked.is_worktree()),
            ("fix/login", true)
        );
        assert!(linked.same_repository(main));
        assert_eq!(linked.repository_name(), "app");
    }
    let trees = list_worktrees(&core, "loop", &folders[1]).expect("worktree list");
    assert_eq!(trees.len(), 2);
    assert_eq!(trees[0].branch.as_deref(), Some("main"));
    assert_eq!(trees[1].branch.as_deref(), Some("fix/login"));
    assert!(
        list_worktrees(&core, "", &folders[2]).is_err(),
        "not a repository"
    );

    // An unknown machine answers with a kind that is not a result.
    let unknown = fetch(&core, "nowhere", &folders).expect_err("no such machine");
    assert_eq!(dogr_hc::error_kind(&unknown), Some("machine_unknown"));

    remove_machine(&core, "loop").expect("machine.rm");
    drop(core);
    assert!(
        hc_in_session(&scratch, &other, &["server", "stop"]),
        "stop the other scratch session"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// A worktree is added on the machine that owns the repository (this computer and an added machine), at an explicit
/// parent folder (the default place is under the machine's home, which a test must not touch); a second try after a
/// "lost answer" finds the folder finished and succeeds, a branch that exists is git's refusal and a plain folder is
/// "not a repository". The agent check runs the machine's own shell and answers without an error. The folder check
/// (`dogr_hc::folder::is_directory`) tells a folder from a file and from a missing path. Nothing is typed into any
/// terminal.
#[test]
#[ignore = "starts isolated herdr-core sessions and needs `hc` and `git` on PATH"]
fn a_worktree_is_added_on_the_machine_that_owns_the_repository() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let core = Core::connect(&scratch.launch()).expect("connect to the scratch core");
    let other = format!("other-{}", std::process::id());
    let request = AddRequest {
        name: "loop".into(),
        session: other.clone(),
        via: "sh -c".into(),
        ..Default::default()
    };
    add_machine(&core, &request).expect("machine.add through sh -c");

    let base = std::env::temp_dir().join(format!("dogr-worktree-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let app = base.join("app");
    std::fs::create_dir_all(&app).unwrap();
    run_git(&base, &app, &["init", "-q", "-b", "main"]);
    run_git(&base, &app, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let plain = base.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let parent = base.join("trees");
    std::fs::create_dir_all(&parent).unwrap();
    let top = app.to_str().unwrap();
    let parent_text = parent.to_str().unwrap();

    for (machine, branch) in [("", "feat/here"), ("loop", "feat/there")] {
        let folder = worktree::add(
            &core,
            machine,
            top,
            branch,
            Source::New(""),
            parent_text,
            false,
        )
        .unwrap_or_else(|e| panic!("{machine:?}: {e:?}"));
        let expected = parent.join(worktree::slug(branch));
        assert_eq!(folder, expected.to_str().unwrap());
        let trees = list_worktrees(&core, machine, top).expect("worktree list");
        assert!(
            trees
                .iter()
                .any(|t| t.path == folder && t.branch.as_deref() == Some(branch)),
            "{machine:?}: the new worktree is listed"
        );
        // The same request again: the folder is there and git lists it with this branch, so it counts as done.
        assert_eq!(
            worktree::add(
                &core,
                machine,
                top,
                branch,
                Source::New(""),
                parent_text,
                false
            ),
            Ok(folder),
            "{machine:?}: a retry after a lost answer"
        );
    }
    // A parent that is missing is refused before git runs.
    match worktree::add(
        &core,
        "",
        top,
        "feat/here",
        Source::New("main"),
        parent.join("x").to_str().unwrap(),
        false,
    ) {
        Err(worktree::AddError::ParentMissing) => {}
        other => panic!("a missing parent: {other:?}"),
    }
    // The same request with the permission to make the folder makes it, on both machines, and the worktree goes in.
    for (machine, branch) in [("", "feat/made-here"), ("loop", "feat/made-there")] {
        let made = parent.join(format!("made-{}", worktree::slug(branch)));
        let folder = worktree::add(
            &core,
            machine,
            top,
            branch,
            Source::New("main"),
            made.to_str().unwrap(),
            true,
        )
        .unwrap_or_else(|e| panic!("{machine:?}: a parent to make: {e:?}"));
        assert_eq!(folder, made.join(worktree::slug(branch)).to_str().unwrap());
        assert!(made.is_dir(), "{machine:?}: the parent was made");
    }
    // A new branch whose name is taken is refused; the same branch as an existing one is used as it is.
    run_git(&base, &app, &["branch", "taken"]);
    assert_eq!(
        worktree::add(&core, "", top, "taken", Source::New(""), parent_text, false),
        Err(worktree::AddError::BranchExists)
    );
    match worktree::add(
        &core,
        "",
        top,
        "taken",
        Source::Existing,
        parent_text,
        false,
    ) {
        Ok(folder) => assert_eq!(folder, parent.join("taken").to_str().unwrap()),
        other => panic!("an existing branch: {other:?}"),
    }
    assert_eq!(
        worktree::add(
            &core,
            "",
            top,
            "no-such",
            Source::Existing,
            parent_text,
            false
        ),
        Err(worktree::AddError::BranchMissing)
    );
    // The list the page reads to tell the person before the button is pressed.
    let branches = dogr_hc::git::list_branches(&core, "", top).expect("branch list");
    assert!(branches.iter().any(|b| b == "taken"), "{branches:?}");
    assert_eq!(
        worktree::add(
            &core,
            "",
            plain.to_str().unwrap(),
            "x",
            Source::New(""),
            parent_text,
            false
        ),
        Err(worktree::AddError::NotRepository)
    );

    // The agent check works through the machine's own shell on both machines (what is installed does not matter).
    for machine in ["", "loop"] {
        agents::probe(&core, machine)
            .unwrap_or_else(|e| panic!("agent check on {machine:?}: {e:#}"));
    }

    // The folder check of the page that changes a workspace's folder answers on both machines: a folder is one, a file
    // and a missing path are not, and a path that is not absolute is refused before any call.
    let file = base.join("a-file");
    std::fs::write(&file, b"x").unwrap();
    for machine in ["", "loop"] {
        let asked =
            |path: &Path| dogr_hc::folder::is_directory(&core, machine, path.to_str().unwrap());
        assert!(asked(&app).unwrap(), "{machine:?}: a folder");
        assert!(!asked(&file).unwrap(), "{machine:?}: a file is no folder");
        assert!(
            !asked(&base.join("missing")).unwrap(),
            "{machine:?}: a missing path"
        );
        assert!(dogr_hc::folder::is_directory(&core, machine, "relative").is_err());
    }

    remove_machine(&core, "loop").expect("machine.rm");
    drop(core);
    assert!(
        hc_in_session(&scratch, &other, &["server", "stop"]),
        "stop the other scratch session"
    );
    let _ = std::fs::remove_dir_all(&base);
}
