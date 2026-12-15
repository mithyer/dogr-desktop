//! Starting programs. An app without a console (Windows) would open a window of its own for each
//! console program it starts (git, hc, curl); this module is the one place that knows how to avoid that.
//!
//! Copied from herdr-app `src/spawn.rs` at 2d1464e (Apache-2.0, see NOTICE); unchanged except for the comments marked `DOGR:`.

use std::ffi::OsStr;
use std::process::Command;

/// A command for a console program that never opens a window.
///
/// # Parameters
/// - `program`: the program to run (a bare name is looked up on PATH).
///
/// # Returns
/// A `Command` with the platform's "no window" flag set where one exists.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Shells can open /dev/tty even with stdin redirected. Keep captured
/// commands from stopping the app's process group when it is a background job.
///
/// # Parameters
/// - `program`: the program to run (a bare name is looked up on PATH).
///
/// # Returns
/// Like [`command`], and on Unix the child also starts in a new session (no controlling terminal).
pub fn detached_command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = command(program);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and runs only in the new child.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    cmd
}

// DOGR: Windows Schannel `curl.exe` can fail with `CRYPT_E_REVOCATION_OFFLINE (0x80092013)` on proxied or
// restricted networks; keep all curl invocations uniform behind one platform helper.

/// Platform-specific TLS flags prepended when spawning `curl`.
///
/// # Returns
/// `["--ssl-revoke-best-effort"]` on Windows (permits Schannel handshakes when CRL/OCSP responders are unreachable
/// while still rejecting certificates that are explicitly revoked); empty on other platforms.
// TEST:spawn::tests[curl_applies_best_effort_revocation_only_on_windows]
pub fn curl_tls_args() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["--ssl-revoke-best-effort"]
    } else {
        &[]
    }
}

/// Starts a `curl` command with the platform's no-window and TLS revocation flags applied.
///
/// # Returns
/// A configured `Command` ready for caller arguments (URL, headers, output path).
// TEST:spawn::tests[curl_applies_best_effort_revocation_only_on_windows]
pub fn curl() -> Command {
    let mut cmd = command("curl");
    cmd.args(curl_tls_args());
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curl_applies_best_effort_revocation_only_on_windows() {
        let expected: &[&str] = if cfg!(target_os = "windows") {
            &["--ssl-revoke-best-effort"]
        } else {
            &[]
        };
        assert_eq!(curl_tls_args(), expected);
        let cmd = curl();
        assert_eq!(cmd.get_program(), "curl");
        let args: Vec<_> = cmd.get_args().filter_map(|a| a.to_str()).collect();
        assert_eq!(args, expected);
    }
}
