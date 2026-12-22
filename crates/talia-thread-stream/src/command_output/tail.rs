//! Keeping the end of serialized output (`terminalOutputTail`).

use super::line::sgr;
use super::unicode::{is_detached, split_units, units};

/// A string that knows its length in code units.
#[derive(Clone, Debug, Default)]
pub(super) struct Text {
    pub text: String,
    pub units: usize,
}

impl Text {
    pub fn new(text: String) -> Self {
        let units = units(&text);
        Self { text, units }
    }

    pub fn push_line(&mut self, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
        self.units += units(line) + 1;
    }
}

/// The characters before byte `end`, nearest first, without the style escapes.
struct Preceding<'a> {
    text: &'a str,
    end: usize,
}

impl Iterator for Preceding<'_> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        let bytes = self.text.as_bytes();
        while self.end > 0 && bytes[self.end - 1] == b'm' {
            let mut start = self.end - 1;
            while start > 0 && matches!(bytes[start - 1], b'0'..=b'9' | b';' | b':') {
                start -= 1;
            }
            if start < 2 || !bytes[..start].ends_with(b"\x1b[") {
                break;
            }
            self.end = start - 2;
        }
        let c = self.text[..self.end].chars().next_back()?;
        self.end -= c.len_utf8();
        Some(c)
    }
}

/// Where a cut at byte `index` may safely start, and the style in force there.
fn style_at(text: &str, index: usize) -> (usize, String) {
    let mut cursor = text[..index].rfind('\n').map_or(0, |at| at + 1);
    let mut prefix = "";
    while cursor < index {
        let Some(found) = text[cursor..].find("\x1b[").map(|at| cursor + at) else {
            break;
        };
        if found >= index {
            break;
        }
        let Some(end) = text[found..].find('m').map(|at| found + at) else {
            break;
        };
        if end >= index {
            return (end + 1, text[found..=end].to_owned());
        }
        prefix = &text[found..=end];
        cursor = end + 1;
    }
    let prefix = if prefix == sgr("") { "" } else { prefix };
    (index, prefix.to_owned())
}

/// The last `max` code units, preferring to start on a fresh line, and whether
/// anything went.
pub(super) fn tail(text: Text, max: usize) -> (Text, bool) {
    if text.units <= max {
        return (text, false);
    }
    let start = text.units - max;
    // Not exact when the cut falls between the halves of a surrogate pair.
    let (at, exact) = split_units(&text.text, start);
    let text = text.text;
    let kept = |from: usize| (Text::new(text[from..].to_owned()), true);
    if exact && text[..at].ends_with('\n') {
        return kept(at);
    }
    // Drop the partial first line unless that would discard most of the tail.
    if let Some(newline) = text[at..].find('\n').map(|found| at + found)
        && (units(&text[at..newline]) + usize::from(!exact)) * 4 < max
    {
        return kept(newline + 1);
    }
    // Inside a line: never split an escape, keep the style in force, and skip
    // what belongs to a character that is gone.
    let (mut at, mut prefix) = style_at(&text, at);
    while at < text.len() {
        if text[at..].starts_with("\x1b[") {
            let Some(end) = text[at + 2..].find('m').map(|found| at + 2 + found) else {
                break;
            };
            let sequence = &text[at..=end];
            prefix = if sequence == sgr("") {
                String::new()
            } else {
                sequence.to_owned()
            };
            at = end + 1;
            continue;
        }
        let Some(c) = text[at..].chars().next() else {
            break;
        };
        let preceding = Preceding {
            text: &text,
            end: at,
        };
        if !is_detached(c, preceding) {
            break;
        }
        at += c.len_utf8();
    }
    let rest = if at < text.len() {
        prefix + &text[at..]
    } else {
        String::new()
    };
    (Text::new(rest), true)
}

/// `tail` of the parts joined, still in parts: a cut at a line's end copies
/// only the part it lands in.
pub(super) fn tail_parts(mut parts: Vec<Text>, max: usize) -> (Vec<Text>, bool) {
    let total: usize = parts.iter().map(|part| part.units).sum();
    if total <= max {
        return (parts, false);
    }
    let start = total - max;
    let mut after_newline = false;
    let mut offset = 0;
    for index in 0..parts.len() {
        let part = &parts[index];
        if offset + part.units > start {
            // Code units into this part; none if it begins after `start`.
            let local = start.checked_sub(offset);
            let (from, exact) = split_units(&part.text, local.unwrap_or(0));
            let at_line_start = match local {
                Some(0) => after_newline,
                Some(_) => exact && part.text[..from].ends_with('\n'),
                None => false,
            };
            let mut cut = at_line_start.then_some(from);
            if cut.is_none()
                && let Some(newline) = part.text[from..].find('\n').map(|found| from + found)
            {
                // Far into the tail: joining below keeps more.
                let into = offset + units(&part.text[..newline]);
                if into >= start && (into - start) * 4 >= max {
                    break;
                }
                cut = Some(newline + 1);
            }
            if let Some(from) = cut {
                let rest = Text::new(part.text[from..].to_owned());
                parts.splice(..=index, [rest]);
                return (parts, true);
            }
        }
        if part.units > 0 {
            after_newline = part.text.ends_with('\n');
        }
        offset += part.units;
    }
    let joined: String = parts.iter().map(|part| part.text.as_str()).collect();
    (vec![tail(Text::new(joined), max).0], true)
}
