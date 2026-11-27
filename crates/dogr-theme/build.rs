//! Build script: embeds the shipped theme files so Dogr offers the same themes as the iOS app.
//!
//! The files are the iOS app's `Resources/Themes` folder in the herdogr-v2 repository this one is a submodule of (the
//! hand-made themes and 858 Ghostty themes made by `tools/ghostty-themes.py` there). They are read at build time and
//! never committed here (AGENTS.md: shared inputs come from the parent repository). `DOGR_THEMES_DIR` names another
//! folder. When no folder is found the build still works, and only the `dogr` theme and the four presets remain.
//!
//! It writes `shipped.rs` into `OUT_DIR`: a sorted table of `(name, file text)`, each text embedded with `include_str!`.
use std::fmt::Write as _;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=DOGR_THEMES_DIR");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = std::env::var_os("DOGR_THEMES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            manifest.join("../../../app-ios/CollieKit/Sources/CollieKit/Resources/Themes")
        });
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
