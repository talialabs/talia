//! `assistantCitationsToPlainText`: a quote of an earlier answer is stored as
//! a Markdown link with the words percent-encoded in its address.

use std::borrow::Cow;

use super::{is_js_space, js_trim, utf16_len};

const OPENING: &str = "[Assistant quote](";
const PREFIX: &str = "t3-citation://v1/";
const MAX_TEXT: usize = 8_000;
const MAX_COMMENT: usize = 8_000;
const MAX_ID: usize = 4_096;
const CONTEXT: usize = 32;
const MAX_HREF: usize = 9 * (MAX_TEXT + MAX_COMMENT + 3 * MAX_ID + 2 * CONTEXT) + 1_000;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

struct Citation {
    text: String,
    comment: Option<String>,
}

/// Replaces every valid citation link with the quoted words.
pub(super) fn to_plain_text(prompt: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let mut copied = 0;
    let mut from = 0;
    while let Some(found) = prompt[from..].find(OPENING) {
        let start = from + found;
        from = start + 1;
        let href_start = start + OPENING.len();
        let Some(href_end) = match_href(prompt, href_start) else {
            continue;
        };
        let end = href_end + 1;
        from = end;
        let Some(citation) = parse_href(&prompt[href_start..href_end]) else {
            continue;
        };
        out.push_str(&prompt[copied..start]);
        out.push_str(&citation.text);
        if let Some(comment) = citation.comment {
            out.push_str("\nComment: ");
            out.push_str(&comment);
        }
        copied = end;
    }
    if copied == 0 {
        return Cow::Borrowed(prompt);
    }
    out.push_str(&prompt[copied..]);
    Cow::Owned(out)
}

/// Where the address of a citation link ends: the `)` after a run of the
/// prefix and at most `MAX_HREF` units without spaces or parentheses.
fn match_href(text: &str, start: usize) -> Option<usize> {
    let rest = text[start..].strip_prefix(PREFIX)?;
    let mut units = 0;
    for (index, c) in rest.char_indices() {
        if c == ')' {
            return (units >= 1).then_some(start + PREFIX.len() + index);
        }
        units += c.len_utf16();
        if is_js_space(c) || units > MAX_HREF - PREFIX.len() {
            return None;
        }
    }
    None
}

fn parse_href(href: &str) -> Option<Citation> {
    if utf16_len(href) > MAX_HREF {
        return None;
    }
    let url = url::Url::parse(href).ok()?;
    let parts: Vec<&str> = href[PREFIX.len()..].split('?').next()?.split('/').collect();
    if parts.len() != 3 || url.fragment().is_some_and(|fragment| !fragment.is_empty()) {
        return None;
    }

    let mut text = None;
    let mut start = None;
    let mut end = None;
    let mut prefix = None;
    let mut suffix = None;
    let mut comment = None;
    for (key, value) in url.query_pairs() {
        let slot = match key.as_ref() {
            "text" => &mut text,
            "start" => &mut start,
            "end" => &mut end,
            "prefix" => &mut prefix,
            "suffix" => &mut suffix,
            "comment" => &mut comment,
            _ => return None,
        };
        // A repeated key makes the size wrong, whichever key it is.
        if slot.replace(value.into_owned()).is_some() {
            return None;
        }
    }
    let (text, prefix, suffix) = (text?, prefix?, suffix?);
    let offset = |value: String| {
        let digits = (1..=16).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit());
        digits
            .then(|| value.parse::<u64>().ok())
            .flatten()
            .filter(|number| *number <= MAX_SAFE_INTEGER)
    };
    let (start, end) = (offset(start?)?, offset(end?)?);
    for id in parts {
        let id = decode_uri_component(id)?;
        let id = js_trim(&id);
        if id.is_empty() || utf16_len(id) > MAX_ID {
            return None;
        }
    }
    let valid = utf16_len(&text) <= MAX_TEXT
        && !js_trim(&text).is_empty()
        && comment
            .as_deref()
            .is_none_or(|comment| utf16_len(comment) <= MAX_COMMENT)
        && end > start
        && utf16_len(&prefix) <= CONTEXT
        && utf16_len(&suffix) <= CONTEXT;
    valid.then_some(Citation { text, comment })
}

/// `decodeURIComponent`, which refuses a bad escape or bytes that are not
/// UTF-8.
fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    // The escaped bytes of one run, which must be UTF-8 on their own.
    let mut escaped = Vec::new();
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = text.get(at + 1..at + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            escaped.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
            continue;
        }
        std::str::from_utf8(&escaped).ok()?;
        out.append(&mut escaped);
        out.push(bytes[at]);
        at += 1;
    }
    std::str::from_utf8(&escaped).ok()?;
    out.append(&mut escaped);
    String::from_utf8(out).ok()
}
