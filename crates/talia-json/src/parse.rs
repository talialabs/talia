//! `JSON.parse`: what it accepts, what it returns, and what its `SyntaxError`
//! says (V8's words, positions counted in UTF-16 code units).

use serde_json::{Map, Number, Value};

use crate::number::MAX_EXACT;
use crate::scan::find_special;
use crate::ser::array_index;
use crate::utf16::{char_for_lone_surrogate, string_from_utf16, utf16_units};

/// The deepest nesting [`parse`] reads. `JSON.parse` has no such limit, but a
/// deeper [`Value`] would overflow a thread's stack when it is written or
/// dropped.
pub const MAX_DEPTH: usize = 1000;

/// The `SyntaxError` of a failed `JSON.parse`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct SyntaxError {
    message: String,
}

impl SyntaxError {
    /// The error's `message`.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// `JSON.parse(text)`.
///
/// Numbers are the doubles JavaScript reads: a whole one up to 2^53 is an
/// integer [`Number`] (so `1.0` and `1e3` are too), and one too large for a
/// double (`Infinity`) is `null`, as it would be written. Of duplicate keys the
/// last value wins, at the first one's place. Array-index keys come first.
///
/// # Errors
///
/// When `text` is not JSON, or nests deeper than [`MAX_DEPTH`].
pub fn parse(text: &str) -> Result<Value, SyntaxError> {
    Parser {
        text,
        bytes: text.as_bytes(),
        at: 0,
    }
    .document()
}

/// An array or object being read.
enum Open {
    Array(Vec<Value>),
    Object {
        map: Map<String, Value>,
        key: String,
        indexed: bool,
    },
}

enum Fail {
    /// The token at this byte was not expected.
    Token(usize),
    /// One of V8's messages that only give the position.
    At(&'static str, usize),
    Deep,
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn document(&mut self) -> Result<Value, SyntaxError> {
        self.value()
            .and_then(|value| {
                self.space();
                if self.at < self.bytes.len() {
                    Err(Fail::At(
                        "Unexpected non-whitespace character after JSON",
                        self.at,
                    ))
                } else {
                    Ok(value)
                }
            })
            .map_err(|fail| self.describe(&fail))
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    /// Eats `byte` after any space.
    fn eat(&mut self, byte: u8) -> bool {
        self.space();
        let found = self.peek() == Some(byte);
        if found {
            self.at += 1;
        }
        found
    }

    fn value(&mut self) -> Result<Value, Fail> {
        let mut open: Vec<Open> = Vec::new();
        loop {
            self.space();
            let mut value = match self.peek() {
                Some(b'{') => {
                    self.at += 1;
                    if self.eat(b'}') {
                        Value::Object(Map::new())
                    } else {
                        if open.len() >= MAX_DEPTH {
                            return Err(Fail::Deep);
                        }
                        let key = self.key("Expected property name or '}' in JSON")?;
                        open.push(Open::Object {
                            map: Map::new(),
                            key,
                            indexed: false,
                        });
                        continue;
                    }
                }
                Some(b'[') => {
                    self.at += 1;
                    if self.eat(b']') {
                        Value::Array(Vec::new())
                    } else {
                        if open.len() >= MAX_DEPTH {
                            return Err(Fail::Deep);
                        }
                        open.push(Open::Array(Vec::new()));
                        continue;
                    }
                }
                Some(b'"') => Value::String(self.string()?),
                Some(b'-' | b'0'..=b'9') => self.number()?,
                Some(b't') => self.literal("true", Value::Bool(true))?,
                Some(b'f') => self.literal("false", Value::Bool(false))?,
                Some(b'n') => self.literal("null", Value::Null)?,
                _ => return Err(Fail::Token(self.at)),
            };
            // Put the value into what holds it, closing all that ends here.
            loop {
                match open.pop() {
                    None => return Ok(value),
                    Some(Open::Array(mut items)) => {
                        items.push(value);
                        if self.eat(b',') {
                            open.push(Open::Array(items));
                            break;
                        }
                        if !self.eat(b']') {
                            return Err(Fail::At(
                                "Expected ',' or ']' after array element in JSON",
                                self.at,
                            ));
                        }
                        value = Value::Array(items);
                    }
                    Some(Open::Object {
                        mut map,
                        key,
                        mut indexed,
                    }) => {
                        indexed |= array_index(&key).is_some();
                        map.insert(key, value);
                        if self.eat(b',') {
                            let key = self.key("Expected double-quoted property name in JSON")?;
                            open.push(Open::Object { map, key, indexed });
                            break;
                        }
                        if !self.eat(b'}') {
                            return Err(Fail::At(
                                "Expected ',' or '}' after property value in JSON",
                                self.at,
                            ));
                        }
                        value = Value::Object(if indexed { ordered(map) } else { map });
                    }
                }
            }
        }
    }

    /// A key and its colon.
    fn key(&mut self, expected: &'static str) -> Result<String, Fail> {
        self.space();
        if self.peek() != Some(b'"') {
            return Err(Fail::At(expected, self.at));
        }
        let key = self.string()?;
        if !self.eat(b':') {
            return Err(Fail::At(
                "Expected ':' after property name in JSON",
                self.at,
            ));
        }
        Ok(key)
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, Fail> {
        for &expected in word.as_bytes() {
            if self.peek() != Some(expected) {
                return Err(Fail::Token(self.at));
            }
            self.at += 1;
        }
        Ok(value)
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<Value, Fail> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.at += 1;
                if self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                    return Err(Fail::Token(self.at));
                }
            }
            Some(b'1'..=b'9') => {
                self.digits();
            }
            _ => return Err(Fail::At("No number after minus sign in JSON", self.at)),
        }
        if self.peek() == Some(b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return Err(Fail::At("Unterminated fractional number in JSON", self.at));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(Fail::At(
                    "Exponent part is missing a number in JSON",
                    self.at,
                ));
            }
        }
        Ok(number_value(&self.text[start..self.at]))
    }

