//! Turns what was said in a conversation into text for a terminal screen: a question on a ground of its own, an answer's
//! Markdown as styled lines, and over each a head line that can be clicked. The conversation panel feeds the result to a read-only terminal view, so the text is
//! selected, copied and coloured like any other terminal text.
//!
//! Two rules keep it safe and useful:
//! - No control character of the text ever reaches the screen ([`emit`] drops them), so a session file cannot move the
//!   cursor, write the clipboard or fake a link.
//! - Paragraphs are wrapped here, between words; the lines of a code block are not. The terminal wraps those itself and
//!   remembers that it did, so a long command copied out of the panel is still one line.
//!
//! Colours are the sixteen of the theme, never literal ones; the ground of a question is mixed from the theme's page and
//! text colours by the caller.
// TEST:turn_text::tests
use markdown::mdast::{AlignKind, List, Node, Table};
use markdown::{ParseOptions, to_mdast};
use std::sync::Arc;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The narrowest screen the text is laid out for; a narrower one gets lines the terminal wraps.
const MIN_WIDTH: usize = 16;

/// How deep blocks may sit in each other (a list in a quote in a list ...) before the rest is written as plain text.
const MAX_DEPTH: usize = 12;

/// The narrowest a table column may become before the table is written as a list of its cells.
const MIN_COLUMN: usize = 6;

/// The most lines of one question that are shown; a pasted log should not push the answers away.
const QUESTION_LINES: usize = 40;

/// How many letters and digits of a message are enough to find it on a screen.
const START_CHARS: usize = 24;

/// The width a message is laid out for when only its first letters are wanted.
const START_WIDTH: usize = 200;

/// Theme colour 1 (red): an error.
const RED: u8 = 1;
/// Theme colour 2 (green): the lines of a code block.
const GREEN: u8 = 2;
/// Theme colour 3 (yellow): the note that the person stopped the agent.
const YELLOW: u8 = 3;
/// Theme colour 4 (blue): headings and links.
const BLUE: u8 = 4;
/// Theme colour 6 (cyan): the head line of a question, and code inside a sentence.
const CYAN: u8 = 6;

/// How a piece of text looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Style {
    /// Bold.
    bold: bool,
    /// Italic.
    italic: bool,
    /// Underlined.
    underline: bool,
    /// Struck through.
    strike: bool,
    /// Dimmed.
    dim: bool,
    /// One of the theme's sixteen colours; `None` is the text colour.
    ink: Option<u8>,
}

impl Style {
    /// Dimmed text in the text colour: rules, borders, small notes.
    const DIM: Style = Style {
        bold: false,
        italic: false,
        underline: false,
        strike: false,
        dim: true,
        ink: None,
    };

    /// Text in one of the theme's colours.
    ///
    /// # Parameters
    /// - `ink`: the colour's number, 0 to 7.
    fn ink(ink: u8) -> Style {
        Style {
            ink: Some(ink),
            ..Style::default()
        }
    }
}

/// A piece of text with one look.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Span {
    /// The text.
    text: String,
    /// Its look.
    style: Style,
    /// The address it opens, if any.
    link: Option<Arc<str>>,
}

impl Span {
    /// A piece without a link.
    ///
    /// # Parameters
    /// - `text`: the text.
    /// - `style`: its look.
    fn new(text: impl Into<String>, style: Style) -> Span {
        Span {
            text: text.into(),
            style,
            link: None,
        }
    }
}

/// One line of the screen.
type Line = Vec<Span>;

/// The colour behind a question, as red, green and blue.
pub type Ground = (u8, u8, u8);

/// The first line of a question or an answer: an arrow and a word, both one link that the panel takes as its own.
///
/// # Parameters
/// - `text`: the word in the person's language.
/// - `link`: the address a click on the line is recognised by; `None` for a line that cannot be clicked yet.
/// - `ground`: the colour behind it: a question's; `None` for an answer.
///
/// # Returns
/// The bytes for the terminal: one line.
// TEST:turn_text::tests[a_head_line_is_a_link]
pub fn head(text: &str, link: Option<&str>, ground: Option<Ground>) -> Vec<u8> {
    let style = Style {
        bold: true,
        ..Style::ink(if ground.is_some() { CYAN } else { BLUE })
    };
    let span = Span {
        link: link.map(Arc::from),
        ..Span::new(format!("← {}", clean(text)), style)
    };
    emit_on(&[vec![span]], ground)
}

