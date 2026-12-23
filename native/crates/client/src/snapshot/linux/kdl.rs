//! Reading a KDL file as far as a Niri config is changed by it (`captureConfigKdl.ts`): nodes,
//! their values and where they stand. Positions are bytes of the text.

use super::keys::{Unfit, js_space, unfit};

/// Deeper than any config; a file that goes further is not read.
const DEEPEST: usize = 128;

#[derive(Debug, Clone)]
pub struct Token {
    pub value: String,
    pub start: usize,
    pub end: usize,
    pub quoted: bool,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub header: Vec<Token>,
    pub children: Vec<Node>,
    pub start: usize,
    pub end: usize,
    /// Where its closing brace stands.
    pub close: Option<usize>,
    /// The comments between the node and the `;` after it.
    pub kept: Option<String>,
}

fn invalid<T>() -> Result<T, Unfit> {
    unfit("Couldn't read this Niri config. Use Advanced to configure it manually.")
}

/// The space inside a line.
fn blank(c: char) -> bool {
    c != '\n' && c != '\u{b}' && c != '\u{c}' && c != '\u{2028}' && c != '\u{2029}' && js_space(c)
}

/// The length of a `\` that continues the line, up to and with its newline.
fn continuation(rest: &str) -> Option<usize> {
    let after = rest.strip_prefix('\\')?;
    for (at, c) in after.char_indices() {
        if c == '\n' {
            return Some(at + 2);
        }
        if !blank(c) || c == '\u{feff}' {
            return None;
        }
    }
    None
}

/// The text of a raw string (`r#"…"#`) and the length of all of it. None when this is no raw
/// string.
fn raw(rest: &str) -> Option<Result<(&str, usize), Unfit>> {
    let after = rest.strip_prefix('r')?;
    let hashes = after.len() - after.trim_start_matches('#').len();
    if hashes > 32 || !after[hashes..].starts_with('"') {
        return None;
    }
    let content = 1 + hashes + 1;
    let mut terminator = "\"".to_owned();
    terminator.push_str(&"#".repeat(hashes));
    Some(match rest[content..].find(&terminator) {
        Some(at) => Ok((
            &rest[content..content + at],
            content + at + terminator.len(),
        )),
        None => invalid(),
    })
}

/// How far a word goes (`BARE_TOKEN_RE`).
fn bare(rest: &str) -> usize {
    let mut chars = rest.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let stop = js_space(c) || matches!(c, '{' | '}' | ';' | '=' | '"' | '(' | ')');
        let comment = c == '/' && matches!(chars.peek(), Some((_, '/' | '*' | '-')));
        if stop || comment {
            return at;
        }
    }
    rest.len()
}

