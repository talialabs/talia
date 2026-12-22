//! The screen of a command's output (`@t3tools/shared/terminalOutput`): enough
//! of a terminal that a redrawn progress bar stays one line and colours stay.
//! Only the last 64 lines can be reached by the cursor and nothing wraps.
//!
//! Lengths are UTF-16 code units and columns are terminal cells, as upstream
//! counts them. `upstream/make-terminal-fixtures.mjs` compares the two.
//! Upstream also overwrites in place to stay fast on floods; it writes the same
//! as the plain path here.

use super::line::{Line, sgr};
use super::sgr;
use super::tail::{Text, tail_parts};
use super::unicode::{char_width, text_width, units};

/// `TERMINAL_OUTPUT_TAIL_CHARS`.
pub const TAIL_UNITS: usize = 64 * 1024;
/// How many lines the cursor can reach.
const LIVE_LINES: usize = 64;
const MAX_PENDING_ESCAPE: usize = 64;
const MAX_COLUMN: usize = 2 * TAIL_UNITS;
const MAX_LINE_RUNS: usize = 2048;
const TAB: usize = 8;

#[derive(Clone, Debug)]
struct Saved {
    row: usize,
    col: usize,
    /// `ESC 7` keeps the style too; `CSI s` does not.
    pen: Option<String>,
}

/// What the output looks like so far, and what is needed to go on.
#[derive(Clone, Debug)]
pub struct Screen {
    truncated: bool,
    /// An unfinished escape sequence awaiting the next chunk.
    pending: String,
    /// Lines that scrolled out, each ending in a newline, as head and tail.
    head: Text,
    scrolled: Text,
    /// Never empty.
    lines: Vec<Line>,
    row: usize,
    col: usize,
    pen: String,
    saved: Option<Saved>,
    /// Output was discarded on purpose during this feed.
    dropped: bool,
    max: usize,
}

impl Default for Screen {
    fn default() -> Self {
        Self::bounded(TAIL_UNITS)
    }
}

fn string_introducer(c: char) -> bool {
    matches!(c, ']' | 'P' | 'X' | '_' | '^')
}

/// The end of the escape sequence whose second character `next` is at `start`,
/// with what follows it at `after`; `None` while it is unfinished.
fn escape_end(input: &str, start: usize, next: char, after: usize) -> Option<usize> {
    // A second ESC restarts the sequence.
    if next == '\x1b' {
        return Some(start);
    }
    if next == '[' {
        for (at, c) in input[after..].char_indices() {
            let at = after + at;
            match c {
                // A new ESC cancels an unfinished CSI.
                '\x1b' => return Some(at),
                // CAN and SUB cancel and are consumed, as is a final byte or a
                // character outside ASCII.
                '\x18' | '\x1a' | '@'..='~' => return Some(at + 1),
                c if !c.is_ascii() => return Some(at + c.len_utf8()),
                _ => {}
            }
        }
        return None;
    }
    if string_introducer(next) {
        for (at, c) in input[after..].char_indices() {
            let at = after + at;
            match c {
                '\x07' if next == ']' => return Some(at + 1),
                '\x18' | '\x1a' | '\u{9c}' => return Some(at + c.len_utf8()),
                // So that stray introducers in binary output hide one line.
                '\n' => return Some(at),
                '\x1b' => {
                    let after = input[at + 1..].chars().next()?;
                    return Some(if after == '\\' { at + 2 } else { at });
                }
                _ => {}
            }
        }
        return None;
    }
    // Intermediate bytes, then one final byte.
    let skipped = input[start..]
        .bytes()
        .take_while(|&byte| byte == 0 || (0x20..=0x2f).contains(&byte))
        .count();
    let cursor = start + skipped;
    let last = input[cursor..].chars().next()?;
    // After intermediates, a control is not a final byte.
    if cursor > start && !('0'..='~').contains(&last) {
        return Some(cursor);
    }
    Some(cursor + last.len_utf8())
}

/// The serialized length of what would be joined.
fn joined(parts: &[Text]) -> String {
    parts.iter().map(|part| part.text.as_str()).collect()
}

