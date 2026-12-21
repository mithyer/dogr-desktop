//! Build script: puts the shared texts table where `src/i18n.rs` can embed it, and the git commit the build is made from.
//!
//! The table in `resources/strings.csv` is a reviewed snapshot of the iOS app's shared table (twelve languages,
//! `table,key,en,de,...`). `DOGR_STRINGS_CSV` can name another file. When no file is found the build still works with
//! an empty table, so every text shows its key (and a warning says why).
//!
//! The commit is written as the environment variable `DOGR_GIT_COMMIT` (read by `src/about.rs`): the first six characters
//! of `HEAD`, with a `+` when the working tree has uncommitted changes, the same label the iOS app shows. No git, or
//! no commit, means no variable and the settings page shows only the version. `DOGR_GIT_COMMIT` in the environment of the
//! build wins (a build from a source archive can pass the label in).
//!
//! The `dogr-shell` library gets the same kind of label (`DOGR_SHELL_GIT_COMMIT`, read by `src/about.rs`) from its own
//! checkout in `dogr-shell/`: the library's version number in `Cargo.toml` is raised rarely, so the commit is what tells
//! two builds of the library apart. No checkout of its own (a source archive) means no variable, and the settings page
//! shows only the library's version; `DOGR_SHELL_GIT_COMMIT` in the environment of the build wins here too.
//!
//! Preview releases set `DOGR_PREVIEW_BUILD` to a positive integer (`1`, `2`, ...) so `src/about.rs` shows
//! `<version>-preview.<N>` in the settings header and `src/app_update.rs` knows the running build is a preview.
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

