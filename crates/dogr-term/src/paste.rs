//! What Cmd+V does with the clipboard: text is pasted as it is, and files, folders and pictures are pasted as
//! their full paths, so a program that reads a path (a coding agent that attaches an image) gets one it can open.
//!
//! This file is the part that needs no window: reading what the clipboard holds, quoting paths the way a Unix
//! shell reads them, saving a clipboard picture to a file, and the rules for what may be sent to another
//! machine. The view ([`crate::view`]) wires it to the terminal and to the connection.
//!
//! DOGR: the rules (a file or folder is pasted as a path, a screenshot's temporary file is copied first, a clipboard
//! picture becomes a file, a remote terminal gets the file sent there first, quoting, the control-character
//! refusal) follow herdr-app `src/terminal.rs` and `src/terminal/drag_paths.rs` at 2d1464e (Apache-2.0, see
//! NOTICE). The code is written for this crate's view.
use gpui_kit::{ClipboardEntry, ClipboardItem, ImageFormat};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// How a file reaches the machine a terminal runs on: sends the local file there and returns the path it has
/// there. It blocks until the file is sent, so call it from a background thread.
///
/// The terminal's connection supplies it (`TerminalIo::uploader`); `None` there means the terminal runs on this
/// computer and needs no sending.
pub type Upload = Arc<dyn Fn(&Path) -> Result<String, String> + Send + Sync>;

/// The biggest file the core takes for another machine (`terminal.put`: 8 MB of raw bytes).
pub const MAX_UPLOAD: u64 = 8 * 1024 * 1024;

/// How long a file this module saved (a clipboard picture, a staged screenshot) stays before a later paste
/// removes it.
pub const KEEP_FILES: Duration = Duration::from_secs(7 * 24 * 3600);

/// The folder of the files this module saves, inside the system's temporary folder.
const FOLDER: &str = "dogr-paste";

/// Why a paste of files did not (all) go through. The app turns each into a short note on the pane.
// TEST:paste::tests[the_refusals_come_in_the_order_they_are_checked]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A path holds a control character (a newline would press Enter in a paste that is not bracketed), or is empty.
    Unsafe,
    /// A folder cannot be uploaded, and local paths do not work on another machine.
    Folder,
    /// The file is bigger than [`MAX_UPLOAD`].
    TooBig,
    /// Reading, saving or sending the file failed.
    Failed,
}

/// What the clipboard holds, in the order a paste looks at it.
// TEST:paste::tests[a_clipboard_is_read_files_first_then_text_then_a_picture]
#[derive(Debug, PartialEq, Eq)]
pub enum Clip {
    /// Files or folders copied in a file manager (their names are only a name as text, so the paths come first).
    Files(Vec<PathBuf>),
    /// Plain text.
    Text(String),
    /// A picture (a screenshot copied to the clipboard): its format and bytes.
    Picture(ImageFormat, Vec<u8>),
    /// Nothing a terminal can use.
    Nothing,
}

/// Reads what is on the clipboard.
///
/// # Parameters
/// - `item`: the clipboard content.
///
/// # Returns
/// The files if there are any, else the text, else the first picture, else [`Clip::Nothing`].
pub fn read(item: &ClipboardItem) -> Clip {
    read_entries(item.entries())
}

/// [`read`] on the entries themselves (a test builds them one by one; a clipboard item hides its list).
///
/// # Parameters
/// - `entries`: what the clipboard holds.
// TEST:paste::tests[a_clipboard_is_read_files_first_then_text_then_a_picture]
fn read_entries(entries: &[ClipboardEntry]) -> Clip {
    let files = entries.iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => {
            Some(paths.paths().to_vec())
        }
        _ => None,
    });
    if let Some(files) = files {
        return Clip::Files(files);
    }
    // The text of a clipboard is all its string entries together.
    let text: String = entries
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::String(string) => Some(string.text.as_str()),
            _ => None,
        })
        .collect();
    if !text.is_empty() {
        return Clip::Text(text);
    }
    entries
        .iter()
        .find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(Clip::Picture(image.format, image.bytes.clone())),
            _ => None,
        })
        .unwrap_or(Clip::Nothing)
}

