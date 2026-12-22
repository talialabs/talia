//! What upstream's `messageSearchIndex.ts` computes in JavaScript for each
//! message: the text as it reads, and the pairs of CJK letters.

use std::collections::HashSet;

use icu_normalizer::ComposingNormalizerBorrowed;

use super::citations;
use super::links::DestinationScanner;

struct Token {
    text: String,
    raw: bool,
}

struct Frame {
    image: bool,
    token: usize,
    /// False once a link closed inside this one.
    active: bool,
}

/// What the `search_text` column holds for a message's text: the text with
/// quotes and links read out, or `None` when that is the text itself.
pub fn readable_search_text(text: &str) -> Option<String> {
    let base = citations::to_plain_text(text);
    if !base.contains('[') || !base.contains("](") {
        return (base != text).then(|| base.into_owned());
    }
    let (plain, decoded) = strip_links(&base);
    (decoded || base != text).then_some(plain)
}

/// A message's text as it reads, for thread search: quotes and links read out
/// (`plainSearchText`). The column holds it only when it says something else
/// than the text does.
pub fn plain_search_text(text: &str) -> String {
    let base = citations::to_plain_text(text);
    if !base.contains('[') || !base.contains("](") {
        return base.into_owned();
    }
    strip_links(&base).0
}

/// Resolves inline links and images with a delimiter stack, treating code
/// spans as opaque. Returns the text and whether a label was decoded.
fn strip_links(base: &str) -> (String, bool) {
    let bytes = base.as_bytes();
    let mut tokens: Vec<Token> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    // Indexes into `stack` of open links.
    let mut active_links: Vec<usize> = Vec::new();
    let mut scanner = DestinationScanner::new();
    let mut backticks: Option<std::collections::HashMap<usize, (Vec<usize>, usize)>> = None;
    let mut next_lf: Option<usize> = None;
    let mut next_cr: Option<usize> = None;
    let mut decoded_link = false;
    let mut slice_start = 0;

    // The first line break at or after `from`, or the end.
    let mut line_end = move |from: usize| {
        let find = |cache: &mut Option<usize>, needle: char| {
            if cache.is_none_or(|at| at < from) {
                *cache = Some(
                    base.get(from..)
                        .and_then(|rest| rest.find(needle))
                        .map_or(base.len(), |at| from + at),
                );
            }
            cache.unwrap_or(base.len())
        };
        find(&mut next_lf, '\n').min(find(&mut next_cr, '\r'))
    };

    let mut i = 0;
    let flush = |tokens: &mut Vec<Token>, from: usize, to: usize| {
        if to > from {
            tokens.push(Token {
                text: base[from..to].to_owned(),
                raw: true,
            });
        }
    };

    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\\' && i + 1 < bytes.len() && !matches!(bytes[i + 1], b'\n' | b'\r') {
            // Skip the whole character, however many bytes it has.
            i += 1 + base[i + 1..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        if matches!(byte, b'\n' | b'\r') {
            stack.clear();
            active_links.clear();
            backticks = None;
            i += 1;
            continue;
        }
        if byte == b'`' {
            let mut open_end = i + 1;
            while bytes.get(open_end) == Some(&b'`') {
                open_end += 1;
            }
            let ticks = open_end - i;
            let runs = backticks
                .get_or_insert_with(|| index_backticks(bytes, open_end, line_end(open_end)));
            let close = runs.get_mut(&ticks).and_then(|(positions, cursor)| {
                while positions.get(*cursor).is_some_and(|at| *at < open_end) {
                    *cursor += 1;
                }
                let found = positions.get(*cursor).copied();
                if found.is_some() {
                    *cursor += 1;
                }
                found
            });
            if let Some(close) = close {
                let close_end = close + ticks;
                flush(&mut tokens, slice_start, i);
                tokens.push(Token {
                    text: base[i..close_end].to_owned(),
                    raw: false,
                });
                i = close_end;
                slice_start = i;
                continue;
            }
            i = open_end;
            continue;
        }
        let image = byte == b'!' && bytes.get(i + 1) == Some(&b'[');
        if byte == b'[' || image {
            let open = if image { "![" } else { "[" };
            flush(&mut tokens, slice_start, i);
            stack.push(Frame {
                image,
                token: tokens.len(),
                active: true,
            });
            if !image {
                active_links.push(stack.len() - 1);
            }
            tokens.push(Token {
                text: open.to_owned(),
                raw: true,
            });
            i += open.len();
            slice_start = i;
            continue;
        }
        if byte == b']'
            && let Some(frame) = stack.pop()
        {
            flush(&mut tokens, slice_start, i);
            if !frame.image && frame.active {
                active_links.pop();
            }
            let destination = if frame.active && bytes.get(i + 1) == Some(&b'(') {
                scanner.scan(base, i + 1)
            } else {
                None
            };
            if let Some(destination) = destination
                && destination.end <= line_end(i + 1)
                && (bytes.get(destination.href_start) != Some(&b'<')
                    || &bytes[destination.href_start..destination.href_end] == b"<>")
            {
                let mut resolved = String::new();
                for token in tokens.drain(frame.token..).skip(1) {
                    if token.raw {
                        let decoded = decode_link_label(&token.text);
                        decoded_link |= decoded != token.text;
                        resolved.push_str(&decoded);
                    } else {
                        resolved.push_str(&token.text);
                    }
                }
                tokens.push(Token {
                    text: resolved,
                    raw: false,
                });
                if !frame.image {
                    // A link cannot hold a link: the ones around it are text.
                    for index in active_links.drain(..) {
                        stack[index].active = false;
                    }
                }
                i = destination.end;
                slice_start = i;
                continue;
            }
            tokens.push(Token {
                text: "]".to_owned(),
                raw: true,
            });
            i += 1;
            slice_start = i;
            continue;
        }
        i += 1;
    }

    flush(&mut tokens, slice_start, base.len());
    let plain = tokens.iter().map(|token| token.text.as_str()).collect();
    (plain, decoded_link)
}

