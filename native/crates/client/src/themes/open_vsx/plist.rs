//! The part of an XML property list a TextMate theme (`.tmTheme`) is written in: dictionaries,
//! arrays and strings. The web app reads it with the browser's XML parser and takes only those.

use serde_json::{Map, Value};

/// Deeper than any theme goes.
const DEEPEST: usize = 16;

enum Token<'a> {
    Open(&'a str),
    Close(&'a str),
    Empty(&'a str),
    Text(String),
}

fn unescaped(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let end = rest.find(';').filter(|end| *end <= 10)?;
        let name = &rest[..end];
        out.push(match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = match name.strip_prefix("#x") {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => name.strip_prefix('#')?.parse().ok()?,
                };
                char::from_u32(code)?
            }
        });
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// The tags and the text between them; comments, the declaration and the doctype are left out.
fn tokens(mut text: &str) -> Option<Vec<Token<'_>>> {
    let mut all: Vec<Token<'_>> = Vec::new();
    let add_text = |all: &mut Vec<Token<'_>>, more: String| match all.last_mut() {
        Some(Token::Text(held)) => held.push_str(&more),
        _ => all.push(Token::Text(more)),
    };
    while !text.is_empty() {
        let Some(open) = text.find('<') else {
            add_text(&mut all, unescaped(text)?);
            break;
        };
        if open > 0 {
            add_text(&mut all, unescaped(&text[..open])?);
        }
        text = &text[open..];
        if let Some(rest) = text.strip_prefix("<!--") {
            text = &rest[rest.find("-->")? + 3..];
        } else if let Some(rest) = text.strip_prefix("<![CDATA[") {
            let end = rest.find("]]>")?;
            add_text(&mut all, rest[..end].to_owned());
            text = &rest[end + 3..];
        } else {
            let end = text.find('>')?;
            let inner = &text[1..end];
            text = &text[end + 1..];
            if inner.starts_with(['?', '!']) {
                continue;
            }
            let name = |inner: &str| inner.find(char::is_whitespace).unwrap_or(inner.len());
            all.push(if let Some(close) = inner.strip_prefix('/') {
                Token::Close(close.trim_end())
            } else if let Some(empty) = inner.strip_suffix('/') {
                Token::Empty(&empty[..name(empty)])
            } else {
                Token::Open(&inner[..name(inner)])
            });
        }
    }
    Some(all)
}

/// An element as it is read: what the theme takes of it.
struct Element {
    name: String,
    text: String,
    children: Vec<Element>,
}

fn element(
    tokens: &mut std::vec::IntoIter<Token<'_>>,
    name: &str,
    depth: usize,
) -> Option<Element> {
    if depth > DEEPEST {
        return None;
    }
    let mut made = Element {
        name: name.to_owned(),
        text: String::new(),
        children: Vec::new(),
    };
    loop {
        match tokens.next()? {
            Token::Open(inner) => made.children.push(element(tokens, inner, depth + 1)?),
            Token::Empty(inner) => made.children.push(Element {
                name: inner.to_owned(),
                text: String::new(),
                children: Vec::new(),
            }),
            Token::Text(text) => made.text.push_str(&text),
            Token::Close(closed) => return (closed == name).then_some(made),
        }
    }
}

fn value(element: &Element) -> Option<Value> {
    Some(match element.name.as_str() {
        "dict" => {
            let mut entries = Map::new();
            for pair in element.children.chunks(2) {
                if let [key, held] = pair
                    && key.name == "key"
                    && let Some(held) = value(held)
                {
                    entries.insert(key.text.clone(), held);
                }
            }
            Value::Object(entries)
        }
        "array" => Value::Array(
            element
                .children
                .iter()
                .map(|one| value(one).unwrap_or(Value::Null))
                .collect(),
        ),
        "string" => Value::String(element.text.clone()),
        _ => return None,
    })
}

/// The `settings` of a TextMate theme: its token rules. None where the text is none.
pub(super) fn token_rules(source: &str) -> Option<Vec<Value>> {
    let mut all = tokens(source)?.into_iter();
    let root = loop {
        match all.next()? {
            Token::Open(name) => break element(&mut all, name, 0)?,
            Token::Text(text) if text.trim().is_empty() => {}
            _ => return None,
        }
    };
    if root.name != "plist" {
        return None;
    }
    let mut theme = value(root.children.first()?)?;
    match theme.get_mut("settings")?.take() {
        Value::Array(rules) => Some(rules),
        _ => None,
    }
}