impl Screen {
    /// A screen that keeps at most `max` code units. Upstream's is `TAIL_UNITS`.
    pub fn bounded(max: usize) -> Self {
        Self {
            truncated: false,
            pending: String::new(),
            head: Text::default(),
            scrolled: Text::default(),
            lines: vec![Line::default()],
            row: 0,
            col: 0,
            pen: String::new(),
            saved: None,
            dropped: false,
            max,
        }
    }

    /// Whether earlier output was dropped to keep the tail bounded.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Applies the next chunk of raw output (`appendTerminalOutputScreen`).
    pub fn append(&mut self, chunk: &str) {
        if self.pending.is_empty() && chunk.is_empty() {
            return;
        }
        let mut input = std::mem::take(&mut self.pending);
        input.push_str(chunk);
        self.dropped = false;
        self.pending = self.feed(&input);
        self.bound_window();
    }

    fn bound_window(&mut self) {
        let max = self.max;
        let mut window: usize = self.lines.iter().map(|line| line.units).sum();
        while window > max && self.row > 0 {
            window -= self.scroll_out();
        }
        // Lines below a cursor that moved up cannot scroll out; they keep only
        // their ends.
        if window > max {
            let above: usize = self.lines[..=self.row].iter().map(|line| line.units).sum();
            let mut budget = max.saturating_sub(above);
            for row in self.row + 1..self.lines.len() {
                let line = &mut self.lines[row];
                let length = line.units;
                if budget < length {
                    self.truncated = true;
                    let removed = line.trim_start(length - budget);
                    if let Some(saved) = self.saved.as_mut().filter(|saved| saved.row == row) {
                        saved.col = saved.col.saturating_sub(removed);
                    }
                }
                budget = budget.saturating_sub(self.lines[row].units);
            }
        }
        if self.dropped {
            self.truncated = true;
        }
        let parts = vec![
            std::mem::take(&mut self.head),
            std::mem::take(&mut self.scrolled),
        ];
        let (parts, cut) = tail_parts(parts, max);
        self.truncated |= cut;
        if !self.truncated {
            let mut total: usize = parts.iter().map(|part| part.units).sum();
            total += self.lines.len() - 1;
            for line in &self.lines {
                total += line.serialized_units();
                if total > max {
                    self.truncated = true;
                    break;
                }
            }
        }
        self.settle_parts(parts);
    }

    fn settle_parts(&mut self, parts: Vec<Text>) {
        let mut parts = parts.into_iter();
        self.head = parts.next().unwrap_or_default();
        self.scrolled = parts.next().unwrap_or_default();
    }

    fn write(&mut self, text: &str, insert: bool) {
        let width = text_width(text);
        let col = self.col;
        let line = &mut self.lines[self.row];
        if col >= line.width {
            line.blanks(col - line.width);
            line.push(&self.pen, text);
        } else {
            let mut written = line.slice(0, col, true);
            written.push(&self.pen, text);
            let from = if insert { col } else { col + width };
            written.append(&line.slice(from, line.width, false));
            *line = written;
        }
        if !insert {
            self.col += width;
        }
        self.bound_line();
    }

    /// Keeps the line just written within the run and output budgets.
    fn bound_line(&mut self) {
        let line = &mut self.lines[self.row];
        if line.runs.len() > MAX_LINE_RUNS {
            // Flatten old runs so that later trimming stays cheap.
            let keep = line.runs.len() - MAX_LINE_RUNS / 8;
            let plain = line.runs[..keep].iter().map(|run| run.text.as_str());
            let flat = super::line::Run {
                pen: String::new(),
                text: plain.collect(),
            };
            line.runs.splice(..keep, [flat]);
        }
        if line.units > self.max {
            let removed = line.trim_start(line.units - self.max);
            self.dropped = true;
            self.col = self.col.saturating_sub(removed);
            if let Some(saved) = self.saved.as_mut().filter(|saved| saved.row == self.row) {
                saved.col = saved.col.saturating_sub(removed);
            }
        }
    }

