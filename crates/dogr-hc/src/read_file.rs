//! Reading one file from a machine through `machine.exec` (the small pictures beside an agent's `read` line, see
//! `docs/design.md`, "Pictures an agent reads").
//!
//! The file is found by the machine's own `sh`, so a path of an SSH machine names a file over there and never one on this
//! computer. The text of the script is fixed; the folder, the path and the byte count are passed as arguments (`$1`, `$2`,
//! `$3`), so nothing a program printed is ever taken for a command. Only a regular file is read, and never more than the
//! limit the caller gives (plus one byte, to tell a file that is exactly that big from one that is bigger).
// TEST:read_file::tests (this file)

use crate::exec::exec;
use dogr_shell::ScopedMachineId;
use dogr_shell::commands::Terminals;
use std::time::Duration;

/// The most bytes of a file that are fetched from another machine. The backend keeps the first 8 MiB of what a program
/// writes (and sends it as base64, inside one frame of at most 16 MiB), so a limit under that is a clean answer, never a
/// cut-off picture.
pub const REMOTE_LIMIT: usize = 6 << 20;

/// How long the machine may take for one file before the backend ends the program.
const CALL_LIMIT: Duration = Duration::from_secs(20);

/// The longest path or folder that is sent (a longer text is no path anyone wrote).
const MAX_TEXT: usize = 4096;

/// The script: expands a leading `~` in the folder and the path with the machine's `$HOME`, puts a relative path in the
/// folder (or in `$HOME` when there is none), refuses anything that is not a regular file (exit code 3), and prints the
/// first `$3` bytes of it.
const SCRIPT: &str = r#"h=${HOME:-}
case "$1" in
  "~") f=$h ;;
  "~/"*) f=$h/${1#??} ;;
  *) f=$1 ;;
