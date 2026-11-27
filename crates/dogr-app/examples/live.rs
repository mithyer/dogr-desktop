//! One live terminal on GPUI Fast: a real shell behind herdr-core (`hc connect`), its screen kept by
//! libghostty (`dogr_term::vt::Vt`), drawn with `dogr_term::paint`, keys sent back through `dogr_term::keys`.
//!
//! Run it with `cargo run -p dogr-app --example live` (a window opens; closing it stops everything).
//! `-- --type "<command>"` types a command once the first prompt shows, so a check needs no keyboard;
//! `--dump <file>` writes the painted screen's text to the file when it shows `dogr-42` and closes the window
//! (proof that the painting path ran, for a check where nobody can look at the screen).
//! With `DOGR_STATS=1` in the environment it prints, once a second, the frames painted and the kilobytes read.
//!
//! Safety: it only ever uses an isolated herdr-core session (`dogr_hc::scratch::IsolatedSession`: its own session
//! name, `XDG_*`, `HOME` and `ZDOTDIR` under /tmp). It never connects to the owner's `default` session, and the
//! session and its folder are removed when the window closes.

use dogr_hc::scratch::IsolatedSession;
use dogr_hc::{Attached, Core, Stream};
use dogr_term::cell_metrics::{CellMetrics, measure};
use dogr_term::fonts;
use dogr_term::keys::key_bytes;
use dogr_term::paint::{GridFont, hsla_of, paint_frame};
use dogr_term::vt::{OptionAsAlt, Vt, theme};
use gpui_kit::*;
use serde_json::json;
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

/// Font size in logical pixels.
const FONT_SIZE: f32 = 14.0;
/// Space around the screen, in logical pixels.
const PADDING: f32 = 8.0;

/// The window's view: one terminal.
struct Live {
    /// The screen state of the program.
    vt: Vt,
    /// The connection to the scratch core.
    core: Arc<Core>,
    /// The terminal channel of the connection.
    channel: u32,
    /// Keyboard focus of the view.
    focus: FocusHandle,
    /// Cell size of the font, measured on the first paint.
    metrics: Option<CellMetrics>,
    /// Columns and rows the program was told it has.
    grid: (u16, u16),
    /// A command to type once the first output arrived (`--type`), then cleared.
    pending_type: Option<String>,
    /// The window, to close it from outside a paint.
    window: AnyWindowHandle,
    /// Frames painted so far (the `--dump` file says how many).
    painted: u64,
    /// Bytes read from the terminal so far (`DOGR_STATS`).
    bytes: u64,
    /// `--dump`: where to write the screen's text, once.
    dump: Option<std::path::PathBuf>,
    /// What the window should say about the connection ("" while fine).
    status: String,
    /// Keeps the reader alive; dropped with the view.
    _reader: gpui_kit::Task<()>,
    /// The once-a-second printer of `DOGR_STATS`; dropped with the view.
    _stats: Option<gpui_kit::Task<()>>,
}