    /// Four hex digits at `at`, or the position of the first byte that is not
    /// one.
    fn hex4(&self, at: usize) -> Result<u16, usize> {
        let mut unit = 0;
        for offset in at..at + 4 {
            let digit = self
                .bytes
                .get(offset)
                .and_then(|&byte| char::from(byte).to_digit(16))
                .ok_or(offset.min(self.bytes.len()))?;
            unit = unit * 16 + digit;
        }
        u16::try_from(unit).map_err(|_| at)
    }

    /// The string whose opening quote is here.
    fn string(&mut self) -> Result<String, Fail> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let end = find_special(self.bytes, self.at, 0);
            let run = &self.text[self.at..end];
            self.at = end + 1;
            match self.bytes.get(end) {
                Some(b'"') if out.is_empty() => return Ok(run.to_owned()),
                Some(b'"') => {
                    out.push_str(run);
                    return Ok(out);
                }
                Some(b'\\') => out.push_str(run),
                Some(_) => {
                    return Err(Fail::At(
                        "Bad control character in string literal in JSON",
                        end,
                    ));
                }
                None => return Err(Fail::At("Unterminated string in JSON", end)),
            }
            let Some(&escape) = self.bytes.get(self.at) else {
                return Err(Fail::Token(self.at));
            };
            self.at += 1;
            out.push(match escape {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'b' => '\u{8}',
                b'f' => '\u{c}',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                b'u' => self.unicode_escape()?,
                // V8 takes a character beyond U+00FF for a token of its own.
                _ if escape >= 0xC4 => return Err(Fail::Token(self.at - 1)),
                _ => return Err(Fail::At("Bad escaped character in JSON", self.at - 1)),
            });
        }
    }

    /// The character of the `\u` escape whose digits are here.
    fn unicode_escape(&mut self) -> Result<char, Fail> {
        let bad = |at| Fail::At("Bad Unicode escape in JSON", at);
        let unit = self.hex4(self.at).map_err(bad)?;
        self.at += 4;
        if (0xD800..0xDC00).contains(&unit)
            && self.bytes.get(self.at..self.at + 2) == Some(br"\u")
            && let Ok(low @ 0xDC00..=0xDFFF) = self.hex4(self.at + 2)
            && let Some(Ok(pair)) = char::decode_utf16([unit, low]).next()
        {
            self.at += 6;
            return Ok(pair);
        }
        Ok(char_for_lone_surrogate(unit)
            .or_else(|| char::from_u32(unit.into()))
            .unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    fn describe(&self, fail: &Fail) -> SyntaxError {
        let message = match *fail {
            Fail::Deep => format!("JSON is nested more than {MAX_DEPTH} levels deep"),
            Fail::At(what, at) => self.positioned(what, at),
            Fail::Token(at) => match self.bytes.get(at) {
                None => "Unexpected end of JSON input".to_owned(),
                Some(b'-' | b'0'..=b'9') => self.positioned("Unexpected number in JSON", at),
                Some(b'"') => self.positioned("Unexpected string in JSON", at),
                Some(_) => self.unexpected_token(at),
            },
        };
        SyntaxError { message }
    }

    fn positioned(&self, what: &str, at: usize) -> String {
        let before = self.text.get(..at).unwrap_or(self.text);
        let (mut position, mut line, mut column, mut previous) = (0usize, 1usize, 1usize, 0);
        for unit in utf16_units(before) {
            position += 1;
            column += 1;
            if unit == u16::from(b'\r') || unit == u16::from(b'\n') {
                if !(unit == u16::from(b'\n') && previous == u16::from(b'\r')) {
                    line += 1;
                }
                column = 1;
            }
            previous = unit;
        }
        format!("{what} at position {position} (line {line} column {column})")
    }

    fn unexpected_token(&self, at: usize) -> String {
        /// How much of the text the message shows on each side of the token.
        const AROUND: usize = 10;
        if matches!(
            self.text,
            "NaN" | "Infinity" | "undefined" | "[object Object]"
        ) {
            return format!("\"{}\" is not valid JSON", self.text);
        }
        let units: Vec<u16> = utf16_units(self.text).collect();
        let at = utf16_units(self.text.get(..at).unwrap_or(self.text)).count();
        let token = string_from_utf16(units.get(at..=at).unwrap_or_default());
        let (before, start, end, after) = if units.len() <= 2 * AROUND {
            ("", 0, units.len(), "")
        } else if at < AROUND {
            ("", 0, at + AROUND, "...")
        } else if at + AROUND < units.len() {
            ("...", at - AROUND, at + AROUND, "...")
        } else {
            ("...", at - AROUND, units.len(), "")
        };
        let shown = string_from_utf16(units.get(start..end).unwrap_or_default());
        format!("Unexpected token '{token}', {before}\"{shown}\"{after} is not valid JSON")
    }
}

/// The object with its array-index keys first.
fn ordered(map: Map<String, Value>) -> Map<String, Value> {
    let mut entries: Vec<(String, Value)> = map.into_iter().collect();
    entries.sort_by_key(|(key, _)| array_index(key).map_or((1, 0), |index| (0, index)));
    entries.into_iter().collect()
}

/// The value of a number's text, which is valid JSON.
fn number_value(text: &str) -> Value {
    // Up to 15 digits is below 2^53.
    if text.len() <= 15
        && let Ok(integer) = text.parse::<i64>()
    {
        return Value::from(integer);
    }
    let Ok(float) = text.parse::<f64>() else {
        return Value::Null;
    };
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    if float.fract() == 0.0 && float.abs() <= MAX_EXACT as f64 {
        return Value::from(float as i64);
    }
    Number::from_f64(float).map_or(Value::Null, Value::Number)
}