/// The line on top of a conversation of which only the newest turns are shown: a click on it asks for older ones.
///
/// # Parameters
/// - `text`: the words in the person's language.
/// - `link`: the address a click on the line is recognised by; `None` while the older turns are still on their way.
///
/// # Returns
/// The bytes for the terminal: the line and an empty one.
// TEST:conversation_panel::tests[the_top_line_counts_the_older_questions]
pub fn earlier(text: &str, link: Option<&str>) -> Vec<u8> {
    let style = Style {
        underline: link.is_some(),
        ..Style::ink(BLUE)
    };
    let span = Span {
        link: link.map(Arc::from),
        ..Span::new(format!("↑ {}", clean(text)), style)
    };
    emit_on(&[vec![span], Line::new()], None)
}

/// A question, on its own ground over the whole width.
///
/// # Parameters
/// - `text`: the question as typed.
/// - `width`: the screen's width in cells.
/// - `ground`: the colour behind it.
///
/// # Returns
/// The bytes for the terminal, with an empty line on the plain ground at the end. Only the first [`QUESTION_LINES`] lines
/// are written; the last line then says how many are missing (`… +12`).
// TEST:turn_text::tests[a_question_stands_on_its_ground, a_long_question_is_cut]
pub fn question(text: &str, width: usize, ground: Ground) -> Vec<u8> {
    let bold = Style {
        bold: true,
        ..Style::default()
    };
    let mut lines = wrap(&[Span::new(clean(text), bold)], width.max(MIN_WIDTH));
    let left_out = lines.len().saturating_sub(QUESTION_LINES);
    if left_out > 0 {
        lines.truncate(QUESTION_LINES);
        lines.push(vec![Span::new(format!("… +{left_out}"), Style::DIM)]);
    }
    let mut bytes = emit_on(&lines, Some(ground));
    bytes.extend(emit(&[Line::new()]));
    bytes
}

/// An answer, from its Markdown.
///
/// # Parameters
/// - `text`: the Markdown.
/// - `width`: the screen's width in cells.
///
/// # Returns
/// The bytes for the terminal, with an empty line at the end.
// TEST:turn_text::tests[words_are_kept_whole, a_code_line_is_not_wrapped, a_table_fits_the_screen, a_list_hangs_under_its_sign]
pub fn answer(text: &str, width: usize) -> Vec<u8> {
    let width = width.max(MIN_WIDTH);
    let text = clean(text);
    let mut lines = match to_mdast(&text, &ParseOptions::gfm()) {
        Ok(Node::Root(root)) => blocks(&root.children, width, true, 0),
        // Only the MDX dialect can fail, which is not used; the plain text is better than nothing.
        _ => wrap(&[Span::new(text, Style::default())], width),
    };
    lines.push(Line::new());
    emit(&lines)
}

/// The first letters and digits of a message as a screen shows them, to find it there again: without the signs of
/// Markdown, spaces and line ends, which every program draws in its own way.
///
/// # Parameters
/// - `text`: the message as the panel has it.
///
/// # Returns
/// At most [`START_CHARS`] characters; empty when the message has no letters.
// TEST:turn_text::tests[the_start_of_a_message_has_only_its_letters]
pub fn start_of(text: &str) -> String {
    // The agent shows the words after a skill's command as the message.
    let text = text
        .strip_prefix("/skill:")
        .and_then(|rest| rest.split_once(' '))
        .map_or(text, |(_, words)| words);
    let text = clean(text);
    let letters = |lines: Vec<Line>| -> String {
        let spans = lines.into_iter().flatten();
        let text: String = spans.map(|span| span.text).collect();
        text.chars().filter(|c| c.is_alphanumeric()).collect()
    };
    let mut start = String::new();
    match to_mdast(&text, &ParseOptions::gfm()) {
        Ok(Node::Root(root)) => {
            for node in &root.children {
                start.push_str(&letters(block(node, START_WIDTH, 0)));
                if start.chars().count() >= START_CHARS {
                    break;
                }
            }
        }
        _ => start = text.chars().filter(|c| c.is_alphanumeric()).collect(),
    }
    start.chars().take(START_CHARS).collect()
}

/// The note that the person stopped the agent.
///
/// # Parameters
/// - `text`: the note in the person's language.
/// - `width`: the screen's width in cells.
pub fn stopped(text: &str, width: usize) -> Vec<u8> {
    note(text, Style::ink(YELLOW), width)
}

/// The note that an answer ended with an error.
///
/// # Parameters
/// - `text`: the note in the person's language, with the agent's words.
/// - `width`: the screen's width in cells.
pub fn failed(text: &str, width: usize) -> Vec<u8> {
    note(text, Style::ink(RED), width)
}