impl Live {
    /// Takes bytes from the core: feeds the screen, gives the core its credit back, answers the program's queries.
    ///
    /// # Parameters
    /// - `bytes`: what the program wrote.
    /// - `cx`: the view context (asks for a redraw).
    fn on_data(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.vt.write(bytes);
        self.core.credit(self.channel, bytes.len());
        let replies = self.vt.take_replies();
        if !replies.is_empty() {
            self.core.automatic_input(self.channel, &replies);
        }
        if let Some(text) = self.pending_type.take() {
            self.core
                .input(self.channel, format!("{text}\r").as_bytes());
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
        let frame = self.vt.frame();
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
        // The marker is the command's output; the typed command line only shows `$((6*7))`.
        if text.iter().any(|l| l == "dogr-42") {
            let painted = self.painted;
            let _ = std::fs::write(
                &path,
                format!(
                    "grid {}x{}, frames painted so far: {painted}\n{}\n",
                    self.grid.0,
                    self.grid.1,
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

    /// Sends a key press to the program.
    fn on_key(&mut self, ev: &KeyDownEvent, _: &mut Window, _: &mut Context<Self>) {
        // Command shortcuts (copy, paste, quit) are not handled yet.
        if ev.keystroke.modifiers.platform {
            return;
        }
        if let Some(bytes) = key_bytes(&mut self.vt, &ev.keystroke) {
            self.core.input(self.channel, &bytes);
        }
    }

    /// Draws the screen; when the area fits another number of cells, tells the program (after the paint, not inside it).
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let metrics = *self.metrics.get_or_insert_with(|| {
            measure(window, fonts::FAMILY, fonts::REGULAR, FONT_SIZE)
                .expect("the bundled font parses")
        });
        let inner = bounds.size - size(px(PADDING * 2.), px(PADDING * 2.));
        let cols = ((inner.width / metrics.size.width).floor() as u16).max(2);
        let rows = ((inner.height / metrics.size.height).floor() as u16).max(1);
        if (cols, rows) != self.grid {
            self.grid = (cols, rows);
            self.core.resize(self.channel, cols, rows);
            self.vt.resize(
                cols,
                rows,
                f32::from(metrics.size.width) as u32,
                f32::from(metrics.size.height) as u32,
            );
        }
        let frame = self.vt.frame();
        self.painted += 1;
        let font = GridFont {
            family: fonts::FAMILY,
            size: FONT_SIZE,
        };
        paint_frame(
            &frame,
            &metrics,
            &font,
            bounds.origin + point(px(PADDING), px(PADDING)),
            window,
            cx,
        );
    }
}

impl Render for Live {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .size_full()
            .bg(hsla_of(theme().bg))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        view.update(cx, |this, cx| this.paint(bounds, window, cx))
                    },
                )
                .size_full(),
            )
            .child(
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
/// - `dump`: where to write the painted screen's text (`--dump`).
/// - `cx`: the app context, to spawn the reader.
///
/// # Returns
/// The view, or the text of what failed.
fn start(
    session: &IsolatedSession,
    typed: Option<String>,
    dump: Option<std::path::PathBuf>,
    window: &mut Window,
    cx: &mut Context<Live>,
) -> Result<Live, String> {
    if !session.hc(&["server", "start"]) {
        return Err("the scratch core did not start (is `hc` on PATH?)".into());
    }
    let core = Core::connect(&session.launch()).map_err(|e| format!("connect: {e}"))?;
    let argv = vec!["/bin/zsh".to_owned(), "-f".to_owned()];
    let address = core
        .run(argv, None, json!({}), None, Some((80, 24)), json!({}))
        .map_err(|e| format!("run: {e}"))?;
    let Attached {
        channel, stream, ..
    } = core
        .attach(&address, 80, 24, json!({}))
        .map_err(|e| format!("attach: {e}"))?;
    let mut vt = Vt::new(80, 24);
    // The Mac default composes characters with Option; a shell user wants Alt (word jumps), so both Option keys send Alt.
    vt.option_as_alt = OptionAsAlt::Both;
    let reader = cx.spawn(async move |this, cx| {
        while let Ok(item) = stream.recv().await {
            let alive = match item {
                Stream::Data(bytes) => this.update(cx, |t, cx| t.on_data(&bytes, cx)).is_ok(),
                Stream::Closed(why) => {
                    let _ = this.update(cx, |t, cx| {
                        t.status = format!("terminal closed: {why}");
                        cx.notify();
                    });
                    false
                }
                Stream::Lost => {
                    let _ = this.update(cx, |t, cx| {
                        t.status = "connection to the core lost".into();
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
                let Ok(now) = this.update(cx, |t, _| (t.painted, t.bytes)) else {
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
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    Ok(Live {
        vt,
        core,
        channel,
        focus,
        metrics: None,
        grid: (80, 24),
        pending_type: typed,
        dump,
        painted: 0,
        bytes: 0,
        window: window.window_handle(),
        status: String::new(),
        _reader: reader,
        _stats: stats,
    })
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut typed, mut dump) = (None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--type" => typed = args.next(),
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
                let live = start(guard.as_ref().expect("session"), typed, dump, window, cx);
                live.unwrap_or_else(|why| panic!("cannot start the live terminal: {why}"))
            })
        })
        .expect("window");
    });
}
