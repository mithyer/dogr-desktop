//! Dogr Desktop: the window and the three-column screen (machines, spaces, terminal).
//!
//! Settings by environment (until a settings page exists): `DOGR_THEME` is a theme name (`dogr`, `graphite`, `ink`,
//! `moss`, `paper`) or the path of a herdr-app theme file; `DOGR_LANG` is a language (`en`, `de`, `zh`, ...), else the
//! system's is used.
//!
//! Safety: by default the window runs against an isolated scratch herdr-core session (`IsolatedSession`: its own
//! session name, `XDG_*` and `HOME` folders under /tmp). It never connects to the owner's `default` session, and the
//! session is stopped and its folder removed when the app ends. `DOGR_SESSION=default` connects to the owner's own core
//! instead (their terminals and machines; everything done in the window is then real).
use dogr_app::palette::{self, Palette};
use dogr_app::session;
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

/// Whether the owner asked for their own core (`DOGR_SESSION=default`) instead of a scratch one.
fn wants_own_core() -> bool {
    std::env::var("DOGR_SESSION").is_ok_and(|v| v == "default")
}

fn main() {
    let tokens = chosen_theme();
    let own = wants_own_core();
    // Held outside the view so the window-closed hook can stop the core before the process exits.
    let session = Rc::new(RefCell::new((!own).then(IsolatedSession::new)));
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
        gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| {
            cx.new(|cx| {
                let backend = match session.borrow().as_ref() {
                    Some(scratch) => session::start_scratch(scratch),
                    None => session::start_user(),
                };
                DogrApp::new(
                    backend,
                    Palette::new(&tokens),
                    palette::terminal_theme(&tokens),
                    cx,
                )
            })
        })
        .expect("window");
    });
}