/// A short note in one colour, with an empty line at the end.
///
/// # Parameters
/// - `text`: the note.
/// - `style`: its look.
/// - `width`: the screen's width in cells.
fn note(text: &str, style: Style, width: usize) -> Vec<u8> {
    let mut lines = wrap(&[Span::new(clean(text), style)], width.max(MIN_WIDTH));
    lines.push(Line::new());
    emit(&lines)
}

/// A text without control characters: line ends become `\n`, a tab four spaces, everything else of the kind is dropped.
///
/// # Parameters
/// - `text`: the text.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Writes lines as terminal output on the plain ground (see [`emit_on`]).
///
/// # Parameters
/// - `lines`: the lines.
fn emit(lines: &[Line]) -> Vec<u8> {
    emit_on(lines, None)
}

/// Writes lines as terminal output. This is the only place that writes escape sequences, and the last one that drops
/// control characters: Markdown can name one without containing it (`&#27;`).
///
/// # Parameters
/// - `lines`: the lines.
/// - `ground`: the colour behind them, over the whole width; `None` is the page.
///
/// # Returns
/// The bytes; every line ends with a line feed and starts with the plain look.
// TEST:turn_text::tests[no_control_character_reaches_the_screen, a_web_link_can_be_opened, a_question_stands_on_its_ground]
fn emit_on(lines: &[Line], ground: Option<Ground>) -> Vec<u8> {
    let ground = ground.map_or_else(String::new, |(r, g, b)| format!("\x1b[48;2;{r};{g};{b}m"));
    let mut out = String::new();
    for line in lines {
        if !ground.is_empty() {
            // The line is erased in the colour before its text is written, not filled with spaces after it: a copied line
            // has no blanks at its end, and erasing behind a full line would take its last character away.
            out.push_str(&ground);
            out.push_str("\x1b[K");
        }
        for span in line {
            let s = span.style;
            let on = [
                (s.bold, "1"),
                (s.dim, "2"),
                (s.italic, "3"),
                (s.underline, "4"),
                (s.strike, "9"),
            ];
            let mut codes: Vec<String> = on
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, code)| (*code).to_owned())
                .collect();
            codes.extend(s.ink.map(|ink| format!("3{}", ink.min(7))));
            if !codes.is_empty() {
                out.push_str(&format!("\x1b[{}m", codes.join(";")));
            }
            if let Some(link) = &span.link {
                out.push_str(&format!("\x1b]8;;{link}\x1b\\"));
            }
            out.extend(span.text.chars().filter(|c| !c.is_control()));
            if span.link.is_some() {
                out.push_str("\x1b]8;;\x1b\\");
            }
            if !codes.is_empty() {
                out.push_str("\x1b[0m");
                out.push_str(&ground);
            }
        }
        if !ground.is_empty() {
            out.push_str("\x1b[0m");
        }
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// A dimmed line across the screen.
///
/// # Parameters
/// - `width`: its length in cells.
fn rule(width: usize) -> Line {
    vec![Span::new("─".repeat(width), Style::DIM)]
}

/// Puts a sign in front of the first line and as much room in front of the others.
///
/// # Parameters
/// - `sign`: the sign.
/// - `lines`: the lines; none gives one line with only the sign.
fn hang(sign: Span, mut lines: Vec<Line>) -> Vec<Line> {
    let room = " ".repeat(sign.text.width());
    if lines.is_empty() {
        lines.push(Line::new());
    }
    for (at, line) in lines.iter_mut().enumerate() {
        if at == 0 {
            line.insert(0, sign.clone());
        } else if !line.is_empty() {
            line.insert(0, Span::new(room.clone(), Style::default()));
        }
    }
    lines
}

/// Lays out blocks one under the other.
///
/// # Parameters
/// - `nodes`: the blocks.
/// - `width`: the room in cells.
/// - `apart`: whether an empty line goes between them (not inside a tight list).
/// - `depth`: how many blocks they sit in.
fn blocks(nodes: &[Node], width: usize, apart: bool, depth: usize) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for node in nodes {
        let block = block(node, width, depth);
        if block.is_empty() {
            continue;
        }
        if apart && !lines.is_empty() {
            lines.push(Line::new());
        }
        lines.extend(block);
    }
    lines
}

