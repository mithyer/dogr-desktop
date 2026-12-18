//! Installing only the `rex` command-line program, for the "add a machine" page (macOS).
//!
//! Rex's own macOS download is an app in a disk image, but Rex also publishes the bare command-line program: its
//! release list (`https://blob.superlogical.com/api/releases/rex/stable`) names one small zip per system, with the
//! size and the SHA-256 of each file. The zip holds one file, `rex`, which runs on its own and starts a server when it
//! is asked to (checked 2026-12-11 with Rex 1.0.1 on Apple Silicon). Rex documents only the app for macOS, so this
//! download is a public release file that the documentation does not promise; see `docs/design.md`.
//!
//! The steps, each one refusing to go on when it is not sure: read the list, choose the zip for this system, download
//! it with the system `curl`, compare size and SHA-256, check that the zip holds exactly one file named `rex`, unpack
//! it next to the target, run `rex version` once, and put the program into `~/.local/bin/rex` without ever replacing a
//! file that is already there. `~/.local/bin` is where the library looks for `rex` too ([`crate::rex_probe`]).
//!
//! [`update`] is the same download for a program that is there already: it replaces `~/.local/bin/rex` when that is a
//! plain file (never a link, which is how a program inside Rex's own app or a package manager's copy shows up), by
//! renaming the checked program over it, so a running server keeps its old file until it is restarted.
//!
//! The checksum comes from the same server as the zip, so it guards against a cut or damaged download, not against a
//! hostile server; the trust is the same as for downloading Rex's own disk image.
// TEST:rex_install::tests (this file)
use std::path::{Path, PathBuf};

/// Whether this system can install the program this way: only macOS, where Rex has no command-line package.
pub const SUPPORTED: bool = cfg!(target_os = "macos");

/// Where the list of Rex's newest stable release is.
const FEED_URL: &str = "https://blob.superlogical.com/api/releases/rex/stable";

/// Every file named by the list must be at this address, or it is refused.
const DOWNLOAD_PREFIX: &str = "https://blob.superlogical.com/";

/// The list of releases is a few kilobytes; a bigger answer is not it.
#[cfg(unix)]
const FEED_LIMIT: &str = "1048576";

/// curl's time limit for reading the list, in seconds.
#[cfg(unix)]
const FEED_SECONDS: &str = "30";

/// The largest zip that is accepted (the real ones are 17 to 37 MB).
const MAX_ZIP_BYTES: u64 = 120 * 1024 * 1024;

/// How long `rex version` may run before it counts as a program that does not work.
#[cfg(unix)]
const VERSION_SECONDS: u64 = 10;

/// Why the program was not installed. The page turns each into its own sentence ([`Problem::key`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The list or the zip could not be fetched, or the list has no zip for this system.
    Download,
    /// The zip is not the size or the checksum the list promised: cut off or damaged.
    Damaged,
    /// The zip does not hold exactly one file named `rex`, or could not be opened.
    Unpack,
    /// The unpacked program does not run here.
    Unrunnable,
    /// `~/.local/bin` cannot be made or written to.
    Folder,
    /// A file named `rex` is already in `~/.local/bin`; an install never replaces it.
    Exists,
    /// The `rex` in `~/.local/bin` is not a plain file (a link into Rex's own app, or a package manager's), so it is not
    /// Dogr's to replace: an update leaves it alone.
    Linked,
}

impl Problem {
    /// The text key of the sentence that says this to a person.
    ///
    /// # Returns
    /// A key of `resources/strings.csv`.
    // TEST:rex_install::tests[every_problem_has_a_sentence]
    pub fn key(self) -> &'static str {
        match self {
            Problem::Download => "desktop.add.rex.install.error.download",
            Problem::Damaged => "desktop.add.rex.install.error.damaged",
            Problem::Unpack => "desktop.add.rex.install.error.unpack",
            Problem::Unrunnable => "desktop.add.rex.install.error.unrunnable",
            Problem::Folder => "desktop.add.rex.install.error.folder",
            Problem::Exists => "desktop.add.rex.install.error.exists",
            Problem::Linked => "desktop.add.rex.install.error.linked",
        }
    }
}

/// Where the program comes from. A test points it at local files; the real one is [`Source::official`].
#[derive(Clone, Debug)]
pub struct Source {
    /// The address of the list of releases.
    pub feed_url: String,
    /// The start every file address in the list must have.
    pub download_prefix: String,
    /// The list's name for the system: `darwin` on a Mac.
    pub os: String,
    /// The list's name for the processor: `arm64` or `amd64`, a universal build is the fallback.
    pub arch: String,
    /// Refuse every protocol but `https`, also after a redirect (the real source always does).
    pub https_only: bool,
}