/// The picture on the clipboard, whatever else it holds (text, files). Ctrl+V on a program on another machine looks
/// for this: that program reads its own machine's clipboard, so the picture must be sent there as a file.
///
/// # Parameters
/// - `item`: the clipboard content.
///
/// # Returns
/// The first picture's format and bytes, or `None`.
// TEST:paste::tests[a_picture_is_found_next_to_text]
pub fn picture(item: &ClipboardItem) -> Option<(ImageFormat, Vec<u8>)> {
    picture_in(item.entries())
}

/// [`picture`] on the entries themselves.
///
/// # Parameters
/// - `entries`: what the clipboard holds.
fn picture_in(entries: &[ClipboardEntry]) -> Option<(ImageFormat, Vec<u8>)> {
    entries.iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) => Some((image.format, image.bytes.clone())),
        _ => None,
    })
}

/// Paths as the shell that receives them reads them: each is quoted when it needs it, they are joined by a space
/// and a space follows the last one, so the program's input line stays open for more. Never Enter.
///
/// The quoting is for Unix shells (the terminals this app runs are on a Unix machine, local or remote).
/// A local Windows shell quotes differently; it is added when the Windows build is checked on that system.
///
/// # Parameters
/// - `paths`: the paths as text.
///
/// # Returns
/// The text to paste, or [`Refusal::Unsafe`] when a path is empty or holds a control character.
// TEST:paste::tests[a_plain_path_stays_bare_and_an_odd_one_is_quoted, a_path_with_a_control_character_is_refused]
pub fn quote_paths(paths: &[String]) -> Result<String, Refusal> {
    if paths.is_empty()
        || paths
            .iter()
            .any(|p| p.is_empty() || p.chars().any(char::is_control))
    {
        return Err(Refusal::Unsafe);
    }
    let quote = |p: &String| {
        let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+=:@%~,".contains(c);
        if p.chars().all(plain) {
            p.clone()
        } else {
            // A single quote cannot be escaped inside single quotes: close, add an escaped one, open again.
            format!("'{}'", p.replace('\'', "'\\''"))
        }
    };
    let mut out = paths.iter().map(quote).collect::<Vec<_>>().join(" ");
    out.push(' ');
    Ok(out)
}

/// Why this path cannot be sent to another machine, if it cannot. The other paths of the same paste still go.
///
/// # Parameters
/// - `path`: a local file or folder.
///
/// # Returns
/// `None` when it can be sent.
// TEST:paste::tests[the_refusals_come_in_the_order_they_are_checked]
pub fn upload_refusal(path: &Path) -> Option<Refusal> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Some(Refusal::Failed);
    };
    if meta.is_dir() {
        Some(Refusal::Folder)
    } else if meta.len() > MAX_UPLOAD {
        Some(Refusal::TooBig)
    } else {
        None
    }
}

/// Whether this is the temporary file macOS makes for a screenshot's thumbnail
/// (`.../TemporaryItems/NSIRD_screencaptureui_*/Screenshot ....png`). It is gone within seconds, and only the app that
/// got it may read it, so a program in a terminal could not open it.
///
/// # Parameters
/// - `path`: a copied or dropped path.
// TEST:paste::tests[a_screenshot_thumbnail_is_known_by_its_folder]
pub fn is_temporary_screenshot(path: &Path) -> bool {
    path.is_absolute()
        && path.ancestors().skip(1).any(|directory| {
            directory
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("NSIRD_"))
                && directory
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| name == "TemporaryItems")
        })
}

/// Whether these bytes are a PNG or a JPEG, the pictures a program can be expected to open.
fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff])
}

/// Makes the folder of the files this module saves (inside `base`) and removes what is older than [`KEEP_FILES`].
///
/// # Parameters
/// - `base`: the folder it lives in (the temporary folder; a test gives its own).
/// - `now`: the clock (a test gives its own).
///
/// # Returns
/// The folder, or `None` when it cannot be made.
// TEST:paste::tests[old_saved_files_are_removed_when_the_folder_is_opened]
fn folder(base: &Path, now: SystemTime) -> Option<PathBuf> {
    let dir = base.join(FOLDER);
    std::fs::create_dir_all(&dir).ok()?;
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > KEEP_FILES);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Some(dir)
}

