//! What the person chose in the settings page, and how it is kept: one small JSON file, `settings.json`, in the
//! app's settings folder (`dogr_platform::dirs::config_dir`).
//!
//! The file holds only the person's choices. Environment variables (`DOGR_THEME`, `DOGR_LANG`, `DOGR_SESSION`) win
//! for a run but are never written back, so a picture-taking or testing run does not change the saved settings.
//! A file that cannot be read gives the defaults and is kept next to it as `settings.json.broken`, so nothing the
//! person wrote is lost silently. This module is plain data (no GPUI): it is tested on its own.
// TEST:settings::tests (this file)
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The file name inside the settings folder.
pub const FILE: &str = "settings.json";

/// The smallest terminal text size, in points.
pub const MIN_FONT_SIZE: f32 = 8.0;

/// The largest terminal text size, in points.
pub const MAX_FONT_SIZE: f32 = 32.0;

/// The terminal text size when the person has not chosen one (the same as herdr-app's default).
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

/// Offer plain Ctrl+V as a paste shortcut on Windows, where users expect it. The other app bindings stay unchanged.
pub(crate) const HAS_CTRL_V_PASTE_SWITCH: bool = cfg!(target_os = "windows");

/// The smallest interface scale, in percent (the same range as the iOS app's text size setting).
pub const MIN_UI_SCALE: u32 = 80;

/// The largest interface scale, in percent.
pub const MAX_UI_SCALE: u32 = 140;

/// The step of the interface scale, in percent: every press of "larger" or "smaller" moves by this much.
pub const UI_SCALE_STEP: u32 = 10;

/// The interface scale when the person has not chosen one, in percent.
pub const DEFAULT_UI_SCALE: u32 = 100;

/// The smallest window side that is remembered, in logical pixels: a size dragged (or hand-edited) below this is brought
/// up to it, so the next start never opens a window too small to use.
pub const MIN_WINDOW_SIDE: f32 = 320.0;

/// The largest window side that is remembered, in logical pixels: a hand-edited huge number cannot ask for a window
/// bigger than any screen (the system also limits a window to its screen when it opens).
pub const MAX_WINDOW_SIDE: f32 = 8192.0;

/// The language setting that follows the system's language.
pub const SYSTEM_LANGUAGE: &str = "system";

/// The name of herdr-core's own session, the one `hc` uses when nobody names another (`HC_SESSION` unset).
pub const DEFAULT_SESSION: &str = "default";

/// The longest session name Dogr accepts. herdr-core puts the name into a Unix socket path, which the system limits
/// to about 100 bytes, so a long name could make the core refuse to start.
pub const MAX_SESSION_NAME: usize = 24;

/// Which herdr-core the window talks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    /// A herdr-core of its own for this window, in a scratch folder, removed when the app ends. Nothing of the
    /// person's own terminals is touched. Used for tests and for taking pictures.
    Temporary,
    /// The person's own herdr-core: the session named by [`Settings::session_name`] (`default` unless they chose
    /// another one), with their terminals and machines, for real. This is the default.
    #[default]
    Own,
}

/// The size of the window in logical pixels, kept so that the next start opens it as large as it was left.
// TEST:settings::tests[a_window_size_is_made_usable, the_window_size_is_saved_and_a_file_without_it_has_none]
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowSize {
    /// The width in logical pixels.
    pub width: f32,
    /// The height in logical pixels.
    pub height: f32,
}

impl WindowSize {
    /// Brings a size onto whole pixels between [`MIN_WINDOW_SIDE`] and [`MAX_WINDOW_SIDE`].
    ///
    /// # Returns
    /// The size made usable, or `None` when a side is not a number (a hand-edited file): the window then opens at the
    /// default size. Whole pixels also make two readings of an unchanged window equal, so a frame that did not
    /// change the size never counts as a change.
    // TEST:settings::tests[a_window_size_is_made_usable]
    pub fn valid(self) -> Option<WindowSize> {
        if !self.width.is_finite() || !self.height.is_finite() {
            return None;
        }
        Some(WindowSize {
            width: self.width.round().clamp(MIN_WINDOW_SIDE, MAX_WINDOW_SIDE),
            height: self.height.round().clamp(MIN_WINDOW_SIDE, MAX_WINDOW_SIDE),
        })
    }
}

/// Whether a window size seen in a frame is a change that must be remembered.
///
/// # Parameters
/// - `before`: the size seen in the frame before, `None` in the very first frame.
/// - `now`: the size seen now.
///
/// # Returns
/// `true` only when the window had a size before and it is another one now: opening the window is not a change, and
/// the size the window opens with must not be written over the saved one.
// TEST:settings::tests[only_a_real_resize_is_a_change]
pub fn window_size_changed(before: Option<WindowSize>, now: WindowSize) -> bool {
    before.is_some_and(|before| before != now)
}