/// Lays out one block.
///
/// # Parameters
/// - `node`: the block.
/// - `width`: the room in cells.
/// - `depth`: how many blocks it sits in.
///
/// # Returns
/// Its lines; none for a block that shows nothing (a link definition).
fn block(node: &Node, width: usize, depth: usize) -> Vec<Line> {
    let width = width.max(MIN_WIDTH / 2);
    if depth > MAX_DEPTH {
        return wrap(&[Span::new(node.to_string(), Style::default())], width);
    }
    match node {
        Node::Paragraph(paragraph) => wrap(&spans(&paragraph.children, Style::default()), width),
        Node::Heading(heading) => {
            let style = Style {
                bold: true,
                underline: heading.depth == 1,
                ..Style::ink(BLUE)
            };
            wrap(&spans(&heading.children, style), width)
        }
        Node::Code(code) => code_lines(&code.value),
        Node::Math(math) => code_lines(&math.value),
        Node::Html(html) => wrap(&[Span::new(html.value.as_str(), Style::DIM)], width),
        Node::ThematicBreak(_) => vec![rule(width.min(24))],
        Node::Blockquote(quote) => {
            let mut lines = blocks(&quote.children, width.saturating_sub(2), true, depth + 1);
            for line in &mut lines {
                line.insert(0, Span::new("│ ", Style::DIM));
            }
            lines
        }
        Node::List(list) => list_lines(list, width, depth),
        Node::Table(table) => table_lines(table, width),
        Node::FootnoteDefinition(note) => {
            let sign = Span::new(format!("[^{}] ", note.identifier), Style::DIM);
            let room = width.saturating_sub(sign.text.width());
            hang(sign, blocks(&note.children, room, true, depth + 1))
        }
        Node::Definition(_) => Vec::new(),
        other => wrap(&spans(std::slice::from_ref(other), Style::default()), width),
    }
}

/// The lines of a code block, not wrapped (see the head of this file).
///
/// # Parameters
/// - `code`: the code.
fn code_lines(code: &str) -> Vec<Line> {
    code.lines()
        .map(|line| vec![Span::new(line, Style::ink(GREEN))])
        .collect()
}

/// Lays out a list: each item hangs under its sign.
///
/// # Parameters
/// - `list`: the list.
/// - `width`: the room in cells.
/// - `depth`: how many blocks it sits in.
fn list_lines(list: &List, width: usize, depth: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    let first = list.start.unwrap_or(1) as usize;
    // Numbers of different lengths keep their items in one column.
    let digits = (first + list.children.len().saturating_sub(1))
        .to_string()
        .len();
    for (at, item) in list.children.iter().enumerate() {
        let Node::ListItem(item) = item else {
            continue;
        };
        let mut sign = if list.ordered {
            format!("{:>digits$}. ", first + at)
        } else {
            "• ".to_owned()
        };
        if let Some(done) = item.checked {
            sign.push_str(if done { "[x] " } else { "[ ] " });
        }
        let room = width.saturating_sub(sign.width());
        let body = blocks(&item.children, room, item.spread, depth + 1);
        if at > 0 && list.spread {
            lines.push(Line::new());
        }
        lines.extend(hang(Span::new(sign, Style::ink(CYAN)), body));
    }
    lines
}

