//! Where a transcript goes in the message that is being written, and which spaces it needs: the
//! web app's `resolveTranscriptCommit` (`voice-input/controller.ts`), compared with it case by
//! case (`tests/upstream/dictation.mjs`). Positions are bytes, as the message field counts.

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

/// The message field: its text and what is selected, `start <= end`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

const WORD_SPACELESS: &[&str] = &["ja", "zh", "cmn", "yue", "th", "lo", "km", "my"];

/// Scripts whose words stand apart.
const SCRIPTS: &str =
    r"\p{Latin}\p{Cyrillic}\p{Greek}\p{Hebrew}\p{Hangul}\p{Bengali}\p{Devanagari}\p{Arabic}";

/// What a transcript does to the draft: the bytes it takes the place of, what goes there, and what
/// is selected afterwards. A field that holds more than plain words changes only these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub replaced: Range<usize>,
    pub inserted: String,
    pub start: usize,
    pub end: usize,
}

/// The draft with `transcript` in it, or nothing when the transcript says nothing. `captured` is
/// the draft when the recording began, `current` as it is now.
#[must_use]
pub fn commit(captured: &Draft, current: &Draft, transcript: &str, locale: &str) -> Option<Draft> {
    let change = change(captured, current, transcript, locale)?;
    let mut text = current.text.clone();
    text.replace_range(change.replaced, &change.inserted);
    Some(Draft {
        text,
        start: change.start,
        end: change.end,
    })
}

/// The same as what changes in `current`.
#[must_use]
pub fn change(captured: &Draft, current: &Draft, transcript: &str, locale: &str) -> Option<Change> {
    let replacement = transcript.trim_matches(space);
    if replacement.is_empty() {
        return None;
    }
    let text = current.text.as_str();
    // An edit made while recording is never replaced.
    let unchanged = text == captured.text;
    let covers = |draft: &Draft| !text.is_empty() && draft.start == 0 && draft.end == text.len();
    // A select-all is usually left over from copying the draft, not a request to replace it.
    let keeps = unchanged && covers(captured);
    let (selection_start, selection_end) = if keeps && covers(current) {
        (text.len(), text.len())
    } else {
        (current.start, current.end)
    };
    let end = if unchanged {
        captured.end
    } else {
        let early = map_position(&captured.text, text, captured.end, false);
        early.max(map_position(&captured.text, text, captured.end, true))
    };
    let start = if unchanged && !keeps {
        captured.start
    } else {
        end
    };
    let language = locale.split(['-', '_']).next().unwrap_or_default();
    let language = language.to_lowercase();
    let mut insertion = replacement.to_owned();
    if start == end && !WORD_SPACELESS.contains(&language.as_str()) {
        let (before, after) = boundaries(text, start, replacement, &language);
        if before {
            insertion.insert(0, ' ');
        }
        if after {
            insertion.push(' ');
        }
    }
    let replaced = start..end;
    let cursor = start + insertion.len();
    // A selection is never widened across the transcript: the next paste would erase the words.
    let after = |position: usize| cursor + position.saturating_sub(end);
    let (start, end) = if selection_start >= start {
        (after(selection_start), after(selection_end))
    } else if selection_end <= start {
        (selection_start, selection_end)
    } else {
        (cursor, cursor)
    };
    Some(Change {
        replaced,
        inserted: insertion,
        start,
        end,
    })
}

/// JavaScript's idea of white space, which `trim` and `\s` use.
fn space(c: char) -> bool {
    c.is_whitespace() && c != '\u{85}' || c == '\u{feff}'
}

struct Rules {
    left_auto: Regex,
    left: Regex,
    right_auto: Regex,
    right: Regex,
    closes_french: Regex,
    closes: Regex,
    opens_french: Regex,
    opens: Regex,
    starts_auto: Regex,
    ends_auto: Regex,
    punctuation: Regex,
    mark: Regex,
}

