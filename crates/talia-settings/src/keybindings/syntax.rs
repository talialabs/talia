//! What a rule's `key` and `when` say (`shared/keybindings.ts`,
//! `keybindings.ts`).

use serde_json::{Value, json};

/// `MAX_WHEN_EXPRESSION_DEPTH`.
const MAX_DEPTH: usize = 64;

/// `\s` of a JavaScript pattern, which is also what `trim` removes.
fn is_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shortcut {
    pub key: String,
    pub meta: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// `mod`: Command on a Mac, Control elsewhere.
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum When {
    Identifier(String),
    Not(Box<When>),
    And(Box<When>, Box<When>),
    Or(Box<When>, Box<When>),
}

/// `parseKeybindingShortcut`.
pub(crate) fn parse_shortcut(value: &str) -> Option<Shortcut> {
    let lower = value.to_lowercase();
    let mut tokens: Vec<&str> = lower
        .split('+')
        .map(|token| token.trim_matches(is_space))
        .collect();
    let mut empty = 0;
    while tokens.last() == Some(&"") {
        empty += 1;
        tokens.pop();
    }
    // `mod++` is the plus key.
    match empty {
        0 => {}
        2 => tokens.push("+"),
        _ => return None,
    }
    let mut shortcut = Shortcut {
        key: String::new(),
        meta: false,
        ctrl: false,
        shift: false,
        alt: false,
        primary: false,
    };
    let mut key = None;
    for token in tokens {
        match token {
            "" => return None,
            "cmd" | "meta" => shortcut.meta = true,
            "ctrl" | "control" => shortcut.ctrl = true,
            "shift" => shortcut.shift = true,
            "alt" | "option" => shortcut.alt = true,
            "mod" => shortcut.primary = true,
            _ => {
                if key.is_some() || token.contains(is_space) {
                    return None;
                }
                key = Some(match token {
                    "space" => " ",
                    "esc" => "escape",
                    other => other,
                });
            }
        }
    }
    shortcut.key = key?.to_owned();
    Some(shortcut)
}

/// `encodeShortcut`: the one spelling of a shortcut.
pub(crate) fn encode_shortcut(shortcut: &Shortcut) -> Option<String> {
    let modifiers = [
        (shortcut.primary, "mod"),
        (shortcut.meta, "meta"),
        (shortcut.ctrl, "ctrl"),
        (shortcut.alt, "alt"),
        (shortcut.shift, "shift"),
    ];
    let key = shortcut.key.as_str();
    if key.is_empty() || (key != "+" && key.contains('+')) {
        return None;
    }
    let mut parts: Vec<&str> = modifiers
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
        .collect();
    parts.push(if key == " " { "space" } else { key });
    Some(parts.join("+"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    Identifier(&'a str),
    Not,
    And,
    Or,
    Open,
    Close,
}

fn tokens(expression: &str) -> Option<Vec<Token<'_>>> {
    let mut found = Vec::new();
    let mut rest = expression;
    while let Some(c) = rest.chars().next() {
        let (token, length) = if is_space(c) {
            (None, c.len_utf8())
        } else if rest.starts_with("&&") {
            (Some(Token::And), 2)
        } else if rest.starts_with("||") {
            (Some(Token::Or), 2)
        } else if c == '!' {
            (Some(Token::Not), 1)
        } else if c == '(' {
            (Some(Token::Open), 1)
        } else if c == ')' {
            (Some(Token::Close), 1)
        } else if c.is_ascii_alphabetic() || c == '_' {
            let length = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c)))
                .unwrap_or(rest.len());
            (Some(Token::Identifier(&rest[..length])), length)
        } else {
            return None;
        };
        found.extend(token);
        rest = &rest[length..];
    }
    Some(found)
}

struct Parser<'a> {
    tokens: Vec<Token<'a>>,
    at: usize,
}

