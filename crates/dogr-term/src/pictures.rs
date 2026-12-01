//! Big kitty graphics pictures kept on disk, with a blank stand-in inside libghostty.
//!
//! libghostty decodes every picture a program sends into 4 bytes per pixel and keeps it (up to 128 MB per terminal),
//! so a few screenshots in a long-lived pane cost hundreds of megabytes. This module sits in front of the bytes a
//! terminal receives (`Vt::write`) and, for a big enough picture, does two things:
//!
//! - stores what the program sent (a PNG file, or raw pixels) in a file on disk, and
//! - gives libghostty a small, transparent stand-in of the same shape instead, with the display keys rewritten so that
//!   the cursor moves, the cells are covered and the placements are laid out exactly as for the real picture.
//!
//! The drawing side ([`crate::images`]) asks [`Vt::picture`](crate::vt::Vt::picture) whether a placement belongs to a
//! stored picture, decodes the original in a background thread, and draws the visible part of it in place of the
//! stand-in. A picture that is never scrolled into view is therefore never decoded at all.
//!
//! What is optimised: direct transmission (`t=d`, or no `t`) of PNG (`f=100`) or raw RGB/RGBA (`f=24`/`f=32`,
//! optionally zlib-compressed with `o=z`), without an image *number* (`I`), when the picture is at least
//! [`MIN_ORIGINAL_BYTES`] decoded. Everything else (pictures from files with `t=f`/`t=t`/`t=s`, animation frames,
//! tiny pictures, anything that does not parse) goes to libghostty unchanged, so it behaves as before.
//!
//! The same picture is stored once. Programs that redraw (a file manager's preview, a viewer after a resize) send the
//! same bytes again and again, and a screenshot may sit in several places; each picture is fingerprinted with SHA-256
//! when it arrives and, when a file with that content (and the same layout: format, `zlib`, width, height) exists, the
//! new image id simply points at it. The file goes when the last image id that uses it is gone.
//!
//! A stored picture lives exactly as long as the terminal can still show it: [`Pictures::sweep`] drops the file of a
//! picture that has been placed and has no placement left that one could scroll back to (the rows were pruned from the
//! scrollback, erased, or deleted by the program), of a picture libghostty no longer holds, and of every picture of the
//! alternate screen once that screen is left. Whatever is stored goes away with the terminal.
//!
//! The filter never changes what a program sees except for the stand-in: every byte that is not a transmission or a
//! placement of a stored picture is forwarded as it came, in the same order.
//!
//! Limits (also in `docs/design.md`): only the latest placement of a picture keeps its exact size; a picture sent
//! without `c`/`r` is drawn at its true size, but libghostty covers (and clicks) the whole cells it spans; when the
//! disk budget is used up the oldest picture is dropped and shows blank.

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

/// A picture decoded to less than this many bytes (4 per pixel, about 78 x 78 pixels) is left to libghostty: its
/// stand-in would save next to nothing and a file would cost more than it holds (the owner's rule: under 24 KB stays
/// in memory).
pub const MIN_ORIGINAL_BYTES: u64 = 24 * 1024;
/// The most disk the stored originals of one terminal may take; the oldest go first.
pub const DISK_BUDGET: u64 = 256 << 20;
/// The longest side of a stand-in, in pixels. libghostty keeps every picture it is given in memory, so the stand-in is
/// as small as the layout allows: it only has to have the shape of the picture (a placeholder picture is fitted into
/// its cells by that shape). Ten 2000 x 1500 pictures then cost 7.7 KB there, not 120 MB (256 px side: 2 MB).
pub const STAND_IN_SIDE: u32 = 16;
/// The longest side of a picture that is stored (libghostty itself refuses more).
pub const MAX_SIDE: u32 = 10_000;
/// The most a stored picture may take decoded (4 bytes a pixel): libghostty's own limit, so a picture it would refuse
/// is passed on and refused as before.
pub const MAX_DECODED_BYTES: u64 = 128 << 20;
/// The most bytes of one command that are collected before it is passed on unchanged.
const MAX_COMMAND: usize = 96 << 20;
/// The most bytes of a chunked transmission that are held back before it is passed on unchanged.
const MAX_PENDING: usize = 80 << 20;
/// The size of one chunk of base64 text when a stand-in is sent (the protocol's own limit is 4096).
const CHUNK: usize = 4096;
/// The first image id that is given to a picture the program did not name (programs use small ids).
const OWN_ID_BASE: u32 = 0xE000_0000;

const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

/// Base64 as kitty programs write it: padding is optional and stray trailing bits are accepted.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// How the stored bytes of a picture are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// A PNG file.
    Png,
    /// Raw pixels, 3 bytes each (`f=24`).
    Rgb,
    /// Raw pixels, 4 bytes each (`f=32`).
    Rgba,
}

/// One picture that is kept on disk.
#[derive(Debug)]
pub struct Original {
    /// A number that is never used twice in one terminal for different content: it names the file, so two image ids
    /// that point at the same stored picture have the same serial (and share what is decoded from it), and a new
    /// picture under an old image id has a new one.
    pub serial: u64,
    /// The image id libghostty knows the stand-in by.
    pub id: u32,
    /// The file that holds the bytes the program sent (shared by every image id that sent the same picture).
    pub path: PathBuf,
    /// The width of the real picture, in pixels.
    pub width: u32,
    /// The height of the real picture, in pixels.
    pub height: u32,
    /// How the file's bytes are laid out.
    pub format: Format,
    /// The file is zlib-compressed raw pixels (`o=z`).
    pub zlib: bool,
    /// The width and height of the stand-in libghostty holds, in pixels.
    pub stand_in: (u32, u32),
}

/// Where the latest placement of a picture goes, as far as libghostty cannot know it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// The true size of the shown part of the picture, in device pixels, when libghostty's own box (whole cells) is
    /// bigger; `None` when libghostty's box is the right one (the program gave both columns and rows, or the
    /// placement is a virtual one).
    pub size: Option<[f32; 2]>,
    /// The rectangle of the stand-in this placement shows, in stand-in pixels: `[x, y, width, height]`.
    pub source: [u32; 4],
}

/// A stored picture and its latest placement, as the drawing side needs them.
#[derive(Clone, Debug)]
pub struct Picture {
    /// The stored original.
    pub original: Arc<Original>,
    /// The latest placement, if there was one.
    pub placed: Option<Placed>,
}

/// What a terminal's picture store is told when it is made.
#[derive(Clone, Debug)]
pub struct Options {
    /// The folder the originals are written to (made, and removed again when the store is dropped).
    pub dir: PathBuf,
    /// Pictures decoded to fewer bytes than this are left to libghostty (tests set 0).
    pub min_original: u64,
    /// The most disk the originals may take.
    pub budget: u64,
}

impl Options {
    /// The usual limits for the folder `dir`.
    pub fn new(dir: PathBuf) -> Options {
        Options {
            dir,
            min_original: MIN_ORIGINAL_BYTES,
            budget: DISK_BUDGET,
        }
    }
}

/// The commands of a picture's transmission or placement: `key=value` pairs, in the order the program wrote them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Control(Vec<(u8, Vec<u8>)>);

impl Control {
    /// Reads the part of a command before the `;`.
    ///
    /// # Parameters
    /// - `bytes`: the text between `ESC _ G` and the `;` (or the end).
    ///
    /// # Returns
    /// The pairs, or `None` when it does not look like a list of `k=v` (the command is then passed on unchanged).
    // TEST:pictures::tests[a_control_string_keeps_its_order_and_roundtrips]
    pub fn parse(bytes: &[u8]) -> Option<Control> {
        let mut pairs = Vec::new();
        if bytes.is_empty() {
            return Some(Control(pairs));
        }
        for part in bytes.split(|&b| b == b',') {
            if part.len() < 2 || part[1] != b'=' || !part[0].is_ascii_alphabetic() {
                return None;
            }
            pairs.push((part[0], part[2..].to_vec()));
        }
        Some(Control(pairs))
    }

    /// The text of key `key`.
    pub fn get(&self, key: u8) -> Option<&[u8]> {
        self.0
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_slice())
    }

    /// The number of key `key`; `None` when it is missing or not a plain unsigned number.
    pub fn num(&self, key: u8) -> Option<u32> {
        std::str::from_utf8(self.get(key)?).ok()?.parse().ok()
    }

    /// Sets key `key`, in place when it exists and at the end otherwise.
    pub fn set(&mut self, key: u8, value: impl ToString) {
        let value = value.to_string().into_bytes();
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(pair) => pair.1 = value,
            None => self.0.push((key, value)),
        }
    }

    /// Removes key `key`.
    pub fn remove(&mut self, key: u8) {
        self.0.retain(|(k, _)| *k != key);
    }

    /// Whether every key is one of `keys`.
    pub fn only(&self, keys: &[u8]) -> bool {
        self.0.iter().all(|(k, _)| keys.contains(k))
    }

    /// The text to put between `ESC _ G` and the `;`.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (n, (k, v)) in self.0.iter().enumerate() {
            if n > 0 {
                out.push(b',');
            }
            out.push(*k);
            out.push(b'=');
            out.extend_from_slice(v);
        }
        out
    }
}

/// A whole command, as it goes to the terminal: `ESC _ G control [; payload] ESC \`.
fn apc(control: &[u8], payload: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::with_capacity(control.len() + payload.map_or(0, <[u8]>::len) + 6);
    out.extend_from_slice(&[ESC, b'_', b'G']);
    out.extend_from_slice(control);
    if let Some(payload) = payload {
        out.push(b';');
        out.extend_from_slice(payload);
    }
    out.extend_from_slice(&[ESC, b'\\']);
    out
}

/// The shape of a transmission or placement that [`rewrite_display`] works from, all in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    /// The real picture: width and height.
    pub original: (u32, u32),
    /// The stand-in libghostty holds: width and height.
    pub stand_in: (u32, u32),
    /// One cell, in device pixels (the size libghostty was told with `Vt::resize`).
    pub cell: (u32, u32),
}