/// Lays out a table with borders. Columns that are too wide are made narrower and their cells wrapped; a table with too
/// many columns for the screen becomes a list, one row after the other.
///
/// # Parameters
/// - `table`: the table.
/// - `width`: the room in cells.
fn table_lines(table: &Table, width: usize) -> Vec<Line> {
    let rows: Vec<Vec<Vec<Span>>> = table
        .children
        .iter()
        .enumerate()
        .filter_map(|(at, row)| {
            let Node::TableRow(row) = row else {
                return None;
            };
            let style = Style {
                bold: at == 0,
                ..Style::default()
            };
            Some(
                row.children
                    .iter()
                    .map(|cell| cell_spans(cell, style))
                    .collect(),
            )
        })
        .collect();
    let count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if count == 0 {
        return Vec::new();
    }
    // Each column has a border and a space on both sides, and one border closes the row.
    let frame = count * 3 + 1;
    if width < frame + count * MIN_COLUMN {
        return stacked_rows(&rows, width);
    }
    let natural: Vec<usize> = (0..count)
        .map(|column| {
            let cells = rows.iter().filter_map(|row| row.get(column));
            cells
                .map(|cell| spans_width(cell))
                .max()
                .unwrap_or(0)
                .max(1)
        })
        .collect();
    let widths = fit(&natural, width - frame);
    let border = |left: &str, middle: &str, right: &str| -> Line {
        let parts: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        vec![Span::new(
            format!("{left}{}{right}", parts.join(middle)),
            Style::DIM,
        )]
    };
    let mut lines = vec![border("┌", "┬", "┐")];
    for (at, row) in rows.iter().enumerate() {
        if at > 0 {
            lines.push(border("├", "┼", "┤"));
        }
        let cells: Vec<Vec<Line>> = widths
            .iter()
            .enumerate()
            .map(|(column, room)| wrap(row.get(column).map_or(&[][..], Vec::as_slice), *room))
            .collect();
        let height = cells.iter().map(Vec::len).max().unwrap_or(0).max(1);
        for down in 0..height {
            let mut line = vec![Span::new("│ ", Style::DIM)];
            for (column, room) in widths.iter().enumerate() {
                let cell = cells[column].get(down).cloned().unwrap_or_default();
                let free = room.saturating_sub(spans_width(&cell));
                let before = match table.align.get(column) {
                    Some(AlignKind::Right) => free,
                    Some(AlignKind::Center) => free / 2,
                    _ => 0,
                };
                line.push(Span::new(" ".repeat(before), Style::default()));
                line.extend(cell);
                line.push(Span::new(" ".repeat(free - before), Style::default()));
                let end = if column + 1 == count { " │" } else { " │ " };
                line.push(Span::new(end, Style::DIM));
            }
            lines.push(line);
        }
    }
    lines.push(border("└", "┴", "┘"));
    lines
}

/// The text of a table cell on one line (a cell cannot hold a line end).
///
/// # Parameters
/// - `cell`: the cell.
/// - `style`: the look of its row.
fn cell_spans(cell: &Node, style: Style) -> Vec<Span> {
    match cell {
        Node::TableCell(cell) => spans(&cell.children, style),
        _ => Vec::new(),
    }
}

/// Writes a table as a list: each row a group of `heading: cell` lines.
///
/// # Parameters
/// - `rows`: the cells, the headings first.
/// - `width`: the room in cells.
// TEST:turn_text::tests[a_table_with_too_many_columns_becomes_a_list]
fn stacked_rows(rows: &[Vec<Vec<Span>>], width: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    for row in rows.iter().skip(1) {
        if !lines.is_empty() {
            lines.push(Line::new());
        }
        for (column, cell) in row.iter().enumerate() {
            let mut whole = rows[0].get(column).cloned().unwrap_or_default();
            whole.push(Span::new(": ", Style::DIM));
            whole.extend(cell.iter().cloned());
            lines.extend(wrap(&whole, width));
        }
    }
    lines
}

/// Makes columns fit: the widest ones are cut to one common width, the narrow ones keep theirs.
///
/// # Parameters
/// - `natural`: the width each column would like.
/// - `room`: the cells there are for all of them.
///
/// # Returns
/// The widths; their sum is at most `room` (as long as `room` has a cell for each column).
// TEST:turn_text::tests[wide_columns_give_way_first]
fn fit(natural: &[usize], room: usize) -> Vec<usize> {
    if natural.iter().sum::<usize>() <= room {
        return natural.to_vec();
    }
    let taken = |cap: usize| natural.iter().map(|w| (*w).min(cap)).sum::<usize>();
    let cap = (1..=room)
        .rev()
        .find(|cap| taken(*cap) <= room)
        .unwrap_or(1);
    let mut free = room.saturating_sub(taken(cap));
    natural
        .iter()
        .map(|want| {
            // What is left after the common width goes to the first columns that were cut, one cell each.
            let more = usize::from(*want > cap && free > 0);
            free -= more;
            (*want).min(cap) + more
        })
        .collect()
}

/// The width of a line in cells.
///
/// # Parameters
/// - `spans`: the line.
fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(|span| span.text.width()).sum()
}

/// The pieces of the text inside a block.
///
/// # Parameters
/// - `nodes`: the inline parts.
/// - `style`: the look around them.
fn spans(nodes: &[Node], style: Style) -> Vec<Span> {
    let mut out = Vec::new();
    inline(nodes, style, None, 0, &mut out);
    out
}

