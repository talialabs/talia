//! The icons a page or a route file declares: `<link rel="icon">` and objects
//! with `rel: "icon"` (`project/ProjectFaviconResolver.ts`).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use talia_prims::js::{is_js_whitespace, to_lower_case};

/// `\s` as JavaScript reads it, inside a class.
const SPACE: &str = "\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"([^\t\n\f\r "'<>/=]+)(?:[\t\n\f\r ]*=[\t\n\f\r ]*(?:"([^"]*)"|'([^']*)'|([^\t\n\f\r >]+)))?"#,
    )
});

/// `rel`, a list of words one of which is `icon`, in an object.
static ICON_REL: LazyLock<Regex> = LazyLock::new(|| {
    let value =
        r#"(?:"(?:[^"]*[\t\n\f\r ])?icon[\t\n\f\r "]|'(?:[^']*[\t\n\f\r ])?icon[\t\n\f\r '])"#;
    pattern(&format!(
        r#"(?i)(?:^|[{SPACE},{{]|\*/)(?:"rel"|'rel'|rel)[{SPACE}]*:[{SPACE}]*{value}"#
    ))
});

static ICON_HREF: LazyLock<Regex> = LazyLock::new(|| {
    pattern(&format!(
        r#"(?i)(?:^|[{SPACE},{{]|\*/)(?:"href"|'href'|href)[{SPACE}]*:[{SPACE}]*(?:"((?:\\[^?#]|[^"\\?#])+)|'((?:\\[^?#]|[^'\\?#])+))"#
    ))
});

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"&(?:([a-zA-Z][a-zA-Z0-9]*)([;=]?)|#(?:([0-9]+)|[xX]([a-fA-F0-9]+));?)")
});

/// HTML's named references: the value, and whether it works without a `;`.
static ENTITIES: LazyLock<HashMap<&str, (String, bool)>> = LazyLock::new(|| {
    include_str!("entities.tsv")
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let name = fields.next()?;
            let value = fields
                .next()?
                .split(' ')
                .filter_map(|point| u32::from_str_radix(point, 16).ok())
                .filter_map(char::from_u32)
                .collect();
            Some((name, (value, fields.next().is_some())))
        })
        .collect()
});

/// What HTML reads the C1 controls of a numeric reference as.
const C1: [(u32, char); 27] = [
    (0x80, '\u{20ac}'),
    (0x82, '\u{201a}'),
    (0x83, '\u{0192}'),
    (0x84, '\u{201e}'),
    (0x85, '\u{2026}'),
    (0x86, '\u{2020}'),
    (0x87, '\u{2021}'),
    (0x88, '\u{02c6}'),
    (0x89, '\u{2030}'),
    (0x8a, '\u{0160}'),
    (0x8b, '\u{2039}'),
    (0x8c, '\u{0152}'),
    (0x8e, '\u{017d}'),
    (0x91, '\u{2018}'),
    (0x92, '\u{2019}'),
    (0x93, '\u{201c}'),
    (0x94, '\u{201d}'),
    (0x95, '\u{2022}'),
    (0x96, '\u{2013}'),
    (0x97, '\u{2014}'),
    (0x98, '\u{02dc}'),
    (0x99, '\u{2122}'),
    (0x9a, '\u{0161}'),
    (0x9b, '\u{203a}'),
    (0x9c, '\u{0153}'),
    (0x9e, '\u{017e}'),
    (0x9f, '\u{0178}'),
];

/// An attribute's value with its references read. JSX, unlike HTML, wants the
/// `;` after every name.
pub(crate) fn decode_attribute(value: &str, html: bool) -> String {
    REFERENCE
        .replace_all(value, |found: &Captures<'_>| {
            if let Some(name) = found.get(1) {
                let terminator = found.get(2).map_or("", |t| t.as_str());
                let decoded = ENTITIES.get(name.as_str()).filter(|(_, legacy)| {
                    terminator == ";" || (terminator.is_empty() && html && *legacy)
                });
                return decoded.map_or_else(|| found[0].to_owned(), |(value, _)| value.clone());
            }
            let point = match (found.get(3), found.get(4)) {
                (Some(decimal), _) => decimal.as_str().parse(),
                (_, hex) => u32::from_str_radix(hex.map_or("", |h| h.as_str()), 16),
            };
            let point: u32 = point.unwrap_or(u32::MAX);
            C1.iter()
                .find(|(code, _)| *code == point)
                .map(|(_, ch)| *ch)
                .or_else(|| char::from_u32(point).filter(|_| point != 0))
                .unwrap_or('\u{fffd}')
                .to_string()
        })
        .into_owned()
}