/// `value * numerator / denominator`, rounded to the nearest, as libghostty scales a dimension.
fn scale(value: u32, numerator: u32, denominator: u32) -> u32 {
    if denominator == 0 {
        return 0;
    }
    let rounded = (u64::from(value) * u64::from(numerator) + u64::from(denominator) / 2)
        / u64::from(denominator);
    u32::try_from(rounded).unwrap_or(u32::MAX)
}

/// Rewrites the display keys of a command that places the real picture so that libghostty, which only holds the
/// stand-in, lays it out in the same cells and moves the cursor the same way.
///
/// The source rectangle (`x`, `y`, `w`, `h`) is converted from real to stand-in pixels, and the columns and rows
/// (`c`, `r`) are filled in with the grid the real picture takes: libghostty would otherwise size the placement from
/// the stand-in's few pixels.
///
/// # Parameters
/// - `control`: the keys of the command; changed in place.
/// - `g`: the shape of the real picture, its stand-in and one cell.
///
/// # Returns
/// Where this placement goes, for the drawing side.
// TEST:pictures::tests[a_picture_without_columns_covers_the_cells_its_true_size_needs, a_picture_with_columns_and_rows_keeps_libghostty_in_charge, a_source_rectangle_is_scaled_to_the_stand_in]
pub fn rewrite_display(control: &mut Control, g: Geometry) -> Placed {
    let (w, h) = g.original;
    let (ws, hs) = g.stand_in;
    let (cw, ch) = (g.cell.0.max(1), g.cell.1.max(1));
    // The part of the real picture that is shown (libghostty's `sourceRect`: zero means "all").
    let given = b"xywh".iter().any(|&k| control.num(k).unwrap_or(0) > 0);
    let x = control.num(b'x').unwrap_or(0).min(w);
    let y = control.num(b'y').unwrap_or(0).min(h);
    let sw = control.num(b'w').filter(|&v| v > 0).unwrap_or(w).min(w - x);
    let sh = control.num(b'h').filter(|&v| v > 0).unwrap_or(h).min(h - y);
    let source = if given {
        let sx = scale(x, ws, w).min(ws);
        let sy = scale(y, hs, h).min(hs);
        let swd = scale(sw, ws, w).max(1).min(ws - sx);
        let shd = scale(sh, hs, h).max(1).min(hs - sy);
        control.set(b'x', sx);
        control.set(b'y', sy);
        control.set(b'w', swd);
        control.set(b'h', shd);
        [sx, sy, swd, shd]
    } else {
        [0, 0, ws, hs]
    };
    // The same arithmetic as libghostty's `pixelSize` and `gridSize`, but on the real picture.
    let off_x = control.num(b'X').unwrap_or(0).min(cw - 1);
    let off_y = control.num(b'Y').unwrap_or(0).min(ch - 1);
    let (columns, rows) = (
        control.num(b'c').unwrap_or(0),
        control.num(b'r').unwrap_or(0),
    );
    let fixed = columns > 0 && rows > 0;
    let (pixel_w, pixel_h) = if fixed {
        (
            cw.saturating_mul(columns).saturating_sub(off_x),
            ch.saturating_mul(rows).saturating_sub(off_y),
        )
    } else if columns > 0 {
        let pw = cw.saturating_mul(columns).saturating_sub(off_x);
        (pw, scale(pw, sh, sw))
    } else if rows > 0 {
        let ph = ch.saturating_mul(rows).saturating_sub(off_y);
        (scale(ph, sw, sh), ph)
    } else {
        (sw, sh)
    };
    let cover = |pixels: u32, off: u32, cell: u32| pixels.saturating_add(off).div_ceil(cell);
    control.set(
        b'c',
        if fixed {
            columns
        } else {
            cover(pixel_w, off_x, cw)
        },
    );
    control.set(
        b'r',
        if fixed {
            rows
        } else {
            cover(pixel_h, off_y, ch)
        },
    );
    let virtual_placement = control.num(b'U') == Some(1);
    Placed {
        size: (!fixed && !virtual_placement).then_some([pixel_w as f32, pixel_h as f32]),
        source,
    }
}

/// The size of a PNG, read from its header without decoding it.
///
/// # Parameters
/// - `data`: the bytes of the file.
///
/// # Returns
/// `(width, height)`, or `None` when the bytes do not start like a PNG.
// TEST:pictures::tests[a_png_size_is_read_from_its_header]
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    let word = |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    Some((word(16), word(20)))
}

/// Where the filter is in the byte stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Plain bytes.
    Ground,
    /// An `ESC` was seen and is held back until the next byte says what it starts.
    Esc,
    /// `ESC _` was seen and is held back until the next byte says which protocol it is.
    Apc,
    /// Inside `ESC _ G`, collecting the command.
    Command,
    /// An `ESC` inside a command (the start of its end).
    CommandEsc,
    /// Inside some other string, which is forwarded as it comes.
    Skip,
    /// An `ESC` inside such a string.
    SkipEsc,
}

/// A chunked transmission that is held back until its last chunk has come.
struct Pending {
    /// The keys of the first chunk.
    control: Control,
    /// The text of every chunk command, each as it came (without `ESC _ G` and `ESC \`).
    chunks: Vec<Vec<u8>>,
    /// The bytes held in `chunks`.
    size: usize,
}

/// What makes two transmissions the same picture: the same bytes read the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Content {
    /// SHA-256 of the bytes the program sent (after base64, before any inflating).
    digest: [u8; 32],
    /// How the bytes are laid out.
    format: Format,
    /// Whether they are zlib-compressed.
    zlib: bool,
    /// The width of the picture (the same raw bytes may be a different picture in another shape).
    width: u32,
    /// The height of the picture.
    height: u32,
}

/// One file of the store and who uses it.
struct File {
    /// What the file holds.
    content: Content,
    /// Where it is.
    path: PathBuf,
    /// Its size on disk.
    bytes: u64,
    /// How many image ids point at it; the file is removed when this reaches zero.
    refs: usize,
}

/// A stored picture and its latest placement.
struct Record {
    original: Arc<Original>,
    placed: Option<Placed>,
    /// A number that is never used twice in one terminal for a record (the age queue is checked against it: a record
    /// that was replaced by the same content under the same id counts as new).
    stamp: u64,
    /// Whether the picture has been placed at least once: only then does losing its last placement end its life (a
    /// picture that was transmitted and is still waiting for its `a=p` must be kept).
    placed_once: bool,
    /// Whether the picture belongs to the alternate screen (which has no scrollback and is emptied when left).
    alternate: bool,
}

/// The picture store and the filter of one terminal.
pub struct Pictures {
    /// The limits and the folder.
    options: Options,
    /// One cell in device pixels; zero until the terminal's size is known (nothing is optimised before).
    cell: (u32, u32),
    /// Where the filter is in the stream.
    state: State,
    /// The command being collected.
    command: Vec<u8>,
    /// The transmission waiting for its last chunk.
    pending: Option<Pending>,
    /// The stored pictures by image id.
    records: HashMap<u32, Record>,
    /// Whether the terminal shows its alternate screen (set before every write).
    alternate: bool,
    /// The files by serial.
    files: HashMap<u64, File>,
    /// The serial of the file that holds a content.
    index: HashMap<Content, u64>,
    /// Image id and stamp of every stored picture, oldest first (an entry whose stamp no longer matches is stale).
    age: VecDeque<(u32, u64)>,
    /// The bytes on disk.
    used: u64,
    /// The serial of the next file.
    next_serial: u64,
    /// The stamp of the next record.
    next_stamp: u64,
    /// The next image id for a picture the program did not name.
    next_id: u32,
}

