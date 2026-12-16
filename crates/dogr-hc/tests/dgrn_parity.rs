//! Live check that a dogr-backend answers every call the window makes of a core, the way herdr-core does: the world and
//! the documents the window follows, the programs it runs on a machine (git facts, work trees, the folder check, the agent
//! check, a file read) and the file a paste puts beside a terminal.
//!
//! This is the audit behind the table "What works for a dogr-backend core" of `docs/design.md`: every area of the window
//! that does something for a core goes through the same library handle (`HerdrLive`), so a call that works here works in
//! the window; what this does not show is drawing, which only a window shows.
//!
//! Run by hand (it starts a dogr-backend, so it is ignored by default). `DOGR_DGRN_BIN` must name the absolute path of the
//! program of a LOCAL BUILD (there is no default: a `dgrn` on `PATH` could be the owner's own):
//! `DOGR_DGRN_BIN=<build>/debug/dogr-backend cargo test -p dogr-hc --test dgrn_parity -- --ignored --nocapture --test-threads=1`
//! (one thread: the session and its folder are named from the process id, so tests that run side by side share them)
//!
//! Isolation (AGENTS.md "Safety"): `IsolatedSession::new_dogr_backend` gives the backend its own session, the four `XDG_*`
//! folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-dgrn-test-<pid>` and an empty `DGRN_SOCKET`; the owner's own backend is
//! never touched, and the folder is removed when the test ends. Nothing is typed into any terminal but the ones started here.
// TEST:crates/dogr-hc/src/{git,worktree,folder,agents,read_file,feed}.rs (the same calls the herdr-core checks in live.rs make)
use dogr_hc::agents;
use dogr_hc::facts::{AgentStatus, PaneFacts};
use dogr_hc::feed::{DOCUMENT, Feed, SEEN_DOCUMENT, Update};
use dogr_hc::git::{fetch, list_branches, list_worktrees};
use dogr_hc::link;
use dogr_hc::read_file;
use dogr_hc::scratch::IsolatedSession;
use dogr_hc::worktree::{self, Source};
use dogr_hc::{exec, folder};
use dogr_shell::commands::Terminals;
use dogr_shell::herdr::{Connection, DocumentSnapshot, HerdrLive, OpenOptions};
use dogr_shell::live::{Route, Terminal};
use dogr_shell::{
    BackendKind, CallOptions, ConnectionId, ErrorKind, MachineAdmin, MachineId, Origin, PaneId,
    RunOptions, ScopedMachineId, TerminalAdmin, World,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long any one thing may take before the test calls it a failure.
const PATIENCE: Duration = Duration::from_secs(20);

/// A scratch dogr-backend with its connection and the handle the window makes of it.
struct Core {
    /// The scratch session; it removes its folder and stops the backend when dropped.
    scratch: IsolatedSession,
    /// The connection the window would hold (answers as a dogr-backend).
    connection: Connection,
    /// The connection id every machine of this core carries.
    id: ConnectionId,
    /// The machine the core runs on.
    host: ScopedMachineId,
    /// The library handle of the connection, made the way `dogr_app::backend::herdr_handle` makes it.
    handle: HerdrLive,
}

impl Core {
    /// Starts the scratch backend and connects to it.
    fn start() -> Self {
        let scratch = IsolatedSession::new_dogr_backend();
        assert!(
            scratch.hc(&["server", "start"]),
            "the scratch backend did not start"
        );
        let connection = link::connect_as(
            &scratch.launch(),
            OpenOptions::default(),
            BackendKind::DogrBackend,
        )
        .expect("connect to the scratch backend");
        let id = ConnectionId::new("dgrn-parity");
        let host = connection
            .list(&id, CallOptions::default())
            .expect("machine.list")
            .into_iter()
            .find(|m| m.origin == Origin::Host)
            .expect("the backend lists its own machine")
            .id;
        let handle = HerdrLive::with_host(
            connection.clone(),
            id.clone(),
            host.clone(),
            Route::UNIX_SOCKET,
        );
        Self {
            scratch,
            connection,
            id,
            host,
            handle,
        }
    }

    /// The scratch `HOME` of the backend (what a program run on its machine sees as home).
    fn home(&self) -> PathBuf {
        self.scratch.root.join("home")
    }

    /// Starts a program placed in a space and a tab by their labels.
    ///
    /// # Parameters
    /// - `argv`: the program.
    /// - `labels`: the `(label, value)` pairs; none for a terminal in no space.
    ///
    /// # Returns
    /// The new terminal's pane.
    fn start_terminal(&self, argv: Vec<String>, labels: &[(&str, &str)]) -> PaneId {
        self.connection
            .run(
                &RunOptions {
                    target: self.host.clone(),
                    argv,
                    cwd: None,
                    env: BTreeMap::new(),
                    labels: labels
                        .iter()
                        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                        .collect(),
                    size: None,
                    display: None,
                    keep: false,
                },
                CallOptions::default(),
            )
            .expect("terminal.run")
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.connection.close();
        let _ = self.connection.wait_closed(Duration::from_secs(5));
        // The scratch session stops the backend and removes its folder in its own `Drop`.
    }
}

/// The sleeping program every test terminal runs.
fn sleeper() -> Vec<String> {
    vec!["/bin/sleep".to_owned(), "600".to_owned()]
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

/// What a test knows of a core while it follows it: the newest world and documents, taken in from the feed's updates.
struct Follow {
    /// The feed; dropping it stops its threads.
    feed: Feed,
    /// The newest world seen.
    world: World,
    /// The newest documents seen.
    documents: DocumentSnapshot,
}

impl Follow {
    /// Starts following a core under its own connection id.
    ///
    /// # Parameters
    /// - `core`: the core.
    fn start(core: &Core) -> Self {
        let (feed, world, documents) =
            Feed::start_for(&core.connection, core.id.clone(), 1).expect("start the feed");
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

    /// Follows the feed until `done` is true of the world, or fails after [`PATIENCE`].
    ///
    /// # Parameters
    /// - `done`: whether this world is the one waited for.
    /// - `what`: what is waited for, for the failure message.
    fn world_until(&mut self, done: impl Fn(&World) -> bool, what: &str) -> World {
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end {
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

    /// Follows the feed until `done` is true of the documents, or fails after [`PATIENCE`].
    ///
    /// # Parameters
    /// - `done`: whether these documents are the ones waited for.
    /// - `what`: what is waited for, for the failure message.
    fn documents_until(&mut self, done: impl Fn(&DocumentSnapshot) -> bool, what: &str) {
        let end = Instant::now() + PATIENCE;
        while Instant::now() < end {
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

/// The window follows a dogr-backend: a terminal with the space and tab labels becomes a pane of a space, a terminal with
/// the float label (and none of the others) is kept out of every list but is in the world, Dogr's two own documents
/// (layout and "who looked at what") are written with their versions and arrive in the feed on every write, a write over
/// an old version is refused as a conflict (the compare-and-set of the layout outbox and the seen records reads again on
/// it), and herdr-app's own document names and orders the spaces. A killed terminal leaves its space.
// TEST:crates/dogr-hc/src/feed.rs[start_for], crates/dogr-app/src/seen_share.rs[save], crates/dogr-app/src/store/layout.rs
#[test]
#[ignore = "starts a dogr-backend of its own; run by hand with --ignored and DOGR_DGRN_BIN"]
fn the_world_and_the_documents_of_a_dogr_backend_are_followed() {
    let core = Core::start();
    // The window refuses a core that lacks an ability it uses: a backend that fails this keeps every person out.
    assert_eq!(
        dogr_hc::compat::check_abilities(&core.connection.info()),
        Ok(()),
        "the backend has what the window needs"
    );
    let first = core.start_terminal(sleeper(), &[("herdr.space", "sp1"), ("herdr.tab", "tb1")]);
    let mut follow = Follow::start(&core);
    let world = follow.world_until(|w| w.panes().any(|p| p.id == first), "the first terminal");
    assert_eq!(world.machines.len(), 1, "only the core's machine is known");
    for machine in &world.machines {
        assert_eq!(machine.id.connection, core.id);
    }
    // What the cards and the agent dots read off a pane: the foreground process, its folder and the grid. A terminal
    // that runs `sleep` names no agent, so it is a shell without a state. The backend learns the foreground process by
    // looking at the system, so it may take a moment.
    let world = follow.world_until(
        |w| {
            w.panes()
                .find(|p| p.id == first)
                .is_some_and(|p| PaneFacts::of(p).command == "sleep")
        },
        "the foreground process of the first terminal",
    );
    let facts = PaneFacts::of(world.panes().find(|p| p.id == first).expect("the pane"));
    assert_eq!(facts.agent, dogr_hc::facts::SHELL_AGENT);
    assert!(!facts.cwd.is_empty(), "the pane has a folder");
    assert!(facts.cols > 0 && facts.rows > 0, "the grid is reported");
    let space = &world.machines[0].workspaces[0];
    assert_eq!(space.id.0.native, "sp1");
    assert_eq!(space.tabs.iter().map(|t| t.panes.len()).sum::<usize>(), 1);

    // A float: a terminal in no space and no tab is labeled by the watch, so every list can leave it out.
    let float = core.start_terminal(sleeper(), &[(dogr_hc::feed::FLOAT_LABEL, "owner")]);
    let world = follow.world_until(|w| w.panes().any(|p| p.id == float), "the float terminal");
    let pane = world.panes().find(|p| p.id == float).expect("the float");
    assert!(
        pane.has_label(dogr_hc::feed::FLOAT_LABEL),
        "the float keeps its label"
    );

    // Dogr's own documents: written with a version, followed, refused on a stale version.
    let host = core.host.machine.as_str();
    let layout = core
        .handle
        .document(Some(host), DOCUMENT, CallOptions::default())
        .expect("read the layout document");
    assert!(
        !layout.exists(),
        "a fresh backend has no layout document yet"
    );
    let value = json!({"format": 3, "spaces": [{"id": "sp1", "name": "mine"}]});
    let written = core
        .handle
        .document_set(
            Some(host),
            DOCUMENT,
            layout.version,
            &value,
            CallOptions::default(),
        )
        .expect("write the layout document");
    assert!(written.version > layout.version);
    follow.documents_until(
        |d| {
            d.get(&core.host, DOCUMENT)
                .is_some_and(|doc| doc.value == value)
        },
        "the layout document in the feed",
    );
    // A second writer that read the old version loses: this is the answer that makes it read again.
    let stale = core
        .handle
        .document_set(
            Some(host),
            DOCUMENT,
            layout.version,
            &json!({"format": 3, "spaces": []}),
            CallOptions::default(),
        )
        .expect_err("a write over an old version is refused");
    assert_eq!(stale.kind, ErrorKind::Conflict, "{stale:?}");

    // The records of what a window showed live in their own document, with the same rules.
    let seen = core
        .handle
        .document(Some(host), SEEN_DOCUMENT, CallOptions::default())
        .expect("read the seen document");
    let seen_value = json!({"schema": 1, "seen": {}});
    core.handle
        .document_set(
            Some(host),
            SEEN_DOCUMENT,
            seen.version,
            &seen_value,
            CallOptions::default(),
        )
        .expect("write the seen document");
    follow.documents_until(
        |d| {
            d.get(&core.host, SEEN_DOCUMENT)
                .is_some_and(|doc| doc.value == seen_value)
        },
        "the seen document in the feed",
    );

    // herdr-app's own document names and orders the spaces (herdr-app and Collie write it, and the window reads it).
    let second = core.start_terminal(sleeper(), &[("herdr.space", "sp2"), ("herdr.tab", "tb2")]);
    let app_doc = core
        .handle
        .document(Some(host), "herdr-app", CallOptions::default())
        .expect("read herdr-app's document");
    core.handle
        .document_set(
            Some(host),
            "herdr-app",
            app_doc.version,
            &json!({"spaces": [
                {"id": "sp2", "name": "second", "folder": "/tmp", "tabs": [{"id": "tb2", "name": "work"}]},
                {"id": "sp1", "name": "first", "folder": "/tmp", "tabs": [{"id": "tb1", "name": ""}]},
            ]}),
            CallOptions::default(),
        )
        .expect("write herdr-app's document");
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

    // A killed terminal leaves its space; the empty space goes with it.
    core.connection
        .kill(&second, CallOptions::default())
        .expect("terminal.kill");
    follow.world_until(
        |w| w.panes().all(|p| p.id != second),
        "the removal of the second terminal",
    );
    drop(follow);
}

/// A program that reports its state through OSC 7501, the way an agent does, becomes an agent with a state in the window's
/// facts: working, blocked on a question, blocked on an error (`failed`), done and idle each arrive in turn. A dogr-backend
/// does not guess an agent from the screen or from the process name (its README, "Status comes from the program"), so this
/// report is the only way a card, an agent dot or a notification learns of an agent on such a core. The report names the
/// app `pi`, which is one of the agent names the window knows.
// TEST:crates/dogr-hc/src/facts.rs[a_report_names_the_agent_and_its_state], crates/dogr-app/src/notify.rs
#[test]
#[ignore = "starts a dogr-backend of its own; run by hand with --ignored and DOGR_DGRN_BIN"]
fn a_program_that_reports_its_state_is_an_agent_with_a_state() {
    let core = Core::start();
    // `r` writes one report; each state stays long enough for the 100 ms look of `world_until` to see it.
    let script = "r(){ printf '\\033]7501;%s\\033\\\\' \"$1\"; }; \
        r state=working:app=pi; sleep 2; \
        r state=blocked:kind=question:app=pi; sleep 2; \
        r state=error:app=pi; sleep 2; \
        r state=done:app=pi; sleep 2; \
        r state=idle:app=pi; sleep 600";
    let pane = core.start_terminal(
        vec!["/bin/sh".to_owned(), "-c".to_owned(), script.to_owned()],
        &[("herdr.space", "sp1"), ("herdr.tab", "tb1")],
    );
    let mut follow = Follow::start(&core);
    let steps = [
        (AgentStatus::Working, false, "working"),
        (AgentStatus::Blocked, false, "blocked on a question"),
        (AgentStatus::Blocked, true, "blocked on an error"),
        (AgentStatus::Done, false, "done"),
        (AgentStatus::Idle, false, "idle"),
    ];
    for (status, failed, what) in steps {
        follow.world_until(
            |w| {
                w.panes().find(|p| p.id == pane).is_some_and(|p| {
                    let facts = PaneFacts::of(p);
                    facts.agent == "pi" && facts.status == status && facts.failed == failed
                })
            },
            what,
        );
    }
}

/// What the window asks a machine to run (`machine.exec`) works on a dogr-backend machine: git facts, the work tree list
/// and the branch list, a work tree added (and added again after a "lost answer"), the folder check and the home folder,
/// the agent check, a file read, and the answer for a machine nobody knows.
// TEST:crates/dogr-hc/src/{git,worktree,folder,agents,read_file,exec}.rs
#[test]
#[ignore = "starts a dogr-backend of its own and needs `git` on PATH; run by hand with --ignored and DOGR_DGRN_BIN"]
fn what_the_window_runs_on_a_machine_works_on_a_dogr_backend() {
    let core = Core::start();
    let handle = &core.handle;
    assert!(
        exec::can_exec(handle),
        "the backend runs programs for the window"
    );
    // `canonicalize`: on macOS /tmp is a link and git prints the real folder.
    let base = std::env::temp_dir().join(format!("dogr-dgrn-parity-{}", std::process::id()));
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

    // Git facts: the plain folder has none, the other two are one repository and a work tree of it.
    let facts = fetch(handle, &core.host, &folders)
        .unwrap_or_else(|e| panic!("git facts on the core's machine: {e:#}"));
    assert_eq!(facts.len(), 2, "the plain folder has no facts");
    let main = facts.iter().find(|f| f.folder == folders[0]).unwrap();
    let linked = facts.iter().find(|f| f.folder == folders[1]).unwrap();
    assert_eq!((main.branch.as_str(), main.is_worktree()), ("main", false));
    assert_eq!(
        (linked.branch.as_str(), linked.is_worktree()),
        ("fix/login", true)
    );
    assert!(linked.same_repository(main));
    let trees = list_worktrees(handle, &core.host, &folders[1]).expect("worktree list");
    assert_eq!(trees.len(), 2);
    assert!(list_worktrees(handle, &core.host, &folders[2]).is_err());
    let branches = list_branches(handle, &core.host, &folders[0]).expect("branch list");
    assert!(branches.iter().any(|b| b == "main") && branches.iter().any(|b| b == "fix/login"));
    // A machine nobody knows answers with a kind that is not a result.
    let nowhere = ScopedMachineId::new(core.id.clone(), MachineId::new("no-such-machine"));
    let unknown = fetch(handle, &nowhere, &folders).expect_err("no such machine");
    assert_eq!(
        unknown.downcast_ref::<dogr_shell::Error>().map(|e| e.kind),
        Some(ErrorKind::NotFound)
    );

    // A work tree is added at an explicit parent, and the same request again finds it finished.
    let parent = base.join("trees");
    std::fs::create_dir_all(&parent).unwrap();
    let top = app.to_str().unwrap();
    let parent_text = parent.to_str().unwrap();
    let added = worktree::add(
        handle,
        &core.host,
        top,
        "feat/here",
        Source::New(""),
        parent_text,
        false,
    )
    .expect("add a work tree");
    assert_eq!(
        added,
        parent
            .join(worktree::slug("feat/here"))
            .to_str()
            .unwrap()
            .to_owned()
    );
    assert_eq!(
        worktree::add(
            handle,
            &core.host,
            top,
            "feat/here",
            Source::New(""),
            parent_text,
            false
        ),
        Ok(added.clone()),
        "a retry after a lost answer"
    );
    match worktree::add(
        handle,
        &core.host,
        top,
        "feat/x",
        Source::New("main"),
        parent.join("missing").to_str().unwrap(),
        false,
    ) {
        Err(worktree::AddError::ParentMissing) => {}
        other => panic!("a missing parent: {other:?}"),
    }

    // The folder check: a folder, a file and a missing path.
    let file = plain.join("note.txt");
    std::fs::write(&file, b"hello from the core's machine").unwrap();
    assert_eq!(
        folder::is_directory(handle, &core.host, &folders[2]).ok(),
        Some(true)
    );
    assert_eq!(
        folder::is_directory(handle, &core.host, file.to_str().unwrap()).ok(),
        Some(false)
    );
    assert_eq!(
        folder::is_directory(handle, &core.host, base.join("none").to_str().unwrap()).ok(),
        Some(false)
    );
    // The home folder is the one the backend runs with (the scratch home).
    let home = folder::home_of(handle, &core.host).expect("the home folder");
    assert!(home.starts_with('/'), "{home}");
    assert_eq!(
        Path::new(&home).canonicalize().ok(),
        core.home().canonicalize().ok(),
        "the machine's home is the backend's own"
    );

    // The agent check answers without an error (the scratch path may hold none of the agents).
    agents::probe(handle, &core.host).expect("the agent check runs");

    // A file read: the bytes, and the two refusals the pictures beside an agent's `read` line depend on.
    let bytes = read_file::fetch(
        handle,
        &core.host,
        file.to_str().unwrap(),
        None,
        read_file::REMOTE_LIMIT,
    )
    .expect("read the file");
    assert_eq!(bytes, b"hello from the core's machine");
    assert!(
        read_file::fetch(handle, &core.host, file.to_str().unwrap(), None, 4).is_err(),
        "a file over the limit is refused"
    );
    assert!(
        read_file::fetch(
            handle,
            &core.host,
            base.join("none").to_str().unwrap(),
            None,
            read_file::REMOTE_LIMIT
        )
        .is_err(),
        "a missing file is refused"
    );
    let _ = std::fs::remove_dir_all(&base);
}

/// A file put beside a terminal lands with its bytes on the terminal's machine (the call a paste of a file makes), a name
/// with a space and a non-ASCII letter is cleaned and a name that exists is never replaced, and a terminal that is not
/// there is an error. The machines of the core are listed with the fields the window reads (a name, a link state).
// TEST:crates/dogr-app/src/attached_io.rs[put_file], crates/dogr-app/tests/put_file.rs
#[test]
#[ignore = "starts a dogr-backend of its own; run by hand with --ignored and DOGR_DGRN_BIN"]
fn a_file_put_beside_a_terminal_lands_on_a_dogr_backend_machine() {
    let core = Core::start();
    let pane = core.start_terminal(sleeper(), &[]);
    let terminal = Terminal::Herdr(pane.clone());
    let local = core.home().join("my picture 图.png");
    let bytes: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
    std::fs::write(&local, &bytes).unwrap();
    let saved = core
        .handle
        .put(
            &terminal,
            "my picture 图.png",
            &bytes,
            CallOptions::with_timeout(Duration::from_secs(30)),
        )
        .expect("terminal.put");
    assert!(
        saved.path.ends_with("my_picture__.png"),
        "the name is cleaned, the extension kept: {}",
        saved.path
    );
    assert_eq!(std::fs::read(&saved.path).unwrap(), bytes);
    let again = core
        .handle
        .put(
            &terminal,
            "my picture 图.png",
            &bytes,
            CallOptions::with_timeout(Duration::from_secs(30)),
        )
        .expect("terminal.put again");
    assert_ne!(
        again.path, saved.path,
        "the same name never replaces a file"
    );
    let missing = Terminal::Herdr(PaneId::new(core.host.clone(), "t99999"));
    assert!(
        core.handle
            .put(&missing, "x.png", &bytes, CallOptions::default())
            .is_err()
    );
    // The machine list the cards read: the core's own machine with a name, connected.
    let listed = core
        .connection
        .list(&core.id, CallOptions::default())
        .expect("machine.list");
    assert!(
        listed
            .iter()
            .any(|m| m.origin == Origin::Host && !m.name.is_empty()),
        "the host machine has a name: {listed:?}"
    );
    let _ = core.connection.kill(&pane, CallOptions::default());
}
