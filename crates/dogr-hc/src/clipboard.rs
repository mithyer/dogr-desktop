//! The clipboard of another machine, kept on that machine in `~/.dogr/clipboard` and reached through `machine.exec`
//! (see `docs/design.md`, "Clipboard").
//!
//! One item is one folder named by eight hex digits: `text.txt` (the text, what "Copy" copies), `item.json` (title, pin,
//! times and the list of attachments) and `files/` (the attachments, which the text names by their full paths on that
//! machine). The scripts are fixed texts run by the machine's own `sh`; every name and path is an argument (`$1`, `$2`, ...)
//! checked again by the script, so nothing typed or pasted is ever taken for a command. A machine without `sh` (Windows)
//! cannot be asked: its listing fails, and the window says that this machine has no clipboard.
// TEST:clipboard::tests (this file)
use crate::exec::{exec, exec_with_input};
use dogr_shell::ScopedMachineId;
use dogr_shell::commands::Terminals;
use std::time::Duration;

/// The folder of the clipboard under the machine's home folder.
pub const FOLDER: &str = ".dogr/clipboard";

/// The biggest attachment sent to or read from another machine, in bytes. The backend takes at most 8 MiB on a program's
/// input and keeps the first 8 MiB of what it writes, so a limit under both is a clean answer, never a cut file.
pub const REMOTE_FILE_LIMIT: usize = 8_000_000;

/// The biggest `item.json` read back for the check before a save (a real one is a few hundred bytes).
const META_LIMIT: usize = 256 << 10;

/// How long a listing, a removal or a small write may take before the backend ends it.
const CALL_LIMIT: Duration = Duration::from_secs(20);

/// How long the write of an attachment may take (up to 8 MB over a slow link).
const FILE_LIMIT: Duration = Duration::from_secs(90);

/// The first line of a listing: names the format, so an answer of something else is never read as items.
const HEADER: &[u8] = b"DOGR-CLIP 1";

/// The listing: prints [`HEADER`], the clipboard's folder, then for every item folder its id, its `item.json` and its
/// `text.txt`, each with its length in bytes in front (`I <id>`, `J <n>`, `T <n>`), so any byte of a text is allowed.
/// Exit code 4: the machine has no home folder.
const LIST_SCRIPT: &str = r#"h=${HOME:-}
[ -n "$h" ] || exit 4
r=$h/.dogr/clipboard
printf 'DOGR-CLIP 1\n%s\n' "$r"
[ -d "$r" ] || exit 0
for d in "$r"/*; do
  [ -d "$d" ] || continue
  i=${d##*/}
  case $i in *[!0-9a-f]*|'') continue ;; esac
  [ ${#i} -eq 8 ] || continue
  [ -f "$d/item.json" ] || continue
  printf 'I %s\n' "$i"
  n=$(wc -c < "$d/item.json" | tr -d ' ')
  printf 'J %s\n' "$n"
  cat "$d/item.json"
  if [ -f "$d/text.txt" ]; then
    n=$(wc -c < "$d/text.txt" | tr -d ' ')
    printf 'T %s\n' "$n"
    cat "$d/text.txt"
  else
    printf 'T 0\n'
  fi
done"#;

/// The write of one file of an item: `$1` the item's id, `$2` the file (`item.json`, `text.txt` or `files/<name>`), `$3`
/// `create` (refuse a file that is there: exit 6) or `replace`, `$4` `input` (the bytes come on the standard input) or
/// `none` (an empty file; the program then never reads its input). The bytes go to a file beside it first and are moved
/// over it at the end, so a reader never sees half a file. Exit codes: 2 a bad argument, 4 no home folder, 5 the write
/// failed, 6 the file exists.
const WRITE_SCRIPT: &str = r#"h=${HOME:-}
[ -n "$h" ] || exit 4
case "$1" in *[!0-9a-f]*|'') exit 2 ;; esac
[ ${#1} -eq 8 ] || exit 2
case "$2" in
  item.json|text.txt) ;;
  files/*/*|files/.|files/..|files/|files/.*) exit 2 ;;
  files/*) ;;
  *) exit 2 ;;
esac
r=$h/.dogr/clipboard
p=$r/$1/$2
mkdir -p "${p%/*}" || exit 5
chmod 700 "$h/.dogr" "$r" 2>/dev/null
if [ "$3" = create ] && [ -e "$p" ]; then exit 6; fi
t=$p.dogr-part.$$
if [ "$4" = input ]; then
  cat > "$t" || { rm -f "$t"; exit 5; }
else
  : > "$t" || exit 5
fi
mv -f "$t" "$p" || { rm -f "$t"; exit 5; }"#;

/// The removal: `$1` the item's id; with no more arguments the whole item goes, else each further argument names one
/// attachment to remove. Exit codes: 2 a bad id, 4 no home folder.
const REMOVE_SCRIPT: &str = r#"h=${HOME:-}
[ -n "$h" ] || exit 4
case "$1" in *[!0-9a-f]*|'') exit 2 ;; esac
[ ${#1} -eq 8 ] || exit 2
d=$h/.dogr/clipboard/$1
shift
if [ $# -eq 0 ]; then
  rm -rf -- "$d"
  exit 0
fi
for n in "$@"; do
  case "$n" in */*|.*|'') continue ;; esac
  rm -f -- "$d/files/$n"
done"#;

/// One item as the listing found it, not read yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// The item's id (its folder's name, eight hex digits).
    pub id: String,
    /// The bytes of its `item.json`.
    pub meta: Vec<u8>,
    /// The bytes of its `text.txt` (empty when it has none).
    pub text: Vec<u8>,
}