/// Adds the pieces of inline parts to `out`.
///
/// # Parameters
/// - `nodes`: the parts.
/// - `style`: the look around them.
/// - `link`: the address around them, if they are in a link.
/// - `depth`: how many parts they sit in.
/// - `out`: where the pieces go.
fn inline(
    nodes: &[Node],
    style: Style,
    link: Option<&Arc<str>>,
    depth: usize,
    out: &mut Vec<Span>,
) {
    // A piece of its own look inside the same link.
    let piece = |text: &str, style: Style| Span {
        text: text.to_owned(),
        style,
        link: link.cloned(),
    };
    let dim = Style { dim: true, ..style };
    let code = Style {
        ink: Some(CYAN),
        ..style
    };
    for node in nodes {
        if depth > MAX_DEPTH {
            out.push(piece(&node.to_string(), style));
            continue;
        }
        // The parts inside this one, their look, and the address they open when this part is a link.
        let (children, style, own) = match node {
            Node::Text(text) => {
                out.push(piece(&text.value, style));
                continue;
            }
            Node::InlineCode(part) => {
                out.push(piece(&part.value, code));
                continue;
            }
            Node::InlineMath(part) => {
                out.push(piece(&part.value, code));
                continue;
            }
            Node::Html(html) => {
                out.push(piece(&html.value, dim));
                continue;
            }
            Node::Break(_) => {
                out.push(piece("\n", style));
                continue;
            }
            Node::Image(image) => {
                let name = if image.alt.is_empty() {
                    &image.url
                } else {
                    &image.alt
                };
                out.push(piece(&format!("[{name}]"), dim));
                continue;
            }
            Node::FootnoteReference(note) => {
                out.push(piece(&format!("[^{}]", note.identifier), dim));
                continue;
            }
            Node::Link(to) => match web_address(&to.url) {
                Some(address) => {
                    let look = Style {
                        underline: true,
                        ink: Some(BLUE),
                        ..style
                    };
                    (&to.children, look, Some(address))
                }
                None => {
                    // A path: the terminal view finds paths by itself, so it only has to be readable.
                    inline(&to.children, style, link, depth + 1, out);
                    let said: String = to.children.iter().map(ToString::to_string).collect();
                    if said != to.url {
                        out.push(piece(&format!(" ({})", to.url), dim));
                    }
                    continue;
                }
            },
            Node::Strong(part) => {
                let bold = Style {
                    bold: true,
                    ..style
                };
                (&part.children, bold, None)
            }
            Node::Emphasis(part) => {
                let italic = Style {
                    italic: true,
                    ..style
                };
                (&part.children, italic, None)
            }
            Node::Delete(part) => {
                let strike = Style {
                    strike: true,
                    ..style
                };
                (&part.children, strike, None)
            }
            other => match other.children() {
                Some(children) => (children, style, None),
                None => continue,
            },
        };
        inline(children, style, own.as_ref().or(link), depth + 1, out);
    }
}

/// An address that may be written as a link of the terminal.
///
/// # Parameters
/// - `url`: the address in the Markdown.
///
/// # Returns
/// The address when it is a web or mail address without a space or a control character, which could end the terminal's
/// link sequence early.
fn web_address(url: &str) -> Option<Arc<str>> {
    let known = ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| url.starts_with(scheme));
    let clean = !url.chars().any(|c| c.is_control() || c.is_whitespace());
    (known && clean).then(|| Arc::from(url))
}

/// One character of the screen with everything that sits on it (accents, the parts of a joined emoji).
struct Glyph {
    /// The characters.
    text: String,
    /// How many cells it takes.
    width: usize,
    /// The piece it belongs to.
    span: usize,
}

/// Wraps text to a width, between words where it can. A line end in the text stays one: agents write lines on purpose.
///
/// # Parameters
/// - `spans`: the text.
/// - `width`: the room in cells.
///
/// # Returns
/// The lines, none of them wider than `width` (unless one character alone is); none for an empty text.
// TEST:turn_text::tests[words_are_kept_whole, wide_characters_break_anywhere_but_not_before_a_full_stop]
fn wrap(spans: &[Span], width: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut row: Vec<Glyph> = Vec::new();
    for (at, span) in spans.iter().enumerate() {
        for c in span.text.chars() {
            if c == '\n' {
                wrap_row(&std::mem::take(&mut row), spans, width, &mut lines);
                continue;
            }
            match row.last_mut() {
                Some(last) if c.width().unwrap_or(0) == 0 || last.text.ends_with('\u{200d}') => {
                    last.text.push(c);
                    last.width = last.text.width();
                }
                _ => row.push(Glyph {
                    text: c.to_string(),
                    width: c.width().unwrap_or(0),
                    span: at,
                }),
            }
        }
    }
    if !row.is_empty() {
        wrap_row(&row, spans, width, &mut lines);
    }
    lines
}