fn tokens(source: &str) -> Result<(Vec<Token>, Vec<Token>), Unfit> {
    let bytes = source.as_bytes();
    let length = source.len();
    let mut tokens = Vec::new();
    let mut comments = Vec::new();
    let mut offset = 0;
    let token = |value: &str, start, end, quoted| Token {
        value: value.to_owned(),
        start,
        end,
        quoted,
    };
    while offset < length {
        let start = offset;
        let rest = &source[offset..];
        let Some(c) = rest.chars().next() else { break };
        if matches!(c, ' ' | '\t' | '\r') || (!c.is_ascii() && blank(c)) {
            offset += c.len_utf8();
            continue;
        }
        if rest.starts_with("//") {
            offset += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with("/*") {
            offset += 2;
            let mut depth = 1_usize;
            while depth > 0 && offset < length {
                let next = bytes.get(offset + 1);
                if bytes[offset] == b'/' && next == Some(&b'*') {
                    depth += 1;
                    offset += 2;
                } else if bytes[offset] == b'*' && next == Some(&b'/') {
                    depth -= 1;
                    offset += 2;
                } else {
                    offset += 1;
                }
            }
            if depth > 0 {
                return invalid();
            }
            comments.push(token(&source[start..offset], start, offset, false));
            continue;
        }
        if rest.starts_with("/-") {
            offset += 2;
            tokens.push(token("/-", start, offset, false));
            continue;
        }
        if let Some(length) = continuation(rest) {
            offset += length;
            continue;
        }
        if let Some(found) = raw(rest) {
            let (text, length) = found?;
            offset += length;
            tokens.push(token(text, start, offset, true));
            continue;
        }
        if c == '"' {
            offset += 1;
            while offset < length && bytes[offset] != b'"' {
                offset += if bytes[offset] == b'\\' { 2 } else { 1 };
            }
            if offset >= length {
                return invalid();
            }
            offset += 1;
            // KDL's unicode escapes differ from JSON; names needing those stay on the manual path.
            let Ok(value) = serde_json::from_str::<String>(&source[start..offset]) else {
                return invalid();
            };
            tokens.push(token(&value, start, offset, true));
            continue;
        }
        if matches!(c, '{' | '}' | ';' | '\n' | '=' | '(' | ')') {
            offset += 1;
            tokens.push(token(&source[start..offset], start, offset, false));
            continue;
        }
        let length = bare(rest);
        if length == 0 {
            return invalid();
        }
        offset += length;
        tokens.push(token(&source[start..offset], start, offset, false));
    }
    Ok((tokens, comments))
}

struct Parser {
    tokens: Vec<Token>,
    comments: Vec<Token>,
    cursor: usize,
    seen: usize,
}

fn is(token: Option<&Token>, value: &str) -> bool {
    token.is_some_and(|token| !token.quoted && token.value == value)
}

impl Parser {
    fn at(&self, value: &str) -> bool {
        is(self.tokens.get(self.cursor), value)
    }

    fn skip_value(&mut self) -> Result<(), Unfit> {
        if self.at("(") {
            while self.cursor < self.tokens.len() {
                self.cursor += 1;
                if is(self.tokens.get(self.cursor - 1), ")") {
                    break;
                }
            }
        }
        let value = self.tokens.get(self.cursor);
        self.cursor += 1;
        let stops = ["{", "}", ";", "\n", "=", "("];
        if value.is_none() || stops.iter().any(|stop| is(value, stop)) {
            return invalid();
        }
        Ok(())
    }

    fn nodes(&mut self, depth: usize) -> Result<Vec<Node>, Unfit> {
        let nested = depth > 0;
        if depth > DEEPEST {
            return invalid();
        }
        let mut result = Vec::new();
        while self.cursor < self.tokens.len() {
            if self.at("\n") || self.at(";") {
                self.cursor += 1;
                continue;
            }
            if self.at("}") {
                if !nested {
                    return invalid();
                }
                return Ok(result);
            }
            let disabled = self.at("/-");
            if disabled {
                self.cursor += 1;
            }
            let Some(name) = self.tokens.get(self.cursor).cloned() else {
                return invalid();
            };
            self.cursor += 1;
            if ["{", "}", "=", ";", "\n", "("].contains(&name.value.as_str()) {
                return invalid();
            }
            let mut node = Node {
                name: name.value.clone(),
                children: Vec::new(),
                start: name.start,
                end: name.end,
                close: None,
                kept: None,
                header: vec![name],
            };
            while self.cursor < self.tokens.len()
                && !self.at("\n")
                && !self.at(";")
                && !self.at("}")
            {
                let token = self.tokens[self.cursor].clone();
                self.cursor += 1;
                if is(Some(&token), "/-") && !self.at("{") {
                    self.skip_value()?;
                    if self.at("=") {
                        self.cursor += 1;
                        self.skip_value()?;
                    }
                    node.end = self.tokens[self.cursor - 1].end;
                    continue;
                }
                if is(Some(&token), "{") {
                    node.children = self.nodes(depth + 1)?;
                    let close = self.tokens.get(self.cursor);
                    self.cursor += 1;
                    let Some(close) = close.filter(|close| is(Some(close), "}")) else {
                        return invalid();
                    };
                    node.close = Some(close.start);
                    node.end = close.end;
                    break;
                }
                node.end = token.end;
                node.header.push(token);
            }
            if let Some(end) = self.tokens.get(self.cursor).filter(|t| is(Some(t), ";")) {
                let (at, end) = (end.start, end.end);
                let mut gap = Vec::new();
                while let Some(comment) = self.comments.get(self.seen).filter(|c| c.end <= at) {
                    self.seen += 1;
                    if comment.start >= node.end {
                        gap.push(comment.value.clone());
                    }
                }
                node.kept = Some(gap.join(" "));
                node.end = end;
            }
            if !disabled {
                result.push(node);
            }
        }
        if nested {
            return invalid();
        }
        Ok(result)
    }
}

/// The top nodes of `source`.
///
/// # Errors
/// What is not read as KDL.
pub fn read(source: &str) -> Result<Vec<Node>, Unfit> {
    let (tokens, comments) = tokens(source)?;
    Parser {
        tokens,
        comments,
        cursor: 0,
        seen: 0,
    }
    .nodes(0)
}
