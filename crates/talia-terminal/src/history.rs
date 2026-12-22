//! The scrollback of one terminal, held to a number of lines and bytes
//! (`BoundedTerminalHistory` in upstream's `Manager.ts`).

use crate::sequence::{self, GROUND};

/// Dropped text is only cleared away once there is this much of it.
const COMPACT_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct History {
    max_lines: usize,
    max_bytes: usize,
    /// What is kept starts at `start`.
    text: String,
    start: usize,
    line_breaks: usize,
    /// The terminal parser's state where a replay starts.
    state: u32,
    generation: u64,
    /// Bytes appended since the last clear.
    appended: u64,
}

/// Where the history on disk stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub generation: u64,
    pub offset: u64,
    pub file_bytes: u64,
}

/// What to write to bring the file up to date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub data: String,
    /// At the end of the file, instead of replacing it.
    pub append: bool,
    pub cursor: Cursor,
}

fn line_breaks(text: &str) -> usize {
    text.bytes().filter(|b| *b == b'\n').count()
}

impl History {
    #[must_use]
    pub fn new(max_lines: usize, initial: &str, max_bytes: usize) -> Self {
        let mut history = Self {
            max_lines,
            max_bytes,
            text: String::new(),
            start: 0,
            line_breaks: 0,
            state: GROUND,
            generation: 0,
            appended: 0,
        };
        history.append(initial);
        history
    }

    #[must_use]
    pub fn value(&self) -> &str {
        &self.text[self.start..]
    }

    fn push(&mut self, data: &str) {
        self.text.push_str(data);
        self.line_breaks += line_breaks(data);
    }

    pub fn append(&mut self, data: &str) {
        if data.is_empty() {
            return;
        }
        self.appended += data.len() as u64;
        if self.max_bytes == 0 || self.max_lines == 0 {
            self.clear();
            if self.max_bytes > 0 && data.ends_with('\n') {
                self.push("\n");
            }
            return;
        }
        self.push(data);
        self.trim();
    }

    /// Drops the first `bytes` of what is kept, remembering the state they
    /// leave the parser in.
    fn drop_front(&mut self, bytes: usize) {
        let dropped = &self.text[self.start..self.start + bytes];
        self.state = sequence::state_after(self.state, dropped);
        self.line_breaks -= line_breaks(dropped);
        self.start += bytes;
    }

    fn trim(&mut self) {
        let trailing = self.value().ends_with('\n');
        let lines = self.line_breaks + usize::from(!trailing);
        if let Some(extra) = lines.checked_sub(self.max_lines).filter(|n| *n > 0) {
            let cut = self.value().match_indices('\n').nth(extra - 1);
            let cut = cut.map_or(self.value().len(), |(at, _)| at + 1);
            self.drop_front(cut);
        }
        if let Some(excess) = self.value().len().checked_sub(self.max_bytes) {
            let mut cut = excess;
            while !self.value().is_char_boundary(cut) {
                cut += 1;
            }
            self.drop_front(cut);
        }
        // A cut inside a control sequence would replay the rest of it as text.
        if self.state != GROUND {
            let rest = sequence::sequence_end(self.state, self.value());
            self.drop_front(rest);
        }
        if self.start == self.text.len()
            || (self.start > COMPACT_BYTES && self.start * 2 >= self.text.len())
        {
            self.text.drain(..self.start);
            self.start = 0;
        }
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.appended = 0;
        self.text = String::new();
        self.start = 0;
        self.line_breaks = 0;
        self.state = GROUND;
    }

    /// What the file needs since `previous`: the new text at its end, or all of
    /// it once the file would grow past twice the limit.
    #[must_use]
    pub fn update(&self, previous: Option<Cursor>) -> Update {
        let value = self.value();
        let tail = previous
            .filter(|previous| previous.generation == self.generation)
            .and_then(|previous| {
                let new = usize::try_from(self.appended - previous.offset).ok()?;
                let at = value.len().checked_sub(new)?;
                let tail = value.get(at..)?;
                let size = previous.file_bytes + tail.len() as u64;
                (size <= (self.max_bytes as u64).saturating_mul(2)).then_some((tail, size))
            });
        let (data, append, file_bytes) = match tail {
            Some((tail, size)) => (tail, true, size),
            None => (value, false, value.len() as u64),
        };
        Update {
            data: data.to_owned(),
            append,
            cursor: Cursor {
                generation: self.generation,
                offset: self.appended,
                file_bytes,
            },
        }
    }
}

/// Undoes what a shell that is gone may have left switched on: pops past the
/// keyboard protocol stacks of both screens, then clears mouse, paste and focus
/// modes and restores the cursor.
pub const INHERITED_INPUT_RESET: &str = concat!(
    "\u{1b}[?1049h\u{1b}[<100u\u{1b}[=0;1u\u{1b}[?1049l",
    "\u{1b}[?1;9;66;67;1000;1002;1003;1004;1005;1006;1015;2004l",
    "\u{1b}[?25;1035;1036h\u{1b}[<100u\u{1b}[=0;1u\u{1b}[>4m",
);
/// Saves the cursor and leaves the alternate screen.
const LEAVE_ALTERNATE: &str = "\u{1b}7\u{1b}[?1049l";

/// The alternate screen mode a history ends in, if it does.
fn alternate_screen(history: &str) -> Option<u32> {
    let mut mode = None;
    for (at, _) in history.match_indices('\u{1b}') {
        let rest = &history[at + 1..];
        if rest.starts_with('c') {
            mode = None;
            continue;
        }
        let Some(rest) = rest.strip_prefix("[?") else {
            continue;
        };
        let end = rest.find(|c: char| !c.is_ascii_digit() && c != ';');
        let Some(end) = end.filter(|end| *end > 0) else {
            continue;
        };
        let set = match rest.as_bytes()[end] {
            b'h' => true,
            b'l' => false,
            _ => continue,
        };
        for parameter in rest[..end].split(';') {
            if let Ok(number @ (47 | 1047 | 1049)) = parameter.parse() {
                mode = if set { mode.or(Some(number)) } else { None };
            }
        }
    }
    mode
}

/// A history read from disk, for a new shell: cut to the limits with room for
/// what switches the old shell's terminal modes off.
#[must_use]
pub fn neutralize(history: &str, max_lines: usize, max_bytes: usize) -> String {
    let reset = if history.contains('\u{1b}') {
        INHERITED_INPUT_RESET.len() + LEAVE_ALTERNATE.len()
    } else {
        0
    };
    // The suffix occupies the empty line after a trailing newline, too.
    let lines = if reset > 0 && history.ends_with('\n') {
        max_lines.saturating_sub(1)
    } else {
        max_lines
    };
    let cut = History::new(lines, history, max_bytes.saturating_sub(reset));
    let mut result = cut.value().to_owned();
    if !result.contains('\u{1b}') {
        return result;
    }
    // A client may trim away the entry, leaving it on the main screen: save the
    // cursor before leaving.
    if let Some(mode) = alternate_screen(&result) {
        result.push_str(&format!("\u{1b}7\u{1b}[?{mode}l"));
    }
    result.push_str(INHERITED_INPUT_RESET);
    result
}
