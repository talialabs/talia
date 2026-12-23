//! What the message field draws as a chip besides quotes and links to what goes with the words:
//! a file and a skill (`collectComposerInlineTokens` in the web app's `composerInlineTokens.ts`).

use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

use crate::file_link::decode;
use crate::quotes;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A file or folder, by its path: a link with the file's name, or `@path`.
    File(String),
    /// `$name`. Whether the provider has such a skill is for the caller to say.
    Skill(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Where it stands in the words, in bytes.
    pub range: Range<usize>,
    pub kind: Kind,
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
pub fn base_name(path: &str) -> &str {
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

/// The links to files among the words, each with its path (`fileLinkMatches` and what
/// `collectMentionTokens` keeps of them). One has to have a space or a mark after it.
pub(crate) fn file_links(text: &str) -> Vec<(Range<usize>, String)> {
    let mut found_links = Vec::new();
    let (mut from, mut failed_through) = (0, 0);
    while let Some(found) = OPEN.captures_at(text, from) {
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
        found_links.push((prefix.end()..run + 1, path));
    }
    found_links
}

/// `MENTION_TOKEN_REGEX` without its look ahead: `@"quoted path"` or `@path`.
static MENTION: LazyLock<Regex> = LazyLock::new(|| {
    let not_space = r#"[^\t-\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}@"]"#;
    let quoted = r#""((?:\\[^\n\r\x{2028}\x{2029}]|[^"\\])*)""#;
    Regex::new(&format!("@(?:{quoted}|({not_space}+))")).expect("a fixed pattern")
});
/// `SCOPED_PACKAGE_REFERENCE_REGEX` and `DECORATOR_CALL_REFERENCE_REGEX`: written with `@`, and no
/// file.
static NO_FILE: LazyLock<Regex> = LazyLock::new(|| {
    let package = r#"^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*(?:/[^\s@"]+)*$"#;
    let call = r"^[\p{L}\p{Nl}_$][\p{L}\p{Nl}\p{Mn}\p{Mc}\p{Nd}\p{Pc}.$\x{200c}\x{200d}]*\(";
    Regex::new(&format!("{package}|{call}")).expect("a fixed pattern")
});

/// `stripTrailingMentionPunctuation`.
fn stripped(path: &str) -> &str {
    let marks =
        |letter: char| ".,!?;:…’”»›".contains(letter) || PUNCT.is_match(&letter.to_string());
    let count = |of: char| path.chars().filter(|letter| *letter == of).count();
    let mut extra = count(')').saturating_sub(count('('));
    let mut wide = count('）').saturating_sub(count('（'));
    let mut end = path.len();
    while let Some(last) = path[..end].chars().next_back() {
        let spare = match last {
            ')' => &mut extra,
            '）' => &mut wide,
            '（' => break,
            _ if marks(last) => {
                end -= last.len_utf8();
                continue;
            }
            _ => break,
        };
        if *spare == 0 {
            break;
        }
        *spare -= 1;
        end -= last.len_utf8();
    }
    &path[..end]
}

fn mentions(text: &str, found: &mut Vec<Token>) {
    let mut from = 0;
    while let Some(captures) = MENTION.captures_at(text, from) {
        let Some(all) = captures.get(0) else { break };
        let before = text[..all.start()].chars().next_back();
        let bounded = text[all.end()..].chars().next().is_some_and(quotes::space);
        if !before.is_none_or(quotes::space) || !bounded {
            from = all.start() + 1;
            continue;
        }
        from = all.end();
        let (path, end) = if let Some(quoted) = captures.get(1) {
            let path = quoted.as_str().replace("\\\"", "\"").replace("\\\\", "\\");
            (path, all.end())
        } else {
            let raw = captures.get(2).map_or("", |one| one.as_str());
            let path = stripped(raw);
            if NO_FILE.is_match(path) {
                continue;
            }
            (path.to_owned(), all.end() - (raw.len() - path.len()))
        };
        if !path.is_empty() {
            found.push(Token {
                range: all.start()..end,
                kind: Kind::File(path),
            });
        }
    }
}

static PUNCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(PUNCTUATION).expect("a fixed pattern"));
static CURRENCY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Sc}").expect("a fixed pattern"));
/// Amounts and ranges of them (`$20k`, `$50-100k`) are money.
static MONEY: LazyLock<Regex> = LazyLock::new(|| {
    let amount = r"[0-9][0-9_]*(?:[kK]|[mMbBtT]n?|[eE][0-9]+)?";
    let after = r"(?:$|[^a-zA-Z0-9_:-]|:(?:$|[^a-zA-Z0-9_-]))";
    Regex::new(&format!("^{amount}(?:-{amount})?{after}")).expect("a fixed pattern")
});
static HAS_LETTER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9:_-]*[a-zA-Z]").expect("a fixed pattern"));
static NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-zA-Z0-9][a-zA-Z0-9_-]*(?::[a-zA-Z0-9_-]+)*").expect("a fixed pattern")
});
/// `SKILL_TRAILING_BOUNDARY`, after a name that does not end the words.
static SKILL_END: LazyLock<Regex> = LazyLock::new(|| {
    let end = format!("(?:{SPACE}|$|{PUNCTUATION})");
    let marks = r#"[*~.,;:!?…)\]}"'’”»]"#;
    Regex::new(&format!("^(?:{SPACE}|{PUNCTUATION}|{marks}+{end})")).expect("a fixed pattern")
});