/// Past the quote that closes the one at `start`.
fn quoted_end(source: &[char], start: usize, javascript: bool) -> usize {
    let quote = source[start];
    let mut at = start + 1;
    while at < source.len() {
        let ch = source[at];
        if ch == quote {
            return at + 1;
        }
        if javascript {
            if ch == '\\' {
                at += 1;
            } else if ch == '\n' {
                return at;
            }
        }
        at += 1;
    }
    source.len()
}

/// Past the `/` that closes the regex at `start`, if its line has one.
fn regex_end(source: &[char], start: usize) -> Option<usize> {
    let mut in_class = false;
    let mut at = start + 1;
    while at < source.len() {
        match source[at] {
            '\n' => return None,
            '\\' => at += 1,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => return Some(at + 1),
            _ => {}
        }
        at += 1;
    }
    None
}

fn is_word(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' || ch >= '\u{80}'
}

/// Whether a JSX fragment or element opens at `at`. `<T,>`, `<T = X>` and
/// `<T extends X>` open a generic arrow instead.
fn opens_jsx(source: &[char], at: usize) -> bool {
    match source.get(at + 1) {
        Some('>') => true,
        Some(&ch) if ch.is_ascii_alphabetic() || ch == '_' || ch == '$' => {
            let mut end = at + 2;
            while source.get(end).is_some_and(|&c| {
                c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.' | ':' | '-')
            }) {
                end += 1;
            }
            while source.get(end).copied().is_some_and(is_js_whitespace) {
                end += 1;
            }
            let extends = source[end..].iter().take(7).copied().eq("extends".chars())
                && source.get(end + 7).copied().is_some_and(is_js_whitespace);
            !matches!(source.get(end), Some(',' | '=')) && !extends
        }
        _ => false,
    }
}

enum Frame {
    Code { closes_on_brace: bool, depth: usize },
    Template,
    Tag { closing: bool },
    Children,
}

/// After these words a `/` or `<` starts an operand.
const EXPRESSION_KEYWORDS: [&str; 15] = [
    "await",
    "case",
    "default",
    "delete",
    "do",
    "else",
    "in",
    "instanceof",
    "new",
    "of",
    "return",
    "throw",
    "typeof",
    "void",
    "yield",
];
const STATEMENT_HEADS: [&str; 4] = ["for", "if", "while", "with"];

