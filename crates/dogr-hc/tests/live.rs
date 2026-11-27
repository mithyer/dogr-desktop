//! Live check against a real `hc` (herdr-core): a real shell behind `hc connect`, its bytes fed into
//! `dogr_term::vt::Vt`, and a typed command read back from the screen.
//!
//! Run by hand (it starts a core, so it is ignored by default):
//! `cargo test -p dogr-hc --test live -- --ignored --nocapture`
//!
//! Isolation (AGENTS.md "Safety"): `dogr_hc::scratch::IsolatedSession` gives the core its own session
//! `test-<pid>`, the four `XDG_*` folders, `HOME` and `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`; the owner's
//! `default` session and Herdr.app are never touched, and the folder is removed when the test ends.

use dogr_hc::scratch::IsolatedSession;
use dogr_hc::{Core, Stream};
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