impl Pictures {
    /// Makes a store and its folder (readable by the owner only).
    ///
    /// # Parameters
    /// - `options`: the folder and the limits.
    ///
    /// # Returns
    /// The store, or `None` when the folder cannot be made (pictures then go to libghostty as before).
    // TEST:pictures::tests[the_folder_goes_away_with_the_store]
    pub fn new(options: Options) -> Option<Pictures> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&options.dir).ok()?;
        Some(Pictures {
            options,
            cell: (0, 0),
            state: State::Ground,
            command: Vec::new(),
            pending: None,
            records: HashMap::new(),
            alternate: false,
            files: HashMap::new(),
            index: HashMap::new(),
            age: VecDeque::new(),
            used: 0,
            next_serial: 1,
            next_stamp: 1,
            next_id: OWN_ID_BASE,
        })
    }

    /// Tells the store how big one cell is (the terminal calls this at every resize).
    ///
    /// # Parameters
    /// - `width`, `height`: one cell in device pixels.
    pub fn set_cell(&mut self, width: u32, height: u32) {
        self.cell = (width, height);
    }

    /// The stored picture behind image id `id`, if there is one.
    ///
    /// # Parameters
    /// - `id`: the image id of a placement, as libghostty reports it.
    ///
    /// # Returns
    /// The picture and its latest placement.
    pub fn picture(&self, id: u32) -> Option<Picture> {
        self.records.get(&id).map(|r| Picture {
            original: r.original.clone(),
            placed: r.placed,
        })
    }

    /// How many pictures are stored (for tests).
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether no picture is stored.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The bytes the originals take on disk (for tests).
    pub fn disk_used(&self) -> u64 {
        self.used
    }

    /// How many files the originals are in (for tests): fewer than [`Pictures::len`] when pictures are shared.
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// How many entries the age queue holds (for tests: stale ones are cleaned out now and then).
    pub fn age_len(&self) -> usize {
        self.age.len()
    }

    /// Runs bytes from the program through the filter.
    ///
    /// Anything that is not a picture command the store takes over is appended to `out` as it came; a picture command
    /// that is taken over is appended as its stand-in version. Bytes may be held back (an `ESC` that may start a
    /// command, the chunks of a transmission) until the next call says what they are.
    ///
    /// # Parameters
    /// - `input`: the next bytes of the stream, split anywhere.
    /// - `out`: where the bytes for libghostty are appended.
    // TEST:pictures::tests[the_filter_gives_the_same_result_however_the_stream_is_cut, plain_bytes_pass_unchanged, a_chunked_transmission_is_held_back_and_replaced]
    pub fn feed(&mut self, input: &[u8], out: &mut Vec<u8>) {
        let mut i = 0;
        while i < input.len() {
            match self.state {
                State::Ground => match input[i..].iter().position(|&b| b == ESC) {
                    None => {
                        self.flush_pending(out);
                        out.extend_from_slice(&input[i..]);
                        i = input.len();
                    }
                    Some(n) => {
                        if n > 0 {
                            self.flush_pending(out);
                            out.extend_from_slice(&input[i..i + n]);
                        }
                        i += n + 1;
                        self.state = State::Esc;
                    }
                },
                State::Esc => {
                    if input[i] == b'_' {
                        i += 1;
                        self.state = State::Apc;
                    } else {
                        self.flush_pending(out);
                        out.push(ESC);
                        self.state = State::Ground;
                    }
                }
                State::Apc => {
                    if input[i] == b'G' {
                        i += 1;
                        self.command.clear();
                        self.state = State::Command;
                    } else {
                        self.flush_pending(out);
                        out.extend_from_slice(&[ESC, b'_']);
                        self.state = State::Skip;
                    }
                }
                State::Command => {
                    match input[i..]
                        .iter()
                        .position(|&b| matches!(b, ESC | CAN | SUB))
                    {
                        None => {
                            self.command.extend_from_slice(&input[i..]);
                            i = input.len();
                        }
                        Some(n) => {
                            self.command.extend_from_slice(&input[i..i + n]);
                            let stop = input[i + n];
                            i += n + 1;
                            if stop == ESC {
                                self.state = State::CommandEsc;
                            } else {
                                self.pass_command(&[stop], out);
                            }
                        }
                    }
                    if self.state == State::Command && self.command.len() > MAX_COMMAND {
                        // Too big to hold: pass what there is and the rest of the string as it comes.
                        self.pass_command(&[], out);
                        self.state = State::Skip;
                    }
                }
                State::CommandEsc => {
                    if input[i] == b'\\' {
                        i += 1;
                        self.state = State::Ground;
                        let command = std::mem::take(&mut self.command);
                        self.finish(command, out);
                    } else {
                        // The string ended some other way: libghostty sees exactly what it would have seen.
                        self.pass_command(&[ESC], out);
                    }
                }
                State::Skip => match input[i..]
                    .iter()
                    .position(|&b| matches!(b, ESC | CAN | SUB))
                {
                    None => {
                        out.extend_from_slice(&input[i..]);
                        i = input.len();
                    }
                    Some(n) => {
                        out.extend_from_slice(&input[i..=i + n]);
                        self.state = if input[i + n] == ESC {
                            State::SkipEsc
                        } else {
                            State::Ground
                        };
                        i += n + 1;
                    }
                },
                State::SkipEsc => {
                    if input[i] == b'\\' {
                        out.push(b'\\');
                        i += 1;
                    }
                    self.state = State::Ground;
                }
            }
        }
    }

    /// Passes the command collected so far on unchanged, followed by `tail`, and goes back to plain bytes.
    fn pass_command(&mut self, tail: &[u8], out: &mut Vec<u8>) {
        self.flush_pending(out);
        out.extend_from_slice(&[ESC, b'_', b'G']);
        out.append(&mut self.command);
        out.extend_from_slice(tail);
        self.state = State::Ground;
    }

    /// Passes a transmission that was held back on unchanged.
    fn flush_pending(&mut self, out: &mut Vec<u8>) {
        if let Some(pending) = self.pending.take() {
            Self::write_chunks(&pending.chunks, out);
        }
    }

    /// Writes the chunk commands of a held-back transmission as they came.
    fn write_chunks(chunks: &[Vec<u8>], out: &mut Vec<u8>) {
        for chunk in chunks {
            out.extend_from_slice(&[ESC, b'_', b'G']);
            out.extend_from_slice(chunk);
            out.extend_from_slice(&[ESC, b'\\']);
        }
    }

    /// A whole command has come (`ESC _ G command ESC \`): take it over or pass it on.
    fn finish(&mut self, command: Vec<u8>, out: &mut Vec<u8>) {
        let split = command.iter().position(|&b| b == b';');
        let head = &command[..split.unwrap_or(command.len())];
        let payload = split.map_or(&[][..], |n| &command[n + 1..]);
        let Some(control) = Control::parse(head) else {
            self.flush_pending(out);
            Self::write_chunks(&[command], out);
            return;
        };
        if let Some(mut pending) = self.pending.take() {
            if control.only(b"mq") {
                let last = control.num(b'm') != Some(1);
                pending.size += command.len();
                pending.chunks.push(command);
                if last {
                    self.complete(pending, out);
                } else if pending.size > MAX_PENDING {
                    // Too much to hold: pass it on; the chunks still to come are passed on like any other command.
                    Self::write_chunks(&pending.chunks, out);
                } else {
                    self.pending = Some(pending);
                }
                return;
            }
            // Something else came in the middle of the transmission: libghostty sees it all unchanged.
            Self::write_chunks(&pending.chunks, out);
        }
        let action = control.get(b'a').unwrap_or(b"t").to_vec();
        match action.as_slice() {
            b"t" | b"T" if self.is_candidate(&control) => {
                if control.num(b'm') == Some(1) {
                    let size = command.len();
                    self.pending = Some(Pending {
                        control,
                        chunks: vec![command],
                        size,
                    });
                    return;
                }
                match self.optimise(&control, payload) {
                    Some(bytes) => out.extend_from_slice(&bytes),
                    None => Self::write_chunks(&[command], out),
                }
            }
            b"p" => match self.place(&control) {
                Some(bytes) => out.extend_from_slice(&bytes),
                None => Self::write_chunks(&[command], out),
            },
            other => {
                // A transmission that is not taken over replaces the picture of the same id in libghostty.
                if matches!(other, b"t" | b"T")
                    && let Some(id) = control.num(b'i')
                {
                    self.forget(id);
                }
                Self::write_chunks(&[command], out);
            }
        }
    }

    /// The last chunk of a held-back transmission has come.
    fn complete(&mut self, pending: Pending, out: &mut Vec<u8>) {
        let mut payload = Vec::with_capacity(pending.size);
        for chunk in &pending.chunks {
            if let Some(n) = chunk.iter().position(|&b| b == b';') {
                payload.extend_from_slice(&chunk[n + 1..]);
            }
        }
        match self.optimise(&pending.control, &payload) {
            Some(bytes) => out.extend_from_slice(&bytes),
            None => Self::write_chunks(&pending.chunks, out),
        }
    }

    /// Whether a transmission is one the store may take over (what is in the payload is not looked at yet).
    fn is_candidate(&self, control: &Control) -> bool {
        self.cell.0 > 0
            && self.cell.1 > 0
            && matches!(control.get(b't'), None | Some(b"d"))
            && matches!(control.num(b'f').unwrap_or(32), 24 | 32 | 100)
            && matches!(control.get(b'o'), None | Some(b"z"))
            && control.get(b'I').is_none()
    }

    /// Takes over a transmission: stores the picture and builds the stand-in command(s).
    ///
    /// # Returns
    /// The bytes for libghostty, or `None` when the picture is not taken over (it is then passed on unchanged).
    fn optimise(&mut self, control: &Control, payload: &[u8]) -> Option<Vec<u8>> {
        let data = BASE64.decode(payload).ok()?;
        let zlib = control.get(b'o') == Some(b"z");
        let (format, width, height) = match control.num(b'f').unwrap_or(32) {
            100 if !zlib => {
                let (w, h) = png_size(&data)?;
                (Format::Png, w, h)
            }
            f @ (24 | 32) => {
                let (w, h) = (control.num(b's')?, control.num(b'v')?);
                let bytes_per_pixel = if f == 24 { 3 } else { 4 };
                if !zlib && data.len() as u64 != u64::from(w) * u64::from(h) * bytes_per_pixel {
                    return None;
                }
                (if f == 24 { Format::Rgb } else { Format::Rgba }, w, h)
            }
            _ => return None,
        };
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return None;
        }
        let decoded_bytes = u64::from(width) * u64::from(height) * 4;
        if decoded_bytes < self.options.min_original || decoded_bytes > MAX_DECODED_BYTES {
            return None;
        }
        let bytes = data.len() as u64;
        if bytes > self.options.budget {
            return None;
        }
        let id = match control.num(b'i') {
            Some(id) if id != 0 => id,
            _ => self.own_id(),
        };
        let content = Content {
            digest: Sha256::digest(&data).into(),
            format,
            zlib,
            width,
            height,
        };
        let (serial, path) = if let Some(&serial) = self.index.get(&content) {
            // The same picture is already stored (a redraw, or the same picture in another place): point at that
            // file. The new reference is taken before the old picture of this id is let go, because that may be the
            // very same file.
            let file = self.files.get_mut(&serial)?;
            file.refs += 1;
            let path = file.path.clone();
            self.forget(id);
            (serial, path)
        } else {
            // A new picture: the old picture of this id is replaced, then room is made for the new file.
            self.forget(id);
            self.make_room(bytes);
            let serial = self.next_serial;
            let path = self.options.dir.join(serial.to_string());
            std::fs::write(&path, &data).ok()?;
            self.next_serial += 1;
            self.files.insert(
                serial,
                File {
                    content,
                    path: path.clone(),
                    bytes,
                    refs: 1,
                },
            );
            self.index.insert(content, serial);
            self.used += bytes;
            (serial, path)
        };

        // The stand-in keeps the shape of the picture and is at most `STAND_IN_SIDE` on its longer side.
        let longest = width.max(height);
        let stand_in = if longest <= STAND_IN_SIDE {
            (width, height)
        } else {
            (
                scale(width, STAND_IN_SIDE, longest).max(1),
                scale(height, STAND_IN_SIDE, longest).max(1),
            )
        };
        let mut stand = control.clone();
        for key in *b"oSOmt" {
            stand.remove(key);
        }
        stand.set(b'f', 32);
        stand.set(b's', stand_in.0);
        stand.set(b'v', stand_in.1);
        if control.num(b'i').filter(|&i| i != 0).is_none() {
            // The program did not name the picture, so it expects no answer: ask for none (and let it have none).
            stand.set(b'i', id);
            if stand.get(b'q').is_none() {
                stand.set(b'q', 2);
            }
        }
        let placed = (control.get(b'a') == Some(b"T")).then(|| {
            rewrite_display(
                &mut stand,
                Geometry {
                    original: (width, height),
                    stand_in,
                    cell: self.cell,
                },
            )
        });

        let original = Arc::new(Original {
            serial,
            id,
            path,
            width,
            height,
            format,
            zlib,
            stand_in,
        });
        let stamp = self.next_stamp;
        self.next_stamp += 1;
        self.records.insert(
            id,
            Record {
                original,
                placed_once: placed.is_some(),
                placed,
                stamp,
                alternate: self.alternate,
            },
        );
        self.age.push_back((id, stamp));
        // A picture that is sent again and again leaves a stale entry each time: keep the queue near the real size.
        if self.age.len() > self.records.len() * 4 + 64 {
            let records = &self.records;
            self.age
                .retain(|(id, stamp)| records.get(id).is_some_and(|r| r.stamp == *stamp));
        }
        Some(stand_in_command(&stand, stand_in))
    }

    /// Takes over a placement of a stored picture (`a=p`).
    ///
    /// # Returns
    /// The command for libghostty, or `None` when the picture is not a stored one.
    fn place(&mut self, control: &Control) -> Option<Vec<u8>> {
        let id = control.num(b'i').filter(|&i| i != 0)?;
        if control.get(b'I').is_some() || self.cell.0 == 0 || self.cell.1 == 0 {
            return None;
        }
        let record = self.records.get_mut(&id)?;
        let mut rewritten = control.clone();
        let placed = rewrite_display(
            &mut rewritten,
            Geometry {
                original: (record.original.width, record.original.height),
                stand_in: record.original.stand_in,
                cell: self.cell,
            },
        );
        record.placed = Some(placed);
        record.placed_once = true;
        Some(apc(&rewritten.to_bytes(), None))
    }

    /// Tells the store which screen the terminal shows; the terminal calls this before every write.
    ///
    /// # Parameters
    /// - `alternate`: whether it is the alternate screen.
    pub fn set_screen(&mut self, alternate: bool) {
        self.alternate = alternate;
    }

    /// Whether there is nothing to look after (no stored picture).
    pub fn is_idle(&self) -> bool {
        self.records.is_empty()
    }

    /// Drops what the terminal can no longer show: the file of a stored picture that was placed and has no placement
    /// one could still scroll back to, the picture of an image libghostty no longer holds, and what belonged to the
    /// alternate screen once that screen is left.
    ///
    /// # Parameters
    /// - `alternate`: whether the terminal shows its alternate screen now.
    /// - `live`: the image ids that have a placement in the rows the screen still has (scrollback included).
    /// - `exists`: whether the active screen still holds an image with this id.
    ///
    /// # Returns
    /// How many stored pictures were dropped.
    // TEST:pictures::tests[a_picture_nobody_can_scroll_back_to_is_dropped, a_picture_that_waits_for_its_placement_is_kept]
    pub fn sweep(
        &mut self,
        alternate: bool,
        live: &HashSet<u32>,
        exists: &dyn Fn(u32) -> bool,
    ) -> usize {
        let mut dropped = 0;
        let ids: Vec<u32> = self.records.keys().copied().collect();
        for id in ids {
            let here = exists(id);
            let Some(record) = self.records.get_mut(&id) else {
                continue;
            };
            let gone = if here {
                // Seen on the active screen: that is the screen it belongs to (a picture sent in the same write as
                // a screen switch may have been labelled with the screen from before).
                record.alternate = alternate;
                if live.contains(&id) {
                    record.placed_once = true;
                }
                record.placed_once && !live.contains(&id)
            } else {
                // Not in the active screen's storage: gone, unless it belongs to the other screen, which cannot be
                // looked at now. The alternate screen is emptied when it is left, so its pictures are gone then.
                record.alternate || !alternate
            };
            if gone {
                self.forget(id);
                dropped += 1;
            }
        }
        dropped
    }

    /// An image id for a picture the program did not name.
    fn own_id(&mut self) -> u32 {
        loop {
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(OWN_ID_BASE);
            if !self.records.contains_key(&id) {
                return id;
            }
        }
    }

    /// Drops the stored picture of image id `id` (its file goes too, when no other image id uses it).
    fn forget(&mut self, id: u32) {
        let Some(record) = self.records.remove(&id) else {
            return;
        };
        let serial = record.original.serial;
        let Some(file) = self.files.get_mut(&serial) else {
            return;
        };
        file.refs = file.refs.saturating_sub(1);
        if file.refs == 0
            && let Some(file) = self.files.remove(&serial)
        {
            self.index.remove(&file.content);
            self.used = self.used.saturating_sub(file.bytes);
            let _ = std::fs::remove_file(&file.path);
        }
    }

    /// Drops the oldest pictures until `bytes` more fit in the budget (a picture whose file is shared frees nothing
    /// until its last user goes, so more may have to go).
    fn make_room(&mut self, bytes: u64) {
        while self.used + bytes > self.options.budget {
            let Some((id, stamp)) = self.age.pop_front() else {
                break;
            };
            if self.records.get(&id).is_some_and(|r| r.stamp == stamp) {
                self.forget(id);
            }
        }
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.options.dir);
    }
}