/// The person's choices.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The theme's name (a file stem of the themes folders, or a preset).
    pub theme: String,
    /// A language column (`en`, `zh`, `zh-TW`, ...) or [`SYSTEM_LANGUAGE`].
    pub language: String,
    /// The terminal text size in points, between [`MIN_FONT_SIZE`] and [`MAX_FONT_SIZE`].
    #[serde(rename = "fontSize")]
    pub font_size: f32,
    /// Whether plain Ctrl+V pastes in Windows terminals. Kept on other platforms so the choice travels with the file.
    /// A file from before the switch has no key and gets the struct's default (`true`).
    // TEST:settings::tests[an_old_file_pastes_on_ctrl_v_by_default, save_then_load_gives_the_same_settings]
    #[serde(rename = "ctrlVPastes")]
    pub ctrl_v_pastes: bool,
    /// Whether a small copy of a picture shows beside the `read` line of an agent that has read a picture file (and a
    /// click on it opens the picture big). A file from before the switch has no key and gets the struct's default (`true`).
    // TEST:settings::tests[an_old_file_shows_read_pictures_by_default, save_then_load_gives_the_same_settings]
    #[serde(rename = "readPictures")]
    pub read_pictures: bool,
    /// The scale of the interface text (and of the boxes that hold it) around the terminal, in percent: a multiple of
    /// [`UI_SCALE_STEP`] from [`MIN_UI_SCALE`] to [`MAX_UI_SCALE`]. The terminal text has its own size above.
    #[serde(rename = "uiScale")]
    pub ui_scale: u32,
    /// What older versions let the person choose on the settings page: their own herdr-core, or a temporary one. The
    /// page does not show it any more (the cores are records the person adds, see `crate::dgrn_hosts`); it is read once
    /// to turn the old choice into a record (`crate::store::Store::list_cores`), and a saved
    /// [`SessionKind::Temporary`] still starts a temporary core ([`fixed_core`]).
    pub session: SessionKind,
    /// The herdr-core session older versions used when [`Settings::session`] is [`SessionKind::Own`]: [`DEFAULT_SESSION`]
    /// (the core every `hc` command reaches without a name) or a name the person chose, cleaned by
    /// [`clean_session_name`]. Read once with [`Settings::session`] to make the record of that core.
    #[serde(rename = "sessionName")]
    pub session_name: String,
    /// The quick commands: buttons in the terminal bar that open a floating terminal and run a command (see
    /// [`crate::quick`]). One list for every machine; cleaned by [`crate::quick::clean`].
    #[serde(rename = "quickCommands")]
    pub quick: Vec<crate::quick::QuickCommand>,
    /// Whether the built-in quick commands were put into [`Settings::quick`] already. A file from before them has no such
    /// key, so the first start that knows them adds them once ([`crate::quick::seed`]); a person who then removes them
    /// keeps them removed. (A field's own `default` is `false`, not the struct's.)
    #[serde(rename = "quickSeeded", default)]
    pub quick_seeded: bool,
    /// When to send a system notification about an agent (see [`crate::notify`]); off until the person turns it on.
    pub notify: crate::notify::Rules,
    /// The size the window had when it was last resized, so that the next start opens it as large; `None` (the key is
    /// left out of the file) until the person has resized it once, then the window opens at the default size.
    #[serde(rename = "windowSize", skip_serializing_if = "Option::is_none")]
    pub window_size: Option<WindowSize>,
    /// The remembered floating clipboard geometry (position, size and internal list width inside the main window);
    /// `None` (left out of the file) until the person moves or resizes the clipboard panel.
    // TEST:settings::tests[the_clipboard_layout_is_saved_and_a_file_without_it_has_none, save_then_load_gives_the_same_settings]
    #[serde(
        rename = "clipboardLayout",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub clipboard_layout: Option<crate::clip_bounds::ClipLayout>,
    /// Last opened saved clipboard item id per machine key (`""` for this computer, `<conn>|<machine>` for a remote
    /// machine), so closing and reopening the clipboard restores what was shown. Omitted when empty.
    // TEST:settings::tests[clipboard_selected_is_saved_and_sanitized, save_then_load_gives_the_same_settings]
    #[serde(
        rename = "clipboardSelected",
        default,
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub clipboard_selected: BTreeMap<String, String>,
    /// How much of a pane's width the conversation panel takes, as a part of 1 (see `ui/conversation_area.rs`): one width
    /// for every pane, changed by dragging the panel's left edge. A file from before the panel has no key and gets the
    /// struct's default.
    // TEST:settings::tests[a_conversation_width_is_kept_in_its_range, save_then_load_gives_the_same_settings]
    #[serde(rename = "conversationWidth")]
    pub conversation_width: f32,
    /// How much of a pane's height the conversation panel takes, as a part of 1, set by dragging its bottom edge: one
    /// height for every pane. `None` (never dragged) is the whole pane but a few free rows at the bottom.
    // TEST:settings::tests[a_conversation_height_is_kept_in_its_range, save_then_load_gives_the_same_settings]
    #[serde(rename = "conversationHeight", skip_serializing_if = "Option::is_none")]
    pub conversation_height: Option<f32>,
    /// Which side columns the person folded away (the square buttons at the bottom of the dividers), so that the next
    /// start opens them folded again. The key is left out of the file while nothing is folded.
    #[serde(
        rename = "foldedColumns",
        default,
        skip_serializing_if = "crate::layout::Folded::is_none"
    )]
    pub folded: crate::layout::Folded,
    /// The herdr-core program the person chose in the setup page ("I have it somewhere") because it is not where the app
    /// looks (see `dogr_hc::core_bin`). The key is left out of the file until one is chosen.
    #[serde(rename = "core", default, skip_serializing_if = "Option::is_none")]
    pub core: Option<String>,
    /// Whether the app looks for a newer Dogr by itself (see [`crate::app_update`]): once after the start and then every
    /// few hours, by reading one small file from GitHub. On by default; "Check now" in the settings works either way.
    /// A file from before this setting has no key and gets the struct's default (`true`).
    #[serde(rename = "updateCheck")]
    pub update_check: bool,
    /// Whether update checks (both automatic and manual "Check now") also read the preview channel
    /// (`preview/<target>.json`) in addition to stable releases. Off by default; a file from before this setting has
    /// no key and gets `false`.
    // TEST:settings::tests[an_old_file_does_not_enable_preview_updates, save_then_load_gives_the_same_settings]
    #[serde(rename = "updatePreview", default)]
    pub update_preview: bool,
    /// The parent folder a new worktree goes into when the folder field of the create page is left empty: an absolute
    /// path, `~/...`, or a path relative to the repository's main checkout (`../trees`), cleaned by
    /// [`clean_worktree_parent`]. Empty means the built-in place, `~/.dogr/worktrees/<repository folder name>`. A file from
    /// before this setting has no key and gets the empty text.
    // TEST:settings::tests[a_worktree_parent_is_kept_only_when_the_machine_would_take_it, save_then_load_gives_the_same_settings]
    #[serde(rename = "worktreeParent")]
    pub worktree_parent: String,
    /// Whether the person closed the one-time card that suggests Full Disk Access for a dogr-backend run from its Mac app
    /// (`crate::access_toast::advice`). Closing it is final: the settings page keeps a permanent row with the state and the
    /// buttons (Components page). A file from before this setting has no key and gets the struct's default (`false`: the
    /// card may show once).
    // TEST:settings::tests[an_old_file_has_not_closed_the_disk_advice, save_then_load_gives_the_same_settings]
    #[serde(rename = "diskAdviceClosed")]
    pub disk_advice_closed: bool,
    /// The version of `dgrm` whose reminder the person closed last (`crate::dgrm_tool::toast`): it is not told of again, also
    /// after a restart, and a later version is. The key is left out of the file until one is closed.
    // TEST:settings::tests[save_then_load_gives_the_same_settings]
    #[serde(
        rename = "dgrmReminderClosed",
        default,
        skip_serializing_if = "String::is_empty"
    )]
    pub dgrm_reminder_closed: String,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            theme: dogr_theme::DEFAULT_NAME.to_owned(),
            language: SYSTEM_LANGUAGE.to_owned(),
            font_size: DEFAULT_FONT_SIZE,
            ctrl_v_pastes: true,
            read_pictures: true,
            ui_scale: DEFAULT_UI_SCALE,
            session: SessionKind::Own,
            session_name: DEFAULT_SESSION.to_owned(),
            quick: crate::tools::builtins(),
            quick_seeded: true,
            notify: crate::notify::Rules::default(),
            window_size: None,
            clipboard_layout: None,
            clipboard_selected: BTreeMap::new(),
            conversation_width: DEFAULT_CONVERSATION_WIDTH,
            conversation_height: None,
            folded: crate::layout::Folded::None,
            core: None,
            update_check: true,
            update_preview: false,
            worktree_parent: String::new(),
            disk_advice_closed: false,
            dgrm_reminder_closed: String::new(),
        }
    }
}

