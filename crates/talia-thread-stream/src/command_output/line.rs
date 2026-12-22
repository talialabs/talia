//! One row of the screen: runs of text in one style.

use super::unicode::{char_width, is_detached, split_units, text_width, units};

/// Text in one style. The pen is the canonical SGR parameters; empty is the
/// default style.
#[derive(Clone, Debug)]
pub(super) struct Run {
    pub pen: String,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Line {
    pub runs: Vec<Run>,
    /// Columns.
    pub width: usize,
    /// UTF-16 code units.
    pub units: usize,
}

impl Line {
    /// Appends text, as part of the last run if that has the same style.
    pub fn push(&mut self, pen: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        self.width += text_width(text);
        self.units += units(text);
        match self.runs.last_mut() {
            Some(last) if last.pen == pen => last.text.push_str(text),
            _ => self.runs.push(Run {
                pen: pen.to_owned(),
                text: text.to_owned(),
            }),
        }
    }

    pub fn blanks(&mut self, count: usize) {
        if count > 0 {
            self.push("", &" ".repeat(count));
        }
    }

    pub fn append(&mut self, other: &Self) {
        for run in &other.runs {
            self.push(&run.pen, &run.text);
        }
    }

    /// The cells from column `start` to `end`. A wide character cut in half
    /// leaves a blank, and a mark stays with its base.
    pub fn slice(&self, start: usize, end: usize, leading_marks: bool) -> Self {
        let mut out = Self::default();
        if start >= end && !leading_marks {
            return out;
        }
        // Where the last character with a width began and ended.
        let (mut col, mut base, mut base_end) = (0, 0, 0);
        for run in &self.runs {
            if col > end {
                break;
            }
            if run.text.is_ascii() {
                let run_end = col + run.text.len();
                if run_end > start && col < end {
                    let from = start.saturating_sub(col);
                    let to = run.text.len().min(end - col);
                    out.push(&run.pen, run.text.get(from..to).unwrap_or(""));
                }
                base = run_end.saturating_sub(1);
                base_end = run_end;
                col = run_end;
                continue;
            }
            let mut text = String::new();
            for c in run.text.chars() {
                if col > end {
                    break;
                }
                let width = char_width(c);
                if width > 0 {
                    base = col;
                    base_end = col + width;
                }
                if width == 0 {
                    let keep = if base_end == 0 {
                        leading_marks
                    } else {
                        base >= start && base < end && base_end <= end
                    };
                    if keep {
                        text.push(c);
                    }
                } else if col < end && col + width > start {
                    if col >= start && col + width <= end {
                        text.push(c);
                    } else {
                        let cells = end.min(col + width).saturating_sub(start.max(col));
                        text.extend(std::iter::repeat_n(' ', cells));
                    }
                }
                col += width;
            }
            out.push(&run.pen, &text);
        }
        out
    }

    /// `slice` with leading marks exactly when it starts the line.
    pub fn cells(&self, start: usize, end: usize) -> Self {
        self.slice(start, end, start == 0 && end > 0)
    }

    pub fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }

    /// Cuts `count` code units from the start, up to the next whole character,
    /// and returns the columns that went.
    pub fn trim_start(&mut self, count: usize) -> usize {
        let (mut removed_width, mut removed_units) = (0, 0);
        let mut dropped = 0;
        let mut remaining = count;
        while dropped < self.runs.len() {
            let text = &self.runs[dropped].text;
            let (mut cut, _) = split_units(text, remaining);
            while let Some(c) = text[cut..].chars().next() {
                let before = self.runs[..dropped].iter().rev();
                let preceding = text[..cut]
                    .chars()
                    .rev()
                    .chain(before.flat_map(|run| run.text.chars().rev()));
                if !is_detached(c, preceding) {
                    break;
                }
                cut += c.len_utf8();
            }
            removed_width += text_width(&text[..cut]);
            let cut_units = units(&text[..cut]);
            removed_units += cut_units;
            remaining = remaining.saturating_sub(cut_units);
            if cut < text.len() {
                self.runs[dropped].text.drain(..cut);
                break;
            }
            dropped += 1;
        }
        self.runs.drain(..dropped);
        self.units -= removed_units;
        self.width -= removed_width;
        removed_width
    }

    /// The row as text with only SGR escapes, ending in the default style.
    pub fn serialize(&self) -> String {
        let mut out = String::new();
        let mut current = "";
        for run in &self.runs {
            if run.pen != current {
                out.push_str(&sgr(&run.pen));
                current = &run.pen;
            }
            out.push_str(&run.text);
        }
        if !current.is_empty() {
            out.push_str(&sgr(""));
        }
        out
    }

    /// The length of `serialize`, in code units.
    pub fn serialized_units(&self) -> usize {
        let mut length = 0;
        let mut current = "";
        for run in &self.runs {
            if run.pen != current {
                length += sgr(&run.pen).len();
                current = &run.pen;
            }
            length += units(&run.text);
        }
        if !current.is_empty() {
            length += sgr("").len();
        }
        length
    }
}

/// The escape that sets exactly this style.
pub(super) fn sgr(pen: &str) -> String {
    if pen.is_empty() {
        "\x1b[0m".to_owned()
    } else {
        format!("\x1b[0;{pen}m")
    }
}
