//! Build script: puts the shared texts table where `src/i18n.rs` can embed it, and the git commit the build is made from.
//!
//! The table is ONE csv file of the whole project, `app-ios/Herdogr/l10n/strings.csv` in the herdogr-v2 repository this
//! one is a submodule of (twelve languages, `table,key,en,de,...`). It is read at build time and never committed here
//! (AGENTS.md: generated and shared inputs are read from the parent repository). `DOGR_STRINGS_CSV` names another file.
//! When no file is found the build still works with an empty table, so every text shows its key (and a warning says why).
//!
//! The commit is written as the environment variable `DOGR_GIT_COMMIT` (read by `src/about.rs`): the first six characters
//! of `HEAD`, with a `+` when the working tree has uncommitted changes, the same label the iOS app shows. No git, or
//! no commit, means no variable and the settings page shows only the version. `DOGR_GIT_COMMIT` in the environment of the
//! build wins (a build from a source archive can pass the label in).
use std::path::PathBuf;
use std::process::Command;

/// Runs git in `dir` and returns its trimmed output, or `None` when git is missing or the command fails.
///
/// # Parameters
/// - `dir`: the folder to run in (the crate's folder, inside the repository).
/// - `args`: the arguments of the git command.
fn git(dir: &std::path::Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Finds the commit label of the checkout the crate is in: six characters of `HEAD`, `+` when the tree is not clean.
///
/// # Parameters
/// - `manifest`: the crate's folder.
///
/// # Returns
/// The label, or `None` when this is not a git checkout.
fn commit_label(manifest: &std::path::Path) -> Option<String> {
    let commit = git(manifest, &["rev-parse", "--short=6", "HEAD"])?;
    // `--no-optional-locks` keeps `git status` from rewriting the index, which would make every build look changed.
    let dirty = git(manifest, &["--no-optional-locks", "status", "--porcelain"])
        .is_some_and(|s| !s.is_empty());
    Some(if dirty { format!("{commit}+") } else { commit })
}

fn main() {
    println!("cargo:rerun-if-env-changed=DOGR_GIT_COMMIT");
    println!("cargo:rerun-if-env-changed=DOGR_STRINGS_CSV");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    // The label changes when a commit is made (the reflog grows) and when a file of the project changes (the `+`).
    if let Some(log) = git(&manifest, &["rev-parse", "--git-path", "logs/HEAD"]) {
        let log = PathBuf::from(log);
        let log = if log.is_absolute() {
            log
        } else {
            manifest.join(log)
        };
        println!("cargo:rerun-if-changed={}", log.display());
    }
    for tracked in [
        "../../crates",
        "../../Cargo.toml",
        "../../Cargo.lock",
        "../../docs",
    ] {
        println!(
            "cargo:rerun-if-changed={}",
            manifest.join(tracked).display()
        );
    }
    let commit = std::env::var("DOGR_GIT_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| commit_label(&manifest));
    if let Some(commit) = commit {
        println!("cargo:rustc-env=DOGR_GIT_COMMIT={commit}");
    }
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
