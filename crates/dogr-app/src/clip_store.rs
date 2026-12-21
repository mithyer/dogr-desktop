//! Where a machine's clipboard is kept: this computer's disk (`~/.dogr/clipboard`, the machine the window runs on), or
//! another machine, reached through `machine.exec` ([`dogr_hc::clipboard`]). The panel asks the same questions of both and
//! never knows which one answers. Every call blocks, so the panel runs them in the background.
//! See `docs/design.md`, "Clipboard".
// TEST:clip_store::tests (this file; the remote way is covered by crates/dogr-hc/src/clipboard.rs)
use crate::backend::Handle;
use crate::clipboard::{FileMeta, Item, LOCAL_FILE_LIMIT, Meta, PathStyle, REMOTE_FILE_LIMIT};
use dogr_shell::ScopedMachineId;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// The clipboard of one machine.
#[derive(Clone)]
pub enum Store {
    /// This computer's clipboard, in the folder named here.
    Local {
        /// The clipboard's folder (`<home>/.dogr/clipboard`).
        root: PathBuf,
    },
    /// The clipboard of another machine.
    Remote {
        /// The connection that owns the machine.
        handle: Handle,
        /// The machine.
        machine: ScopedMachineId,
    },
}

/// What a listing found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// The clipboard's folder on the machine, as the text of its paths names it.
    pub root: String,
    /// How the machine's shell reads a path.
    pub style: PathStyle,
    /// The items, in the order of the list ([`crate::clipboard::order`]).
    pub items: Vec<Item>,
}

impl Store {
    /// The clipboard of this computer.
    ///
    /// # Returns
    /// The store; `None` when this computer's home folder is not known.
    pub fn local() -> Option<Store> {
        let home = std::env::home_dir()?;
        Some(Store::Local {
            root: home.join(".dogr").join("clipboard"),
        })
    }

    /// The clipboard of another machine.
    ///
    /// # Parameters
    /// - `handle`: the machine's connection (one that answers `exec`).
    /// - `machine`: the machine.
    pub fn remote(handle: Handle, machine: ScopedMachineId) -> Store {
        Store::Remote { handle, machine }
    }

    /// The biggest attachment this clipboard takes, in bytes.
    pub fn file_limit(&self) -> u64 {
        match self {
            Store::Local { .. } => LOCAL_FILE_LIMIT,
            Store::Remote { .. } => REMOTE_FILE_LIMIT,
        }
    }

    /// Whether the clipboard is on this computer (its files can be opened by this computer's programs directly).
    pub fn is_local(&self) -> bool {
        matches!(self, Store::Local { .. })
    }

    /// Lists every item.
    ///
    /// # Returns
    /// The folder, the way its paths are written, and the items in the order of the list; or why the clipboard cannot
    /// be read (another machine without `sh`, no answer).
    // TEST:clip_store::tests[an_item_is_saved_listed_and_removed]
    pub fn list(&self) -> Result<Listing, String> {
        let (root, style, mut items) = match self {
            Store::Local { root } => (
                root.to_string_lossy().into_owned(),
                local_style(),
                list_local(root)?,
            ),
            Store::Remote { handle, machine } => {
                let listing = dogr_hc::clipboard::list(handle.as_ref(), machine)?;
                let items = listing
                    .records
                    .iter()
                    .map(|record| Item::read(&record.id, &record.meta, &record.text))
                    .collect();
                (listing.root, PathStyle::Unix, items)
            }
        };
        crate::clipboard::order(&mut items);
        Ok(Listing { root, style, items })
    }

