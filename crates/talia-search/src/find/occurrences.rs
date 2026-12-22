//! Where a query occurs in a rendered segment (`shared/threadSearch.ts`).
//! Offsets and lengths are in UTF-16 units of the segment.

use std::sync::LazyLock;

use regress::{Flags, Regex};

use crate::js;

/// A decomposed match must end on a whole character: ᄒ+ᅡ (하) is also how
/// ᄒ+ᅡ+ᆫ (한) starts.
const WHOLE_CHARACTER_END: &str = r"(?![\p{M}\u1160-\u11FF\uD7B0-\uD7FF])";

fn regex(pattern: &str, flags: &str) -> Option<Regex> {
    Regex::with_flags(pattern, Flags::from(flags)).ok()
}

static VOWEL_END: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"[\u1160-\u11A7\uD7B0-\uD7CA]$", "u"));
static FINAL_END: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"[\u11A8-\u11FF\uD7CB-\uD7FF]$", "u"));
static MARK_END: LazyLock<Option<Regex>> = LazyLock::new(|| regex(r"\p{M}$", "u"));

fn fold_character(unit: u16) -> u16 {
    match unit {
        // ς, then curly quotes, so a typed straight one finds them.
        0x03C2 => 0x03C3,
        0x2018 | 0x2019 => u16::from(b'\''),
        0x201C | 0x201D => u16::from(b'"'),
        other => other,
    }
}

/// `foldThreadSearchCase`, which keeps every offset.
pub(crate) fn fold(text: &[u16]) -> Vec<u16> {
    // Lowercasing İ would add a combining dot.
    let dotless: Vec<u16> = text
        .iter()
        .map(|&unit| match unit {
            0x0130 => u16::from(b'i'),
            other => other,
        })
        .collect();
    let mut lower = js::lower(&dotless);
    for unit in &mut lower {
        *unit = fold_character(*unit);
    }
    lower
}

