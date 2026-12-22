//! A part of an answer quoted into the next message (`shared/assistantCitations.ts`). The message
//! carries it as a link that only the app and the server read.

use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};

/// The longest text that can be quoted, and the longest comment on it, in UTF-16 units.
pub const LONGEST: usize = 8_000;
/// How much of what stands around a quote goes with it, to find it again.
const AROUND: usize = 32;
/// How long a quote's chip is.
const LABEL: usize = 64;

/// Which text of an answer is meant. Positions are UTF-16 units of the answer as read, each run of
/// white space counted as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    pub text: String,
    pub start: usize,
    pub end: usize,
    pub prefix: String,
    pub suffix: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub environment: String,
    pub thread: String,
    pub message: String,
    pub selector: Selector,
}

/// What JavaScript's `\s` matches.
fn space(letter: char) -> bool {
    matches!(
        letter,
        '\t'..='\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// Every run of white space as one blank.
fn folded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for letter in text.chars() {
        if !space(letter) {
            out.push(letter);
        } else if !blank {
            out.push(' ');
        }
        blank = space(letter);
    }
    out
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The byte at which `units` UTF-16 units are over, rounded up past a letter they would split.
fn byte_up(text: &str, units: usize) -> usize {
    let mut counted = 0;
    for (at, letter) in text.char_indices() {
        if counted >= units {
            return at;
        }
        counted += letter.len_utf16();
    }
    text.len()
}

/// The same rounded down.
fn byte_down(text: &str, units: usize) -> usize {
    let mut counted = 0;
    for (at, letter) in text.char_indices() {
        counted += letter.len_utf16();
        if counted > units {
            return at;
        }
    }
    text.len()
}

/// The selector of the bytes `from..to` of `text` (`createAssistantTextSelector`). None when
/// there is nothing but white space.
#[must_use]
pub fn selector(text: &str, from: usize, to: usize) -> Option<Selector> {
    let quote = text.get(from..to)?;
    if quote.chars().all(space) {
        return None;
    }
    let all = folded(text);
    let mut start = units(&folded(&text[..from]));
    let before = text[..from].chars().next_back();
    if before.is_some_and(space) && quote.chars().next().is_some_and(space) {
        start -= 1;
    }
    let end = units(&folded(&text[..to]));
    let prefix = byte_up(&all, start.saturating_sub(AROUND));
    let suffix = byte_down(&all, end + AROUND);
    Some(Selector {
        text: quote.to_owned(),
        start,
        end,
        prefix: all[prefix..byte_down(&all, start)].to_owned(),
        suffix: all[byte_down(&all, end)..suffix].to_owned(),
    })
}

/// The texts of a Markdown answer as they are read, a block each.
fn blocks(markdown: &str) -> Vec<String> {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut blocks = Vec::new();
    let mut block = String::new();
    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Text(text) | Event::Code(text) => block.push_str(&text),
            Event::SoftBreak | Event::HardBreak => block.push('\n'),
            // Marks within a line do not end it.
            Event::Start(
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. },
            )
            | Event::End(
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link,
            ) => {}
            Event::Start(_) | Event::End(_) | Event::Rule => {
                let done = block.trim_end_matches('\n');
                if !done.is_empty() {
                    blocks.push(done.to_owned());
                }
                block.clear();
            }
            _ => {}
        }
    }
    if !block.is_empty() {
        blocks.push(block);
    }
    blocks
}

/// A selected part of one of the texts an answer is drawn in.
#[derive(Clone, Copy, Debug)]
pub struct Part<'a> {
    /// What is selected of it, and from which byte.
    pub text: &'a str,
    pub from: usize,
    /// The length of the whole text.
    pub len: usize,
}

/// The selector of what is selected of an answer: `parts` in the order they stand.
#[must_use]
pub fn selected(markdown: &str, parts: &[Part]) -> Option<Selector> {
    let blocks = blocks(markdown);
    let read = blocks.join("\n");
    let first = parts.first()?;
    // Where the first part's words begin: in the block of that length which has them there.
    let words = first.text.trim_start();
    let skipped = first.from + (first.text.len() - words.len());
    let mut at = 0;
    let mut from = None;
    for block in &blocks {
        let here = block.get(skipped..skipped + words.len());
        if block.len() == first.len && here == Some(words) {
            from = Some(at + skipped);
            break;
        }
        at += block.len() + 1;
    }
    // Drawn another way than read here: the first place with these words.
    let from = from.or_else(|| read.find(words.trim_end()))?;
    let mut to = from;
    for part in parts {
        let words = part.text.trim();
        if words.is_empty() {
            continue;
        }
        let found = read.get(to..)?.find(words)?;
        to += found + words.len();
    }
    selector(&read, from, to)
}