/// What the listing of a machine's clipboard found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// The clipboard's folder on that machine, as its own `sh` names it (`/home/x/.dogr/clipboard`).
    pub root: String,
    /// The items, in the order the machine listed them.
    pub records: Vec<Record>,
    /// Whether the answer was cut by the backend's limit, so items after the last one may be missing.
    pub cut: bool,
}

/// Whether a text is an item id: eight lowercase hex digits.
///
/// # Parameters
/// - `text`: the text.
///
/// # Returns
/// `true` for an id.
// TEST:clipboard::tests[ids_and_file_names_are_checked]
pub fn is_id(text: &str) -> bool {
    text.len() == 8
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether a text can be the name of an attachment: no folder part, not hidden, not empty, no control character.
///
/// # Parameters
/// - `name`: the name.
///
/// # Returns
/// `true` when the scripts accept it.
// TEST:clipboard::tests[ids_and_file_names_are_checked]
pub fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

/// Lists the clipboard of a machine.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine.
///
/// # Returns
/// The folder and the items, or why there are none (no `sh` there, no home folder, no answer, a damaged answer).
// TEST:clipboard::tests[the_scripts_keep_an_item_on_the_machine, a_listing_is_read_with_its_lengths]
pub fn list(terminals: &dyn Terminals, machine: &ScopedMachineId) -> Result<Listing, String> {
    let done = exec(
        terminals,
        machine,
        &script(LIST_SCRIPT, &[]),
        None,
        CALL_LIMIT,
    )
    .map_err(|e| e.to_string())?;
    if done.timed_out {
        return Err("the machine took too long".to_owned());
    }
    if !done.success() {
        return Err(format!("the listing failed (exit {:?})", done.code));
    }
    let bytes = done
        .stdout_bytes()
        .ok_or_else(|| "the answer was damaged".to_owned())?;
    parse_listing(&bytes, done.truncated)
}

/// Writes one file of an item on a machine.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine.
/// - `id`: the item's id.
/// - `file`: `item.json`, `text.txt` or `files/<name>`.
/// - `bytes`: the content (at most [`REMOTE_FILE_LIMIT`]).
/// - `create`: refuse when the file is already there (an attachment is never written over).
///
/// # Returns
/// `Ok` once the file is in place, or why not.
// TEST:clipboard::tests[the_scripts_keep_an_item_on_the_machine]
pub fn write(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    id: &str,
    file: &str,
    bytes: &[u8],
    create: bool,
) -> Result<(), String> {
    if bytes.len() > REMOTE_FILE_LIMIT {
        return Err("the file is too big".to_owned());
    }
    let argv = write_argv(id, file, create, !bytes.is_empty());
    let limit = if file.starts_with("files/") {
        FILE_LIMIT
    } else {
        CALL_LIMIT
    };
    let done =
        exec_with_input(terminals, machine, &argv, bytes, limit).map_err(|e| e.to_string())?;
    match (done.timed_out, done.code) {
        (true, _) => Err("the machine took too long".to_owned()),
        (false, Some(0)) => Ok(()),
        (false, Some(6)) => Err("the file is already there".to_owned()),
        (false, code) => Err(format!("the write failed (exit {code:?})")),
    }
}

/// Removes a whole item, or some of its attachments, on a machine.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine.
/// - `id`: the item's id.
/// - `names`: the attachments to remove; empty removes the whole item.
///
/// # Returns
/// `Ok` once they are gone (a file that was not there counts as gone), or why not.
// TEST:clipboard::tests[the_scripts_keep_an_item_on_the_machine]
pub fn remove(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    id: &str,
    names: &[String],
) -> Result<(), String> {
    let mut args = vec![id.to_owned()];
    args.extend(names.iter().cloned());
    let done = exec(
        terminals,
        machine,
        &script(REMOVE_SCRIPT, &args),
        None,
        CALL_LIMIT,
    )
    .map_err(|e| e.to_string())?;
    if done.success() {
        Ok(())
    } else {
        Err(format!("the removal failed (exit {:?})", done.code))
    }
}

/// Reads one attachment of an item from a machine.
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine.
/// - `root`: the clipboard's folder there, as the listing named it.
/// - `id`: the item's id.
/// - `name`: the attachment's name.
///
/// # Returns
/// The bytes, or why they could not be read.
// TEST:read_file::tests (the reading itself)
pub fn read(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    root: &str,
    id: &str,
    name: &str,
) -> Result<Vec<u8>, String> {
    if !is_id(id) || !is_file_name(name) {
        return Err("not a clipboard file".to_owned());
    }
    let path = format!("{root}/{id}/files/{name}");
    crate::read_file::fetch(terminals, machine, &path, None, REMOTE_FILE_LIMIT)
}

/// Reads the `item.json` of one item from a machine (the check that nobody changed it since it was opened).
///
/// # Parameters
/// - `terminals`: the handle of the machine's connection.
/// - `machine`: the machine.
/// - `root`: the clipboard's folder there.
/// - `id`: the item's id.
///
/// # Returns
/// The bytes; `Ok(None)` when the item is not there (any more).
pub fn read_meta(
    terminals: &dyn Terminals,
    machine: &ScopedMachineId,
    root: &str,
    id: &str,
) -> Result<Option<Vec<u8>>, String> {
    if !is_id(id) {
        return Err("not a clipboard item".to_owned());
    }
    let path = format!("{root}/{id}/item.json");
    match crate::read_file::fetch(terminals, machine, &path, None, META_LIMIT) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(why) if why == "no such file" => Ok(None),
        Err(why) => Err(why),
    }
}