    fn newline(&mut self) {
        self.row += 1;
        self.col = 0;
        if self.row == self.lines.len() {
            self.lines.push(Line::default());
        }
        while self.lines.len() > LIVE_LINES {
            self.scroll_out();
        }
    }

    /// Moves the top line to the scrollback and returns its length.
    fn scroll_out(&mut self) -> usize {
        let line = self.lines.remove(0);
        self.settle(&line.serialize());
        self.row = self.row.saturating_sub(1);
        if let Some(saved) = &mut self.saved {
            saved.row = saved.row.saturating_sub(1);
        }
        line.units
    }

    fn settle(&mut self, text: &str) {
        self.scrolled.push_line(text);
        if self.head.units + self.scrolled.units > 2 * self.max {
            let parts = vec![
                std::mem::take(&mut self.head),
                std::mem::take(&mut self.scrolled),
            ];
            let (parts, _) = tail_parts(parts, self.max);
            self.settle_parts(parts);
            self.dropped = true;
        }
    }

    /// Rows and columns may be anything a CSI asked for.
    fn move_to(&mut self, row: f64, col: f64) {
        self.row = row.clamp(0.0, (LIVE_LINES - 1) as f64) as usize;
        while self.lines.len() <= self.row {
            self.lines.push(Line::default());
        }
        self.col = col.clamp(0.0, MAX_COLUMN as f64) as usize;
    }

    fn erase_line(&mut self, mode: f64) {
        let col = self.col;
        let line = &mut self.lines[self.row];
        if mode == 0.0 {
            *line = line.cells(0, col);
        } else if mode == 1.0 {
            let mut erased = Line::default();
            erased.blanks((col + 1).min(line.width));
            erased.append(&line.cells(col + 1, line.width));
            *line = erased;
        } else if mode == 2.0 {
            *line = Line::default();
        }
    }

    fn csi(&mut self, params: &str, last: char) {
        let numeric = |c: char| c.is_ascii_digit() || c == ';' || c == ':';
        if !params.chars().all(numeric) || (last != 'm' && params.contains(':')) {
            return;
        }
        if last == 'm' {
            self.pen = sgr::apply(&self.pen, params);
            return;
        }
        let numbers = if params.is_empty() {
            Vec::new()
        } else {
            sgr::params(params)
        };
        let first = numbers.first().copied();
        let count = first.filter(|&n| n != 0.0).unwrap_or(1.0).max(1.0);
        // Saturates: the count may be any number.
        let times = count as usize;
        let (row, col) = (self.row as f64, self.col as f64);
        let tab = TAB as f64;
        match last {
            '@' => {
                if self.col < self.lines[self.row].width {
                    self.write(&" ".repeat(times.min(self.max)), true);
                }
            }
            'A' => self.move_to(row - count, col),
            'B' | 'e' => self.move_to(row + count, col),
            'C' | 'a' => self.move_to(row, col + count),
            'D' => self.move_to(row, col - count),
            'E' => self.move_to(row + count, 0.0),
            'F' => self.move_to(row - count, 0.0),
            'G' | '`' => self.move_to(row, count - 1.0),
            'I' => self.move_to(row, ((col / tab).floor() + count) * tab),
            // Backtab from an exact stop moves to the preceding one.
            'Z' => self.move_to(row, ((col / tab).ceil() - count) * tab),
            'd' => self.move_to(count - 1.0, col),
            // Rows count from the top of the window: there is no screen height.
            'H' | 'f' => {
                let column = numbers.get(1).copied().filter(|&n| n != 0.0);
                self.move_to(count - 1.0, column.unwrap_or(1.0).max(1.0) - 1.0);
            }
            'b' => self.repeat(count),
            'X' => {
                let width = self.lines[self.row].width;
                let cells = times.min(width.saturating_sub(self.col));
                if cells > 0 {
                    let line = &mut self.lines[self.row];
                    let mut written = line.slice(0, self.col, true);
                    written.push("", &" ".repeat(cells));
                    written.append(&line.slice(self.col + cells, line.width, false));
                    *line = written;
                }
            }
            'K' => self.erase_line(first.unwrap_or(0.0)),
            'M' => {
                // Rows below move up and blank rows refill the bottom.
                let height = self.lines.len();
                let end = height.min(self.row.saturating_add(times));
                self.lines.drain(self.row..end);
                self.lines.resize_with(height, Line::default);
                self.col = 0;
            }
            'J' => self.erase_display(first.unwrap_or(0.0)),
            // A five-parameter CSI T is mouse tracking.
            'S' | 'T' if numbers.len() <= 1 => self.scroll(last == 'S', times),
            'L' => {
                let added = times.min(LIVE_LINES);
                let blanks = std::iter::repeat_with(Line::default).take(added);
                self.lines.splice(self.row..self.row, blanks);
                self.lines.truncate(LIVE_LINES);
                self.col = 0;
            }
            's' => {
                self.saved = Some(Saved {
                    row: self.row,
                    col: self.col,
                    pen: None,
                });
            }
            'u' => {
                if let Some(saved) = &self.saved {
                    self.move_to(saved.row as f64, saved.col as f64);
                }
            }
            _ => {}
        }
    }

