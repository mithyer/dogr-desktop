//! Live check against a real `hc` (herdr-core): a real shell behind `hc connect`, its bytes fed into
//! `dogr_term::vt::Vt`, and a typed command read back from the screen; the follow of the world and the documents
//! ([`dogr_hc::feed::Feed`]); machines, git facts, worktrees and the other things Dogr asks a machine to run.
//!
//! What only tests the connection itself (the hello, framing, attach, input, resize, a flood, a document write) lives in
//! the library: `dogr-shell/tests/herdr_live.rs`. The tests here keep what needs the desktop's own types: its screen state,
//! its feed, its documents and the programs it runs on a machine.
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-hc --test live -- --ignored --nocapture --test-threads=1`
//! (one thread: the session and its folder are named from the process id, so tests that run side by side share them)
//!
//! Isolation (AGENTS.md "Safety"): `dogr_hc::scratch::IsolatedSession` gives the core its own session
//! `test-<pid>`, the four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`; the owner's
//! `default` session and Herdr.app are never touched, and the folder is removed when the test ends.
use dogr_hc::facts::{AgentStatus, PaneFacts, SHELL_AGENT};
use dogr_hc::feed::{DOCUMENT, Feed, SEEN_DOCUMENT, Update};
use dogr_hc::git::{fetch, list_worktrees};
use dogr_hc::link;
use dogr_hc::machines::{AddRequest, add_machine};
use dogr_hc::scratch::IsolatedSession;
use dogr_hc::worktree::Source;
use dogr_hc::{agents, worktree};
use dogr_shell::commands::Terminals;
use dogr_shell::herdr::{Connection, HerdrLive};
use dogr_shell::live::Route;
use dogr_shell::{
    AckMode, AttachMode, AttachOptions, Attachment, CallOptions, Capability, DisplayFacts,
    Documents, ErrorKind, Input, LinkState, MachineAdmin, Origin, PaneId, RunOptions,
    ScopedMachineId, Size, StreamItem, TerminalAdmin, World,
};
use dogr_term::vt::Vt;
use serde_json::json;
use std::collections::BTreeMap;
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

/// The options the window attaches with (`dogr_app::core_io::attach_options`): 2000 lines of history, 32 MiB of extra
/// credit and explicit acknowledgment, so a test reads the stream the way the window does.
fn window_options() -> AttachOptions {
    AttachOptions {
        mode: AttachMode::Control,
        history_lines: 2000,
        extra_credit: 32 << 20,
        ack: AckMode::Explicit,
        display: DisplayFacts::default(),
        passive: true,
    }
}