    /// Reads the details of one item as they are now (the check before a save).
    ///
    /// # Parameters
    /// - `root`: the clipboard's folder, as the listing named it.
    /// - `id`: the item's id.
    ///
    /// # Returns
    /// The details; `Ok(None)` when the item is not there (any more).
    // TEST:clip_store::tests[an_item_is_saved_listed_and_removed]
    pub fn meta(&self, root: &str, id: &str) -> Result<Option<Meta>, String> {
        let bytes = match self {
            Store::Local { root } => match fs::read(root.join(id).join("item.json")) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.to_string()),
            },
            Store::Remote { handle, machine } => {
                dogr_hc::clipboard::read_meta(handle.as_ref(), machine, root, id)?
            }
        };
        Ok(bytes.map(|bytes| Item::read(id, &bytes, b"").meta))
    }

    /// Saves an item: its text first, its details last (a listing only shows a folder that has its details, so a new
    /// item that fails half way is never listed).
    ///
    /// # Parameters
    /// - `item`: the item.
    ///
    /// # Returns
    /// `Ok` once both files are in place.
    // TEST:clip_store::tests[an_item_is_saved_listed_and_removed]
    pub fn save(&self, item: &Item) -> Result<(), String> {
        let meta = item.meta_bytes();
        match self {
            Store::Local { root } => {
                let folder = item_folder(root, &item.id)?;
                replace_file(&folder.join("text.txt"), item.text.as_bytes())?;
                replace_file(&folder.join("item.json"), &meta)
            }
            Store::Remote { handle, machine } => {
                let write = |file: &str, bytes: &[u8]| {
                    dogr_hc::clipboard::write(
                        handle.as_ref(),
                        machine,
                        &item.id,
                        file,
                        bytes,
                        false,
                    )
                };
                write("text.txt", item.text.as_bytes())?;
                write("item.json", &meta)
            }
        }
    }

    /// Writes only the details of an item (a pin from the list; the text is not touched).
    ///
    /// # Parameters
    /// - `id`: the item's id.
    /// - `meta`: the details.
    pub fn save_meta(&self, id: &str, meta: &Meta) -> Result<(), String> {
        let item = Item {
            id: id.to_owned(),
            meta: meta.clone(),
            text: String::new(),
        };
        let bytes = item.meta_bytes();
        match self {
            Store::Local { root } => {
                replace_file(&item_folder(root, id)?.join("item.json"), &bytes)
            }
            Store::Remote { handle, machine } => {
                dogr_hc::clipboard::write(handle.as_ref(), machine, id, "item.json", &bytes, false)
            }
        }
    }

    /// Writes a new attachment of an item from bytes (a picture from the system clipboard). An attachment is never
    /// written over.
    ///
    /// # Parameters
    /// - `id`: the item's id.
    /// - `name`: the attachment's name ([`crate::clipboard::file_name`]).
    /// - `bytes`: its content (at most [`Store::file_limit`]).
    ///
    /// # Returns
    /// `Ok` once the file is in place.
    // TEST:clip_store::tests[an_attachment_is_written_once_and_read_back]
    pub fn add_bytes(&self, id: &str, name: &str, bytes: &[u8]) -> Result<(), String> {
        check_name(id, name)?;
        if bytes.len() as u64 > self.file_limit() {
            return Err("the file is too big".to_owned());
        }
        match self {
            Store::Local { root } => {
                let folder = item_folder(root, id)?.join("files");
                dogr_platform::ssh::create_private_dir(&folder).map_err(|e| e.to_string())?;
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(folder.join(name))
                    .map_err(|e| e.to_string())?;
                file.write_all(bytes).map_err(|e| e.to_string())
            }
            Store::Remote { handle, machine } => dogr_hc::clipboard::write(
                handle.as_ref(),
                machine,
                id,
                &format!("files/{name}"),
                bytes,
                true,
            ),
        }
    }

    /// Copies a file of this computer into an item as a new attachment.
    ///
    /// # Parameters
    /// - `id`: the item's id.
    /// - `name`: the attachment's name.
    /// - `source`: the file on this computer.
    ///
    /// # Returns
    /// Its size in bytes, or why it cannot be added (not a file, too big, the write failed).
    // TEST:clip_store::tests[an_attachment_is_written_once_and_read_back]
    pub fn add_file(&self, id: &str, name: &str, source: &Path) -> Result<u64, String> {
        let bytes = read_limited(source, self.file_limit())?;
        self.add_bytes(id, name, &bytes)?;
        Ok(bytes.len() as u64)
    }

    /// Copies attachments from one item to another (the "Save as new" of a conflict).
    ///
    /// # Parameters
    /// - `root`: the clipboard's folder, as the listing named it.
    /// - `from`: the id of the item that has them.
    /// - `to`: the id of the item that gets them.
    /// - `names`: the attachments.
    pub fn copy_files(
        &self,
        root: &str,
        from: &str,
        to: &str,
        names: &[String],
    ) -> Result<(), String> {
        for name in names {
            let bytes = self.read(root, from, name)?;
            self.add_bytes(to, name, &bytes)?;
        }
        Ok(())
    }

    /// Reads an attachment.
    ///
    /// # Parameters
    /// - `root`: the clipboard's folder, as the listing named it.
    /// - `id`: the item's id.
    /// - `name`: the attachment's name.
    ///
    /// # Returns
    /// Its bytes.
    // TEST:clip_store::tests[an_attachment_is_written_once_and_read_back]
    pub fn read(&self, root: &str, id: &str, name: &str) -> Result<Vec<u8>, String> {
        match self {
            Store::Local { root } => {
                check_name(id, name)?;
                read_limited(&root.join(id).join("files").join(name), LOCAL_FILE_LIMIT)
            }
            Store::Remote { handle, machine } => {
                dogr_hc::clipboard::read(handle.as_ref(), machine, root, id, name)
            }
        }
    }

    /// Where an attachment is on this computer, so that this computer's programs can open it.
    ///
    /// # Parameters
    /// - `id`: the item's id.
    /// - `name`: the attachment's name.
    ///
    /// # Returns
    /// The path; `None` for another machine's clipboard.
    pub fn local_path(&self, id: &str, name: &str) -> Option<PathBuf> {
        match self {
            Store::Local { root } if check_name(id, name).is_ok() => {
                Some(root.join(id).join("files").join(name))
            }
            _ => None,
        }
    }

    /// Removes attachments of an item.
    ///
    /// # Parameters
    /// - `id`: the item's id.
    /// - `names`: the attachments (one that is not there counts as removed).
    // TEST:clip_store::tests[an_item_is_saved_listed_and_removed]
    pub fn remove_files(&self, id: &str, names: &[String]) -> Result<(), String> {
        if names.is_empty() {
            return Ok(());
        }
        match self {
            Store::Local { root } => {
                for name in names {
                    check_name(id, name)?;
                    match fs::remove_file(root.join(id).join("files").join(name)) {
                        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                            return Err(e.to_string());
                        }
                        _ => {}
                    }
                }
                Ok(())
            }
            Store::Remote { handle, machine } => {
                dogr_hc::clipboard::remove(handle.as_ref(), machine, id, names)
            }
        }
    }

    /// Removes a whole item with its attachments.
    ///
    /// # Parameters
    /// - `id`: the item's id.
    // TEST:clip_store::tests[an_item_is_saved_listed_and_removed]
    pub fn remove_item(&self, id: &str) -> Result<(), String> {
        if !dogr_hc::clipboard::is_id(id) {
            return Err("not a clipboard item".to_owned());
        }
        match self {
            Store::Local { root } => match fs::remove_dir_all(root.join(id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            Store::Remote { handle, machine } => {
                dogr_hc::clipboard::remove(handle.as_ref(), machine, id, &[])
            }
        }
    }
}

/// How this computer's shell reads a path.
fn local_style() -> PathStyle {
    // Windows is the one system whose shell reads `C:\...` and quotes with `"`.
    if cfg!(windows) {
        PathStyle::Windows
    } else {
        PathStyle::Unix
    }
}

/// Refuses an id or a name that the clipboard would not make (a name with a folder part could reach out of the item).
///
/// # Parameters
/// - `id`: the item's id.
/// - `name`: the attachment's name.
fn check_name(id: &str, name: &str) -> Result<(), String> {
    if dogr_hc::clipboard::is_id(id) && dogr_hc::clipboard::is_file_name(name) && name != ".." {
        Ok(())
    } else {
        Err("not a clipboard file".to_owned())
    }
}

/// The folder of an item on this computer, made when it is not there (only the person can read it).
///
/// # Parameters
/// - `root`: the clipboard's folder.
/// - `id`: the item's id.
fn item_folder(root: &Path, id: &str) -> Result<PathBuf, String> {
    if !dogr_hc::clipboard::is_id(id) {
        return Err("not a clipboard item".to_owned());
    }
    // `.dogr` and the clipboard folder are private too, as on another machine.
    if let Some(dogr) = root.parent() {
        dogr_platform::ssh::create_private_dir(dogr).map_err(|e| e.to_string())?;
    }
    let folder = root.join(id);
    dogr_platform::ssh::create_private_dir(root).map_err(|e| e.to_string())?;
    dogr_platform::ssh::create_private_dir(&folder).map_err(|e| e.to_string())?;
    Ok(folder)
}

/// Writes a file through a file beside it that is moved over it at the end, so a reader never sees half a file.
///
/// # Parameters
/// - `path`: the file.
/// - `bytes`: its new content.
fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let part = path.with_extension("dogr-part");
    let written = fs::write(&part, bytes).and_then(|_| fs::rename(&part, path));
    written.map_err(|e| {
        let _ = fs::remove_file(&part);
        e.to_string()
    })
}