/// Finds the full 40-character lowercase hexadecimal commit of a clean checkout.
///
/// # Parameters
/// - `manifest`: the crate's folder.
///
/// # Returns
/// The full commit hash when the repository is clean; `None` when the tree is dirty or not a git checkout.
fn clean_full_commit(manifest: &std::path::Path) -> Option<String> {
    let dirty = git(manifest, &["--no-optional-locks", "status", "--porcelain"])
        .is_some_and(|s| !s.is_empty());
    if dirty {
        return None;
    }
    let full = git(manifest, &["rev-parse", "HEAD"])?;
    (full.len() == 40
        && full
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(full)
}

/// Finds the commit label of the `dogr-shell` library checkout that this build links: six characters of its `HEAD`, `+`
/// when its tree is not clean.
///
/// # Parameters
/// - `manifest`: the crate's folder; the library is two folders up, in `dogr-shell/`.
///
/// # Returns
/// The label, or `None` when the folder is missing or is not the root of a checkout of its own.
// TEST:about::tests[the_library_line_has_the_version_and_the_commit]
fn library_commit_label(manifest: &std::path::Path) -> Option<String> {
    let dir = manifest.join("../../dogr-shell").canonicalize().ok()?;
    // Without a repository of its own (a source archive of the desktop) git would walk up to the desktop's repository
    // and answer with the desktop's commit, which would be shown as the library's. So the folder must be the root of
    // its own checkout.
    let top = PathBuf::from(git(&dir, &["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .ok()?;
    if top != dir {
        return None;
    }
    commit_label(&dir)
}

/// Compile Windows resources: the Explorer/GPUI icon and the build identity used by the desktop packager.
///
/// `manifest` is the crate directory. This fails the build if the SDK cannot compile the icon.
// TEST:tools/test-windows-package.py[WindowsPackageTests]; .github/workflows/macos-publish.yml
#[cfg(windows)]
fn embed_windows_icon(manifest: &std::path::Path) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").expect("CARGO_CFG_TARGET_ARCH");
    let sdk =
        find_msvc_tools::find_windows_sdk(&arch).expect("find the Windows SDK for the target");
    let rc = sdk
        .path()
        .map(|path| path.join("rc.exe"))
        .find(|path| path.is_file())
        .expect("find rc.exe in the Windows SDK");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let icon = manifest.join("assets/windows/dogr.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    // Use relative filenames inside OUT_DIR so RC does not need escaped paths with spaces or non-ASCII letters.
    std::fs::copy(icon, out.join("dogr.ico")).expect("copy Dogr icon");
    // A stale executable must not acquire a new commit or version simply by being renamed or zipped.
    let commit = git(manifest, &["rev-parse", "HEAD"]).unwrap_or_default();
    let version = std::env::var("CARGO_PKG_VERSION").expect("package version");
    let major = std::env::var("CARGO_PKG_VERSION_MAJOR").expect("major version");
    let minor = std::env::var("CARGO_PKG_VERSION_MINOR").expect("minor version");
    let patch = std::env::var("CARGO_PKG_VERSION_PATCH").expect("patch version");
    let profile = std::env::var("PROFILE").expect("Cargo profile");
    let stamp = format!("DOGR-BUILD:{version}:{commit}:{profile}\0");
    std::fs::write(out.join("dogr-build.bin"), stamp).expect("write Windows package identity");
    // Embed VS_VERSION_INFO alongside icon and build stamp so Windows Explorer and SignPath file-metadata policies see matching ProductName and ProductVersion.
    let rc_script = format!(
        r#"1 ICON "dogr.ico"
2 RCDATA "dogr-build.bin"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Dogr"
            VALUE "FileDescription", "Dogr Desktop"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "Dogr.exe"
            VALUE "LegalCopyright", "Copyright (c) Dogr contributors (Apache-2.0)"
            VALUE "OriginalFilename", "Dogr.exe"
            VALUE "ProductName", "Dogr"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );
    std::fs::write(out.join("dogr.rc"), rc_script).expect("write Windows resource script");
    let status = Command::new(rc)
        .current_dir(&out)
        .args(["/nologo", "/fo", "dogr.res", "dogr.rc"])
        .status()
        .expect("run Windows resource compiler");
    assert!(
        status.success(),
        "could not compile the Dogr icon: {status}"
    );
    println!(
        "cargo:rustc-link-arg-bin=dogr-app={}",
        out.join("dogr.res").display()
    );
}

/// Validates an optional `DOGR_PREVIEW_BUILD` environment value.
///
/// # Parameters
/// - `raw`: the value of `DOGR_PREVIEW_BUILD` from the build environment.
///
/// # Returns
/// `None` when blank (a stable or local build), or the canonical positive integer string; panics on malformed values
/// so a preview release cannot silently ship without its preview label.
fn validate_preview_build(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let valid = !trimmed.starts_with('0')
        && trimmed.bytes().all(|b| b.is_ascii_digit())
        && trimmed.parse::<u32>().is_ok_and(|n| n >= 1);
    assert!(
        valid,
        "DOGR_PREVIEW_BUILD must be a positive integer (1, 2, ...), got {raw:?}"
    );
    Some(trimmed.to_owned())
}

/// Embed the selected text table and record the source commit for the app.
/// TEST:i18n::tests[switching_the_language_changes_the_texts]
fn main() {
    println!("cargo:rerun-if-env-changed=DOGR_GIT_COMMIT");
    println!("cargo:rerun-if-env-changed=DOGR_GIT_COMMIT_FULL");
    println!("cargo:rerun-if-env-changed=DOGR_PREVIEW_BUILD");
    println!("cargo:rerun-if-env-changed=DOGR_SHELL_GIT_COMMIT");
    println!("cargo:rerun-if-env-changed=DOGR_STRINGS_CSV");
    if let Ok(raw) = std::env::var("DOGR_PREVIEW_BUILD")
        && let Some(build) = validate_preview_build(&raw)
    {
        println!("cargo:rustc-env=DOGR_PREVIEW_BUILD={build}");
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    // Only a native Windows build needs an executable icon; other platforms bundle their icons separately.
    #[cfg(windows)]
    embed_windows_icon(&manifest);
    // Embed the release identity stamp in Linux executables so the packager can verify the exact version and commit
    // without executing the binary (matching Windows build-info verification).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        let commit = std::env::var("DOGR_BUILD_COMMIT")
            .ok()
            .filter(|c| !c.is_empty())
            .or_else(|| git(&manifest, &["rev-parse", "HEAD"]))
            .unwrap_or_default();
        let version = std::env::var("CARGO_PKG_VERSION").expect("package version");
        let profile = std::env::var("PROFILE").expect("Cargo profile");
        println!("cargo:rustc-env=DOGR_BUILD_STAMP=DOGR-BUILD:{version}:{commit}:{profile}");
    }
    println!("cargo:rerun-if-env-changed=DOGR_BUILD_COMMIT");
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
        "../../resources",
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
    // Emit the full 40-character commit for clean builds so preview update checks can tell two builds of the same
    // base version apart without false matches against dirty working trees.
    let full_commit = std::env::var("DOGR_GIT_COMMIT_FULL")
        .ok()
        .or_else(|| std::env::var("DOGR_BUILD_COMMIT").ok())
        .filter(|c| {
            c.len() == 40
                && c.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .or_else(|| clean_full_commit(&manifest));
    if let Some(full) = full_commit {
        println!("cargo:rustc-env=DOGR_GIT_COMMIT_FULL={full}");
    }
    // The library's label changes with its own commits (its reflog grows) and with edits of the code this build links
    // (the `+`); only files that exist are watched, because Cargo treats a missing one as changed on every build.
    let shell_dir = manifest.join("../../dogr-shell");
    if let Some(log) = git(&shell_dir, &["rev-parse", "--git-path", "logs/HEAD"]) {
        let log = shell_dir.join(log);
        if log.exists() {
            println!("cargo:rerun-if-changed={}", log.display());
        }
    }
    for tracked in ["src", "Cargo.toml"] {
        println!(
            "cargo:rerun-if-changed={}",
            shell_dir.join(tracked).display()
        );
    }
    let shell_commit = std::env::var("DOGR_SHELL_GIT_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .or_else(|| library_commit_label(&manifest));
    if let Some(shell_commit) = shell_commit {
        println!("cargo:rustc-env=DOGR_SHELL_GIT_COMMIT={shell_commit}");
    }
    let source = std::env::var_os("DOGR_STRINGS_CSV")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../../resources/strings.csv"));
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