    /// REP: the cell left of the cursor again, two columns for a wide one.
    fn repeat(&mut self, count: f64) {
        let line = &self.lines[self.row];
        let cell = |back: usize| line.cells(self.col.saturating_sub(back), self.col).text();
        let wide = cell(2);
        let is_wide = wide.chars().next().is_some_and(|c| char_width(c) == 2);
        let character = if is_wide { wide } else { cell(1) };
        if character.is_empty() {
            return;
        }
        // A cell may hold many marks, so the copies are bounded in length too.
        let most = self.max.div_ceil(units(&character));
        let copies = if count < most as f64 {
            count as usize
        } else {
            most
        };
        self.write(&character.repeat(copies), false);
    }

    fn erase_display(&mut self, mode: f64) {
        if mode == 0.0 {
            self.erase_line(0.0);
            self.lines.truncate(self.row + 1);
        } else if mode == 1.0 {
            for line in &mut self.lines[..self.row] {
                *line = Line::default();
            }
            self.erase_line(1.0);
        } else if mode == 3.0 {
            if !self.head.text.is_empty() || !self.scrolled.text.is_empty() {
                self.dropped = true;
            }
            self.head = Text::default();
            self.scrolled = Text::default();
        } else if mode == 2.0 {
            self.lines = vec![Line::default()];
            self.row = 0;
            self.col = 0;
        }
    }

    /// SU and SD. Neither moves the cursor or adds to the scrollback.
    fn scroll(&mut self, up: bool, times: usize) {
        let rows = times.min(LIVE_LINES);
        if up {
            self.lines.drain(..rows.min(self.lines.len()));
        } else {
            let blanks = std::iter::repeat_with(Line::default).take(rows);
            self.lines.splice(0..0, blanks);
            self.lines.truncate(LIVE_LINES);
        }
        while self.lines.len() > self.row + 1
            && self.lines.last().is_some_and(|line| line.runs.is_empty())
        {
            self.lines.pop();
        }
        self.move_to(self.row as f64, self.col as f64);
    }

    fn escape(&mut self, sequence: &str) {
        let mut chars = sequence.chars().skip(1);
        match chars.next() {
            Some('[') => {
                let body = &sequence[2..];
                match body.chars().next_back() {
                    Some(last) => self.csi(&body[..body.len() - last.len_utf8()], last),
                    None => self.csi("", '['),
                }
                return;
            }
            _ if sequence.len() != 2 => return,
            _ => {}
        }
        match &sequence[1..] {
            // RIS clears like `clear` and resets the pen and the saved cursor.
            "c" => {
                self.csi("3", 'J');
                self.csi("2", 'J');
                self.pen.clear();
                self.saved = None;
            }
            "7" => {
                self.saved = Some(Saved {
                    row: self.row,
                    col: self.col,
                    pen: Some(self.pen.clone()),
                });
            }
            "8" => {
                if let Some(saved) = self.saved.clone() {
                    self.move_to(saved.row as f64, saved.col as f64);
                    if let Some(pen) = saved.pen {
                        self.pen = pen;
                    }
                }
            }
            "M" => self.reverse_index(),
            "E" => self.newline(),
            "D" => self.index(),
            _ => {}
        }
    }

