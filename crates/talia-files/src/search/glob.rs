//! The globs of a file query (upstream's `globMatcher`): `*` and `?` cross
//! folders, `**/` is any number of folders, `{a,b}` is a choice. The whole
//! path has to match, counted in UTF-16 units as upstream counts.

/// Deeper braces read as literal text, which bounds recursion on hostile
/// queries.
const BRACE_DEPTH_MAX: usize = 8;

#[derive(Debug)]
enum Token {
    Literal(Vec<u16>),
    Any(usize),
    Star,
    Folders,
    Alternatives(Vec<Vec<Token>>),
}

#[derive(Debug)]
pub(crate) struct Glob(Vec<Token>);

const fn unit(c: char) -> u16 {
    c as u16
}

impl Glob {
    pub(crate) fn new(glob: &str) -> Self {
        let glob: Vec<u16> = glob.encode_utf16().collect();
        Self(parse(&glob, 0, glob.len(), 0))
    }

    pub(crate) fn matches(&self, path: &str) -> bool {
        let path: Vec<u16> = path.encode_utf16().collect();
        // `at[offset]` says the tokens so far can end at that offset.
        let mut start = vec![false; path.len() + 1];
        start[0] = true;
        step(&self.0, &path, start)[path.len()]
    }
}

fn step(tokens: &[Token], path: &[u16], mut at: Vec<bool>) -> Vec<bool> {
    for token in tokens {
        let Some(first) = at.iter().position(|reached| *reached) else {
            break;
        };
        let mut next = vec![false; at.len()];
        match token {
            Token::Star => next[first..].fill(true),
            Token::Literal(value) => {
                for offset in first..at.len() {
                    if at[offset] && path[offset..].starts_with(value) {
                        next[offset + value.len()] = true;
                    }
                }
            }
            Token::Folders => {
                next.clone_from(&at);
                for (slash, c) in path.iter().enumerate().skip(first) {
                    if *c == unit('/') {
                        next[slash + 1] = true;
                    }
                }
            }
            Token::Any(count) => {
                for offset in first..at.len() {
                    if at[offset] && offset + count <= path.len() {
                        next[offset + count] = true;
                    }
                }
            }
            Token::Alternatives(options) => {
                for option in options {
                    for (into, reached) in next.iter_mut().zip(step(option, path, at.clone())) {
                        *into |= reached;
                    }
                }
            }
        }
        at = next;
    }
    at
}

struct Parser {
    tokens: Vec<Token>,
    literal: Vec<u16>,
}

impl Parser {
    fn flush(&mut self) {
        if !self.literal.is_empty() {
            self.tokens
                .push(Token::Literal(std::mem::take(&mut self.literal)));
        }
    }

    fn star(&mut self) {
        self.flush();
        if matches!(self.tokens.last(), Some(Token::Folders)) {
            self.tokens.pop();
        }
        if !matches!(self.tokens.last(), Some(Token::Star)) {
            self.tokens.push(Token::Star);
        }
    }

    fn folders(&mut self) {
        self.flush();
        if !matches!(self.tokens.last(), Some(Token::Star | Token::Folders)) {
            self.tokens.push(Token::Folders);
        }
    }

    fn any(&mut self, count: usize) {
        self.flush();
        if let Some(Token::Any(last)) = self.tokens.last_mut() {
            *last += count;
        } else {
            self.tokens.push(Token::Any(count));
        }
    }
}

fn parse(glob: &[u16], start: usize, end: usize, depth: usize) -> Vec<Token> {
    let mut parser = Parser {
        tokens: Vec::new(),
        literal: Vec::new(),
    };
    let folders_prefix = [unit('*'), unit('*'), unit('/')];
    let mut index = start;
    while index < end {
        let c = glob[index];
        // `**/` is zero or more folders.
        if glob[index..].starts_with(&folders_prefix)
            && (index == start || glob[index - 1] == unit('/'))
        {
            parser.folders();
            index += 3;
        } else if c == unit('*') {
            parser.star();
            index += 1;
        } else if c == unit('?') {
            parser.any(1);
            index += 1;
        } else if c == unit('{') {
            let close = (depth < BRACE_DEPTH_MAX)
                .then(|| closing_brace(glob, index, end))
                .flatten();
            let Some(close) = close else {
                parser.literal.push(c);
                index += 1;
                continue;
            };
            let mut options = Vec::new();
            let mut option_start = index + 1;
            let mut nested = 0_usize;
            for cursor in index + 1..close {
                if glob[cursor] == unit('{') {
                    nested += 1;
                } else if glob[cursor] == unit('}') {
                    nested = nested.saturating_sub(1);
                } else if glob[cursor] == unit(',') && nested == 0 {
                    options.push(parse(glob, option_start, cursor, depth + 1));
                    option_start = cursor + 1;
                }
            }
            options.push(parse(glob, option_start, close, depth + 1));
            if options.len() == 1 {
                for token in options.into_iter().flatten() {
                    match token {
                        Token::Literal(value) => parser.literal.extend(value),
                        Token::Star => parser.star(),
                        Token::Folders => parser.folders(),
                        Token::Any(count) => parser.any(count),
                        Token::Alternatives(_) => {
                            parser.flush();
                            parser.tokens.push(token);
                        }
                    }
                }
            } else {
                parser.flush();
                parser.tokens.push(Token::Alternatives(options));
            }
            index = close + 1;
        } else {
            parser.literal.push(c);
            index += 1;
        }
    }
    parser.flush();
    parser.tokens
}

fn closing_brace(glob: &[u16], open: usize, end: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, c) in glob.iter().enumerate().take(end).skip(open + 1) {
        if *c == unit('{') {
            depth += 1;
        } else if *c == unit('}') {
            if depth == 0 {
                return Some(index);
            }
            depth -= 1;
        }
    }
    None
}
