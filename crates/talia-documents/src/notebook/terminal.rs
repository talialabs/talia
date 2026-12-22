//! Saved terminal output as a notebook keeps it (`terminalOutput.ts`,
//! `notebookOutput.ts`): escapes are stripped and horizontal edits replayed.
//! Columns are counted as upstream counts them, lengths in UTF-16 units.

use std::borrow::Cow;
use std::collections::BTreeMap;

use icu_properties::CodePointMapData;
use icu_properties::props::EastAsianWidth;

use crate::js::{self, re};
use crate::stop::{Cancel, Flow};

const ESC: char = '\u{1b}';
const TAB_WIDTH: i64 = 8;
/// What one cursor tab may open, which keeps a replay linear.
const TAB_REACH: i64 = 32 * TAB_WIDTH;

/// `ESC [ … final`, and the other short escapes (`terminalOutputPlainText`).
fn plain_text(text: &str) -> Cow<'_, str> {
    re!(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|[ -/]+[0-~]|[78=>])").replace_all(text, "")
}

/// What upstream strips of an output's controls: the intermediate 8-bit CSI,
/// the preview's escapes and then Node's `stripVTControlCharacters`.
pub(super) fn strip_controls(text: &str) -> String {
    let text = re!(r"\x{9b}[0-?]*[ -/]+[@-~]").replace_all(text, "");
    let text = plain_text(&text);
    // As the pinned Node strips: a title or link whole, then the short forms.
    let ansi = re!(concat!(
        r"\x1b\][\s\S]*?(?:\x07|\x1b\\|\x{9c})",
        r"|[\x1b\x{9b}][\[\]()#;?]*(?:[0-9]{1,4}(?:[;:][0-9]{0,4})*)?",
        r"[0-9A-PR-TZcf-nq-uy=><~]",
    ));
    ansi.replace_all(&text, "").into_owned()
}

/// The length of the escape that `input` starts with; `None` when it has not
/// ended (`escapeLength`).
fn escape_length(input: &str) -> Option<usize> {
    let mut chars = input.char_indices();
    chars.next()?;
    let (_, next) = chars.next()?;
    match next {
        ESC => Some(1),
        '[' => chars.find_map(|(at, c)| match c {
            ESC => Some(at),
            '\u{18}' | '\u{1a}' | '@'..='~' => Some(at + 1),
            _ if c.is_ascii() => None,
            _ => Some(at + c.len_utf8()),
        }),
        ']' | 'P' | 'X' | '_' | '^' => loop {
            let (at, c) = chars.next()?;
            match c {
                '\u{7}' if next == ']' => break Some(at + 1),
                '\u{18}' | '\u{1a}' | '\u{9c}' => break Some(at + c.len_utf8()),
                '\n' => break Some(at),
                ESC => {
                    let (_, after) = chars.next()?;
                    break Some(if after == '\\' { at + 2 } else { at });
                }
                _ => {}
            }
        },
        _ => {
            let (at, last) = input
                .char_indices()
                .skip(1)
                .find(|(_, c)| !matches!(c, '\0' | ' '..='/'))?;
            // After intermediates, only a final byte is part of the escape.
            if at > 1 && !matches!(last, '0'..='~') {
                Some(at)
            } else {
                Some(at + last.len_utf8())
            }
        }
    }
}

/// Removing a title must not let the next character finish a command that its
/// ESC canceled.
fn before_canceled(text: &str, past_complete: bool) -> String {
    let mut end = text.len();
    let mut kept = Vec::new();
    for (at, c) in text.char_indices().rev() {
        if c == '\n' {
            break;
        }
        if c != ESC && c != '\u{9b}' {
            continue;
        }
        let raw = &text[at..end];
        let command: Cow<'_, str> = if c == '\u{9b}' {
            format!("{ESC}[{}", &raw[c.len_utf8()..]).into()
        } else if raw[1..].starts_with('\0') {
            format!("{ESC}{}", raw[1..].trim_start_matches('\0')).into()
        } else {
            raw.into()
        };
        if let Some(size) = escape_length(&command) {
            if !past_complete || size != command.len() {
                break;
            }
            kept.push(raw);
        }
        end = at;
    }
    let mut result = text[..end].to_owned();
    result.extend(kept.into_iter().rev());
    result
}

