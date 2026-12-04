//! Build script: embeds the shipped theme files so Dogr offers the same themes as the iOS app.
//!
//! `resources/themes` is a reviewed snapshot of the iOS app's `Resources/Themes` folder, including the hand-made
//! and Ghostty themes. `DOGR_THEMES_DIR` names another folder. When no folder is found the build still works, and only
//! the `dogr` theme and the four presets remain.
//!
//! It writes `shipped.rs` into `OUT_DIR`: a sorted table of `(name, file text)`, each text embedded with `include_str!`.
use std::fmt::Write as _;
use std::path::PathBuf;

/// Embed the selected snapshot as a sorted table used by the theme catalog.
/// TEST:tests/parity.rs[theme_files_match_the_expected_files]
fn main() {
    println!("cargo:rerun-if-env-changed=DOGR_THEMES_DIR");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = std::env::var_os("DOGR_THEMES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../resources/themes"));
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    match (std::fs::read_dir(&dir), dir.canonicalize()) {
        (Ok(read), Ok(root)) => {
            for entry in read.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    // An absolute path: `include_str!` inside a generated file is relative to that file.
                    files.push((stem.to_owned(), root.join(entry.file_name())));
                }
            }
        }
        _ => println!(
            "cargo:warning=no shipped themes folder at {}; only the dogr theme and the presets will be offered",
            dir.display()
        ),
    }
    // Sorted by name (byte order) so the program can look a theme up by binary search.
    files.sort();
    let mut out =
        String::from("/// The shipped theme files: `(name, file text)`, sorted by name.\n");
    out.push_str("pub static SHIPPED: &[(&str, &str)] = &[\n");
    for (name, path) in &files {
        writeln!(
            out,
            "    ({name:?}, include_str!({:?})),",
            path.to_string_lossy()
        )
        .expect("write to a string");
    }
    out.push_str("];\n");
    let target = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("shipped.rs");
    std::fs::write(target, out).expect("write shipped.rs");
}