/// JS and JSX with comments replaced by a space, so a commented-out icon is not
/// read as declared. `//` and `/*` are text inside strings, templates, regexes
/// and JSX text, so those are tracked.
fn mask_comments(text: &str) -> String {
    let source: Vec<char> = text.chars().collect();
    let mut kept = String::new();
    let mut kept_until = 0;
    let mut at = 0;
    let mut expression_next = true;
    let mut last_word: Option<String> = None;
    // One per open `(`: whether it is a statement's head, after which a
    // statement, and so a regex, can start.
    let mut heads: Vec<bool> = Vec::new();
    // A `/` that opened no regex on its line spares later ones the rescan.
    let mut no_regex_before = 0;
    let mut stack = vec![Frame::Code {
        closes_on_brace: false,
        depth: 0,
    }];
    let expression = || Frame::Code {
        closes_on_brace: true,
        depth: 0,
    };
    let find = |from: usize, wanted: &[char]| {
        source
            .get(from..)
            .and_then(|rest| rest.windows(wanted.len()).position(|w| w == wanted))
            .map(|found| from + found)
    };
    macro_rules! skip_comment {
        () => {
            match (source[at], source.get(at + 1)) {
                ('/', Some(&next @ ('/' | '*'))) => {
                    let end = if next == '/' {
                        find(at, &['\n'])
                    } else {
                        find(at + 2, &['*', '/']).map(|close| close + 2)
                    };
                    kept.extend(&source[kept_until..at]);
                    kept.push(' ');
                    at = end.unwrap_or(source.len());
                    kept_until = at;
                    true
                }
                _ => false,
            }
        };
    }
    while at < source.len() {
        let ch = source[at];
        let next = source.get(at + 1).copied();
        match stack.last_mut() {
            None => break,
            Some(Frame::Template) => {
                if ch == '`' {
                    stack.pop();
                    expression_next = false;
                } else if ch == '$' && next == Some('{') {
                    stack.push(expression());
                    expression_next = true;
                    at += 1;
                } else if ch == '\\' {
                    at += 1;
                }
                at += 1;
            }
            Some(Frame::Children) => {
                if ch == '{' {
                    stack.push(expression());
                    expression_next = true;
                } else if ch == '<' {
                    let closing = next == Some('/');
                    stack.push(Frame::Tag { closing });
                    if closing {
                        at += 1;
                    }
                }
                at += 1;
            }
            Some(&mut Frame::Tag { closing }) => {
                if skip_comment!() {
                    continue;
                }
                if ch == '"' || ch == '\'' {
                    at = quoted_end(&source, at, false);
                    continue;
                }
                let self_closing = ch == '/' && next == Some('>');
                if ch == '{' {
                    stack.push(expression());
                    expression_next = true;
                } else if self_closing || (ch == '>' && closing) {
                    stack.pop();
                    if !self_closing && matches!(stack.last(), Some(Frame::Children)) {
                        stack.pop();
                    }
                    expression_next = false;
                    if self_closing {
                        at += 1;
                    }
                } else if ch == '>' {
                    stack.pop();
                    stack.push(Frame::Children);
                }
                at += 1;
            }
            Some(Frame::Code {
                closes_on_brace,
                depth,
            }) => {
                if skip_comment!() {
                    continue;
                }
                if ch == '"' || ch == '\'' {
                    at = quoted_end(&source, at, true);
                    expression_next = false;
                    continue;
                }
                if is_word(ch) {
                    let length = source[at..].iter().take_while(|&&c| is_word(c)).count();
                    let member = at > 0 && source[at - 1] == '.';
                    last_word = (!member).then(|| source[at..at + length].iter().collect());
                    expression_next = last_word
                        .as_deref()
                        .is_some_and(|word| EXPRESSION_KEYWORDS.contains(&word));
                    at += length;
                    continue;
                }
                if ch == '/' && expression_next && at >= no_regex_before {
                    if let Some(end) = regex_end(&source, at) {
                        at = end;
                        expression_next = false;
                        continue;
                    }
                    no_regex_before = find(at, &['\n']).unwrap_or(source.len());
                }
                if ch == '`' {
                    stack.push(Frame::Template);
                } else if ch == '<' && expression_next && opens_jsx(&source, at) {
                    stack.push(Frame::Tag { closing: false });
                } else if ch == '}' && *closes_on_brace && *depth == 0 {
                    stack.pop();
                    expression_next = false;
                } else if !is_js_whitespace(ch) {
                    if ch == '{' {
                        *depth += 1;
                    } else if ch == '}' && *depth > 0 {
                        *depth -= 1;
                    } else if ch == '(' {
                        heads.push(
                            last_word
                                .as_deref()
                                .is_some_and(|word| STATEMENT_HEADS.contains(&word)),
                        );
                    }
                    expression_next = if ch == ')' {
                        heads.pop().unwrap_or(false)
                    } else {
                        ch != ']'
                    };
                    last_word = None;
                }
                at += 1;
            }
        }
    }
    kept.extend(source.get(kept_until..).unwrap_or_default());
    kept
}

/// Where a `<link …>` starting at `start` ends, past its `>`. A quoted value
/// right after `=` may hold what would end the tag.
fn link_end(source: &[u8], start: usize) -> Option<usize> {
    let mut at = start + "<link".len();
    loop {
        match source.get(at)? {
            b'>' => return Some(at + 1),
            b'<' => return None,
            b'=' => {
                at += 1;
                let space = source[at..]
                    .iter()
                    .take_while(|b| matches!(b, b'\t' | b'\n' | 0xc | b'\r' | b' '))
                    .count();
                if let Some(&quote @ (b'"' | b'\'')) = source.get(at + space)
                    && let Some(length) = source[at + space + 1..].iter().position(|b| *b == quote)
                {
                    at += space + length + 2;
                }
            }
            _ => at += 1,
        }
    }
}

