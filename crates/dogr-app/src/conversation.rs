//! What the person and a coding agent said to each other, read from the agent's own session file: the questions and the
//! final answers, without the thinking, the tool calls and the notes the agent writes between them.
//!
//! Only pi is known so far. Its session is a file of JSON lines in `~/.pi/agent/sessions/--<folder>--/`, to which pi
//! only appends (`docs/session-format.md` of pi). The entries form a tree (`id` and `parentId`): going back to an
//! earlier point (`/tree`) starts a new branch in the same file, and the last entry of the file is where the session
//! stands now. The conversation is therefore the way from that entry back to the root, not the file from top to bottom.
//!
//! Everything here is plain data and file reading; the drawing is in `turn_text.rs` and the panel in
//! `conversation_panel.rs`. A session on another machine is fetched by `session_files.rs`. See `docs/design.md`,
//! "Conversation panel".
// TEST:conversation::tests
use crate::session_files::{self, Run};
use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

/// How much of a session file is read at a time. A session can be hundreds of megabytes (tool output, pictures), of
/// which only the questions and answers are kept, so the file is never held in memory whole.
const CHUNK: usize = 1024 * 1024;

/// How far into a session file its first question is looked for when the sessions of a folder are listed. The system
/// prompt comes before it and can be some hundred kilobytes.
const TITLE_REACH: u64 = 2 * 1024 * 1024;

/// How many sessions of a folder are listed, the newest first.
pub const MAX_LISTED: usize = 30;

/// The most characters of a listed session's title.
const TITLE_CHARS: usize = 160;

/// Whether the conversation of an agent can be read.
///
/// # Parameters
/// - `agent`: the agent's key as the core reports it (`pi`, `claude`, ...).
///
/// # Returns
/// `true` for the agents whose session file this module knows.
// TEST:conversation::tests[only_pi_is_known]
pub fn is_known(agent: &str) -> bool {
    agent == "pi"
}

/// The argument of pi's resume command that names the session: its id, or its file when that is not in the usual folder.
const SESSION: &str = "--session";

/// The argument that names the folder of the sessions when it is not pi's own.
const SESSION_DIR: &str = "--session-dir";

/// The argument that names pi's folder when it is not `~/.pi/agent`.
const AGENT_DIR: &str = "--agent-dir";

/// The arguments of the command an agent reports for its next start (OSC 7577) that tell where its session is. pi reports
/// `pi --session <id>`, with the other two only when they are not the usual ones.
pub const SESSION_ARGS: [&str; 3] = [SESSION, SESSION_DIR, AGENT_DIR];

/// What a block of the conversation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What the person asked, as typed.
    Question,
    /// A final answer of the agent, as Markdown.
    Answer,
    /// The person stopped the agent; the text is empty.
    Stopped,
    /// The answer ended with an error; the text is the agent's own words for it (may be empty).
    Failed,
}

/// One block of the conversation, in the order it was said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The session entry it comes from (a stopped answer gives two blocks of one entry: its text and the stop).
    pub entry: Arc<str>,
    /// What it is.
    pub kind: Kind,
    /// Its text.
    pub text: Arc<str>,
    /// How many pictures the person sent with a question (0 for everything else).
    pub pictures: usize,
    /// Which of the messages that pi marks on its screen this one is, counted from the first one there (1); pi's keys go
    /// from mark to mark. `None` when pi does not mark it (only pictures, a skill without words) or does not show it any
    /// more (it was summed up by a compaction).
    pub mark: Option<usize>,
}

/// What an entry of the session means for the conversation.
#[derive(Debug)]
enum Said {
    /// A question of the person: its text (empty when only pictures were sent) and how many pictures it has.
    Question(Arc<str>, usize),
    /// A final answer.
    Answer(Arc<str>),
    /// An answer the person stopped, with what had been written of it.
    Stopped(Arc<str>),
    /// An answer that ended with an error, with the agent's words for it.
    Failed(Arc<str>),
    /// The agent went on working (a tool call, or an answer with no text): nothing to show, but an error before it is
    /// over (pi tries again by itself).
    Step,
}

/// One entry of the session's tree; an entry that says nothing is kept too, because the way to the root goes through it.
#[derive(Debug)]
struct Entry {
    /// The entry before it, `None` for a root.
    parent: Option<Arc<str>>,
    /// What it says, if anything.
    said: Option<Said>,
    /// Whether pi marks it on its screen as the start of a message (see [`RawMessage::is_marked`]).
    marked: bool,
    /// For a compaction: the first entry pi still shows after it (the compaction itself when it kept none).
    kept: Option<Arc<str>>,
}

/// A session file that is read piece by piece: the first [`Reader::poll`] reads all of it, the later ones only what was
/// appended.
#[derive(Debug)]
pub struct Reader {
    /// The session file.
    path: PathBuf,
    /// How many bytes of it were read.
    offset: u64,
    /// The start of a line whose end has not been written yet.
    partial: Vec<u8>,
    /// Every entry by its id.
    entries: HashMap<Arc<str>, Entry>,
    /// The last entry of the file: where the session stands.
    leaf: Option<Arc<str>>,
    /// How many lines were taken in: names an entry of an old file that has no id.
    lines: u64,
    /// The machine the file is on, `None` for this computer.
    there: Option<Arc<dyn Run>>,
    /// Whether the last look left a part of the file on the other machine.
    more: bool,
    /// How many bytes at the end of a file over there are fetched first; 0 reads from the front only.
    reach: u64,
    /// The newest entries of a long file over there, read from its end and shown until the whole file is in.
    newest: Option<Box<Reader>>,
}