    /// IND: a line feed that keeps the column.
    fn index(&mut self) {
        let col = self.col;
        self.newline();
        self.col = col;
    }

    /// RI: at the top, the live rows scroll down and the cursor stays.
    fn reverse_index(&mut self) {
        if self.row > 0 {
            self.move_to(self.row as f64 - 1.0, self.col as f64);
            return;
        }
        self.lines.insert(0, Line::default());
        if self.lines.len() > LIVE_LINES
            || self.lines.last().is_some_and(|line| line.runs.is_empty())
        {
            self.lines.pop();
        }
    }

    /// Whether `c` was a control with no more to it.
    fn control(&mut self, c: char) -> bool {
        match c {
            '\n' | '\x0b' | '\x0c' => self.newline(),
            '\r' => self.col = 0,
            '\x08' => self.col = self.col.saturating_sub(1),
            '\t' => self.csi("", 'I'),
            // BEL and NUL padding have no effect on the screen.
            _ => return c == '\x07' || c == '\0',
        }
        true
    }

    /// Writes text whose only controls are tabs.
    fn write_tabbed(&mut self, text: &str) {
        for (index, field) in text.split('\t').enumerate() {
            if index > 0 {
                self.control('\t');
            }
            if !field.is_empty() {
                self.write(field, false);
            }
        }
    }

    /// Applies `input` and returns the unfinished escape left at its end.
    fn feed(&mut self, input: &str) -> String {
        let mut printable = 0;
        let mut index = 0;
        while let Some(c) = input[index..].chars().next() {
            let after = index + c.len_utf8();
            if c == '\t' || !c.is_control() {
                index = after;
                continue;
            }
            if index > printable {
                self.write_tabbed(&input[printable..index]);
            }
            printable = after;
            // A C1 introducer stands for ESC and its 7-bit introducer.
            let c1 = match c {
                '\u{90}' => Some('P'),
                '\u{98}' => Some('X'),
                '\u{9b}' => Some('['),
                '\u{9d}' => Some(']'),
                '\u{9e}' => Some('^'),
                '\u{9f}' => Some('_'),
                _ => None,
            };
            if c != '\x1b' && c1.is_none() {
                match c {
                    // NEL, IND and RI.
                    '\u{85}' => self.newline(),
                    '\u{84}' => self.index(),
                    '\u{8d}' => self.reverse_index(),
                    _ => {
                        self.control(c);
                    }
                }
                index = after;
                continue;
            }
            // Where the second character is.
            let mut start = if c1.is_some() { index } else { after };
            if c1.is_none() {
                // Controls right after ESC apply now.
                while let Some(next) = input[start..].chars().next()
                    && self.control(next)
                {
                    start += next.len_utf8();
                }
            }
            let next = c1.or_else(|| input[start..].chars().next());
            let rest = if c1.is_some() { after } else { start };
            let end = next.and_then(|next| {
                let past = if c1.is_some() {
                    after
                } else {
                    start + next.len_utf8()
                };
                escape_end(input, start, next, past)
            });
            let mut sequence = String::from('\x1b');
            sequence.extend(c1);
            sequence.push_str(input.get(rest..end.unwrap_or(input.len())).unwrap_or(""));
            match sequence.chars().nth(1) {
                // Controls inside a CSI apply now and are left out of it.
                Some('[') => {
                    let mut kept = String::with_capacity(sequence.len());
                    for c in sequence.chars() {
                        if matches!(
                            c,
                            '\0' | '\x07' | '\x08' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'
                        ) {
                            self.control(c);
                        } else {
                            kept.push(c);
                        }
                    }
                    sequence = kept;
                }
                Some(second) if string_introducer(second) => {}
                // NUL padding goes before the limit on a pending escape.
                _ => sequence.retain(|c| c != '\0'),
            }
            let Some(end) = end else {
                if units(&sequence) <= MAX_PENDING_ESCAPE {
                    return sequence;
                }
                // Keep the introducer, so that a long string stays hidden
                // until it ends.
                return match sequence.chars().nth(1) {
                    Some(second) if string_introducer(second) => {
                        let ending = if sequence.ends_with('\x1b') {
                            "\x1b"
                        } else {
                            ""
                        };
                        format!("\x1b{second}{ending}")
                    }
                    _ => String::new(),
                };
            };
            self.escape(&sequence);
            index = end;
            printable = end;
        }
        if input.len() > printable {
            self.write_tabbed(&input[printable..]);
        }
        String::new()
    }