impl Source {
    /// Rex's own release list, for the system this program runs on.
    ///
    /// # Returns
    /// The source, or `None` for a system whose processor has no name in the list.
    // TEST:rex_install::tests[the_processor_has_the_names_of_the_list]
    pub fn official() -> Option<Source> {
        Some(Source {
            feed_url: FEED_URL.to_owned(),
            download_prefix: DOWNLOAD_PREFIX.to_owned(),
            os: "darwin".to_owned(),
            arch: list_arch(std::env::consts::ARCH)?.to_owned(),
            https_only: true,
        })
    }
}

/// The list's name for a processor.
///
/// # Parameters
/// - `rust_arch`: the processor as Rust names it (`std::env::consts::ARCH`).
///
/// # Returns
/// `arm64` or `amd64`; `None` for any other processor.
// TEST:rex_install::tests[the_processor_has_the_names_of_the_list]
fn list_arch(rust_arch: &str) -> Option<&'static str> {
    match rust_arch {
        "aarch64" => Some("arm64"),
        "x86_64" => Some("amd64"),
        _ => None,
    }
}

/// One zip of the list that the program may be taken from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    /// The address to download from.
    pub url: String,
    /// The exact size of the zip in bytes.
    pub size: u64,
    /// The SHA-256 of the zip, in lower case hex.
    pub sha256: String,
}

/// Chooses the zip for this system out of the list of releases.
///
/// # Parameters
/// - `feed`: the list, as the text the server sent.
/// - `source`: where the program comes from (its system, processor and the start of an allowed address).
///
/// # Returns
/// The zip of exactly this processor, else the universal one.
///
/// # Errors
/// [`Problem::Download`] when the text is not a list, or no zip of this system fits, or the one that fits has an
/// address outside the allowed one, a size that is zero or above [`MAX_ZIP_BYTES`], or a checksum that is not 64 hex
/// digits.
// TEST:rex_install::tests[the_exact_processor_wins_over_the_universal_build, the_universal_build_is_the_fallback, a_foreign_address_is_refused, a_broken_entry_is_refused, no_zip_for_this_system_is_a_problem]
pub fn pick_artifact(feed: &str, source: &Source) -> Result<Artifact, Problem> {
    let value: serde_json::Value = serde_json::from_str(feed).map_err(|_| Problem::Download)?;
    let list = value
        .get("artifacts")
        .and_then(serde_json::Value::as_array)
        .ok_or(Problem::Download)?;
    // A zip of this system, by processor name; the universal build only when the exact one is missing.
    let find = |arch: &str| {
        list.iter().find(|entry| {
            let text = |key: &str| entry.get(key).and_then(serde_json::Value::as_str);
            text("os") == Some(source.os.as_str())
                && text("arch") == Some(arch)
                && text("filename").is_some_and(|name| name.ends_with(".zip"))
        })
    };
    let entry = find(&source.arch)
        .or_else(|| find("universal"))
        .ok_or(Problem::Download)?;
    let url = entry
        .get("downloadUrl")
        .and_then(serde_json::Value::as_str)
        .filter(|url| url.starts_with(&source.download_prefix))
        .ok_or(Problem::Download)?;
    let size = entry
        .get("size")
        .and_then(serde_json::Value::as_u64)
        .filter(|size| (1..=MAX_ZIP_BYTES).contains(size))
        .ok_or(Problem::Download)?;
    let sha256 = entry
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .filter(|sum| sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(Problem::Download)?;
    Ok(Artifact {
        url: url.to_owned(),
        size,
        sha256: sha256.to_ascii_lowercase(),
    })
}

/// Whether the listing of a zip (`unzip -Z1`, one name per line) holds exactly one file, named `rex`.
///
/// A zip with any other name or a second entry is refused, so a name such as `../x` can never be unpacked.
///
/// # Parameters
/// - `listing`: the names, one per line.
///
/// # Returns
/// `true` for exactly `rex`.
// TEST:rex_install::tests[only_one_file_named_rex_is_accepted]
pub fn only_the_program(listing: &str) -> bool {
    let mut names = listing.lines().filter(|line| !line.trim().is_empty());
    names.next() == Some("rex") && names.next().is_none()
}

/// Reads the list of releases with the system `curl`.
///
/// # Parameters
/// - `source`: where the list is.
///
/// # Returns
/// The text of the list.
///
/// # Errors
/// [`Problem::Download`] when curl cannot run, fails, or the answer is not text.
#[cfg(unix)]
fn fetch_feed(source: &Source) -> Result<String, Problem> {
    let mut command = dogr_platform::spawn::curl();
    command.args([
        "-fsSL",
        "--max-time",
        FEED_SECONDS,
        "--max-filesize",
        FEED_LIMIT,
        "-A",
        &format!("Dogr/{}", crate::about::VERSION),
    ]);
    if source.https_only {
        command.args(["--proto", "=https", "--proto-redir", "=https"]);
    }
    let out = command
        .args(["--", &source.feed_url])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| Problem::Download)?;
    if !out.status.success() {
        return Err(Problem::Download);
    }
    String::from_utf8(out.stdout).map_err(|_| Problem::Download)
}

