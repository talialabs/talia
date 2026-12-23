//! What a shell command did to pull requests, read off its text and output
//! (`changeRequestsCreatedBy` and `isPushCommand`, `PullRequestSyncReactor.ts`).

use std::sync::LazyLock;

use regex::Regex;
use talia_fold::{ChangeRequestForge, PullRequestKey, change_request_forge, change_request_key};

/// `\s` as JavaScript has it, without its brackets.
const SPACE: &str =
    r"\t-\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// Where a shell starts a command, past `NAME=value` and wrappers like
/// `timeout 60`. `gh pr create` anywhere else, as in an `echo`, is text.
const COMMAND_START: &str =
    r"(?:^|[;&|({`\n]|\b(?:do|then|else)\s)\s*(?:(?:\w+=\S*|env|time|nohup|timeout\s+\S+)\s+)*";

/// A pattern of JavaScript's (`u` flag): its `\s`, `\S`, `\w` and `\b`.
fn pattern(source: &str) -> Option<Regex> {
    let mut text = String::new();
    let mut chars = source.chars();
    let mut in_class = false;
    while let Some(char) = chars.next() {
        match char {
            '\\' => match chars.next() {
                Some('s') if in_class => text.push_str(SPACE),
                Some('s') => text.push_str(&format!("[{SPACE}]")),
                Some('S') => text.push_str(&format!("[^{SPACE}]")),
                Some('w') => text.push_str("[0-9A-Za-z_]"),
                Some('b') => text.push_str(r"(?-u:\b)"),
                other => {
                    text.push('\\');
                    text.extend(other);
                }
            },
            '[' => {
                in_class = true;
                text.push(char);
            }
            ']' => {
                in_class = false;
                text.push(char);
            }
            _ => text.push(char),
        }
    }
    Regex::new(&text).ok()
}

struct Create {
    forge: ChangeRequestForge,
    command: Option<Regex>,
    /// Group 1 is the command. It has to end its shell word: `gh pr create#x`
    /// runs another one.
    run: Option<Regex>,
}

static CREATES: LazyLock<[Create; 3]> = LazyLock::new(|| {
    [
        (ChangeRequestForge::GitHub, r"\bgh\s+pr\s+(?:create|new)\b"),
        (
            ChangeRequestForge::GitLab,
            r"\bglab\s+mr\s+(?:create|new)\b",
        ),
        (
            ChangeRequestForge::TanStack,
            r"\bsrc\s+pr\s+(?:create|new)\b",
        ),
    ]
    .map(|(forge, command)| Create {
        forge,
        command: pattern(command),
        run: pattern(&format!(r"({COMMAND_START}{command})(?:\z|[\s;&|)])")),
    })
});

/// A push, directly or through a stack tool, that can start checks.
static PUSHES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(&format!(
        r"{COMMAND_START}(?:git(?:\s+-[cC]\s+\S+)*\s+push|gh\s+stack\s+(?:push|submit)|cafe\s+stack\s+submit|jj\s+git\s+push)(?:\z|[\s;&|)])"
    ))
});

/// Codex runs each command as `/bin/zsh -lc <script>`, quoting the script in
/// pieces such as `"a "'`b`'" c"`.
static WRAPPER: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r#"^\s*(?:\S*/)?(?:ba|z|da|k)?sh\s+-l?c\s+(["'](?s:.)*)\z"#));
static PIECE: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r#""((?:\\(?s:.)|[^"\\])*)"|'([^']*)'|\\((?s:.))|(\S)"#));
static ESCAPED: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r#"\\(["\\$`])"#));
static SEPARATOR: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"&&|\|\||[;|\n]"));

/// Commands that print the URLs of others, so output beside them proves nothing.
static LISTS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(r"\b(?:gh\s+(?:pr\s+(?:list|status)|search\s+prs|api)|glab\s+(?:mr\s+list|api))\b")
});

fn matches(pattern: &Option<Regex>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|it| it.is_match(text))
}