/// Rewrites each DCS, SOS, PM or APC string that ESC opens, across lines.
fn replace_strings(
    text: &str,
    replace: impl Fn(&str, &str) -> String,
    cancel: &Cancel,
) -> Flow<String> {
    let start = re!(r"\x1b\x00*[PX^_]");
    let finish = re!(r"\x1b(?:\x00*\\)?|\x{9c}|[\x18\x1a]");
    let mut result = String::new();
    let mut cursor = 0;
    while let Some(found) = start.find_at(text, cursor) {
        cancel.check()?;
        let stop = match finish.find_at(text, found.end()) {
            // A bare ESC ends the string and begins the next command.
            Some(end) if end.as_str() == "\u{1b}" => end.start(),
            Some(end) => end.end(),
            None => text.len(),
        };
        result += &replace(&text[cursor..found.start()], &text[found.start()..stop]);
        cursor = stop;
    }
    result += &text[cursor..];
    Ok(result)
}

/// Drops unfinished escapes that a later ESC cancels.
fn drop_canceled(text: &str, cancel: &Cancel) -> Flow<String> {
    let mut result = String::new();
    let mut cursor = 0;
    let mut search = 0;
    while let Some(esc) = text[search..].find(ESC).map(|at| at + search) {
        cancel.check()?;
        if esc > cursor {
            let span = &text[cursor..esc];
            // A 7-bit CSI without a final byte stays open until this ESC.
            let kept = if re!(r"^\x1b\x00*\[[\x00-\x17\x19\x1c-?]*$").is_match(span) {
                String::new()
            } else {
                before_canceled(span, false)
            };
            let dropped = span.get(kept.len()..).unwrap_or_default();
            result += &kept;
            // Controls inside a CSI still run, so a return starts a redraw.
            if re!(r"^(?:\x1b\x00*\[|\x{9b})").is_match(dropped) {
                result.extend(dropped.chars().filter(|c| matches!(c, '\u{7}'..='\r')));
            }
        }
        let after = text.len() - text[esc + 1..].trim_start_matches('\0').len();
        let intro = text[after..].chars().next();
        if let Some(intro @ (']' | 'P' | 'X' | '^' | '_')) = intro {
            let finish = if intro == ']' {
                re!(r"\x1b(?:\x00*\\)?|\x{9c}|[\x07\x18\x1a]")
            } else {
                re!(r"\x1b(?:\x00*\\)?|\x{9c}|[\x18\x1a]")
            };
            let Some(end) = finish.find_at(text, after + 1) else {
                result += &text[esc..];
                return Ok(result);
            };
            let bare = end.as_str() == "\u{1b}";
            let stop = if bare { end.start() } else { end.end() };
            // A string other than a title stays, so a replay hides it.
            if !bare || intro != ']' {
                result += &text[esc..stop];
            }
            cursor = if bare && intro == ']' { esc } else { stop };
            // The ESC itself has been passed, so the search moves on.
            search = stop.max(esc + 1);
            continue;
        }
        cursor = esc;
        search = after;
    }
    result += &text[cursor..];
    Ok(result)
}

/// `notebookStripEscStrings`
pub(super) fn strip_esc_strings(text: &str, cancel: &Cancel) -> Flow<String> {
    let text = replace_strings(text, |before, _| before_canceled(before, true), cancel)?;
    drop_canceled(&text, cancel)
}

