//! OS-specific pieces of the SSH helper: where the user's `.ssh` folder lives, owner-only permissions for keys and
//! `known_hosts`, and the one-shot `SSH_ASKPASS` script (`askpass.sh` on Unix, `askpass.cmd` on Windows).
// TEST:ssh::tests (this file)
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

/// The person's home folder, read from `HOME` on Unix and `USERPROFILE` (after `HOME`) on Windows.
///
/// # Returns
/// The home directory path, or `None` when neither variable is set and non-empty.
// TEST:ssh::tests[home_dir_picks_home_then_userprofile]
pub fn home_dir() -> Option<PathBuf> {
    home_dir_from(&|name| std::env::var_os(name))
}

/// [`home_dir`] with the environment reader passed in so unit tests never touch process globals.
///
/// # Parameters
/// - `env`: reads an environment variable by name.
///
/// # Returns
/// The home directory path when present and non-empty.
// TEST:ssh::tests[home_dir_picks_home_then_userprofile]
pub fn home_dir_from(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let get = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        get("HOME").or_else(|| get("USERPROFILE"))
    } else {
        get("HOME")
    }
}

/// The default `.ssh` directory inside the user's home folder.
///
/// # Returns
/// `<home>/.ssh`, or `None` when no home directory is available.
pub fn ssh_dir() -> Option<PathBuf> {
    home_dir().map(|home| home.join(".ssh"))
}

/// Creates a directory and restricts it to the current user (`0700` on Unix; Windows inherits user profile ACLs).
///
/// # Parameters
/// - `path`: the directory to create.
///
/// # Errors
/// Returns an I/O error if creating the directory or applying Unix permissions fails.
// TEST:ssh::tests[private_dir_and_file_restrict_permissions]
pub fn create_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Restricts a file to the current user (`0600` on Unix; no-op on Windows).
///
/// # Parameters
/// - `path`: the existing file whose permissions should be tightened.
///
/// # Errors
/// Returns an I/O error if applying Unix permissions fails.
// TEST:ssh::tests[private_dir_and_file_restrict_permissions]
pub fn set_private_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Writes the platform's one-shot `SSH_ASKPASS` helper script into `dir`.
///
/// The child `ssh` process receives `DOGR_ASKPASS_VALUE` and `DOGR_ASKPASS_MARKER` in its environment only; the secret
/// never touches disk. On the first invocation the script creates the marker file and prints `DOGR_ASKPASS_VALUE`; any
/// subsequent invocation inside the same `ssh` run exits non-zero so a 2FA/OTP prompt cannot loop or reuse the
/// password.
///
/// # Parameters
/// - `dir`: an existing private temporary directory that holds the script.
///
/// # Returns
/// The executable path suitable for `SSH_ASKPASS`.
///
/// # Errors
/// Returns an I/O error if writing or marking the script executable fails.
// TEST:ssh::tests[one_shot_askpass_prints_once_and_refuses_second_call]
pub fn write_one_shot_askpass(dir: &Path) -> io::Result<PathBuf> {
    write_one_shot_askpass_platform(dir)
}

#[cfg(unix)]
fn write_one_shot_askpass_platform(dir: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join("askpass.sh");
    let body = "\
#!/bin/sh
set -eu
if [ -e \"$DOGR_ASKPASS_MARKER\" ]; then
    exit 1
fi
: > \"$DOGR_ASKPASS_MARKER\"
printf '%s\\n' \"${DOGR_ASKPASS_VALUE:-}\"
";
    std::fs::write(&path, body)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

#[cfg(windows)]
fn write_one_shot_askpass_platform(dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join("askpass.cmd");
    // Read DOGR_ASKPASS_VALUE via PowerShell rather than `echo %VAR%` so cmd.exe metacharacters (`%`, `!`, `^`, `&`)
    // in a password are preserved verbatim. Not tested on a live Windows machine.
    let body = "\
@echo off\r
if exist \"%DOGR_ASKPASS_MARKER%\" exit /b 1\r
type nul > \"%DOGR_ASKPASS_MARKER%\"\r
powershell.exe -NoProfile -NonInteractive -Command \"[Console]::Out.Write($env:DOGR_ASKPASS_VALUE + [char]10)\"\r
";
    std::fs::write(&path, body)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn home_dir_picks_home_then_userprofile() {
        assert_eq!(
            home_dir_from(&env(&[("HOME", "/tmp/h"), ("USERPROFILE", "C:\\Users\\a")])),
            Some(PathBuf::from("/tmp/h"))
        );
        assert_eq!(home_dir_from(&env(&[("HOME", "")])), None);
        if cfg!(windows) {
            assert_eq!(
                home_dir_from(&env(&[("USERPROFILE", "C:\\Users\\a")])),
                Some(PathBuf::from("C:\\Users\\a"))
            );
        } else {
            assert_eq!(home_dir_from(&env(&[("USERPROFILE", "/up")])), None);
        }
    }

    #[test]
    fn private_dir_and_file_restrict_permissions() {
        let base = std::env::temp_dir().join(format!("dogr-plat-ssh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        create_private_dir(&base).unwrap();
        let file = base.join("known_hosts");
        std::fs::write(&file, "").unwrap();
        set_private_file(&file).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&base).unwrap().permissions().mode() & 0o777;
            let file_mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn one_shot_askpass_prints_once_and_refuses_second_call() {
        let base = std::env::temp_dir().join(format!("dogr-plat-askpass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        create_private_dir(&base).unwrap();
        let script = write_one_shot_askpass(&base).unwrap();
        // A Windows `.cmd` script is written but not run here (no live Windows check yet); the run is Unix-only.
        #[cfg(not(unix))]
        assert!(script.is_file());

        #[cfg(unix)]
        {
            let marker = base.join("used");
            let first = std::process::Command::new(&script)
                .env("DOGR_ASKPASS_MARKER", &marker)
                .env("DOGR_ASKPASS_VALUE", "p@ss%word!'$1")
                .output()
                .unwrap();
            assert!(first.status.success());
            assert_eq!(String::from_utf8_lossy(&first.stdout), "p@ss%word!'$1\n");

            let second = std::process::Command::new(&script)
                .env("DOGR_ASKPASS_MARKER", &marker)
                .env("DOGR_ASKPASS_VALUE", "p@ss%word!'$1")
                .output()
                .unwrap();
            assert!(!second.status.success());
            assert!(second.stdout.is_empty());
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