impl Reader {
    /// A reader that has read nothing yet.
    ///
    /// # Parameters
    /// - `path`: the session file.
    pub fn new(path: PathBuf) -> Reader {
        Reader {
            path,
            offset: 0,
            partial: Vec::new(),
            entries: HashMap::new(),
            leaf: None,
            lines: 0,
            there: None,
            more: false,
            reach: 0,
            newest: None,
        }
    }

    /// A reader of a session file on another machine, fetched in parts (see [`session_files::piece`]).
    ///
    /// # Parameters
    /// - `path`: the session file over there.
    /// - `run`: the machine.
    pub fn there(path: PathBuf, run: Arc<dyn Run>) -> Reader {
        Reader {
            there: Some(run),
            reach: session_files::REACH,
            ..Reader::new(path)
        }
    }

    /// Whether the last [`Self::poll`] left a part of the file that the next one fetches. Only a file of another machine
    /// is read in parts; until this is `false` the conversation is not the whole one.
    pub fn more(&self) -> bool {
        self.more
    }

    /// Whether [`Self::blocks`] gives only the newest turns: the end of a long file over there was fetched first and the
    /// rest is still on its way.
    pub fn partial(&self) -> bool {
        self.newest.is_some()
    }

    /// Takes the first look at a file over there from its end, for tests with short files.
    ///
    /// # Parameters
    /// - `reach`: how many bytes at the end are fetched first.
    #[cfg(test)]
    pub(crate) fn set_reach(&mut self, reach: u64) {
        self.reach = reach;
    }

    /// The session file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads what was appended since the last call. It blocks on the disk, so call it in the background.
    ///
    /// A file that became shorter was written anew (pi does that when it upgrades an old session): it is read again
    /// from its start.
    ///
    /// # Returns
    /// Whether the session has new entries; an error when the file cannot be read.
    // TEST:conversation::tests[only_what_was_appended_is_read, a_half_written_line_waits_for_its_end, a_shorter_file_is_read_anew]
    pub fn poll(&mut self) -> io::Result<bool> {
        if let Some(run) = self.there.clone() {
            return self.poll_there(run.as_ref(), session_files::PIECE);
        }
        let mut file = File::open(&self.path)?;
        let length = file.metadata()?.len();
        let mut changed = false;
        if length < self.offset {
            *self = Reader::new(std::mem::take(&mut self.path));
            changed = true;
        }
        if length == self.offset {
            return Ok(changed);
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut chunk = vec![0; CHUNK];
        loop {
            let read = match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(why) if why.kind() == io::ErrorKind::Interrupted => continue,
                Err(why) => return Err(why),
            };
            self.offset += read as u64;
            let mut rest = &chunk[..read];
            while let Some(end) = rest.iter().position(|byte| *byte == b'\n') {
                if self.partial.is_empty() {
                    changed |= self.take_line(&rest[..end]);
                } else {
                    let mut line = std::mem::take(&mut self.partial);
                    line.extend_from_slice(&rest[..end]);
                    changed |= self.take_line(&line);
                }
                rest = &rest[end + 1..];
            }
            self.partial.extend_from_slice(rest);
        }
        Ok(changed)
    }

    /// Fetches the next part of a file of another machine and takes it in.
    ///
    /// # Parameters
    /// - `run`: the machine.
    /// - `budget`: about how many bytes of filtered lines to bring.
    ///
    /// # Returns
    /// As [`Self::poll`].
    // TEST:session_files::tests[a_session_over_there_reads_like_one_here, a_line_being_written_waits]
    pub(crate) fn poll_there(&mut self, run: &dyn Run, budget: usize) -> io::Result<bool> {
        // After a failed call there is nothing to hurry for: the caller waits before it asks again.
        self.more = false;
        let path = self.path.to_string_lossy();
        // Nothing was taken in yet: look at the end first, which is what the person wants to see.
        let first = self.offset == 0 && self.newest.is_none() && self.entries.is_empty();
        let piece = if first && self.reach > 0 {
            session_files::newest(run, &path, self.reach)
        } else {
            session_files::piece(run, &path, self.offset, budget)
        }
        .map_err(io::Error::other)?;
        if first && self.reach > 0 && piece.size > self.reach {
            // A long file: these entries stand on their own until the file is read from its front.
            let mut newest = Reader::new(PathBuf::new());
            newest.take_lines(&piece.lines);
            self.newest = Some(Box::new(newest));
            self.more = true;
            return Ok(true);
        }
        if piece.size < self.offset {
            // Written anew: read it again from its start.
            *self = Reader {
                there: self.there.take(),
                reach: self.reach,
                ..Reader::new(std::mem::take(&mut self.path))
            };
            self.more = true;
            return Ok(true);
        }
        self.offset += piece.used;
        // A line without its end is left over there; asking at once again would not bring it.
        self.more = piece.used > 0 && self.offset < piece.size;
        let mut changed = self.take_lines(&piece.lines);
        // The whole file is in: from now on the conversation is read from it.
        if !self.more && self.newest.take().is_some() {
            changed = true;
        }
        Ok(changed)
    }

    /// Takes in whole lines, each with its line end.
    ///
    /// # Parameters
    /// - `lines`: the lines.
    ///
    /// # Returns
    /// Whether one of them was an entry of the tree.
    fn take_lines(&mut self, lines: &[u8]) -> bool {
        let mut changed = false;
        for line in lines.split_inclusive(|byte| *byte == b'\n') {
            changed |= self.take_line(line.strip_suffix(b"\n").unwrap_or(line));
        }
        changed
    }