/// Removes window titles and the like (`stripSavedOsc`).
fn strip_titles(text: &str, cancel: &Cancel) -> Flow<String> {
    let start = re!(r"\x1b\x00*[\]PX^_]|[\x{90}\x{98}\x{9d}-\x{9f}]");
    let title_end = re!(r"\x1b(?:\x00*\\)?|\x{9c}|[\x07\x18\x1a]");
    let string_end = re!(r"\x1b(?:\x00*\\)?|\x{9c}|[\x18\x1a]");
    let mut result = String::new();
    let mut cursor = 0;
    let mut search = 0;
    let mut interrupted: Option<(usize, usize)> = None;
    while let Some(found) = start.find_at(text, search) {
        cancel.check()?;
        let title = found.as_str().ends_with(']') || found.as_str() == "\u{9d}";
        let finish = if title { title_end } else { string_end };
        let Some(end) = finish.find_at(text, found.end()) else {
            break;
        };
        let from = match interrupted {
            Some((from, at)) if at == found.start() => from,
            _ => found.start(),
        };
        // A title that interrupts a string must not leave the first one open.
        if end.as_str() == "\u{1b}" {
            interrupted = Some((from, end.start()));
            search = end.start();
            continue;
        }
        interrupted = None;
        search = end.end();
        if title {
            result += &before_canceled(&text[cursor..from], false);
            cursor = search;
        }
    }
    result += &text[cursor..];
    Ok(result)
}

/// One stream output, or several of one name joined (`notebookStreamText`).
pub(super) fn stream_text(text: &str, cancel: &Cancel) -> Flow<String> {
    let line_edit = re!(concat!(
        r"(?:\x1b\x00*\[|\x{9b})(?:[0-9;\x00]*[@CDGIKPXZ`ab]|[0\x00]*J|\x00*[su])",
        r"|\x1b\x00*[78c]|\x08",
    ));
    let control_string = re!(r"\x1b\x00*[PX^_]|[\x{90}\x{98}\x{9e}\x{9f}]");
    // NEL and ESC E start a new line, but not inside a control string.
    let next_line = re!(concat!(
        r"((?:\x1b\x00*[PX^_]|[\x{90}\x{98}\x{9e}\x{9f}])[^\x1b\x{9c}\x18\x1a\n]*)",
        r"|\x1b\x00*E|\x{85}",
    ));
    let text = strip_titles(text, cancel)?;
    // A string that spans lines joins its first row.
    let text = replace_strings(
        &text,
        |before, string| {
            let joined = string.replace("\r\n", "").replace('\n', "");
            before_canceled(before, true) + &joined
        },
        cancel,
    )?;
    let text = drop_canceled(&text, cancel)?;
    let text = next_line.replace_all(&text, |found: &regex::Captures<'_>| {
        found
            .get(1)
            .map_or_else(|| "\n".to_owned(), |it| it.as_str().to_owned())
    });
    if !line_edit.is_match(&text) && !control_string.is_match(&text) {
        return collapse_redraws(&strip_controls(&text), cancel);
    }
    // Each line on its own, so a saved stream cannot overwrite earlier rows.
    let mut result = String::new();
    for piece in text.split_inclusive('\n') {
        cancel.check()?;
        let line = piece
            .strip_suffix("\r\n")
            .or_else(|| piece.strip_suffix('\n'))
            .unwrap_or(piece);
        let replayed = (line_edit.is_match(line) || control_string.is_match(line))
            .then(|| replay_edits(line, cancel))
            .transpose()?
            .flatten();
        match replayed {
            Some(replayed) => result += &replayed,
            None => result += &strip_controls(line),
        }
        result += &piece[line.len()..];
    }
    collapse_redraws(&result, cancel)
}

/// What a progress bar's redraws leave on each line
/// (`terminalOutputCollapseRedraws`).
fn collapse_redraws(text: &str, cancel: &Cancel) -> Flow<String> {
    let bytes = text.as_bytes();
    let lone = bytes
        .iter()
        .enumerate()
        .any(|(at, byte)| *byte == b'\r' && bytes.get(at + 1) != Some(&b'\n'));
    if !lone {
        return Ok(text.to_owned());
    }
    let text = text.replace("\r\n", "\n");
    let mut result = String::new();
    let mut start = 0;
    while let Some(at) = text[start..].find('\r').map(|at| at + start) {
        cancel.check()?;
        let line = text[..at].rfind('\n').map_or(0, |it| it + 1);
        let end = text[at..].find('\n').map_or(text.len(), |it| it + at);
        result += &text[start..line];
        result += &last_frame(&text[line..end], cancel)?;
        start = end;
    }
    result += &text[start..];
    Ok(result)
}