/// A name that is new every time (nanoseconds since 1970), so two pastes never meet in one file.
fn stamp(now: SystemTime) -> u128 {
    now.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default()
}

/// Copies a screenshot thumbnail's temporary file to a place a program can read, when the paste is that one file.
///
/// # Parameters
/// - `base`: the temporary folder.
/// - `paths`: the copied paths.
///
/// # Returns
/// The staged copy as the only path, or `None` when this is not one thumbnail (the paths are then used as they are).
// TEST:paste::tests[a_screenshot_thumbnail_is_copied_where_a_program_can_read_it]
pub fn stage_temporary_screenshot(base: &Path, paths: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let [path] = paths else {
        return None;
    };
    if !is_temporary_screenshot(path) {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if !is_picture(&bytes) {
        return None;
    }
    let now = SystemTime::now();
    let name = path.file_name()?.to_str()?.replace(['/', ' '], "-");
    let staged = folder(base, now)?.join(format!("{}-{name}", stamp(now)));
    std::fs::write(&staged, &bytes).ok()?;
    Some(vec![staged])
}

/// Saves a picture from the clipboard to a file of its own, so its path can be pasted. A TIFF or BMP (what some
/// programs put on the clipboard) is saved as a PNG, which every program that reads pictures opens.
///
/// # Parameters
/// - `base`: the temporary folder (the file goes into a folder of ours inside it).
/// - `format`: the format of `bytes`.
/// - `bytes`: the picture.
///
/// # Returns
/// The path of the new file, or `None` when it could not be made.
// TEST:paste::tests[a_clipboard_picture_becomes_a_file_and_a_bmp_becomes_a_png]
pub fn picture_file(base: &Path, format: ImageFormat, bytes: &[u8]) -> Option<PathBuf> {
    let (extension, bytes) = picture_bytes(format, bytes)?;
    let now = SystemTime::now();
    let path = folder(base, now)?.join(format!("paste-{}.{extension}", stamp(now)));
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

/// The bytes of a clipboard picture as they go into a file, with the file's extension. A TIFF or BMP (what some programs
/// put on the clipboard) becomes a PNG, which every program that reads pictures opens; the other formats stay as they are.
///
/// # Parameters
/// - `format`: the format of `bytes`.
/// - `bytes`: the picture.
///
/// # Returns
/// The extension (without the dot) and the bytes, or `None` when a TIFF or BMP could not be converted.
// TEST:paste::tests[a_clipboard_picture_becomes_a_file_and_a_bmp_becomes_a_png]
pub fn picture_bytes(format: ImageFormat, bytes: &[u8]) -> Option<(&'static str, Vec<u8>)> {
    let extension = match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Svg => "svg",
        ImageFormat::Png => "png",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
        ImageFormat::Tiff | ImageFormat::Bmp => {
            let source = if format == ImageFormat::Tiff {
                image::ImageFormat::Tiff
            } else {
                image::ImageFormat::Bmp
            };
            let picture = image::load_from_memory_with_format(bytes, source).ok()?;
            let mut png = std::io::Cursor::new(Vec::new());
            picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
            return Some(("png", png.into_inner()));
        }
    };
    Some((extension, bytes.to_vec()))
}

/// The system's temporary folder, where the files of this module go.
pub fn temp_base() -> PathBuf {
    std::env::temp_dir()
}

#[cfg(test)]
mod tests {
    use super::{
        Clip, MAX_UPLOAD, Refusal, is_temporary_screenshot, picture_file, picture_in, quote_paths,
        read_entries, stage_temporary_screenshot, upload_refusal,
    };
    use gpui_kit::{ClipboardEntry, ClipboardString, ExternalPaths, Image, ImageFormat};
    use std::path::{Path, PathBuf};

    /// A scratch folder that is removed at the end of the test.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("dogr-paste-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Clipboard entries as the pasteboard makes them (a copied file in Finder: the paths and its name as text).
    fn item(
        paths: &[&str],
        text: Option<&str>,
        picture: Option<(ImageFormat, &[u8])>,
    ) -> Vec<ClipboardEntry> {
        let mut entries = Vec::new();
        if !paths.is_empty() {
            entries.push(ClipboardEntry::ExternalPaths(ExternalPaths(
                paths.iter().map(PathBuf::from).collect(),
            )));
        }
        if let Some(text) = text {
            entries.push(ClipboardEntry::String(ClipboardString::new(
                text.to_owned(),
            )));
        }
        if let Some((format, bytes)) = picture {
            entries.push(ClipboardEntry::Image(Image::from_bytes(
                format,
                bytes.to_vec(),
            )));
        }
        entries
    }

    #[test]
    fn a_clipboard_is_read_files_first_then_text_then_a_picture() {
        // A Finder copy has the paths and only the name as text: the paths win.
        let finder = item(&["/Users/me/a b.png"], Some("a b.png"), None);
        assert_eq!(
            read_entries(&finder),
            Clip::Files(vec![PathBuf::from("/Users/me/a b.png")])
        );
        // Text alone is text.
        assert_eq!(
            read_entries(&item(&[], Some("hello"), None)),
            Clip::Text("hello".into())
        );
        // A screenshot on the clipboard is a picture.
        let shot = item(&[], None, Some((ImageFormat::Png, b"png-bytes")));
        assert_eq!(
            read_entries(&shot),
            Clip::Picture(ImageFormat::Png, b"png-bytes".to_vec())
        );
        // Nothing usable.
        assert_eq!(read_entries(&item(&[], None, None)), Clip::Nothing);
    }

    #[test]
    fn a_picture_is_found_next_to_text() {
        // Some programs put a picture and a text (its address, its name) on the clipboard together.
        let both = item(
            &[],
            Some("https://example.org/a.png"),
            Some((ImageFormat::Jpeg, b"jpg")),
        );
        assert_eq!(
            picture_in(&both),
            Some((ImageFormat::Jpeg, b"jpg".to_vec()))
        );
        assert_eq!(picture_in(&item(&[], Some("text"), None)), None);
        assert_eq!(picture_in(&[]), None);
    }

    #[test]
    fn a_plain_path_stays_bare_and_an_odd_one_is_quoted() {
        let one = |p: &str| quote_paths(&[p.to_owned()]).unwrap();
        assert_eq!(one("/Users/me/pic-1.png"), "/Users/me/pic-1.png ");
        assert_eq!(one("/Users/me/my pic.png"), "'/Users/me/my pic.png' ");
        assert_eq!(one("/tmp/it's.png"), "'/tmp/it'\\''s.png' ");
        assert_eq!(one("/tmp/$HOME;rm"), "'/tmp/$HOME;rm' ");
        // Several paths: one space between, one after the last.
        let two = quote_paths(&["/a/x".to_owned(), "/b/y z".to_owned()]).unwrap();
        assert_eq!(two, "/a/x '/b/y z' ");
        // A non-ASCII name is quoted (the shell may not read it bare).
        assert_eq!(one("/tmp/图片.png"), "'/tmp/图片.png' ");
    }

    #[test]
    fn a_path_with_a_control_character_is_refused() {
        // A newline, even inside quotes, would press Enter in a paste that is not bracketed.
        assert_eq!(quote_paths(&["/tmp/a\nb".to_owned()]), Err(Refusal::Unsafe));
        assert_eq!(
            quote_paths(&["/tmp/a\x1bb".to_owned()]),
            Err(Refusal::Unsafe)
        );
        assert_eq!(quote_paths(&[String::new()]), Err(Refusal::Unsafe));
        assert_eq!(quote_paths(&[]), Err(Refusal::Unsafe));
    }

    #[test]
    fn the_refusals_come_in_the_order_they_are_checked() {
        let scratch = Scratch::new("upload");
        let file = scratch.0.join("small.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(upload_refusal(&file), None);
        assert_eq!(upload_refusal(&scratch.0), Some(Refusal::Folder));
        assert_eq!(
            upload_refusal(&scratch.0.join("missing")),
            Some(Refusal::Failed)
        );
        let big = scratch.0.join("big.bin");
        let handle = std::fs::File::create(&big).unwrap();
        handle.set_len(MAX_UPLOAD + 1).unwrap();
        assert_eq!(upload_refusal(&big), Some(Refusal::TooBig));
        handle.set_len(MAX_UPLOAD).unwrap();
        assert_eq!(upload_refusal(&big), None);
    }

    /// The folder pattern is macOS-style, but absolute paths in the fixture must follow the host rules.
    #[test]
    fn a_screenshot_thumbnail_is_known_by_its_folder() {
        let base = std::env::temp_dir();
        let thumb = base.join("TemporaryItems/NSIRD_screencaptureui_x1/Screenshot 2026-12-01.png");
        assert!(is_temporary_screenshot(&thumb));
        assert!(!is_temporary_screenshot(
            &base.join("Desktop/Screenshot.png")
        ));
        assert!(!is_temporary_screenshot(Path::new(
            "TemporaryItems/NSIRD_x/a.png"
        )));
    }

    #[test]
    fn a_screenshot_thumbnail_is_copied_where_a_program_can_read_it() {
        let scratch = Scratch::new("stage");
        let dir = scratch
            .0
            .join("TemporaryItems")
            .join("NSIRD_screencaptureui_1");
        std::fs::create_dir_all(&dir).unwrap();
        let thumb = dir.join("Screenshot 1.png");
        std::fs::write(&thumb, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let base = scratch.0.join("base");
        let staged = stage_temporary_screenshot(&base, std::slice::from_ref(&thumb)).unwrap();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].starts_with(base.join("dogr-paste")));
        // The name keeps no space (a shell would need quotes) and the bytes are the same.
        assert!(
            !staged[0]
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains(' ')
        );
        assert_eq!(std::fs::read(&staged[0]).unwrap(), b"\x89PNG\r\n\x1a\nrest");
        // Two files, a file that is not a picture, or an ordinary path are left alone.
        assert!(stage_temporary_screenshot(&base, &[thumb.clone(), thumb.clone()]).is_none());
        std::fs::write(&thumb, b"not a picture").unwrap();
        assert!(stage_temporary_screenshot(&base, &[thumb]).is_none());
        assert!(stage_temporary_screenshot(&base, &[PathBuf::from("/tmp/a.png")]).is_none());
    }

    #[test]
    fn a_clipboard_picture_becomes_a_file_and_a_bmp_becomes_a_png() {
        let scratch = Scratch::new("picture");
        // A PNG is saved as it is.
        let png = picture_file(&scratch.0, ImageFormat::Png, b"\x89PNG\r\n\x1a\nxx").unwrap();
        assert_eq!(png.extension().unwrap(), "png");
        assert_eq!(std::fs::read(&png).unwrap(), b"\x89PNG\r\n\x1a\nxx");
        // A BMP is converted: the saved file is a real PNG.
        let mut bmp = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(3, 2)
            .write_to(&mut bmp, image::ImageFormat::Bmp)
            .unwrap();
        let converted = picture_file(&scratch.0, ImageFormat::Bmp, bmp.get_ref()).unwrap();
        assert_eq!(converted.extension().unwrap(), "png");
        assert!(std::fs::read(&converted).unwrap().starts_with(b"\x89PNG"));
        // Bytes that are not a BMP give nothing (and no file).
        assert!(picture_file(&scratch.0, ImageFormat::Bmp, b"junk").is_none());
        // Two saves never share a name.
        let again = picture_file(&scratch.0, ImageFormat::Png, b"\x89PNG\r\n\x1a\nxx").unwrap();
        assert_ne!(png, again);
    }

    #[test]
    fn old_saved_files_are_removed_when_the_folder_is_opened() {
        let scratch = Scratch::new("sweep");
        let dir = super::folder(&scratch.0, std::time::SystemTime::now()).unwrap();
        let old = dir.join("old.png");
        let fresh = dir.join("fresh.png");
        std::fs::write(&old, b"o").unwrap();
        std::fs::write(&fresh, b"f").unwrap();
        // Ask as if eight days had passed: both are older than a week from then, so use a clock just after `fresh`.
        let file = std::fs::File::options().write(true).open(&old).unwrap();
        file.set_modified(
            std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 3600),
        )
        .unwrap();
        super::folder(&scratch.0, std::time::SystemTime::now()).unwrap();
        assert!(!old.exists());
        assert!(fresh.exists());
    }
}