    /// Takes in one line of the file.
    ///
    /// # Parameters
    /// - `line`: the line without its end.
    ///
    /// # Returns
    /// Whether it was an entry of the tree (the header, an empty and a damaged line are not).
    fn take_line(&mut self, line: &[u8]) -> bool {
        let Some(raw) = RawEntry::of(line) else {
            return false;
        };
        self.lines += 1;
        if raw.kind == "session" {
            return false;
        }
        // The first version of the format had no ids: the file is one line of entries.
        let (id, parent) = match raw.id {
            Some(id) => (Arc::from(id), raw.parent.map(Arc::from)),
            None => (Arc::from(format!("line-{}", self.lines)), self.leaf.clone()),
        };
        let kept = (raw.kind == "compaction")
            .then(|| raw.first_kept.map_or_else(|| Arc::clone(&id), Arc::from));
        let message = raw.message.filter(|_| raw.kind == "message");
        let marked = message.as_ref().is_some_and(RawMessage::is_marked);
        let entry = Entry {
            parent,
            said: message.and_then(RawMessage::said),
            marked,
            kept,
        };
        self.leaf = Some(Arc::clone(&id));
        self.entries.insert(id, entry);
        true
    }

    /// The conversation as it stands: the questions and final answers from the root to the last entry of the file.
    ///
    /// # Returns
    /// The blocks in the order they were said. As long as the session only grows, the blocks of an earlier call are the
    /// start of the list, except for an error that pi has got over since.
    // TEST:conversation::tests[thinking_tools_and_notes_between_are_left_out, a_branch_that_was_left_is_not_shown, an_error_that_was_retried_is_gone, marks_are_counted_as_pi_draws_them, a_compaction_takes_the_older_marks_away]
    pub fn blocks(&self) -> Vec<Block> {
        if let Some(newest) = &self.newest {
            // How many of pi's marks come before these turns is not known yet: no jump can be counted.
            let mut blocks = newest.blocks();
            for block in &mut blocks {
                block.mark = None;
            }
            return blocks;
        }
        let mut way = Vec::new();
        let mut at = self.leaf.as_ref();
        // At most as many steps as there are entries: in a damaged file they could point at each other in a ring.
        for _ in 0..self.entries.len() {
            let Some((id, entry)) = at.and_then(|id| Some((id, self.entries.get(id)?))) else {
                break;
            };
            way.push((id, entry));
            at = entry.parent.as_ref();
        }
        way.reverse();
        // After a compaction pi draws its screen anew from the first entry it kept.
        let shown = way
            .iter()
            .rposition(|(_, entry)| entry.kept.is_some())
            .map_or(0, |last| {
                let kept = way[last].1.kept.as_ref();
                let first = way[..last].iter().position(|(id, _)| Some(*id) == kept);
                first.unwrap_or(last)
            });
        let mut marks = 0;
        let mut blocks: Vec<Block> = Vec::new();
        for (at, (id, entry)) in way.into_iter().enumerate() {
            let mark = (at >= shown && entry.marked).then(|| {
                marks += 1;
                marks
            });
            let Some(said) = &entry.said else {
                continue;
            };
            if !matches!(said, Said::Question(..))
                && blocks.last().is_some_and(|b| b.kind == Kind::Failed)
            {
                blocks.pop();
            }
            let mut push = |kind, text: &Arc<str>, pictures| {
                blocks.push(Block {
                    entry: Arc::clone(id),
                    kind,
                    text: Arc::clone(text),
                    pictures,
                    mark,
                });
            };
            match said {
                Said::Question(text, pictures) => push(Kind::Question, text, *pictures),
                Said::Answer(text) => push(Kind::Answer, text, 0),
                Said::Stopped(text) => {
                    if !text.is_empty() {
                        push(Kind::Answer, text, 0);
                    }
                    push(Kind::Stopped, &Arc::from(""), 0);
                }
                Said::Failed(why) => push(Kind::Failed, why, 0),
                Said::Step => {}
            }
        }
        blocks
    }
}

/// A line of the session file, with only the fields the conversation needs.
#[derive(Deserialize)]
struct RawEntry {
    /// The entry's type (`session`, `message`, `compaction`, ...).
    #[serde(rename = "type")]
    kind: String,
    /// Its id.
    #[serde(default)]
    id: Option<String>,
    /// The entry before it.
    #[serde(default, rename = "parentId")]
    parent: Option<String>,
    /// The message of a `message` entry.
    #[serde(default)]
    message: Option<RawMessage>,
    /// The folder of the `session` header.
    #[serde(default)]
    cwd: Option<String>,
    /// The session's name in a `session_info` entry.
    #[serde(default)]
    name: Option<String>,
    /// The first entry a `compaction` kept as it was.
    #[serde(default, rename = "firstKeptEntryId")]
    first_kept: Option<String>,
}

impl RawEntry {
    /// Reads a line.
    ///
    /// # Parameters
    /// - `line`: the line's bytes.
    ///
    /// # Returns
    /// The entry, or `None` for a line that is no entry. An entry of an extension whose fields have other types than
    /// ours still gives its type and place in the tree, because the way to the root may go through it.
    fn of(line: &[u8]) -> Option<RawEntry> {
        if line.iter().all(u8::is_ascii_whitespace) {
            return None;
        }
        if let Ok(entry) = serde_json::from_slice(line) {
            return Some(entry);
        }
        let value: serde_json::Value = serde_json::from_slice(line).ok()?;
        let text = |key: &str| value.get(key)?.as_str().map(str::to_owned);
        Some(RawEntry {
            kind: text("type")?,
            id: text("id"),
            parent: text("parentId"),
            message: None,
            cwd: text("cwd"),
            name: None,
            first_kept: text("firstKeptEntryId"),
        })
    }
}

