//! One live terminal on GPUI Fast: a real shell behind herdr-core (`hc connect`), its screen kept by
//! libghostty and drawn, scrolled, selected, copied and typed into by `dogr_term::view::TerminalView`.
//!
//! Run it with `cargo run -p dogr-app --example live` (a window opens; closing it stops everything).
//! `-- --type "<command>"` types a command once the first prompt shows, so a check needs no keyboard;
//! `--dump <file>` writes the painted screen's text to the file when it shows `dogr-42` and closes the window
//! (proof that the painting path ran, for a check where nobody can look at the screen).
//! `--exec <program> [arguments...]` (it takes the rest of the command line) runs that program instead of a shell, so a
//! measurement can run a fixed workload (the comparison with herdr-app does).
//! With `DOGR_STATS=1` in the environment it prints, once a second, the frames painted and the kilobytes read.
//!
//! Safety: it only ever uses an isolated herdr-core session (`dogr_hc::scratch::IsolatedSession`: its own session
//! name, `XDG_*`, `HOME` and `ZDOTDIR` under /tmp). It never connects to the owner's `default` session, and the
//! session and its folder are removed when the window closes.
use dogr_app::attached_io::{self, AttachedIo};
use dogr_app::pump::{self, Pumped};
use dogr_app::session::start_options;
use dogr_hc::link;
use dogr_hc::scratch::IsolatedSession;
use dogr_shell::herdr::{Connection, HerdrLive};
use dogr_shell::live::{Live as LiveBackend, Route, Terminal};
use dogr_shell::{CallOptions, MachineAdmin, Origin, Size, StreamItem};
use dogr_term::fonts;
use dogr_term::paint::GridFont;
use dogr_term::view::TerminalView;
use dogr_term::vt::{OptionAsAlt, Vt};
use gpui_kit::*;
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
/// Font size in logical pixels.
const FONT_SIZE: f32 = 14.0;
/// Space around the screen, in logical pixels.
const PADDING: f32 = 8.0;
/// The window's view: one terminal and a status line.
struct Live {
    /// The terminal view that does the drawing and the input.
    view: Entity<TerminalView>,
    /// A command to type once the first output arrived (`--type`), then cleared.
    pending_type: Option<String>,
    /// The window, to close it from outside a paint.
    window: AnyWindowHandle,
    /// Bytes read from the terminal so far (`DOGR_STATS`).
    bytes: u64,
    /// `--dump`: where to write the screen's text, once.
    dump: Option<std::path::PathBuf>,
    /// What the window should say about the connection ("" while fine).
    status: String,
    /// Keeps the connection to the scratch core open for as long as the window shows its terminal (the attachment's
    /// handle does not keep it).
    _connection: Connection,
    /// Keeps the reader alive; dropped with the view.
    _reader: gpui_kit::Task<()>,
    /// The once-a-second printer of `DOGR_STATS`; dropped with the view.
    _stats: Option<gpui_kit::Task<()>>,
}
impl Live {
    /// Takes bytes from the core and hands them to the terminal view; types the `--type` command after the first.
    ///
    /// # Parameters
    /// - `bytes`: what the program wrote.
    /// - `cx`: the view context (asks for a redraw).
    fn on_data(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.view.update(cx, |v, cx| v.feed(bytes, cx));
        if let Some(text) = self.pending_type.take() {
            self.view
                .update(cx, |v, _| v.send(format!("{text}\r").as_bytes()));
        }
        self.bytes += bytes.len() as u64;
        self.dump_if_done(cx);
        cx.notify();
    }
    /// `--dump`: when the screen shows the command's output, writes its text (and how many frames were painted
    /// so far) to the file once and closes the window, which ends the app and its scratch core.
    ///
    /// # Parameters
    /// - `cx`: the view context (used to close the window after the paint).
    fn dump_if_done(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.dump.clone() else {
            return;
        };
        let (grid, painted, text) = self.view.update(cx, |v, _| {
            let frame = v.vt.frame();
            let text: Vec<String> = frame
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
                .collect();
            ((v.vt.cols, v.vt.rows), v.painted(), text)
        });
        // The marker is the command's output; the typed command line only shows `$((6*7))`.
        if text.iter().any(|l| l == "dogr-42") {
            let _ = std::fs::write(
                &path,
                format!(
                    "grid {}x{}, frames painted so far: {painted}\n{}\n",
                    grid.0,
                    grid.1,
                    text.join("\n")
                ),
            );
            self.dump = None;
            // Closing runs the window-closed hook, which stops the scratch core and ends the app.
            let handle = self.window;
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            });
        }
    }
}
impl Render for Live {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone()).child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .p_1()
                .text_xs()
                .text_color(hsla(0., 0.7, 0.6, 1.))
                .child(self.status.clone()),
        )
    }
}
/// Starts the shell in the scratch core and builds the view around it.
///
/// # Parameters
/// - `session`: the isolated session whose core runs the shell.
/// - `typed`: a command to type after the first output.
/// - `exec`: the program and arguments to run instead of the shell (`--exec`), or `None` for `/bin/zsh -f`.
/// - `dump`: where to write the painted screen's text (`--dump`).
/// - `window`, `cx`: the window and view context, to build the terminal view and spawn the reader.
///
/// # Returns
/// The view, or the text of what failed.
fn start(
    session: &IsolatedSession,
    typed: Option<String>,
    exec: Option<Vec<String>>,
    dump: Option<std::path::PathBuf>,
    window: &mut Window,
    cx: &mut Context<Live>,
) -> Result<Live, String> {
    if !session.hc(&["server", "start"]) {
        return Err("the scratch core did not start (is `hc` on PATH?)".into());
    }
    let connection = link::connect(&session.launch()).map_err(|e| format!("connect: {e}"))?;
    // The machine the scratch core runs on: the only one a fresh core lists.
    let machines = connection
        .list(&link::connection_id(), CallOptions::default())
        .map_err(|e| format!("machine.list: {e}"))?;
    let this = machines
        .iter()
        .find(|m| m.origin == Origin::Host)
        .ok_or("the core lists no machine of its own")?;
    let argv = exec.unwrap_or_else(|| vec!["/bin/zsh".to_owned(), "-f".to_owned()]);
    // The window's own way to start a terminal: through the connection's handle.
    let live = HerdrLive::with_host(
        connection.clone(),
        link::connection_id(),
        this.id.clone(),
        Route::UNIX_SOCKET,
    );
    let Terminal::Herdr(pane) = live
        .start(
            &start_options(
                live.start_support(),
                this.id.clone(),
                argv,
                None,
                Vec::new(),
                None,
            ),
            CallOptions::default(),
        )
        .map_err(|e| format!("run: {e}"))?
    else {
        return Err("a herdr-core start gave another kind of terminal".into());
    };
    let attachment = connection
        .attach(
            &pane,
            Size { cols: 80, rows: 24 },
            &attached_io::attach_options(Default::default()),
            CallOptions::default(),
        )
        .map_err(|e| format!("attach: {e}"))?;
    let handle = attachment.handle().clone();
    // One thread reads the attachment; the view gives credit back after it has fed its screen.
    let items = pump::forward(attachment);
    let mut vt = Vt::new(80, 24);
    // The Mac default composes characters with Option; a shell user wants Alt (word jumps), so both Option keys send Alt.
    vt.option_as_alt = OptionAsAlt::Both;
    // The scratch core runs on this computer: no explicit owner of the size (herdr-core) and no file to send.
    let io = Rc::new(AttachedIo::new(handle, false, None, Default::default()));
    let font = GridFont {
        family: fonts::FAMILY,
        size: FONT_SIZE,
    };
    let view = cx.new(|cx| TerminalView::new(vt, io, font, PADDING, cx));
    let reader = cx.spawn(async move |this, cx| {
        while let Ok(pumped) = items.recv().await {
            let alive = match pumped {
                Pumped::Item(StreamItem::Output(bytes)) => {
                    this.update(cx, |t, cx| t.on_data(&bytes, cx)).is_ok()
                }
                // Sizes, exits and failed inputs need nothing here: the end item follows an exit.
                Pumped::Item(_) => true,
                Pumped::End { reason, note } => {
                    let why = pump::problem_text(&reason, note.as_deref());
                    let _ = this.update(cx, |t, cx| {
                        t.status = why.unwrap_or_else(|| "terminal closed".into());
                        cx.notify();
                    });
                    false
                }
            };
            if !alive {
                break;
            }
        }
    });
    // `DOGR_STATS=1`: measuring aid; prints what happened in the last second. Nothing runs without it.
    let stats = std::env::var_os("DOGR_STATS").is_some().then(|| {
        cx.spawn(async move |this, cx| {
            let mut last = (0u64, 0u64);
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                let Ok(now) = this.update(cx, |t, cx| (t.view.read(cx).painted(), t.bytes)) else {
                    break;
                };
                eprintln!(
                    "stats: {} frames, {} KB read in the last second",
                    now.0 - last.0,
                    (now.1 - last.1) / 1024
                );
                last = now;
            }
        })
    });
    let focus = view.read(cx).focus_handle().clone();
    window.focus(&focus, cx);
    Ok(Live {
        view,
        pending_type: typed,
        dump,
        bytes: 0,
        window: window.window_handle(),
        status: String::new(),
        _connection: connection,
        _reader: reader,
        _stats: stats,
    })
}
fn main() {
    let mut args = std::env::args().skip(1);
    let (mut typed, mut dump, mut exec) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--type" => typed = args.next(),
            // Everything after `--exec` is the program and its arguments.
            "--exec" => {
                exec = Some(args.by_ref().collect::<Vec<_>>());
                break;
            }
            "--dump" => dump = args.next().map(std::path::PathBuf::from),
            other => eprintln!("unknown argument {other}"),
        }
    }
    // Held outside the view so the window-closed hook can stop the core before the process exits.
    let session = Rc::new(RefCell::new(Some(IsolatedSession::new())));
    let for_close = session.clone();
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(fonts::REGULAR),
                Cow::Borrowed(fonts::ITALIC),
            ])
            .expect("fonts");
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() {
                // Dropping the session stops its core and removes its folder.
                for_close.borrow_mut().take();
                cx.quit();
            }
        })
        .detach();
        // Cmd+Q or an OS quit does not close the window first, so the session is also dropped here
        // (a killed process still leaves its folder; `IsolatedSession::new` sweeps those at the next start).
        let for_quit = session.clone();
        cx.on_app_quit(move |_| {
            let for_quit = for_quit.clone();
            async move {
                for_quit.borrow_mut().take();
            }
        })
        .detach();
        let session = session.clone();
        gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
            cx.new(|cx| {
                let guard = session.borrow();
                let live = start(
                    guard.as_ref().expect("session"),
                    typed,
                    exec,
                    dump,
                    window,
                    cx,
                );
                live.unwrap_or_else(|why| panic!("cannot start the live terminal: {why}"))
            })
        })
        .expect("window");
    });
}