/// The settings read from a folder, and what went wrong on the way.
#[derive(Debug)]
pub struct Loaded {
    /// The settings (the defaults when there is no usable file).
    pub settings: Settings,
    /// Set when a file existed but could not be used: the reason. The file was kept as `settings.json.broken`.
    pub problem: Option<String>,
}

/// Brings a text size into the allowed range and onto whole points.
///
/// # Parameters
/// - `size`: any number; NaN and infinity give the default.
///
/// # Returns
/// A whole number of points from [`MIN_FONT_SIZE`] to [`MAX_FONT_SIZE`].
// TEST:settings::tests[font_size_stays_in_range]
pub fn clamp_font_size(size: f32) -> f32 {
    if !size.is_finite() {
        return DEFAULT_FONT_SIZE;
    }
    size.round().clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

/// How much of a pane's width the conversation panel takes until the person drags its edge: the narrowest it can be (it
/// is still drawn at least 40 columns wide, see `ui/conversation_area.rs`).
pub const DEFAULT_CONVERSATION_WIDTH: f32 = MIN_CONVERSATION_WIDTH;

/// The smallest part of a pane's width the conversation panel can be dragged to.
pub const MIN_CONVERSATION_WIDTH: f32 = 0.2;

/// The smallest part of a pane's height the conversation panel can be dragged to (it is also drawn a few rows tall at
/// least, see `ui/conversation_area.rs`).
pub const MIN_CONVERSATION_HEIGHT: f32 = 0.2;

/// Brings the width of the conversation panel into the allowed range.
///
/// # Parameters
/// - `part`: a part of the pane's width; NaN and infinity give the default.
///
/// # Returns
/// A part from [`MIN_CONVERSATION_WIDTH`] to 1 (the whole pane).
// TEST:settings::tests[a_conversation_width_is_kept_in_its_range]
pub fn clamp_conversation_width(part: f32) -> f32 {
    if !part.is_finite() {
        return DEFAULT_CONVERSATION_WIDTH;
    }
    part.clamp(MIN_CONVERSATION_WIDTH, 1.0)
}

/// Brings an interface scale onto the allowed steps.
///
/// # Parameters
/// - `percent`: any number, for example from a hand-edited file.
///
/// # Returns
/// The nearest multiple of [`UI_SCALE_STEP`] from [`MIN_UI_SCALE`] to [`MAX_UI_SCALE`] (a half step rounds up).
// TEST:settings::tests[the_ui_scale_stays_on_its_steps]
pub fn clamp_ui_scale(percent: u32) -> u32 {
    let stepped = (percent + UI_SCALE_STEP / 2) / UI_SCALE_STEP * UI_SCALE_STEP;
    stepped.clamp(MIN_UI_SCALE, MAX_UI_SCALE)
}

/// Brings a session name into what herdr-core accepts and what fits a socket path.
///
/// # Parameters
/// - `raw`: whatever was typed or read from a hand-edited file.
///
/// # Returns
/// The name without spaces around it, cut to [`MAX_SESSION_NAME`] characters, with every character other than an
/// ASCII letter, digit, `-` or `_` removed (these are always valid in a folder, socket and pipe name on every
/// system); [`DEFAULT_SESSION`] when nothing is left.
// TEST:settings::tests[a_session_name_is_cleaned_to_what_the_core_accepts]
pub fn clean_session_name(raw: &str) -> String {
    let kept: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(MAX_SESSION_NAME)
        .collect();
    if kept.is_empty() {
        DEFAULT_SESSION.to_owned()
    } else {
        kept
    }
}

/// Keeps only safe, bounded `(machine_key -> item_id)` entries loaded from `settings.json`.
///
/// # Parameters
/// - `raw`: the deserialized map of remembered clipboard selections.
///
/// # Returns
/// A cleaned map with at most 64 entries whose keys and item ids are bounded and free of control or path characters.
// TEST:settings::tests[clipboard_selected_is_saved_and_sanitized]
pub fn clean_clipboard_selected(raw: BTreeMap<String, String>) -> BTreeMap<String, String> {
    const MAX_MACHINES: usize = 64;
    const MAX_KEY_CHARS: usize = 256;
    const MAX_ID_CHARS: usize = 128;
    raw.into_iter()
        .filter(|(machine, id)| {
            let key_ok =
                machine.chars().count() <= MAX_KEY_CHARS && !machine.chars().any(char::is_control);
            let id_ok = !id.is_empty()
                && id.len() <= MAX_ID_CHARS
                && !id.contains("..")
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
            key_ok && id_ok
        })
        .take(MAX_MACHINES)
        .collect()
}

/// Brings the default parent folder of new worktrees into what a machine takes.
///
/// # Parameters
/// - `raw`: whatever was typed or read from a hand-edited file.
///
/// # Returns
/// The text without spaces around it when [`dogr_hc::worktree::parent_ok`] accepts it (an empty text is the built-in
/// place); an empty text when it does not, so a bad value in a file never reaches the script.
// TEST:settings::tests[a_worktree_parent_is_kept_only_when_the_machine_would_take_it]
pub fn clean_worktree_parent(raw: &str) -> String {
    let text = raw.trim();
    if dogr_hc::worktree::parent_ok(text) {
        text.to_owned()
    } else {
        String::new()
    }
}

/// A core the whole run is tied to, instead of the cores the person saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fixed {
    /// A temporary core of its own, in a scratch folder, removed when the app ends.
    Scratch,
    /// One session of the person's own herdr-core.
    Named(String),
}

