//! The system's spell check in the fields one writes prose in, as a page's `textarea` has it: which
//! words it marks and what the field's menu offers for one is the system's (`El::spellcheck`); here is
//! what of a text it leaves alone. Chips are left alone by the field itself.

use std::ops::Range;

use rune::El;

use crate::app::App;
use crate::select_all;

/// The longest text that is checked, in bytes. A Mac's checker is given the whole text at each key
/// and takes longer than there is between two keys for more than this: the answers would pile up.
const LONGEST: usize = 10_000;

/// A field one writes prose in, put after its `build`.
pub trait Prose {
    /// The system's marks under misspelled words, but not in code and in paths, and "Select All" in
    /// the menu of a right press.
    fn prose(self) -> Self;
}

impl Prose for El {
    /// The kit puts boxes around the input this is about.
    fn prose(mut self) -> El {
        let input = self
            .cold
            .get_mut_if_some()
            .and_then(|cold| cold.input.as_deref());
        if let Some(input) = input {
            let text = &input.edit.text;
            let apart = (text.len() <= LONGEST).then(|| apart(text));
            let field = self.field_menu(
                |_: &mut App, _, menu| select_all::in_field(menu),
                |_: &mut App, _, _, _| {},
            );
            return match apart {
                Some(apart) => field.spellcheck(true).spellcheck_skip(apart),
                None => field,
            };
        }
        let inner = std::mem::take(&mut self.children);
        self.children(inner.into_iter().map(Prose::prose))
    }
}

/// What of `text` is no prose, in order and without overlaps: fenced code, code in backticks, and
/// words that are a path, an address, a name out of code or an option of a command.
pub fn apart(text: &str) -> Vec<Range<usize>> {
    let mut apart = Vec::new();
    let mut at = 0;
    // The fence that is open: its sign, how many of it, and where it began.
    let mut fence: Option<(u8, usize, usize)> = None;
    let mut prose = 0;
    for line in text.split_inclusive('\n') {
        let end = at + line.len();
        let sign = fence_of(line);
        match (fence, sign) {
            (None, Some((sign, count, _))) => {
                in_prose(text, prose..at, &mut apart);
                fence = Some((sign, count, at));
            }
            (Some((open, least, from)), Some((sign, count, true)))
                if sign == open && count >= least =>
            {
                apart.push(from..end);
                fence = None;
                prose = end;
            }
            _ => {}
        }
        at = end;
    }
    match fence {
        // One still being written has no end yet.
        Some((_, _, from)) => apart.push(from..text.len()),
        None => in_prose(text, prose..text.len(), &mut apart),
    }
    apart
}

/// The sign and length of the fence `line` is, and whether nothing follows it, as at a block's end.
fn fence_of(line: &str) -> Option<(u8, usize, bool)> {
    let inner = line.trim_start_matches(' ');
    let sign = *inner.as_bytes().first()?;
    if line.len() - inner.len() > 3 || !matches!(sign, b'`' | b'~') {
        return None;
    }
    let count = run(inner.as_bytes(), sign);
    let rest = &inner[count..];
    // Backticks later in the line make it code within the line.
    let is_fence = count >= 3 && !(sign == b'`' && rest.contains('`'));
    is_fence.then(|| (sign, count, rest.trim().is_empty()))
}

fn run(bytes: &[u8], sign: u8) -> usize {
    bytes.iter().take_while(|byte| **byte == sign).count()
}

/// Code in backticks and the words that are none, in the part of `text` outside fences.
fn in_prose(text: &str, part: Range<usize>, apart: &mut Vec<Range<usize>>) {
    let mut words = part.start;
    let mut at = part.start;
    let bytes = &text.as_bytes()[..part.end];
    while let Some(found) = bytes[at..].iter().position(|byte| *byte == b'`') {
        let from = at + found;
        let count = run(&bytes[from..], b'`');
        at = from + count;
        if let Some(end) = closing(bytes, at, count) {
            in_words(text, words..from, apart);
            apart.push(from..end);
            (words, at) = (end, end);
        }
    }
    in_words(text, words..part.end, apart);
}

/// Where the code that began before `at` with `count` backticks ends: in its own paragraph.
fn closing(bytes: &[u8], mut at: usize, count: usize) -> Option<usize> {
    while at < bytes.len() {
        match bytes[at] {
            b'`' => {
                let found = run(&bytes[at..], b'`');
                at += found;
                if found == count {
                    return Some(at);
                }
            }
            b'\n' if bytes.get(at + 1) == Some(&b'\n') => return None,
            _ => at += 1,
        }
    }
    None
}