/// The commands that send the blank stand-in: one command, or a chunked transmission when it is longer than a chunk.
///
/// # Parameters
/// - `control`: the keys of the first command (without `m`).
/// - `stand_in`: the width and height of the stand-in, in pixels.
///
/// # Returns
/// The bytes of the whole transmission.
// TEST:pictures::tests[a_stand_in_is_sent_in_chunks_that_add_up]
pub fn stand_in_command(control: &Control, stand_in: (u32, u32)) -> Vec<u8> {
    let text = BASE64
        .encode(vec![0u8; stand_in.0 as usize * stand_in.1 as usize * 4])
        .into_bytes();
    if text.len() <= CHUNK {
        return apc(&control.to_bytes(), Some(&text));
    }
    let mut out = Vec::with_capacity(text.len() + text.len() / CHUNK * 12 + 64);
    let mut chunks = text.chunks(CHUNK).peekable();
    let mut first = control.clone();
    first.set(b'm', 1);
    out.extend_from_slice(&apc(&first.to_bytes(), chunks.next()));
    while let Some(chunk) = chunks.next() {
        let more = if chunks.peek().is_some() {
            "m=1"
        } else {
            "m=0"
        };
        out.extend_from_slice(&apc(more.as_bytes(), Some(chunk)));
    }
    out
}

/// A folder name for the pictures of one terminal of this process: `<tmp>/dogr-pictures-<pid>/<n>`.
///
/// # Returns
/// The folder (not made yet; [`Pictures::new`] makes it).
pub fn scratch_dir() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    process_dir(std::process::id()).join(NEXT.fetch_add(1, Ordering::Relaxed).to_string())
}

/// The folder that holds the pictures of every terminal of the process `pid`.
fn process_dir(pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("dogr-pictures-{pid}"))
}

/// Removes the picture folders of processes that are gone (a crash leaves them behind). Call once at start.
// TEST:pictures::tests[the_folders_of_dead_processes_are_swept]
pub fn sweep_dead() {
    sweep_in(&std::env::temp_dir(), std::process::id(), process_alive);
}

/// Removes every `dogr-pictures-<pid>` folder in `base` whose process `alive` says is gone.
fn sweep_in(base: &Path, own: u32, alive: impl Fn(u32) -> bool) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix("dogr-pictures-"))
            .and_then(|p| p.parse::<u32>().ok())
        else {
            continue;
        };
        if pid != own && !alive(pid) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether a process with this id exists (on systems where that can be asked; otherwise `true`: nothing is swept).
fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // Signal 0 only checks; `EPERM` means the process exists but is not ours.
        let result = unsafe { libc::kill(pid as libc::pid_t, 0) };
        result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// A stored picture, decoded.
pub struct Decoded {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The pixels, BGRA, 4 bytes each (the order the engine uploads).
    pub bgra: Vec<u8>,
}

impl Decoded {
    /// The part `rect` of the picture, clamped to the picture.
    ///
    /// # Parameters
    /// - `rect`: `[x, y, width, height]` in pixels.
    ///
    /// # Returns
    /// Width, height and BGRA bytes of the part, or `None` when it is empty.
    // TEST:pictures::tests[a_decoded_picture_is_cropped_and_clamped]
    pub fn crop(&self, rect: [u32; 4]) -> Option<(u32, u32, Vec<u8>)> {
        let x = rect[0].min(self.width);
        let y = rect[1].min(self.height);
        let w = rect[2].min(self.width - x);
        let h = rect[3].min(self.height - y);
        if w == 0 || h == 0 {
            return None;
        }
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for row in y..y + h {
            let start = (row as usize * self.width as usize + x as usize) * 4;
            out.extend_from_slice(&self.bgra[start..start + w as usize * 4]);
        }
        Some((w, h, out))
    }
}

/// Reads and decodes a stored picture (slow for a big one: call it off the screen's thread).
///
/// # Parameters
/// - `original`: the stored picture.
///
/// # Returns
/// The pixels, or the reason it could not be decoded.
// TEST:pictures::tests[every_stored_format_decodes_to_the_same_pixels]
pub fn decode(original: &Original) -> Result<Decoded, String> {
    let data = std::fs::read(&original.path).map_err(|e| e.to_string())?;
    let (w, h) = (original.width, original.height);
    let bytes_per_pixel: u64 = if original.format == Format::Rgb { 3 } else { 4 };
    let raw = if original.zlib {
        let want = u64::from(w) * u64::from(h) * bytes_per_pixel;
        let mut out = Vec::with_capacity(want as usize);
        // One byte more than expected: a longer stream is an error, not a reason to fill the memory.
        flate2::read::ZlibDecoder::new(data.as_slice())
            .take(want + 1)
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        out
    } else {
        data
    };
    match original.format {
        Format::Png => decode_png_bytes(&raw),
        Format::Rgb | Format::Rgba => {
            if raw.len() as u64 != u64::from(w) * u64::from(h) * bytes_per_pixel {
                return Err("the pixel data has the wrong length".into());
            }
            let mut bgra = Vec::with_capacity(w as usize * h as usize * 4);
            if original.format == Format::Rgb {
                bgra.extend(
                    raw.as_chunks::<3>()
                        .0
                        .iter()
                        .flat_map(|p| [p[2], p[1], p[0], 255]),
                );
            } else {
                bgra.extend(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|p| [p[2], p[1], p[0], p[3]]),
                );
            }
            Ok(Decoded {
                width: w,
                height: h,
                bgra,
            })
        }
    }
}