fn zero_width(c: char) -> bool {
    let mut buffer = [0; 4];
    re!(r"[\p{M}\p{Default_Ignorable_Code_Point}]").is_match(c.encode_utf8(&mut buffer))
}

fn char_width(c: char) -> i64 {
    if c.is_ascii() {
        return 1;
    }
    if zero_width(c) {
        return 0;
    }
    match CodePointMapData::<EastAsianWidth>::new().get(c) {
        EastAsianWidth::Fullwidth | EastAsianWidth::Wide => 2,
        _ => 1,
    }
}

fn text_width(text: &str) -> i64 {
    text.chars().map(char_width).sum()
}

fn last_frame(line: &str, cancel: &Cancel) -> Flow<String> {
    let mut frames = line.split('\r').rev();
    let mut row = frames.next().unwrap_or_default().to_owned();
    // A tab can skip over cells an earlier frame left.
    if line.contains('\t') {
        return Ok(replay(line, false, true, cancel)?.unwrap_or(row));
    }
    let mut width = text_width(&row);
    let mut marks = Vec::new();
    for frame in frames {
        cancel.check()?;
        let leading = frame.find(|c| !zero_width(c)).unwrap_or(frame.len());
        marks.push(&frame[..leading]);
        let frame_width = text_width(frame);
        if frame_width <= width {
            continue;
        }
        // The cells this frame has beyond the row so far.
        let (mut at, mut base, mut base_end) = (0, 0, 0);
        for c in frame.chars() {
            let cells = char_width(c);
            if cells == 0 {
                if base_end != 0 && base >= width {
                    row.push(c);
                }
                continue;
            }
            (base, base_end) = (at, at + cells);
            if at + cells > width {
                if at >= width {
                    row.push(c);
                } else {
                    row.extend(std::iter::repeat_n(' ', (base_end - width) as usize));
                }
            }
            at += cells;
        }
        width = frame_width;
    }
    let mut result: String = marks.into_iter().rev().collect();
    result += &row;
    Ok(result)
}

/// The cells of one line: 0 is blank, 1 continues a wide glyph, and another
/// value is a code point plus two. Reading past the end gives a blank.
#[derive(Default)]
struct Cells(Vec<u32>);

impl Cells {
    fn get(&self, at: i64) -> u32 {
        usize::try_from(at)
            .ok()
            .and_then(|at| self.0.get(at))
            .copied()
            .unwrap_or(0)
    }

    fn set(&mut self, at: i64, value: u32) {
        if let Some(cell) = usize::try_from(at).ok().and_then(|at| self.0.get_mut(at)) {
            *cell = value;
        }
    }

    fn grow(&mut self, end: i64, least: usize) {
        let end = end.max(0) as usize;
        if end > self.0.len() {
            let size = end.max(self.0.len() * 2).max(least);
            self.0.resize(size, 0);
        }
    }

    fn range(&self, start: i64, end: i64) -> std::ops::Range<usize> {
        let clamp = |at: i64| (at.max(0) as usize).min(self.0.len());
        clamp(start)..clamp(end).max(clamp(start))
    }

    fn blank(&mut self, start: i64, end: i64) {
        let range = self.range(start, end);
        self.0[range].fill(0);
    }
}

/// Combining marks, by the column of the glyph they are written with.
type Marks = BTreeMap<i64, String>;

struct Screen {
    cells: Cells,
    prefixes: Marks,
    suffixes: Marks,
    base: Option<i64>,
    wrote_prefix: bool,
    length: i64,
    col: i64,
    saved: Option<i64>,
    /// Columns below this were erased and are blank but for the dirty span.
    cleared: i64,
    dirty_start: i64,
    dirty_end: i64,
    erase_budget: i64,
    /// The line is its own text so far, controls left out.
    plain: bool,
}