impl Parser<'_> {
    fn eat(&mut self, token: Token<'_>) -> bool {
        let found = self.tokens.get(self.at) == Some(&token);
        self.at += usize::from(found);
        found
    }

    fn primary(&mut self, depth: usize) -> Option<When> {
        if depth > MAX_DEPTH {
            return None;
        }
        match *self.tokens.get(self.at)? {
            Token::Identifier(name) => {
                self.at += 1;
                Some(When::Identifier(name.to_owned()))
            }
            Token::Open => {
                self.at += 1;
                let inner = self.or(depth + 1)?;
                self.eat(Token::Close).then_some(inner)
            }
            _ => None,
        }
    }

    fn unary(&mut self, depth: usize) -> Option<When> {
        let mut nots = 0;
        while self.eat(Token::Not) {
            nots += 1;
            if nots > MAX_DEPTH {
                return None;
            }
        }
        let mut node = self.primary(depth)?;
        for _ in 0..nots {
            node = When::Not(Box::new(node));
        }
        Some(node)
    }

    fn and(&mut self, depth: usize) -> Option<When> {
        let mut left = self.unary(depth)?;
        while self.eat(Token::And) {
            left = When::And(Box::new(left), Box::new(self.unary(depth)?));
        }
        Some(left)
    }

    fn or(&mut self, depth: usize) -> Option<When> {
        let mut left = self.and(depth)?;
        while self.eat(Token::Or) {
            left = When::Or(Box::new(left), Box::new(self.and(depth)?));
        }
        Some(left)
    }
}

/// `parseKeybindingWhenExpression`.
pub(crate) fn parse_when(expression: &str) -> Option<When> {
    let mut parser = Parser {
        tokens: tokens(expression)?,
        at: 0,
    };
    let node = parser.or(0)?;
    (parser.at == parser.tokens.len()).then_some(node)
}

/// `encodeWhenAst`.
pub(crate) fn encode_when(node: &When) -> String {
    match node {
        When::Identifier(name) => name.clone(),
        When::Not(node) => format!("!({})", encode_when(node)),
        When::And(left, right) => format!("({} && {})", encode_when(left), encode_when(right)),
        When::Or(left, right) => format!("({} || {})", encode_when(left), encode_when(right)),
    }
}

impl Shortcut {
    fn wire(&self) -> Value {
        json!({
            "key": self.key,
            "metaKey": self.meta,
            "ctrlKey": self.ctrl,
            "shiftKey": self.shift,
            "altKey": self.alt,
            "modKey": self.primary,
        })
    }
}

impl When {
    fn wire(&self) -> Value {
        match self {
            Self::Identifier(name) => json!({ "type": "identifier", "name": name }),
            Self::Not(node) => json!({ "type": "not", "node": node.wire() }),
            Self::And(left, right) => {
                json!({ "type": "and", "left": left.wire(), "right": right.wire() })
            }
            Self::Or(left, right) => {
                json!({ "type": "or", "left": left.wire(), "right": right.wire() })
            }
        }
    }
}

/// `ResolvedKeybindingRule`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Resolved {
    pub command: String,
    pub shortcut: Shortcut,
    pub when: Option<When>,
}

impl When {
    fn from_wire(node: &Value) -> Option<Self> {
        let child = |name: &str| Self::from_wire(&node[name]).map(Box::new);
        Some(match node["type"].as_str()? {
            "identifier" => Self::Identifier(node["name"].as_str()?.to_owned()),
            "not" => Self::Not(child("node")?),
            "and" => Self::And(child("left")?, child("right")?),
            "or" => Self::Or(child("left")?, child("right")?),
            _ => return None,
        })
    }
}

impl Resolved {
    /// The rule [`Resolved::wire`] wrote.
    pub(crate) fn from_wire(rule: &Value) -> Option<Self> {
        let shortcut = &rule["shortcut"];
        let held = |name: &str| shortcut[name].as_bool();
        Some(Self {
            command: rule["command"].as_str()?.to_owned(),
            shortcut: Shortcut {
                key: shortcut["key"].as_str()?.to_owned(),
                meta: held("metaKey")?,
                ctrl: held("ctrlKey")?,
                shift: held("shiftKey")?,
                alt: held("altKey")?,
                primary: held("modKey")?,
            },
            when: match rule.get("whenAst") {
                Some(node) => Some(When::from_wire(node)?),
                None => None,
            },
        })
    }

    pub(crate) fn wire(&self) -> Value {
        let mut wire = json!({ "command": self.command, "shortcut": self.shortcut.wire() });
        if let (Some(when), Some(fields)) = (&self.when, wire.as_object_mut()) {
            fields.insert("whenAst".to_owned(), when.wire());
        }
        wire
    }
}
