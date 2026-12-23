//! Where the session files of a pane are: this computer's disk, or the machine the pane runs on, which is asked through
//! programs that run there (`machine.exec`). See `docs/design.md`, "Conversation panel".
//!
//! A session of another machine is filtered there before it is sent. About nine tenths of a session are tool calls, tool
//! output, system prompts and compaction summaries, of which the conversation needs only the place in the tree, so such
//! a line is cut down to that. The filter leaves a line as it is whenever it does not know its shape: a new format of pi
//! costs bytes, never words.
//!
//! The scripts are constants of this file on purpose: Rust turns the line ends of its sources into `\n`, so they reach the
//! other machine's shell the same way from a Windows build. They need `sh`, `awk`, `dd`, `head`, `wc`, `tr`, `ls` and
//! `date`; a Windows machine has none of that and gets no conversation (see [`is_windows_path`]).
// TEST:session_files::tests (this file)
use crate::backend::Handle;
use crate::conversation::{self, Listed, Reader};
use dogr_hc::exec::{ExecResult, exec};
use dogr_shell::ScopedMachineId;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

/// How long the machine may take for one program before the backend ends it.
const CALL_LIMIT: Duration = Duration::from_secs(20);

/// About how many bytes of filtered text one call brings back. A session is read in as many calls as it takes, so a long
/// one does not hold up the connection that carries the terminals.
pub const PIECE: usize = 1 << 20;

/// How many bytes at the end of a long session are fetched first, so that its newest turns are on show while the rest is on
/// its way; a shorter session comes whole in that one call. What one call brings back stays under the 8 MiB an `exec` keeps.
pub const REACH: u64 = 4 << 20;

/// The longest path or folder that is sent (a longer text is no path anyone wrote).
const MAX_TEXT: usize = 4096;

/// The exit code of a script whose file is not there.
const NOT_THERE: i32 = 3;

/// Prints the size of the session file `$1`, then its whole lines from byte `$2` on, filtered, up to about `$3` bytes of
/// them, then `#` and how many bytes of the file those lines were. A line whose end is not written yet is left for the
/// next call.
///
/// With a `$4` above 0 and a file that is longer than that, it starts near the end instead: `$4` bytes before it, after
/// the first line end found there (the start of a line is not known before it). The bytes counted then are those from
/// there, which the caller does not use.
///
/// What the filter cuts, and what it keeps of it (checked against 2810 real sessions, 4.4 GB, which came down to 5.6 %
/// without any difference in what the panel reads from them):
/// - tool output, system prompts and the other messages that are nobody's words: the place in the tree;
/// - an answer that only goes on to call a tool: the place and that the agent went on;
/// - entries of extensions (their `id` and `parentId` come last): the place;
/// - compaction summaries: the place and the first entry kept;
/// - the data of the pictures of a question: the pictures are still counted.
const PIECE_SCRIPT: &str = r##"f=$1
[ -f "$f" ] || exit 3
size=$(wc -c < "$f") || exit 1
size=$((size + 0))
printf '%s\n' "$size"
from=$2 skip=0
# A first look at a long file starts one byte before its last $4: what is left of the line it lands in is dropped.
if [ "$4" -gt 0 ] && [ "$size" -gt "$4" ]; then from=$((size - $4 - 1)) skip=1; fi
[ "$from" -lt "$size" ] || exit 0
# Past what was taken in before: whole blocks, then the rest in one read, both of which leave the file's position there.
# (BSD `tail -c +N` copies one byte at a time: 18 s for 200 MB on an Intel Mac.)
{
  [ "$((from / 1048576))" -gt 0 ] && dd bs=1048576 count="$((from / 1048576))" >/dev/null 2>&1
  [ "$((from % 1048576))" -gt 0 ] && dd bs="$((from % 1048576))" count=1 >/dev/null 2>&1
  head -c "$((size - from))"
} < "$f" | LC_ALL=C awk -v avail="$((size - from))" -v budget="$3" -v skip="$skip" '
function slim(s,    top, rest, n, part, i, out, t) {
  top = substr(s, 1, 400)
  if (match(top, /^[{]"type":"message","id":"[^"\\]*","parentId":("[^"\\]*"|null),/)) {
    n = RLENGTH
    rest = substr(top, n + 1)
    if (!match(rest, /^"timestamp":"[^"\\]*","message":[{]"role":"[A-Za-z]+"/)) return s
    rest = substr(rest, 1, RLENGTH - 1)
    if (rest ~ /"role":"user$/) {
      if (index(s, "\"data\":\"") == 0) return s
      i = split(s, part, "\"data\":\"")
      out = part[1]
      for (n = 2; n <= i; n++) out = out "\"data\":\"" substr(part[n], index(part[n], "\""))
      return out
    }
    if (rest ~ /"role":"assistant$/) {
      if (index(s, "\"type\":\"toolCall\"") == 0) return s
      i = split(s, part, "\"stopReason\":\"")
      if (i < 2 || index(part[i], "toolUse\"") != 1) return s
      return substr(s, 1, n - 1) ",\"message\":{\"role\":\"assistant\",\"stopReason\":\"toolUse\"}}"
    }
    return substr(s, 1, n - 1) "}"
  }
  if (match(top, /^[{]"type":"compaction","id":"[^"\\]*","parentId":("[^"\\]*"|null),/)) {
    n = RLENGTH
    i = split(s, part, "\"firstKeptEntryId\":\"")
    if (i < 2) return s
    return substr(s, 1, n - 1) ",\"firstKeptEntryId\":\"" substr(part[i], 1, index(part[i], "\"") - 1) "\"}"
  }
  if (index(top, "{\"type\":\"custom\",") == 1 || index(top, "{\"type\":\"custom_message\",") == 1) {
    t = substr(s, length(s) - 199)
    if (match(t, /,"id":"[^"\\]*","parentId":("[^"\\]*"|null),"timestamp":"[^"\\]*"[}]$/))
      return "{\"type\":\"custom\"" substr(t, RSTART)
  }
  return s
}
{
  n = length($0) + 1
  if (used + n > avail) exit
  used += n
  if (skip) { skip = 0; next }
  line = $0
  if (n > 300) line = slim(line)
  print line
  out += length(line) + 1
  if (out >= budget || used >= 67108864) exit
}
END { printf "#%.0f\n", used }
'
"##;

/// Lists pi's sessions of the folder `$1` (which may start with `~`): `=` and the folder with every link resolved, `=` and
/// the folder as given, then for every session `@`, the second it was last written, its path, and the lines of its start
/// that can name it.
const LIST_SCRIPT: &str = r##"h=${HOME:-}
case "$1" in
  "~") d=$h ;;
  "~/"*) d=$h/${1#??} ;;
  *) d=$1 ;;
