//! A strict XML 1.0 reader that accepts and refuses what `saxes` 6 does as
//! upstream uses it: no namespaces, no DTD processing (a declared entity is
//! as unknown as any other), nothing is fetched.

use indexmap::IndexMap;

use crate::stop::{Cancel, Flow, Stop};

/// The attributes of a tag by their written names, in order.
pub(crate) type Attributes = IndexMap<String, String>;

pub(crate) trait Handler {
    fn open(&mut self, name: &str, attributes: Attributes) -> Flow;
    fn close(&mut self) -> Flow;
    /// A run of character data, or the content of a CDATA section.
    fn text(&mut self, text: &str) -> Flow;
    /// A named entity other than XML's five.
    fn entity(&self, name: &str) -> Option<&'static str>;
}

/// More than this on one element is no document.
const MAX_ATTRIBUTES: usize = 100_000;
const BAD: Stop = Stop::Invalid("XML is not well formed");

fn is_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

fn check_chars(text: &str) -> Flow {
    if text.chars().all(is_char) {
        Ok(())
    } else {
        Err(BAD)
    }
}

fn is_name_start(c: char) -> bool {
    matches!(c, ':' | 'A'..='Z' | '_' | 'a'..='z'
        | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}'
        | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}'
        | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}'
        | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
}