/// Wraps one line of text.
///
/// # Parameters
/// - `row`: the characters.
/// - `spans`: the pieces they belong to.
/// - `width`: the room in cells.
/// - `lines`: where the lines go (one empty line for an empty row).
fn wrap_row(row: &[Glyph], spans: &[Span], width: usize, lines: &mut Vec<Line>) {
    let mut start = 0;
    loop {
        let mut used = 0;
        let mut end = start;
        while end < row.len() && used + row[end].width <= width {
            used += row[end].width;
            end += 1;
        }
        if end < row.len() {
            // At least one character goes on every line, or a wide one in one cell would never end.
            end = end.max(start + 1);
            // A space that does not fit any more is dropped at the break.
            let fits = |at: &usize| can_break(&row[at - 1].text, &row[*at].text);
            end = (start + 1..=end).rev().find(fits).unwrap_or(end);
        }
        let mut shown = end;
        while shown > start && end < row.len() && row[shown - 1].text == " " {
            shown -= 1;
        }
        lines.push(line_of(&row[start..shown], spans));
        start = end;
        if start >= row.len() {
            return;
        }
        while start < row.len() && row[start].text == " " {
            start += 1;
        }
        if start >= row.len() {
            return;
        }
    }
}

/// Whether a line may end between two characters.
///
/// # Parameters
/// - `before`: the last character of the line.
/// - `after`: the first one of the next line.
fn can_break(before: &str, after: &str) -> bool {
    /// Signs that must not start a line.
    const CLOSING: &str = "，。、；：！？）】」』》〉”’…,.;:!?)]}%";
    /// Signs that must not end a line.
    const OPENING: &str = "（【「『《〈“‘([{";
    if after == " " || before == " " {
        return true;
    }
    if CLOSING.contains(after) || OPENING.contains(before) {
        return false;
    }
    before.width() > 1 || after.width() > 1
}

