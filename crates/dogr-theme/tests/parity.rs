//! The colours this crate resolves against the expected files that herdr-app's own code made (the iOS app's parity
//! fixtures, in the herdogr-v2 repository this one is a submodule of). When the folder is not there (a clone of
//! dogr-desktop on its own), every test here says so and passes: the check needs the parent repository.
use std::path::{Path, PathBuf};

/// The herdogr-v2 repository root above this submodule, if there is one.
fn parent_root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    root.join("app-ios/CollieKit/Tests/CollieKitTests/Fixtures/Themes")
        .is_dir()
        .then_some(root)
}

/// The expected tokens of a fixture file, as a map.
fn expected(path: &Path) -> dogr_theme::Theme {
    serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("fixture json")
}

/// Every preset resolves to exactly what herdr-app's code made for it.
/// TEST:self (guards `dogr_theme::by_name` presets against herdr-app's own results)
#[test]
fn presets_match_the_expected_files() {
    let Some(root) = parent_root() else {
        eprintln!("skipped: no herdogr-v2 repository above this one");
        return;
    };
    for name in dogr_theme::PRESETS {
        let want = expected(&root.join(format!(
            "app-ios/CollieKit/Tests/CollieKitTests/Fixtures/Themes/preset-{name}.tokens.json"
        )));
        assert_eq!(dogr_theme::by_name(name).unwrap(), want, "preset {name}");
    }
}

/// Every theme file that has an expected file resolves to it (the hand-made themes and the Ghostty sample).
/// TEST:self (guards the copied `resolve` and `parse_theme_file`)
#[test]
fn theme_files_match_the_expected_files() {
    let Some(root) = parent_root() else {
        eprintln!("skipped: no herdogr-v2 repository above this one");
        return;
    };
    let fixtures = root.join("app-ios/CollieKit/Tests/CollieKitTests/Fixtures/Themes");
    let themes = root.join("app-ios/CollieKit/Sources/CollieKit/Resources/Themes");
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

/// The shipped `dogr` theme file here is the iOS app's file (a hand-made theme; the copy must not drift).
#[test]
fn dogr_file_matches_the_ios_copy() {
    let Some(root) = parent_root() else {
        eprintln!("skipped: no herdogr-v2 repository above this one");
        return;
    };
    let ios = std::fs::read_to_string(
        root.join("app-ios/CollieKit/Sources/CollieKit/Resources/Themes/dogr.json"),
    )
    .expect("ios dogr.json");
    let here = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/themes/dogr.json"),
    )
    .expect("dogr.json");
    assert_eq!(
        here, ios,
        "crates/dogr-theme/assets/themes/dogr.json differs from the iOS app's copy"
    );
}
