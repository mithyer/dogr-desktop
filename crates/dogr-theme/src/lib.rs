//! Colours of Dogr Desktop: a theme is a herdr-app theme file, unchanged, and every colour on screen comes from one
//! (AGENTS.md rule 5). This crate knows nothing about GPUI: it reads a theme file and gives the named colours (tokens)
//! as text, so it can be tested against the expected files that herdr-app's own code made.
//!
//! - [`herdr`] is herdr-app's colour code, copied (see its header and NOTICE).
//! - This file adds the lookup by name (the four presets of herdr-app and the shipped `dogr` theme), loading a theme file
//!   from a path, and reading a colour token as bytes.
//!
//! The bytes of a token are for the app to turn into its toolkit's colour type; the mapping lives in `dogr-app`.
/// The list of themes to choose from (shipped ones and the person's own folder).
pub mod catalog;
// Copied from herdr-app (not rustfmt-formatted there); kept as it is so a later diff against upstream stays small.
#[rustfmt::skip]
#[allow(clippy::type_complexity, clippy::empty_line_after_doc_comments)]
pub mod herdr;

pub use herdr::{Palette, Theme, is_light, parse_theme_file, preset, resolve};

/// The name of the theme Dogr starts with (the same as the iOS app's default).
pub const DEFAULT_NAME: &str = "dogr";

/// The `dogr` theme file: a light mint theme made for the iOS app (`Resources/Themes/dogr.json` there). A hand-made file,
/// not one of the generated Ghostty themes, so it is kept here; a test compares it with the iOS copy when that is next to it.
/// TEST:dogr-theme::tests[shipped_default_is_the_mint_theme] and tests/parity.rs[dogr_file_matches_the_ios_copy]
const DOGR_FILE: &str = include_str!("../assets/themes/dogr.json");

/// The presets of herdr-app and their names, in the order herdr-app lists them.
pub const PRESETS: &[&str] = &["graphite", "ink", "moss", "paper"];

/// The tokens of a theme file's text.
///
/// # Parameters
/// - `name`: the theme's name (the file stem); it only appears in the error text, like herdr-app's.
/// - `json`: the file's content.
///
/// # Returns
/// The resolved tokens, or the complaint herdr-app would make about the file.
pub fn from_json(name: &str, json: &str) -> Result<Theme, String> {
    let (palette, overrides) = parse_theme_file(name, json)?;
    Ok(resolve(&palette, &overrides))
}

/// A theme by name: one of herdr-app's presets, or the shipped `dogr` theme.
///
/// # Parameters
/// - `name`: `graphite`, `ink`, `moss`, `paper` or `dogr`.
///
/// # Returns
/// The tokens, or `None` when no theme has that name.
pub fn by_name(name: &str) -> Option<Theme> {
    if let Some(palette) = preset(name) {
        return Some(resolve(palette, &Default::default()));
    }
    if name == DEFAULT_NAME {
        return Some(
            from_json(DEFAULT_NAME, DOGR_FILE).expect("the shipped dogr theme file is valid"),
        );
    }
    // The themes that ship with the iOS app (embedded by `build.rs`), so `DOGR_THEME=<name>` can name any of them.
    catalog::shipped_text(name).and_then(|text| from_json(name, text).ok())
}

/// The theme Dogr starts with.
pub fn default_theme() -> Theme {
    by_name(DEFAULT_NAME).expect("the default theme exists")
}

/// A theme named by the user (the `DOGR_THEME` setting): a name known to [`by_name`], or the path of a theme file.
///
/// # Parameters
/// - `spec`: a theme name or a file path.
///
/// # Returns
/// The tokens, or the reason the spec is neither a known name nor a readable, valid theme file.
pub fn load(spec: &str) -> Result<Theme, String> {
    if let Some(theme) = by_name(spec) {
        return Ok(theme);
    }
    let path = std::path::Path::new(spec);
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("theme {spec:?}: not a known theme and not a readable file ({e})"))?;
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or(spec);
    from_json(stem, &text)
}

/// A colour token as bytes.
///
/// # Parameters
/// - `theme`: the resolved tokens.
/// - `token`: the token's name, such as `background` or `ansi4`.
///
/// # Returns
/// `[red, green, blue, alpha]` (alpha 255 for `#rrggbb`), or `None` when the token is missing or not `#rrggbb[aa]`.
pub fn rgba(theme: &Theme, token: &str) -> Option<[u8; 4]> {
    let text = theme.get(token)?;
    let hex = text.trim().strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    // Eight digits are `rrggbbaa`; six are `rrggbb` with full opacity.
    let (rgb, alpha) = if hex.len() == 8 {
        (value >> 8, value as u8)
    } else {
        (value, 255)
    };
    Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, alpha])
}

/// Whether the theme is light (its terminal background is bright), which decides the toolkit's light or dark mode.
///
/// # Parameters
/// - `theme`: the resolved tokens.
pub fn is_light_theme(theme: &Theme) -> bool {
    rgba(theme, "background")
        .is_some_and(|[r, g, b, _]| is_light(((r as u32) << 16) | ((g as u32) << 8) | b as u32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_default_is_the_mint_theme() {
        let theme = default_theme();
        assert_eq!(theme["accent"], "#86bfa9");
        assert_eq!(theme["canvas"], "#dff1e8");
        assert!(is_light_theme(&theme));
    }

    #[test]
    fn presets_resolve_and_graphite_is_dark() {
        for name in PRESETS {
            let theme = by_name(name).expect(name);
            assert_eq!(theme.len(), 42, "{name}: 26 named tokens and 16 ansi");
        }
        assert!(!is_light_theme(&by_name("graphite").unwrap()));
        assert!(is_light_theme(&by_name("paper").unwrap()));
    }

    #[test]
    fn unknown_name_is_none_and_bad_path_explains() {
        assert!(by_name("no-such-theme").is_none());
        let why = load("/no/such/theme.json").unwrap_err();
        assert!(why.contains("not a known theme"), "{why}");
    }

    #[test]
    fn rgba_reads_six_and_eight_digits() {
        let mut theme = Theme::new();
        theme.insert("a".into(), "#102030".into());
        theme.insert("b".into(), "#ffffff0e".into());
        theme.insert("c".into(), "red".into());
        assert_eq!(rgba(&theme, "a"), Some([0x10, 0x20, 0x30, 255]));
        assert_eq!(rgba(&theme, "b"), Some([255, 255, 255, 0x0e]));
        assert_eq!(rgba(&theme, "c"), None);
        assert_eq!(rgba(&theme, "missing"), None);
    }

    #[test]
    fn a_broken_file_gets_herdr_apps_complaint() {
        let why = from_json("broken", "{\"background\": \"#12\"}").unwrap_err();
        assert!(why.starts_with("themes/broken.json"), "{why}");
    }
}