    /// The tail as text with SGR escapes, and whether output was dropped
    /// (`formatTerminalOutput`).
    pub fn format(&self) -> (String, bool) {
        let window: Vec<String> = self.lines.iter().map(Line::serialize).collect();
        let mut parts = vec![self.head.clone()];
        if !self.scrolled.text.is_empty() {
            parts.push(self.scrolled.clone());
        }
        parts.push(Text::new(window.join("\n")));
        let (parts, cut) = tail_parts(parts, self.max);
        (joined(&parts), self.truncated || cut)
    }

    /// Text that rebuilds this screen from an empty one, cursor, style and
    /// pending escape included, so that later chunks apply the same way
    /// (`terminalOutputResumeText`).
    pub fn resume_text(&self) -> String {
        let last = self.lines.len() - 1;
        let mut replay = format!("{}{}", self.head.text, self.scrolled.text);
        // A full window would hide the scrollback until the next redraw.
        if !replay.is_empty() && last < LIVE_LINES - 1 {
            replay.push_str(&"\n".repeat(LIVE_LINES - 1));
            replay.push_str("\x1b[2J");
        }
        let window: Vec<String> = self.lines.iter().map(Line::serialize).collect();
        replay.push_str(&window.join("\n"));
        let go_to = |row: usize, col: usize| {
            let up = last.saturating_sub(row);
            let up = if up > 0 {
                format!("\x1b[{up}A")
            } else {
                String::new()
            };
            format!("{up}\x1b[{}G", col + 1)
        };
        let mut suffix = String::new();
        let mut pen = "";
        if let Some(saved) = &self.saved {
            let save = if saved.pen.is_none() {
                "\x1b[s"
            } else {
                "\x1b7"
            };
            if let Some(saved_pen) = saved.pen.as_deref().filter(|pen| !pen.is_empty()) {
                suffix.push_str(&sgr(saved_pen));
                pen = saved_pen;
            }
            if saved.row > last {
                let extra = saved.row - last;
                suffix.push_str(&"\n".repeat(extra));
                suffix.push_str(&format!("\x1b[{}G{save}", saved.col + 1));
                let past = self.lines[last].width + 2;
                suffix.push_str(&format!("\x1b[{extra}A\x1b[{past}G\x1b[J"));
            } else {
                suffix.push_str(&go_to(saved.row, saved.col));
                suffix.push_str(save);
                if last > saved.row {
                    suffix.push_str(&format!("\x1b[{}B", last - saved.row));
                }
            }
        }
        if self.saved.is_some() || self.row < last || self.col != self.lines[self.row].width {
            suffix.push_str(&go_to(self.row, self.col));
        }
        if self.pen != pen {
            suffix.push_str(&sgr(&self.pen));
        }
        replay + &suffix + &self.pending
    }
}

/// What one text shows, bounded (`normalizeTerminalOutput`).
pub(super) fn normalize_bounded(text: &str, max: usize) -> (String, bool) {
    if text.is_empty() {
        return (String::new(), false);
    }
    let mut screen = Screen::bounded(max);
    screen.append(text);
    screen.format()
}

/// What one text shows, at most `TAIL_UNITS` of it.
pub fn normalize(text: &str) -> (String, bool) {
    normalize_bounded(text, TAIL_UNITS)
}