/// Runs `rex version` once and says whether the program works.
///
/// # Parameters
/// - `program`: the unpacked program.
///
/// # Returns
/// `true` when it ended with status 0 within [`VERSION_SECONDS`] and its first word is `rex`.
#[cfg(unix)]
fn runs(program: &Path) -> bool {
    answer_of(program).is_some()
}

/// The version number of a Rex program, asked of the program itself. Runs it, so it blocks: call it off the window's
/// thread.
///
/// # Parameters
/// - `program`: a `rex` program (the one that is installed, or one that was just unpacked).
///
/// # Returns
/// The second word of what `rex version` says (`1.0.1` for `rex 1.0.1`; empty when it says no more than `rex`), or `None`
/// when the program does not run, takes longer than [`VERSION_SECONDS`] or is not Rex.
// TEST:rex_install::tests[the_version_of_a_program_is_the_second_word_of_its_answer]
#[cfg(unix)]
pub fn version_of(program: &Path) -> Option<String> {
    answer_of(program).map(|line| second_word(&line))
}

/// Not asked on this system (there is no Rex install here, see [`SUPPORTED`]).
///
/// # Parameters
/// - `_program`: unused.
///
/// # Returns
/// Always `None`.
#[cfg(not(unix))]
pub fn version_of(_program: &Path) -> Option<String> {
    None
}

/// The second word of a line: the version in `rex 1.0.1`.
///
/// # Parameters
/// - `line`: what the program said.
///
/// # Returns
/// The word, or an empty text when there is none.
// TEST:rex_install::tests[the_version_of_a_program_is_the_second_word_of_its_answer]
#[cfg(unix)]
fn second_word(line: &str) -> String {
    line.split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned()
}

/// Runs `rex version` once and gives what it printed.
///
/// # Parameters
/// - `program`: the program.
///
/// # Returns
/// The printed text when the program ended with status 0 within [`VERSION_SECONDS`] and its first word is `rex`, else
/// `None`.
#[cfg(unix)]
fn answer_of(program: &Path) -> Option<String> {
    use std::io::Read;
    let Ok(mut child) = dogr_platform::spawn::command(program)
        .arg("version")
        // Whatever this does, it must never start a server.
        .env("REX_AUTOSTART", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return None;
    };
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed().as_secs() < VERSION_SECONDS => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut first = String::new();
    if let Some(mut out) = child.stdout.take() {
        let mut buffer = [0u8; 256];
        if let Ok(n) = out.read(&mut buffer) {
            first = String::from_utf8_lossy(&buffer[..n]).into_owned();
        }
    }
    (status.success() && first.split_whitespace().next() == Some("rex")).then_some(first)
}

/// Removes a folder when dropped, so every way out of the install leaves no half-unpacked files behind.
#[cfg(unix)]
struct Staging(PathBuf);

