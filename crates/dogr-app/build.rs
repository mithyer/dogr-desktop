//! Build script: puts the shared texts table where `src/i18n.rs` can embed it.
//!
//! The table is ONE csv file of the whole project, `app-ios/Herdogr/l10n/strings.csv` in the herdogr-v2 repository this
//! one is a submodule of (twelve languages, `table,key,en,de,...`). It is read at build time and never committed here
//! (AGENTS.md: generated and shared inputs are read from the parent repository). `DOGR_STRINGS_CSV` names another file.
//! When no file is found the build still works with an empty table, so every text shows its key (and a warning says why).
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=DOGR_STRINGS_CSV");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = std::env::var_os("DOGR_STRINGS_CSV")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../../app-ios/Herdogr/l10n/strings.csv"));
    println!("cargo:rerun-if-changed={}", source.display());
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("strings.csv");
    match std::fs::read_to_string(&source) {
        Ok(text) => std::fs::write(&out, text).expect("write strings.csv"),
        Err(why) => {
            println!(
                "cargo:warning=no texts table at {} ({why}); texts will show their keys",
                source.display()
            );
            std::fs::write(&out, "").expect("write empty strings.csv");
        }
    }
}