fn fold_text(text: &str) -> String {
    js::string(&fold(&js::units(text)))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if ".*+?^${}()|[]\\".contains(character) {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

/// `text.split(/\s+/)`, empty parts included.
fn split_spaces(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut in_space = false;
    for (at, character) in text.char_indices() {
        let space = talia_prims::js::is_js_whitespace(character);
        if space && !in_space {
            parts.push(&text[start..at]);
        }
        if !space && in_space {
            start = at;
        }
        in_space = space;
    }
    parts.push(if in_space { "" } else { &text[start..] });
    parts
}

/// The only non-ASCII code points that fold to ASCII are İ, the Kelvin sign and
/// curly quotes.
fn direct_ascii_pattern(word: &str) -> String {
    escape(word)
        .replace('i', r"[i\u0130]")
        .replace('k', r"[k\u212a]")
        .replace('\'', r"['\u2018\u2019]")
        .replace('"', r#"["\u201c\u201d]"#)
}

/// A mark continues only into marks, a final jamo into marks or finals, a
/// vowel jamo into vowels or finals too.
fn whole_character_end_for(text: &str) -> &'static str {
    let ends = |pattern: &Option<Regex>| {
        pattern
            .as_ref()
            .is_some_and(|pattern| pattern.find(text).is_some())
    };
    if ends(&VOWEL_END) {
        WHOLE_CHARACTER_END
    } else if ends(&FINAL_END) {
        r"(?![\p{M}\u11A8-\u11FF\uD7CB-\uD7FF])"
    } else if ends(&MARK_END) {
        r"(?!\p{M})"
    } else {
        ""
    }
}

/// A phrase can mix "é" and "e\u{301}": every composed character expands to its
/// spellings on its own, so the pattern grows linearly.
fn match_mixed_forms(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    for (at, character) in pattern.char_indices() {
        if character.is_ascii() {
            out.push(character);
            continue;
        }
        let parts: Vec<char> = js::nfd(&character.to_string()).chars().collect();
        if parts.len() == 1 {
            out.push(character);
            continue;
        }
        let end = match at + character.len_utf8() == pattern.len() {
            true => WHOLE_CHARACTER_END,
            false => "",
        };
        let mut spellings = vec![character.to_string()];
        // A prefix may already be composed, as in ê + acute for ế.
        for split in 1..parts.len() {
            let prefix = js::nfc(&parts[..split].iter().collect::<String>());
            let rest: String = parts[split..].iter().collect();
            spellings.push(format!("{}{end}", escape(&format!("{prefix}{rest}"))));
        }
        out.push_str(&format!("(?:{})", spellings.join("|")));
    }
    out
}

/// A compiled query (`compileThreadSearchQuery`).
pub(crate) struct Occurrences {
    folded: Vec<u16>,
    pattern: Option<Regex>,
    /// The pattern runs on the text as it is.
    unfolded: bool,
    empty: bool,
}

impl Occurrences {
    pub(crate) fn new(query: &str) -> Self {
        let folded = fold_text(query);
        let composed = fold_text(&js::nfc(query));
        let decomposed = fold_text(&js::nfd(query));
        // Decomposed first, so a composed İ matches the whole of I + dot.
        let mut forms: Vec<&str> = Vec::new();
        for form in [&decomposed, &folded, &composed] {
            if !forms.contains(&form.as_str()) {
                forms.push(form);
            }
        }
        let words = split_spaces(&folded);
        let unfolded = forms.len() == 1 && folded.is_ascii() && folded.len() >= 3;
        // A leading run starts only where whitespace starts.
        let anchor = match words.first() {
            Some(&"") => r"(?<!\s)",
            _ => "",
        };
        let pattern = if unfolded {
            let body: Vec<String> = words
                .iter()
                .map(|word| direct_ascii_pattern(word))
                .collect();
            regex(&format!("{anchor}{}", body.join(r"\s+")), "i")
        } else if words.len() > 1 || forms.len() > 1 {
            let mut alternatives: Vec<String> = forms
                .iter()
                .map(|form| {
                    let words: Vec<String> = split_spaces(form).into_iter().map(escape).collect();
                    words.join(r"\s+")
                })
                .collect();
            if forms.len() > 1 {
                let position = |wanted: &str| forms.iter().position(|form| *form == wanted);
                if let Some(at) = position(&decomposed) {
                    alternatives[at].push_str(WHOLE_CHARACTER_END);
                }
                if forms.len() > 2
                    && let Some(at) = position(&folded)
                {
                    alternatives[at].push_str(whole_character_end_for(&folded));
                }
                if let Some(at) = position(&composed) {
                    let mixed = match_mixed_forms(&alternatives[at]);
                    if mixed != alternatives[at] {
                        alternatives.push(mixed);
                    }
                }
            }
            regex(&format!("{anchor}(?:{})", alternatives.join("|")), "u")
        } else {
            None
        };
        Self {
            folded: js::units(&folded),
            pattern,
            unfolded,
            empty: query.is_empty(),
        }
    }

    /// As in composed text, a match never ends on a letter that the next mark
    /// composes with.
    fn splits_character(&self, text: &[u16], end: usize, unfolded: bool) -> bool {
        let Some(&next) = text.get(end) else {
            return false;
        };
        if next < 0x300 || (unfolded && next > 0x36F) || end == 0 {
            return false;
        }
        let pair = &text[end - 1..=end];
        let pair = match unfolded {
            true => fold(pair),
            false => pair.to_vec(),
        };
        js::len(&js::nfc(&js::string(&pair))) == 1
    }

    /// The offset and length of every match.
    pub(crate) fn find(&self, segment: &[u16]) -> Vec<(usize, usize)> {
        let mut found = Vec::new();
        if segment.is_empty() || self.empty {
            return found;
        }
        let folded;
        let text = match self.unfolded {
            true => segment,
            false => {
                folded = fold(segment);
                &folded
            }
        };
        if let Some(pattern) = &self.pattern {
            let mut from = 0;
            while from <= text.len() {
                let Some(matched) = pattern.find_from_utf16(text, from).next() else {
                    break;
                };
                let (start, end) = (matched.range.start, matched.range.end);
                if start == end {
                    from = end + 1;
                } else if self.splits_character(text, end, self.unfolded) {
                    // A valid match can overlap the rejected one.
                    from = start + js::step(text, start);
                } else {
                    found.push((start, end - start));
                    from = end;
                }
            }
            return found;
        }
        let mut cursor = 0;
        while cursor + self.folded.len() <= text.len() {
            let Some(at) = js::find(text, &self.folded, cursor) else {
                break;
            };
            let end = at + self.folded.len();
            if !self.splits_character(text, end, false) {
                found.push((at, self.folded.len()));
            }
            cursor = end.max(at + 1);
        }
        found
    }

    pub(crate) fn count(&self, segments: &[Vec<u16>]) -> usize {
        segments
            .iter()
            .map(|segment| self.find(segment).len())
            .sum()
    }
}