/// The message of a `message` entry.
#[derive(Deserialize)]
struct RawMessage {
    /// Who said it (`user`, `assistant`, `toolResult`, `system`, or the role of an extension).
    #[serde(default)]
    role: String,
    /// What was said.
    #[serde(default)]
    content: Content,
    /// Why the agent stopped: `stop` and `length` end an answer, `toolUse` goes on, `aborted` and `error` say so.
    #[serde(default, rename = "stopReason")]
    stop: Option<String>,
    /// The agent's words for an error.
    #[serde(default, rename = "errorMessage")]
    error: Option<String>,
}

impl RawMessage {
    /// Whether pi marks the message on its screen as the start of a semantic prompt, so that its "previous prompt" and "next
    /// prompt" keys stop there: a message of the person with words, and a message of the agent that calls no tool and draws
    /// at least one line (pi 1.11.0, `user-message.js` and `assistant-message.js`).
    // TEST:conversation::tests[marks_are_counted_as_pi_draws_them]
    fn is_marked(&self) -> bool {
        let content = &self.content;
        match self.role.as_str() {
            // The text of a skill is a box of its own without a mark; the words after it are a message.
            "user" => match skill_of(content.text.trim()) {
                Some((_, words)) => !words.is_empty(),
                None => !content.text.is_empty(),
            },
            "assistant" => {
                let noted = matches!(self.stop.as_deref(), Some("aborted" | "error" | "length"));
                !content.calls && (!content.text.is_empty() || content.thought || noted)
            }
            _ => false,
        }
    }

    /// What the message means for the conversation.
    ///
    /// # Returns
    /// `None` for a message that is neither the person's nor the agent's (a tool's output, the system prompt).
    fn said(self) -> Option<Said> {
        match self.role.as_str() {
            "user" => {
                let text = question_text(self.content.text.trim());
                let pictures = self.content.pictures;
                (!text.is_empty() || pictures > 0).then(|| Said::Question(text.into(), pictures))
            }
            "assistant" => {
                let text: Arc<str> = self.content.text.trim().into();
                Some(match self.stop.as_deref() {
                    Some("toolUse") => Said::Step,
                    Some("aborted") => Said::Stopped(text),
                    Some("error") => Said::Failed(self.error.unwrap_or_default().trim().into()),
                    _ if text.is_empty() => Said::Step,
                    _ => Said::Answer(text),
                })
            }
            _ => None,
        }
    }
}

/// The text of a message's content, which is either one string or a list of parts.
#[derive(Default)]
struct Content {
    /// The text parts, one after the other with an empty line between them.
    text: String,
    /// How many pictures it has.
    pictures: usize,
    /// Whether it has a thinking part with words in it.
    thought: bool,
    /// Whether it calls a tool.
    calls: bool,
}

/// One part of a message's content. The arguments of a tool call are skipped without being copied, and of the thinking
/// only whether there is any is kept.
#[derive(Default)]
struct Part {
    /// The part's type (`text`, `image`, `thinking`, `toolCall`).
    kind: String,
    /// The text of a text part.
    text: String,
    /// Whether it is a thinking part with words in it.
    thought: bool,
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Takes a string or a list of parts.
        struct Take;
        impl<'de> Visitor<'de> for Take {
            type Value = Content;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a text or a list of parts")
            }
            fn visit_str<E>(self, text: &str) -> Result<Content, E> {
                Ok(Content {
                    text: text.to_owned(),
                    ..Content::default()
                })
            }
            fn visit_unit<E>(self) -> Result<Content, E> {
                Ok(Content::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut parts: A) -> Result<Content, A::Error> {
                let mut content = Content::default();
                while let Some(part) = parts.next_element::<Part>()? {
                    match part.kind.as_str() {
                        "text" if !part.text.trim().is_empty() => {
                            if !content.text.is_empty() {
                                content.text.push_str("\n\n");
                            }
                            content.text.push_str(&part.text);
                        }
                        "image" => content.pictures += 1,
                        "thinking" => content.thought |= part.thought,
                        "toolCall" => content.calls = true,
                        _ => {}
                    }
                }
                Ok(content)
            }
        }
        deserializer.deserialize_any(Take)
    }
}

impl<'de> Deserialize<'de> for Part {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Takes the two fields of a part and skips the others.
        struct Take;
        impl<'de> Visitor<'de> for Take {
            type Value = Part;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a part of a message")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Part, A::Error> {
                let mut part = Part::default();
                while let Some(key) = fields.next_key::<String>()? {
                    match key.as_str() {
                        "type" => part.kind = fields.next_value()?,
                        "text" => part.text = fields.next_value()?,
                        "thinking" => {
                            let words: Option<String> = fields.next_value()?;
                            part.thought = words.is_some_and(|words| !words.trim().is_empty());
                        }
                        _ => {
                            fields.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(part)
            }
        }
        deserializer.deserialize_map(Take)
    }
}

/// A question as the person typed it. pi puts the whole text of a skill in front of the words when a message starts with
/// `/skill:name`; the panel shows the command again.
///
/// # Parameters
/// - `text`: the text of the message in the session.
///
/// # Returns
/// The text to show.
// TEST:conversation::tests[a_skill_is_shown_as_its_command]
fn question_text(text: &str) -> String {
    match skill_of(text) {
        Some((name, words)) => format!("/skill:{name} {words}").trim_end().to_owned(),
        None => text.to_owned(),
    }
}

/// Takes a message that starts a skill apart.
///
/// # Parameters
/// - `text`: the text of the message in the session.
///
/// # Returns
/// The skill's name and the person's own words after it (may be empty); `None` for a message without a skill.
// TEST:conversation::tests[a_skill_is_shown_as_its_command]
fn skill_of(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text.strip_prefix("<skill name=\"")?.split_once('"')?;
    let (_, words) = rest.split_once("\n</skill>")?;
    Some((name, words.trim()))
}

/// A session of a folder, as the list to choose from shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    /// The session file.
    pub path: PathBuf,
    /// When it was last written, ms since the epoch.
    pub modified_ms: u64,
    /// Its name, or its first question on one line; empty when it has neither yet.
    pub title: String,
}

