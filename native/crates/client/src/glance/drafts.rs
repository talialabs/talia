//! What the row of an unsent draft says of what is written in it (`SidebarDraftRow` in the web
//! app's `sidebar/SidebarDraftBlock.tsx`, with `composerFileLinksToPlainText` of
//! `composerInlineTokens.ts`).

use std::sync::LazyLock;

use regex::Regex;

use crate::file_link::decode;
use crate::quotes;

/// Whether a draft holds something a person put there (`composerDraftHasUserContent`).
#[must_use]
pub fn has_content(words: &str, attachments: usize) -> bool {
    attachments > 0 || words.chars().any(|letter| !quotes::space(letter))
}

/// The one line a draft's row says: the first one written, else the name of its terminal, else how
/// much is attached.
#[must_use]
pub fn preview(words: &str, attachments: usize, terminal: Option<&str>) -> String {
    let mut named = String::with_capacity(words.len());
    let mut at = 0;
    for link in quotes::context_links(words) {
        named.push_str(&words[at..link.range.start]);
        named.push_str(&link.name());
        at = link.range.end;
    }
    named.push_str(&words[at..]);
    let plain = quotes::plain(&file_links(&named));
    let line = plain.trim_matches(quotes::space).split('\n').next();
    match (line.filter(|line| !line.is_empty()), terminal) {
        (Some(line), _) => line.to_owned(),
        (None, Some(terminal)) if attachments == 0 => terminal.to_owned(),
        _ if attachments == 1 => "1 attachment".to_owned(),
        _ => format!("{attachments} attachments"),
    }
}

/// `SCRIPT_PUNCTUATION`: the punctuation of scripts that write no spaces.
const PUNCTUATION: &str = r"[[\x{3000}-\x{303F}\x{FF00}-\x{FFEF}،؛؟۔]&&[\p{P}\p{S}]]";
/// What JavaScript's `\s` is.
const SPACE: &str =
    r"[\t-\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}]";
/// What may stand after a file's link and before a space: marks that end a sentence or a wrapping.
const TRAILING: &str = "*~)\"'«“‘‹.,!?;:…’”»›";
/// `MAX_FILE_LINK_LABEL_LENGTH`.
const MOST_LABEL: usize = 512;

/// `FILE_LINK_OPEN_REGEX`: what comes before a label, the label, and the start of the destination.
static OPEN: LazyLock<Regex> = LazyLock::new(|| {
    let prefix = format!(r#"((?:^|{SPACE}|{PUNCTUATION})[(*~"'“‘«»„‚‹›]*)"#);
    let label = r"((?:\\[^\n\r\x{2028}\x{2029}]|&#9[13];|&|[^\[\]\\&])*)";
    Regex::new(&format!(r"{prefix}\[{label}\]\(")).expect("a fixed pattern")
});
static BOUNDARY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("^(?:{SPACE}|{PUNCTUATION})")).expect("a fixed pattern"));

/// How many times the label's pattern was taken: an escaped letter or bracket counts as one.
fn pieces(mut label: &str) -> usize {
    let mut pieces = 0;
    while let Some(first) = label.chars().next() {
        let taken = if first == '\\' {
            1 + label[1..].chars().next().map_or(0, char::len_utf8)
        } else if label.starts_with("&#91;") || label.starts_with("&#93;") {
            5
        } else {
            first.len_utf8()
        };
        label = &label[taken..];
        pieces += 1;
    }
    pieces
}

fn unescaped(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut rest = label;
    while let Some(first) = rest.chars().next() {
        if first == '\\'
            && let Some(next) = rest[1..].chars().next()
        {
            out.push(next);
            rest = &rest[1 + next.len_utf8()..];
        } else if let Some(after) = rest.strip_prefix("&#91;") {
            out.push('[');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("&#93;") {
            out.push(']');
            rest = after;
        } else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    out
}

/// `decodeURIComponent`, which refuses the whole for one `%` that is none.
fn decoded(path: &str) -> String {
    let hex = |byte: Option<&u8>| byte.is_some_and(u8::is_ascii_hexdigit);
    let bytes = path.as_bytes();
    let whole = (bytes.iter().enumerate())
        .all(|(at, &byte)| byte != b'%' || hex(bytes.get(at + 1)) && hex(bytes.get(at + 2)));
    if whole { decode(path) } else { path.to_owned() }
}

/// A destination with a scheme of its own, which no path in the project has.
fn elsewhere(path: &str) -> bool {
    let Some((scheme, rest)) = path.split_once(':') else {
        return false;
    };
    let drive = scheme.len() == 1 && rest.starts_with(['/', '\\']);
    let fits = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-');
    let named =
        scheme.starts_with(|letter: char| letter.is_ascii_alphabetic()) && scheme.bytes().all(fits);
    named && !drive
}

/// `fileBasename`.
fn base_name(path: &str) -> &str {
    let slashes: &[char] = if path.starts_with('/') {
        &['/']
    } else {
        &['/', '\\']
    };
    let trimmed = path.trim_end_matches(slashes);
    if trimmed.is_empty() {
        return path;
    }
    trimmed.rsplit(slashes).next().unwrap_or(trimmed)
}

/// The words with each link to a file as its name (`composerFileLinksToPlainText`).
fn file_links(words: &str) -> String {
    if !words.contains("](") {
        return words.to_owned();
    }
    // The composer reads a link as a mention only before a space, so one may end the words.
    let text = format!("{words} ");
    let mut out = String::with_capacity(words.len());
    let (mut copied, mut from, mut failed_through) = (0, 0, 0);
    while let Some(found) = OPEN.captures_at(&text, from) {
        let (Some(all), Some(prefix), Some(label)) = (found.get(0), found.get(1), found.get(2))
        else {
            break;
        };
        let next = all.start() + text[all.start()..].chars().next().map_or(1, char::len_utf8);
        if pieces(label.as_str()) > MOST_LABEL {
            from = next;
            continue;
        }
        // The destination: no space and no `)`, then `)` and after its trailing marks a space.
        let start = all.end();
        let run = text[start..]
            .find(|letter: char| letter == ')' || quotes::space(letter))
            .map_or(text.len(), |length| start + length);
        let after = text[run..].strip_prefix(')');
        let bounded = after.is_some_and(|after| {
            BOUNDARY.is_match(after.trim_start_matches(|letter| TRAILING.contains(letter)))
        });
        if start < failed_through || run == start || !bounded {
            failed_through = failed_through.max(run);
            from = next;
            continue;
        }
        let encoded = &text[start..run];
        from = run + 1;
        let path = decoded(encoded);
        let named = path.rsplit(['/', '\\']).next().unwrap_or_default();
        if encoded.starts_with("//")
            || path.is_empty()
            || elsewhere(&path)
            || unescaped(label.as_str()) != named
        {
            continue;
        }
        out.push_str(&words[copied..prefix.end()]);
        out.push_str(base_name(&path));
        copied = from;
    }
    out.push_str(&words[copied..]);
    out
}
