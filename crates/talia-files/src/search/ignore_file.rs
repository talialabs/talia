//! `.ignore` files, which git cannot evaluate (upstream's `IgnorePatterns.ts`):
//! gitignore syntax over UTF-8 bytes. The patterns come from the repository,
//! so each runs as a set of states over the path rather than by backtracking.

#[derive(Debug)]
enum Token {
    Byte(u8),
    One,
    Class {
        negated: bool,
        ranges: Vec<(u8, u8)>,
    },
    Star,
    Any,
    /// A leading or inner `**` segment: nothing, or anything ending in `/`.
    Folders,
}

#[derive(Debug)]
struct Pattern {
    basename_only: bool,
    tokens: Vec<Token>,
    negated: bool,
    folder_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Ignored,
    Included,
}

#[derive(Debug)]
pub(crate) struct IgnoreFile(Vec<Pattern>);

impl IgnoreFile {
    pub(crate) fn parse(contents: &str) -> Self {
        Self(contents.split('\n').filter_map(parse_line).collect())
    }

    /// The last pattern that matches decides; `None` when none does.
    pub(crate) fn decide(&self, relative_path: &str, is_folder: bool) -> Option<Decision> {
        let path = relative_path.as_bytes();
        let basename = relative_path
            .rfind('/')
            .map_or(path, |slash| &path[slash + 1..]);
        self.0
            .iter()
            .rev()
            .filter(|pattern| is_folder || !pattern.folder_only)
            .find(|pattern| {
                matches(
                    &pattern.tokens,
                    if pattern.basename_only {
                        basename
                    } else {
                        path
                    },
                )
            })
            .map(|pattern| {
                if pattern.negated {
                    Decision::Included
                } else {
                    Decision::Ignored
                }
            })
    }
}

fn named_class(name: &[u8]) -> Option<&'static [u8]> {
    Some(match name {
        b"alnum" => b"09AZaz",
        b"alpha" => b"AZaz",
        b"blank" => b"\t\t  ",
        b"cntrl" => b"\x00\x1f\x7f\x7f",
        b"digit" => b"09",
        b"graph" => b"!~",
        b"lower" => b"az",
        b"print" => b" ~",
        b"punct" => b"!/:@[`{~",
        b"space" => b"\t\n\r\r  ",
        b"upper" => b"AZ",
        b"xdigit" => b"09AFaf",
        _ => return None,
    })
}

/// The class starting at `start`, and where its `]` is.
fn parse_class(chars: &[u8], start: usize) -> Option<(Token, usize)> {
    let mut index = start + 1;
    let negated = matches!(chars.get(index), Some(b'!' | b'^'));
    if negated {
        index += 1;
    }
    let mut ranges = Vec::new();
    // Each `[:` reads up to the next `]`, as in Git.
    let mut close: Option<usize> = None;
    let mut first = true;
    while index < chars.len() {
        let mut c = chars[index];
        if c == b']' && !first {
            return Some((Token::Class { negated, ranges }, index));
        }
        first = false;
        if c == b'[' && chars.get(index + 1) == Some(&b':') {
            if close.is_none_or(|close| close < index + 2) {
                close = chars
                    .get(index + 2..)
                    .and_then(|rest| rest.iter().position(|c| *c == b']'))
                    .map(|at| index + 2 + at);
            }
            let end = close?;
            if end > index + 2 && chars[end - 1] == b':' {
                let named = named_class(chars.get(index + 2..end - 1).unwrap_or_default())?;
                ranges.extend(named.as_chunks::<2>().0.iter().map(|&[a, b]| (a, b)));
                index = end + 1;
                continue;
            }
        }
        if c == b'\\' && index + 1 < chars.len() {
            index += 1;
            c = chars[index];
        }
        if chars.get(index + 1) == Some(&b'-')
            && index + 2 < chars.len()
            && chars[index + 2] != b']'
        {
            let mut last = chars[index + 2];
            index += 2;
            if last == b'\\' && index + 1 < chars.len() {
                index += 1;
                last = chars[index];
            }
            ranges.push((c, last));
        } else {
            ranges.push((c, c));
        }
        index += 1;
    }
    None
}

fn is_trailing_byte_escaped(line: &[u8]) -> bool {
    let before = &line[..line.len().saturating_sub(1)];
    before.iter().rev().take_while(|c| **c == b'\\').count() % 2 == 1
}

