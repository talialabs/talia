//! `markdownLinkDestinationScanner`: finds `(address "title")` after a link's
//! label. Offsets are bytes; everything it looks for is ASCII.

pub(super) struct Destination {
    pub(super) href_start: usize,
    pub(super) href_end: usize,
    pub(super) end: usize,
}

/// Finds the next delimiter at or after an offset, remembering the last run so
/// that repeated asks inside it cost nothing.
struct RunEnd {
    delimiter: Delimiter,
    start: usize,
    end: Option<usize>,
}

#[derive(Clone, Copy)]
enum Delimiter {
    /// `[^ \t\r\n\f\v]|\n[ \t\r]*\n`
    NotSpace,
    /// `\\[\\<>]|[<>\r\n]`
    Angle,
    /// `\\[\\"]|"|\n[ \t\r]*\n`
    DoubleQuote,
    /// `\\[\\']|'|\n[ \t\r]*\n`
    SingleQuote,
    /// `\\[\\()]|[()]|\n[ \t\r]*\n`
    Parenthesis,
}

fn blank_line(bytes: &[u8], at: usize) -> bool {
    bytes[at] == b'\n'
        && bytes[at + 1..]
            .iter()
            .find(|byte| !matches!(byte, b' ' | b'\t' | b'\r'))
            == Some(&b'\n')
}

impl Delimiter {
    /// The first match at or after `from` that is not an escape pair.
    fn find(self, bytes: &[u8], from: usize) -> usize {
        let mut at = from;
        while at < bytes.len() {
            let byte = bytes[at];
            let next = bytes.get(at + 1).copied();
            let (escape, hit): (&[u8], bool) = match self {
                Delimiter::NotSpace => (
                    b"",
                    !matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c)
                        || blank_line(bytes, at),
                ),
                Delimiter::Angle => (b"\\<>", matches!(byte, b'<' | b'>' | b'\r' | b'\n')),
                Delimiter::DoubleQuote => (b"\\\"", byte == b'"' || blank_line(bytes, at)),
                Delimiter::SingleQuote => (b"\\'", byte == b'\'' || blank_line(bytes, at)),
                Delimiter::Parenthesis => (
                    b"\\()",
                    matches!(byte, b'(' | b')') || blank_line(bytes, at),
                ),
            };
            if byte == b'\\' && next.is_some_and(|next| escape.contains(&next)) {
                at += 2;
                continue;
            }
            if hit {
                return at;
            }
            at += 1;
        }
        bytes.len()
    }
}

impl RunEnd {
    fn new(delimiter: Delimiter) -> Self {
        RunEnd {
            delimiter,
            start: 0,
            end: None,
        }
    }

    fn after(&mut self, bytes: &[u8], start: usize) -> usize {
        if let Some(end) = self.end
            && start >= self.start
            && start <= end
        {
            return end;
        }
        let end = self.delimiter.find(bytes, start.min(bytes.len()));
        self.start = start;
        self.end = Some(end);
        end
    }
}

/// What may follow an address: space, then `)` or a title and `)`.
struct Tail {
    whitespace: RunEnd,
    double_quote: RunEnd,
    single_quote: RunEnd,
    parenthesis: RunEnd,
    title_whitespace: RunEnd,
}

impl Tail {
    fn new() -> Self {
        Tail {
            whitespace: RunEnd::new(Delimiter::NotSpace),
            double_quote: RunEnd::new(Delimiter::DoubleQuote),
            single_quote: RunEnd::new(Delimiter::SingleQuote),
            parenthesis: RunEnd::new(Delimiter::Parenthesis),
            title_whitespace: RunEnd::new(Delimiter::NotSpace),
        }
    }

    fn after(&mut self, bytes: &[u8], start: usize) -> Option<usize> {
        let end = self.whitespace.after(bytes, start);
        let quote = *bytes.get(end)?;
        if quote == b')' {
            return Some(end + 1);
        }
        if end == start {
            return None;
        }
        let (title, closer) = match quote {
            b'"' => (&mut self.double_quote, b'"'),
            b'\'' => (&mut self.single_quote, b'\''),
            b'(' => (&mut self.parenthesis, b')'),
            _ => return None,
        };
        let quote_end = title.after(bytes, end + 1);
        if bytes.get(quote_end) != Some(&closer) {
            return None;
        }
        let close = self.title_whitespace.after(bytes, quote_end + 1);
        (bytes.get(close) == Some(&b')')).then_some(close + 1)
    }
}

/// micromark's own nesting limit.
const MAX_PARENTHESIS_DEPTH: usize = 32;

fn bare_destination_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    let mut depth = 0;
    loop {
        while at < bytes.len() && !matches!(bytes[at], 0x01..=0x20 | 0x7f | b'(' | b')' | b'\\') {
            at += 1;
        }
        match bytes.get(at) {
            Some(b'\\') => {
                let pair = matches!(bytes.get(at + 1), Some(b'(' | b')' | b'\\'));
                at += if pair { 2 } else { 1 };
            }
            Some(b'(') => {
                if depth == MAX_PARENTHESIS_DEPTH {
                    return None;
                }
                depth += 1;
                at += 1;
            }
            Some(b')') if depth > 0 => {
                depth -= 1;
                at += 1;
            }
            _ => return (depth == 0).then_some(at.min(bytes.len())),
        }
    }
}

pub(super) struct DestinationScanner {
    whitespace: RunEnd,
    angle: RunEnd,
    // Separate caches keep scans moving forward when angle destinations fall
    // back to bare ones.
    angle_tail: Tail,
    bare_tail: Tail,
}

impl DestinationScanner {
    pub(super) fn new() -> Self {
        DestinationScanner {
            whitespace: RunEnd::new(Delimiter::NotSpace),
            angle: RunEnd::new(Delimiter::Angle),
            angle_tail: Tail::new(),
            bare_tail: Tail::new(),
        }
    }

    /// The destination that opens at `start`, which must be a `(`.
    pub(super) fn scan(&mut self, text: &str, start: usize) -> Option<Destination> {
        let bytes = text.as_bytes();
        if bytes.get(start) != Some(&b'(') {
            return None;
        }
        let href_start = self.whitespace.after(bytes, start + 1);
        if bytes.get(href_start) == Some(&b'<') {
            let href_end = self.angle.after(bytes, href_start + 1);
            if href_end > href_start + 1
                && bytes.get(href_end) == Some(&b'>')
                && let Some(end) = self.angle_tail.after(bytes, href_end + 1)
            {
                return Some(Destination {
                    href_start: href_start + 1,
                    href_end,
                    end,
                });
            }
        }
        let href_end = bare_destination_end(bytes, href_start)?;
        let end = self.bare_tail.after(bytes, href_end)?;
        Some(Destination {
            href_start,
            href_end,
            end,
        })
    }
}