#[cfg(unix)]
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Downloads the program named by the list, checks it and leaves it in a staging folder inside `bin`. Runs `curl`,
/// `unzip` and the new program, so it blocks: call it off the window's thread.
///
/// # Parameters
/// - `bin`: the folder the program is going to (`~/.local/bin`); made when it is missing. The staging folder lies inside
///   it, so the last step (a link or a rename) stays on one volume.
/// - `source`: where the program comes from.
///
/// # Returns
/// The staging folder (it is removed when dropped, so keep it until the program is placed) and the checked program in it.
///
/// # Errors
/// A [`Problem`]; nothing is left behind.
#[cfg(unix)]
fn stage(bin: &Path, source: &Source) -> Result<(Staging, PathBuf), Problem> {
    use std::os::unix::fs::PermissionsExt;
    let artifact = pick_artifact(&fetch_feed(source)?, source)?;
    std::fs::create_dir_all(bin).map_err(|_| Problem::Folder)?;
    let staging = bin.join(format!(".dogr-rex-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging).map_err(|_| Problem::Folder)?;
    let staging = Staging(staging);

    let zip = staging.0.join("rex.zip");
    crate::app_install::download(&artifact.url, &zip, artifact.size, source.https_only)
        .map_err(|_| Problem::Download)?;
    let whole = std::fs::metadata(&zip).is_ok_and(|m| m.len() == artifact.size)
        && crate::sha256::file_hex(&zip).is_ok_and(|sum| sum == artifact.sha256);
    if !whole {
        return Err(Problem::Damaged);
    }

    // Only a zip that holds exactly `rex` is opened at all.
    let listing = dogr_platform::spawn::command("unzip")
        .arg("-Z1")
        .arg(&zip)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| Problem::Unpack)?;
    if !listing.status.success() || !only_the_program(&String::from_utf8_lossy(&listing.stdout)) {
        return Err(Problem::Unpack);
    }
    let unpacked = dogr_platform::spawn::command("unzip")
        .args(["-q", "-o"])
        .arg(&zip)
        .arg("rex")
        .arg("-d")
        .arg(&staging.0)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|_| Problem::Unpack)?;
    let program = staging.0.join("rex");
    if !unpacked.success() || !program.is_file() {
        return Err(Problem::Unpack);
    }
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
        .map_err(|_| Problem::Folder)?;
    if !runs(&program) {
        return Err(Problem::Unrunnable);
    }
    Ok((staging, program))
}

/// Installs the `rex` program into `<home>/.local/bin/rex`. Runs `curl`, `unzip` and the new program, so it blocks:
/// call it off the window's thread.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `source`: where the program comes from ([`Source::official`] in the app).
///
/// # Returns
/// The path of the installed program.
///
/// # Errors
/// A [`Problem`]; in every case nothing is left installed (a file already named `rex` is never touched).
// TEST:rex_install::tests[a_program_is_installed_into_local_bin, a_damaged_zip_installs_nothing, an_existing_rex_is_never_replaced, a_zip_with_other_files_is_refused, a_program_that_does_not_run_is_not_installed, an_unreachable_list_is_a_download_problem]
#[cfg(unix)]
pub fn install(home: &Path, source: &Source) -> Result<PathBuf, Problem> {
    let bin = home.join(".local/bin");
    let target = bin.join("rex");
    // A program that is there already is the person's: never replaced, and nothing is downloaded for it.
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err(Problem::Exists);
    }
    let (_staging, program) = stage(&bin, source)?;
    // A hard link never replaces: it fails when a file appeared at the target since the first look.
    match std::fs::hard_link(&program, &target) {
        Ok(()) => Ok(target),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(Problem::Exists),
        Err(_) => Err(Problem::Folder),
    }
}

/// Whether the program in `<home>/.local/bin` is one this module may replace: a plain file, not a link (a link points
/// into Rex's own app or a package manager's folder, and what it points to is that program's own to update).
///
/// # Parameters
/// - `program`: the path to look at.
///
/// # Returns
/// `true` for a plain file.
// TEST:rex_install::tests::unix[a_plain_file_is_updated_and_a_link_is_not]
pub fn is_replaceable(program: &Path) -> bool {
    std::fs::symlink_metadata(program).is_ok_and(|meta| meta.file_type().is_file())
}

/// Replaces the `rex` in `<home>/.local/bin` with the newest stable release of Rex. Runs `curl`, `unzip` and the programs,
/// so it blocks: call it off the window's thread.
///
/// The checked program is renamed over the old one, so the old file is never half written, and a Rex server that runs from
/// the old file keeps running it until it is restarted (nothing is stopped here). When the list's newest release is not
/// newer than the program that is there, nothing is replaced.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `source`: where the program comes from ([`Source::official`] in the app).
///
/// # Returns
/// The path of the program (replaced or, when the list had nothing newer, left as it was).
///
/// # Errors
/// A [`Problem`]; [`Problem::Linked`] when the program there is not a plain file. In every case the old program is still
/// in place and runs.
// TEST:rex_install::tests::unix[a_plain_file_is_updated_and_a_link_is_not, an_update_that_is_not_newer_changes_nothing, a_damaged_update_keeps_the_old_program]
#[cfg(unix)]
pub fn update(home: &Path, source: &Source) -> Result<PathBuf, Problem> {
    use dogr_shell::tested::{Relation, relation};
    let bin = home.join(".local/bin");
    let target = bin.join("rex");
    if !is_replaceable(&target) {
        return Err(Problem::Linked);
    }
    let (_staging, program) = stage(&bin, source)?;
    // A list that has nothing newer (or a version that cannot be compared with the old one's) leaves the program alone,
    // unless the old one does not run any more: then the checked one is the better file.
    if let (Some(old), Some(new)) = (version_of(&target), version_of(&program))
        && relation(&new, &old) != Relation::Newer
        && !old.is_empty()
        && !new.is_empty()
    {
        return Ok(target);
    }
    // Looked at again right before the swap: a link that appeared meanwhile is not replaced.
    if !is_replaceable(&target) {
        return Err(Problem::Linked);
    }
    std::fs::rename(&program, &target).map_err(|_| Problem::Folder)?;
    Ok(target)
}