esac
real=$(cd "$d" 2>/dev/null && pwd -P) || real=$d
printf '=%s\n=%s\n' "$real" "$d"
name() { printf '%s' "${1#/}" | tr '/\\:' '---'; }
a=$h/.pi/agent/sessions/--$(name "$real")--
b=$h/.pi/agent/sessions/--$(name "$d")--
[ "$a" = "$b" ] && b=
{ ls -t "$a"/*.jsonl; [ -n "$b" ] && ls -t "$b"/*.jsonl; } 2>/dev/null | head -n 60 | while IFS= read -r f; do
  [ -f "$f" ] || continue
  printf '@%s %s\n' "$(date -r "$f" +%s)" "$f"
  head -c 2097152 "$f" | LC_ALL=C awk '
    NR == 1 { print; next }
    index($0, "{\"type\":\"session_info\",") == 1 { print; next }
    index($0, "{\"type\":\"message\",") == 1 && index(substr($0, 1, 300), "\"message\":{\"role\":\"user\"") { print; if (++u == 3) exit }
  '
done
exit 0
"##;

/// Prints the path of the session pi reported: `$1` is its id or file, `$2` the command's folder, `$3` and `$4` the folder
/// of the sessions and pi's own folder when they are not the usual ones (empty otherwise).
const FIND_SCRIPT: &str = r##"h=${HOME:-}
s=$1 cwd=$2 sdir=$3 adir=$4
at() {
  case "$1" in
    /*) printf '%s' "$1" ;;
    *) if [ -n "$cwd" ]; then printf '%s/%s' "$cwd" "$1"; else printf '%s' "$1"; fi ;;
  esac
}
name() { printf '%s' "${1#/}" | tr '/\\:' '---'; }
case "$s" in
  */*|*\\*)
    f=$(at "$s")
    [ -f "$f" ] || exit 3
    printf '%s' "$f"
    exit 0 ;;
esac
if [ -n "$sdir" ]; then
  dir=$(at "$sdir")
elif [ -n "$adir" ]; then
  [ -n "$cwd" ] || exit 3
  dir=$(at "$adir")/sessions/--$(name "$cwd")--
else
  [ -n "$cwd" ] || exit 3
  dir=$h/.pi/agent/sessions/--$(name "$cwd")--