fn parse_line(raw: &str) -> Option<Pattern> {
    let mut line = raw.strip_suffix('\r').unwrap_or(raw).as_bytes();
    // Trailing spaces are dropped unless escaped.
    while line.ends_with(b" ") && !is_trailing_byte_escaped(line) {
        line = &line[..line.len() - 1];
    }
    if line.is_empty() || line.starts_with(b"#") {
        return None;
    }
    let negated = line.starts_with(b"!");
    if negated || line.starts_with(b"\\!") || line.starts_with(b"\\#") {
        line = &line[1..];
    }
    let folder_only = line.ends_with(b"/") && !is_trailing_byte_escaped(line);
    if folder_only {
        line = &line[..line.len() - 1];
    }
    if line.is_empty() {
        return None;
    }
    let anchored = line[..line.len() - 1].contains(&b'/');
    line = line.strip_prefix(b"/").unwrap_or(line);

    let mut tokens = Vec::new();
    if !anchored {
        tokens.push(Token::Folders);
    }
    let mut index = 0;
    while index < line.len() {
        let c = line[index];
        if c == b'*'
            && line.get(index + 1) == Some(&b'*')
            && (index == 0 || line[index - 1] == b'/')
        {
            let mut end = index + 2;
            while line.get(end) == Some(&b'*') {
                end += 1;
            }
            match line.get(end) {
                Some(b'/') => {
                    tokens.push(Token::Folders);
                    index = end + 1;
                    continue;
                }
                None => {
                    tokens.push(Token::Any);
                    index = end;
                    continue;
                }
                Some(_) => {}
            }
        }
        match c {
            b'*' => tokens.push(Token::Star),
            b'?' => tokens.push(Token::One),
            b'[' => {
                let (token, end) = parse_class(line, index)?;
                tokens.push(token);
                index = end;
            }
            b'\\' if index + 1 < line.len() => {
                index += 1;
                tokens.push(Token::Byte(line[index]));
            }
            _ => tokens.push(Token::Byte(c)),
        }
        index += 1;
    }
    // After the leading `folders`, no token of a slash-free rule can consume
    // `/`, so it can only match the last segment.
    let basename_only =
        !anchored && !line.contains(&b'/') && !tokens.iter().any(|t| matches!(t, Token::Any));
    if basename_only {
        tokens.remove(0);
    }
    Some(Pattern {
        basename_only,
        tokens,
        negated,
        folder_only,
    })
}

/// State `2 * position` is at a token; `2 * position + 1` is a `folders` token
/// inside a segment, which may only finish after the next `/`, so an inner
/// globstar never matches `xbar` as `bar`.
fn matches(tokens: &[Token], path: &[u8]) -> bool {
    // Wildcards also match nothing, so reaching one reaches the token after it.
    let reach = |states: &mut [bool], mut position: usize| {
        while position <= tokens.len() && !states[2 * position] {
            states[2 * position] = true;
            if !matches!(
                tokens.get(position),
                Some(Token::Star | Token::Any | Token::Folders)
            ) {
                break;
            }
            position += 1;
        }
    };
    let size = 2 * (tokens.len() + 1);
    let mut current = vec![false; size];
    let mut next = vec![false; size];
    reach(&mut current, 0);
    for &c in path {
        next.fill(false);
        let mut alive = false;
        for (state, _) in current.iter().enumerate().filter(|(_, on)| **on) {
            let position = state / 2;
            let Some(token) = tokens.get(position) else {
                continue;
            };
            let to = match token {
                Token::Byte(byte) => (*byte == c).then_some(position + 1),
                Token::One => (c != b'/').then_some(position + 1),
                Token::Class { negated, ranges } => {
                    let within = ranges.iter().any(|(from, to)| (*from..=*to).contains(&c));
                    (c != b'/' && within != *negated).then_some(position + 1)
                }
                Token::Star => (c != b'/').then_some(position),
                Token::Any => Some(position),
                Token::Folders if c == b'/' => Some(position),
                Token::Folders => {
                    next[2 * position + 1] = true;
                    alive = true;
                    None
                }
            };
            if let Some(to) = to {
                reach(&mut next, to);
                alive = true;
            }
        }
        if !alive {
            return false;
        }
        std::mem::swap(&mut current, &mut next);
    }
    current[2 * tokens.len()]
}

#[cfg(test)]
mod tests {
    use super::{Decision, IgnoreFile};

    fn decide(rules: &str, path: &str, folder: bool) -> Option<Decision> {
        IgnoreFile::parse(rules).decide(path, folder)
    }

    // The differential cases are in tests/it; these name the shapes.
    #[test]
    fn the_last_matching_rule_decides() {
        assert_eq!(
            decide("*.log\n!keep.log", "a/keep.log", false),
            Some(Decision::Included)
        );
        assert_eq!(
            decide("*.log\n!keep.log", "a/x.log", false),
            Some(Decision::Ignored)
        );
        assert_eq!(decide("out/", "a/out", false), None);
        assert_eq!(decide("a/**/b", "a/xb", false), None);
    }
}