/// The program and arguments of one script: `sh -c SCRIPT dogr-clip ARGS...`.
///
/// # Parameters
/// - `text`: the script.
/// - `args`: its arguments (`$1`, `$2`, ...).
fn script(text: &str, args: &[String]) -> Vec<String> {
    let mut argv = vec![
        "sh".to_owned(),
        "-c".to_owned(),
        text.to_owned(),
        "dogr-clip".to_owned(),
    ];
    argv.extend(args.iter().cloned());
    argv
}

/// The program and arguments of a write.
///
/// # Parameters
/// - `id`: the item's id.
/// - `file`: the file of the item.
/// - `create`: refuse a file that is there.
/// - `input`: the bytes come on the standard input (`false`: an empty file).
// TEST:clipboard::tests[the_scripts_keep_an_item_on_the_machine]
fn write_argv(id: &str, file: &str, create: bool, input: bool) -> Vec<String> {
    script(
        WRITE_SCRIPT,
        &[
            id.to_owned(),
            file.to_owned(),
            if create { "create" } else { "replace" }.to_owned(),
            if input { "input" } else { "none" }.to_owned(),
        ],
    )
}

/// Reads the answer of the listing.
///
/// # Parameters
/// - `bytes`: what the script printed.
/// - `cut`: whether the backend cut the answer (an item that ends early is then left out, not an error).
///
/// # Returns
/// The listing, or why the answer cannot be read.
// TEST:clipboard::tests[a_listing_is_read_with_its_lengths]
pub fn parse_listing(bytes: &[u8], cut: bool) -> Result<Listing, String> {
    let mut rest = bytes;
    if take_line(&mut rest) != Some(HEADER) {
        return Err("not a clipboard listing".to_owned());
    }
    let root = take_line(&mut rest)
        .and_then(|line| std::str::from_utf8(line).ok())
        .filter(|root| root.starts_with('/'))
        .ok_or_else(|| "the listing names no folder".to_owned())?
        .to_owned();
    let mut records = Vec::new();
    while !rest.is_empty() {
        match take_record(&mut rest) {
            Some(record) => records.push(record),
            // An answer cut by the limit ends in the middle of an item: the ones before it are whole.
            None if cut => break,
            None => return Err("the listing is damaged".to_owned()),
        }
    }
    Ok(Listing { root, records, cut })
}