fn is_space(char: char) -> bool {
    // JavaScript's `\s` and `trim`: a byte order mark is one, U+0085 is not.
    char == '\u{feff}' || (char.is_whitespace() && char != '\u{85}')
}

impl Create {
    /// How often `code` runs it.
    fn count(&self, code: &str) -> usize {
        let Some(run) = &self.run else { return 0 };
        let mut from = 0;
        let mut count = 0;
        // What ends a command can start the next one.
        while let Some(end) = run
            .captures_at(code, from)
            .and_then(|found| found.get(1))
            .map(|command| command.end())
        {
            count += 1;
            from = end;
        }
        count
    }
}

fn creates(code: &str) -> usize {
    CREATES.iter().map(|create| create.count(code)).sum()
}

/// The script a shell input runs, unwrapped from Codex's `sh -lc`.
fn script_of(input: &str) -> String {
    let wrapped = WRAPPER
        .as_ref()
        .and_then(|it| it.captures(input))
        .and_then(|found| found.get(1));
    let (Some(wrapped), Some(piece), Some(escaped)) = (wrapped, &*PIECE, &*ESCAPED) else {
        return input.to_owned();
    };
    let mut script = String::new();
    for found in piece.captures_iter(wrapped.as_str()) {
        if let Some(double) = found.get(1) {
            script.push_str(&escaped.replace_all(double.as_str(), "$1"));
        } else if let Some(other) = (2..=4).find_map(|group| found.get(group)) {
            script.push_str(other.as_str());
        }
    }
    script
}

fn find(script: &str, needle: u8, from: usize) -> Option<usize> {
    let rest = script.as_bytes().get(from..)?;
    rest.iter()
        .position(|byte| *byte == needle)
        .map(|at| from + at)
}

/// The end and the tag of the heredoc operator at `at`: `<<`, `<<-`, and a
/// quoted or plain word.
fn heredoc_opener(script: &str, at: usize) -> Option<(usize, &str)> {
    let rest = script.as_bytes().get(at..)?.strip_prefix(b"<<")?;
    let rest = rest.strip_prefix(b"-").unwrap_or(rest);
    let blank = |byte: &&u8| matches!(**byte, b' ' | b'\t');
    let rest = &rest[rest.iter().take_while(blank).count()..];
    let quote = rest.first().filter(|byte| matches!(**byte, b'\'' | b'"'));
    let start = script.len() - rest.len() + usize::from(quote.is_some());
    let word = |byte: &&u8| byte.is_ascii_alphanumeric() || **byte == b'_';
    let end = start + script.as_bytes()[start..].iter().take_while(word).count();
    if end == start || (quote.is_some() && script.as_bytes().get(end) != quote) {
        return None;
    }
    Some((end + usize::from(quote.is_some()), script.get(start..end)?))
}

/// Where the heredoc body after the line break at `line` ends: at the end of
/// its last line, or of the script.
fn heredoc_body_end(script: &str, line: usize, tag: &str) -> usize {
    let mut line = Some(line);
    while let Some(start) = line {
        line = find(script, b'\n', start + 1);
        let end = line.unwrap_or(script.len());
        let text = script.get(start + 1..end).unwrap_or_default();
        if text.trim_matches(is_space) == tag {
            return end;
        }
    }
    script.len()
}

fn heredoc_end(script: &str, at: usize) -> Option<usize> {
    let (end, tag) = heredoc_opener(script, at)?;
    let line = find(script, b'\n', end)?;
    Some(heredoc_body_end(script, line, tag))
}

/// Past the character at `at`.
fn after(script: &str, at: usize) -> usize {
    let char = script.get(at..).and_then(|rest| rest.chars().next());
    at + char.map_or(1, char::len_utf8)
}