/// Decodes the bytes of a PNG file to BGRA.
fn decode_png_bytes(data: &[u8]) -> Result<Decoded, String> {
    let mut decoder = png::Decoder::new(data);
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let pixels = &buf[..info.buffer_size()];
    let bgra: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[2], p[1], p[0], 255])
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|g| [*g, *g, *g, 255]).collect(),
        png::ColorType::Indexed => return Err("an indexed PNG was not expanded".into()),
    };
    Ok(Decoded {
        width: info.width,
        height: info.height,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for one test's store, removed when the store is dropped.
    fn options(name: &str, min: u64) -> Options {
        let dir =
            std::env::temp_dir().join(format!("dogr-pictures-test-{}-{name}", std::process::id()));
        Options {
            dir,
            min_original: min,
            budget: DISK_BUDGET,
        }
    }

    /// A PNG of `w` x `h` pixels whose pixel (x, y) is (x, y, 7, 255).
    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let data: Vec<u8> = (0..h)
                .flat_map(|y| (0..w).flat_map(move |x| [x as u8, y as u8, 7, 255]))
                .collect();
            writer.write_image_data(&data).unwrap();
        }
        out
    }

    /// A transmit-and-display command for a PNG, with `keys` added after `a=T,f=100`.
    fn transmit(keys: &str, png: &[u8]) -> Vec<u8> {
        let mut out = format!("\x1b_Ga=T,f=100,{keys};").into_bytes();
        out.extend_from_slice(BASE64.encode(png).as_bytes());
        out.extend_from_slice(b"\x1b\\");
        out
    }

    /// A terminal with and without the store, both 40 x 20 cells of 8 x 16 pixels.
    fn pair(name: &str) -> (crate::vt::Vt, crate::vt::Vt) {
        let mut plain = crate::vt::Vt::new(40, 20);
        plain.resize(40, 20, 8, 16);
        let mut kept = crate::vt::Vt::new(40, 20);
        assert!(kept.keep_pictures(options(name, 0)));
        kept.resize(40, 20, 8, 16);
        (plain, kept)
    }

    #[test]
    fn a_control_string_keeps_its_order_and_roundtrips() {
        let c = Control::parse(b"a=T,f=100,i=7,q=2").unwrap();
        assert_eq!(c.num(b'i'), Some(7));
        assert_eq!(c.get(b'a'), Some(&b"T"[..]));
        assert_eq!(c.to_bytes(), b"a=T,f=100,i=7,q=2");
        let mut c = c;
        c.set(b'f', 32);
        c.set(b'c', 4);
        c.remove(b'q');
        assert_eq!(c.to_bytes(), b"a=T,f=32,i=7,c=4");
        assert!(Control::parse(b"a=T,bogus").is_none());
        assert!(Control::parse(b"").unwrap().only(b"mq"));
        assert!(!c.only(b"mq"));
    }

    #[test]
    fn a_png_size_is_read_from_its_header() {
        assert_eq!(png_size(&png_bytes(30, 20)), Some((30, 20)));
        assert_eq!(png_size(b"not a png at all, not at all."), None);
    }

    #[test]
    fn a_picture_without_columns_covers_the_cells_its_true_size_needs() {
        // 100 x 40 real pixels, cells of 8 x 16: 13 columns, 3 rows; the true size is kept for the drawing.
        let mut c = Control::parse(b"a=T,f=100,i=3").unwrap();
        let placed = rewrite_display(
            &mut c,
            Geometry {
                original: (100, 40),
                stand_in: (100, 40),
                cell: (8, 16),
            },
        );
        assert_eq!((c.num(b'c'), c.num(b'r')), (Some(13), Some(3)));
        assert_eq!(placed.size, Some([100.0, 40.0]));
        assert_eq!(placed.source, [0, 0, 100, 40]);
        // Only the columns: the height follows the shape (4 columns = 32 px wide, 40 * 32 / 100 = 13 px tall).
        let mut c = Control::parse(b"a=p,i=3,c=4").unwrap();
        let placed = rewrite_display(
            &mut c,
            Geometry {
                original: (100, 40),
                stand_in: (100, 40),
                cell: (8, 16),
            },
        );
        assert_eq!((c.num(b'c'), c.num(b'r')), (Some(4), Some(1)));
        assert_eq!(placed.size, Some([32.0, 13.0]));
        // Only the rows.
        let mut c = Control::parse(b"a=p,i=3,r=2").unwrap();
        let placed = rewrite_display(
            &mut c,
            Geometry {
                original: (100, 40),
                stand_in: (100, 40),
                cell: (8, 16),
            },
        );
        assert_eq!((c.num(b'c'), c.num(b'r')), (Some(10), Some(2)));
        assert_eq!(placed.size, Some([80.0, 32.0]));
    }

    #[test]
    fn a_picture_with_columns_and_rows_keeps_libghostty_in_charge() {
        let mut c = Control::parse(b"a=T,f=100,i=3,c=5,r=2,X=3,Y=4").unwrap();
        let placed = rewrite_display(
            &mut c,
            Geometry {
                original: (100, 40),
                stand_in: (50, 20),
                cell: (8, 16),
            },
        );
        assert_eq!((c.num(b'c'), c.num(b'r')), (Some(5), Some(2)));
        assert_eq!(placed.size, None);
        // A virtual placement is laid out in cells too.
        let mut c = Control::parse(b"a=T,U=1,i=3,c=5,r=2").unwrap();
        assert_eq!(
            rewrite_display(
                &mut c,
                Geometry {
                    original: (100, 40),
                    stand_in: (50, 20),
                    cell: (8, 16)
                }
            )
            .size,
            None
        );
    }

    #[test]
    fn a_source_rectangle_is_scaled_to_the_stand_in() {
        // The real picture is 1000 x 500, the stand-in 100 x 50: a 200 x 100 piece at (500, 250) becomes 20 x 10 at (50, 25).
        let mut c = Control::parse(b"a=T,f=100,i=3,x=500,y=250,w=200,h=100").unwrap();
        let placed = rewrite_display(
            &mut c,
            Geometry {
                original: (1000, 500),
                stand_in: (100, 50),
                cell: (8, 16),
            },
        );
        assert_eq!(
            [c.num(b'x'), c.num(b'y'), c.num(b'w'), c.num(b'h')],
            [Some(50), Some(25), Some(20), Some(10)]
        );
        assert_eq!(placed.source, [50, 25, 20, 10]);
        // The piece is 200 x 100 real pixels: 25 columns, 7 rows.
        assert_eq!((c.num(b'c'), c.num(b'r')), (Some(25), Some(7)));
    }

    #[test]
    fn plain_bytes_pass_unchanged() {
        let mut store = Pictures::new(options("plain", 0)).unwrap();
        let mut out = Vec::new();
        let text = b"hello \x1b[31mred\x1b[0m \x1b]0;title\x07 \x1b_Xother apc\x1b\\ done \x1b";
        store.feed(text, &mut out);
        // The last lone ESC is held back until the next byte says what it is.
        assert_eq!(&out[..], &text[..text.len() - 1]);
        store.feed(b"[1m", &mut out);
        assert_eq!(&out[..], &[&text[..], b"[1m"].concat()[..]);
    }

    #[test]
    fn the_filter_gives_the_same_result_however_the_stream_is_cut() {
        let png = png_bytes(64, 64);
        let mut stream = b"before ".to_vec();
        stream.extend(transmit("i=9,c=4,r=2", &png));
        stream.extend_from_slice(b" after \x1b_Ga=d\x1b\\ \x1b[1;1H");
        let whole = {
            let mut store = Pictures::new(options("cut-a", 0)).unwrap();
            store.set_cell(8, 16);
            let mut out = Vec::new();
            store.feed(&stream, &mut out);
            out
        };
        assert!(
            whole.windows(5).any(|w| w == b"f=32,"),
            "the picture was replaced by its stand-in"
        );
        for size in [1, 2, 3, 7, 50] {
            let mut store = Pictures::new(options(&format!("cut-{size}"), 0)).unwrap();
            store.set_cell(8, 16);
            let mut out = Vec::new();
            for piece in stream.chunks(size) {
                store.feed(piece, &mut out);
            }
            assert_eq!(out, whole, "pieces of {size} bytes");
        }
    }

    #[test]
    fn a_chunked_transmission_is_held_back_and_replaced() {
        let png = png_bytes(64, 64);
        let b64 = BASE64.encode(&png);
        let (a, b) = b64.split_at(b64.len() / 2);
        let mut store = Pictures::new(options("chunked", 0)).unwrap();
        store.set_cell(8, 16);
        let mut out = Vec::new();
        store.feed(
            format!("\x1b_Ga=T,f=100,i=5,m=1;{a}\x1b\\").as_bytes(),
            &mut out,
        );
        assert!(out.is_empty(), "the first chunk is held back");
        store.feed(format!("\x1b_Gm=0;{b}\x1b\\").as_bytes(), &mut out);
        assert!(!out.is_empty());
        assert!(
            !out.windows(a.len().min(40))
                .any(|w| w == &a.as_bytes()[..a.len().min(40)]),
            "the picture itself is gone"
        );
        assert_eq!(store.len(), 1);
        // Something else in the middle of a transmission: everything is passed on unchanged.
        let mut store = Pictures::new(options("chunked-broken", 0)).unwrap();
        store.set_cell(8, 16);
        let mut out = Vec::new();
        let first = format!("\x1b_Ga=T,f=100,i=5,m=1;{a}\x1b\\");
        store.feed(first.as_bytes(), &mut out);
        store.feed(b"text", &mut out);
        assert_eq!(out, [first.as_bytes(), b"text"].concat());
        assert!(store.is_empty());
    }

    #[test]
    fn a_stand_in_is_sent_in_chunks_that_add_up() {
        let control = Control::parse(b"a=t,f=32,s=100,v=100,i=2").unwrap();
        let bytes = stand_in_command(&control, (100, 100));
        let text = String::from_utf8(bytes).unwrap();
        let commands: Vec<&str> = text.split("\x1b\\").filter(|c| !c.is_empty()).collect();
        // 40,000 bytes of pixels = 53,336 characters of base64 = 14 chunks of at most 4096.
        assert_eq!(commands.len(), 14);
        assert!(commands[0].starts_with("\x1b_Ga=t,f=32,s=100,v=100,i=2,m=1;"));
        assert!(commands[1].starts_with("\x1b_Gm=1;") && commands[13].starts_with("\x1b_Gm=0;"));
        let total: usize = commands
            .iter()
            .map(|c| c.split(';').nth(1).unwrap().len())
            .sum();
        assert_eq!(total, 53_336);
        // A small stand-in is one command with no `m`.
        let one = stand_in_command(&control, (8, 8));
        assert!(!String::from_utf8(one).unwrap().contains("m="));
    }

    #[test]
    fn a_big_picture_costs_libghostty_only_its_stand_in() {
        let (mut plain, mut kept) = pair("memory");
        let png = png_bytes(1000, 800);
        let command = transmit("i=4", &png);
        plain.write(&command);
        kept.write(&command);
        assert_eq!(
            kept.take_replies(),
            plain.take_replies(),
            "the program is answered the same"
        );
        assert_eq!(kept.cursor_position(), plain.cursor_position());
        // Stored: the original is on disk, whole.
        let picture = kept.picture(4).expect("the picture is stored");
        assert_eq!(
            (picture.original.width, picture.original.height),
            (1000, 800)
        );
        assert_eq!(std::fs::read(&picture.original.path).unwrap(), png);
        // libghostty holds 3.2 MB of pixels for the real picture and a small fraction of that for the stand-in.
        let real = plain.memory().unwrap().image_bytes;
        let stand_in = kept.memory().unwrap().image_bytes;
        assert!(real >= 3_000_000, "{real}");
        assert!(stand_in * 10 < real, "{stand_in} against {real}");
        // The stand-in is a few hundred bytes and keeps the shape of the picture (1000 x 800 is 5 : 4).
        assert!(
            stand_in <= u64::from(STAND_IN_SIDE * STAND_IN_SIDE * 4),
            "{stand_in}"
        );
        let shape = picture.original.stand_in;
        assert_eq!(shape.0, STAND_IN_SIDE);
        assert_eq!(u64::from(shape.1), (u64::from(STAND_IN_SIDE) * 4 + 2) / 5);
    }

    #[test]
    fn ten_big_pictures_cost_libghostty_a_few_kilobytes() {
        let (_, mut kept) = pair("ten");
        for n in 0..10u32 {
            kept.write(&transmit(&format!("i={}", 20 + n), &png_bytes(1000, 750)));
        }
        let stand_ins = kept.memory().unwrap().image_bytes;
        assert_eq!(
            stand_ins,
            10 * 16 * 12 * 4,
            "ten stand-ins of 16 x 12 pixels"
        );
    }

    /// A burst of pictures sent in chunks with text between them, sweeping after every write (as the
    /// view does on every paint), is laid out exactly like the same stream on a terminal without the store.
    #[test]
    fn a_burst_of_pictures_is_laid_out_like_the_plain_terminal() {
        let (mut plain, mut kept) = pair("burst");
        let png = png_bytes(800, 600);
        let b64 = BASE64.encode(&png);
        for n in 0..12u32 {
            let text = format!("\r\nbig {n}: ");
            plain.write(text.as_bytes());
            kept.write(text.as_bytes());
            kept.sweep_pictures();
            let mut rest = b64.as_str();
            let mut first = true;
            while !rest.is_empty() {
                let (part, tail) = rest.split_at(rest.len().min(4096));
                rest = tail;
                let more = u8::from(!rest.is_empty());
                let head = if first {
                    format!("a=T,f=100,i={},c=20,q=2,m={more}", 100 + n)
                } else {
                    format!("m={more}")
                };
                first = false;
                let command = format!("\x1b_G{head};{part}\x1b\\").into_bytes();
                plain.write(&command);
                kept.write(&command);
                kept.sweep_pictures();
            }
            plain.write(b"\r\n");
            kept.write(b"\r\n");
            kept.sweep_pictures();
            assert_eq!(
                kept.cursor_position(),
                plain.cursor_position(),
                "picture {n}"
            );
        }
        // The text of every row, scrollback included, is the same, and the pictures that are still in
        // reach (the last ones) are still stored.
        assert_eq!(rows_of(&mut kept), rows_of(&mut plain));
        let stored = (100..112).filter(|id| kept.picture(*id).is_some()).count();
        assert!(stored >= 1, "the pictures on the screen are still stored");
    }

    /// Every row of a terminal, scrollback first, as text.
    fn rows_of(vt: &mut crate::vt::Vt) -> Vec<String> {
        vt.scroll_viewport(-100_000);
        let total = vt.scrollbar().total as usize;
        let mut out = Vec::new();
        while out.len() < total {
            let frame = vt.frame();
            for row in &frame.rows {
                out.push(row.iter().map(|c| c.text.as_str()).collect::<String>());
            }
            vt.scroll_viewport(frame.rows.len() as isize);
        }
        out.truncate(total);
        out
    }

    #[test]
    fn the_stand_in_lays_out_like_the_real_picture() {
        // Native size, columns only, rows only, columns and rows, with an offset, with a source rectangle.
        let cases = [
            "i=4",
            "i=4,c=6",
            "i=4,r=3",
            "i=4,c=6,r=3",
            "i=4,c=6,X=3,Y=5",
            "i=4,x=10,y=20,w=100,h=60",
            "i=4,x=10,y=20,w=100,h=60,c=5",
        ];
        for keys in cases {
            let (mut plain, mut kept) = pair("layout");
            // The real picture is bigger than its stand-in's side, so the two really differ.
            let png = png_bytes(300, 200);
            let command = transmit(keys, &png);
            for vt in [&mut plain, &mut kept] {
                vt.write(b"\x1b[3;5H");
                vt.write(&command);
                vt.write(b"X");
            }
            assert_eq!(
                kept.cursor_position(),
                plain.cursor_position(),
                "{keys}: the cursor"
            );
            let (p, k) = (plain.placements(), kept.placements());
            assert_eq!(p.len(), 1, "{keys}");
            assert_eq!(k.len(), 1, "{keys}");
            assert_eq!(
                (k[0].col, k[0].row),
                (p[0].col, p[0].row),
                "{keys}: where it starts"
            );
            // libghostty's own box is whole cells; the drawing side uses the true size from `placed`.
            let placed = kept.picture(4).unwrap().placed.expect("placed");
            if let Some([w, h]) = placed.size {
                assert!(
                    w <= k[0].width as f32 + 0.5 && h <= k[0].height as f32 + 0.5,
                    "{keys}: true size fits the box"
                );
                assert!(
                    k[0].width as f32 - w < 8.5 && k[0].height as f32 - h < 16.5,
                    "{keys}: and is within a cell of it"
                );
            } else {
                assert_eq!(
                    (k[0].width, k[0].height),
                    (p[0].width, p[0].height),
                    "{keys}: the box is the same"
                );
            }
        }
    }

    #[test]
    fn a_placement_of_a_stored_picture_is_rewritten_and_a_replacement_forgets_it() {
        let (mut plain, mut kept) = pair("place");
        let png = png_bytes(300, 200);
        let mut transmit_only = b"\x1b_Ga=t,f=100,i=4;".to_vec();
        transmit_only.extend_from_slice(BASE64.encode(&png).as_bytes());
        transmit_only.extend_from_slice(b"\x1b\\");
        for vt in [&mut plain, &mut kept] {
            vt.write(&transmit_only);
            vt.write(b"\x1b[2;2H\x1b_Ga=p,i=4,c=10\x1b\\");
        }
        assert_eq!(kept.cursor_position(), plain.cursor_position());
        assert_eq!(kept.placements().len(), 1);
        // A small picture with the same id replaces it: the stored original is dropped.
        let small = png_bytes(8, 8);
        // The store takes everything here (min 0), so the new picture is stored, not forgotten: it replaces the old one.
        kept.write(&transmit("i=4", &small));
        assert_eq!(kept.picture(4).unwrap().original.width, 8);
        // Passed on unchanged: a picture from a file is libghostty's own business and forgets the stored one.
        kept.write(b"\x1b_Ga=t,t=f,f=100,i=4;L25vcGU=\x1b\\");
        assert!(kept.picture(4).is_none());
    }

    #[test]
    fn pictures_below_the_minimum_and_other_media_pass_on() {
        let mut kept = crate::vt::Vt::new(40, 20);
        assert!(kept.keep_pictures(options("minimum", MIN_ORIGINAL_BYTES)));
        kept.resize(40, 20, 8, 16);
        kept.write(&transmit("i=1", &png_bytes(16, 16)));
        assert!(kept.picture(1).is_none(), "16 x 16 is too small to bother");
        assert_eq!(kept.placements().len(), 1, "libghostty has it itself");
        // Before the size is known nothing is taken over.
        let mut fresh = crate::vt::Vt::new(40, 20);
        assert!(fresh.keep_pictures(options("minimum-fresh", 0)));
        fresh.write(&transmit("i=2", &png_bytes(64, 64)));
        assert!(fresh.picture(2).is_none());
    }

    #[test]
    fn the_disk_budget_drops_the_oldest_picture() {
        let mut kept = crate::vt::Vt::new(40, 20);
        let mut o = options("budget", 0);
        // Five different pictures (the same one sent five times would be stored once), room for about three.
        o.budget = 3 * png_bytes(64, 65).len() as u64 + 10;
        assert!(kept.keep_pictures(o));
        kept.resize(40, 20, 8, 16);
        for id in 1..=5 {
            kept.write(&transmit(&format!("i={id}"), &png_bytes(64, 60 + id)));
        }
        assert!(
            kept.picture(1).is_none() && kept.picture(2).is_none(),
            "the oldest are gone"
        );
        assert!(kept.picture(5).is_some());
    }

    /// A kept terminal's store (for the tests of what is stored).
    fn store_of(vt: &crate::vt::Vt) -> &Pictures {
        vt.pictures().expect("the terminal keeps pictures")
    }

    #[test]
    fn the_same_picture_sent_again_is_stored_once() {
        let mut kept = crate::vt::Vt::new(40, 20);
        assert!(kept.keep_pictures(options("same-again", 0)));
        kept.resize(40, 20, 8, 16);
        let png = png_bytes(64, 64);
        kept.write(&transmit("i=1", &png));
        let first = kept.picture(1).unwrap().original.serial;
        let one_file = store_of(&kept).disk_used();
        // A viewer that redraws sends the very same bytes again, many times.
        for _ in 0..20 {
            kept.write(&transmit("i=1", &png));
        }
        let again = kept.picture(1).unwrap();
        assert_eq!(again.original.serial, first, "still the one file");
        assert_eq!(store_of(&kept).file_count(), 1);
        assert_eq!(store_of(&kept).disk_used(), one_file);
        assert!(again.original.path.exists());
        assert_eq!(kept.placements().len(), 1, "libghostty has its stand-in");
        // The age queue does not grow without limit either.
        assert!(store_of(&kept).age_len() <= 4 + 64);
    }

    #[test]
    fn two_image_ids_with_the_same_picture_share_a_file_until_the_last_is_gone() {
        let mut kept = crate::vt::Vt::new(40, 20);
        assert!(kept.keep_pictures(options("two-ids", 0)));
        kept.resize(40, 20, 8, 16);
        let png = png_bytes(64, 64);
        kept.write(&transmit("i=1", &png));
        kept.write(&transmit("i=2", &png));
        let (a, b) = (kept.picture(1).unwrap(), kept.picture(2).unwrap());
        assert_eq!(a.original.serial, b.original.serial);
        assert_eq!(a.original.path, b.original.path);
        assert_eq!(
            (store_of(&kept).len(), store_of(&kept).file_count()),
            (2, 1)
        );
        // Another picture under id 1 lets go of the shared file, but id 2 still needs it.
        kept.write(&transmit("i=1", &png_bytes(64, 70)));
        assert!(b.original.path.exists());
        assert_eq!(store_of(&kept).file_count(), 2);
        assert_ne!(kept.picture(1).unwrap().original.serial, b.original.serial);
        // Now id 2 changes too: the first file has no user left and goes.
        kept.write(&transmit("i=2", &png_bytes(64, 71)));
        assert!(!b.original.path.exists());
        assert_eq!(store_of(&kept).file_count(), 2);
        assert_eq!(store_of(&kept).len(), 2);
    }

    #[test]
    fn the_same_bytes_in_another_shape_are_another_picture() {
        let mut kept = crate::vt::Vt::new(40, 20);
        assert!(kept.keep_pictures(options("shapes", 0)));
        kept.resize(40, 20, 8, 16);
        let pixels = vec![9u8; 100 * 50 * 4];
        let send = |id: u32, s: u32, v: u32| {
            let mut out = format!("\x1b_Ga=t,f=32,s={s},v={v},i={id};").into_bytes();
            out.extend_from_slice(BASE64.encode(&pixels).as_bytes());
            out.extend_from_slice(b"\x1b\\");
            out
        };
        kept.write(&send(1, 100, 50));
        kept.write(&send(2, 50, 100));
        kept.write(&send(3, 100, 50));
        let serial = |id| kept.picture(id).unwrap().original.serial;
        assert_ne!(serial(1), serial(2), "a tall picture is not a wide one");
        assert_eq!(serial(1), serial(3));
        assert_eq!(store_of(&kept).file_count(), 2);
    }

    #[test]
    fn a_picture_that_is_already_stored_costs_no_room_in_the_budget() {
        let mut kept = crate::vt::Vt::new(40, 20);
        let mut o = options("shared-budget", 0);
        let png = png_bytes(64, 64);
        o.budget = png.len() as u64 + 10;
        assert!(kept.keep_pictures(o));
        kept.resize(40, 20, 8, 16);
        for id in 1..=6 {
            kept.write(&transmit(&format!("i={id}"), &png));
        }
        assert_eq!(
            store_of(&kept).len(),
            6,
            "all six share the one file that fits"
        );
        assert_eq!(store_of(&kept).file_count(), 1);
    }

    #[test]
    fn small_pictures_are_stored_too_but_under_24_kb_are_not() {
        let mut kept = crate::vt::Vt::new(40, 20);
        let o = Options {
            dir: std::env::temp_dir()
                .join(format!("dogr-pictures-test-{}-small", std::process::id())),
            min_original: MIN_ORIGINAL_BYTES,
            budget: DISK_BUDGET,
        };
        assert!(kept.keep_pictures(o));
        kept.resize(40, 20, 8, 16);
        // 80 x 80 pixels: 25,600 bytes decoded, just over 24 KB (the old limit was 256 KB).
        kept.write(&transmit("i=1", &png_bytes(80, 80)));
        assert!(kept.picture(1).is_some(), "a small picture is stored");
        // 60 x 60 pixels: 14,400 bytes, under 24 KB: not worth a file.
        kept.write(&transmit("i=2", &png_bytes(60, 60)));
        assert!(
            kept.picture(2).is_none(),
            "a tiny picture stays in libghostty"
        );
        assert_eq!(kept.placements().len(), 2);
    }

    #[test]
    fn the_folder_goes_away_with_the_store() {
        let o = options("folder", 0);
        let dir = o.dir.clone();
        let mut store = Pictures::new(o).unwrap();
        store.set_cell(8, 16);
        let mut out = Vec::new();
        store.feed(&transmit("i=1", &png_bytes(64, 64)), &mut out);
        assert!(dir.is_dir() && std::fs::read_dir(&dir).unwrap().count() == 1);
        drop(store);
        assert!(!dir.exists());
    }

    #[test]
    fn the_folders_of_dead_processes_are_swept() {
        let base = std::env::temp_dir().join(format!("dogr-sweep-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for name in [
            "dogr-pictures-111",
            "dogr-pictures-222",
            "dogr-pictures-notanumber",
            "other",
        ] {
            std::fs::create_dir_all(base.join(name).join("1")).unwrap();
        }
        sweep_in(&base, 333, |pid| pid == 222);
        assert!(!base.join("dogr-pictures-111").exists(), "111 is dead");
        assert!(base.join("dogr-pictures-222").exists(), "222 is alive");
        assert!(base.join("dogr-pictures-notanumber").exists() && base.join("other").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn every_stored_format_decodes_to_the_same_pixels() {
        let dir = std::env::temp_dir().join(format!("dogr-decode-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let make = |name: &str, bytes: &[u8], format, zlib| {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            Original {
                serial: 1,
                id: 1,
                path,
                width: 3,
                height: 2,
                format,
                zlib,
                stand_in: (3, 2),
            }
        };
        let rgba: Vec<u8> = (0..6)
            .flat_map(|n| [n * 10, n * 10 + 1, n * 10 + 2, 200])
            .collect();
        let want: Vec<u8> = rgba
            .chunks(4)
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect();
        let png = {
            let mut out = Vec::new();
            let mut encoder = png::Encoder::new(&mut out, 3, 2);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&rgba)
                .unwrap();
            out
        };
        let zipped = {
            use std::io::Write;
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            z.write_all(&rgba).unwrap();
            z.finish().unwrap()
        };
        assert_eq!(
            decode(&make("a.png", &png, Format::Png, false))
                .unwrap()
                .bgra,
            want
        );
        assert_eq!(
            decode(&make("a.rgba", &rgba, Format::Rgba, false))
                .unwrap()
                .bgra,
            want
        );
        assert_eq!(
            decode(&make("a.z", &zipped, Format::Rgba, true))
                .unwrap()
                .bgra,
            want
        );
        let rgb: Vec<u8> = rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let want_rgb: Vec<u8> = rgba
            .chunks(4)
            .flat_map(|p| [p[2], p[1], p[0], 255])
            .collect();
        assert_eq!(
            decode(&make("a.rgb", &rgb, Format::Rgb, false))
                .unwrap()
                .bgra,
            want_rgb
        );
        assert!(decode(&make("bad.rgb", &rgb[..5], Format::Rgb, false)).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_decoded_picture_is_cropped_and_clamped() {
        let bgra: Vec<u8> = (0..4u8 * 3).flat_map(|n| [n, 0, 0, 255]).collect();
        let d = Decoded {
            width: 4,
            height: 3,
            bgra,
        };
        let (w, h, part) = d.crop([1, 1, 2, 2]).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            part.chunks(4).map(|p| p[0]).collect::<Vec<_>>(),
            vec![5, 6, 9, 10]
        );
        // Past the edge: clamped; nothing left: none.
        let (w, h, _) = d.crop([3, 2, 10, 10]).unwrap();
        assert_eq!((w, h), (1, 1));
        assert!(d.crop([4, 0, 1, 1]).is_none());
    }

    /// Writes a1 transmit-and-place of a PNG with image id `id` in a 10 x 3 cell box.
    fn show(vt: &mut crate::vt::Vt, id: u32) {
        vt.write(&transmit(&format!("i={id},c=10,r=3"), &png_bytes(64, 64)));
    }

    /// herdr-app#661 for the stored pictures: a redraw inside a synchronized-output hold deletes the picture and sends
    /// it again; the frame being shown keeps the stored original, and nothing is swept before the hold is over.
    // TEST:vt[pictures_hold_still_during_synchronized_output]
    #[test]
    fn a_stored_picture_stays_for_the_frame_that_is_held() {
        let (_, mut kept) = pair("held");
        show(&mut kept, 1);
        kept.write(b"\x1b[?2026h\x1b_Ga=d,d=I,i=1,q=2\x1b\\\x1b[2J");
        assert!(kept.render_hold_deadline().is_some());
        assert_eq!(
            kept.placements().len(),
            1,
            "the picture is still in the frame"
        );
        assert!(kept.picture(1).is_some(), "and its original is still known");
        assert_eq!(
            kept.sweep_pictures(),
            0,
            "nothing is judged while the redraw is half done"
        );
        // The redraw sends the same picture again and ends: the new frame has it, once.
        show(&mut kept, 1);
        kept.write(b"\x1b[?2026l");
        assert_eq!(kept.placements().len(), 1);
        assert!(kept.picture(1).is_some());
        assert_eq!(kept.sweep_pictures(), 0);
        assert!(kept.picture(1).unwrap().original.path.is_file());
    }

    /// What pi's terminal library sends for a picture: chunks of 4096 base64 characters, `C=1`, `q=2`, an image id and the
    /// size in cells, inside a synchronized-output block, then blank lines for the picture's rows.
    fn pi_like(png: &[u8], id: u32, columns: u32, rows: u32) -> Vec<u8> {
        let b64 = BASE64.encode(png);
        let params = format!("a=T,f=100,q=2,C=1,c={columns},r={rows},i={id}");
        let mut out = b"\x1b[?2026h".to_vec();
        let mut offset = 0;
        while offset < b64.len() {
            let end = (offset + 4096).min(b64.len());
            let part = &b64[offset..end];
            let command = if offset == 0 && end == b64.len() {
                format!("\x1b_G{params};{part}\x1b\\")
            } else if offset == 0 {
                format!("\x1b_G{params},m=1;{part}\x1b\\")
            } else if end == b64.len() {
                format!("\x1b_Gm=0;{part}\x1b\\")
            } else {
                format!("\x1b_Gm=1;{part}\x1b\\")
            };
            out.extend_from_slice(command.as_bytes());
            offset = end;
        }
        for _ in 0..rows {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"\x1b[?2026l");
        out
    }

    /// A PNG of noise (it does not compress), so that it is far above the minimum for a stored original.
    fn noise_png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, w, h);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let mut x: u32 = 12345;
            let data: Vec<u8> = (0..w * h * 3)
                .map(|_| {
                    x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (x >> 24) as u8
                })
                .collect();
            writer.write_image_data(&data).unwrap();
        }
        out
    }

    /// The picture pi draws for a tool result must be on screen: placed once, as the plain terminal places it.
    // TEST:vt[a_picture_sent_the_way_pi_sends_it_is_placed]
    #[test]
    fn a_picture_sent_the_way_pi_sends_it_is_placed() {
        for (name, png) in [
            ("pi-big", noise_png(200, 200)),
            ("pi-small", png_bytes(40, 40)),
        ] {
            let (mut plain, unused) = pair(name);
            // The real minimum, not the test's zero.
            drop(unused);
            let mut kept = crate::vt::Vt::new(40, 20);
            assert!(kept.keep_pictures(options(name, MIN_ORIGINAL_BYTES)));
            kept.resize(40, 20, 8, 16);
            let bytes = pi_like(&png, 4242, 24, 10);
            plain.write(&bytes);
            kept.write(&bytes);
            assert_eq!(
                plain.placements().len(),
                1,
                "{name}: the plain terminal places it"
            );
            assert_eq!(
                kept.placements().len(),
                1,
                "{name}: the store places it too"
            );
            let (a, b) = (&plain.placements()[0], &kept.placements()[0]);
            assert_eq!(
                (a.col, a.row, a.width, a.height),
                (b.col, b.row, b.width, b.height),
                "{name}"
            );
        }
    }

    /// Manual check (run with `--release`): what the terminal itself pays when pi repaints a whole transcript that holds
    /// many pictures, as it does every frame while a streaming answer is taller than the screen
    /// (earendil-works/pi#9255). One such frame is `ESC[2J ESC[H ESC[3J` and every picture again. It prints the time of
    /// one frame for a plain terminal and for the picture store; it asserts nothing (timings differ per machine):
    /// `cargo test --release -p dogr-term a_full_repaint_of_a_picture_heavy_transcript -- --ignored --nocapture`.
    #[test]
    #[ignore = "manual performance check, prints timings"]
    fn a_full_repaint_of_a_picture_heavy_transcript() {
        use std::time::Instant;
        let png = noise_png(260, 260);
        for count in [20u32, 100, 400] {
            let mut frame = b"\x1b[2J\x1b[H\x1b[3J".to_vec();
            for i in 0..count {
                frame.extend_from_slice(&pi_like(&png, 1000 + i, 24, 10));
            }
            let (mut plain, unused) = pair("flood");
            drop(unused);
            let mut kept = crate::vt::Vt::new(120, 50);
            assert!(kept.keep_pictures(options("flood-kept", MIN_ORIGINAL_BYTES)));
            plain.resize(120, 50, 8, 16);
            kept.resize(120, 50, 8, 16);
            let time = |vt: &mut crate::vt::Vt| {
                // The first frame stores the pictures; the later ones are repeats of the same pictures, as in real life.
                vt.write(&frame);
                let started = Instant::now();
                for _ in 0..3 {
                    vt.write(&frame);
                    let _ = vt.frame();
                }
                started.elapsed() / 3
            };
            let plain_time = time(&mut plain);
            let kept_time = time(&mut kept);
            // The same frame as the view takes it: a time budget per turn (see `crate::backlog`). The longest turn is
            // how long the window can be stopped; the number of turns times the rest between them is how long the
            // pane takes to catch up.
            let mut backlog = crate::backlog::Backlog::new();
            backlog.push(frame.clone());
            let (mut worst, mut turns) = (std::time::Duration::ZERO, 0);
            while !backlog.is_empty() {
                let started = Instant::now();
                backlog.drain(
                    crate::backlog::BUDGET,
                    || started.elapsed(),
                    |piece| kept.write(piece),
                );
                worst = worst.max(started.elapsed());
                turns += 1;
            }
            eprintln!(
                "{count} pictures, {:.1} MB per frame: plain terminal {plain_time:?}, with the picture store {kept_time:?}; in turns: longest {worst:?}, {turns} turns",
                frame.len() as f64 / 1e6
            );
        }
    }

    #[test]
    fn a_picture_nobody_can_scroll_back_to_is_dropped() {
        let (_, mut kept) = pair("scrolled-out");
        show(&mut kept, 1);
        let file = kept.picture(1).unwrap().original.path.clone();
        assert!(file.is_file());
        assert_eq!(kept.sweep_pictures(), 0, "it is on the screen");
        // Pushed into the scrollback it can still be scrolled back to.
        kept.write("\r\n".repeat(40).as_bytes());
        assert_eq!(kept.sweep_pictures(), 0, "it is in the scrollback");
        assert!(kept.picture(1).is_some() && file.is_file());
        // Erasing the scrollback takes the placement away, and the file with it.
        kept.write(b"\x1b[3J");
        assert_eq!(kept.sweep_pictures(), 1);
        assert!(kept.picture(1).is_none());
        assert!(!file.exists(), "the file goes with the picture");
    }

    #[test]
    fn a_picture_pruned_from_the_scrollback_is_dropped() {
        let (_, mut kept) = pair("pruned");
        show(&mut kept, 1);
        let file = kept.picture(1).unwrap().original.path.clone();
        // More lines than the scrollback keeps: the rows that held the picture are pruned.
        for _ in 0..40 {
            kept.write(
                "line of text that fills a row of the screen....\r\n"
                    .repeat(2000)
                    .as_bytes(),
            );
        }
        assert_eq!(
            kept.sweep_pictures(),
            1,
            "the scrollback no longer reaches it"
        );
        assert!(kept.picture(1).is_none() && !file.exists());
    }

    #[test]
    fn a_picture_that_waits_for_its_placement_is_kept() {
        let (_, mut kept) = pair("waiting");
        let mut only = b"\x1b_Ga=t,f=100,i=2;".to_vec();
        only.extend_from_slice(BASE64.encode(png_bytes(64, 64)).as_bytes());
        only.extend_from_slice(b"\x1b\\");
        kept.write(&only);
        assert_eq!(
            kept.sweep_pictures(),
            0,
            "not placed yet, so nothing was lost"
        );
        kept.write(b"\x1b_Ga=p,i=2,c=4,r=2\x1b\\");
        assert_eq!(kept.sweep_pictures(), 0);
        assert!(kept.picture(2).is_some());
        // A program that deletes the picture (with its data) ends its life too.
        kept.write(b"\x1b_Ga=d,d=I,i=2\x1b\\");
        assert_eq!(kept.sweep_pictures(), 1);
        assert!(kept.picture(2).is_none());
        // And clearing the screen takes the placement of a picture that was shown.
        show(&mut kept, 3);
        kept.write(b"\x1b[2J");
        assert_eq!(kept.sweep_pictures(), 1);
        assert!(kept.picture(3).is_none());
    }

    #[test]
    fn the_alternate_screen_takes_its_pictures_with_it() {
        let mut store = Pictures::new(options("alternate", 0)).unwrap();
        store.set_cell(8, 16);
        let mut out = Vec::new();
        store.set_screen(true);
        store.feed(&transmit("i=1,c=4,r=2", &png_bytes(64, 64)), &mut out);
        store.set_screen(false);
        store.feed(&transmit("i=2,c=4,r=2", &png_bytes(64, 64)), &mut out);
        let live: HashSet<u32> = [2].into_iter().collect();
        // Back on the primary screen: libghostty holds picture 2 only, the alternate screen's picture is gone.
        assert_eq!(store.sweep(false, &live, &|id| id == 2), 1);
        assert!(store.picture(1).is_none() && store.picture(2).is_some());
        // On the alternate screen the primary screen's picture cannot be looked at, so it stays.
        assert_eq!(store.sweep(true, &HashSet::new(), &|_| false), 0);
        assert!(store.picture(2).is_some());
    }
}
