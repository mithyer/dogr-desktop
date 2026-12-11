//! Where the files of an agent's `read` lines are read from: this computer's disk, or the machine the program runs on
//! (through `machine.exec`). The view asks for a file by the text of the line; it never knows which of the two answers.
//! See `docs/design.md`, "Pictures an agent reads".
// TEST:read_source::tests (this file); the remote way is covered by crates/dogr-hc/src/read_file.rs

use crate::backend::Handle;
use dogr_shell::ScopedMachineId;
use dogr_term::read_pictures::PictureSource;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The biggest file read from this computer's disk, in bytes. A picture bigger than this is not a thumbnail's business.
pub const LOCAL_LIMIT: u64 = 32 << 20;

/// Reads the files of a program that runs on this computer.
pub struct LocalSource {
    /// This computer's home folder (for `~`), if known.
    home: Option<PathBuf>,
}

impl LocalSource {
    /// A source for this computer.
    ///
    /// # Returns
    /// A source that expands `~` with this computer's home folder.
    pub fn new() -> Self {
        Self {
            home: std::env::home_dir(),
        }
    }
}

impl Default for LocalSource {
    fn default() -> Self {
        Self::new()
    }
}

/// Makes the path of a file out of the text of a `read` line.
///
/// # Parameters
/// - `path`: the path as the line shows it (absolute, `~` or `~/...`, or relative to `folder`).
/// - `folder`: the program's folder as the core reports it (`~` for home, or absolute).
/// - `home`: this computer's home folder, if known.
///
/// # Returns
/// An absolute path, or `None` when the text names no place (a relative path with no usable folder, or `~` without a
/// known home).
// TEST:read_source::tests[a_path_is_made_absolute_the_way_the_line_means_it]
pub fn resolve(path: &str, folder: Option<&str>, home: Option<&Path>) -> Option<PathBuf> {
    let expanded = |text: &str| -> Option<PathBuf> {
        if text == "~" {
            return home.map(Path::to_path_buf);
        }
        if let Some(rest) = text.strip_prefix("~/") {
            return home.map(|h| h.join(rest));
        }
        Path::new(text).is_absolute().then(|| PathBuf::from(text))
    };
    if path == "~" {
        return None;
    }
    if let Some(found) = expanded(path) {
        return Some(found);
    }
    // Anything else that starts like a home or an absolute path but could not be placed is no place at all.
    if path.starts_with('~') || Path::new(path).is_absolute() {
        return None;
    }
    Some(expanded(folder?.trim())?.join(path))
}

impl PictureSource for LocalSource {
    // TEST:read_source::tests[a_local_file_is_read_up_to_its_limit]
    fn read(&self, path: &str, folder: Option<&str>) -> Result<Vec<u8>, String> {
        let file = resolve(path, folder, self.home.as_deref()).ok_or("no such file")?;
        read_regular(&file, LOCAL_LIMIT)
    }
}

/// Reads a regular file that is not bigger than a limit.
///
/// # Parameters
/// - `file`: the absolute path.
/// - `limit`: the most bytes the file may have.
///
/// # Returns
/// The bytes, or why not. A folder, a pipe, a device or a missing file is "no such file": nothing but a plain file is
/// ever opened (a path in a program's text must never make this window wait on a pipe or read a device).
// TEST:read_source::tests[a_local_file_is_read_up_to_its_limit]
fn read_regular(file: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(file).map_err(|_| "no such file".to_owned())?;
    if !meta.is_file() {
        return Err("no such file".to_owned());
    }
    if meta.len() > limit {
        return Err("the file is too big".to_owned());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    // A file that grows while it is read is cut at the limit and then refused as too big.
    std::fs::File::open(file)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("the file is too big".to_owned());
    }
    Ok(bytes)
}

/// Reads the files of a program that runs on another machine, through the core's `machine.exec`.
pub struct RemoteSource {
    /// The connection that owns the machine.
    handle: Handle,
    /// The machine the program runs on.
    machine: ScopedMachineId,
}

impl RemoteSource {
    /// A source for one machine.
    ///
    /// # Parameters
    /// - `handle`: the machine's connection (one that answers `exec`).
    /// - `machine`: the machine.
    pub fn new(handle: Handle, machine: ScopedMachineId) -> Self {
        Self { handle, machine }
    }
}

impl PictureSource for RemoteSource {
    fn read(&self, path: &str, folder: Option<&str>) -> Result<Vec<u8>, String> {
        dogr_hc::read_file::fetch(
            self.handle.as_ref(),
            &self.machine,
            path,
            folder,
            dogr_hc::read_file::REMOTE_LIMIT,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rooted path of this system: `/x` is absolute on Unix only, and Windows needs a drive in front of it (the
    /// Windows test run of 2026-12-11 failed on the bare form).
    ///
    /// # Parameters
    /// - `rest`: a path that starts with `/`.
    fn rooted(rest: &str) -> String {
        let drive = if cfg!(windows) { "C:" } else { "" };
        format!("{drive}{rest}")
    }

    // TEST:read_source::tests[a_path_is_made_absolute_the_way_the_line_means_it]
    #[test]
    fn a_path_is_made_absolute_the_way_the_line_means_it() {
        let home_text = rooted("/home/me");
        let home = Path::new(&home_text);
        let at = |path, folder| resolve(path, folder, Some(home));
        let (tmp, work, work_file) = (rooted("/tmp/a.png"), rooted("/work"), rooted("/work/a.png"));
        assert_eq!(at(&tmp, None), Some(PathBuf::from(&tmp)));
        assert_eq!(at("~/a.png", None), Some(home.join("a.png")));
        assert_eq!(
            at("a.png", Some(work.as_str())),
            Some(PathBuf::from(&work_file))
        );
        assert_eq!(
            at("../a.png", Some("~/work")),
            Some(home.join("work/../a.png"))
        );
        assert_eq!(at("a.png", Some("~")), Some(home.join("a.png")));
        // A relative path needs a folder that is a place; `~` needs a home; `~` alone is a folder, not a file.
        assert_eq!(at("a.png", None), None);
        assert_eq!(at("a.png", Some("")), None);
        assert_eq!(at("a.png", Some("somewhere")), None);
        assert_eq!(at("~", None), None);
        assert_eq!(at("~user/a.png", Some(work.as_str())), None);
        assert_eq!(resolve("~/a.png", None, None), None);
        assert_eq!(resolve("a.png", Some("~/w"), None), None);
    }

    #[test]
    fn a_local_file_is_read_up_to_its_limit() {
        let dir = std::env::temp_dir().join(format!("dogr-read-source-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        std::fs::write(&file, b"12345").unwrap();
        assert_eq!(read_regular(&file, 5).unwrap(), b"12345");
        assert_eq!(read_regular(&file, 4).unwrap_err(), "the file is too big");
        // A folder and a missing file are not files.
        assert_eq!(read_regular(&dir, 100).unwrap_err(), "no such file");
        assert_eq!(
            read_regular(&dir.join("none.png"), 100).unwrap_err(),
            "no such file"
        );
        // The source finds the file by the folder of the program.
        let source = LocalSource { home: None };
        assert_eq!(
            source.read("a.png", Some(dir.to_str().unwrap())).unwrap(),
            b"12345"
        );
        assert!(source.read("a.png", None).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
