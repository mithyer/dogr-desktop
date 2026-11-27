//! Dogr Desktop: the window and the three-column screen (machines, spaces, terminal).
//!
//! Settings by environment (until a settings page exists): `DOGR_THEME` is a theme name (`dogr`, `graphite`, `ink`,
//! `moss`, `paper`) or the path of a herdr-app theme file; `DOGR_LANG` is a language (`en`, `de`, `zh`, ...), else the
//! system's is used.
//!
//! Safety: the terminal in the window runs in an isolated scratch herdr-core session (`IsolatedSession`: its own
//! session name, `XDG_*` and `HOME` folders under /tmp). It never connects to the owner's `default` session, and the
//! session is stopped and its folder removed when the app ends.
use dogr_app::local;
use dogr_app::model;
use dogr_app::palette::{self, Palette};
use dogr_app::ui::DogrApp;
use dogr_hc::scratch::IsolatedSession;
use dogr_term::fonts;
use gpui_kit::*;
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

/// The theme to use: `DOGR_THEME` when it names a theme or a readable theme file, else the default.
fn chosen_theme() -> dogr_theme::Theme {
    match std::env::var("DOGR_THEME") {
        Ok(spec) => dogr_theme::load(&spec).unwrap_or_else(|why| {
            eprintln!("{why}; using the default theme");
            dogr_theme::default_theme()
        }),
        Err(_) => dogr_theme::default_theme(),
    }
}

fn main() {
    let tokens = chosen_theme();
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
        palette::apply_to_toolkit(&tokens, cx);
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() {
                // Dropping the session stops its core and removes its folder.
                for_close.borrow_mut().take();
                cx.quit();
            }
        })
        .detach();
        // Cmd+Q does not close the window first, so the session is also dropped when the app quits.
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
                let local = {
                    let guard = session.borrow();
                    local::start(
                        guard.as_ref().expect("session"),
                        palette::terminal_theme(&tokens),
                        cx,
                    )
                };
                DogrApp::new(model::sample(), Palette::new(&tokens), local, window, cx)
            })
        })
        .expect("window");
    });
}