/// Reads a regular file of at most `limit` bytes.
///
/// # Parameters
/// - `path`: the file.
/// - `limit`: the most bytes it may have.
///
/// # Returns
/// The bytes, or why not: not a file (a folder is refused), too big, unreadable.
// TEST:clip_store::tests[an_attachment_is_written_once_and_read_back]
pub fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let info = file.metadata().map_err(|e| e.to_string())?;
    if !info.is_file() {
        return Err("not a file".to_owned());
    }
    if info.len() > limit {
        return Err("the file is too big".to_owned());
    }
    let mut bytes = Vec::new();
    // One byte over the limit tells a file that grew while it was read.
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("the file is too big".to_owned());
    }
    Ok(bytes)
}

/// Lists the items in a folder of this computer: every folder named by an id that has its details.
///
/// # Parameters
/// - `root`: the clipboard's folder (a folder that is not there is an empty clipboard).
fn list_local(root: &Path) -> Result<Vec<Item>, String> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if !dogr_hc::clipboard::is_id(&id) || !entry.path().is_dir() {
            continue;
        }
        let Ok(meta) = fs::read(entry.path().join("item.json")) else {
            continue;
        };
        let text = fs::read(entry.path().join("text.txt")).unwrap_or_default();
        items.push(Item::read(&id, &meta, &text));
    }
    Ok(items)
}