impl Screen {
    fn move_to(&mut self, next: i64) {
        self.base = None;
        self.wrote_prefix = false;
        self.col = next;
    }

    fn restore(&mut self) {
        if let Some(saved) = self.saved {
            if saved != self.col {
                self.plain = false;
            }
            self.move_to(saved);
        }
    }

    fn clear_boundary(&mut self, at: i64) {
        if self.cells.get(at) != 1 {
            return;
        }
        self.suffixes.remove(&(at - 1));
        self.cells.set(at - 1, 0);
        self.cells.set(at, 0);
    }

    fn clear(&mut self, start: i64, end: i64) -> bool {
        if start >= end {
            return true;
        }
        self.erase_budget -= end - start;
        if self.erase_budget < 0 {
            return false;
        }
        self.cells.blank(start, end);
        for marks in [&mut self.prefixes, &mut self.suffixes] {
            while let Some((&at, _)) = marks.range(start..end).next() {
                marks.remove(&at);
            }
        }
        true
    }

    fn settle_dirty(&mut self) {
        if self.dirty_start >= self.dirty_end {
            self.dirty_start = i64::MAX;
            self.dirty_end = 0;
        }
    }

    /// `false` when erases would revisit too many columns.
    fn erase(&mut self, mode: i64) -> bool {
        self.plain = false;
        if mode != 0 {
            self.base = None;
        }
        self.wrote_prefix = false;
        if mode == 2 {
            self.erase_budget -= self.length;
            if self.erase_budget < 0 {
                return false;
            }
            self.cells.blank(0, self.length);
            self.length = 0;
            self.cleared = 0;
            self.dirty_start = i64::MAX;
            self.dirty_end = 0;
            self.prefixes.clear();
            self.suffixes.clear();
            return true;
        }
        let boundary = self
            .length
            .min(if mode == 0 { self.col } else { self.col + 1 });
        if mode == 0 {
            self.prefixes.remove(&self.length);
            self.clear_boundary(boundary);
            if !self.clear(boundary, self.length) {
                return false;
            }
            self.length = boundary;
            self.cleared = self.cleared.min(boundary);
            self.dirty_end = self.dirty_end.min(boundary);
        } else {
            self.clear_boundary(boundary);
            if !self.clear(self.dirty_start, self.dirty_end.min(boundary))
                || !self.clear(self.cleared, boundary)
            {
                return false;
            }
            self.cleared = self.cleared.max(boundary);
            self.dirty_start = self.dirty_start.max(boundary);
        }
        self.settle_dirty();
        true
    }

    fn write(&mut self, c: char, marks: Option<&str>) {
        let width = char_width(c);
        let col = self.col;
        if col < self.cleared {
            self.dirty_start = self.dirty_start.min(col);
            self.dirty_end = self.dirty_end.max(self.cleared.min(col + width.max(1)));
        }
        if width == 0 {
            match self.base {
                None => {
                    self.prefixes.entry(col).or_default().push(c);
                    self.wrote_prefix = true;
                    self.length = self.length.max(col);
                }
                Some(base) => self.suffixes.entry(base).or_default().push(c),
            }
            return;
        }
        let end = col + width;
        self.cells.grow(end, 32);
        self.clear_boundary(col);
        if self.cells.get(end) == 1 {
            self.cells.set(end, 0);
        }
        if !self.wrote_prefix {
            self.prefixes.remove(&col);
        }
        match marks.filter(|it| !it.is_empty()) {
            Some(marks) => {
                self.suffixes.insert(col, marks.to_owned());
            }
            None => {
                self.suffixes.remove(&col);
            }
        }
        self.cells.set(col, u32::from(c) + 2);
        if width == 2 {
            self.cells.set(col + 1, 1);
            self.prefixes.remove(&(col + 1));
            self.suffixes.remove(&(col + 1));
        }
        self.base = Some(col);
        self.wrote_prefix = false;
        self.col = end;
        self.length = self.length.max(end);
    }