/// Where the double-quoted string opened at `at` ends. A heredoc that `$(`
/// opens inside it is read first.
fn double_quote_end(script: &str, at: usize) -> usize {
    let bytes = script.as_bytes();
    let mut index = at + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => return index + 1,
            b'\\' => index = after(script, index + 1),
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                let mut opener = index + 2;
                while opener < bytes.len()
                    && !matches!(bytes[opener], b'"' | b'(' | b')')
                    && !bytes[opener..].starts_with(b"<<")
                {
                    opener += 1;
                }
                index = heredoc_end(script, opener).unwrap_or(index + 2);
            }
            _ => index += 1,
        }
    }
    script.len()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Escape,
    Text,
    /// With where its operator stands.
    Heredoc(usize),
}

struct Carried {
    start: usize,
    end: usize,
    kind: Kind,
}

/// The text a script carries rather than runs: escapes, quoted strings,
/// comments and heredoc bodies, read from left to right as the shell does. An
/// unclosed quote carries the rest of the script.
fn carried_text(script: &str) -> Vec<Carried> {
    let bytes = script.as_bytes();
    let mut pieces = Vec::new();
    let mut pending: Vec<(usize, &str)> = Vec::new();
    let mut word_start = true;
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' && !pending.is_empty() {
            for (opener, tag) in pending.drain(..) {
                if index >= bytes.len() {
                    break;
                }
                let end = heredoc_body_end(script, index, tag);
                pieces.push(Carried {
                    start: index,
                    end,
                    kind: Kind::Heredoc(opener),
                });
                index = end;
            }
            continue;
        }
        let carried = match byte {
            b'\\' => Some((after(script, index + 1), Kind::Escape)),
            b'$' if bytes.get(index + 1) == Some(&b'\'') => {
                let mut end = index + 2;
                while end < bytes.len() && bytes[end] != b'\'' {
                    end = if bytes[end] == b'\\' {
                        after(script, end + 1)
                    } else {
                        end + 1
                    };
                }
                Some((end + 1, Kind::Text))
            }
            b'\'' => {
                let close = find(script, b'\'', index + 1);
                Some((close.map_or(script.len(), |at| at + 1), Kind::Text))
            }
            b'"' => Some((double_quote_end(script, index), Kind::Text)),
            // Only where a word starts.
            b'#' if word_start => {
                let line = find(script, b'\n', index);
                Some((line.unwrap_or(script.len()), Kind::Text))
            }
            _ => None,
        };
        if let Some((end, kind)) = carried {
            let end = end.min(script.len());
            pieces.push(Carried {
                start: index,
                end,
                kind,
            });
            index = end;
            word_start = false;
        } else if bytes[index..].starts_with(b"<<<") {
            // A here-string, not a heredoc whose tag comes after the second `<`.
            index += 3;
            word_start = false;
        } else if let Some((end, tag)) = heredoc_opener(script, index) {
            pending.push((index, tag));
            index = end;
            word_start = false;
        } else {
            let next = after(script, index);
            let char = script.get(index..next).and_then(|it| it.chars().next());
            word_start = char.is_some_and(|it| is_space(it) || matches!(it, ';' | '&' | '|' | '('));
            index = next;
        }
    }
    pieces
}

/// The commands a script runs, without the text it carries.
fn code_of(script: &str) -> String {
    let mut code = String::new();
    let mut index = 0;
    for piece in carried_text(script) {
        code.push_str(&script[index..piece.start]);
        match piece.kind {
            Kind::Escape => code.push_str(&script[piece.start..piece.end]),
            Kind::Text => code.push_str("''"),
            Kind::Heredoc(_) => {}
        }
        index = piece.end;
    }
    code.push_str(&script[index..]);
    code
}