/// `encodeURIComponent`, and also `!'()*`.
fn path(value: &str, out: &mut String) {
    encode(value, out, b"-_.~", false);
}

fn encode(value: &str, out: &mut String, kept: &[u8], plus: bool) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || kept.contains(&byte) {
            out.push(char::from(byte));
        } else if plus && byte == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
}

impl Quote {
    /// `[Assistant quote](t3-citation://v1/…)`, which stands in the message.
    #[must_use]
    pub fn link(&self) -> String {
        let mut link = "[Assistant quote](t3-citation://v1/".to_owned();
        path(&self.environment, &mut link);
        link.push('/');
        path(&self.thread, &mut link);
        link.push('/');
        path(&self.message, &mut link);
        let selector = &self.selector;
        let query = [
            ("?text=", selector.text.clone()),
            ("&start=", selector.start.to_string()),
            ("&end=", selector.end.to_string()),
            ("&prefix=", selector.prefix.clone()),
            ("&suffix=", selector.suffix.clone()),
        ];
        for (name, value) in query {
            link.push_str(name);
            // As `URLSearchParams` writes it.
            encode(&value, &mut link, b"*-._", true);
        }
        link.push(')');
        link
    }

    /// Too long to be sent: "Shorten selection".
    #[must_use]
    pub fn too_long(&self) -> bool {
        units(&self.selector.text) > LONGEST
    }

    /// What its chip says (`assistantCitationLabel`).
    #[must_use]
    pub fn label(&self) -> String {
        chip(&self.selector.text)
    }
}

/// The words of a chip for this comment or quoted text.
fn chip(words: &str) -> String {
    let words = folded(words);
    if units(&words) <= LABEL {
        return words;
    }
    format!("{}…", &words[..byte_down(&words, LABEL)])
}

/// The message as it is sent: the quotes first, then what was written.
#[must_use]
pub fn message(quotes: &[Quote], written: &str) -> String {
    let mut message = String::new();
    for quote in quotes {
        message.push_str(&quote.link());
        message.push(' ');
    }
    message.push_str(written);
    message.truncate(message.trim_end().len());
    message
}

/// What `URLSearchParams` reads back.
fn decoded(value: &str) -> String {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        let hex = |at: usize| char::from(*rest.get(at)?).to_digit(16);
        match (byte, hex(0), hex(1)) {
            (b'%', Some(high), Some(low)) => {
                bytes.push(u8::try_from(high * 16 + low).unwrap_or_default());
                rest = &rest[2..];
            }
            (b'+', ..) => bytes.push(b' '),
            _ => bytes.push(byte),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// A message as a person reads it: each quote's link as the words of its chip, and where those
/// stand.
#[must_use]
pub fn shown(message: &str) -> (String, Vec<Range<usize>>) {
    const HEAD: &str = "[Assistant quote](t3-citation://v1/";
    let mut shown = String::with_capacity(message.len());
    let mut chips = Vec::new();
    let mut rest = message;
    while let Some(at) = rest.find(HEAD) {
        let link = &rest[at + HEAD.len()..];
        let end = link.find(|letter: char| space(letter) || letter == ')');
        let Some(end) = end.filter(|end| link[*end..].starts_with(')')) else {
            break;
        };
        let query = link[..end].split_once('?').map_or("", |(_, query)| query);
        let value = |wanted: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            let found = pairs.find(|(name, _)| *name == wanted)?;
            Some(decoded(found.1)).filter(|value| !value.trim().is_empty())
        };
        shown.push_str(&rest[..at]);
        match value("comment").or_else(|| value("text")) {
            Some(words) => {
                let from = shown.len();
                shown.push_str(&chip(&words));
                chips.push(from..shown.len());
            }
            None => shown.push_str(&rest[at..at + HEAD.len() + end + 1]),
        }
        rest = &link[end + 1..];
    }
    shown.push_str(rest);
    (shown, chips)
}

#[cfg(test)]
mod tests;