/// The details of an attachment that was just added.
///
/// # Parameters
/// - `name`: its name in the item.
/// - `original`: its name where it came from.
/// - `size`: its size in bytes.
pub fn file_meta(name: &str, original: &str, size: u64) -> FileMeta {
    FileMeta {
        name: name.to_owned(),
        original: original.to_owned(),
        size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder for one test, removed at its end.
    struct Scratch(PathBuf);

    impl Scratch {
        /// Makes the folder.
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!("dogr-clip-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_item_is_saved_listed_and_removed() {
        let scratch = Scratch::new("list");
        let store = Store::Local {
            root: scratch.0.join(".dogr").join("clipboard"),
        };
        // No folder yet is an empty clipboard.
        assert!(store.list().unwrap().items.is_empty());
        let mut item = Item {
            id: "0a1b2c3d".into(),
            meta: Meta {
                title: "Review".into(),
                updated: 5,
                ..Meta::default()
            },
            text: "be strict".into(),
        };
        store.save(&item).unwrap();
        let listing = store.list().unwrap();
        assert_eq!(listing.items, vec![item.clone()]);
        assert!(listing.root.ends_with("clipboard"));
        assert_eq!(
            store.meta(&listing.root, &item.id).unwrap(),
            Some(item.meta.clone())
        );
        // A folder without details, or with another name, is no item.
        fs::create_dir_all(scratch.0.join(".dogr/clipboard/11111111")).unwrap();
        fs::create_dir_all(scratch.0.join(".dogr/clipboard/notes")).unwrap();
        assert_eq!(store.list().unwrap().items.len(), 1);
        // A pin writes only the details.
        item.meta.pinned = true;
        store.save_meta(&item.id, &item.meta).unwrap();
        assert_eq!(store.list().unwrap().items, vec![item.clone()]);
        store.add_bytes(&item.id, "a.png", b"png").unwrap();
        store
            .remove_files(&item.id, &["a.png".into(), "gone.png".into()])
            .unwrap();
        assert!(!store.local_path(&item.id, "a.png").unwrap().exists());
        store.remove_item(&item.id).unwrap();
        assert!(store.list().unwrap().items.is_empty());
        assert_eq!(store.meta(&listing.root, &item.id).unwrap(), None);
        // Removing what is gone is fine.
        store.remove_item(&item.id).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(scratch.0.join(".dogr"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[test]
    fn an_attachment_is_written_once_and_read_back() {
        let scratch = Scratch::new("files");
        let store = Store::Local {
            root: scratch.0.join("clipboard"),
        };
        let id = "0a1b2c3d";
        store.add_bytes(id, "a.png", b"png").unwrap();
        // An attachment is never written over, and a name with a folder part is refused.
        assert!(store.add_bytes(id, "a.png", b"other").is_err());
        assert!(store.add_bytes(id, "../a.png", b"x").is_err());
        assert!(store.add_bytes("nope", "a.png", b"x").is_err());
        assert_eq!(store.read("", id, "a.png").unwrap(), b"png");
        // A file of this computer is copied in; a folder and a file over the limit are refused.
        let source = scratch.0.join("source.txt");
        fs::write(&source, b"hello").unwrap();
        assert_eq!(store.add_file(id, "source.txt", &source).unwrap(), 5);
        assert!(store.add_file(id, "dir", &scratch.0).is_err());
        assert!(read_limited(&source, 4).is_err());
        assert_eq!(read_limited(&source, 5).unwrap(), b"hello");
        // Attachments are copied to another item.
        store
            .copy_files("", id, "11111111", &["a.png".into()])
            .unwrap();
        assert_eq!(store.read("", "11111111", "a.png").unwrap(), b"png");
    }
}