/// Whether a run is tied to one core. The environment (`DOGR_SESSION`) says so for a test or a picture; a saved choice of
/// [`SessionKind::Temporary`] (older versions had it on the settings page) does too. Every other run uses the cores the
/// person saved (`crate::dgrn_hosts`).
///
/// # Parameters
/// - `env`: the value of `DOGR_SESSION`, if set. `scratch` is a temporary core of its own, `default` is the person's
///   default session, any other value that is already a clean session name is that session; anything else (empty, with
///   odd characters) is ignored, so a typo cannot silently reach another core.
/// - `saved`: the saved kind.
///
/// # Returns
/// The core the run is tied to, or `None` for an ordinary run.
// TEST:settings::tests[the_environment_ties_a_run_to_one_core]
pub fn fixed_core(env: Option<&str>, saved: SessionKind) -> Option<Fixed> {
    match env {
        Some("scratch") => Some(Fixed::Scratch),
        Some(name) if !name.is_empty() && clean_session_name(name) == name => {
            Some(Fixed::Named(name.to_owned()))
        }
        _ => (saved == SessionKind::Temporary).then_some(Fixed::Scratch),
    }
}

impl Settings {
    /// The interface scale as a factor (100 % is 1.0).
    pub fn ui_factor(&self) -> f32 {
        self.ui_scale as f32 / 100.0
    }

