//! The few words of a remark a wake shows (`snippet`, `pullRequestWatch.ts`).
//! GitHub renders HTML tags, so in a remark's prose they are presentation, not
//! what the reviewer said.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;

const SNIPPET_LENGTH: usize = 200;

/// Lowercase only: `Promise<T>` is a type argument.
const TAGS: [&str; 52] = [
    "a",
    "abbr",
    "b",
    "blockquote",
    "br",
    "caption",
    "cite",
    "code",
    "dd",
    "del",
    "details",
    "div",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "picture",
    "pre",
    "q",
    "s",
    "samp",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "ul",
];

fn is_tag(name: &str) -> bool {
    name == "var" || TAGS.contains(&name)
}

/// How many backticks start at `at`.
fn ticks(text: &[u8], at: usize) -> usize {
    text[at..].iter().take_while(|b| **b == b'`').count()
}

/// A blank line starts here, which a code span cannot cross.
fn blank_line(text: &[u8], at: usize) -> bool {
    text[at] == b'\n'
        && text[at + 1..]
            .iter()
            .find(|b| !matches!(b, b' ' | b'\t' | b'\r'))
            == Some(&b'\n')
}

/// Where the code span opened by the `length` backticks at `at` ends.
fn code_span_end(text: &[u8], at: usize, length: usize) -> Option<usize> {
    let mut place = at + length;
    while place < text.len() {
        if text[place] == b'`' {
            let run = ticks(text, place);
            if run == length && place > at + length {
                return Some(place + run);
            }
            // The blank line is looked for at every character passed over.
            place += run;
        } else if blank_line(text, place) {
            return None;
        } else {
            place += 1;
        }
    }
    None
}

struct Tag<'a> {
    closing: bool,
    name: &'a str,
    end: usize,
}

/// The tag that starts at the `<` at `at`, if one does.
fn tag(text: &str, at: usize) -> Option<Tag<'_>> {
    let bytes = text.as_bytes();
    let closing = bytes.get(at + 1) == Some(&b'/');
    let from = at + 1 + usize::from(closing);
    let length = bytes[from..]
        .iter()
        .take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        .count();
    let name = &text[from..from + length];
    let mut place = from + length;
    let next = text[place..].chars().next()?;
    if !is_tag(name) || !(js::is_js_whitespace(next) || matches!(next, '/' | '>')) {
        return None;
    }
    loop {
        match bytes.get(place)? {
            b'>' => {
                return Some(Tag {
                    closing,
                    name,
                    end: place + 1,
                });
            }
            b'<' => return None,
            quote @ (b'"' | b'\'') => {
                let close = bytes[place + 1..].iter().position(|b| b == quote)?;
                place += close + 2;
            }
            _ => place += 1,
        }
    }
}

fn without_tags(prose: &str) -> String {
    let bytes = prose.as_bytes();
    // An opener glued to an identifier is a type argument (`Vec<code>`); it and
    // its closer stay.
    let mut kept: HashMap<&str, u32> = HashMap::new();
    let mut out = String::new();
    let mut from = 0;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'`' => {
                // A code span comes first so its tags stay literal.
                let run = ticks(bytes, at);
                at = code_span_end(bytes, at, run).unwrap_or(at + run);
            }
            b'<' => {
                let Some(found) = tag(prose, at) else {
                    at += 1;
                    continue;
                };
                let held = kept.get(found.name).copied().unwrap_or(0);
                let word =
                    at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
                if found.closing && held > 0 {
                    kept.insert(found.name, held - 1);
                } else if !found.closing && word {
                    kept.insert(found.name, held + 1);
                } else {
                    out.push_str(&prose[from..at]);
                    out.push(' ');
                    from = found.end;
                }
                at = found.end;
            }
            _ => at += 1,
        }
    }
    out.push_str(&prose[from..]);
    out
}

struct Lines {
    closer: Option<Regex>,
    opener: Option<Regex>,
    indented: Option<Regex>,
}

/// Drops HTML tags from Markdown prose. Fenced and indented code blocks pass
/// through untouched.
fn without_markup(body: &str) -> String {
    static LINES: LazyLock<Lines> = LazyLock::new(|| Lines {
        closer: Regex::new(r"^ {0,3}(`{3,}|~{3,})[ \t]*\r?$").ok(),
        opener: Regex::new(r"^ {0,3}(`{3,}|~{3,})([\s\S]*)$").ok(),
        indented: Regex::new(r"^(?: {4}| {0,3}\t)\s*\S").ok(),
    });
    let mut parts: Vec<String> = Vec::new();
    let mut prose: Vec<&str> = Vec::new();
    let mut fence: Option<String> = None;
    let mut after_text = false;
    for line in body.split('\n') {
        let flush = |prose: &mut Vec<&str>, parts: &mut Vec<String>| {
            if !prose.is_empty() {
                parts.push(without_tags(&prose.join("\n")));
                prose.clear();
            }
        };
        let code = if let Some(open) = &fence {
            let closer = LINES.closer.as_ref().and_then(|r| r.captures(line));
            let closes = closer.is_some_and(|found| {
                let closer = &found[1];
                closer.as_bytes()[0] == open.as_bytes()[0] && closer.len() >= open.len()
            });
            if closes {
                fence = None;
            }
            true
        } else {
            let opener = LINES.opener.as_ref().and_then(|r| r.captures(line));
            match opener {
                Some(found) if !(found[1].starts_with('`') && found[2].contains('`')) => {
                    fence = Some(found[1].to_owned());
                    true
                }
                // Indented code needs a blank line before it; after text the
                // indent is a continuation.
                _ => !after_text && LINES.indented.as_ref().is_some_and(|r| r.is_match(line)),
            }
        };
        if code {
            flush(&mut prose, &mut parts);
            parts.push(line.to_owned());
            after_text = false;
        } else {
            prose.push(line);
            after_text = !js::trim(line).is_empty();
        }
    }
    if !prose.is_empty() {
        parts.push(without_tags(&prose.join("\n")));
    }
    parts.join("\n")
}

pub(crate) fn snippet(body: &str) -> String {
    static COMMENTS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<!--[\s\S]*?-->").ok());
    let said = match COMMENTS.as_ref() {
        Some(comments) => comments.replace_all(body, " "),
        None => body.into(),
    };
    let text = without_markup(&said)
        .split(js::is_js_whitespace)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if js::utf16_len(&text) <= SNIPPET_LENGTH {
        return text;
    }
    // Half an emoji serializes to a lone surrogate escape, which provider JSON
    // parsers reject.
    let mut length = 0;
    let cut = text.chars().take_while(|ch| {
        length += ch.len_utf16();
        length <= SNIPPET_LENGTH - 3
    });
    let mut cut: String = cut.collect();
    cut.push_str("...");
    cut
}
