//! The one real terminal of the skeleton: a shell behind an isolated scratch herdr-core session.
//!
//! This is the same wiring as `examples/live.rs` (a `hc connect` channel, a `Vt` fed by it, a `TerminalView` on top), put
//! where the window can use it. It never touches the owner's own herdr-core session: the caller passes an
//! `IsolatedSession` (its own session name, `XDG_*` and `HOME` folders under /tmp), and that session is stopped and
//! its folder removed when the app ends. Spaces and panes of the owner's real session come with a later step.
use crate::core_io::CoreIo;
use crate::ui::DogrApp;
use dogr_hc::scratch::IsolatedSession;
use dogr_hc::{Attached, Core, Stream};
use dogr_term::fonts;
use dogr_term::paint::GridFont;
use dogr_term::view::TerminalView;
use dogr_term::vt::{OptionAsAlt, Theme as TerminalTheme, Vt};
use gpui_kit::*;
use serde_json::json;
use std::rc::Rc;

/// Font size in logical pixels (the same as the live example).
pub const FONT_SIZE: f32 = 14.0;
/// Space around the screen, in logical pixels.
pub const PADDING: f32 = 8.0;

/// A started local terminal.
pub struct LocalTerminal {
    /// The view that draws the screen and takes the input.
    pub view: Entity<TerminalView>,
    /// Keeps the reader task alive; dropped with the terminal.
    pub reader: Task<()>,
}

/// Starts a shell in the scratch session and builds the terminal view around it.
///
/// # Parameters
/// - `session`: the isolated session whose core runs the shell (the caller owns and later drops it).
/// - `theme`: the terminal colours.
/// - `cx`: the window's root view context; the reader task reports a closed or lost terminal back to this view.
///
/// # Returns
/// The terminal, or the text of what failed (for example `hc` is not installed).
pub fn start(
    session: &IsolatedSession,
    theme: TerminalTheme,
    cx: &mut Context<DogrApp>,
) -> Result<LocalTerminal, String> {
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
    let io = Rc::new(CoreIo { core, channel });
    let font = GridFont {
        family: fonts::FAMILY,
        size: FONT_SIZE,
    };
    let view = cx.new(|cx| {
        let mut view = TerminalView::new(vt, io, font, PADDING, cx);
        view.set_theme(theme, cx);
        view
    });
    let screen = view.downgrade();
    let reader = cx.spawn(async move |app, cx| {
        while let Ok(item) = stream.recv().await {
            let problem = match item {
                Stream::Data(bytes) => {
                    // The view is gone (the window closed): nothing left to feed.
                    if screen.update(cx, |v, cx| v.feed(&bytes, cx)).is_err() {
                        break;
                    }
                    continue;
                }
                Stream::Closed(why) => format!("terminal closed: {why}"),
                Stream::Lost => "connection to the core lost".to_owned(),
            };
            let _ = app.update(cx, |app, cx| app.set_status(problem, cx));
            break;
        }
    });
    Ok(LocalTerminal { view, reader })
}