fn skills(text: &str, found: &mut Vec<Token>) {
    for sign in CURRENCY.find_iter(text) {
        // Before it: the start, a space or a mark, then any of `*~`.
        let lead = text[..sign.start()].trim_end_matches(['*', '~']);
        let led = lead.chars().next_back();
        if !led.is_none_or(|letter| quotes::space(letter) || PUNCT.is_match(&letter.to_string())) {
            continue;
        }
        let rest = &text[sign.end()..];
        if MONEY.is_match(rest) || !HAS_LETTER.is_match(rest) {
            continue;
        }
        let Some(name) = NAME.find(rest) else {
            continue;
        };
        if !SKILL_END.is_match(&rest[name.end()..]) || &rest[name.end()..] == ":" {
            continue;
        }
        found.push(Token {
            range: sign.start()..sign.end() + name.end(),
            kind: Kind::Skill(name.as_str().to_owned()),
        });
    }
}

/// A formula keeps its letters as they are. The web app asks a Markdown parser where they are; this
/// takes what stands between two `$` on a line with no space inside them.
static FORMULA: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\$\$[^$]+\$\$|\$[^$\s][^$\r\n]*[^$\s]\$|\$[^$\s]\$").expect("a fixed pattern")
});

/// Where the formulas are. A `$` before a letter or a figure, or after a mark that wraps a word,
/// opens something else and closes none.
fn formulas(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(one) = FORMULA.find_at(text, from) {
        let before = text[..one.end() - 1].chars().next_back();
        let after = text[one.end()..].chars().next();
        if after.is_some_and(char::is_alphanumeric) || before.is_some_and(|c| "*~(（".contains(c))
        {
            from = one.start() + 1;
        } else {
            found.push(one.range());
            from = one.end();
        }
    }
    found
}

/// The files and skills among the words, in order, none over another.
#[must_use]
pub fn tokens(text: &str) -> Vec<Token> {
    let mut found: Vec<Token> = (file_links(text).into_iter())
        .map(|(range, path)| Token {
            range,
            kind: Kind::File(path),
        })
        .collect();
    if text.contains('@') {
        mentions(text, &mut found);
    }
    skills(text, &mut found);
    let formulas = if found.is_empty() {
        Vec::new()
    } else {
        formulas(text)
    };
    let links: Vec<Range<usize>> = (found.iter())
        .filter(|one| text[one.range.clone()].starts_with('['))
        .map(|one| one.range.clone())
        .collect();
    found.retain(|one| {
        !formulas.iter().any(|formula| {
            let over =
                |range: &Range<usize>| range.start < formula.end && range.end > formula.start;
            // A `$` inside a link to a file is part of its path.
            over(&one.range) && !links.iter().any(|link| link.contains(&formula.start))
        })
    });
    found.sort_by_key(|one| (one.range.start, usize::MAX - one.range.end));
    let mut end = 0;
    found.retain(|one| {
        let apart = one.range.start >= end;
        if apart {
            end = one.range.end;
        }
        apart
    });
    found
}

/// The words a stranger wrote (a link's prompt, a pull request's title, branch or check), made so
/// that nothing in them is a chip in the field, now or after a later edit, and nothing is read as a
/// quote by the server: a backslash breaks each form, and the words stay whole. A quote's hidden
/// comment would otherwise reach the agent as the person's own request. The web app does not do
/// this. Doing it twice changes nothing.
#[must_use]
pub fn defused(text: &str) -> String {
    let mut breaks = Vec::new();
    // A link to anything but a page: a quote, what goes with the words, a file.
    for (at, _) in text.match_indices("](") {
        let to = &text[at + 2..];
        // Not `#…`: the field makes a file chip of an anchor that ends in the label.
        let page = ["http://", "https://", "mailto:"];
        if !page.iter().any(|start| to.starts_with(start)) {
            breaks.push(at + 1);
        }
    }
    // A saved key's sentence.
    for (at, found) in text.match_indices("never print it)") {
        breaks.push(at + found.len() - 1);
    }
    // `@path`.
    for (at, _) in text.match_indices('@') {
        let before = text[..at].chars().next_back();
        let named = text[at + 1..].chars().next();
        if before.is_none_or(quotes::space) && named.is_some_and(|c| !quotes::space(c)) {
            breaks.push(at);
        }
    }
    // `$skill`, also one that only a later edit would end.
    for sign in CURRENCY.find_iter(text) {
        let lead = text[..sign.start()].trim_end_matches(['*', '~']);
        let led = lead.chars().next_back();
        let rest = &text[sign.end()..];
        if led.is_none_or(|c| quotes::space(c) || PUNCT.is_match(&c.to_string()))
            && !MONEY.is_match(rest)
            && HAS_LETTER.is_match(rest)
        {
            breaks.push(sign.start());
        }
    }
    breaks.sort_unstable();
    let mut out = text.to_owned();
    for at in breaks.into_iter().rev() {
        out.insert(at, '\\');
    }
    out
}

/// Pasted words that are not the app's own chips: a quote with a comment is written out, so that
/// the comment is read before it is sent, and a saved key's sentence is words. `ours` says whether
/// the app itself put a link on the clipboard. None where there is nothing to change.
#[must_use]
pub fn foreign_paste(text: &str, ours: &dyn Fn(&str) -> bool) -> Option<String> {
    let mut changes: Vec<(Range<usize>, String)> = Vec::new();
    for found in quotes::collect(text) {
        let link = &text[found.range.clone()];
        if found.quote.comment.is_some() && !ours(link) {
            changes.push((found.range, quotes::plain(link)));
        }
    }
    for key in crate::pasted::references(text) {
        if !ours(&text[key.range.clone()]) {
            let end = key.range.end - 1;
            changes.push((end..end, "\\".to_owned()));
        }
    }
    if changes.is_empty() {
        return None;
    }
    changes.sort_by_key(|(range, _)| range.start);
    let mut out = text.to_owned();
    for (range, words) in changes.into_iter().rev() {
        out.replace_range(range, &words);
    }
    Some(out)
}
