//! Compare resolved colours with the iOS app's recorded parity fixtures, kept in this repository so that a standalone
//! checkout runs the same checks. The fixtures and shared theme snapshot must be updated together.
use std::path::{Path, PathBuf};

/// The checked-in parity fixtures, independent of any parent checkout.
/// TEST:self[presets_match_the_expected_files, theme_files_match_the_expected_files]
fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The expected tokens of a fixture file, as a map.
fn expected(path: &Path) -> dogr_theme::Theme {
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("fixture json")
}

/// Every preset resolves to exactly what herdr-app's code made for it.
/// TEST:self (guards `dogr_theme::by_name` presets against herdr-app's own results)
#[test]
fn presets_match_the_expected_files() {
    let fixtures = fixtures_root();
    for name in dogr_theme::PRESETS {
        let want = expected(&fixtures.join(format!("preset-{name}.tokens.json")));
        assert_eq!(dogr_theme::by_name(name).unwrap(), want, "preset {name}");
    }
}

/// Every theme file that has an expected file resolves to it (the hand-made themes and the Ghostty sample).
/// TEST:self (guards the copied `resolve` and `parse_theme_file`)
#[test]
fn theme_files_match_the_expected_files() {
    let fixtures = fixtures_root();
    let themes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/themes");
    let mut checked = 0;
    for entry in std::fs::read_dir(&fixtures).expect("fixtures") {
        let path = entry.expect("entry").path();
        let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(name) = file.strip_suffix(".tokens.json") else {
            continue;
        };
        let theme_file = themes.join(format!("{name}.json"));
        // preset-*.tokens.json have no theme file (checked above); fixture-only themes live elsewhere and are skipped.
        if !theme_file.is_file() {
            continue;
        }
        let got = dogr_theme::load(theme_file.to_str().unwrap())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(got, expected(&path), "theme {name}");
        checked += 1;
    }
    assert!(checked >= 5, "only {checked} theme files were compared");
}

/// The default catalog actually embeds the checked-in theme files, not an empty or stale parent directory.
/// TEST:self (guards `build.rs` and `catalog::shipped_text` against missing inputs)
#[test]
fn checked_in_themes_are_embedded_by_default() {
    // A caller deliberately selecting a different theme directory is testing its own snapshot instead.
    if option_env!("DOGR_THEMES_DIR").is_some() {
        eprintln!("skipped: DOGR_THEMES_DIR selected a different theme snapshot at build time");
        return;
    }
    let themes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/themes");
    let mut checked = 0;
    for entry in std::fs::read_dir(&themes).expect("checked-in themes") {
        let path = entry.expect("theme entry").path();
        if path.extension().and_then(|value| value.to_str()) != Some("json") {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|value| value.to_str())
            .expect("theme name");
        let expected = std::fs::read_to_string(&path).expect("theme text");
        assert_eq!(
            dogr_theme::catalog::shipped_text(name),
            Some(expected.as_str()),
            "theme {name}"
        );
        checked += 1;
    }
    assert!(checked >= 5, "only {checked} themes were embedded");
}

/// The built-in `dogr` fallback matches the shared desktop snapshot of the iOS theme.
/// TEST:self (guards the built-in fallback against the checked-in snapshot)
#[test]
fn dogr_file_matches_the_shared_snapshot() {
    let shared = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/themes/dogr.json"),
    )
    .expect("shared dogr.json");
    let here = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes/dogr.json"),
    )
    .expect("dogr.json");
    assert_eq!(
        here, shared,
        "crates/dogr-theme/assets/themes/dogr.json differs from resources/themes/dogr.json"
    );
}