/// The `<link>` tags outside comments, which hide them as in a browser.
fn link_tags(source: &str) -> Vec<&str> {
    let bytes = source.as_bytes();
    let mut tags = Vec::new();
    let mut at = 0;
    while let Some(found) = source[at..].find('<') {
        let start = at + found;
        let rest = &source[start..];
        at = start + 1;
        if let Some(comment) = rest.strip_prefix("<!--") {
            let length = if comment.starts_with('>') {
                1
            } else if comment.starts_with("->") {
                2
            } else {
                let closed = |end: &str| comment.find(end).map(|at| (at, at + end.len()));
                [closed("-->"), closed("--!>")]
                    .into_iter()
                    .flatten()
                    .min()
                    .map_or(comment.len(), |(_, end)| end)
            };
            at = start + "<!--".len() + length;
        } else if bytes
            .get(start + 1..start + 5)
            .is_some_and(|name| name.eq_ignore_ascii_case(b"link"))
            && !bytes
                .get(start + 5)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
            && let Some(end) = link_end(bytes, start)
        {
            tags.push(&source[start..end]);
            at = end;
        }
    }
    tags
}

/// The paths of the icons `text` declares, best first as they stand in it.
pub(super) fn icon_hrefs(text: &str, html: bool) -> Vec<String> {
    let source = if html {
        text.to_owned()
    } else {
        mask_comments(text)
    };
    let mut hrefs = Vec::new();
    for tag in link_tags(&source) {
        // The first of each name counts.
        let mut attributes: HashMap<String, (&str, bool)> = HashMap::new();
        for found in ATTRIBUTE.captures_iter(&tag["<link".len()..]) {
            let quoted = found.get(2).or_else(|| found.get(3));
            let value = quoted.or_else(|| found.get(4));
            attributes
                .entry(to_lower_case(&found[1]))
                .or_insert((value.map_or("", |v| v.as_str()), quoted.is_some()));
        }
        let Some(&(rel, _)) = attributes.get("rel") else {
            continue;
        };
        let rel = if html {
            decode_attribute(rel, true)
        } else {
            rel.to_owned()
        };
        if !to_lower_case(&rel)
            .split(['\t', '\n', '\u{c}', '\r', ' '])
            .any(|word| word == "icon")
        {
            continue;
        }
        // An unquoted `{…}` is a JSX expression, not a path.
        let Some(&(href, _)) = attributes
            .get("href")
            .filter(|(href, quoted)| *quoted || !href.starts_with('{'))
        else {
            continue;
        };
        let decoded = decode_attribute(href, html);
        let path = decoded.split(['?', '#']).next().unwrap_or_default();
        if !path.is_empty() {
            hrefs.push(path.to_owned());
        }
    }
    for run in source.split('}') {
        if !ICON_REL.is_match(run) {
            continue;
        }
        let Some(found) = ICON_HREF.captures(run) else {
            continue;
        };
        let (href, quote) = match (found.get(1), found.get(2)) {
            (Some(double), _) => (double.as_str(), '"'),
            (_, single) => (single.map_or("", |s| s.as_str()), '\''),
        };
        // Only an escaped quote loses its backslash.
        let mut unescaped = String::new();
        let mut chars = href.chars();
        while let Some(ch) = chars.next() {
            if ch != '\\' {
                unescaped.push(ch);
                continue;
            }
            match chars.next() {
                Some(next) if next == quote => unescaped.push(next),
                Some(next) => unescaped.extend(['\\', next]),
                None => unescaped.push('\\'),
            }
        }
        hrefs.push(unescaped);
    }
    hrefs
}

#[cfg(test)]
mod tests {
    use super::icon_hrefs;

    /// `hrefs.json` holds what upstream's parser reads
    /// (`tests/upstream/gen-icon-hrefs.mjs`).
    #[test]
    fn reads_the_icons_upstream_reads() {
        let cases: Vec<(String, bool, Vec<String>)> =
            serde_json::from_str(include_str!("hrefs.json")).expect("recorded answers");
        assert!(cases.len() > 1000);
        let wrong: Vec<String> = cases
            .iter()
            .filter_map(|(text, html, theirs)| {
                let ours = icon_hrefs(text, *html);
                (ours != *theirs)
                    .then(|| format!("{text:?} html={html}: upstream {theirs:?}, talia {ours:?}"))
            })
            .collect();
        assert!(
            wrong.is_empty(),
            "{} differ:\n{}",
            wrong.len(),
            wrong[..wrong.len().min(12)].join("\n")
        );
    }
}