esac
case "$2" in
  "~") exit 3 ;;
  "~/"*) p=$h/${2#??} ;;
  /*) p=$2 ;;
  *) if [ -n "$f" ]; then p=$f/$2; else exit 3; fi ;;
esac
[ -f "$p" ] || exit 3
exec head -c "$3" -- "$p""#;

/// The program and arguments that print the first bytes of a file.
///
/// # Parameters
/// - `path`: the path as the agent's line shows it (absolute, `~/...`, or relative to `folder`).
/// - `folder`: the program's folder as the core reports it (`~` for home, or absolute), the base of a relative path.
/// - `limit`: how many bytes of the file may be taken at most.
///
/// # Returns
/// `["sh", "-c", SCRIPT, "dogr-read", folder, path, limit + 1]`; the extra byte tells a file at the limit from a bigger
/// one.
// TEST:read_file::tests[the_script_reads_a_file_by_every_kind_of_path]
pub fn argv(path: &str, folder: Option<&str>, limit: usize) -> Vec<String> {
    vec![
        "sh".to_owned(),
        "-c".to_owned(),
        SCRIPT.to_owned(),
        "dogr-read".to_owned(),
        folder.unwrap_or_default().to_owned(),
        path.to_owned(),
        (limit + 1).to_string(),
    ]
}

/// Reads a file of a machine.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine that owns the file.
/// - `path`: the path as the agent's line shows it.
/// - `folder`: the program's folder as the core reports it.
/// - `limit`: how many bytes the file may have at most.
///
/// # Returns
/// The file's bytes, or why they could not be read: no such regular file over there, bigger than `limit`, no answer
/// from the machine, or an answer that was cut.
// TEST:read_file::tests[an_answer_is_a_file_only_when_everything_is_in_order]
pub fn fetch(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    path: &str,
    folder: Option<&str>,
    limit: usize,
) -> Result<Vec<u8>, String> {
    if path.len() > MAX_TEXT || folder.is_some_and(|f| f.len() > MAX_TEXT) {
        return Err("the path is too long".to_owned());
    }
    let done = exec(
        terminals,
        machine,
        &argv(path, folder, limit),
        None,
        CALL_LIMIT,
    )
    .map_err(|e| e.to_string())?;
    answer(&done, limit)
}

/// Reads what the script printed.
///
/// # Parameters
/// - `done`: what the program did.
/// - `limit`: how many bytes the file may have at most.
///
/// # Returns
/// The bytes of the file, or why there are none.
// TEST:read_file::tests[an_answer_is_a_file_only_when_everything_is_in_order]
fn answer(done: &crate::exec::ExecResult, limit: usize) -> Result<Vec<u8>, String> {
    if done.timed_out {
        return Err("the machine took too long".to_owned());
    }
    if done.code == Some(3) {
        return Err("no such file".to_owned());
    }
    if !done.success() {
        return Err("the file could not be read".to_owned());
    }
    // A cut answer is a picture with its end missing: never shown.
    if done.truncated {
        return Err("the file is too big".to_owned());
    }
    let bytes = done
        .stdout_bytes()
        .ok_or_else(|| "the answer was damaged".to_owned())?;
    if bytes.len() > limit {
        return Err("the file is too big".to_owned());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::ExecResult;

    /// Runs the script on this computer with a scratch `HOME`, the way the machine's own `sh` would.
    #[cfg(unix)]
    fn run(
        home: &std::path::Path,
        path: &str,
        folder: Option<&str>,
        limit: usize,
    ) -> (i32, Vec<u8>) {
        let argv = argv(path, folder, limit);
        let out = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env("HOME", home)
            .output()
            .unwrap();
        (out.status.code().unwrap_or(-1), out.stdout)
    }

    #[cfg(unix)]
    #[test]
    fn the_script_reads_a_file_by_every_kind_of_path() {
        let home = std::env::temp_dir().join(format!("dogr-read-file-{}", std::process::id()));
        let work = home.join("work dir");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("a b.png"), b"0123456789").unwrap();
        std::fs::write(home.join("top.png"), b"abc").unwrap();
        let abs = work.join("a b.png");
        let h = home.to_str().unwrap();
        // An absolute path, a path under `~`, and a path next to the folder (given with `~` and as an absolute one).
        assert_eq!(
            run(&home, abs.to_str().unwrap(), None, 100),
            (0, b"0123456789".to_vec())
        );
        assert_eq!(run(&home, "~/top.png", None, 100), (0, b"abc".to_vec()));
        assert_eq!(
            run(&home, "a b.png", Some("~/work dir"), 100),
            (0, b"0123456789".to_vec())
        );
        assert_eq!(
            run(&home, "../top.png", Some(work.to_str().unwrap()), 100),
            (0, b"abc".to_vec())
        );
        assert_eq!(run(&home, "top.png", Some("~"), 100), (0, b"abc".to_vec()));
        // Only the first limit + 1 bytes come, so the caller can tell "too big".
        assert_eq!(
            run(&home, "~/work dir/a b.png", None, 4),
            (0, b"01234".to_vec())
        );
        // No file, a folder, a relative path with no folder, and `~` alone are refused with code 3.
        for (path, folder) in [
            ("nothing.png", Some(h)),
            ("work dir", Some(h)),
            ("~/work dir", None),
            ("top.png", None),
            ("~", None),
        ] {
            assert_eq!(run(&home, path, folder, 100).0, 3, "{path}");
        }
        // A path that looks like a command is only a name.
        assert_eq!(run(&home, "$(touch x).png", Some(h), 100).0, 3);
        assert!(!home.join("x").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn an_answer_is_a_file_only_when_everything_is_in_order() {
        let ok = |bytes: &[u8]| ExecResult {
            code: Some(0),
            stdout: String::from_utf8_lossy(bytes).into_owned(),
            ..ExecResult::default()
        };
        assert_eq!(answer(&ok(b"abc"), 3).unwrap(), b"abc");
        // One byte over the limit is a file that is too big.
        assert!(answer(&ok(b"abcd"), 3).is_err());
        // Not found, any other failure, a time-out, a cut answer.
        let code = |code| ExecResult {
            code: Some(code),
            ..ExecResult::default()
        };
        assert_eq!(answer(&code(3), 3).unwrap_err(), "no such file");
        assert!(answer(&code(1), 3).is_err());
        let timed = ExecResult {
            timed_out: true,
            ..ok(b"a")
        };
        assert!(answer(&timed, 3).is_err());
        let cut = ExecResult {
            truncated: true,
            ..ok(b"a")
        };
        assert!(answer(&cut, 3).is_err());
        // Bytes that are not text come through exact.
        let raw = ExecResult {
            code: Some(0),
            stdout: "\u{fffd}\u{fffd}".to_owned(),
            stdout_base64: Some("//4=".to_owned()),
            ..ExecResult::default()
        };
        assert_eq!(answer(&raw, 3).unwrap(), vec![0xff, 0xfe]);
    }
}