/// This system has no update (see [`SUPPORTED`]); the page never calls this.
///
/// # Returns
/// Always [`Problem::Download`].
#[cfg(not(unix))]
pub fn update(_home: &Path, _source: &Source) -> Result<PathBuf, Problem> {
    Err(Problem::Download)
}

/// This system has no install (see [`SUPPORTED`]); the page never calls this.
///
/// # Returns
/// Always [`Problem::Download`].
#[cfg(not(unix))]
pub fn install(_home: &Path, _source: &Source) -> Result<PathBuf, Problem> {
    Err(Problem::Download)
}

#[cfg(test)]
mod tests {
    use super::{Problem, Source, list_arch, only_the_program, pick_artifact};

    /// A list cut down from the real one of Rex 1.0.1 (2026-12-11): three Mac zips, a Linux one and a Windows installer.
    const FEED: &str = r#"{"schemaVersion":1,"product":"rex","channel":"stable","version":"1.0.1","artifacts":[
        {"os":"darwin","arch":"amd64","filename":"rex-darwin-amd64.zip","contentType":"application/zip","size":19073109,"sha256":"e498e372388ac7008e465d16c1301290e291727241ed66f32d87daeeda574258","downloadUrl":"https://blob.superlogical.com/download/rex/stable/abc/rex-darwin-amd64.zip"},
        {"os":"darwin","arch":"arm64","filename":"rex-darwin-arm64.zip","contentType":"application/zip","size":17645507,"sha256":"66ffcdd147bd639cdf863b9cce2a3241091cba13080577c12000475673bb5d9f","downloadUrl":"https://blob.superlogical.com/download/rex/stable/abc/rex-darwin-arm64.zip"},
        {"os":"darwin","arch":"universal","filename":"rex-darwin-universal.zip","contentType":"application/zip","size":36721045,"sha256":"d3090ad45a8a93fd391f29929eb24207152459749057a690aa291b6e0d1ca87d","downloadUrl":"https://blob.superlogical.com/download/rex/stable/abc/rex-darwin-universal.zip"},
        {"os":"linux","arch":"amd64","filename":"rex-linux-amd64.tar.gz","size":1,"sha256":"00","downloadUrl":"https://blob.superlogical.com/x"},
        {"os":"windows","arch":"amd64","filename":"rex-windows-amd64.msi","size":1,"sha256":"00","downloadUrl":"https://blob.superlogical.com/y"}]}"#;

    /// The real source for a Mac with the given processor name of the list.
    fn mac(arch: &str) -> Source {
        Source {
            feed_url: String::new(),
            download_prefix: "https://blob.superlogical.com/".to_owned(),
            os: "darwin".to_owned(),
            arch: arch.to_owned(),
            https_only: true,
        }
    }

    #[test]
    fn the_processor_has_the_names_of_the_list() {
        assert_eq!(list_arch("aarch64"), Some("arm64"));
        assert_eq!(list_arch("x86_64"), Some("amd64"));
        assert_eq!(list_arch("riscv64"), None);
    }

    #[test]
    fn the_exact_processor_wins_over_the_universal_build() {
        let arm = pick_artifact(FEED, &mac("arm64")).unwrap();
        assert!(arm.url.ends_with("rex-darwin-arm64.zip"));
        assert_eq!(arm.size, 17_645_507);
        assert_eq!(
            arm.sha256,
            "66ffcdd147bd639cdf863b9cce2a3241091cba13080577c12000475673bb5d9f"
        );
        let intel = pick_artifact(FEED, &mac("amd64")).unwrap();
        assert!(intel.url.ends_with("rex-darwin-amd64.zip"));
    }

    #[test]
    fn the_universal_build_is_the_fallback() {
        // A processor with no zip of its own takes the universal one.
        let any = pick_artifact(FEED, &mac("riscv64")).unwrap();
        assert!(any.url.ends_with("rex-darwin-universal.zip"));
    }

    #[test]
    fn no_zip_for_this_system_is_a_problem() {
        let mut freebsd = mac("arm64");
        freebsd.os = "freebsd".to_owned();
        assert_eq!(pick_artifact(FEED, &freebsd), Err(Problem::Download));
        // A system whose only entry is not a zip (the Windows installer) is not chosen either.
        let mut windows = mac("amd64");
        windows.os = "windows".to_owned();
        assert_eq!(pick_artifact(FEED, &windows), Err(Problem::Download));
        assert_eq!(
            pick_artifact("not json", &mac("arm64")),
            Err(Problem::Download)
        );
        assert_eq!(pick_artifact("{}", &mac("arm64")), Err(Problem::Download));
    }

    #[test]
    fn a_foreign_address_is_refused() {
        // The entry is fine, but its address is not at the allowed host.
        let foreign = FEED.replace(
            "https://blob.superlogical.com/download",
            "https://example.org/download",
        );
        assert_eq!(
            pick_artifact(&foreign, &mac("arm64")),
            Err(Problem::Download)
        );
        // A host that only starts like the allowed one is not the allowed one.
        let lookalike = FEED.replace(
            "https://blob.superlogical.com/download",
            "https://blob.superlogical.com.evil.test/download",
        );
        assert_eq!(
            pick_artifact(&lookalike, &mac("arm64")),
            Err(Problem::Download)
        );
    }

    #[test]
    fn a_broken_entry_is_refused() {
        let arm_sum = "66ffcdd147bd639cdf863b9cce2a3241091cba13080577c12000475673bb5d9f";
        for broken in [
            // A checksum that is too short, or not hex.
            FEED.replace(arm_sum, "66ff"),
            FEED.replace(arm_sum, &"g".repeat(64)),
            // A size of zero, or larger than any real zip.
            FEED.replace("\"size\":17645507", "\"size\":0"),
            FEED.replace("\"size\":17645507", "\"size\":999999999999"),
        ] {
            assert_eq!(
                pick_artifact(&broken, &mac("arm64")),
                Err(Problem::Download)
            );
        }
    }

    #[test]
    fn only_one_file_named_rex_is_accepted() {
        assert!(only_the_program("rex\n"));
        assert!(only_the_program("rex"));
        assert!(!only_the_program(""));
        assert!(!only_the_program("rex\nother\n"));
        assert!(!only_the_program("../rex\n"));
        assert!(!only_the_program("dir/rex\n"));
        assert!(!only_the_program("rex/\n"));
    }

    #[test]
    fn every_problem_has_a_sentence() {
        let csv = include_str!("../../../resources/strings.csv");
        for problem in [
            Problem::Download,
            Problem::Damaged,
            Problem::Unpack,
            Problem::Unrunnable,
            Problem::Folder,
            Problem::Exists,
            Problem::Linked,
        ] {
            let key = problem.key();
            assert!(csv.contains(&format!("Localizable,{key},")), "{key}");
        }
    }

    #[cfg(unix)]
    mod unix {
        use super::super::{Problem, Source, install, update};
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};
        use std::process::Command;

        /// A scratch folder that is removed when dropped.
        struct Scratch(PathBuf);

        impl Scratch {
            /// Makes a new folder named after the test.
            fn new(name: &str) -> Scratch {
                let path = std::env::temp_dir()
                    .join(format!("dogr-rex-install-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&path);
                std::fs::create_dir_all(&path).unwrap();
                Scratch(path)
            }
        }

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// Whether the programs the install runs are here (a Mac has them all).
        fn tools_available() -> bool {
            ["curl", "unzip", "zip"].iter().all(|tool| {
                Command::new(tool)
                    .arg("-h")
                    .output()
                    .is_ok_and(|out| !out.stdout.is_empty() || !out.stderr.is_empty())
            })
        }

        /// Makes a zip of the named files (each with this text as content) and returns its path.
        fn make_zip(scratch: &Scratch, files: &[(&str, &str)]) -> PathBuf {
            let dir = scratch.0.join("zipdir");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            for (name, body) in files {
                let path = dir.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, body).unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            let zip = scratch.0.join("rex.zip");
            let names: Vec<&str> = files.iter().map(|(name, _)| *name).collect();
            let made = Command::new("zip")
                .current_dir(&dir)
                .args(["-q", "-r"])
                .arg(&zip)
                .args(&names)
                .status()
                .unwrap();
            assert!(made.success());
            zip
        }

        /// Writes a list that names `zip` with the given checksum, and returns a source that reads it from disk.
        fn source_for(scratch: &Scratch, zip: &Path, sha256: &str) -> Source {
            let feed = scratch.0.join("feed.json");
            let size = std::fs::metadata(zip).unwrap().len();
            std::fs::write(
                &feed,
                format!(
                    r#"{{"artifacts":[{{"os":"darwin","arch":"arm64","filename":"rex.zip","size":{size},"sha256":"{sha256}","downloadUrl":"file://{}"}}]}}"#,
                    zip.display()
                ),
            )
            .unwrap();
            Source {
                feed_url: format!("file://{}", feed.display()),
                download_prefix: "file://".to_owned(),
                os: "darwin".to_owned(),
                arch: "arm64".to_owned(),
                https_only: false,
            }
        }

        /// A stand-in program that answers `version` like the real one.
        const WORKING: &str =
            "#!/bin/sh\n[ \"$1\" = version ] && echo 'rex 1.0.1' && exit 0\nexit 9\n";

        /// A stand-in program that answers `version` with the given number.
        fn program_saying(version: &str) -> String {
            format!("#!/bin/sh\n[ \"$1\" = version ] && echo 'rex {version}' && exit 0\nexit 9\n")
        }

        /// Puts a program of the given number at `<home>/.local/bin/rex` and returns its path.
        fn put_old_program(home: &Path, version: &str) -> PathBuf {
            let bin = home.join(".local/bin");
            std::fs::create_dir_all(&bin).unwrap();
            let target = bin.join("rex");
            std::fs::write(&target, program_saying(version)).unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
            target
        }

        /// What is in `<home>/.local/bin` (names only), sorted.
        fn bin_names(home: &Path) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(home.join(".local/bin"))
                .map(|dir| {
                    dir.flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }

        /// The version is the second word of what `rex version` says; a program that is not Rex has none.
        #[test]
        fn the_version_of_a_program_is_the_second_word_of_its_answer() {
            use super::super::{second_word, version_of};
            assert_eq!(second_word("rex 1.0.1\n"), "1.0.1");
            assert_eq!(second_word("rex"), "");
            let scratch = Scratch::new("version");
            let rex = scratch.0.join("rex");
            std::fs::write(&rex, WORKING).unwrap();
            std::fs::set_permissions(&rex, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(version_of(&rex).as_deref(), Some("1.0.1"));
            // Another program that answers is not Rex.
            let other = scratch.0.join("other");
            std::fs::write(&other, "#!/bin/sh\necho 'hc 0.1.23'\n").unwrap();
            std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(version_of(&other), None);
        }

        #[test]
        fn a_program_is_installed_into_local_bin() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("ok");
            let zip = make_zip(&scratch, &[("rex", WORKING)]);
            let sum = crate::sha256::file_hex(&zip).unwrap();
            let home = scratch.0.join("home");
            let installed = install(&home, &source_for(&scratch, &zip, &sum)).unwrap();
            assert_eq!(installed, home.join(".local/bin/rex"));
            // It can run, and the staging folder and the zip are gone.
            assert!(std::fs::metadata(&installed).unwrap().permissions().mode() & 0o111 != 0);
            assert_eq!(bin_names(&home), vec!["rex".to_owned()]);
            let out = Command::new(&installed).arg("version").output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "rex 1.0.1");
        }

        #[test]
        fn a_damaged_zip_installs_nothing() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("damaged");
            let zip = make_zip(&scratch, &[("rex", WORKING)]);
            let home = scratch.0.join("home");
            let wrong = "0".repeat(64);
            let result = install(&home, &source_for(&scratch, &zip, &wrong));
            assert_eq!(result, Err(Problem::Damaged));
            // The folder may exist, but it holds nothing.
            assert!(bin_names(&home).is_empty());
        }

        #[test]
        fn an_existing_rex_is_never_replaced() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("exists");
            let zip = make_zip(&scratch, &[("rex", WORKING)]);
            let sum = crate::sha256::file_hex(&zip).unwrap();
            let home = scratch.0.join("home");
            std::fs::create_dir_all(home.join(".local/bin")).unwrap();
            std::fs::write(home.join(".local/bin/rex"), "mine").unwrap();
            let result = install(&home, &source_for(&scratch, &zip, &sum));
            assert_eq!(result, Err(Problem::Exists));
            assert_eq!(
                std::fs::read_to_string(home.join(".local/bin/rex")).unwrap(),
                "mine"
            );
            assert_eq!(bin_names(&home), vec!["rex".to_owned()]);
        }

        #[test]
        fn a_zip_with_other_files_is_refused() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("many");
            let zip = make_zip(&scratch, &[("rex", WORKING), ("other", "x")]);
            let sum = crate::sha256::file_hex(&zip).unwrap();
            let home = scratch.0.join("home");
            let result = install(&home, &source_for(&scratch, &zip, &sum));
            assert_eq!(result, Err(Problem::Unpack));
            assert!(bin_names(&home).is_empty());
        }

        #[test]
        fn a_program_that_does_not_run_is_not_installed() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("broken");
            let zip = make_zip(&scratch, &[("rex", "#!/bin/sh\nexit 1\n")]);
            let sum = crate::sha256::file_hex(&zip).unwrap();
            let home = scratch.0.join("home");
            let result = install(&home, &source_for(&scratch, &zip, &sum));
            assert_eq!(result, Err(Problem::Unrunnable));
            assert!(bin_names(&home).is_empty());
        }

        #[test]
        fn an_unreachable_list_is_a_download_problem() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("nofeed");
            let source = Source {
                feed_url: format!("file://{}/no-such-feed.json", scratch.0.display()),
                download_prefix: "file://".to_owned(),
                os: "darwin".to_owned(),
                arch: "arm64".to_owned(),
                https_only: false,
            };
            let home = scratch.0.join("home");
            assert_eq!(install(&home, &source), Err(Problem::Download));
        }

        #[test]
        fn a_plain_file_is_updated_and_a_link_is_not() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("update");
            let zip = make_zip(&scratch, &[("rex", WORKING)]);
            let sum = crate::sha256::file_hex(&zip).unwrap();
            let source = source_for(&scratch, &zip, &sum);
            // An older plain file is replaced by the newer program, and nothing else is left in the folder.
            let home = scratch.0.join("home");
            let target = put_old_program(&home, "0.9.0");
            assert_eq!(update(&home, &source).unwrap(), target);
            let out = Command::new(&target).arg("version").output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "rex 1.0.1");
            assert_eq!(bin_names(&home), vec!["rex".to_owned()]);
            // A link (into Rex's own app, say) is not ours to replace, and what it points to stays as it is.
            let other = scratch.0.join("other");
            let real = scratch.0.join("app-rex");
            std::fs::write(&real, program_saying("0.9.0")).unwrap();
            std::fs::create_dir_all(other.join(".local/bin")).unwrap();
            std::os::unix::fs::symlink(&real, other.join(".local/bin/rex")).unwrap();
            assert_eq!(update(&other, &source), Err(Problem::Linked));
            assert_eq!(
                std::fs::read_to_string(&real).unwrap(),
                program_saying("0.9.0")
            );
            // No program there at all is not an update either.
            assert_eq!(
                update(&scratch.0.join("empty"), &source),
                Err(Problem::Linked)
            );
        }

        #[test]
        fn an_update_that_is_not_newer_changes_nothing() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("same");
            let zip = make_zip(&scratch, &[("rex", WORKING)]);
            let sum = crate::sha256::file_hex(&zip).unwrap();
            let source = source_for(&scratch, &zip, &sum);
            // The list's program says 1.0.1; the one that is there says 2.0.0, so it stays.
            let home = scratch.0.join("home");
            let target = put_old_program(&home, "2.0.0");
            assert_eq!(update(&home, &source).unwrap(), target);
            assert_eq!(
                std::fs::read_to_string(&target).unwrap(),
                program_saying("2.0.0")
            );
            assert_eq!(bin_names(&home), vec!["rex".to_owned()]);
        }

        #[test]
        fn a_damaged_update_keeps_the_old_program() {
            if !tools_available() {
                return;
            }
            let scratch = Scratch::new("update-damaged");
            let zip = make_zip(&scratch, &[("rex", WORKING)]);
            let home = scratch.0.join("home");
            let target = put_old_program(&home, "0.9.0");
            let wrong = "0".repeat(64);
            assert_eq!(
                update(&home, &source_for(&scratch, &zip, &wrong)),
                Err(Problem::Damaged)
            );
            assert_eq!(
                std::fs::read_to_string(&target).unwrap(),
                program_saying("0.9.0")
            );
            assert_eq!(bin_names(&home), vec!["rex".to_owned()]);
        }
    }
}