    /// Reads the settings file of a folder.
    ///
    /// # Parameters
    /// - `dir`: the settings folder; a missing folder or file gives the defaults without a problem.
    ///
    /// # Returns
    /// The settings, made valid (an empty theme name becomes the default; the size is brought into range), and a
    /// problem text when the file could not be read or parsed (it is then copied to `settings.json.broken`).
    // TEST:settings::tests[a_missing_file_gives_the_defaults, a_broken_file_is_kept_and_defaults_are_used, unknown_and_missing_keys_are_tolerated]
    pub fn load(dir: &Path) -> Loaded {
        let path = dir.join(FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Loaded {
                    settings: Settings::default(),
                    problem: None,
                };
            }
            Err(e) => return Self::broken(&path, format!("cannot read the file ({e})")),
        };
        match serde_json::from_str::<Settings>(&text) {
            Ok(settings) => Loaded {
                settings: settings.valid(),
                problem: None,
            },
            Err(e) => Self::broken(&path, e.to_string()),
        }
    }

    /// The defaults, after keeping an unusable file as `<name>.broken`.
    ///
    /// # Parameters
    /// - `path`: the unusable file.
    /// - `reason`: why it cannot be used.
    fn broken(path: &Path, reason: String) -> Loaded {
        let mut kept = path.as_os_str().to_owned();
        kept.push(".broken");
        // A failed copy is not worth stopping for: the defaults are used either way.
        let _ = std::fs::copy(path, PathBuf::from(kept));
        Loaded {
            settings: Settings::default(),
            problem: Some(reason),
        }
    }

    /// The same settings with values that cannot work replaced by the defaults.
    fn valid(mut self) -> Settings {
        if self.theme.trim().is_empty() {
            self.theme = dogr_theme::DEFAULT_NAME.to_owned();
        }
        if self.language.trim().is_empty() {
            self.language = SYSTEM_LANGUAGE.to_owned();
        }
        self.font_size = clamp_font_size(self.font_size);
        self.ui_scale = clamp_ui_scale(self.ui_scale);
        self.session_name = clean_session_name(&self.session_name);
        self.worktree_parent = clean_worktree_parent(&self.worktree_parent);
        if !self.quick_seeded {
            self.quick = crate::quick::seed(std::mem::take(&mut self.quick));
            self.quick_seeded = true;
        }
        self.quick = crate::quick::clean(std::mem::take(&mut self.quick));
        self.notify = self.notify.valid();
        self.window_size = self.window_size.and_then(WindowSize::valid);
        self.clipboard_layout = self
            .clipboard_layout
            .and_then(crate::clip_bounds::ClipLayout::valid);
        self.clipboard_selected =
            clean_clipboard_selected(std::mem::take(&mut self.clipboard_selected));
        self.conversation_width = clamp_conversation_width(self.conversation_width);
        self.conversation_height = self
            .conversation_height
            .map(|part| part.clamp(MIN_CONVERSATION_HEIGHT, 1.0));
        self
    }

    /// Writes the settings file (the folder is made if it is missing).
    ///
    /// # Parameters
    /// - `dir`: the settings folder.
    ///
    /// # Returns
    /// An error when the folder or the file cannot be written. The file is written whole under another name and then
    /// renamed, so a crash cannot leave half a file.
    // TEST:settings::tests[save_then_load_gives_the_same_settings]
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        text.push('\n');
        let target = dir.join(FILE);
        let temporary = dir.join(format!("{FILE}.{}.tmp", std::process::id()));
        std::fs::write(&temporary, text)?;
        std::fs::rename(&temporary, &target).inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_CONVERSATION_WIDTH, DEFAULT_FONT_SIZE, DEFAULT_SESSION, DEFAULT_UI_SCALE, FILE,
        MAX_FONT_SIZE, MAX_SESSION_NAME, MAX_UI_SCALE, MIN_CONVERSATION_HEIGHT,
        MIN_CONVERSATION_WIDTH, MIN_FONT_SIZE, MIN_UI_SCALE, SYSTEM_LANGUAGE, SessionKind,
        Settings, WindowSize, clamp_conversation_width, clamp_font_size, clamp_ui_scale,
        clean_session_name, clean_worktree_parent, window_size_changed,
    };
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    /// A scratch folder that removes itself.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir()
                .join(format!("dogr-settings-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("scratch dir");
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let scratch = Scratch::new("missing");
        let loaded = Settings::load(&scratch.0);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.problem.is_none());
        let none = Settings::load(&scratch.0.join("no-such-folder"));
        assert!(none.problem.is_none());
    }

    #[test]
    fn the_defaults_use_the_persons_own_core() {
        let d = Settings::default();
        assert_eq!(d.theme, "dogr");
        assert_eq!(d.language, SYSTEM_LANGUAGE);
        assert_eq!(d.font_size, DEFAULT_FONT_SIZE);
        // The window shows the person's own terminals (the `default` session) unless they chose otherwise.
        assert_eq!(d.session, SessionKind::Own);
        assert_eq!(d.session_name, DEFAULT_SESSION);
    }

    /// Old settings files enable the new shortcut, while an explicit opt-out is honored.
    #[test]
    fn an_old_file_pastes_on_ctrl_v_by_default() {
        let scratch = Scratch::new("ctrl-v-paste");
        std::fs::write(scratch.0.join(FILE), r#"{ "fontSize": 14 }"#).unwrap();
        assert!(Settings::load(&scratch.0).settings.ctrl_v_pastes);
        std::fs::write(scratch.0.join(FILE), r#"{ "ctrlVPastes": false }"#).unwrap();
        assert!(!Settings::load(&scratch.0).settings.ctrl_v_pastes);
    }

    /// Old settings files show the pictures of `read` lines, while an explicit opt-out is honored.
    #[test]
    fn an_old_file_shows_read_pictures_by_default() {
        let scratch = Scratch::new("read-pictures");
        std::fs::write(scratch.0.join(FILE), r#"{ "fontSize": 14 }"#).unwrap();
        assert!(Settings::load(&scratch.0).settings.read_pictures);
        std::fs::write(scratch.0.join(FILE), r#"{ "readPictures": false }"#).unwrap();
        assert!(!Settings::load(&scratch.0).settings.read_pictures);
    }

    /// A file from before the disk advice has not closed it; an explicit close is kept.
    #[test]
    fn an_old_file_has_not_closed_the_disk_advice() {
        let scratch = Scratch::new("disk-advice");
        std::fs::write(scratch.0.join(FILE), r#"{ "fontSize": 14 }"#).unwrap();
        assert!(!Settings::load(&scratch.0).settings.disk_advice_closed);
        std::fs::write(scratch.0.join(FILE), r#"{ "diskAdviceClosed": true }"#).unwrap();
        assert!(Settings::load(&scratch.0).settings.disk_advice_closed);
    }

    /// The default folder of new worktrees: none in an old file, kept when the machine would take it, dropped when not.
    #[test]
    fn a_worktree_parent_is_kept_only_when_the_machine_would_take_it() {
        let scratch = Scratch::new("worktree-parent");
        std::fs::write(scratch.0.join(FILE), r#"{ "fontSize": 14 }"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.worktree_parent, "");
        std::fs::write(
            scratch.0.join(FILE),
            r#"{ "worktreeParent": "  ../trees  " }"#,
        )
        .unwrap();
        assert_eq!(
            Settings::load(&scratch.0).settings.worktree_parent,
            "../trees"
        );
        // A value the script would refuse never reaches it.
        std::fs::write(scratch.0.join(FILE), r#"{ "worktreeParent": "a/../b" }"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.worktree_parent, "");
        assert_eq!(clean_worktree_parent("~/wt"), "~/wt");
        assert_eq!(clean_worktree_parent("~bob/wt"), "");
    }

    // TEST:settings[an_old_file_checks_for_updates_until_the_person_says_no]
    #[test]
    fn an_old_file_checks_for_updates_until_the_person_says_no() {
        let scratch = Scratch::new("update-check");
        // A file from before the setting: no key, so the default (on).
        std::fs::write(scratch.0.join(FILE), r#"{ "fontSize": 14 }"#).unwrap();
        assert!(Settings::load(&scratch.0).settings.update_check);
        // A person's "off" is kept.
        std::fs::write(scratch.0.join(FILE), r#"{ "updateCheck": false }"#).unwrap();
        assert!(!Settings::load(&scratch.0).settings.update_check);
    }

    // TEST:settings[an_old_file_does_not_enable_preview_updates]
    #[test]
    fn an_old_file_does_not_enable_preview_updates() {
        let scratch = Scratch::new("update-preview");
        // A file from before the setting has no key and defaults to off.
        std::fs::write(scratch.0.join(FILE), r#"{ "fontSize": 14 }"#).unwrap();
        assert!(!Settings::load(&scratch.0).settings.update_preview);
        // Enabling preview updates persists across reloads.
        std::fs::write(scratch.0.join(FILE), r#"{ "updatePreview": true }"#).unwrap();
        assert!(Settings::load(&scratch.0).settings.update_preview);
    }

    // TEST:settings[a_fresh_start_has_the_built_in_buttons, an_old_file_gets_the_built_in_buttons_once]
    #[test]
    fn a_fresh_start_has_the_built_in_buttons() {
        let scratch = Scratch::new("fresh-quick");
        let loaded = Settings::load(&scratch.0).settings;
        let commands: Vec<_> = loaded.quick.iter().map(|q| q.command.as_str()).collect();
        assert_eq!(commands, ["lazygit", "yazi"]);
        assert!(loaded.quick_seeded);
    }

    #[test]
    fn an_old_file_gets_the_built_in_buttons_once() {
        let scratch = Scratch::new("old-quick");
        // A file written before the built-in buttons: an empty list and no marker.
        std::fs::write(scratch.0.join(FILE), r#"{ "quickCommands": [] }"#).unwrap();
        let mut loaded = Settings::load(&scratch.0).settings;
        assert_eq!(loaded.quick.len(), 2);
        assert!(loaded.quick_seeded);
        // The person removes them: they stay removed after a save and a load.
        loaded.quick.clear();
        loaded.save(&scratch.0).unwrap();
        let again = Settings::load(&scratch.0).settings;
        assert!(again.quick.is_empty());
        // A file that has its own list and no marker keeps it and gains the two buttons in front.
        std::fs::write(
            scratch.0.join(FILE),
            r#"{ "quickCommands": [ { "name": "Top", "command": "htop" } ] }"#,
        )
        .unwrap();
        let own = Settings::load(&scratch.0).settings;
        let names: Vec<_> = own.quick.iter().map(|q| q.label()).collect();
        assert_eq!(names, ["lazygit", "yazi", "Top"]);
    }

    #[test]
    fn a_file_from_before_notifications_has_them_off_and_a_wild_one_is_tidied() {
        let scratch = Scratch::new("old-notify");
        std::fs::create_dir_all(&scratch.0).unwrap();
        std::fs::write(scratch.0.join(FILE), r#"{ "theme": "Dracula" }"#).unwrap();
        let loaded = Settings::load(&scratch.0).settings;
        assert!(!loaded.notify.on);
        assert_eq!(loaded.notify, crate::notify::Rules::default());
        // A hand-edited number outside its range is brought back.
        std::fs::write(
            scratch.0.join(FILE),
            r#"{ "notify": { "on": true, "blocked": { "stillSec": 999 } } }"#,
        )
        .unwrap();
        let wild = Settings::load(&scratch.0).settings;
        assert!(wild.notify.on);
        assert_eq!(wild.notify.blocked.still_sec, crate::notify::STILL_MAX);
    }

    #[test]
    fn save_then_load_gives_the_same_settings() {
        let scratch = Scratch::new("roundtrip");
        let settings = Settings {
            theme: "Dracula".to_owned(),
            language: "zh-TW".to_owned(),
            font_size: 17.0,
            ctrl_v_pastes: false,
            read_pictures: false,
            ui_scale: 120,
            session: SessionKind::Temporary,
            session_name: "work".to_owned(),
            quick: vec![crate::quick::QuickCommand {
                name: "Files".to_owned(),
                command: "yazi".to_owned(),
            }],
            quick_seeded: true,
            notify: crate::notify::Rules {
                on: true,
                ..crate::notify::Rules::default()
            },
            window_size: Some(WindowSize {
                width: 1280.0,
                height: 800.0,
            }),
            clipboard_layout: Some(crate::clip_bounds::ClipLayout {
                x: 120.0,
                y: 80.0,
                width: 900.0,
                height: 560.0,
                list_width: Some(280.0),
            }),
            clipboard_selected: BTreeMap::from([
                ("".to_owned(), "a1b2c3d4".to_owned()),
                ("local-core|box".to_owned(), "deadbeef".to_owned()),
            ]),
            conversation_width: 0.6,
            conversation_height: Some(0.7),
            folded: crate::layout::Folded::Machines,
            core: Some("/opt/herdr/bin/herdr-core".to_owned()),
            // The opposite of the default, so the round trip proves the key is kept.
            update_check: false,
            update_preview: true,
            worktree_parent: "../trees".to_owned(),
            // The opposite of the default, so the round trip proves the key is kept.
            disk_advice_closed: true,
            dgrm_reminder_closed: "0.9.8".to_owned(),
        };
        settings.save(&scratch.0.join("deeper")).expect("save");
        let loaded = Settings::load(&scratch.0.join("deeper"));
        assert_eq!(loaded.settings, settings);
        assert!(loaded.problem.is_none());
        // No temporary file is left behind.
        let names: Vec<_> = std::fs::read_dir(scratch.0.join("deeper"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![FILE.to_owned()]);
    }

    #[test]
    fn a_window_size_is_made_usable() {
        let size = |width, height| WindowSize { width, height };
        // Fractions go to whole pixels, extremes to the limits, and a size that is not a number to nothing.
        assert_eq!(size(1280.4, 799.6).valid(), Some(size(1280.0, 800.0)));
        assert_eq!(size(10.0, -5.0).valid(), Some(size(320.0, 320.0)));
        assert_eq!(size(1e9, 9000.0).valid(), Some(size(8192.0, 8192.0)));
        assert_eq!(size(f32::NAN, 800.0).valid(), None);
        assert_eq!(size(800.0, f32::INFINITY).valid(), None);
    }

    #[test]
    fn only_a_real_resize_is_a_change() {
        let a = WindowSize {
            width: 1000.0,
            height: 700.0,
        };
        let b = WindowSize {
            width: 1100.0,
            height: 700.0,
        };
        // The first frame, and a frame with the same size, change nothing.
        assert!(!window_size_changed(None, a));
        assert!(!window_size_changed(Some(a), a));
        assert!(window_size_changed(Some(a), b));
    }

    #[test]
    fn the_window_size_is_saved_and_a_file_without_it_has_none() {
        let scratch = Scratch::new("window-size");
        // A file from before the setting has none, and a default settings file does not write the key.
        std::fs::write(scratch.0.join(FILE), "{ \"theme\": \"dogr\" }").unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.window_size, None);
        Settings::default().save(&scratch.0).unwrap();
        let text = std::fs::read_to_string(scratch.0.join(FILE)).unwrap();
        assert!(!text.contains("windowSize"), "{text}");
        // The key is named `windowSize`, and a hand-edited value is made usable when the file is read.
        std::fs::write(
            scratch.0.join(FILE),
            "{ \"windowSize\": { \"width\": 5.0, \"height\": 900.4 } }",
        )
        .unwrap();
        let loaded = Settings::load(&scratch.0);
        assert!(loaded.problem.is_none());
        assert_eq!(
            loaded.settings.window_size,
            Some(WindowSize {
                width: 320.0,
                height: 900.0
            })
        );
    }

    /// The folded side columns are written under `foldedColumns` only while something is folded, and a file from before
    /// the setting, or with a word that means nothing, opens with nothing folded.
    // TEST:settings::tests[the_folded_columns_are_saved_and_a_file_without_them_has_none]
    #[test]
    fn the_folded_columns_are_saved_and_a_file_without_them_has_none() {
        use crate::layout::Folded;
        let scratch = Scratch::new("folded");
        std::fs::write(scratch.0.join(FILE), "{ \"theme\": \"dogr\" }").unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.folded, Folded::None);
        Settings::default().save(&scratch.0).unwrap();
        let text = std::fs::read_to_string(scratch.0.join(FILE)).unwrap();
        assert!(!text.contains("foldedColumns"), "{text}");
        for (folded, word) in [(Folded::Machines, "machines"), (Folded::Both, "both")] {
            let settings = Settings {
                folded,
                ..Settings::default()
            };
            settings.save(&scratch.0).unwrap();
            let text = std::fs::read_to_string(scratch.0.join(FILE)).unwrap();
            assert!(
                text.contains(&format!("\"foldedColumns\": \"{word}\"")),
                "{text}"
            );
            assert_eq!(Settings::load(&scratch.0).settings.folded, folded);
        }
        // A word that means nothing is a file that cannot be read: the defaults are used and the file is kept.
        std::fs::write(scratch.0.join(FILE), "{ \"foldedColumns\": \"spaces\" }").unwrap();
        let loaded = Settings::load(&scratch.0);
        assert!(loaded.problem.is_some());
        assert_eq!(loaded.settings.folded, Folded::None);
    }

    /// The chosen herdr-core is written under `core` only once one is chosen, and a file without it has none.
    // TEST:settings::tests[a_chosen_core_is_kept_and_a_file_without_one_has_none]
    #[test]
    fn a_chosen_core_is_kept_and_a_file_without_one_has_none() {
        let scratch = Scratch::new("core");
        std::fs::write(scratch.0.join(FILE), "{ \"theme\": \"dogr\" }").unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.core, None);
        Settings::default().save(&scratch.0).unwrap();
        let text = std::fs::read_to_string(scratch.0.join(FILE)).unwrap();
        assert!(!text.contains("\"core\""), "{text}");
        let settings = Settings {
            core: Some("/opt/herdr/herdr-core".to_owned()),
            ..Settings::default()
        };
        settings.save(&scratch.0).unwrap();
        let text = std::fs::read_to_string(scratch.0.join(FILE)).unwrap();
        assert!(
            text.contains("\"core\": \"/opt/herdr/herdr-core\""),
            "{text}"
        );
        assert_eq!(
            Settings::load(&scratch.0).settings.core.as_deref(),
            Some("/opt/herdr/herdr-core")
        );
    }

    #[test]
    fn the_file_uses_the_documented_keys() {
        let scratch = Scratch::new("keys");
        Settings::default().save(&scratch.0).unwrap();
        let text = std::fs::read_to_string(scratch.0.join(FILE)).unwrap();
        for key in [
            "\"theme\"",
            "\"language\"",
            "\"fontSize\"",
            "\"session\": \"own\"",
            "\"sessionName\": \"default\"",
        ] {
            assert!(text.contains(key), "{key} in {text}");
        }
    }

    #[test]
    fn a_broken_file_is_kept_and_defaults_are_used() {
        let scratch = Scratch::new("broken");
        std::fs::write(scratch.0.join(FILE), "{ theme: nope").unwrap();
        let loaded = Settings::load(&scratch.0);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.problem.is_some());
        let kept = std::fs::read_to_string(scratch.0.join("settings.json.broken")).unwrap();
        assert_eq!(kept, "{ theme: nope");
    }

    #[test]
    fn unknown_and_missing_keys_are_tolerated() {
        let scratch = Scratch::new("partial");
        std::fs::write(
            scratch.0.join(FILE),
            r#"{"theme":"ink","somethingNew":true,"fontSize":99,"session":"temporary"}"#,
        )
        .unwrap();
        let loaded = Settings::load(&scratch.0);
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.settings.theme, "ink");
        // Too large a size is brought into range; the missing language is the default.
        assert_eq!(loaded.settings.font_size, MAX_FONT_SIZE);
        assert_eq!(loaded.settings.language, SYSTEM_LANGUAGE);
        assert_eq!(loaded.settings.session, SessionKind::Temporary);
        // A file from before the session name existed uses the default session.
        assert_eq!(loaded.settings.session_name, DEFAULT_SESSION);
        // An empty theme name cannot work and becomes the default.
        std::fs::write(scratch.0.join(FILE), r#"{"theme":"  "}"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.theme, "dogr");
    }

    #[test]
    fn a_session_name_is_cleaned_to_what_the_core_accepts() {
        assert_eq!(clean_session_name("work"), "work");
        assert_eq!(clean_session_name("  My_Work-2  "), "My_Work-2");
        // Nothing typed, or only characters a path cannot hold, means the default session.
        assert_eq!(clean_session_name(""), DEFAULT_SESSION);
        assert_eq!(clean_session_name("   "), DEFAULT_SESSION);
        assert_eq!(clean_session_name("../.."), DEFAULT_SESSION);
        // Characters a folder or pipe name cannot hold are dropped, the rest is kept.
        assert_eq!(clean_session_name("a/b c:d"), "abcd");
        // A long name is cut so the socket path stays short.
        let long = "x".repeat(MAX_SESSION_NAME + 10);
        assert_eq!(clean_session_name(&long).len(), MAX_SESSION_NAME);
        // A hand-edited file is cleaned on load.
        let scratch = Scratch::new("session-name");
        std::fs::write(scratch.0.join(FILE), r#"{"sessionName":"a b/c"}"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.session_name, "abc");
    }

    // TEST:settings::tests[the_environment_ties_a_run_to_one_core]
    #[test]
    fn the_environment_ties_a_run_to_one_core() {
        use super::{Fixed, fixed_core};
        let own = SessionKind::Own;
        let temporary = SessionKind::Temporary;
        // Nothing in the environment: the saved cores, unless the old saved choice was a temporary core.
        assert_eq!(fixed_core(None, own), None);
        assert_eq!(fixed_core(None, temporary), Some(Fixed::Scratch));
        // `scratch` is always a scratch core, whatever is saved.
        assert_eq!(fixed_core(Some("scratch"), own), Some(Fixed::Scratch));
        // `default` and any clean name reach that session of the person's own core.
        assert_eq!(
            fixed_core(Some("default"), temporary),
            Some(Fixed::Named("default".to_owned()))
        );
        assert_eq!(
            fixed_core(Some("test-1"), own),
            Some(Fixed::Named("test-1".to_owned()))
        );
        // A value that is not a clean name (or empty) is ignored: the saved choice stays.
        assert_eq!(fixed_core(Some("a b"), temporary), Some(Fixed::Scratch));
        assert_eq!(fixed_core(Some(""), own), None);
    }

    #[test]
    fn font_size_stays_in_range() {
        assert_eq!(clamp_font_size(1.0), MIN_FONT_SIZE);
        assert_eq!(clamp_font_size(500.0), MAX_FONT_SIZE);
        assert_eq!(clamp_font_size(13.6), 14.0);
        assert_eq!(clamp_font_size(f32::NAN), DEFAULT_FONT_SIZE);
        assert_eq!(clamp_font_size(f32::INFINITY), DEFAULT_FONT_SIZE);
    }

    #[test]
    fn the_ui_scale_stays_on_its_steps() {
        assert_eq!(clamp_ui_scale(0), MIN_UI_SCALE);
        assert_eq!(clamp_ui_scale(500), MAX_UI_SCALE);
        assert_eq!(clamp_ui_scale(100), DEFAULT_UI_SCALE);
        // A value off the steps goes to the nearest step; half a step goes up.
        assert_eq!(clamp_ui_scale(104), 100);
        assert_eq!(clamp_ui_scale(105), 110);
        assert_eq!(clamp_ui_scale(139), 140);
        // The factor is the percentage over 100.
        let mut s = Settings::default();
        assert_eq!(s.ui_factor(), 1.0);
        s.ui_scale = 130;
        assert!((s.ui_factor() - 1.3).abs() < 1e-6);
    }

    #[test]
    fn a_hand_edited_scale_is_brought_onto_the_steps_on_load() {
        let scratch = Scratch::new("scale");
        std::fs::write(scratch.0.join(FILE), r#"{"uiScale":133}"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.ui_scale, 130);
        // A file from before the setting existed has the default.
        std::fs::write(scratch.0.join(FILE), r#"{"theme":"dogr"}"#).unwrap();
        assert_eq!(
            Settings::load(&scratch.0).settings.ui_scale,
            DEFAULT_UI_SCALE
        );
    }

    #[test]
    fn a_conversation_width_is_kept_in_its_range() {
        let scratch = Scratch::new("conversation-width");
        // An older file has no key: the default.
        std::fs::write(scratch.0.join(FILE), r#"{"theme":"dogr"}"#).unwrap();
        assert_eq!(
            Settings::load(&scratch.0).settings.conversation_width,
            DEFAULT_CONVERSATION_WIDTH
        );
        std::fs::write(scratch.0.join(FILE), r#"{"conversationWidth":7}"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.conversation_width, 1.0);
        assert_eq!(clamp_conversation_width(0.0), MIN_CONVERSATION_WIDTH);
        assert_eq!(clamp_conversation_width(0.6), 0.6);
        assert_eq!(
            clamp_conversation_width(f32::NAN),
            DEFAULT_CONVERSATION_WIDTH
        );
    }

    #[test]
    fn a_conversation_height_is_kept_in_its_range() {
        let scratch = Scratch::new("conversation-height");
        let load = |text: &str| {
            std::fs::write(scratch.0.join(FILE), text).unwrap();
            Settings::load(&scratch.0).settings.conversation_height
        };
        // A file without the key has no chosen height.
        assert_eq!(load(r#"{"theme":"dogr"}"#), None);
        assert_eq!(load(r#"{"conversationHeight":7}"#), Some(1.0));
        assert_eq!(
            load(r#"{"conversationHeight":0.01}"#),
            Some(MIN_CONVERSATION_HEIGHT)
        );
    }

    #[test]
    fn the_clipboard_layout_is_saved_and_a_file_without_it_has_none() {
        let scratch = Scratch::new("clipboard-layout");
        // An older settings file without clipboardLayout loads cleanly with `None`.
        std::fs::write(scratch.0.join(FILE), r#"{"theme":"dogr"}"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.clipboard_layout, None);
        // Saving a layout persists it and reads the exact rounded layout back.
        let settings = Settings {
            clipboard_layout: Some(crate::clip_bounds::ClipLayout {
                x: 120.0,
                y: 90.0,
                width: 880.0,
                height: 540.0,
                list_width: Some(260.0),
            }),
            ..Settings::default()
        };
        settings.save(&scratch.0).unwrap();
        assert_eq!(
            Settings::load(&scratch.0).settings.clipboard_layout,
            settings.clipboard_layout
        );
    }

    #[test]
    fn clipboard_selected_is_saved_and_sanitized() {
        let scratch = Scratch::new("clipboard-selected");
        // An older settings file without clipboardSelected loads cleanly with an empty map.
        std::fs::write(scratch.0.join(FILE), r#"{"theme":"dogr"}"#).unwrap();
        assert!(
            Settings::load(&scratch.0)
                .settings
                .clipboard_selected
                .is_empty()
        );
        // Hand-edited bad ids (empty, path traversal, slash, control chars) are dropped while valid entries survive.
        std::fs::write(
            scratch.0.join(FILE),
            r#"{"clipboardSelected":{"":"a1b2c3d4","bad1":"","bad2":"../escape","bad3":"a/b","bad\n":"ok123456","remote|1":"2026-item_1"}}"#,
        )
        .unwrap();
        let loaded = Settings::load(&scratch.0).settings.clipboard_selected;
        assert_eq!(
            loaded,
            BTreeMap::from([
                ("".to_owned(), "a1b2c3d4".to_owned()),
                ("remote|1".to_owned(), "2026-item_1".to_owned()),
            ])
        );
    }
}
