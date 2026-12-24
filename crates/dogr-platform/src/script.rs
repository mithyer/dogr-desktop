//! Writing a small shell script that is started right after (Unix only: Windows has no such rule and no `sh`).

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// Writes a script that only the user may read and start, in a way that lets it be started at once.
///
/// Linux refuses to start a file that some process holds open for writing ("Text file busy"). A program that another
/// thread starts while the file is being written inherits the open file for a moment, even after it was closed here. So
/// a child process writes it: this process never holds the file open, and nothing it starts can inherit it.
///
/// # Parameters
/// - `path`: where the script goes; a file that is there is replaced.
/// - `body`: its text, beginning with the `#!` line.
///
/// # Errors
/// When `sh` cannot be started or could not write the file.
// TEST:script[a_script_can_be_started_while_other_threads_start_programs]
pub fn write_script(path: &Path, body: &str) -> io::Result<()> {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat >\"$1\" && chmod 700 \"$1\"", "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // The end of the text is told by closing the pipe, which happens at the end of this statement.
    let written = child
        .stdin
        .take()
        .map_or(Ok(()), |mut pipe| pipe.write_all(body.as_bytes()));
    // The child is waited for in any case; its status tells more than a broken pipe.
    if !child.wait()?.success() {
        return Err(io::Error::other(format!("cannot write {}", path.display())));
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Only Linux has the rule this is about. Elsewhere a few rounds do: macOS looks at every new program before it starts
    /// it the first time, which takes long.
    #[test]
    fn a_script_can_be_started_while_other_threads_start_programs() {
        let dir = std::env::temp_dir().join(format!("dogr-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rounds = if cfg!(target_os = "linux") { 100 } else { 3 };
        let done = AtomicBool::new(false);
        let failed = std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        let _ = Command::new("/bin/sh").args(["-c", ":"]).status();
                    }
                });
            }
            let failed = (0..rounds).find_map(|round| {
                let path = dir.join(format!("script {round}"));
                write_script(&path, "#!/bin/sh\necho \"it's $1\"\n")
                    .and_then(|()| Command::new(&path).arg("on").output())
                    .map_or_else(
                        |error| Some(error.to_string()),
                        |out| (out.stdout != b"it's on\n").then(|| format!("{out:?}")),
                    )
            });
            done.store(true, Ordering::Relaxed);
            failed
        });
        let mode = std::fs::metadata(dir.join("script 0")).map(|file| file.permissions().mode());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(failed, None);
        assert_eq!(mode.unwrap() & 0o777, 0o700);
    }

    #[test]
    fn a_folder_that_is_not_there_is_an_error() {
        assert!(write_script(Path::new("/nowhere/at/all"), "#!/bin/sh\n").is_err());
    }
}