    /// After cells moved: nothing before the cursor is known to be blank.
    fn after_shift(&mut self) {
        self.base = None;
        self.wrote_prefix = false;
        if self.col < self.cleared {
            self.cleared = self.col;
            self.dirty_end = self.dirty_end.min(self.col);
            self.settle_dirty();
        }
    }

    fn text(&self) -> String {
        let mut text = String::new();
        for at in 0..self.length {
            if let Some(marks) = self.prefixes.get(&at) {
                text += marks;
            }
            match self.cells.get(at) {
                0 => text.push(' '),
                1 => {}
                cell => text.extend(char::from_u32(cell - 2)),
            }
            if let Some(marks) = self.suffixes.get(&at) {
                text += marks;
            }
        }
        if let Some(marks) = self.prefixes.get(&self.length) {
            text += marks;
        }
        text
    }
}

/// A CSI's parameter as `Number` reads it, far past any column.
fn number(digits: &str) -> i64 {
    digits.bytes().fold(0, |value: i64, digit| {
        (value * 10 + i64::from(digit.wrapping_sub(b'0'))).min(1 << 40)
    })
}

/// Replays saved horizontal edits in their columns. `None` when erases would
/// revisit too many of them, so hostile input stays linear.
fn replay_edits(line: &str, cancel: &Cancel) -> Flow<Option<String>> {
    // Erasing what a forward tab skipped can use up the budget; without the
    // tabs the erases still apply.
    Ok(match replay(line, true, true, cancel)? {
        Some(text) => Some(text),
        None => replay(line, true, false, cancel)?,
    })
}

