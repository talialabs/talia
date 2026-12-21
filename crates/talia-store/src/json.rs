//! Edits stored JSON as `JSON.parse` followed by `JSON.stringify` would,
//! keeping the text of every value that is not changed. The payloads were
//! written by `JSON.stringify`, so copying their scalars keeps number formats
//! and lone surrogates that a round trip through `serde_json` would not.

use std::borrow::Cow;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node<'a> {
    /// `null`, `true`, `false`, a number or a string, as written.
    Scalar(Cow<'a, str>),
    Array(Vec<Node<'a>>),
    /// Entries with the key as written, quotes included.
    Object(Vec<(Cow<'a, str>, Node<'a>)>),
}

/// SQLite's own nesting limit, so nothing that passed `json_valid` is refused.
const MAX_DEPTH: usize = 1000;

impl<'a> Node<'a> {
    pub(crate) fn parse(text: &'a str) -> Option<Node<'a>> {
        let mut parser = Parser { text, at: 0 };
        let node = parser.value(0)?;
        parser.space();
        (parser.at == text.len()).then_some(node)
    }

    pub(crate) fn string(value: &str) -> Node<'static> {
        Node::Scalar(Cow::Owned(quote(value)))
    }

    pub(crate) fn number(value: u64) -> Node<'static> {
        Node::Scalar(Cow::Owned(value.to_string()))
    }

    pub(crate) fn null() -> Node<'static> {
        Node::Scalar(Cow::Borrowed("null"))
    }

    /// The decoded text, when this is a string. A lone surrogate reads as
    /// U+FFFD.
    pub(crate) fn as_str(&self) -> Option<Cow<'_, str>> {
        match self {
            Node::Scalar(raw) if raw.starts_with('"') => Some(unquote(raw)),
            _ => None,
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Node<'a>> {
        match self {
            Node::Object(entries) => entries
                .iter()
                .find(|(raw, _)| unquote(raw) == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub(crate) fn write(&self, out: &mut String) {
        match self {
            Node::Scalar(raw) => out.push_str(raw),
            Node::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Node::Object(entries) => {
                out.push('{');
                for (index, (key, value)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push_str(key);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }

    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }
}

/// A string literal as `JSON.stringify` writes it.
pub(crate) fn quote(value: &str) -> String {
    // serde_json escapes exactly what JSON.stringify escapes in a valid
    // string, and cannot fail on one.
    serde_json::Value::String(value.to_owned()).to_string()
}

fn unquote(raw: &str) -> Cow<'_, str> {
    let inner = &raw[1..raw.len() - 1];
    if !inner.contains('\\') {
        return Cow::Borrowed(inner);
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    let mut high: Option<u32> = None;
    while let Some(c) = chars.next() {
        let unit = if c == '\\' {
            match chars.next() {
                Some('b') => '\u{8}' as u32,
                Some('f') => '\u{c}' as u32,
                Some('n') => '\n' as u32,
                Some('r') => '\r' as u32,
                Some('t') => '\t' as u32,
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    u32::from_str_radix(&hex, 16).unwrap_or(0xfffd)
                }
                Some(other) => other as u32,
                None => break,
            }
        } else {
            c as u32
        };
        match (high.take(), unit) {
            (Some(first), 0xdc00..=0xdfff) => {
                let code = 0x10000 + ((first - 0xd800) << 10) + (unit - 0xdc00);
                out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                continue;
            }
            (Some(_), _) => out.push('\u{fffd}'),
            (None, _) => {}
        }
        if (0xd800..=0xdbff).contains(&unit) {
            high = Some(unit);
        } else {
            out.push(char::from_u32(unit).unwrap_or('\u{fffd}'));
        }
    }
    if high.is_some() {
        out.push('\u{fffd}');
    }
    Cow::Owned(out)
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        self.space();
        let found = self.peek() == Some(byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn value(&mut self, depth: usize) -> Option<Node<'a>> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.space();
        match self.peek()? {
            b'"' => Some(Node::Scalar(Cow::Borrowed(self.string()?))),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                if self.eat(b']') {
                    return Some(Node::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    if self.eat(b']') {
                        return Some(Node::Array(items));
                    }
                    if !self.eat(b',') {
                        return None;
                    }
                }
            }
            b'{' => {
                self.at += 1;
                let mut entries: Vec<(Cow<'a, str>, Node<'a>)> = Vec::new();
                let mut seen = std::collections::HashMap::new();
                if self.eat(b'}') {
                    return Some(Node::Object(entries));
                }
                loop {
                    self.space();
                    if self.peek()? != b'"' {
                        return None;
                    }
                    let key = self.string()?;
                    if !self.eat(b':') {
                        return None;
                    }
                    let value = self.value(depth + 1)?;
                    // A repeated key keeps its first place and its last value.
                    match seen.entry(unquote(key)) {
                        std::collections::hash_map::Entry::Occupied(slot) => {
                            let index: usize = *slot.get();
                            entries[index].1 = value;
                        }
                        std::collections::hash_map::Entry::Vacant(slot) => {
                            slot.insert(entries.len());
                            entries.push((Cow::Borrowed(key), value));
                        }
                    }
                    if self.eat(b'}') {
                        return Some(Node::Object(entries));
                    }
                    if !self.eat(b',') {
                        return None;
                    }
                }
            }
            _ => self.literal(),
        }
    }

    fn string(&mut self) -> Option<&'a str> {
        let start = self.at;
        self.at += 1;
        loop {
            match self.peek()? {
                b'"' => {
                    self.at += 1;
                    return Some(&self.text[start..self.at]);
                }
                b'\\' => self.at += 2,
                0..0x20 => return None,
                _ => self.at += 1,
            }
        }
    }

    fn literal(&mut self) -> Option<Node<'a>> {
        let start = self.at;
        while matches!(
            self.peek(),
            Some(b'a'..=b'z' | b'E' | b'0'..=b'9' | b'+' | b'-' | b'.')
        ) {
            self.at += 1;
        }
        let raw = &self.text[start..self.at];
        let valid = matches!(raw, "null" | "true" | "false")
            || (raw.starts_with(|c: char| c == '-' || c.is_ascii_digit())
                && raw.parse::<f64>().is_ok());
        valid.then_some(Node::Scalar(Cow::Borrowed(raw)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minifies_and_keeps_scalar_text() {
        let text = r#" { "a" : [1e+21, "\ud800x", true, null] , "b":{}, "a": [] , "c":-0.5 } "#;
        let node = Node::parse(text).unwrap();
        assert_eq!(node.to_text(), r#"{"a":[],"b":{},"c":-0.5}"#);
        let lone = Node::parse(r#""\ud800x\ud83d\ude00\n""#).unwrap();
        assert_eq!(lone.as_str().unwrap(), "\u{fffd}x😀\n");
        assert_eq!(lone.to_text(), r#""\ud800x\ud83d\ude00\n""#);
    }

    #[test]
    fn refuses_what_is_not_json() {
        for text in ["", "{", "[1,]", "{'a':1}", "nul", "1 2", "\"a"] {
            assert_eq!(Node::parse(text), None, "{text}");
        }
    }

    #[test]
    fn writes_strings_as_json_stringify_does() {
        assert_eq!(
            quote("a\u{1}\u{8}\t\"\\/\u{2028}é"),
            "\"a\\u0001\\b\\t\\\"\\\\/\u{2028}é\""
        );
    }
}