/// Takes one item off the front of a listing.
///
/// # Parameters
/// - `rest`: the listing from this item on; moved past it.
///
/// # Returns
/// The item, or `None` when the bytes are not a whole item.
fn take_record(rest: &mut &[u8]) -> Option<Record> {
    let id = std::str::from_utf8(take_line(rest)?.strip_prefix(b"I ")?).ok()?;
    if !is_id(id) {
        return None;
    }
    let meta = take_sized(rest, b"J ")?;
    let text = take_sized(rest, b"T ")?;
    Some(Record {
        id: id.to_owned(),
        meta: meta.to_vec(),
        text: text.to_vec(),
    })
}

/// Takes a length line (`<tag><n>`) and the `n` bytes after it.
///
/// # Parameters
/// - `rest`: the listing; moved past the bytes.
/// - `tag`: the start of the length line.
fn take_sized<'a>(rest: &mut &'a [u8], tag: &[u8]) -> Option<&'a [u8]> {
    let size: usize = std::str::from_utf8(take_line(rest)?.strip_prefix(tag)?)
        .ok()?
        .parse()
        .ok()?;
    if rest.len() < size {
        return None;
    }
    let (body, after) = rest.split_at(size);
    *rest = after;
    Some(body)
}

/// Takes one line (without its `\n`) off the front.
///
/// # Parameters
/// - `rest`: the bytes; moved past the line.
///
/// # Returns
/// The line, or `None` when no whole line is left.
fn take_line<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let end = rest.iter().position(|&b| b == b'\n')?;
    let line = &rest[..end];
    *rest = &rest[end + 1..];
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_file_names_are_checked() {
        assert!(is_id("0a1b2c3d"));
        for bad in ["0a1b2c3", "0a1b2c3d4", "0A1B2C3D", "0a1b2c3g", "../../.."] {
            assert!(!is_id(bad), "{bad}");
        }
        assert!(is_file_name("shot.png"));
        assert!(is_file_name("报告-1.pdf"));
        for bad in ["", ".hidden", "..", "a/b", "a\\b", "a\nb"] {
            assert!(!is_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_listing_is_read_with_its_lengths() {
        let mut answer = b"DOGR-CLIP 1\n/home/x/.dogr/clipboard\n".to_vec();
        answer.extend_from_slice(b"I 0a1b2c3d\nJ 2\n{}T 7\nline\nI ");
        answer.extend_from_slice(b"I 00000000\nJ 3\n{a}T 0\n");
        let listing = parse_listing(&answer, false).unwrap();
        assert_eq!(listing.root, "/home/x/.dogr/clipboard");
        assert_eq!(listing.records.len(), 2);
        // A text may hold newlines and anything else: its length says where it ends.
        assert_eq!(listing.records[0].text, b"line\nI ");
        assert_eq!(listing.records[1].meta, b"{a}");
        assert!(listing.records[1].text.is_empty());
        // A listing with no folder yet is empty, not an error.
        let empty = parse_listing(b"DOGR-CLIP 1\n/home/x/.dogr/clipboard\n", false).unwrap();
        assert!(empty.records.is_empty());
        // Something else is never read as items.
        assert!(parse_listing(b"hello\n", false).is_err());
        // A whole answer that ends in the middle of an item is damaged; a cut one keeps the items before.
        let half = b"DOGR-CLIP 1\n/r\nI 0a1b2c3d\nJ 2\n{}T 9\nabc";
        assert!(parse_listing(half, false).is_err());
        let kept = parse_listing(half, true).unwrap();
        assert!(kept.records.is_empty() && kept.cut);
    }

    /// Runs a script on this computer with a scratch `HOME`, the way the machine's own `sh` would.
    ///
    /// # Parameters
    /// - `home`: the scratch home folder.
    /// - `argv`: the program and its arguments.
    /// - `input`: the standard input.
    #[cfg(unix)]
    fn run(home: &std::path::Path, argv: &[String], input: &[u8]) -> (i32, Vec<u8>) {
        use std::io::Write;
        let mut child = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env("HOME", home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // A script that refuses ends without reading its input, and may be gone before all of it is written.
        if let Err(problem) = child.stdin.take().unwrap().write_all(input) {
            assert_eq!(problem.kind(), std::io::ErrorKind::BrokenPipe);
        }
        let out = child.wait_with_output().unwrap();
        (out.status.code().unwrap_or(-1), out.stdout)
    }

    #[cfg(unix)]
    #[test]
    fn the_scripts_keep_an_item_on_the_machine() {
        let home = std::env::temp_dir().join(format!("dogr-clip-{} home", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let root = home.join(FOLDER);
        let id = "0a1b2c3d";
        // An empty clipboard lists its folder and nothing else.
        let (code, out) = run(&home, &script(LIST_SCRIPT, &[]), b"");
        assert_eq!(code, 0);
        let listing = parse_listing(&out, false).unwrap();
        assert_eq!(listing.root, root.to_str().unwrap());
        assert!(listing.records.is_empty());
        // The text, the details and an attachment are written; an attachment is never written over.
        assert_eq!(
            run(
                &home,
                &write_argv(id, "text.txt", false, true),
                b"see $(x)\n"
            )
            .0,
            0
        );
        assert_eq!(
            run(
                &home,
                &write_argv(id, "item.json", false, true),
                b"{\"t\":1}"
            )
            .0,
            0
        );
        assert_eq!(
            run(&home, &write_argv(id, "files/a b.png", true, true), b"PNG").0,
            0
        );
        assert_eq!(
            run(&home, &write_argv(id, "files/a b.png", true, true), b"new").0,
            6
        );
        assert_eq!(
            std::fs::read(root.join(id).join("files/a b.png")).unwrap(),
            b"PNG"
        );
        // An empty text never reads the input.
        assert_eq!(
            run(&home, &write_argv(id, "text.txt", false, false), b"").0,
            0
        );
        assert_eq!(std::fs::read(root.join(id).join("text.txt")).unwrap(), b"");
        assert_eq!(
            run(
                &home,
                &write_argv(id, "text.txt", false, true),
                b"see $(x)\n"
            )
            .0,
            0
        );
        // Names that leave the item, and an id that is not one, are refused.
        for (bad_id, file) in [
            (id, "../x"),
            (id, "files/../../x"),
            (id, "files/.hidden"),
            (id, "other.txt"),
            ("../../..", "text.txt"),
        ] {
            assert_eq!(
                run(&home, &write_argv(bad_id, file, false, true), b"x").0,
                2,
                "{file}"
            );
        }
        // A folder that is not an item is not listed.
        std::fs::create_dir_all(root.join("notes")).unwrap();
        let (_, out) = run(&home, &script(LIST_SCRIPT, &[]), b"");
        let listing = parse_listing(&out, false).unwrap();
        assert_eq!(
            listing.records,
            vec![Record {
                id: id.to_owned(),
                meta: b"{\"t\":1}".to_vec(),
                text: b"see $(x)\n".to_vec(),
            }]
        );
        // One attachment goes (a name with a folder part is skipped), then the whole item.
        let args = |names: &[&str]| {
            let mut args = vec![id.to_owned()];
            args.extend(names.iter().map(|n| (*n).to_owned()));
            script(REMOVE_SCRIPT, &args)
        };
        assert_eq!(run(&home, &args(&["a b.png", "../text.txt"]), b"").0, 0);
        assert!(!root.join(id).join("files/a b.png").exists());
        assert!(root.join(id).join("text.txt").exists());
        assert_eq!(run(&home, &args(&[]), b"").0, 0);
        assert!(!root.join(id).exists());
        assert!(root.join("notes").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
