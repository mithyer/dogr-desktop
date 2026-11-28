//! What the person chose in the settings page, and how it is kept: one small JSON file, `settings.json`, in the
//! app's settings folder (`dogr_platform::dirs::config_dir`).
//!
//! The file holds only the person's choices. Environment variables (`DOGR_THEME`, `DOGR_LANG`, `DOGR_SESSION`) win
//! for a run but are never written back, so a picture-taking or testing run does not change the saved settings.
//! A file that cannot be read gives the defaults and is kept next to it as `settings.json.broken`, so nothing the
//! person wrote is lost silently. This module is plain data (no GPUI): it is tested on its own.
// TEST:settings::tests (this file)
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file name inside the settings folder.
pub const FILE: &str = "settings.json";

/// The smallest terminal text size, in points.
pub const MIN_FONT_SIZE: f32 = 8.0;

/// The largest terminal text size, in points.
pub const MAX_FONT_SIZE: f32 = 32.0;

/// The terminal text size when the person has not chosen one (the same as herdr-app's default).
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

/// The smallest interface scale, in percent (the same range as the iOS app's text size setting).
pub const MIN_UI_SCALE: u32 = 80;

/// The largest interface scale, in percent.
pub const MAX_UI_SCALE: u32 = 140;

/// The step of the interface scale, in percent: every press of "larger" or "smaller" moves by this much.
pub const UI_SCALE_STEP: u32 = 10;

/// The interface scale when the person has not chosen one, in percent.
pub const DEFAULT_UI_SCALE: u32 = 100;

/// The language setting that follows the system's language.
pub const SYSTEM_LANGUAGE: &str = "system";

/// Which herdr-core the window talks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    /// A herdr-core of its own for this window, in a scratch folder, removed when the app ends. Nothing of the
    /// person's own terminals is touched. This is the default.
    #[default]
    Temporary,
    /// The person's own herdr-core (its `default` session): their terminals and machines, for real.
    Own,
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
    /// The scale of the interface text (and of the boxes that hold it) around the terminal, in percent: a multiple of
    /// [`UI_SCALE_STEP`] from [`MIN_UI_SCALE`] to [`MAX_UI_SCALE`]. The terminal text has its own size above.
    #[serde(rename = "uiScale")]
    pub ui_scale: u32,
    /// Which herdr-core to use; a change takes effect when the app starts again.
    pub session: SessionKind,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            theme: dogr_theme::DEFAULT_NAME.to_owned(),
            language: SYSTEM_LANGUAGE.to_owned(),
            font_size: DEFAULT_FONT_SIZE,
            ui_scale: DEFAULT_UI_SCALE,
            session: SessionKind::Temporary,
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
        DEFAULT_FONT_SIZE, DEFAULT_UI_SCALE, FILE, MAX_FONT_SIZE, MAX_UI_SCALE, MIN_FONT_SIZE,
        MIN_UI_SCALE, SYSTEM_LANGUAGE, SessionKind, Settings, clamp_font_size, clamp_ui_scale,
    };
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
    fn the_defaults_are_the_safe_ones() {
        let d = Settings::default();
        assert_eq!(d.theme, "dogr");
        assert_eq!(d.language, SYSTEM_LANGUAGE);
        assert_eq!(d.font_size, DEFAULT_FONT_SIZE);
        // Nothing of the person's own terminals is touched unless they ask for it.
        assert_eq!(d.session, SessionKind::Temporary);
    }

    #[test]
    fn save_then_load_gives_the_same_settings() {
        let scratch = Scratch::new("roundtrip");
        let settings = Settings {
            theme: "Dracula".to_owned(),
            language: "zh-TW".to_owned(),
            font_size: 17.0,
            ui_scale: 120,
            session: SessionKind::Own,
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
    fn the_file_uses_the_documented_keys() {
        let scratch = Scratch::new("keys");
        Settings::default().save(&scratch.0).unwrap();
        let text = std::fs::read_to_string(scratch.0.join(FILE)).unwrap();
        for key in [
            "\"theme\"",
            "\"language\"",
            "\"fontSize\"",
            "\"session\": \"temporary\"",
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
            r#"{"theme":"ink","somethingNew":true,"fontSize":99,"session":"own"}"#,
        )
        .unwrap();
        let loaded = Settings::load(&scratch.0);
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.settings.theme, "ink");
        // Too large a size is brought into range; the missing language is the default.
        assert_eq!(loaded.settings.font_size, MAX_FONT_SIZE);
        assert_eq!(loaded.settings.language, SYSTEM_LANGUAGE);
        assert_eq!(loaded.settings.session, SessionKind::Own);
        // An empty theme name cannot work and becomes the default.
        std::fs::write(scratch.0.join(FILE), r#"{"theme":"  "}"#).unwrap();
        assert_eq!(Settings::load(&scratch.0).settings.theme, "dogr");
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
}