/// The start of every run of backticks in the rest of a line, by its length,
/// each with the position reading has reached.
fn index_backticks(
    bytes: &[u8],
    start: usize,
    limit: usize,
) -> std::collections::HashMap<usize, (Vec<usize>, usize)> {
    let mut runs: std::collections::HashMap<usize, (Vec<usize>, usize)> = Default::default();
    let mut at = start;
    while at < limit {
        if bytes[at] != b'`' {
            at += 1;
            continue;
        }
        let mut end = at + 1;
        while end < limit && bytes[end] == b'`' {
            end += 1;
        }
        runs.entry(end - at).or_default().0.push(at);
        at = end;
    }
    runs
}

/// Removes the escapes a label is stored with.
fn decode_link_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut rest = label;
    while let Some(at) = rest.find(['\\', '&']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let bytes = rest.as_bytes();
        let (decoded, length) = match bytes {
            [b'\\', next, ..] if next.is_ascii_punctuation() => (*next as char, 2),
            _ if rest.starts_with("&#91;") => ('[', 5),
            _ if rest.starts_with("&#93;") => (']', 5),
            _ => (bytes[0] as char, 1),
        };
        out.push(decoded);
        rest = &rest[length..];
    }
    out.push_str(rest);
    out
}

fn is_cjk_letter(c: char) -> bool {
    matches!(
        c,
        '\u{3041}'..='\u{3096}'
            | '\u{309d}'..='\u{309f}'
            | '\u{30a1}'..='\u{30fa}'
            | '\u{30fc}'..='\u{30ff}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7af}'
            | '\u{f900}'..='\u{faff}'
    )
}

/// Every two adjacent CJK letters of `text`, each once and space-separated,
/// for the `cjk_bigrams` column. `None` when it has none.
pub fn cjk_search_pairs(text: &str) -> Option<String> {
    // Decomposed Hangul starts at U+1100; nothing below it is or composes to a
    // CJK letter.
    if !text.chars().any(|c| c >= '\u{1100}') {
        return None;
    }
    let normalized = ComposingNormalizerBorrowed::new_nfc().normalize(text);
    let mut seen = HashSet::new();
    let mut pairs = String::new();
    let mut previous = None;
    for c in normalized.chars() {
        if !is_cjk_letter(c) {
            previous = None;
            continue;
        }
        if let Some(previous) = previous
            && seen.insert((previous, c))
        {
            if !pairs.is_empty() {
                pairs.push(' ');
            }
            pairs.push(previous);
            pairs.push(c);
        }
        previous = Some(c);
    }
    (!pairs.is_empty()).then_some(pairs)
}
