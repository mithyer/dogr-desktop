//! What it costs in CPU to take a flood of terminal output from the library through `pump::forward`, compared with
//! reading the attachment directly (polling, or blocking) on the same thread. The throughput is the same in all three
//! ways (the core is the limit); the CPU is not: the core sends a flood in frames of about 350 bytes, so a thread that is
//! woken for every frame spends more on the wake-ups than on the screen state. This check keeps `pump::forward`'s
//! resting between bursts honest (see `BURST_REST` in `src/pump.rs`, and "Shared terminal backend library" in
//! `docs/design.md`).
//!
//! Run by hand, in release mode (a debug build of the parser says nothing about speed):
//! `cargo test --release -p dogr-app --test forward_cost -- --ignored --nocapture --test-threads=1`
//! It prints `FORWARD mode=<poll|block|forward> items=<n> mean_item=<bytes> seconds=<s> cpu_seconds=<c>` for two rounds
//! of three ways; compare `cpu_seconds` of `forward` with the other two. Nothing is asserted about speed.
//!
//! Isolation (AGENTS.md "Safety when testing"): the core is an `IsolatedSession` (its own session, `XDG_*`, `HOME` and
//! `ZDOTDIR` under `/tmp/dogr-hc-test-<pid>`); the owner's `default` session and Dogr are never touched.
use dogr_app::attached_io::attach_options;
use dogr_app::pump::{Pumped, forward};
use dogr_app::session::start_options;
use dogr_hc::link;
use dogr_hc::scratch::IsolatedSession;
use dogr_shell::herdr::HerdrLive;
use dogr_shell::live::{Live, Route, Terminal};
use dogr_shell::{CallOptions, MachineAdmin, Origin, Size, StreamItem, TerminalAdmin};
use dogr_term::vt::Vt;
use std::process::Command;
use std::time::{Duration, Instant};

/// The CPU seconds (user and system) this process has used so far, read with `ps` (resolution: a hundredth of a second).
fn cpu_seconds() -> f64 {
    let out = Command::new("ps")
        .args(["-o", "time=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps runs");
    let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    // The text is `M:SS.hh` or `H:MM:SS.hh`: fold the parts from the left.
    text.split(':').fold(0.0, |total, part| {
        total * 60.0 + part.parse::<f64>().unwrap_or(0.0)
    })
}

/// Takes a flood of 48 MB through the three ways of reading one attachment and prints a line for each.
// TEST:forward_cost[the_forwarder_costs_no_more_cpu_than_reading_directly]
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH; run with --release"]
fn the_forwarder_costs_no_more_cpu_than_reading_directly() {
    let scratch = IsolatedSession::new();
    assert!(
        scratch.hc(&["server", "start"]),
        "the scratch core did not start"
    );
    let connection = link::connect(&scratch.launch()).expect("connect to the scratch core");
    // The machine the scratch core runs on: the only one a fresh core lists.
    let machine = connection
        .list(&link::connection_id(), CallOptions::default())
        .expect("machine.list")
        .into_iter()
        .find(|m| m.origin == Origin::Host)
        .expect("the core lists its own machine");
    // The window's own way to start a terminal: through the connection's handle.
    let live = HerdrLive::with_host(
        connection.clone(),
        link::connection_id(),
        machine.id.clone(),
        Route::UNIX_SOCKET,
    );
    for mode in ["poll", "block", "forward", "poll", "block", "forward"] {
        // The program waits for this file before it writes, so counting starts when the viewer is attached.
        let go = std::env::temp_dir().join(format!("dogr-fwd-{}-{mode}", std::process::id()));
        let _ = std::fs::remove_file(&go);
        let program = format!(
            "while [ ! -e {} ]; do sleep 0.02; done; yes 0123456789abcdefghijklmnopqrstuvwxyz | head -c 48000000; \
             printf DOGR_DONE; sleep 30",
            go.display()
        );
        let size = Size {
            cols: 120,
            rows: 40,
        };
        let terminal = live
            .start(
                &start_options(
                    live.start_support(),
                    machine.id.clone(),
                    vec!["sh".into(), "-c".into(), program],
                    None,
                    Vec::new(),
                    None,
                ),
                CallOptions::default(),
            )
            .expect("terminal.run");
        let Terminal::Herdr(pane) = terminal else {
            panic!("a herdr-core start gives a herdr-core terminal");
        };
        let attachment = connection
            .attach(
                &pane,
                size,
                &attach_options(Default::default()),
                CallOptions::default(),
            )
            .expect("terminal.attach");
        let handle = attachment.handle().clone();
        let mut vt = Vt::new(120, 40);
        vt.resize(120, 40, 8, 18);
        let (mut items, mut received, mut tail) = (0usize, 0usize, Vec::<u8>::new());
        // What the app does with one chunk: the screen state parses it, the acknowledgment goes back, the end marker is
        // looked for. Returns whether the marker was seen.
        let mut feed = |bytes: &[u8]| -> bool {
            items += 1;
            received += bytes.len();
            vt.write(bytes);
            let replies = vt.take_replies();
            if !replies.is_empty() {
                let _ = handle.send_automatic(&replies);
            }
            handle.acknowledge(bytes.len());
            tail.extend_from_slice(bytes);
            let done = tail.windows(9).any(|w| w == b"DOGR_DONE");
            let keep = tail.len().saturating_sub(8);
            tail.drain(..keep);
            done
        };
        let cpu_before = cpu_seconds();
        std::fs::write(&go, "").unwrap();
        let started = Instant::now();
        match mode {
            // Looking with a pause when nothing is there: the cheapest way, and the one `flood.rs` measures.
            "poll" => {
                let mut attachment = attachment;
                loop {
                    match attachment.try_recv() {
                        Ok(StreamItem::Output(bytes)) => {
                            if feed(&bytes) {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => std::thread::sleep(Duration::from_micros(200)),
                    }
                }
            }
            // Waiting for each item in the library's own queue: a wake-up for every frame.
            "block" => {
                let mut attachment = attachment;
                while let Some(item) = attachment.recv() {
                    if let StreamItem::Output(bytes) = item
                        && feed(&bytes)
                    {
                        break;
                    }
                }
            }
            // The way of the app: the forwarding thread and a channel to the reader.
            _ => {
                let items_in = forward(attachment);
                while let Ok(item) = items_in.recv_blocking() {
                    if let Pumped::Item(StreamItem::Output(bytes)) = item
                        && feed(&bytes)
                    {
                        break;
                    }
                }
                // The resting between bursts must not lose the end: closing the terminal still ends the stream with
                // an `End`, after the items that were queued before it.
                let _ = connection.kill(&pane, CallOptions::default());
                let deadline = Instant::now() + Duration::from_secs(10);
                let mut ended = false;
                while Instant::now() < deadline && !ended {
                    match items_in.try_recv() {
                        Ok(Pumped::End { .. }) => ended = true,
                        Ok(_) => {}
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                }
                assert!(
                    ended,
                    "closing the terminal never ended the forwarded stream"
                );
            }
        }
        let seconds = started.elapsed().as_secs_f64();
        let cpu = cpu_seconds() - cpu_before;
        println!(
            "FORWARD mode={mode} items={items} mean_item={} seconds={seconds:.2} cpu_seconds={cpu:.2}",
            received / items.max(1)
        );
        assert!(received >= 48_000_000, "only {received} bytes arrived");
        let _ = connection.kill(&pane, CallOptions::default());
        let _ = std::fs::remove_file(&go);
    }
}