/// Feeds what the core sends into `vt` until `done` is true for the screen, or the time is up.
///
/// # Parameters
/// - `attachment`: the terminal's stream; its handle sends the acknowledgments and the replies.
/// - `vt`: the screen the bytes go into; its replies (to terminal queries) are sent back as automatic input.
/// - `done`: the condition on the screen lines.
/// - `what`: named in the failure message.
///
/// # Returns
/// The screen lines when `done` held; panics with the last screen otherwise.
fn pump_until(
    attachment: &mut Attachment,
    vt: &mut Vt,
    done: impl Fn(&[String]) -> bool,
    what: &str,
) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let handle = attachment.handle().clone();
    loop {
        match attachment.try_recv() {
            Ok(StreamItem::Output(bytes)) => {
                vt.write(&bytes);
                handle.acknowledge(bytes.len());
                let replies = vt.take_replies();
                if !replies.is_empty() {
                    let _ = handle.send_automatic(&replies);
                }
            }
            Ok(StreamItem::Ended(reason)) => {
                panic!("terminal closed while waiting for {what}: {reason:?}")
            }
            // The first item is the screen as it was at the attach; the window does not feed it either.
            Ok(_) => {}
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

/// The machine a core runs on: the one its machine list marks as the host.
///
/// # Parameters
/// - `connection`: the connection to the core.
fn host_of(connection: &Connection) -> ScopedMachineId {
    connection
        .list(&link::connection_id(), CallOptions::default())
        .expect("machine.list")
        .into_iter()
        .find(|m| m.origin == Origin::Host)
        .expect("the core lists its own machine")
        .id
}

/// The library handle of a connection, the way the window makes it (`dogr_app::backend::core_handle`): the git, agent,
/// folder and work tree calls ask a machine through it.
///
/// # Parameters
/// - `connection`: the open connection.
/// - `host`: the machine the core runs on.
fn handle_of(connection: &Connection, host: &ScopedMachineId) -> HerdrLive {
    HerdrLive::with_host(
        connection.clone(),
        link::connection_id(),
        host.clone(),
        Route::UNIX_SOCKET,
    )
}

/// The machine the core lists for an added machine's entry, as the window addresses it.
///
/// # Parameters
/// - `entry`: what `Terminals::machine_add` returned.
fn scoped_of(entry: &dogr_shell::commands::MachineEntry) -> ScopedMachineId {
    ScopedMachineId::new(link::connection_id(), dogr_shell::MachineId::new(&entry.id))
}

/// How many terminals a machine shows in its spaces (terminals in no space are not counted).
///
/// # Parameters
/// - `machine`: the machine.
fn panes_in_spaces(machine: &dogr_shell::Machine) -> usize {
    machine
        .workspaces
        .iter()
        .flat_map(|w| w.tabs.iter())
        .map(|t| t.panes.len())
        .sum()
}

/// What a test starts on a machine: a program, placed in a space and a tab by their labels.
///
/// # Parameters
/// - `connection`: the connection to the core.
/// - `target`: the machine to start it on.
/// - `argv`: the program.
/// - `labels`: the `(label, value)` pairs (`herdr.space`, `herdr.tab`); none for a terminal in no space.
/// - `size`: the starting size, or the core's own.
fn start(
    connection: &Connection,
    target: &ScopedMachineId,
    argv: Vec<String>,
    labels: &[(&str, &str)],
    size: Option<Size>,
) -> PaneId {
    connection
        .run(
            &RunOptions {
                target: target.clone(),
                argv,
                cwd: None,
                env: BTreeMap::new(),
                labels: labels
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
                size,
                display: None,
                keep: false,
            },
            CallOptions::default(),
        )
        .expect("terminal.run")
}

/// A real shell: the output of a typed command reaches the screen, a resize reaches the program, and the
/// terminal can be killed. The command is written as `$((6*7))` so only the shell's output can contain `dogr-42`.
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH"]
fn a_typed_command_shows_its_output_on_the_screen() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    eprintln!(
        "connected to session {}: core {}",
        scratch.session,
        connection.hello()["version"]
    );
    let host = host_of(&connection);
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
    let size = Size { cols: 80, rows: 24 };
    let pane = start(&connection, &host, argv, &[], Some(size));
    let mut attachment = connection
        .attach(&pane, size, &window_options(), CallOptions::default())
        .expect("terminal.attach");
    let handle = attachment.handle().clone();
    let mut vt = Vt::new(80, 24);
    vt.resize(80, 24, 8, 18);
    // Wait for the prompt: any text on the screen means the shell started.
    pump_until(
        &mut attachment,
        &mut vt,
        |lines| lines.iter().any(|l| !l.is_empty()),
        "the first prompt",
    );
    handle
        .send(Input::Bytes(b"echo dogr-$((6*7))\r".to_vec()))
        .expect("input");
    let lines = pump_until(
        &mut attachment,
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
    handle.resize(100, 30).expect("resize");
    vt.resize(100, 30, 8, 18);
    handle
        .send(Input::Bytes(b"stty size\r".to_vec()))
        .expect("input");
    pump_until(
        &mut attachment,
        &mut vt,
        |lines| lines.iter().any(|l| l == "30 100"),
        "`30 100` from stty size",
    );
    connection
        .kill(&pane, CallOptions::default())
        .expect("terminal.kill");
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
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    let host = host_of(&connection);
    let go = std::env::temp_dir().join(format!("dogr-burst-{}", std::process::id()));
    let _ = std::fs::remove_file(&go);
    // The program waits for the viewer, so nothing is written before the attach.
    let program = format!(
        "while [ ! -e {0} ]; do sleep 0.02; done; \
         yes 0123456789abcdefghijklmnopqrstuvwxyz | head -c 12000000; printf DOGR_DONE; sleep 30",
        go.display()
    );
    let size = Size { cols: 80, rows: 24 };
    let pane = start(
        &connection,
        &host,
        vec!["sh".into(), "-c".into(), program],
        &[],
        Some(size),
    );
    let mut attachment = connection
        .attach(&pane, size, &window_options(), CallOptions::default())
        .expect("terminal.attach");
    let handle = attachment.handle().clone();
    std::fs::write(&go, "").unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    let (mut lines, mut received, mut tail) = (0usize, 0usize, Vec::<u8>::new());
    loop {
        assert!(
            Instant::now() < deadline,
            "the end of the burst never arrived ({received} bytes, {lines} lines)"
        );
        match attachment.try_recv() {
            Ok(StreamItem::Output(bytes)) => {
                received += bytes.len();
                lines += bytes.iter().filter(|b| **b == b'z').count();
                tail.extend_from_slice(&bytes);
                // A slow reader: every chunk costs a little time, as drawing and parsing do in the app.
                std::thread::sleep(Duration::from_micros(300));
                handle.acknowledge(bytes.len());
                if tail.windows(9).any(|w| w == b"DOGR_DONE") {
                    break;
                }
                let keep = tail.len().saturating_sub(8);
                tail.drain(..keep);
            }
            Ok(StreamItem::Ended(reason)) => panic!("terminal closed: {reason:?}"),
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    let _ = connection.kill(&pane, CallOptions::default());
    let _ = std::fs::remove_file(&go);
    assert_eq!(
        lines, 324_324,
        "the burst was cut: {lines} of 324,324 lines arrived in {received} bytes"
    );
}

/// What a test knows of a core while it follows it: the newest world and the newest documents, brought up to date from
/// the feed's updates.
struct Follow {
    /// The feed; dropping it stops its threads.
    feed: Feed,
    /// The newest world seen.
    world: World,
    /// The newest documents seen.
    documents: dogr_shell::herdr::DocumentSnapshot,
}

impl Follow {
    /// Starts following a core.
    ///
    /// # Parameters
    /// - `connection`: the connection to the core.
    fn start(connection: &Connection) -> Self {
        let (feed, world, documents) = Feed::start(connection, 1).expect("start the feed");
        Self {
            feed,
            world,
            documents,
        }
    }

    /// Takes in every update that is waiting.
    fn catch_up(&mut self) {
        while let Ok(update) = self.feed.updates.try_recv() {
            match update {
                Update::World(world) => self.world = world,
                Update::Documents(documents) => self.documents = documents,
            }
        }
    }

    /// Follows the feed until `done` is true of the world, or fails after 20 seconds.
    ///
    /// # Parameters
    /// - `done`: whether this world is the one waited for.
    /// - `what`: what is waited for, for the failure message.
    ///
    /// # Returns
    /// The world that satisfied `done`.
    fn world_until(&mut self, done: impl Fn(&World) -> bool, what: &str) -> World {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            self.catch_up();
            if done(&self.world) {
                return self.world.clone();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!(
            "timed out waiting for {what}; the last world was {:#?}",
            self.world
        );
    }

    /// Follows the feed until `done` is true of the documents, or fails after 20 seconds.
    ///
    /// # Parameters
    /// - `done`: whether these documents are the ones waited for.
    /// - `what`: what is waited for, for the failure message.
    fn documents_until(
        &mut self,
        done: impl Fn(&dogr_shell::herdr::DocumentSnapshot) -> bool,
        what: &str,
    ) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            self.catch_up();
            if done(&self.documents) {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!(
            "timed out waiting for {what}; the last documents were {:#?}",
            self.documents
        );
    }
}

/// The feed shows a terminal as a pane of a space, takes the name and order of the space from the layout document
/// (the one herdr-app and Collie write), follows a new terminal and a removed one, and calls the shell of a terminal
/// without an agent a shell.
// TEST:crates/dogr-hc/src/feed.rs[start]
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH"]
fn the_watch_follows_terminals_and_documents() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    // The installed core must serve this app: the window refuses a core of a newer generation or one that lacks an ability
    // it uses (`compat::check`), so a core that fails here would keep every person out.
    assert_eq!(
        dogr_hc::compat::check(&connection.info()),
        Ok(()),
        "the installed core fits this app"
    );
    let host = host_of(&connection);
    let sleeper = || vec!["/bin/sleep".to_owned(), "600".to_owned()];
    let first = start(
        &connection,
        &host,
        sleeper(),
        &[("herdr.space", "sp1"), ("herdr.tab", "tb1")],
        None,
    );
    let mut follow = Follow::start(&connection);
    // Without a document the space is named after the folder of the terminal (or its id) and is not "named".
    let world = follow.world_until(|w| w.panes().any(|p| p.id == first), "the first terminal");
    assert_eq!(world.machines.len(), 1, "only this machine is known");
    let space = &world.machines[0].workspaces[0];
    assert_eq!(space.id.0.native, "sp1");
    assert!(space.name.is_none());
    assert_eq!(space.tabs.iter().map(|t| t.panes.len()).sum::<usize>(), 1);
    let pane = world.panes().find(|p| p.id == first).expect("the pane");
    let facts = PaneFacts::of(pane);
    assert_eq!(facts.agent, SHELL_AGENT);
    // Like Collie: a program that reports no status is `unknown`, not `idle`.
    assert_eq!(facts.status, AgentStatus::Unknown);
    // A second space and a document that names and orders both.
    let second = start(
        &connection,
        &host,
        sleeper(),
        &[("herdr.space", "sp2"), ("herdr.tab", "tb2")],
        None,
    );
    let version = connection
        .get(&host, "herdr-app", CallOptions::default())
        .expect("doc.get")
        .version;
    connection
        .compare_set(
            &host,
            "herdr-app",
            version,
            &json!({"spaces": [
                {"id": "sp2", "name": "second", "folder": "/tmp", "tabs": [{"id": "tb2", "name": "work"}]},
                {"id": "sp1", "name": "first", "folder": "/tmp", "tabs": [{"id": "tb1", "name": ""}]},
            ]}),
            CallOptions::default(),
        )
        .expect("doc.set");
    let world = follow.world_until(
        |w| {
            let spaces = &w.machines[0].workspaces;
            spaces.len() == 2 && spaces[0].id.0.native == "sp2" && spaces[0].name.is_some()
        },
        "the document to name and order the spaces",
    );
    let spaces = &world.machines[0].workspaces;
    assert_eq!(
        (spaces[0].label.as_str(), spaces[1].label.as_str()),
        ("second", "first")
    );
    assert_eq!(spaces[0].tabs[0].label, "work");
    assert!(world.panes().any(|p| p.id == second));
    // A killed terminal leaves its space; an empty space is dropped.
    connection
        .kill(&second, CallOptions::default())
        .expect("terminal.kill");
    let world = follow.world_until(
        |w| w.panes().all(|p| p.id != second),
        "the removal of the second terminal",
    );
    assert_eq!(world.machines[0].workspaces.len(), 1);
    connection
        .kill(&first, CallOptions::default())
        .expect("terminal.kill");
    follow.world_until(|w| w.machines[0].workspaces.is_empty(), "no spaces left");
    // Dropping the feed ends its threads; the scratch session goes with `scratch`.
    drop(follow);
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

/// A machine is added through the core's own call, listed with its connection, gets a terminal that the feed shows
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
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    let host = host_of(&connection);
    let other = format!("other-{}", std::process::id());
    let mut peer = ScratchPeer {
        scratch: &scratch,
        session: &other,
        armed: true,
    };
    let mut follow = Follow::start(&connection);
    let request = AddRequest {
        name: "loop".into(),
        session: other.clone(),
        via: "sh -c".into(),
        ..Default::default()
    };
    let handle = handle_of(&connection, &host);
    let added = add_machine(&handle, &request).expect("machine.add through sh -c");
    assert_eq!(added.name, "loop");
    let looped = scoped_of(&added);
    follow.feed.refresh();
    let world = follow.world_until(
        |w| {
            w.machines.len() == 2
                && w.machines
                    .iter()
                    .any(|m| m.id == looped && m.link == LinkState::Connected)
        },
        "the machine to show as connected",
    );
    assert!(world.machines.iter().any(|m| m.name == "loop"));
    // A terminal started on that machine appears under it, in a space of its own.
    let pane = start(
        &connection,
        &looped,
        vec!["/bin/sleep".into(), "600".into()],
        &[("herdr.space", "spr"), ("herdr.tab", "tbr")],
        None,
    );
    assert_eq!(
        pane.0.machine, looped,
        "a remote terminal belongs to its machine"
    );
    let world = follow.world_until(
        |w| {
            w.machines
                .iter()
                .find(|m| m.id == looped)
                .is_some_and(|m| panes_in_spaces(m) == 1)
        },
        "the remote terminal under its machine",
    );
    let this = world.machines.iter().find(|m| m.id == host).unwrap();
    assert_eq!(
        panes_in_spaces(this),
        0,
        "it does not appear on this machine"
    );
    // Dogr's own document lives on the core that owns the machine: nothing there yet.
    let before = connection
        .get(&looped, DOCUMENT, CallOptions::default())
        .expect("read the remote Dogr document");
    assert_eq!(before.version, 0);
    assert!(before.value.is_null());
    // A direct client on the owning core and one connected through another core see the same document.
    let mut direct_launch = scratch.launch();
    direct_launch.env.retain(|(key, _)| key != "HC_SESSION");
    direct_launch
        .env
        .push(("HC_SESSION".into(), other.clone().into()));
    let direct =
        link::connect(&direct_launch).expect("connect directly to the remote scratch core");
    let direct_host = host_of(&direct);
    assert_eq!(
        direct_host.machine, looped.machine,
        "the owner is named the same from both cores"
    );
    let mut direct_follow = Follow::start(&direct);
    let value = json!({"schema": 1, "layout": {"order": ["main"], "cards": {
        "main": {"alias": "Main checkout", "hollow": "/scratch/main"},
        "spr": {"parent": "main"}
    }}});
    let saved = connection
        .compare_set(
            &looped,
            DOCUMENT,
            before.version,
            &value,
            CallOptions::default(),
        )
        .expect("write to the owner by id");
    let local = connection
        .get(&host, DOCUMENT, CallOptions::default())
        .expect("read the local Dogr document");
    assert_eq!(
        local.version, 0,
        "the connecting core's own document was not written"
    );
    follow.documents_until(
        |d| d.get(&looped, DOCUMENT) == Some(&saved),
        "the first feed to see the owning core's Dogr document",
    );
    direct_follow.documents_until(
        |d| d.get(&direct_host, DOCUMENT) == Some(&saved),
        "the direct feed to see the owning core's Dogr document",
    );
    // The "who looked at which terminal" document is a second name of the same watch: both feeds read it on its own, and
    // writing it leaves the layout document as it was.
    let seen_before = connection
        .get(&looped, SEEN_DOCUMENT, CallOptions::default())
        .expect("read the remote seen document");
    assert_eq!(seen_before.version, 0);
    assert!(seen_before.value.is_null());
    let seen_saved = connection
        .compare_set(
            &looped,
            SEEN_DOCUMENT,
            seen_before.version,
            &json!({"schema": 1, "seen": {"t1": 5}}),
            CallOptions::default(),
        )
        .expect("write the seen document to the owner by id");
    follow.documents_until(
        |d| {
            d.get(&looped, SEEN_DOCUMENT) == Some(&seen_saved)
                && d.get(&looped, DOCUMENT) == Some(&saved)
        },
        "the first feed to see the seen document next to the layout document",
    );
    direct_follow.documents_until(
        |d| d.get(&direct_host, SEEN_DOCUMENT) == Some(&seen_saved),
        "the direct feed to see the seen document",
    );
    let conflict = connection
        .compare_set(
            &looped,
            DOCUMENT,
            before.version,
            &json!({}),
            CallOptions::default(),
        )
        .expect_err("reject a stale write");
    assert_eq!(conflict.kind, ErrorKind::Conflict);
    assert_eq!(
        connection
            .get(&looped, DOCUMENT, CallOptions::default())
            .expect("reread"),
        saved
    );
    assert!(
        direct
            .get(&direct_host, "herdr-app", CallOptions::default())
            .expect("read herdr-app")
            .value
            .is_null()
    );
    drop(direct_follow);
    direct.close();
    // The same name again, and a target that cannot be reached, answer with words the screen can act on.
    let again = add_machine(&handle, &request).expect_err("the name is taken");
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
    let refused = add_machine(&handle, &nowhere).expect_err("nothing listens on port 1");
    eprintln!("a refused target answers: {refused:?}");
    connection
        .kill(&pane, CallOptions::default())
        .expect("terminal.kill");
    handle
        .machine_rm(looped.machine.as_str(), CallOptions::default())
        .expect("machine.rm");
    follow.feed.refresh();
    follow.world_until(|w| w.machines.len() == 1, "the machine to be forgotten");
    drop(follow);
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
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    let host = host_of(&connection);
    let handle = handle_of(&connection, &host);
    let other = format!("other-{}", std::process::id());
    let request = AddRequest {
        name: "loop".into(),
        session: other.clone(),
        via: "sh -c".into(),
        ..Default::default()
    };
    let looped = scoped_of(&add_machine(&handle, &request).expect("machine.add through sh -c"));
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
    for machine in [&host, &looped] {
        let facts = fetch(&handle, machine, &folders)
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
    let trees = list_worktrees(&handle, &looped, &folders[1]).expect("worktree list");
    assert_eq!(trees.len(), 2);
    assert_eq!(trees[0].branch.as_deref(), Some("main"));
    assert_eq!(trees[1].branch.as_deref(), Some("fix/login"));
    assert!(
        list_worktrees(&handle, &host, &folders[2]).is_err(),
        "not a repository"
    );
    // An unknown machine answers with a kind that is not a result.
    let nowhere = ScopedMachineId::new(
        link::connection_id(),
        dogr_shell::MachineId::new("no-such-machine"),
    );
    let unknown = fetch(&handle, &nowhere, &folders).expect_err("no such machine");
    assert_eq!(
        unknown.downcast_ref::<dogr_shell::Error>().map(|e| e.kind),
        Some(ErrorKind::NotFound)
    );
    handle
        .machine_rm(looped.machine.as_str(), CallOptions::default())
        .expect("machine.rm");
    connection.close();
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
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    let host = host_of(&connection);
    let handle = handle_of(&connection, &host);
    let other = format!("other-{}", std::process::id());
    let request = AddRequest {
        name: "loop".into(),
        session: other.clone(),
        via: "sh -c".into(),
        ..Default::default()
    };
    let looped = scoped_of(&add_machine(&handle, &request).expect("machine.add through sh -c"));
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
    for (machine, branch) in [(&host, "feat/here"), (&looped, "feat/there")] {
        let folder = worktree::add(
            &handle,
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
        let trees = list_worktrees(&handle, machine, top).expect("worktree list");
        assert!(
            trees
                .iter()
                .any(|t| t.path == folder && t.branch.as_deref() == Some(branch)),
            "{machine:?}: the new worktree is listed"
        );
        // The same request again: the folder is there and git lists it with this branch, so it counts as done.
        assert_eq!(
            worktree::add(
                &handle,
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
        &handle,
        &host,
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
    for (machine, branch) in [(&host, "feat/made-here"), (&looped, "feat/made-there")] {
        let made = parent.join(format!("made-{}", worktree::slug(branch)));
        let folder = worktree::add(
            &handle,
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
        worktree::add(
            &handle,
            &host,
            top,
            "taken",
            Source::New(""),
            parent_text,
            false
        ),
        Err(worktree::AddError::BranchExists)
    );
    match worktree::add(
        &handle,
        &host,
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
            &handle,
            &host,
            top,
            "no-such",
            Source::Existing,
            parent_text,
            false
        ),
        Err(worktree::AddError::BranchMissing)
    );
    // The list the page reads to tell the person before the button is pressed.
    let branches = dogr_hc::git::list_branches(&handle, &host, top).expect("branch list");
    assert!(branches.iter().any(|b| b == "taken"), "{branches:?}");
    assert_eq!(
        worktree::add(
            &handle,
            &host,
            plain.to_str().unwrap(),
            "x",
            Source::New(""),
            parent_text,
            false
        ),
        Err(worktree::AddError::NotRepository)
    );
    // The agent check works through the machine's own shell on both machines (what is installed does not matter).
    for machine in [&host, &looped] {
        agents::probe(&handle, machine)
            .unwrap_or_else(|e| panic!("agent check on {machine:?}: {e:#}"));
    }
    // The folder check of the page that changes a workspace's folder answers on both machines: a folder is one, a file
    // and a missing path are not, and a path that is not absolute is refused before any call.
    let file = base.join("a-file");
    std::fs::write(&file, b"x").unwrap();
    for machine in [&host, &looped] {
        let asked =
            |path: &Path| dogr_hc::folder::is_directory(&handle, machine, path.to_str().unwrap());
        assert!(asked(&app).unwrap(), "{machine:?}: a folder");
        assert!(!asked(&file).unwrap(), "{machine:?}: a file is no folder");
        assert!(
            !asked(&base.join("missing")).unwrap(),
            "{machine:?}: a missing path"
        );
        assert!(dogr_hc::folder::is_directory(&handle, machine, "relative").is_err());
    }
    // A worktree is removed through `machine.exec` on both machines, run in the main checkout: a clean one goes and
    // its branch stays, one with a file git does not know is refused with git's sentence and keeps the file, and the
    // main checkout itself is never removed.
    for (machine, clean_branch, dirty_branch) in [
        (&host, "feat/here", "feat/made-here"),
        (&looped, "feat/there", "feat/made-there"),
    ] {
        let clean = parent.join(worktree::slug(clean_branch));
        assert_eq!(
            worktree::remove(&handle, machine, clean.to_str().unwrap()),
            Ok(()),
            "{machine:?}: a clean worktree"
        );
        assert!(!clean.exists(), "{machine:?}: the folder is gone");
        let kept = parent
            .join(format!("made-{}", worktree::slug(dirty_branch)))
            .join(worktree::slug(dirty_branch));
        std::fs::write(kept.join("notes.txt"), b"work").unwrap();
        match worktree::remove(&handle, machine, kept.to_str().unwrap()) {
            Err(worktree::RemoveError::Git(why)) => {
                assert!(!why.is_empty(), "{machine:?}: git says why")
            }
            other => panic!("{machine:?}: a changed worktree: {other:?}"),
        }
        assert!(
            kept.join("notes.txt").is_file(),
            "{machine:?}: the work stays"
        );
        assert_eq!(
            worktree::remove(&handle, machine, top),
            Err(worktree::RemoveError::NotWorktree),
            "{machine:?}: the main checkout"
        );
        assert!(app.join(".git").exists());
    }
    let branches = dogr_hc::git::list_branches(&handle, &host, top).expect("branch list");
    assert!(
        branches.iter().any(|b| b == "feat/here"),
        "removing a worktree keeps its branch: {branches:?}"
    );
    handle
        .machine_rm(looped.machine.as_str(), CallOptions::default())
        .expect("machine.rm");
    connection.close();
    assert!(
        hc_in_session(&scratch, &other, &["server", "stop"]),
        "stop the other scratch session"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// Two controlling viewers of one terminal (the window and a second window, or the window and a phone) both answer the
/// program's terminal queries, and the one that only sits there does not take the terminal's size from the one that
/// leads. The program asks three times for the kitty graphics support and the synchronized-output mode; each viewer
/// parses the query with its own screen state and sends the reply back as automatic input. The terminal's size must
/// stay that of the viewer that attached last (100 columns) whenever the core confirmed automatic replies for the idle
/// viewer (a core that did not confirm them keeps the idle viewer's size, 80), and the program's tty must get an answer
/// to every query.
///
/// How many copies of the kitty answer reach the program is the core's business: herdr-core 0.1.23 passes on one copy
/// per query (three in all) and drops the second viewer's identical answer, an older core passed both (six). The test
/// asks for at least one per query and at most one per viewer, and prints what it saw. The same test written against
/// the old client of this repository (`Core::automatic_input`, before the library) sees the same three on a 0.1.23
/// core (checked 2026-12-08), so the difference is the core's and not the library's.
///
/// This is the live half of what the library checks on the wire (`dogr-shell/tests/herdr_boundaries.rs`): the answer of
/// a real core to two real viewers.
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH"]
fn two_viewers_answer_queries_without_idle_size_theft() {
    need_hc();
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    let host = host_of(&connection);
    // The program reads its own tty into a file, so the replies the viewers send can be counted afterwards.
    let root = scratch.root.join("state");
    std::fs::create_dir_all(&root).expect("the state folder");
    let program = format!(
        "stty raw -echo; cat </dev/tty > {0}/received & printf ready; for n in 0 1 2; do \
         while [ ! -e {0}/query$n ]; do sleep 0.02; done; \
         printf '\\033[?2048l\\033[?2048h\\033_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\\033\\\\'; done; wait",
        root.display()
    );
    let pane = start(
        &connection,
        &host,
        vec!["sh".to_owned(), "-c".to_owned(), program],
        &[],
        None,
    );
    let mut idle = connection
        .attach(
            &pane,
            Size { cols: 80, rows: 24 },
            &window_options(),
            CallOptions::default(),
        )
        .expect("attach the idle viewer");
    let mut leader = connection
        .attach(
            &pane,
            Size {
                cols: 100,
                rows: 30,
            },
            &window_options(),
            CallOptions::default(),
        )
        .expect("attach the leading viewer");
    let capable = idle.capabilities().contains(&Capability::AutomaticReplies);
    let mut idle_vt = Vt::new(80, 24);
    let mut leader_vt = Vt::new(100, 30);
    idle_vt.resize(80, 24, 10, 20);
    leader_vt.resize(100, 30, 10, 20);
    for round in 0..3 {
        std::fs::write(root.join(format!("query{round}")), "").expect("ask the program");
        for (name, viewer, vt, expected) in [
            (
                "idle",
                &mut idle,
                &mut idle_vt,
                if capable { 100 } else { 80 },
            ),
            ("leader", &mut leader, &mut leader_vt, 100),
        ] {
            let deadline = Instant::now() + Duration::from_secs(5);
            let handle = viewer.handle().clone();
            let mut replies = Vec::new();
            // Parse what arrives until the screen state has made its reply to the query (it ends in `;OK`).
            while !replies.windows(3).any(|w| w == b";OK") {
                assert!(Instant::now() < deadline, "query never reached {name}");
                match viewer.try_recv() {
                    Ok(StreamItem::Output(bytes)) => {
                        vt.write(&bytes);
                        handle.acknowledge(bytes.len());
                        replies.extend(vt.take_replies());
                    }
                    Ok(StreamItem::Ended(reason)) => panic!("{name} was disconnected: {reason:?}"),
                    Ok(_) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            handle.send_automatic(&replies).expect("send the replies");
            let size = connection
                .call(
                    "terminal.get",
                    json!({"terminal": pane.0.native}),
                    CallOptions::default(),
                )
                .expect("terminal.get");
            eprintln!(
                "round {round} {name}: {}x{}, replies {:?}",
                size["cols"],
                size["rows"],
                String::from_utf8_lossy(&replies)
            );
            assert_eq!(size["cols"], expected, "round {round}, after {name}");
        }
    }
    // Every query was answered: the program's tty received at least one kitty answer per query. Whether the core also
    // passes on the second viewer's identical answer is its own rule (see the comment above), so the count is checked
    // against the two bounds and printed.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let received = std::fs::read(root.join("received")).unwrap_or_default();
        let count = received.windows(3).filter(|w| *w == b";OK").count();
        if (3..=6).contains(&count) {
            eprintln!("the program received {count} kitty answers for 3 queries and 2 viewers");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the program received {count} kitty answers, expected 3 to 6: {:?}",
            String::from_utf8_lossy(&received)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    connection
        .kill(&pane, CallOptions::default())
        .expect("terminal.kill");
}