fn in_words(text: &str, part: Range<usize>, apart: &mut Vec<Range<usize>>) {
    let start = part.start;
    let mut from = None;
    for (at, sign) in text[part.clone()].char_indices() {
        let at = start + at;
        if !sign.is_whitespace() {
            from.get_or_insert(at);
        } else if let Some(from) = from.take()
            && is_no_word(&text[from..at])
        {
            apart.push(from..at);
        }
    }
    if let Some(from) = from
        && is_no_word(&text[from..part.end])
    {
        apart.push(from..part.end);
    }
}

/// Whether `word`, with the signs around it, is a path, an address, a name out of code or an option.
fn is_no_word(word: &str) -> bool {
    let word = word.trim_matches(|sign: char| {
        matches!(
            sign,
            '(' | ')' | '[' | ']' | '"' | '\'' | ',' | ';' | ':' | '!' | '?' | '*' | '“' | '”'
        )
    });
    let bytes = word.as_bytes();
    if matches!(bytes.first(), Some(b'@' | b'$' | b'~' | b'#')) || word.starts_with("--") {
        return true;
    }
    bytes.iter().enumerate().any(|(at, byte)| {
        let before = at.checked_sub(1).map(|at| bytes[at]);
        let after = bytes.get(at + 1).copied();
        match byte {
            b'/' | b'\\' | b'`' | b'=' | b'<' | b'>' | b'{' | b'}' | b'@' => true,
            b'_' => before.is_some_and(is_part) && after.is_some_and(is_part),
            // `main.rs` and `.env`, not the end of a sentence.
            b'.' => after.is_some_and(|after| after.is_ascii_lowercase()),
            b':' => after == Some(b':'),
            // `fooBar`, `utf8`.
            b'A'..=b'Z' => before.is_some_and(|before| before.is_ascii_lowercase()),
            b'0'..=b'9' => before.is_some_and(|before| before.is_ascii_alphabetic()),
            _ => false,
        }
    })
}

fn is_part(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left_out(text: &str) -> Vec<&str> {
        apart(text).into_iter().map(|range| &text[range]).collect()
    }

    #[test]
    fn prose_is_checked_whole() {
        for text in [
            "",
            "This is wrnog. Next one, (too)!",
            "Ein Wort – und noch eins: schön",
            "日本語 テスト",
            "well-known half - half",
            "one ` alone",
        ] {
            let expected: Vec<&str> = text.split(' ').filter(|word| *word == "`").collect();
            assert_eq!(left_out(text), expected, "{text}");
        }
    }

    #[test]
    fn code_is_left_out() {
        assert_eq!(left_out("a `wrnog b` c"), ["`wrnog b`"]);
        assert_eq!(left_out("a ``x ` y`` c"), ["``x ` y``"]);
        // Not closed in its paragraph: only the word it stands at.
        assert_eq!(left_out("a `wrnog b\n\nc` d"), ["`wrnog", "c`"]);
        let fenced = "befor\n```rust\nlet wrnog;\n```\naftr";
        assert_eq!(left_out(fenced), ["```rust\nlet wrnog;\n```\n"]);
        assert_eq!(left_out("a\n~~~\nb c"), ["~~~\nb c"]);
        // A shorter fence, and one with words after it, close nothing.
        assert_eq!(
            left_out("````\na\n```\nb\n```` c\n````\nd"),
            ["````\na\n```\nb\n```` c\n````\n"]
        );
    }

    #[test]
    fn paths_and_names_are_left_out() {
        for word in [
            "src/main.rs",
            "~/code",
            "main.rs",
            ".env",
            "https://exmple.com/a",
            "@someone",
            "$HOEM",
            "--verbse",
            "snake_cse",
            "camelCse",
            "std::fmt",
            "/compct",
            "utf8",
            "KEY=vlue",
            "C:\\Usrs",
        ] {
            assert_eq!(left_out(&format!("teh ({word}), wrod")).len(), 1, "{word}");
        }
    }

    #[test]
    fn what_is_left_out_is_in_order() {
        let text = "a/b `c` d\n```\ne\n```\nf.rs";
        let apart = apart(text);
        assert!(apart.windows(2).all(|two| two[0].end <= two[1].start));
        assert_eq!(apart.len(), 4);
    }
}