fn is_name(c: char) -> bool {
    is_name_start(c)
        || matches!(c, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

struct Scanner<'a, 'h> {
    source: &'a str,
    at: usize,
    /// The written names of the open elements.
    open: Vec<&'a str>,
    saw_root: bool,
    closed_root: bool,
    doctype: bool,
    /// Character data not yet given to the handler.
    text: String,
    handler: &'h mut dyn Handler,
    cancel: &'h Cancel,
}

/// Line ends become `\n`.
fn push_lines(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(at) = rest.find('\r') {
        out.push_str(&rest[..at]);
        out.push('\n');
        rest = &rest[at + 1..];
        rest = rest.strip_prefix('\n').unwrap_or(rest);
    }
    out.push_str(rest);
}

impl<'a> Scanner<'a, '_> {
    fn rest(&self) -> &'a str {
        &self.source[self.at..]
    }

    fn peek(&self) -> Option<u8> {
        self.source.as_bytes().get(self.at).copied()
    }

    fn eat(&mut self, prefix: &str) -> bool {
        let found = self.rest().starts_with(prefix);
        if found {
            self.at += prefix.len();
        }
        found
    }

    fn expect(&mut self, prefix: &str) -> Flow {
        if self.eat(prefix) { Ok(()) } else { Err(BAD) }
    }

    fn spaces(&mut self) -> bool {
        let start = self.at;
        while self.peek().is_some_and(is_space) {
            self.at += 1;
        }
        self.at > start
    }

    /// What comes before `end`, which is consumed.
    fn until(&mut self, end: &str) -> Flow<&'a str> {
        let found = self.rest().find(end).ok_or(BAD)?;
        let content = &self.rest()[..found];
        check_chars(content)?;
        self.at += found + end.len();
        Ok(content)
    }

    fn name(&mut self) -> Flow<&'a str> {
        let rest = self.rest();
        let mut end = 0;
        for c in rest.chars() {
            if !(if end == 0 {
                is_name_start(c)
            } else {
                is_name(c)
            }) {
                break;
            }
            end += c.len_utf8();
        }
        if end == 0 {
            return Err(BAD);
        }
        self.at += end;
        Ok(&rest[..end])
    }

    /// After a `&`.
    fn reference(&mut self) -> Flow<String> {
        let end = self.rest().find(';').ok_or(BAD)?;
        let entity = &self.rest()[..end];
        self.at += end + 1;
        if let Some(number) = entity.strip_prefix('#') {
            let (digits, radix) = match number.strip_prefix('x') {
                Some(hex) => (hex, 16),
                None => (number, 10),
            };
            if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
                return Err(BAD);
            }
            return u32::from_str_radix(digits, radix)
                .ok()
                .and_then(char::from_u32)
                .filter(|c| is_char(*c))
                .map(String::from)
                .ok_or(BAD);
        }
        match entity {
            "amp" => Ok("&".to_owned()),
            "lt" => Ok("<".to_owned()),
            "gt" => Ok(">".to_owned()),
            "quot" => Ok("\"".to_owned()),
            "apos" => Ok("'".to_owned()),
            _ => self.handler.entity(entity).map(str::to_owned).ok_or(BAD),
        }
    }

    fn flush(&mut self) -> Flow {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.handler.text(&text)?;
            self.text = text;
            self.text.clear();
        }
        Ok(())
    }

    fn in_root(&self) -> bool {
        self.saw_root && !self.closed_root
    }

    /// Character data up to the next markup or reference.
    fn characters(&mut self) -> Flow {
        let rest = self.rest();
        let end = rest.find(['<', '&']).unwrap_or(rest.len());
        let run = &rest[..end];
        check_chars(run)?;
        if self.in_root() {
            if run.contains("]]>") {
                return Err(BAD);
            }
        } else if !run.bytes().all(is_space) {
            return Err(BAD);
        }
        push_lines(&mut self.text, run);
        self.at += end;
        Ok(())
    }

    fn attribute_value(&mut self) -> Flow<String> {
        let quote = match self.peek() {
            Some(b'"') => '"',
            Some(b'\'') => '\'',
            _ => return Err(BAD),
        };
        self.at += 1;
        let mut value = String::new();
        loop {
            let rest = self.rest();
            let end = rest.find([quote, '&', '<', '\t', '\n', '\r']).ok_or(BAD)?;
            check_chars(&rest[..end])?;
            value.push_str(&rest[..end]);
            self.at += end + 1;
            match rest.as_bytes()[end] {
                b'&' => value.push_str(&self.reference()?),
                b'<' => return Err(BAD),
                b'\r' => {
                    self.eat("\n");
                    value.push(' ');
                }
                b'\t' | b'\n' => value.push(' '),
                _ => return Ok(value),
            }
        }
    }

    fn open_tag(&mut self) -> Flow {
        let name = self.name()?;
        if self.closed_root {
            return Err(BAD);
        }
        self.saw_root = true;
        let mut attributes = Attributes::new();
        loop {
            self.cancel.check()?;
            let spaced = self.spaces();
            if self.eat(">") {
                self.open.push(name);
                return self.handler.open(name, attributes);
            }
            if self.eat("/>") {
                self.open.push(name);
                self.handler.open(name, attributes)?;
                return self.close(name);
            }
            if !spaced {
                return Err(BAD);
            }
            let key = self.name()?;
            self.spaces();
            self.expect("=")?;
            self.spaces();
            let value = self.attribute_value()?;
            if attributes.insert(key.to_owned(), value).is_some() {
                return Err(BAD);
            }
            // One element's attributes are held before the tree can count them.
            if attributes.len() > MAX_ATTRIBUTES {
                return Err(Stop::NodeLimit);
            }
        }
    }

    fn close(&mut self, name: &str) -> Flow {
        if self.open.pop() != Some(name) {
            return Err(BAD);
        }
        self.closed_root = self.open.is_empty();
        self.handler.close()
    }

    fn doctype(&mut self) -> Flow {
        if self.doctype || self.saw_root {
            return Err(BAD);
        }
        let mut subset = false;
        loop {
            let c = self.rest().chars().next().ok_or(BAD)?;
            if !is_char(c) {
                return Err(BAD);
            }
            if subset && self.eat("<!--") {
                self.until("--")?;
                // As saxes does, anything may follow inside a DTD.
                continue;
            }
            if subset && self.eat("<?") {
                self.until("?>")?;
                continue;
            }
            self.at += c.len_utf8();
            match c {
                '"' | '\'' => {
                    self.until(if c == '"' { "\"" } else { "'" })?;
                }
                '[' => subset = true,
                ']' => subset = false,
                '>' if !subset => {
                    self.doctype = true;
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    /// After `<?`.
    fn instruction(&mut self) -> Flow {
        let target = self.name()?;
        if !matches!(self.peek(), Some(b'?')) && !self.peek().is_some_and(is_space) {
            return Err(BAD);
        }
        if target.eq_ignore_ascii_case("xml") {
            return Err(BAD);
        }
        self.until("?>")?;
        Ok(())
    }

    /// `<?xml …?>` at the very start.
    fn declaration(&mut self) -> Flow {
        let after = self.rest().strip_prefix("<?xml");
        if !after.is_some_and(|rest| {
            rest.bytes()
                .next()
                .is_some_and(|byte| is_space(byte) || byte == b'?')
        }) {
            return Ok(());
        }
        self.at += 5;
        let mut expected: &[&str] = &["version", "encoding", "standalone"];
        loop {
            let spaced = self.spaces();
            if self.eat("?>") {
                break;
            }
            if !spaced {
                return Err(BAD);
            }
            let name = self.name()?;
            let place = expected.iter().position(|it| *it == name).ok_or(BAD)?;
            // The version comes first and cannot be left out.
            if expected.len() == 3 && place != 0 {
                return Err(BAD);
            }
            expected = &expected[place + 1..];
            self.spaces();
            self.expect("=")?;
            self.spaces();
            let quote = match self.peek() {
                Some(b'"') => "\"",
                Some(b'\'') => "'",
                _ => return Err(BAD),
            };
            self.at += 1;
            let value = self.until(quote)?;
            let good = match name {
                "version" => value.strip_prefix("1.").is_some_and(|minor| {
                    !minor.is_empty() && minor.bytes().all(|b| b.is_ascii_digit())
                }),
                "encoding" => {
                    value.starts_with(|c: char| c.is_ascii_alphabetic())
                        && value
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
                }
                _ => value == "yes" || value == "no",
            };
            if !good {
                return Err(BAD);
            }
        }
        if expected.len() == 3 {
            return Err(BAD);
        }
        Ok(())
    }

    fn run(&mut self) -> Flow {
        self.declaration()?;
        // Space before anything else is skipped, not reported.
        if self.at == 0 {
            self.spaces();
        }
        while self.at < self.source.len() {
            self.cancel.check()?;
            if self.eat("&") {
                if !self.in_root() {
                    return Err(BAD);
                }
                let value = self.reference()?;
                self.text.push_str(&value);
                continue;
            }
            if !self.rest().starts_with('<') {
                self.characters()?;
                continue;
            }
            self.flush()?;
            self.at += 1;
            if self.eat("/") {
                let name = self.name()?;
                self.spaces();
                self.expect(">")?;
                self.close(name)?;
            } else if self.eat("!--") {
                self.until("--")?;
                self.expect(">")?;
            } else if self.eat("![CDATA[") {
                if !self.in_root() {
                    return Err(BAD);
                }
                let content = self.until("]]>")?;
                let mut normalized = String::with_capacity(content.len());
                push_lines(&mut normalized, content);
                self.handler.text(&normalized)?;
            } else if self.eat("!DOCTYPE") {
                self.doctype()?;
            } else if self.eat("?") {
                self.instruction()?;
            } else {
                self.open_tag()?;
            }
        }
        if !self.saw_root || !self.open.is_empty() {
            return Err(BAD);
        }
        self.flush()
    }
}

pub(crate) fn parse(source: &str, handler: &mut dyn Handler, cancel: &Cancel) -> Flow {
    Scanner {
        source: source.strip_prefix('\u{feff}').unwrap_or(source),
        at: 0,
        open: Vec::new(),
        saw_root: false,
        closed_root: false,
        doctype: false,
        text: String::new(),
        handler,
        cancel,
    }
    .run()
}
