//! Showing a file or folder in the system's file manager.
//!
//! The one user today is the card that tells a person where the dogr-backend app is, so that it can be added under
//! Full Disk Access (`access_toast.rs` in `dogr-app`). That card exists on macOS only, so Finder is the one file
//! manager this module knows; the other systems answer "unsupported" instead of carrying code nobody has checked.

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

/// The command that selects `path` in Finder.
///
/// Split from [`reveal`] so that a test can look at the program and its arguments on any system without starting
/// anything.
///
/// # Parameters
/// - `path`: the file or folder to select. It must be absolute: a relative path could start with `-` and be read as an
///   option, and the working folder of the app means nothing to the person.
///
/// # Returns
/// A command ready to start (`open -R <path>`), or `InvalidInput` when the path is not absolute.
// TEST:reveal::tests[the_command_selects_the_path_in_finder, a_relative_path_is_refused]
pub fn reveal_command(path: &Path) -> io::Result<Command> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the path to show must be absolute",
        ));
    }
    let mut cmd = crate::spawn::command("open");
    // `-R` selects the item in its folder; without it `open` would launch an `.app` instead of showing it.
    cmd.arg("-R").arg(path);
    Ok(cmd)
}

/// Selects a file or folder in the system's file manager, in a window of its own.
///
/// # Parameters
/// - `path`: the absolute path of the file or folder to show.
///
/// # Returns
/// `Ok` once the file manager has been started (it does not wait for the window), `InvalidInput` for a path that is not
/// absolute, `Unsupported` on a system other than macOS, or the error of starting the program.
// TEST:reveal::tests[reveal_is_unsupported_off_macos]
pub fn reveal(path: &Path) -> io::Result<()> {
    // Only macOS has a user of this (see the module comment); the others report it instead of guessing a file manager.
    if !cfg!(target_os = "macos") {
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    }
    let mut child = reveal_command(path)?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Reaped off the caller's thread (a click handler of the window) so the child never lingers as a zombie.
    drop(std::thread::spawn(move || child.wait()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_selects_the_path_in_finder() {
        // An absolute path in the shape of this system: Windows does not call `/h/...` absolute (it has no drive), so
        // the command would be refused there.
        let path = if cfg!(windows) {
            r"C:\h\Dogr Backend.app"
        } else {
            "/h/Dogr Backend.app"
        };
        let cmd = reveal_command(Path::new(path)).unwrap();
        assert_eq!(cmd.get_program(), "open");
        let args: Vec<_> = cmd.get_args().filter_map(|a| a.to_str()).collect();
        // One argument for the whole path: the space in the name must not split it.
        assert_eq!(args, ["-R", path]);
    }

    #[test]
    fn a_relative_path_is_refused() {
        for path in ["Dogr Backend.app", "-a", "./x"] {
            let error = reveal_command(Path::new(path)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{path}");
        }
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn reveal_is_unsupported_off_macos() {
        let error = reveal(Path::new("/h/Dogr Backend.app")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }
}