/// The folder pi keeps the sessions of a working folder in.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `folder`: the working folder, absolute.
///
/// # Returns
/// The folder's path, built with pi's own rule: the first separator dropped, every other one (and `:`) written as `-`,
/// between two pairs of dashes.
// TEST:conversation::tests[a_folder_has_the_name_pi_gives_it]
pub fn sessions_folder(home: &Path, folder: &Path) -> PathBuf {
    sessions_in(&home.join(".pi/agent"), folder)
}

/// The folder of a working folder's sessions below pi's own folder (see [`sessions_folder`]).
///
/// # Parameters
/// - `agent`: pi's folder.
/// - `folder`: the working folder, absolute.
fn sessions_in(agent: &Path, folder: &Path) -> PathBuf {
    let folder = folder.to_string_lossy();
    let name = folder.strip_prefix(['/', '\\']).unwrap_or(&folder);
    let name = name.replace(['/', '\\', ':'], "-");
    agent.join("sessions").join(format!("--{name}--"))
}

/// The session file an agent's own report names. It looks into a folder, so call it in the background.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `cwd`: the folder of the reported command, when it is known.
/// - `values`: the reported arguments, by the names of [`SESSION_ARGS`].
///
/// # Returns
/// The file; `None` when the report names no session, or when its file is not there.
// TEST:conversation::tests[a_reported_session_is_found, a_report_without_a_file_finds_nothing]
pub fn reported_file(
    home: &Path,
    cwd: Option<&Path>,
    values: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    // A path of the report is relative to the command's folder; `join` keeps an absolute one as it is.
    let at = |text: &str| cwd.map_or_else(|| PathBuf::from(text), |cwd| cwd.join(text));
    let session = values.get(SESSION).filter(|text| !text.is_empty())?;
    if session.contains(['/', '\\']) {
        return Some(at(session)).filter(|path| path.is_file());
    }
    let folder = match (values.get(SESSION_DIR), values.get(AGENT_DIR)) {
        (Some(sessions), _) => at(sessions),
        (None, Some(agent)) => sessions_in(&at(agent), cwd?),
        (None, None) => sessions_folder(home, cwd?),
    };
    // pi names a session's file `<time>_<id>.jsonl`.
    let ending = format!("_{session}.jsonl");
    std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .find(|file| file.file_name().to_string_lossy().ends_with(&ending))
        .map(|file| file.path())
}

