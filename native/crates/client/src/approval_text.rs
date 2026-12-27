//! What a person is asked to approve, as it is to be read: a character a screen would not draw, or
//! that turns the text beside it around, stands there by its name, and a text too long to be
//! drawn in full is its beginning and its end (`approvalTextParts` of upstream's
//! `client-runtime/state/threadRequests.ts`).

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;

use crate::pull_branch::grouped;

/// How much of a text is drawn, in UTF-16 units and runs of named characters.
#[derive(Clone, Copy, Debug)]
pub struct Limit {
    pub length: usize,
    pub named_runs: usize,
    pub tail_length: usize,
    pub tail_named_runs: usize,
}

/// The web app's.
pub const LIMIT: Limit = Limit {
    length: 100_000,
    named_runs: 2_000,
    tail_length: 4_000,
    tail_named_runs: 200,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    /// `text` names characters a screen would not draw.
    pub named: bool,
    /// The bytes of the original it stands for.
    pub source: Range<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Text {
    /// The text, or its beginning when it is cut.
    pub parts: Vec<Part>,
    /// The end of a cut text.
    pub tail: Vec<Part>,
    /// UTF-16 units that `parts` covers, that no part covers, and of the whole text.
    pub shown: usize,
    pub hidden: usize,
    pub length: usize,
}

fn pattern(words: &str) -> Regex {
    Regex::new(words).expect("a pattern")
}

// Control, format, separator and ignorable characters draw as nothing or as a blank box, and some
// reorder the text beside them. A line feed and a tab draw as themselves and are not in the set.
// A run of combining marks longer than `MARKS` is found as a whole.
static UNDRAWN: LazyLock<Regex> = LazyLock::new(|| {
    let undrawn =
        r"[\x00-\x08\x0B-\x1F\x7F-\x9F\p{Zl}\p{Zp}\p{Cf}\p{Default_Ignorable_Code_Point}]";
    let more = MARKS + 1;
    pattern(&format!(
        r"{undrawn}|[[\p{{Mn}}\p{{Me}}]--{undrawn}]{{{more},}}"
    ))
});

/// How many combining marks on one letter are drawn. More of them pile up over the lines beside it,
/// so the rest stand there by their names, which the web app does not do. No common language needs
/// more: a letter of the Hebrew Bible has up to five.
const MARKS: usize = 5;

static PICTOGRAPH: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[\p{Extended_Pictographic}&&\p{Emoji}]$"));
static SKIN_TONE_BASE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\p{Emoji_Modifier_Base}$"));

const JOINER: char = '\u{200D}';
const TEXT_SELECTOR: char = '\u{FE0E}';
const EMOJI_SELECTOR: char = '\u{FE0F}';
const KEYCAP: char = '\u{20E3}';

fn skin_tone(one: char) -> bool {
    matches!(one, '\u{1F3FB}'..='\u{1F3FF}')
}

/// An emoji that is not a skin tone, which only colours the emoji before it.
fn picture(one: Option<char>) -> bool {
    one.is_some_and(|one| !skin_tone(one) && PICTOGRAPH.is_match(one.encode_utf8(&mut [0; 4])))
}

/// Whether the undrawn character at `at` is part of an emoji: a joiner directly between two
/// emoji, or a presentation selector directly after an emoji or in a keycap.
fn inside_emoji(text: &str, at: usize, one: char) -> bool {
    if !matches!(one, JOINER | EMOJI_SELECTOR | TEXT_SELECTOR) {
        return false;
    }
    let mut behind = text[..at].chars().rev();
    let before = behind.next();
    let after = text[at + one.len_utf8()..].chars().next();
    if one != JOINER {
        let keycap = before.is_some_and(|one| one.is_ascii_digit() || matches!(one, '#' | '*'));
        return picture(before) || (one == EMOJI_SELECTOR && keycap && after == Some(KEYCAP));
    }
    if !picture(after) {
        return false;
    }
    if picture(before) {
        return true;
    }
    // The emoji before the joiner may end in its emoji selector or its skin tone.
    let base = behind.next();
    if before == Some(EMOJI_SELECTOR) {
        return picture(base);
    }
    before.is_some_and(skin_tone)
        && base.is_some_and(|base| SKIN_TONE_BASE.is_match(base.encode_utf8(&mut [0; 4])))
}

fn name(one: char) -> String {
    match one {
        '\r' => r"\r".to_owned(),
        '\u{8}' => r"\b".to_owned(),
        '\u{1B}' => r"\e".to_owned(),
        one => format!("U+{:04X}", u32::from(one)),
    }
}

/// The bytes `text[from..to]` in parts, up to `runs` runs of named characters, and where the
/// parts end.
fn scan(text: &str, from: usize, to: usize, runs: usize) -> (Vec<Part>, usize) {
    let shown = &text[from..to];
    let plain = |start: usize, end: usize| Part {
        text: shown[start..end].to_owned(),
        named: false,
        source: from + start..from + end,
    };
    let mut parts = Vec::new();
    let mut stop = shown.len();
    let mut end = 0;
    let mut run: Option<Part> = None;
    let mut taken = 0;
    for found in UNDRAWN.find_iter(shown) {
        let mut names = found.as_str().chars();
        if names.clone().nth(1).is_some() {
            // The first marks stay with their letter.
            names.nth(MARKS - 1);
        } else if { names.clone().next() }
            .is_some_and(|one| inside_emoji(shown, found.start(), one))
        {
            continue;
        }
        let at = found.end() - names.as_str().len();
        if at > end || run.is_none() {
            if taken == runs {
                stop = at;
                break;
            }
            parts.extend(run.take());
            if at > end {
                parts.push(plain(end, at));
            }
            run = Some(Part {
                text: String::new(),
                named: true,
                source: from + at..from + at,
            });
            taken += 1;
        }
        end = found.end();
        if let Some(run) = &mut run {
            run.text.extend(names.map(name));
            run.source.end = from + end;
        }
    }
    parts.extend(run);
    if end < stop {
        parts.push(plain(end, stop));
    }
    (parts, from + stop)
}

fn units(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// The byte at UTF-16 unit `at`, and whether that unit is the second half of a character, in
/// which case the byte is where the character begins.
fn byte_of(text: &str, at: usize) -> (usize, bool) {
    let mut unit = 0;
    for (byte, one) in text.char_indices() {
        if unit >= at {
            return (byte, false);
        }
        unit += one.len_utf16();
        if unit > at {
            return (byte, true);
        }
    }
    (text.len(), false)
}

/// `text` as it is drawn on a card.
#[must_use]
pub fn parts(text: &str) -> Text {
    parts_within(text, LIMIT)
}

/// A text and what is drawn of it.
pub struct Kept {
    pub words: String,
    pub text: Text,
}

/// How many texts are kept: a card has its command, its reason and a few diffs.
const KEPT: usize = 8;

thread_local! {
    static LAST: RefCell<Vec<Rc<Kept>>> = const { RefCell::new(Vec::new()) };
}

/// [`parts`], kept for the next draw: a draw must not read megabytes anew.
#[must_use]
pub fn kept(words: &str) -> Rc<Kept> {
    LAST.with_borrow_mut(|last| {
        let one = match last.iter().position(|one| one.words == words) {
            Some(at) => last.remove(at),
            None => Rc::new(Kept {
                words: words.to_owned(),
                text: parts(words),
            }),
        };
        last.insert(0, Rc::clone(&one));
        last.truncate(KEPT);
        one
    })
}

/// Text that passes `limit` is cut in the middle: `parts` is its beginning and `tail` its end, so
/// what the text ends with is always shown.
#[must_use]
pub fn parts_within(text: &str, limit: Limit) -> Text {
    let length = units(text);
    let tail_length = limit.tail_length.min(limit.length);
    let head_end = if length > limit.length {
        byte_of(text, limit.length - tail_length).0
    } else {
        text.len()
    };
    let (mut head, stop) = scan(text, 0, head_end, limit.named_runs);
    let whole = |parts| Text {
        parts,
        tail: Vec::new(),
        shown: length,
        hidden: 0,
        length,
    };
    if stop == text.len() {
        return whole(head);
    }

    let (mut from, split) = byte_of(text, length.saturating_sub(tail_length));
    if split {
        from += text[from..].chars().next().map_or(0, char::len_utf8);
    }
    let from = from.max(stop);
    let (mut tail, end) = scan(text, from, text.len(), usize::MAX);
    // Past its runs the end keeps the last of them: it starts after the run before those.
    let mut runs = 0;
    let mut first = 0;
    for (index, part) in tail.iter().enumerate().rev() {
        if !part.named {
            continue;
        }
        if runs == limit.tail_named_runs {
            first = index + 1;
            break;
        }
        runs += 1;
    }
    tail.drain(..first);
    let from = tail.first().map_or(end, |part| part.source.start);
    // The end begins where the beginning stopped: nothing is hidden, so the text is not cut.
    if from == stop {
        head.append(&mut tail);
        return whole(head);
    }
    Text {
        parts: head,
        tail,
        shown: units(&text[..stop]),
        hidden: units(&text[stop..from]),
        length,
    }
}

/// All of `text` in parts, for what is scrolled to its end rather than cut.
#[must_use]
pub fn whole(text: &str) -> Vec<Part> {
    scan(text, 0, text.len(), usize::MAX).0
}

/// All of `text`, each character a screen would not draw by its name.
#[must_use]
pub fn named(text: &str) -> String {
    whole(text).into_iter().map(|part| part.text).collect()
}

/// `text` named, on one line, of its first `most` characters: for a title or a line of a list.
#[must_use]
pub fn line(text: &str, most: usize) -> String {
    let words = text
        .split([' ', '\t', '\n'])
        .filter(|word| !word.is_empty());
    let mut chars = words.enumerate().flat_map(|(index, word)| {
        let space = (index > 0).then_some(' ');
        space.into_iter().chain(word.chars())
    });
    let taken: String = chars.by_ref().take(most).collect();
    let more = if chars.next().is_some() { "…" } else { "" };
    named(&taken) + more
}

/// A command as it is shown in a row: a control character by its picture, ESC as ␛
/// (`withVisibleControlCharacters` of upstream's `work-log/commandLabel.ts`).
#[must_use]
pub fn control_pictures(text: &str) -> String {
    let picture = |one: char| match one {
        '\u{7f}' => '␡',
        '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' => {
            char::from_u32(0x2400 + u32::from(one)).unwrap_or(one)
        }
        one => one,
    };
    text.chars().map(picture).collect()
}

/// What stands between the beginning and the end of a cut text.
#[must_use]
pub fn hidden_words(hidden: usize) -> String {
    let characters = if hidden == 1 {
        "character in the middle is"
    } else {
        "characters in the middle are"
    };
    let count = grouped(hidden as u64);
    format!("… {count} {characters} not shown. The text ends with:")
}

/// The bytes of the original that a selection of `drawn` bytes of `parts`, drawn one after the
/// other, stands for. A name that is selected in part counts for its whole character.
#[must_use]
pub fn source<'a>(text: &'a str, parts: &[Part], drawn: Range<usize>) -> &'a str {
    let mut at = 0;
    let mut found: Option<Range<usize>> = None;
    let mut take = |one: Range<usize>| match &mut found {
        Some(found) => found.end = one.end,
        None => found = Some(one),
    };
    for part in parts {
        let here = at..at + part.text.len();
        at = here.end;
        let low = drawn.start.max(here.start);
        let high = drawn.end.min(here.end);
        if low >= high {
            continue;
        }
        let (low, high) = (low - here.start, high - here.start);
        if !part.named {
            take(part.source.start + low..part.source.start + high);
            continue;
        }
        let mut named = 0;
        for (byte, one) in text[part.source.clone()].char_indices() {
            let next = named + name(one).len();
            if named < high && next > low {
                let start = part.source.start + byte;
                take(start..start + one.len_utf8());
            }
            named = next;
        }
    }
    found.and_then(|found| text.get(found)).unwrap_or_default()
}
