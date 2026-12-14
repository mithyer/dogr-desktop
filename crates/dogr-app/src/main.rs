//! Dogr Desktop: the window and the three-column screen (machines, spaces, terminal).
//!
//! The person's choices (theme, language, text size, which herdr-core) are made in the settings page (the gear in the
//! machines column, or Cmd+, / Ctrl+,) and kept in `settings.json` in the settings folder
//! (`dogr_platform::dirs::config_dir`; `DOGR_CONFIG_DIR` names another folder, which is how checks avoid the real one).
//! The person's own theme files go in `themes/` next to it.
//!
//! Environment variables win for a run and are never saved: `DOGR_THEME` is a theme name or the path of a herdr-app
//! theme file; `DOGR_LANG` is a language (`en`, `de`, `zh`, ...); `DOGR_SESSION` is `scratch` (a throw-away core),
//! `default` or a session name (that session of the person's own core).
//!
//! Safety: by default (and with the setting "My herdr-core") the window connects to the person's own core, the
//! `default` session or the one named in the settings; everything done in the window is then real. The setting
//! "Temporary session" and `DOGR_SESSION=scratch` run against an isolated scratch herdr-core session
//! (`IsolatedSession`: its own session name, `XDG_*` and `HOME` folders under /tmp) that is stopped and removed when the
//! app ends. Every test and every agent run must use the scratch session.

// Explorer starts the app without allocating a console; the test harness retains its console.
// TEST:windows-x64-probe.yml[Verify the executable and record imported DLLs]
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

use dogr_app::i18n;
use dogr_app::session;
use dogr_app::settings::{SessionKind, Settings};
use dogr_app::ui::{self, DogrApp, Startup};
use dogr_hc::scratch::IsolatedSession;
use dogr_term::fonts;
use dogr_theme::catalog::Catalog;
use gpui_kit::*;
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

/// The theme to start with: `DOGR_THEME` when it names a theme or a readable theme file, else the saved one, else the
/// default.
///
/// # Parameters
/// - `catalog`: the themes to choose from.
/// - `settings`: the saved choices.
fn chosen_theme(catalog: &Catalog, settings: &Settings) -> dogr_theme::Theme {
    if let Ok(spec) = std::env::var("DOGR_THEME") {
        return dogr_theme::load(&spec).unwrap_or_else(|why| {
            eprintln!("{why}; using the saved theme");
            catalog
                .theme(&settings.theme)
                .unwrap_or_else(dogr_theme::default_theme)
        });
    }
    catalog
        .theme(&settings.theme)
        .unwrap_or_else(dogr_theme::default_theme)
}

fn main() {
    dogr_app::about::touch_build_stamp();
    // Started under the name `dgrs` (through the link of dgrs_tool.rs) this program is the command line of dogr-shell: run it and
    // leave, before anything of the app starts (no thread, no window, no setting is read).
    if let Some(code) = dogr_app::dgrs_tool::run_if_started_as_dgrs() {
        std::process::exit(i32::from(code));
    }
    // An app started from Finder has the system's short PATH, without the folder of `hc`: complete it before anything
    // starts a thread or a program.
    dogr_platform::path::complete_own();
    // A crash leaves the pictures of its terminals on disk: remove what dead processes left behind.
    dogr_term::pictures::sweep_dead();
    let config_dir = dogr_platform::dirs::config_dir();
    let loaded = config_dir.as_deref().map(Settings::load);
    let settings_broken = loaded.as_ref().is_some_and(|l| l.problem.is_some());
    if let Some(problem) = loaded.as_ref().and_then(|l| l.problem.as_ref()) {
        eprintln!("the settings file could not be read ({problem}); using the defaults");
    }
    let settings = loaded.map(|l| l.settings).unwrap_or_default();
    // Where herdr-core is (the person's choice from the setup page first, then the usual places); every start of `hc`
    // follows it. Nothing found is not an error here: the window shows the page that installs it.
    dogr_hc::core_bin::start(settings.core.as_deref());
    // Dogr's own names, order and splits (workspace.json); a broken file starts empty and the settings page says so.
    let workspace =
        dogr_app::store::Store::load(config_dir.as_deref(), dogr_app::store::now_secs());
    let store_broken = workspace.problem.is_some();
    if let Some(problem) = &workspace.problem {
        eprintln!("the workspace file could not be read ({problem}); starting empty");
    }
    let store = workspace.store;
    i18n::set_language(i18n::detect_with(Some(&settings.language)));
    let catalog = Catalog::new(config_dir.as_ref().map(|d| d.join("themes")).as_deref());
    let tokens = chosen_theme(&catalog, &settings);
    let (kind, session_name) = dogr_app::settings::session_in_use(
        std::env::var("DOGR_SESSION").ok().as_deref(),
        settings.session,
        &settings.session_name,
    );
    let own = kind == SessionKind::Own;
    // The size the window had when it was last resized; the window opens with it (`settings` moves into the closure).
    let window_size = settings.window_size;
    // Held outside the view so the window-closed hook can stop the core before the process exits.
    let session = Rc::new(RefCell::new((!own).then(IsolatedSession::new)));
    let for_close = session.clone();
    gpui_kit::application()
        .with_assets(dogr_app::icons::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // The name the system shows for the app's notifications (the bundle's own name wins on macOS).
            cx.set_app_identity("dev.dogr.desktop", "Dogr");
            cx.text_system()
                .add_fonts(vec![
                    Cow::Borrowed(fonts::REGULAR),
                    Cow::Borrowed(fonts::ITALIC),
                ])
                .expect("fonts");
            dogr_app::palette::apply_to_toolkit(&tokens, cx);
            ui::bind_keys(cx);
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
            gpui_kit::open_window(
                ui::window_options(window_size, cx),
                cx,
                move |window, cx| {
                    let app = cx.new(|cx| {
                        let backend = match session.borrow().as_ref() {
                            Some(scratch) => session::start_scratch(scratch),
                            None => session::start_user(&session_name),
                        };
                        DogrApp::new(
                            backend,
                            Startup {
                                settings,
                                config_dir,
                                settings_broken,
                                store,
                                store_broken,
                                catalog,
                                tokens,
                                session_in_use: kind,
                                session_name_in_use: session_name,
                            },
                            cx,
                        )
                    });
                    // The window coming back to the front looks at the connections that were lost meanwhile.
                    app.update(cx, |app, cx| app.watch_foreground(window, cx));
                    app
                },
            )
            .expect("window");
        });
}
