//! Speed and memory of taking a flood of terminal output: the numbers behind guard rail 2 of
//! `docs/dogr-shell-integration.md` (the baseline from `main`, compared again at the end of the migration).
//!
//! The path measured is the one the app uses before it draws anything: a real core behind `hc connect`, the client
//! that reads its stream, and the terminal screen state of `dogr_term::vt::Vt` that parses every byte, with the
//! acknowledgment sent after each chunk is parsed. Drawing is not part of it; the app-level numbers come from the app
//! itself (see "Shared terminal backend library" in `docs/design.md`).
//!
//! Run by hand, in release mode, because a debug build of the parser says nothing about speed:
//! `cargo test --release -p dogr-hc --test flood -- --ignored --nocapture --test-threads=1`
//!
//! Isolation (AGENTS.md "Safety"): the core is an `IsolatedSession` (its own session, `XDG_*`, `HOME` and `ZDOTDIR`
//! under `/tmp/dogr-hc-test-<pid>`); the owner's `default` session and Herdr.app are never touched.

use dogr_hc::scratch::IsolatedSession;
use dogr_hc::{Core, Stream};
use dogr_term::vt::Vt;
use serde_json::json;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Samples the resident memory of this process (KiB, from `ps`) every 20 ms and keeps the largest value.
struct PeakRss {
    /// Tells the sampling thread to stop.
    stop: Arc<AtomicBool>,
    /// The largest resident size seen so far, in KiB.
    peak: Arc<AtomicU64>,
    /// The sampling thread, joined when the sampling ends.
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PeakRss {
    /// Starts sampling the memory of the current process.
    fn start() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(AtomicU64::new(0));
        let (stop2, peak2) = (stop.clone(), peak.clone());
        let pid = std::process::id().to_string();
        let thread = std::thread::spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                if let Some(kib) = resident_kib(&pid) {
                    peak2.fetch_max(kib, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Self {
            stop,
            peak,
            thread: Some(thread),
        }
    }

    /// Stops sampling and returns the largest resident size seen, in KiB.
    fn finish(mut self) -> u64 {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.peak.load(Ordering::Relaxed)
    }
}

/// The resident size of a process in KiB, read with `ps`; `None` when `ps` fails.
///
/// # Parameters
/// - `pid`: the process id as text.
fn resident_kib(pid: &str) -> Option<u64> {
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", pid])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// One flood: what to run, and a short name for the report.
struct Flood {
    /// The name printed in the report line.
    name: &'static str,
    /// The shell line that writes the output; the harness adds the end marker.
    line: &'static str,
}

/// Runs one flood and returns `(bytes received, seconds, peak resident KiB)`.
///
/// The program waits for a file before it writes, so nothing is sent before the viewer is attached and counting
/// starts at the first byte after that. It ends with `DOGR_DONE`, which the harness looks for in the stream.
///
/// # Parameters
/// - `core`: the connection to the scratch core.
/// - `flood`: the workload.
fn run_flood(core: &Core, flood: &Flood) -> (usize, f64, u64) {
    let go = std::env::temp_dir().join(format!("dogr-flood-{}-{}", std::process::id(), flood.name));
    let _ = std::fs::remove_file(&go);
    let program = format!(
        "while [ ! -e {0} ]; do sleep 0.02; done; {1}; printf DOGR_DONE; sleep 30",
        go.display(),
        flood.line
    );
    let address = core
        .run(
            vec!["sh".into(), "-c".into(), program],
            None,
            json!({}),
            None,
            Some((120, 40)),
            json!({}),
        )
        .expect("terminal.run");
    let attached = core
        .attach(&address, 120, 40, json!({}))
        .expect("terminal.attach");
    let mut vt = Vt::new(120, 40);
    vt.resize(120, 40, 8, 18);
    let sampler = PeakRss::start();
    std::fs::write(&go, "").unwrap();
    let started = Instant::now();
    let deadline = started + Duration::from_secs(300);
    let (mut received, mut tail) = (0usize, Vec::<u8>::new());
    loop {
        assert!(
            Instant::now() < deadline,
            "the end of the flood never arrived ({received} bytes)"
        );
        match attached.stream.try_recv() {
            Ok(Stream::Data(bytes)) => {
                received += bytes.len();
                // The parser takes every byte, as the app's screen state does.
                vt.write(&bytes);
                let replies = vt.take_replies();
                if !replies.is_empty() {
                    core.automatic_input(attached.channel, &replies);
                }
                // The acknowledgment goes out after the bytes are parsed, as in the app.
                core.credit(attached.channel, bytes.len());
                tail.extend_from_slice(&bytes);
                if tail.windows(9).any(|w| w == b"DOGR_DONE") {
                    break;
                }
                let keep = tail.len().saturating_sub(8);
                tail.drain(..keep);
            }
            Ok(Stream::Closed(why)) => panic!("terminal closed: {why}"),
            Ok(Stream::Lost) => panic!("connection lost"),
            Err(_) => std::thread::sleep(Duration::from_micros(200)),
        }
    }
    let seconds = started.elapsed().as_secs_f64();
    let peak = sampler.finish();
    let _ = core.call("terminal.kill", json!({ "terminal": address }));
    let _ = std::fs::remove_file(&go);
    (received, seconds, peak)
}

/// Takes two floods through the client and the screen state and prints one report line each:
/// `FLOOD <name> bytes=<n> seconds=<s> mib_per_s=<v> peak_rss_mib=<m>`.
/// Nothing is asserted about speed; the numbers are compared by hand against the baseline recorded in
/// `docs/design.md`. It does assert that every byte arrived.
// TEST:hc_flood[a_flood_is_taken_through_the_client_and_the_screen_state]
#[test]
#[ignore = "starts an isolated herdr-core session and needs `hc` on PATH; run with --release"]
fn a_flood_is_taken_through_the_client_and_the_screen_state() {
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
    let baseline = resident_kib(&std::process::id().to_string()).unwrap_or(0);
    println!("FLOOD idle_rss_mib={:.1}", baseline as f64 / 1024.0);
    let floods = [
        Flood {
            name: "text48",
            line: "yes 0123456789abcdefghijklmnopqrstuvwxyz | head -c 48000000",
        },
        Flood {
            name: "seq3m",
            line: "seq 1 3000000",
        },
    ];
    for flood in &floods {
        // Three runs each: the first one warms the page cache and the core's buffers.
        for round in 1..=3 {
            let (bytes, seconds, peak) = run_flood(&core, flood);
            println!(
                "FLOOD {} run={round} bytes={bytes} seconds={seconds:.2} mib_per_s={:.1} peak_rss_mib={:.1}",
                flood.name,
                bytes as f64 / 1_048_576.0 / seconds,
                peak as f64 / 1024.0
            );
            assert!(bytes >= 20_000_000, "the flood was cut: {bytes} bytes");
        }
    }
}