fi
for f in "$dir"/*_"$s".jsonl; do
  [ -f "$f" ] && { printf '%s' "$f"; exit 0; }
done
exit 3
"##;

/// Runs a program on the machine that has the session files.
pub trait Run: Send + Sync {
    /// Runs one program and waits for it. It blocks, so call it in the background.
    ///
    /// # Parameters
    /// - `argv`: the program and its arguments.
    ///
    /// # Returns
    /// What it wrote; `None` when it ended with [`NOT_THERE`]; an error when the machine could not be asked or did not
    /// give a whole answer.
    fn run(&self, argv: &[String]) -> Result<Option<Vec<u8>>, String>;

    /// Goes on over another connection to the same machine (after a reconnect).
    ///
    /// # Parameters
    /// - `handle`: the connection.
    fn renew(&self, _handle: Handle) {}
}

impl std::fmt::Debug for dyn Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a machine")
    }
}

/// A machine reached through its backend's `exec`.
pub struct OnMachine {
    /// The connection that owns the machine; replaced after a reconnect.
    handle: RwLock<Handle>,
    /// The machine.
    machine: ScopedMachineId,
}

impl OnMachine {
    /// The machine of a pane.
    ///
    /// # Parameters
    /// - `handle`: its connection (one that answers `exec`).
    /// - `machine`: the machine.
    pub fn new(handle: Handle, machine: ScopedMachineId) -> Self {
        Self {
            handle: RwLock::new(handle),
            machine,
        }
    }
}

impl Run for OnMachine {
    fn run(&self, argv: &[String]) -> Result<Option<Vec<u8>>, String> {
        let handle = Arc::clone(&self.handle.read().unwrap_or_else(PoisonError::into_inner));
        let done = exec(handle.as_ref(), &self.machine, argv, None, CALL_LIMIT)
            .map_err(|why| why.to_string())?;
        answer(&done)
    }

    fn renew(&self, handle: Handle) {
        if Arc::ptr_eq(
            &self.handle.read().unwrap_or_else(PoisonError::into_inner),
            &handle,
        ) {
            return;
        }
        let mut now = self.handle.write().unwrap_or_else(PoisonError::into_inner);
        *now = handle;
    }
}

/// Reads how a program ended.
///
/// # Parameters
/// - `done`: what the program did.
///
/// # Returns
/// As [`Run::run`].
// TEST:session_files::tests[only_a_whole_answer_counts]
fn answer(done: &ExecResult) -> Result<Option<Vec<u8>>, String> {
    if done.timed_out {
        return Err("the machine took too long".to_owned());
    }
    if done.code == Some(NOT_THERE) {
        return Ok(None);
    }
    if !done.success() {
        return Err("the program failed on the machine".to_owned());
    }
    // A cut answer would be taken for a shorter file.
    if done.truncated {
        return Err("the answer was cut".to_owned());
    }
    done.stdout_bytes()
        .map(Some)
        .ok_or_else(|| "the answer was damaged".to_owned())
}

/// The arguments of `sh` for one of the scripts.
///
/// # Parameters
/// - `script`: the script.
/// - `args`: its arguments, passed as `$1`, `$2`, ..., so nothing of them is ever taken for a command.
///
/// # Returns
/// The program and its arguments, or an error for an argument that is too long to be a path.
fn argv(script: &str, args: &[&str]) -> Result<Vec<String>, String> {
    if args.iter().any(|arg| arg.len() > MAX_TEXT) {
        return Err("the path is too long".to_owned());
    }
    let mut argv: Vec<String> = ["sh", "-c", script, "dogr-session"]
        .map(str::to_owned)
        .into();
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    Ok(argv)
}

/// A part of a session file of another machine.
#[derive(Debug, PartialEq, Eq)]
pub struct Piece {
    /// How many bytes the file has there.
    pub size: u64,
    /// How many bytes of the file, from where it was asked, the lines stand for.
    pub used: u64,
    /// The whole lines, filtered, each with its line end.
    pub lines: Vec<u8>,
}

/// Fetches the next part of a session file.
///
/// # Parameters
/// - `run`: the machine.
/// - `path`: the file there.
/// - `offset`: how many of its bytes were taken in already.
/// - `budget`: about how many bytes of filtered lines to bring.
///
/// # Returns
/// The part; a file that is shorter than `offset` gives only its size.
// TEST:session_files::tests[a_session_over_there_reads_like_one_here, a_line_being_written_waits]
pub fn piece(run: &dyn Run, path: &str, offset: u64, budget: usize) -> Result<Piece, String> {
    fetch(run, path, offset, budget as u64, 0)
}

/// Fetches the end of a session file: its newest whole lines.
///
/// # Parameters
/// - `run`: the machine.
/// - `path`: the file there.
/// - `reach`: how many bytes at the end of the file to look at.
///
/// # Returns
/// The part. A file of at most `reach` bytes comes whole, as the first part of it; of a longer one (`size > reach`) only
/// `lines` mean something.
// TEST:session_files::tests[a_long_session_shows_its_end_first]
pub fn newest(run: &dyn Run, path: &str, reach: u64) -> Result<Piece, String> {
    // The filter only shortens lines, so this budget never ends the part before the end of the file.
    fetch(run, path, 0, reach.saturating_mul(2), reach)
}

/// Runs [`PIECE_SCRIPT`].
///
/// # Parameters
/// - `run`, `path`: the machine and the file there.
/// - `offset`, `budget`: as for [`piece`].
/// - `reach`: 0, or as for [`newest`].
fn fetch(run: &dyn Run, path: &str, offset: u64, budget: u64, reach: u64) -> Result<Piece, String> {
    let argv = argv(
        PIECE_SCRIPT,
        &[
            path,
            &offset.to_string(),
            &budget.to_string(),
            &reach.to_string(),
        ],
    )?;
    let out = run.run(&argv)?.ok_or("no such file")?;
    piece_of(&out).ok_or_else(|| "the answer was damaged".to_owned())
}

/// Reads what [`PIECE_SCRIPT`] printed.
///
/// # Parameters
/// - `out`: the output.
// TEST:session_files::tests[a_piece_is_read_from_its_answer]
fn piece_of(out: &[u8]) -> Option<Piece> {
    let number = |text: &[u8]| std::str::from_utf8(text).ok()?.parse::<u64>().ok();
    let end = out.iter().position(|byte| *byte == b'\n')?;
    let size = number(&out[..end])?;
    let rest = &out[end + 1..];
    if rest.is_empty() {
        return Some(Piece {
            size,
            used: 0,
            lines: Vec::new(),
        });
    }
    let body = rest.strip_suffix(b"\n")?;
    let at = body
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let used = number(body[at..].strip_prefix(b"#")?)?;
    Some(Piece {
        size,
        used,
        lines: body[..at].to_vec(),
    })
}

/// Reads what [`LIST_SCRIPT`] printed into the list to choose from, with the rules of [`conversation::sessions`]: newest
/// first, at most [`conversation::MAX_LISTED`], only the sessions whose header names this folder.
///
/// # Parameters
/// - `out`: the output.
// TEST:session_files::tests[sessions_over_there_are_listed_like_those_here]
fn listed_of(out: &[u8]) -> Option<Vec<Listed>> {
    let mut lines = out.split_inclusive(|byte| *byte == b'\n');
    let mut folder = || {
        let line = lines.next()?.strip_prefix(b"=")?;
        Some(
            String::from_utf8_lossy(line)
                .trim_end_matches('\n')
                .to_owned(),
        )
    };
    let (real, given) = (folder()?, folder()?);
    // Each session's path, time and the lines of its start.
    let mut found: Vec<(String, u64, Vec<u8>)> = Vec::new();
    for line in lines {
        if let Some(head) = line.strip_prefix(b"@") {
            let head = String::from_utf8_lossy(head);
            let (seconds, path) = head.trim_end_matches('\n').split_once(' ')?;
            let modified_ms = seconds.parse::<u64>().ok()?.saturating_mul(1000);
            found.push((path.to_owned(), modified_ms, Vec::new()));
        } else if let Some((.., head)) = found.last_mut() {
            head.extend_from_slice(line);
        }
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    Some(
        found
            .into_iter()
            .filter_map(|(path, modified_ms, head)| {
                let (cwd, title) = conversation::head_from(Cursor::new(head))?;
                let same = |other: &str| {
                    cwd.as_deref()
                        .is_none_or(|cwd| Path::new(cwd) == Path::new(other))
                };
                (same(&real) || same(&given)).then(|| Listed {
                    path: PathBuf::from(path),
                    modified_ms,
                    title,
                })
            })
            .take(conversation::MAX_LISTED)
            .collect(),
    )
}

/// Whether a folder is written the way Windows writes one: the scripts cannot run on such a machine.
///
/// # Parameters
/// - `folder`: the folder as the core reports it.
// TEST:session_files::tests[a_windows_folder_is_told_apart]
pub fn is_windows_path(folder: &str) -> bool {
    let bytes = folder.as_bytes();
    folder.starts_with('\\')
        || (bytes.len() > 1 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

/// What a report named and where it was found.
type Found = (Option<String>, BTreeMap<String, String>, PathBuf);

/// Where the session files of a pane are.
#[derive(Clone)]
pub enum Files {
    /// This computer's disk; the person's home folder.
    Here(PathBuf),
    /// The pane's own machine.
    There {
        /// Asks the machine.
        run: Arc<dyn Run>,
        /// The last reported session that was found, so that the same report is not looked for again.
        found: Arc<Mutex<Option<Found>>>,
    },
}

impl Files {
    /// The files of another machine.
    ///
    /// # Parameters
    /// - `run`: the machine.
    pub fn there(run: Arc<dyn Run>) -> Files {
        Files::There {
            run,
            found: Arc::default(),
        }
    }

    /// Whether the files are on another machine.
    pub fn is_remote(&self) -> bool {
        matches!(self, Files::There { .. })
    }

    /// Goes on over another connection to the same machine; nothing to do for this computer.
    ///
    /// # Parameters
    /// - `handle`: the connection.
    pub fn renew(&self, handle: Handle) {
        if let Files::There { run, .. } = self {
            run.renew(handle);
        }
    }

    /// The sessions pi has for a working folder. It blocks, so call it in the background.
    ///
    /// # Parameters
    /// - `folder`: the working folder of the pane (on another machine it may start with `~`).
    ///
    /// # Returns
    /// The list, newest first; an error when another machine could not be asked.
    // TEST:session_files::tests[sessions_over_there_are_listed_like_those_here]
    pub fn list(&self, folder: &Path) -> Result<Vec<Listed>, String> {
        match self {
            Files::Here(home) => Ok(conversation::sessions(home, folder)),
            Files::There { run, .. } => {
                let argv = argv(LIST_SCRIPT, &[&folder.to_string_lossy()])?;
                let out = run.run(&argv)?.ok_or("no such folder")?;
                listed_of(&out).ok_or_else(|| "the answer was damaged".to_owned())
            }
        }
    }

    /// The session file an agent's own report names. It blocks, so call it in the background.
    ///
    /// # Parameters
    /// - `cwd`: the folder of the reported command, when it is known.
    /// - `values`: the reported arguments, by the names of [`conversation::SESSION_ARGS`].
    ///
    /// # Returns
    /// The file; `None` when the report names no session, its file is not there, or the machine could not be asked.
    // TEST:session_files::tests[a_report_is_found_over_there_like_here]
    pub fn reported(
        &self,
        cwd: Option<&str>,
        values: &BTreeMap<String, String>,
    ) -> Option<PathBuf> {
        let (run, found) = match self {
            Files::Here(home) => {
                return conversation::reported_file(home, cwd.map(Path::new), values);
            }
            Files::There { run, found } => (run, found),
        };
        let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((was_cwd, was_values, path)) = found.as_ref()
            && was_cwd.as_deref() == cwd
            && was_values == values
        {
            return Some(path.clone());
        }
        let [session, sessions, agent] =
            conversation::SESSION_ARGS.map(|name| values.get(name).map_or("", String::as_str));
        if session.is_empty() {
            return None;
        }
        let argv = argv(
            FIND_SCRIPT,
            &[session, cwd.unwrap_or_default(), sessions, agent],
        )
        .ok()?;
        let out = run.run(&argv).ok()??;
        let path = PathBuf::from(String::from_utf8(out).ok()?);
        *found = Some((cwd.map(str::to_owned), values.clone(), path.clone()));
        Some(path)
    }

    /// A reader of one of the session files.
    ///
    /// # Parameters
    /// - `path`: the file, as [`Self::list`] or [`Self::reported`] gave it.
    pub fn reader(&self, path: PathBuf) -> Reader {
        match self {
            Files::Here(_) => Reader::new(path),
            Files::There { run, .. } => Reader::there(path, Arc::clone(run)),
        }
    }
}

/// Runs the scripts on this computer, as another machine would, with a scratch `HOME`: for the tests of this crate.
#[cfg(all(test, unix))]
pub(crate) struct Sh(pub PathBuf);

#[cfg(all(test, unix))]
impl Run for Sh {
    fn run(&self, argv: &[String]) -> Result<Option<Vec<u8>>, String> {
        let out = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .env("HOME", &self.0)
            .output()
            .map_err(|why| why.to_string())?;
        match out.status.code() {
            Some(0) => Ok(Some(out.stdout)),
            Some(NOT_THERE) => Ok(None),
            code => Err(format!("exit {code:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An outcome of a program that ended well with `stdout`.
    fn outcome(stdout: &str) -> ExecResult {
        ExecResult {
            code: Some(0),
            stdout: stdout.to_owned(),
            ..ExecResult::default()
        }
    }

    #[test]
    fn only_a_whole_answer_counts() {
        assert_eq!(answer(&outcome("ok")), Ok(Some(b"ok".to_vec())));
        let missing = ExecResult {
            code: Some(NOT_THERE),
            ..outcome("")
        };
        assert_eq!(answer(&missing), Ok(None));
        for broken in [
            ExecResult {
                code: Some(1),
                ..outcome("")
            },
            ExecResult {
                code: None,
                timed_out: true,
                ..outcome("")
            },
            ExecResult {
                truncated: true,
                ..outcome("half")
            },
        ] {
            assert!(answer(&broken).is_err(), "{broken:?}");
        }
    }

    #[test]
    fn a_piece_is_read_from_its_answer() {
        let piece = |size, used, lines: &str| Piece {
            size,
            used,
            lines: lines.as_bytes().to_vec(),
        };
        assert_eq!(piece_of(b"7\n"), Some(piece(7, 0, "")));
        // Nothing whole yet.
        assert_eq!(piece_of(b"7\n#0\n"), Some(piece(7, 0, "")));
        // The lines keep their ends; one that starts with `#` is not the count.
        assert_eq!(piece_of(b"9\n#a\nbc\n#6\n"), Some(piece(9, 6, "#a\nbc\n")));
        for damaged in [&b""[..], b"x\n", b"9\nabc\n", b"9\n#3", b"9\nabc\n#x\n"] {
            assert_eq!(piece_of(damaged), None, "{damaged:?}");
        }
    }

    #[test]
    fn a_windows_folder_is_told_apart() {
        for windows in ["C:\\Users\\a", "d:/work", "\\\\server\\share"] {
            assert!(is_windows_path(windows), "{windows}");
        }
        for unix in ["/home/a", "~/work", "~", "/c:/x", ""] {
            assert!(!is_windows_path(unix), "{unix}");
        }
    }

    /// The tests that run the scripts with this computer's `sh`, as the other machine would.
    #[cfg(unix)]
    mod scripts {
        use super::super::*;
        use crate::conversation::{Block, Kind, sessions_folder};
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};

        /// A scratch folder that is removed at the end of a test.
        struct Scratch(PathBuf);

        impl Scratch {
            /// Makes an empty folder; `name` tells the tests of one process apart.
            fn new(name: &str) -> Scratch {
                let dir = std::env::temp_dir()
                    .join(format!("dogr-session-files-{name}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                Scratch(std::fs::canonicalize(dir).unwrap())
            }
        }

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        /// A message line as pi writes it (the order of the keys matters to the filter).
        fn message(id: &str, parent: &str, body: &str) -> String {
            let parent = if parent.is_empty() {
                "null".to_owned()
            } else {
                format!("\"{parent}\"")
            };
            format!(
                "{{\"type\":\"message\",\"id\":\"{id}\",\"parentId\":{parent},\"timestamp\":\"2026-12-23T00:00:00.000Z\",\"message\":{body}}}\n"
            )
        }

        /// A made-up session with everything the filter looks at, `long` letters of bulk in each part it cuts.
        fn session(folder: &str, long: usize) -> Vec<String> {
            let bulk = "z".repeat(long);
            let folder = serde_json::to_string(folder).unwrap();
            vec![
                format!(
                    "{{\"type\":\"session\",\"version\":3,\"id\":\"s\",\"timestamp\":\"t\",\"cwd\":{folder}}}\n"
                ),
                message(
                    "0",
                    "",
                    &format!("{{\"role\":\"system\",\"content\":\"{bulk}\"}}"),
                ),
                message(
                    "1",
                    "0",
                    &format!(
                        "{{\"role\":\"user\",\"content\":[{{\"type\":\"text\",\"text\":\"Question one, 中文 {bulk}\"}},{{\"type\":\"image\",\"data\":\"{bulk}\",\"mimeType\":\"image/png\"}}],\"timestamp\":1}}"
                    ),
                ),
                message(
                    "2",
                    "1",
                    &format!(
                        "{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"Looking {bulk}\"}},{{\"type\":\"toolCall\",\"id\":\"c\",\"name\":\"read\",\"arguments\":{{}}}}],\"stopReason\":\"toolUse\",\"timestamp\":2}}"
                    ),
                ),
                message(
                    "3",
                    "2",
                    &format!(
                        "{{\"role\":\"toolResult\",\"content\":[{{\"type\":\"text\",\"text\":\"{bulk}\"}}]}}"
                    ),
                ),
                // An extension's entry: its ids come last.
                format!(
                    "{{\"type\":\"custom\",\"customType\":\"x\",\"data\":{{\"id\":\"no\",\"text\":\"{bulk}\"}},\"id\":\"4\",\"parentId\":\"3\",\"timestamp\":\"t\"}}\n"
                ),
                message(
                    "5",
                    "4",
                    &format!(
                        "{{\"role\":\"assistant\",\"content\":[{{\"type\":\"thinking\",\"thinking\":\"t\"}},{{\"type\":\"text\",\"text\":\"Answer one {bulk}\"}}],\"stopReason\":\"stop\",\"timestamp\":3}}"
                    ),
                ),
                format!(
                    "{{\"type\":\"compaction\",\"id\":\"6\",\"parentId\":\"5\",\"timestamp\":\"t\",\"summary\":\"{bulk}\",\"firstKeptEntryId\":\"5\",\"tokensBefore\":9}}\n"
                ),
                message(
                    "7",
                    "6",
                    "{\"role\":\"user\",\"content\":\"Question two\",\"timestamp\":4}",
                ),
                message(
                    "8",
                    "7",
                    "{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"Half\"}],\"stopReason\":\"aborted\",\"timestamp\":5}",
                ),
                // A shape the filter does not know is left as it is.
                format!(
                    "{{\"id\":\"9\",\"parentId\":\"8\",\"type\":\"label\",\"label\":\"{bulk}\"}}\n"
                ),
            ]
        }

        /// Reads a file here, whole.
        fn here(path: &Path) -> Vec<Block> {
            let mut reader = Reader::new(path.to_owned());
            reader.poll().unwrap();
            reader.blocks()
        }

        /// Reads on in parts until nothing is left; the number of calls.
        fn fetch(reader: &mut Reader, run: &dyn Run, budget: usize) -> usize {
            let mut calls = 0;
            loop {
                reader.poll_there(run, budget).unwrap();
                calls += 1;
                if !reader.more() {
                    return calls;
                }
                assert!(calls < 100, "it does not end");
            }
        }

        #[test]
        fn a_session_over_there_reads_like_one_here() {
            let scratch = Scratch::new("parts");
            // A quote and a space in the name: the path is an argument, never a part of the script.
            let path = scratch.0.join("it's a.jsonl");
            let lines = session("/p", 5000);
            std::fs::write(&path, lines.concat()).unwrap();
            let run = Sh(scratch.0.clone());
            // Front to back: a first look from the end would bring so short a file whole.
            let mut reader = Reader::there(path.clone(), Arc::new(Sh(scratch.0.clone())));
            reader.set_reach(0);
            assert!(fetch(&mut reader, &run, 2000) > 2, "it came in parts");
            let expected = here(&path);
            assert_eq!(expected.len(), 5, "{expected:?}");
            assert_eq!(reader.blocks(), expected);
            // The bulk of what nobody said stayed there.
            let filtered = piece(&run, &path.to_string_lossy(), 0, PIECE).unwrap();
            assert_eq!(filtered.used, filtered.size);
            // Two questions, two answers, the picture cut and the line of an unknown shape are about 5 × 5000.
            assert!(filtered.lines.len() < 21_000, "{}", filtered.lines.len());
            assert!(filtered.size > 40_000);

            // Parts that start beyond the first mebibyte are reached the other way.
            std::fs::write(&path, session("/p", 300_000).concat()).unwrap();
            let mut reader = Reader::there(path.clone(), Arc::new(Sh(scratch.0.clone())));
            reader.set_reach(0);
            assert!(fetch(&mut reader, &run, 2000) > 2);
            assert_eq!(reader.blocks(), here(&path));
        }

        /// A made-up session of `turns` questions and answers, one after the other; the lines after the header alternate.
        fn turns(turns: usize) -> Vec<String> {
            let mut lines = vec![session("/p", 1).swap_remove(0)];
            let mut parent = String::new();
            for turn in 0..turns {
                let (question, answer) = (format!("q{turn}"), format!("a{turn}"));
                lines.extend(exchange(&question, &parent, &answer, turn));
                parent = answer;
            }
            lines
        }

        /// One question and its answer as pi writes them, after the entry `parent`.
        fn exchange(question: &str, parent: &str, answer: &str, number: usize) -> [String; 2] {
            [
                message(
                    question,
                    parent,
                    &format!("{{\"role\":\"user\",\"content\":\"Question {number}\"}}"),
                ),
                message(
                    answer,
                    question,
                    &format!(
                        "{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"Answer {number}\"}}],\"stopReason\":\"stop\"}}"
                    ),
                ),
            ]
        }

        /// What was said, without the marks and pictures: what the newest turns and the whole must agree on.
        fn said(blocks: &[Block]) -> Vec<(Arc<str>, Kind, Arc<str>)> {
            blocks
                .iter()
                .map(|block| {
                    (
                        Arc::clone(&block.entry),
                        block.kind,
                        Arc::clone(&block.text),
                    )
                })
                .collect()
        }

        #[test]
        fn a_long_session_shows_its_end_first() {
            let scratch = Scratch::new("tail");
            let path = scratch.0.join("a.jsonl");
            let run = Sh(scratch.0.clone());
            let reader = |reach: u64| {
                let mut reader = Reader::there(path.clone(), Arc::new(Sh(scratch.0.clone())));
                reader.set_reach(reach);
                reader
            };
            let mut lines = turns(40);
            // The person went back to an early answer and asked anew: the turns after it are of a branch that was left.
            lines.extend(exchange("back", "a2", "again", 99));
            std::fs::write(&path, lines.concat()).unwrap();
            let size = lines.concat().len() as u64;
            let whole = here(&path);
            assert_eq!(whole.len(), 8, "{whole:?}");

            // Wherever the end is cut, what shows first is the end of the whole conversation.
            let newest = lines[lines.len() - 2..].concat().len() as u64;
            for reach in [1, 100, newest - 1, newest, newest + 1, 3000, size - 1, size] {
                let mut reader = reader(reach);
                assert!(reader.poll_there(&run, PIECE).unwrap());
                if reach < size {
                    assert!(reader.partial() && reader.more(), "{reach}");
                    let first = reader.blocks();
                    assert!(first.iter().all(|block| block.mark.is_none()));
                    assert!(said(&whole).ends_with(&said(&first)), "{reach}: {first:?}");
                    fetch(&mut reader, &run, PIECE);
                }
                assert!(!reader.partial() && !reader.more(), "{reach}");
                assert_eq!(reader.blocks(), whole, "{reach}");
            }
            // A cut right at the start of a line keeps that line.
            let mut exact = reader(newest);
            exact.poll_there(&run, PIECE).unwrap();
            assert_eq!(exact.blocks().len(), 2);

            // A last line longer than what is looked at gives nothing to show yet.
            let mut none = reader(10);
            none.poll_there(&run, PIECE).unwrap();
            assert!(none.partial() && none.blocks().is_empty());
        }

        #[test]
        fn a_file_that_changes_while_its_front_is_fetched_is_read_as_it_is_then() {
            let scratch = Scratch::new("changing");
            let path = scratch.0.join("a.jsonl");
            let run = Sh(scratch.0.clone());
            std::fs::write(&path, turns(30).concat()).unwrap();
            let mut reader = Reader::there(path.clone(), Arc::new(Sh(scratch.0.clone())));
            reader.set_reach(500);
            reader.poll_there(&run, 1000).unwrap();
            reader.poll_there(&run, 1000).unwrap();
            assert!(reader.partial() && reader.more());
            let newest = reader.blocks();

            // The file is gone (or the machine cannot be asked): what is on show stays.
            let aside = scratch.0.join("aside");
            std::fs::rename(&path, &aside).unwrap();
            assert!(reader.poll_there(&run, 1000).is_err());
            assert!(reader.partial() && !reader.more());
            assert_eq!(reader.blocks(), newest);
            std::fs::rename(&aside, &path).unwrap();

            // Written anew and shorter than what was already taken in.
            std::fs::write(&path, turns(1).concat()).unwrap();
            fetch(&mut reader, &run, 1000);
            assert!(!reader.partial());
            assert_eq!(reader.blocks(), here(&path));
        }

        #[test]
        fn a_line_being_written_waits() {
            let scratch = Scratch::new("growing");
            let path = scratch.0.join("a.jsonl");
            let lines = session("/p", 10);
            let (first, last) = lines[8].split_at(30);
            std::fs::write(&path, format!("{}{first}", lines[..8].concat())).unwrap();
            let run = Sh(scratch.0.clone());
            let mut reader = Reader::there(path.clone(), Arc::new(Sh(scratch.0.clone())));
            fetch(&mut reader, &run, PIECE);
            assert_eq!(reader.blocks(), here(&path));
            // Nothing new: no change, and nothing to hurry for.
            assert!(!reader.poll_there(&run, PIECE).unwrap());
            assert!(!reader.more());

            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            write!(file, "{last}").unwrap();
            assert!(reader.poll_there(&run, PIECE).unwrap());
            assert_eq!(reader.blocks(), here(&path));

            // Written anew and shorter: read again from the start.
            std::fs::write(&path, lines[..3].concat()).unwrap();
            assert!(reader.poll_there(&run, PIECE).unwrap());
            assert!(reader.more());
            fetch(&mut reader, &run, PIECE);
            assert_eq!(reader.blocks(), here(&path));

            std::fs::remove_file(&path).unwrap();
            assert!(reader.poll_there(&run, PIECE).is_err());
        }

        #[test]
        fn sessions_over_there_are_listed_like_those_here() {
            let scratch = Scratch::new("list");
            let home = scratch.0.join("home");
            let folder = home.join("work/my app");
            std::fs::create_dir_all(&folder).unwrap();
            let sessions = sessions_folder(&home, &folder);
            std::fs::create_dir_all(&sessions).unwrap();
            let write = |name: &str, cwd: &Path, lines: usize, age: u64| {
                let path = sessions.join(name);
                let session = session(&cwd.to_string_lossy(), 10);
                std::fs::write(&path, session[..lines].concat()).unwrap();
                let file = std::fs::File::options().write(true).open(&path).unwrap();
                let then = std::time::SystemTime::now() - Duration::from_secs(age);
                file.set_modified(then).unwrap();
            };
            write("old.jsonl", &folder, 11, 500);
            write("new.jsonl", &folder, 3, 100);
            write("empty.jsonl", &folder, 1, 300);
            // Another folder whose name encodes to the same sessions folder.
            write("other.jsonl", &home.join("work-my app"), 3, 200);

            let expected: Vec<Listed> = conversation::sessions(&home, &folder)
                .into_iter()
                .map(|mut one| {
                    // The other machine tells whole seconds.
                    one.modified_ms -= one.modified_ms % 1000;
                    one
                })
                .collect();
            assert_eq!(expected.len(), 3);
            let files = Files::there(Arc::new(Sh(home.clone())));
            assert_eq!(files.list(&folder), Ok(expected.clone()));
            // As the core may report a folder of the other machine.
            assert_eq!(files.list(Path::new("~/work/my app")), Ok(expected));
            assert_eq!(files.list(Path::new("~/nothing")), Ok(Vec::new()));
        }

        #[test]
        fn a_report_is_found_over_there_like_here() {
            let scratch = Scratch::new("report");
            let home = scratch.0.join("home");
            let folder = home.join("work");
            std::fs::create_dir_all(&folder).unwrap();
            let sessions = sessions_folder(&home, &folder);
            std::fs::create_dir_all(&sessions).unwrap();
            std::fs::write(sessions.join("2026_made-up.jsonl"), "").unwrap();
            std::fs::create_dir_all(folder.join("kept")).unwrap();
            std::fs::write(folder.join("kept/2026_elsewhere.jsonl"), "").unwrap();
            let agent = scratch.0.join("agent");
            let of_agent = agent.join("sessions").join(sessions.file_name().unwrap());
            std::fs::create_dir_all(&of_agent).unwrap();
            std::fs::write(of_agent.join("2026_theirs.jsonl"), "").unwrap();

            let there = Files::there(Arc::new(Sh(home.clone())));
            let here = Files::Here(home.clone());
            let cwd = folder.to_string_lossy().into_owned();
            let kept = folder.join("kept/2026_elsewhere.jsonl");
            let agent = agent.to_string_lossy().into_owned();
            let cases: [(&[(&str, &str)], bool); 6] = [
                (&[("--session", "made-up")], true),
                (&[("--session", "gone")], false),
                (
                    &[("--session", "elsewhere"), ("--session-dir", "kept")],
                    true,
                ),
                (&[("--session", "theirs"), ("--agent-dir", &agent)], true),
                (&[("--session", kept.to_str().unwrap())], true),
                (&[], false),
            ];
            for (values, found) in cases {
                let values: BTreeMap<String, String> = values
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect();
                let got = there.reported(Some(&cwd), &values);
                assert_eq!(got, here.reported(Some(&cwd), &values), "{values:?}");
                assert_eq!(got.is_some(), found, "{values:?}");
            }
        }

        /// A machine that counts the bytes it sends back.
        struct Counting(Sh, AtomicU64);

        impl Run for Counting {
            fn run(&self, argv: &[String]) -> Result<Option<Vec<u8>>, String> {
                let out = self.0.run(argv)?;
                let bytes = out.as_ref().map_or(0, Vec::len) as u64;
                self.1.fetch_add(bytes, Ordering::Relaxed);
                Ok(out)
            }
        }

        /// Reads every session under `DOGR_SESSIONS_CHECK` both ways and says how many differ, how much would travel and
        /// whether the newest turns shown first are the end of the whole; nothing of their text is printed. For a change of
        /// the filter or of pi's format:
        /// `DOGR_SESSIONS_CHECK=~/.pi/agent/sessions cargo test --release -p dogr-app real_sessions -- --ignored --nocapture`.
        /// `DOGR_REACH` tries another size of the end that is fetched first.
        #[test]
        #[ignore = "reads the person's own sessions"]
        fn real_sessions_read_the_same_both_ways() {
            let Ok(root) = std::env::var("DOGR_SESSIONS_CHECK") else {
                return;
            };
            let run = Counting(Sh(PathBuf::from(&root)), AtomicU64::new(0));
            let (mut files, mut differ, mut size, mut calls) = (0, 0, 0u64, 0);
            let (mut ends, mut wrong_ends, mut empty_ends) = (0, 0, 0);
            let reach = std::env::var("DOGR_REACH")
                .ok()
                .and_then(|reach| reach.parse().ok())
                .unwrap_or(REACH);
            let mut left = vec![PathBuf::from(root)];
            while let Some(dir) = left.pop() {
                for entry in std::fs::read_dir(dir).unwrap().flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        left.push(path);
                        continue;
                    }
                    if path.extension().is_none_or(|end| end != "jsonl") {
                        continue;
                    }
                    let mut reader = Reader::there(path.clone(), Arc::new(Sh(PathBuf::new())));
                    reader.set_reach(reach);
                    reader.poll_there(&run, PIECE).unwrap();
                    calls += 1;
                    let first = reader.partial().then(|| said(&reader.blocks()));
                    if reader.more() {
                        calls += fetch(&mut reader, &run, PIECE);
                    }
                    files += 1;
                    size += std::fs::metadata(&path).unwrap().len();
                    let whole = here(&path);
                    if reader.blocks() != whole {
                        differ += 1;
                        println!("differs: {}", path.display());
                    }
                    if let Some(first) = first {
                        ends += 1;
                        empty_ends += usize::from(first.is_empty());
                        if !said(&whole).ends_with(&first) {
                            wrong_ends += 1;
                            println!("the end differs: {}", path.display());
                        }
                    }
                }
            }
            let sent = run.1.load(Ordering::Relaxed);
            println!(
                "{files} files, {size} bytes there, {sent} sent, {calls} calls, {differ} differ; {ends} shown from the \
                 end first, {wrong_ends} of those wrong, {empty_ends} with nothing to show"
            );
            assert_eq!((differ, wrong_ends), (0, 0));
        }
    }
}