/// A path the system has resolved, written the way a program sees its own folder: `std::fs::canonicalize` answers with the
/// long form on Windows (`\\?\C:\work`, `\\?\UNC\server\share`), pi writes `C:\work` and `\\server\share`. A path of
/// another system has no such beginning and stays as it is.
///
/// # Parameters
/// - `path`: the resolved path.
// TEST:conversation::tests[a_long_windows_path_is_written_short]
fn short_form(path: PathBuf) -> PathBuf {
    let short = path.to_str().and_then(|text| {
        let rest = text.strip_prefix(r"\\?\")?;
        Some(match rest.strip_prefix(r"UNC\") {
            Some(share) => PathBuf::from(format!(r"\\{share}")),
            None => PathBuf::from(rest),
        })
    });
    short.unwrap_or(path)
}

/// The sessions pi has for a working folder. It reads the start of each file, so call it in the background.
///
/// # Parameters
/// - `home`: the person's home folder.
/// - `folder`: the working folder of the pane, absolute.
///
/// # Returns
/// At most [`MAX_LISTED`] sessions, the one written last first. Empty when pi never ran there (or keeps its sessions
/// elsewhere, `PI_CODING_AGENT_DIR`).
// TEST:conversation::tests[the_sessions_of_a_folder_are_listed_newest_first]
pub fn sessions(home: &Path, folder: &Path) -> Vec<Listed> {
    // pi asks the system for its folder, which has every link resolved (`/tmp` is `/private/tmp` on a Mac); the core may
    // report the folder as the shell wrote it.
    let real = std::fs::canonicalize(folder).map_or_else(|_| folder.to_path_buf(), short_form);
    let mut files: Vec<(PathBuf, u64)> = Vec::new();
    let mut places = vec![sessions_folder(home, &real)];
    let plain = sessions_folder(home, folder);
    if !places.contains(&plain) {
        places.push(plain);
    }
    for place in places {
        let Ok(found) = std::fs::read_dir(place) else {
            continue;
        };
        files.extend(found.flatten().filter_map(|file| {
            let path = file.path();
            if path.extension()? != "jsonl" {
                return None;
            }
            let modified = file.metadata().ok()?.modified().ok()?;
            let since = modified.duration_since(UNIX_EPOCH).ok()?;
            Some((path, u64::try_from(since.as_millis()).ok()?))
        }));
    }
    files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    files
        .into_iter()
        // Two folders can share one name (`/a/b` and `/a-b`): the header names the real one.
        .filter_map(|(path, modified_ms)| {
            let (cwd, title) = head_of(&path)?;
            let same = |other: &Path| cwd.as_deref().is_none_or(|cwd| Path::new(cwd) == other);
            (same(&real) || same(folder)).then_some(Listed {
                path,
                modified_ms,
                title,
            })
        })
        .take(MAX_LISTED)
        .collect()
}

/// Reads the start of a session file: its folder and what to call it.
///
/// # Parameters
/// - `path`: the session file.
///
/// # Returns
/// The folder of its header, and its name or first question on one line (empty when neither is in the first
/// [`TITLE_REACH`] bytes); `None` when the file cannot be read or does not start with a session header.
fn head_of(path: &Path) -> Option<(Option<String>, String)> {
    head_from(BufReader::new(File::open(path).ok()?.take(TITLE_REACH)))
}

/// What [`head_of`] reads, from the lines of the start of a session.
///
/// # Parameters
/// - `lines`: the lines, the header first.
///
/// # Returns
/// As [`head_of`].
pub(crate) fn head_from(mut lines: impl BufRead) -> Option<(Option<String>, String)> {
    let mut line = Vec::new();
    lines.read_until(b'\n', &mut line).ok()?;
    let header = RawEntry::of(&line).filter(|entry| entry.kind == "session")?;
    loop {
        line.clear();
        if lines.read_until(b'\n', &mut line).ok()? == 0 {
            return Some((header.cwd, String::new()));
        }
        let Some(entry) = RawEntry::of(&line) else {
            continue;
        };
        let title = match entry.kind.as_str() {
            "session_info" => entry.name,
            "message" => match entry.message.and_then(RawMessage::said) {
                Some(Said::Question(text, _)) => Some(text.to_string()),
                _ => None,
            },
            _ => None,
        };
        if let Some(title) = title
            .map(|title| one_line(&title))
            .filter(|t| !t.is_empty())
        {
            return Some((header.cwd, title));
        }
    }
}

/// A text on one line, cut to [`TITLE_CHARS`] characters.
///
/// # Parameters
/// - `text`: the text.
pub(crate) fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(TITLE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A scratch folder that is removed at the end of a test.
    struct Scratch(PathBuf);

    impl Scratch {
        /// Makes an empty folder; `name` tells the tests of one process apart.
        fn new(name: &str) -> Scratch {
            let dir = std::env::temp_dir()
                .join(format!("dogr-conversation-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(short_form(std::fs::canonicalize(dir).unwrap()))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The header line of a session in `cwd`.
    fn header(cwd: &str) -> String {
        // Written by the JSON library: a Windows path has backslashes.
        let cwd = serde_json::to_string(cwd).unwrap();
        format!("{{\"type\":\"session\",\"version\":3,\"id\":\"s\",\"cwd\":{cwd}}}\n")
    }

    /// A message line: `parent` empty is a root, `rest` is what follows the role in the message.
    fn message(id: &str, parent: &str, role: &str, rest: &str) -> String {
        let parent = if parent.is_empty() {
            "null".to_owned()
        } else {
            format!("\"{parent}\"")
        };
        format!(
            "{{\"type\":\"message\",\"id\":\"{id}\",\"parentId\":{parent},\"message\":{{\"role\":\"{role}\",{rest}}}}}\n"
        )
    }

    /// A question.
    fn user(id: &str, parent: &str, text: &str) -> String {
        let rest = format!("\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]");
        message(id, parent, "user", &rest)
    }

    /// A message of the agent with a thinking part, a text and a stop reason.
    fn agent(id: &str, parent: &str, text: &str, stop: &str) -> String {
        let rest = format!(
            "\"content\":[{{\"type\":\"thinking\",\"thinking\":\"secret\"}},{{\"type\":\"text\",\"text\":\"{text}\"}}],\"stopReason\":\"{stop}\",\"errorMessage\":\"why\""
        );
        message(id, parent, "assistant", &rest)
    }

    /// Reads a file made of `lines` whole and gives its blocks as (kind, text).
    fn read(name: &str, lines: &[String]) -> Vec<(Kind, String)> {
        let scratch = Scratch::new(name);
        let path = scratch.0.join("a.jsonl");
        std::fs::write(&path, lines.concat()).unwrap();
        let mut reader = Reader::new(path);
        reader.poll().unwrap();
        said(&reader)
    }

    /// The blocks of a reader as (kind, text).
    fn said(reader: &Reader) -> Vec<(Kind, String)> {
        let blocks = reader.blocks().into_iter();
        blocks.map(|b| (b.kind, b.text.to_string())).collect()
    }

    /// A pair for the comparisons.
    fn pair(kind: Kind, text: &str) -> (Kind, String) {
        (kind, text.to_owned())
    }

    #[test]
    fn only_pi_is_known() {
        assert!(is_known("pi"));
        assert!(!is_known("claude"));
        assert!(!is_known(""));
    }

    #[test]
    fn thinking_tools_and_notes_between_are_left_out() {
        let lines = [
            header("/p"),
            message("0", "", "system", "\"content\":\"You are\""),
            user("1", "0", "How?"),
            agent("2", "1", "Let me look.", "toolUse"),
            message(
                "3",
                "2",
                "toolResult",
                "\"content\":[{\"type\":\"text\",\"text\":\"out\"}]",
            ),
            agent("4", "3", "So.", "stop"),
            // An extension's entry with a `name` of another type still carries the way to the root.
            "{\"type\":\"custom\",\"id\":\"5\",\"parentId\":\"4\",\"name\":{\"a\":1}}\n".to_owned(),
            message("6", "5", "user", "\"content\":\"Plain text\""),
        ];
        assert_eq!(
            read("left-out", &lines),
            [
                pair(Kind::Question, "How?"),
                pair(Kind::Answer, "So."),
                pair(Kind::Question, "Plain text"),
            ]
        );
    }

    #[test]
    fn a_branch_that_was_left_is_not_shown() {
        let lines = [
            header("/p"),
            user("1", "", "First"),
            agent("2", "1", "One", "stop"),
            user("3", "2", "Left"),
            agent("4", "3", "Gone", "stop"),
            user("5", "2", "Taken"),
        ];
        assert_eq!(
            read("branch", &lines),
            [
                pair(Kind::Question, "First"),
                pair(Kind::Answer, "One"),
                pair(Kind::Question, "Taken"),
            ]
        );
    }

    #[test]
    fn an_error_that_was_retried_is_gone() {
        let retried = [
            user("1", "", "Go"),
            agent("2", "1", "", "error"),
            agent("3", "2", "Done", "stop"),
        ];
        assert_eq!(
            read("retried", &retried),
            [pair(Kind::Question, "Go"), pair(Kind::Answer, "Done")]
        );
        // The last word stays, and so does an error that a new question followed.
        let given_up = [
            user("1", "", "Go"),
            agent("2", "1", "", "error"),
            user("3", "2", "Again"),
            agent("4", "3", "Half", "aborted"),
        ];
        assert_eq!(
            read("given-up", &given_up),
            [
                pair(Kind::Question, "Go"),
                pair(Kind::Failed, "why"),
                pair(Kind::Question, "Again"),
                pair(Kind::Answer, "Half"),
                pair(Kind::Stopped, ""),
            ]
        );
    }

    #[test]
    fn only_what_was_appended_is_read() {
        let scratch = Scratch::new("append");
        let path = scratch.0.join("a.jsonl");
        std::fs::write(&path, header("/p") + &user("1", "", "Go")).unwrap();
        let mut reader = Reader::new(path.clone());
        assert!(reader.poll().unwrap());
        let first = reader.blocks();
        assert!(!reader.poll().unwrap());
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(agent("2", "1", "Done", "stop").as_bytes())
            .unwrap();
        assert!(reader.poll().unwrap());
        let second = reader.blocks();
        assert!(second.starts_with(&first));
        assert_eq!(second.len(), 2);
    }

    #[test]
    fn a_half_written_line_waits_for_its_end() {
        let scratch = Scratch::new("half");
        let path = scratch.0.join("a.jsonl");
        let line = user("1", "", "Grüße 你好");
        // The cut is inside a character.
        let cut = line.find('你').unwrap() + 1;
        std::fs::write(&path, &line.as_bytes()[..cut]).unwrap();
        let mut reader = Reader::new(path.clone());
        assert!(!reader.poll().unwrap());
        assert!(reader.blocks().is_empty());
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(&line.as_bytes()[cut..]).unwrap();
        assert!(reader.poll().unwrap());
        assert_eq!(said(&reader), [pair(Kind::Question, "Grüße 你好")]);
    }

    #[test]
    fn a_shorter_file_is_read_anew() {
        let scratch = Scratch::new("shorter");
        let path = scratch.0.join("a.jsonl");
        std::fs::write(
            &path,
            header("/p") + &user("1", "", "A long first question"),
        )
        .unwrap();
        let mut reader = Reader::new(path.clone());
        reader.poll().unwrap();
        std::fs::write(&path, user("9", "", "New")).unwrap();
        assert!(reader.poll().unwrap());
        assert_eq!(said(&reader), [pair(Kind::Question, "New")]);
    }

    #[test]
    fn a_ring_of_entries_ends() {
        let lines = [user("1", "2", "a"), user("2", "1", "b")];
        assert_eq!(read("ring", &lines).len(), 2);
    }

    #[test]
    fn a_skill_is_shown_as_its_command() {
        let block = "<skill name=\"tdd\" location=\"/x\">\nLong text\n</skill>";
        assert_eq!(question_text(block), "/skill:tdd");
        assert_eq!(
            question_text(&format!("{block}\n\nfix it")),
            "/skill:tdd fix it"
        );
        assert_eq!(question_text("<skill name"), "<skill name");
    }

    /// The marks of the blocks of a session file made of `lines`.
    fn marks(name: &str, lines: &[String]) -> Vec<(String, Option<usize>)> {
        let scratch = Scratch::new(name);
        let path = scratch.0.join("a.jsonl");
        std::fs::write(&path, lines.concat()).unwrap();
        let mut reader = Reader::new(path);
        reader.poll().unwrap();
        let blocks = reader.blocks().into_iter();
        blocks.map(|b| (b.text.to_string(), b.mark)).collect()
    }

    #[test]
    fn marks_are_counted_as_pi_draws_them() {
        let call = "\"content\":[{\"type\":\"text\",\"text\":\"Look\"},{\"type\":\"toolCall\",\"id\":\"c\"}],\"stopReason\":\"toolUse\"";
        let picture = "\"content\":[{\"type\":\"image\",\"data\":\"\"}]";
        let skill = "<skill name=\\\"tdd\\\" location=\\\"/x\\\">\\nLong\\n</skill>";
        let lines = [
            header("/p"),
            user("1", "", "One"),
            // A step with a tool has no mark, an error that was tried again keeps its own.
            message("2", "1", "assistant", call),
            agent("3", "2", "", "error"),
            agent("4", "3", "First", "stop"),
            message("5", "4", "user", picture),
            user("6", "5", skill),
            user("7", "6", &format!("{skill}\\n\\nfix")),
        ];
        let found = marks("marks", &lines);
        let expected = [
            ("One", Some(1)),
            ("First", Some(3)),
            ("", None),
            ("/skill:tdd", None),
            ("/skill:tdd fix", Some(4)),
        ];
        assert_eq!(found, expected.map(|(text, mark)| (text.to_owned(), mark)));
    }

    #[test]
    fn a_compaction_takes_the_older_marks_away() {
        let compaction = |kept: &str| {
            format!(
                "{{\"type\":\"compaction\",\"id\":\"c\",\"parentId\":\"4\",\"summary\":\"s\"{kept}}}\n"
            )
        };
        let with = |kept: &str| {
            [
                header("/p"),
                user("1", "", "One"),
                agent("2", "1", "First", "stop"),
                user("3", "2", "Two"),
                agent("4", "3", "Second", "stop"),
                compaction(kept),
                user("5", "c", "Three"),
            ]
        };
        let numbers = |found: Vec<(String, Option<usize>)>| {
            found.into_iter().map(|(_, mark)| mark).collect::<Vec<_>>()
        };
        assert_eq!(
            numbers(marks("kept", &with(",\"firstKeptEntryId\":\"3\""))),
            [None, None, Some(1), Some(2), Some(3)]
        );
        assert_eq!(
            numbers(marks("kept-none", &with(""))),
            [None, None, None, None, Some(1)]
        );
    }

    #[test]
    fn a_folder_has_the_name_pi_gives_it() {
        assert_eq!(
            sessions_folder(Path::new("/h"), Path::new("/Users/a/my.app")),
            Path::new("/h/.pi/agent/sessions/--Users-a-my.app--")
        );
    }

    #[test]
    fn a_long_windows_path_is_written_short() {
        for (long, short) in [
            (r"\\?\C:\work\app", r"C:\work\app"),
            (r"\\?\UNC\server\share\app", r"\\server\share\app"),
            (r"C:\work", r"C:\work"),
            ("/private/tmp/work", "/private/tmp/work"),
        ] {
            assert_eq!(short_form(PathBuf::from(long)), PathBuf::from(short));
        }
    }

    #[test]
    fn the_sessions_of_a_folder_are_listed_newest_first() {
        let scratch = Scratch::new("list");
        let work = scratch.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let place = sessions_folder(&scratch.0, &work);
        std::fs::create_dir_all(&place).unwrap();
        let cwd = work.to_string_lossy().into_owned();
        let save = |name: &str, text: String, age: u64| {
            let path = place.join(name);
            std::fs::write(&path, text).unwrap();
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            File::options()
                .append(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        };
        save("old.jsonl", header(&cwd) + &user("1", "", "Old\\n one"), 90);
        save("new.jsonl", header(&cwd), 10);
        save("other.jsonl", header("/elsewhere") + &user("1", "", "x"), 5);
        save("notes.txt", String::new(), 1);
        let titles: Vec<(String, String)> = sessions(&scratch.0, &work)
            .into_iter()
            .map(|s| {
                let name = s.path.file_name().unwrap().to_string_lossy().into_owned();
                (name, s.title)
            })
            .collect();
        assert_eq!(
            titles,
            [
                ("new.jsonl".to_owned(), String::new()),
                ("old.jsonl".to_owned(), "Old one".to_owned()),
            ]
        );
    }

    /// The reported arguments, from pairs of name and value.
    fn report(values: &[(&str, &str)]) -> BTreeMap<String, String> {
        values
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn a_reported_session_is_found() {
        let scratch = Scratch::new("reported");
        let home = scratch.0.as_path();
        let cwd = Path::new("/work/app");
        let save = |folder: PathBuf, id: &str| {
            std::fs::create_dir_all(&folder).unwrap();
            let path = folder.join(format!("2026-12-22T10-00-00-000Z_{id}.jsonl"));
            std::fs::write(&path, "").unwrap();
            path
        };
        let usual = save(sessions_folder(home, cwd), "one");
        save(sessions_folder(home, cwd), "two");
        let found = |values: &[(&str, &str)]| reported_file(home, Some(cwd), &report(values));
        assert_eq!(found(&[("--session", "one")]), Some(usual.clone()));
        // Another folder for pi, and another one for the sessions alone: there the files are not sorted by folder.
        let agent = home.join("agent");
        let moved = save(agent.join("sessions/--work-app--"), "three");
        let agent = agent.to_string_lossy();
        assert_eq!(
            found(&[("--session", "three"), ("--agent-dir", &agent)]),
            Some(moved)
        );
        let flat = save(home.join("flat"), "four");
        let place = home.join("flat");
        let place = place.to_string_lossy();
        assert_eq!(
            found(&[
                ("--session", "four"),
                ("--agent-dir", &agent),
                ("--session-dir", &place)
            ]),
            Some(flat)
        );
        // A session opened from somewhere else is reported by its path.
        let path = usual.to_string_lossy().into_owned();
        assert_eq!(
            reported_file(home, None, &report(&[("--session", &path)])),
            Some(usual)
        );
    }

    #[test]
    fn a_report_without_a_file_finds_nothing() {
        let scratch = Scratch::new("reported-none");
        let home = scratch.0.as_path();
        let cwd = Path::new("/work/app");
        let folder = sessions_folder(home, cwd);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("1_long-one.jsonl"), "").unwrap();
        let found = |cwd, values: &[(&str, &str)]| reported_file(home, cwd, &report(values));
        assert_eq!(found(Some(cwd), &[]), None);
        assert_eq!(found(Some(cwd), &[("--session", "")]), None);
        // The whole id counts, not its end.
        assert_eq!(found(Some(cwd), &[("--session", "one")]), None);
        assert_eq!(found(Some(cwd), &[("--session", "/gone/x.jsonl")]), None);
        assert_eq!(found(None, &[("--session", "long-one")]), None);
    }
}
