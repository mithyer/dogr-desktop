//! Live check against a real `hc` (herdr-core): a real shell behind `hc connect`, its bytes fed into
//! `dogr_term::vt::Vt`, and a typed command read back from the screen.
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-hc --test live -- --ignored --nocapture`
//!
//! Isolation (AGENTS.md "Safety"): the core is its own session `test-<pid>` with the four `XDG_*` folders,
//! `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`, so the owner's `default` session and Herdr.app are never
//! touched and the shell never reads or writes the real history. The folder is under `/tmp` and not the system
//! temp folder because a Unix socket path must stay short (104 bytes on macOS).

use dogr_hc::{Core, Launch, Stream};
use dogr_term::vt::Vt;
use serde_json::json;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A scratch session of its own: the folders and the environment that point `hc` at them.
/// Dropping it stops that session's core and deletes the folder, also when a test fails.
struct Scratch {
    /// The scratch folder, `/tmp/dogr-hc-test-<pid>`.
    root: PathBuf,
    /// The session name, `test-<pid>`.
    session: String,
    /// The environment every `hc` of this test gets.
    env: Vec<(OsString, OsString)>,
}

impl Scratch {
    /// Creates the folders, an empty `.zshrc` (no history is kept) and the environment.
    ///
    /// # Returns
    /// The scratch session; the core is not started yet.
    fn new() -> Scratch {
        let pid = std::process::id();
        let root = PathBuf::from(format!("/tmp/dogr-hc-test-{pid}"));
        let session = format!("test-{pid}");
        for dir in ["home", "zdot", "state", "config", "data", "cache"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("zdot/.zshrc"), "PROMPT='%% '\nSAVEHIST=0\n").unwrap();
        let path = |d: &str| OsString::from(root.join(d));
        let env = vec![
            ("HC_SESSION".into(), OsString::from(&session)),
            ("XDG_STATE_HOME".into(), path("state")),
            ("XDG_CONFIG_HOME".into(), path("config")),
            ("XDG_DATA_HOME".into(), path("data")),
            ("XDG_CACHE_HOME".into(), path("cache")),
            ("HOME".into(), path("home")),
            ("ZDOTDIR".into(), path("zdot")),
        ];
        Scratch { root, session, env }
    }

    /// Runs `hc <args>` in the scratch environment and returns whether it succeeded.
    fn hc(&self, args: &[&str]) -> bool {
        Command::new("hc")
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// How the client launches `hc connect` for this session.
    fn launch(&self) -> Launch {
        Launch {
            program: "hc".into(),
            env: self.env.clone(),
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Stop only the scratch session; a path outside /tmp/dogr-hc-test-* is never removed.
        self.hc(&["server", "stop"]);
        // A string prefix on purpose: `Path::starts_with` compares whole path components, so it would never match here.
        if self
            .root
            .to_string_lossy()
            .starts_with("/tmp/dogr-hc-test-")
        {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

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
    let scratch = Scratch::new();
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