/// A script split where its code separates commands, each heredoc's body with
/// the command that opened it.
fn segments(script: &str) -> Vec<String> {
    let pieces = carried_text(script);
    let mut masked = String::new();
    let mut index = 0;
    for piece in &pieces {
        masked.push_str(&script[index..piece.start]);
        masked.extend(std::iter::repeat_n('_', piece.end - piece.start));
        index = piece.end;
    }
    masked.push_str(&script[index..]);

    let heredocs: Vec<(usize, usize, usize)> = pieces
        .iter()
        .filter_map(|piece| match piece.kind {
            Kind::Heredoc(opener) => Some((piece.start, piece.end, opener)),
            _ => None,
        })
        .collect();
    let (mut body, mut owner) = (0, 0);
    let mut slice = |from: usize, to: usize| {
        let mut text = String::new();
        let mut at = from;
        while let Some((start, end, _)) = heredocs.get(body).filter(|it| it.0 < to) {
            text.push_str(script.get(at..*start).unwrap_or_default());
            at = *end;
            body += 1;
        }
        text.push_str(script.get(at..to).unwrap_or_default());
        while let Some((start, end, _)) = heredocs.get(owner).filter(|it| it.2 < to) {
            text.push_str(&script[*start..*end]);
            owner += 1;
        }
        text
    };
    let mut segments = Vec::new();
    let mut start = 0;
    if let Some(separator) = &*SEPARATOR {
        for found in separator.find_iter(&masked) {
            segments.push(slice(start, found.start()));
            start = found.end();
        }
    }
    segments.push(slice(start, script.len()));
    segments
}

/// Whether a command names this number as a word of its own, as in
/// `gh pr view 12` or a URL.
fn names(script: &str, number: u64) -> bool {
    let number = number.to_string();
    script.match_indices(&number).any(|(at, _)| {
        let before = script[..at].chars().next_back();
        let behind = script[at + number.len()..].chars().next();
        before.is_none_or(|it| is_space(it) || "#/=(\"'".contains(it))
            && behind.is_none_or(|it| is_space(it) || ");&|/\"'".contains(it))
    })
}

/// The URLs that stand on a line of their own.
fn url_lines(output: &str) -> impl Iterator<Item = &str> {
    output
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .map(|line| line.trim_matches([' ', '\t']))
        .filter(|line| {
            let rest = line
                .strip_prefix("https://")
                .or_else(|| line.strip_prefix("http://"));
            rest.is_some_and(|rest| !rest.is_empty() && !rest.contains(is_space))
        })
}

/// Whether a command pushes, which can start new checks.
pub fn pushes(input: &str) -> bool {
    matches(&PUSHES, &code_of(&script_of(input)))
}

/// The pull requests a command opened, with their URLs: those on a line of
/// their own in the output of a command that runs a host's create command. One
/// the command also names existed before. More of them than create commands
/// means that something else printed some, so none are taken.
pub fn created(input: &str, output: &str) -> Vec<(PullRequestKey, String)> {
    if !CREATES.iter().any(|it| matches(&it.command, input)) {
        return Vec::new();
    }
    let script = script_of(input);
    let code = code_of(&script);
    let count = creates(&code);
    let Some(separator) = SEPARATOR.as_ref().filter(|_| count > 0) else {
        return Vec::new();
    };
    let others: Vec<&str> = separator
        .split(&code)
        .filter(|part| creates(part) == 0)
        .collect();
    if matches(&LISTS, &others.join("\n")) {
        return Vec::new();
    }
    let others: Vec<String> = segments(&script)
        .into_iter()
        .filter(|segment| creates(&code_of(segment)) == 0)
        .collect();
    let others = others.join("\n");
    let mut created: Vec<(PullRequestKey, String)> = Vec::new();
    for url in url_lines(output) {
        // Only the host whose create command ran can have printed a new one.
        let ran = |forge| {
            let mut creates = CREATES.iter();
            creates.any(|it| it.forge == forge && it.count(&code) > 0)
        };
        let Some(key) = change_request_key(url)
            .filter(|_| change_request_forge(url).is_some_and(ran))
            .filter(|key| !names(&others, key.number))
        else {
            continue;
        };
        match created.iter_mut().find(|(known, _)| *known == key) {
            Some(known) => url.clone_into(&mut known.1),
            None => created.push((key, url.to_owned())),
        }
    }
    if created.len() > count {
        return Vec::new();
    }
    created
}
