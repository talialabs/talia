//! A drop-down form field keeps its choice in the instruction: `\ffres`
//! indexes the `{\*\ffl entry}` groups (`rtfDropDownChoices`).

/// Word stores this until someone picks an entry; `\ffdefres` then shows.
const UNSET_CHOICE: f64 = 25.0;

enum Token<'s> {
    Open,
    Close,
    Control(&'s [u8], f64),
    /// A backslash before anything but a letter.
    Symbol(u8),
    Text,
}

pub(super) struct DropDowns<'s> {
    source: &'s [u8],
    at: usize,
    /// An instruction is scanned once, however many words it repeats.
    scanned_through: usize,
}

impl<'s> DropDowns<'s> {
    pub fn new(source: &'s [u8]) -> Self {
        Self {
            source,
            at: 0,
            scanned_through: 0,
        }
    }

    fn token(&mut self) -> Option<Token<'s>> {
        let source = self.source;
        loop {
            let byte = *source.get(self.at)?;
            self.at += 1;
            match byte {
                b'{' => return Some(Token::Open),
                b'}' => return Some(Token::Close),
                b'\r' | b'\n' | b' ' => {}
                b'\\' => {
                    let Some(&next) = source.get(self.at) else {
                        continue;
                    };
                    if !next.is_ascii_alphabetic() {
                        self.at += 1;
                        return Some(Token::Symbol(next));
                    }
                    let start = self.at;
                    while source.get(self.at).is_some_and(u8::is_ascii_alphabetic) {
                        self.at += 1;
                    }
                    let name = &source[start..self.at];
                    let mut end = self.at + usize::from(source.get(self.at) == Some(&b'-'));
                    let first = end;
                    while source.get(end).is_some_and(u8::is_ascii_digit) {
                        end += 1;
                    }
                    let mut value = None;
                    if end > first {
                        value = std::str::from_utf8(&source[self.at..end])
                            .ok()
                            .and_then(|it| it.parse::<f64>().ok());
                        self.at = end;
                    }
                    self.at += usize::from(source.get(self.at) == Some(&b' '));
                    if name == b"bin" {
                        // A length that does not fit ends the scan.
                        let length = value.unwrap_or(1.0);
                        let left = source.len().saturating_sub(self.at);
                        if length < 0.0 || length > left as f64 {
                            return None;
                        }
                        self.at += length as usize;
                    }
                    return Some(Token::Control(name, value.unwrap_or(f64::NAN)));
                }
                _ => {
                    while source
                        .get(self.at)
                        .is_some_and(|it| !b"{}\\\r\n ".contains(it))
                    {
                        self.at += 1;
                    }
                    return Some(Token::Text);
                }
            }
        }
    }

    /// Whether the starred destination from here prints: a character style's
    /// run or a shape's text box.
    fn kept_starred(&self) -> bool {
        let mut at = self.at;
        while matches!(self.source.get(at), Some(b'\r' | b'\n')) {
            at += 1;
        }
        let rest = self.source.get(at..).unwrap_or_default();
        let style = rest.len() > 3
            && rest[..3].eq_ignore_ascii_case(b"\\cs")
            && matches!(&rest[3..], [b'0'..=b'9', ..] | [b'-', b'0'..=b'9', ..]);
        let shape = rest.len() >= 8
            && rest[..8].eq_ignore_ascii_case(b"\\shpinst")
            && !rest.get(8).is_some_and(u8::is_ascii_alphabetic);
        style || shape
    }

    /// Given the offset after a `\fldinst` word, the offset after the chosen
    /// entry's `\ffl` word, unless the field caches result text to show.
    pub fn choice(&mut self, instruction: usize) -> Option<usize> {
        if instruction < self.scanned_through {
            return None;
        }
        self.at = instruction;
        self.scanned_through = self.source.len();
        let mut entries = Vec::new();
        let mut chosen = None;
        let mut by_default = 0.0;
        let mut depth = 1_i64;
        while depth > 0 {
            let Some(token) = self.token() else {
                break;
            };
            match token {
                Token::Open => depth += 1,
                Token::Close => depth -= 1,
                Token::Control(b"ffl", _) => entries.push(self.at),
                Token::Control(b"ffres", value) => chosen = Some(value),
                Token::Control(b"ffdefres", value) => by_default = value,
                _ => {}
            }
        }
        if depth > 0 {
            return None;
        }
        self.scanned_through = self.at;
        let index = match chosen {
            Some(chosen) if chosen != UNSET_CHOICE => chosen,
            _ => by_default,
        };
        let entry = (index.fract() == 0.0 && index >= 0.0)
            .then(|| entries.get(index as usize).copied())
            .flatten()?;
        // Text in the rest of the field is its result, unless it sits in an
        // ignorable destination. A nested field stops the scan.
        let mut ignored_from = None;
        while depth >= 0 {
            let Some(token) = self.token() else {
                break;
            };
            match token {
                Token::Open => depth += 1,
                Token::Close => {
                    depth -= 1;
                    if depth < ignored_from.unwrap_or(0) {
                        ignored_from = None;
                    }
                }
                Token::Symbol(b'*') => {
                    if !self.kept_starred() {
                        ignored_from.get_or_insert(depth);
                    }
                }
                Token::Control(b"fldinst", _) => return None,
                Token::Control(name, _) => {
                    let shows = name == b"u" || named_character(name);
                    if ignored_from.is_none() && shows {
                        return None;
                    }
                }
                Token::Symbol(_) | Token::Text => {
                    if ignored_from.is_none() {
                        return None;
                    }
                }
            }
        }
        (depth < 0).then_some(entry)
    }
}

fn named_character(name: &[u8]) -> bool {
    matches!(
        name,
        b"endash"
            | b"emdash"
            | b"bullet"
            | b"lquote"
            | b"rquote"
            | b"ldblquote"
            | b"rdblquote"
            | b"enspace"
            | b"emspace"
    )
}