/// `replaySavedLine`
fn replay(line: &str, edits: bool, forward_tabs: bool, cancel: &Cancel) -> Flow<Option<String>> {
    let csi = re!(r"^(?:\x1b\x00*\[|\x{9b})([0-?\x00]*)([ -/][ -/\x00]*)?([@-~])");
    let units = js::len(line) as i64;
    let mut column_limit = units + line.matches('\t').count() as i64 * (TAB_WIDTH - 1);
    let mut delete_budget = 4 * column_limit;
    // A short repeat can draw a rule across the screen.
    let mut repeat_budget = (4 * units).max(256);
    let mut screen = Screen {
        cells: Cells::default(),
        prefixes: Marks::new(),
        suffixes: Marks::new(),
        base: None,
        wrote_prefix: false,
        length: 0,
        col: 0,
        saved: None,
        cleared: 0,
        dirty_start: i64::MAX,
        dirty_end: 0,
        erase_budget: 4 * column_limit,
        plain: edits,
    };
    let mut plain = String::new();
    let mut plain_start = 0;
    let mut index = 0;
    let mut steps = 0_u32;
    macro_rules! skip_control {
        ($start:expr) => {
            if screen.plain {
                plain += &line[plain_start..$start.max(plain_start)];
            }
            plain_start = index;
        };
    }
    while let Some(c) = line[index..].chars().next() {
        steps = steps.wrapping_add(1);
        if steps.is_multiple_of(256) {
            cancel.check()?;
        }
        if c != ESC && !matches!(c, '\u{80}'..='\u{9f}') {
            index += c.len_utf8();
            match c {
                '\t' => screen.move_to(screen.col + TAB_WIDTH - screen.col % TAB_WIDTH),
                '\0'..='\u{1f}' => {
                    screen.base = None;
                    screen.wrote_prefix = false;
                    if c == '\r' {
                        screen.col = 0;
                    } else if c == '\u{8}' {
                        screen.plain = false;
                        screen.col = (screen.col - 1).max(0);
                    }
                }
                '\u{7f}' => {}
                _ => screen.write(c, None),
            }
            continue;
        }
        let start = index;
        if let Some(found) = csi.captures(&line[index..]) {
            index += found.get(0).map_or(0, |it| it.end());
            skip_control!(start);
            if !edits {
                continue;
            }
            let group = |at| found.get(at).map_or("", |it| it.as_str());
            let params = group(1).replace('\0', "");
            if !group(2).is_empty() || !params.bytes().all(|b| b.is_ascii_digit() || b == b';') {
                continue;
            }
            let mut numbers = params.split(';').map(number);
            let first = numbers.next().unwrap_or(0);
            let second = numbers.next();
            let distance = if first == 0 { 1 } else { first };
            let command = match group(3).chars().next() {
                Some('`') => 'G',
                Some('a') => 'C',
                other => other.unwrap_or_default(),
            };
            let (col, length) = (screen.col, screen.length);
            match command {
                'K' if first <= 2 => {
                    if !screen.erase(first) {
                        return Ok(None);
                    }
                }
                'J' if first == 0 && second.is_none() && col < length => {
                    if let Some(marks) = screen.prefixes.get(&col).cloned()
                        && col > 0
                        && screen.cells.get(col) != 1
                    {
                        let previous = col - if screen.cells.get(col - 1) == 1 { 2 } else { 1 };
                        *screen.suffixes.entry(previous).or_default() += &marks;
                    }
                    if !screen.erase(0) {
                        return Ok(None);
                    }
                }
                'b' => {
                    let width = if screen.cells.get(col - 1) == 1 { 2 } else { 1 };
                    let at = col - width;
                    // An erased cell or half a wide glyph repeats a space.
                    let split = screen.cells.get(col) == 1;
                    if at < 0 || at >= length {
                        continue;
                    }
                    let cell = screen.cells.get(at);
                    let repeated = match cell {
                        0 | 1 => ' ',
                        _ if split => ' ',
                        _ => char::from_u32(cell - 2).unwrap_or(' '),
                    };
                    screen.plain = false;
                    let marks = if split {
                        None
                    } else {
                        screen.suffixes.get(&at).cloned()
                    };
                    let cost = width + marks.as_deref().map_or(0, js::len) as i64;
                    let copies = distance.min(repeat_budget / cost);
                    repeat_budget -= copies * cost;
                    screen.erase_budget += copies * width;
                    for _ in 0..copies {
                        screen.write(repeated, marks.as_deref());
                    }
                }
                'X' if col < length => {
                    screen.plain = false;
                    let end = length.min(col + distance);
                    screen.clear_boundary(col);
                    screen.clear_boundary(end);
                    if !screen.clear(col, end) {
                        return Ok(None);
                    }
                }
                '@' if col < length => {
                    screen.plain = false;
                    let marked = (screen.prefixes.len() + screen.suffixes.len()) as i64;
                    screen.erase_budget -= length - col + distance + marked;
                    if screen.erase_budget < 0 {
                        return Ok(None);
                    }
                    screen.clear_boundary(col);
                    let end = length + distance;
                    screen.cells.grow(end, 0);
                    let moved = screen.cells.range(col, length);
                    let to = (col + distance) as usize;
                    screen.cells.0.copy_within(moved, to);
                    screen.cells.blank(col, col + distance);
                    // Marks at the cursor stay with the glyph before it.
                    for (marks, from) in
                        [(&mut screen.prefixes, col + 1), (&mut screen.suffixes, col)]
                    {
                        let moved = marks.split_off(&from);
                        marks.extend(moved.into_iter().map(|(at, it)| (at + distance, it)));
                    }
                    screen.length = end;
                    screen.after_shift();
                }
                'P' if col < length => {
                    screen.plain = false;
                    let mut removed = (length - col).min(distance);
                    while let Some(next) = csi.captures(&line[index..]) {
                        if next.get(2).is_some() || next.get(3).map(|it| it.as_str()) != Some("P") {
                            break;
                        }
                        let params = next[1].replace('\0', "");
                        if !params.bytes().all(|b| b.is_ascii_digit() || b == b';') {
                            break;
                        }
                        let more = number(params.split(';').next().unwrap_or_default());
                        removed = (length - col).min(removed + more.max(1));
                        index += next[0].len();
                    }
                    // Deletes have their own budget and are skipped past it.
                    let marked = (screen.prefixes.len() + screen.suffixes.len()) as i64;
                    let cost = length - col + marked;
                    if cost > delete_budget {
                        continue;
                    }
                    delete_budget -= cost;
                    let end = col + removed;
                    let split = screen.cells.get(col) == 1;
                    screen.clear_boundary(col);
                    screen.clear_boundary(end);
                    let limit = length.min(screen.cells.0.len() as i64);
                    if col < limit {
                        let moved = screen.cells.range(end.min(limit), limit);
                        screen.cells.0.copy_within(moved, col as usize);
                        screen.cells.blank(col.max(limit - removed), limit);
                    }
                    let kept_from = if col == 0 || split { col } else { col + 1 };
                    for (marks, from, keep) in [
                        (&mut screen.prefixes, kept_from, end + 1),
                        (&mut screen.suffixes, col, end),
                    ] {
                        let moved = marks.split_off(&from);
                        marks.extend(
                            moved
                                .into_iter()
                                .filter(|(at, _)| *at >= keep)
                                .map(|(at, it)| (at - removed, it)),
                        );
                    }
                    screen.length -= removed;
                    screen.after_shift();
                }
                's' => screen.saved = Some(col),
                'u' => screen.restore(),
                'E' | 'F' => screen.move_to(0),
                'I' if forward_tabs => {
                    let next = ((col / TAB_WIDTH + distance) * TAB_WIDTH)
                        .min(length.max(column_limit).max(col + TAB_REACH));
                    // The columns skipped count as literal tabs would.
                    let skipped = (next - col).min(TAB_REACH);
                    column_limit += skipped;
                    screen.erase_budget += 4 * skipped;
                    screen.plain = false;
                    screen.move_to(next);
                }
                'Z' => {
                    // From a stop, back to the one before.
                    let next = (((col + TAB_WIDTH - 1) / TAB_WIDTH - distance) * TAB_WIDTH).max(0);
                    if next != col {
                        screen.plain = false;
                        screen.move_to(next);
                    }
                }
                'C' | 'D' | 'G' | 'H' | 'f' => {
                    if matches!(command, 'C' | 'D' | 'G') {
                        screen.plain = false;
                    }
                    let next = match command {
                        'C' => col + distance,
                        'D' => col - distance,
                        'G' => distance - 1,
                        _ => second.filter(|it| *it != 0).unwrap_or(1) - 1,
                    };
                    screen.move_to(next.min(length.max(col).max(column_limit)).max(0));
                }
                _ => {}
            }
            continue;
        }
        let esc = c == ESC;
        let introducer_at = if esc {
            line.len() - line[index + 1..].trim_start_matches('\0').len()
        } else {
            index + 1
        };
        let introducer = line.get(introducer_at..).and_then(|it| it.chars().next());
        let title = c == '\u{9d}' || (esc && introducer == Some(']'));
        if title
            || matches!(c, '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}')
            || (esc && matches!(introducer, Some(']' | 'P' | 'X' | '_' | '^')))
        {
            let finish = if title {
                re!(r"\x1b(?:\x00*\\)?|\x{9c}|[\x07\x18\x1a]")
            } else {
                re!(r"\x1b(?:\x00*\\)?|\x{9c}|[\x18\x1a]")
            };
            let from = if esc {
                introducer_at + 1
            } else {
                index + c.len_utf8()
            };
            // A bare ESC interrupts the string and begins the next command.
            index = match finish.find_at(line, from) {
                Some(end) if end.as_str() == "\u{1b}" => end.start(),
                Some(end) => end.end(),
                None => line.len(),
            };
        } else if esc {
            if edits && introducer == Some('7') {
                screen.saved = Some(screen.col);
            } else if edits && introducer == Some('8') {
                screen.restore();
            }
            let from = introducer_at - 1;
            index = escape_length(&line[from..]).map_or(line.len(), |size| from + size);
        } else {
            index += c.len_utf8();
        }
        skip_control!(start);
    }
    // An apparent edit inside a control string does not start a replay.
    Ok(Some(if screen.plain {
        plain + &line[plain_start..]
    } else {
        screen.text()
    }))
}