fn rules() -> &'static Rules {
    static RULES: OnceLock<Rules> = OnceLock::new();
    #[expect(clippy::expect_used, reason = "fixed patterns, run by the tests")]
    let made = |pattern: &str| Regex::new(pattern).expect("a pattern");
    RULES.get_or_init(|| {
        let words = format!(r"[[{SCRIPTS}0-9]--[\p{{M}}\p{{Pd}}]]");
        let numbered = format!(r"[{SCRIPTS}\p{{N}}]");
        Rules {
            left_auto: made(&format!(r#"(?:{words}\p{{M}}*|[.!?,:;)\]}}'"।॥؟،؛۔])$"#)),
            left: made(r#"(?:\p{L}|\p{M}|\p{N}|[.!?,:;)\]}'"।॥؟،؛۔])$"#),
            right_auto: made(&format!(r#"^(?:[(\[{{'"]|[[{SCRIPTS}0-9]--\p{{P}}])"#)),
            right: made(r#"^[\p{L}\p{M}\p{N}(\[{'"]"#),
            closes_french: made(r"(?:[^\s\p{Ps}\p{Pi}](?:[“”»›…]|\p{Zs}[»›])|[«‹])$"),
            closes: made(r"[^\s\p{Ps}\p{Pi}](?:[“”«»‹›…]|[\u{a0}\u{202f}][»›])$"),
            opens_french: made(r"^(?:[“”«»‹›„]|[«‹]\p{Zs})[\p{L}\p{N}]"),
            opens: made(r"^(?:[“”«»‹›„]|[«‹][\u{a0}\u{202f}])[\p{L}\p{N}]"),
            starts_auto: made(&format!(r"^[{numbered}--\p{{P}}]")),
            ends_auto: made(&format!(r"[{numbered}--[\p{{M}}\p{{Pd}}]]\p{{M}}*$")),
            punctuation: made(r"^\p{P}"),
            mark: made(r"\p{M}$"),
        }
    })
}

/// Whether a space belongs before and after `replacement` at `caret`.
fn boundaries(text: &str, caret: usize, replacement: &str, language: &str) -> (bool, bool) {
    let rules = rules();
    let auto = language == "auto";
    let mut base = caret;
    while rules.mark.is_match(&text[..base]) {
        base -= text[..base].chars().next_back().map_or(0, char::len_utf8);
    }
    let from = text[..base]
        .char_indices()
        .rev()
        .nth(2)
        .map_or(0, |(at, _)| at);
    let left = &text[from..caret];
    let to = text[caret..]
        .char_indices()
        .nth(3)
        .map_or(text.len(), |(at, _)| caret + at);
    let right = &text[caret..to];
    let french = language == "fr";
    let (closes, opens) = if french {
        (&rules.closes_french, &rules.opens_french)
    } else {
        (&rules.closes, &rules.opens)
    };
    let left_edge = if auto { &rules.left_auto } else { &rules.left };
    let right_edge = if auto {
        &rules.right_auto
    } else {
        &rules.right
    };
    let before = (!auto || rules.starts_auto.is_match(replacement))
        && (left_edge.is_match(left)
            || closes.is_match(left) && !rules.punctuation.is_match(replacement))
        && (right.is_empty() || right.starts_with(space));
    let after = (!auto || rules.ends_auto.is_match(replacement))
        && (right_edge.is_match(right) || opens.is_match(right))
        && (left.is_empty() || left.ends_with(space));
    (before, after)
}

/// Where `position` in `before` lands in `text`, placed after anything inserted at it.
fn map_position(before: &str, text: &str, position: usize, suffix_first: bool) -> usize {
    let (old, new) = (before.as_bytes(), text.as_bytes());
    let shared = old.len().min(new.len());
    let from_start = |limit: usize| {
        let same = old.iter().zip(new).take(limit).take_while(|(a, b)| a == b);
        let mut length = same.count();
        while !before.is_char_boundary(length) {
            length -= 1;
        }
        length
    };
    let from_end = |limit: usize| {
        let same = old.iter().rev().zip(new.iter().rev()).take(limit);
        let mut length = same.take_while(|(a, b)| a == b).count();
        while !before.is_char_boundary(old.len() - length) {
            length -= 1;
        }
        length
    };
    let (prefix, suffix) = if suffix_first {
        let suffix = from_end(shared);
        (from_start(shared - suffix), suffix)
    } else {
        let prefix = from_start(shared);
        (prefix, from_end(shared - prefix))
    };
    let mut mapped = if position < prefix {
        position
    } else if position >= old.len() - suffix {
        position + new.len() - old.len()
    } else {
        new.len() - suffix
    };
    while !text.is_char_boundary(mapped) {
        mapped -= 1;
    }
    mapped
}