/// Puts characters back together into pieces.
///
/// # Parameters
/// - `row`: the characters of one line.
/// - `spans`: the pieces they belong to.
fn line_of(row: &[Glyph], spans: &[Span]) -> Line {
    let mut line: Line = Vec::new();
    let mut current = None;
    for glyph in row {
        if current == Some(glyph.span)
            && let Some(last) = line.last_mut()
        {
            last.text.push_str(&glyph.text);
        } else {
            current = Some(glyph.span);
            let span = &spans[glyph.span];
            line.push(Span {
                text: glyph.text.clone(),
                style: span.style,
                link: span.link.clone(),
            });
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of terminal output without its escape sequences, line by line.
    fn plain(bytes: &[u8]) -> Vec<String> {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let mut out = String::new();
        let mut rest = text.chars().peekable();
        while let Some(c) = rest.next() {
            if c != '\x1b' {
                out.push(c);
                continue;
            }
            match rest.next() {
                // A look: up to its letter.
                Some('[') => while rest.next().is_some_and(|c| !c.is_ascii_alphabetic()) {},
                // A link: up to its end (ESC and a backslash).
                Some(']') => {
                    while rest.next().is_some_and(|c| c != '\x1b') {}
                    rest.next();
                }
                _ => {}
            }
        }
        let mut lines: Vec<String> = out.split("\r\n").map(str::to_owned).collect();
        assert_eq!(lines.pop().as_deref(), Some(""));
        lines
    }

    /// The ground of the questions in the tests.
    const GROUND: Ground = (1, 2, 3);

    #[test]
    fn a_question_stands_on_its_ground() {
        let bytes = question("one two three four five\n# six", 16, GROUND);
        assert_eq!(plain(&bytes), ["one two three", "four five", "# six", ""]);
        // Every line of it, and not the empty line after it.
        let text = String::from_utf8(bytes).unwrap();
        let lines: Vec<&str> = text.split("\r\n").collect();
        for line in &lines[..3] {
            assert!(line.starts_with("\x1b[48;2;1;2;3m\x1b[K"), "{line:?}");
            assert!(line.ends_with("\x1b[0m"), "{line:?}");
        }
        assert_eq!(lines[3], "");
    }

    #[test]
    fn a_head_line_is_a_link() {
        let out = String::from_utf8(head("Question", Some("x:7"), Some(GROUND))).unwrap();
        assert!(out.contains("\x1b]8;;x:7\x1b\\← Question\x1b]8;;\x1b\\"));
        assert_eq!(plain(out.as_bytes()), ["← Question"]);
        assert_eq!(plain(&head("Answer", Some("x:8"), None)), ["← Answer"]);
    }

    #[test]
    fn the_start_of_a_message_has_only_its_letters() {
        assert_eq!(start_of("## **Done**: `a_b`\n\nMore"), "DoneabMore");
        assert_eq!(start_of("/skill:tdd fix it"), "fixit");
        assert_eq!(start_of("继续，好吗？"), "继续好吗");
        assert_eq!(start_of(&"ab ".repeat(40)).len(), START_CHARS);
        assert_eq!(start_of("..."), "");
    }

    #[test]
    fn a_long_question_is_cut() {
        let text = vec!["x"; QUESTION_LINES + 12].join("\n");
        let lines = plain(&question(&text, 40, GROUND));
        assert_eq!(lines.len(), QUESTION_LINES + 2);
        assert_eq!(lines[QUESTION_LINES], "… +12");
    }

    #[test]
    fn words_are_kept_whole() {
        assert_eq!(
            plain(&answer("The quick **brown fox** jumps", 16)),
            ["The quick brown", "fox jumps", ""]
        );
        // A word longer than the line is cut.
        assert_eq!(
            plain(&answer("abcdefghijklmnopqrst", 16)),
            ["abcdefghijklmnop", "qrst", ""]
        );
        // A line end in a paragraph stays.
        assert_eq!(plain(&answer("a\nb", 16)), ["a", "b", ""]);
    }

    #[test]
    fn wide_characters_break_anywhere_but_not_before_a_full_stop() {
        assert_eq!(
            plain(&answer("一二三四五六七八。九", 16)),
            ["一二三四五六七", "八。九", ""]
        );
    }

    #[test]
    fn a_code_line_is_not_wrapped() {
        let code = "let x = \"a line that is longer than the screen\";";
        let text = format!("Do:\n\n```rust\n{code}\n\n  end\n```");
        assert_eq!(
            plain(&answer(&text, 20)),
            ["Do:", "", code, "", "  end", ""]
        );
    }

    #[test]
    fn a_list_hangs_under_its_sign() {
        let text = "9. one two three four\n10. b\n    - c\n- [x] d";
        assert_eq!(
            plain(&answer(text, 16)),
            [
                " 9. one two",
                "    three four",
                "10. b",
                "    • c",
                "",
                "• [x] d",
                ""
            ]
        );
    }

    #[test]
    fn a_table_fits_the_screen() {
        let text = "| A | Notes |\n|--:|---|\n| 1 | a long note about 中文 text |";
        let lines = plain(&answer(text, 24));
        assert_eq!(lines[0], "┌───┬──────────────────┐");
        assert_eq!(lines[3], "│ 1 │ a long note      │");
        assert!(lines[..lines.len() - 1].iter().all(|l| l.width() == 24));
        // A table that fits is as wide as its text.
        assert_eq!(plain(&answer(text, 80))[0].width(), 35);
    }

    #[test]
    fn a_table_with_too_many_columns_becomes_a_list() {
        let text = "| A | B | C |\n|---|---|---|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |";
        assert_eq!(
            plain(&answer(text, 20)),
            ["A: 1", "B: 2", "C: 3", "", "A: 4", "B: 5", "C: 6", ""]
        );
    }

    #[test]
    fn wide_columns_give_way_first() {
        assert_eq!(fit(&[3, 5], 10), [3, 5]);
        assert_eq!(fit(&[3, 50, 40], 24), [3, 11, 10]);
    }

    #[test]
    fn no_control_character_reaches_the_screen() {
        let text = "a\x1b]52;c;aGk=\x07b &#27;[2J \u{9b}2J\n\n```\n\x1b[31mred\n```";
        for bytes in [
            answer(text, 40),
            question(text, 40, GROUND),
            failed(text, 40),
        ] {
            let out = String::from_utf8(bytes).unwrap();
            assert!(
                !out.contains("\x1b]52") && !out.contains("\x1b[2J"),
                "{out:?}"
            );
            assert!(!out.contains('\x07') && !out.contains('\u{9b}'), "{out:?}");
            assert!(!out.contains("\x1b[31mred"), "{out:?}");
        }
    }

    #[test]
    fn a_web_link_can_be_opened() {
        let out = String::from_utf8(answer("[site](https://a.b/c) and [f](src/a.rs)", 60)).unwrap();
        assert!(out.contains("\x1b]8;;https://a.b/c\x1b\\site\x1b]8;;\x1b\\"));
        assert_eq!(plain(out.as_bytes())[0], "site and f (src/a.rs)");
    }
}
