//! Codex's inline directives in an answer, as the web app writes them out before it reads the
//! Markdown (`renderCodexInlineDirectivesAsMarkdown`): a file citation is a link to the file, a
//! follow-up is its label. One in code or in a link, or one that says too little, stays as written.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use crate::code_path;

const CITATION: &str = "codex-file-citation";
const FOLLOW_UP: &str = "codex-followup";
/// How many labels may stand inside each other. A label is read by the function that reads the
/// text around it; what is deeper stays as written.
const LEVELS: usize = 128;

pub fn shown(words: &str) -> Cow<'_, str> {
    written(words, false)
}

/// The same for the screen. The web app names a cited file by its address, so a name such as
/// `[id].ts` is never read there; here it is, and `\[id\]` would be a formula. Its brackets are
/// written as character references.
pub fn drawn(words: &str) -> Cow<'_, str> {
    written(words, true)
}

fn written(words: &str, drawn: bool) -> Cow<'_, str> {
    let has = |name| words.contains(&format!(":{name}"));
    if !has(CITATION) && !has(FOLLOW_UP) {
        return Cow::Borrowed(words);
    }
    let mut written = String::with_capacity(words.len());
    let text = Text {
        words,
        code: code(words),
        closed: closed(words),
        drawn,
    };
    text.render(0..words.len(), LEVELS, &mut written);
    Cow::Owned(written)
}

/// A text, and what is known of it before it is read. A label's words are read as a part of it, so
/// that nothing is gone through again for each of its brackets.
struct Text<'a> {
    words: &'a str,
    /// Where the code is, in order.
    code: Vec<Range<usize>>,
    /// For each `[` and `(` that is closed, by its place, the place behind its other half.
    closed: HashMap<usize, usize>,
    drawn: bool,
}

impl Text<'_> {
    /// `levels`: how many labels inside each other are still read.
    fn render(&self, range: Range<usize>, levels: usize, written: &mut String) {
        let words = self.words;
        let (mut from, mut at) = (range.start, range.start);
        while at < range.end {
            let block = self.code.partition_point(|block| block.end <= at);
            if let Some(block) = self.code.get(block).filter(|block| block.contains(&at)) {
                at = block.end;
                continue;
            }
            let rest = &words[at..range.end];
            let Some(next) = rest.chars().next() else {
                break;
            };
            match next {
                '\\' => at += 1 + rest[1..].chars().next().map_or(0, char::len_utf8),
                // Nothing in a link's text or address is one.
                '[' => at = self.link(at, range.end).unwrap_or(at + 1),
                ':' => match self.directive(at, range.end) {
                    Some(found) if !split_by_a_table(words, at, &rest[..found.len]) => {
                        let said = found.said(&words[..at], self.drawn);
                        if said.is_none() {
                            at += found.colons;
                            continue;
                        }
                        written.push_str(&words[from..at]);
                        match said {
                            Some(Said::Label(label)) if levels > 0 => {
                                self.render(label, levels - 1, written);
                            }
                            Some(Said::Label(label)) => written.push_str(&words[label]),
                            Some(Said::Link(markdown)) => written.push_str(&markdown),
                            None => {}
                        }
                        at += found.len;
                        from = at;
                    }
                    _ => at += rest.len() - rest.trim_start_matches(':').len(),
                },
                _ => at += next.len_utf8(),
            }
        }
        written.push_str(&words[from.min(range.end)..range.end]);
    }

    /// Behind the bracket that closes the `open` at this place.
    fn closing(&self, at: usize, open: char, end: usize) -> Option<usize> {
        let close = *self.closed.get(&at)?;
        (close <= end && self.words[at..].starts_with(open)).then_some(close)
    }

    /// Behind the `[text](address)` at this place.
    fn link(&self, at: usize, end: usize) -> Option<usize> {
        let label = self.closing(at, '[', end)?;
        self.closing(label, '(', end)
    }

    /// The directive at this place.
    fn directive(&self, at: usize, end: usize) -> Option<Directive> {
        let rest = &self.words[at..end];
        let after = rest.trim_start_matches(':');
        let colons = rest.len() - after.len();
        let (citation, after) = match after.strip_prefix(CITATION) {
            Some(after) => (true, after),
            None => (false, after.strip_prefix(FOLLOW_UP)?),
        };
        let goes_on = |next: char| next.is_alphanumeric() || matches!(next, '-' | '_');
        if colons > 2 || after.starts_with(goes_on) {
            return None;
        }
        let mut len = rest.len() - after.len();
        let mut label = None;
        if let Some(close) = self.closing(at + len, '[', end) {
            label = Some(at + len + 1..close - 1);
            len = close - at;
        }
        let mut attributes = Vec::new();
        if let Some((found, used)) = attributes_of(&rest[len..]) {
            attributes = found;
            len += used;
        }
        let named = { label.clone() }.is_some_and(|label| !self.words[label].trim().is_empty());
        Some(Directive {
            colons,
            citation,
            label,
            attributes,
            len,
            named,
        })
    }
}

/// See [`Text::closed`]. A backslash takes the letter behind it out.
fn closed(words: &str) -> HashMap<usize, usize> {
    let mut closed = HashMap::new();
    let (mut square, mut round) = (Vec::new(), Vec::new());
    let mut letters = words.char_indices();
    while let Some((at, letter)) = letters.next() {
        match letter {
            '\\' => {
                letters.next();
            }
            '[' => square.push(at),
            '(' => round.push(at),
            ']' | ')' => {
                let open = if letter == ']' {
                    &mut square
                } else {
                    &mut round
                };
                closed.extend(open.pop().map(|open| (open, at + 1)));
            }
            _ => {}
        }
    }
    closed
}

/// A cell ends at a `|`, so a directive with one in a table's row is two halves of nothing.
fn split_by_a_table(words: &str, at: usize, directive: &str) -> bool {
    directive.contains('|') && {
        let line = words[..at].rfind('\n').map_or(0, |end| end + 1);
        words[line..].trim_start().starts_with('|')
    }
}

struct Directive {
    colons: usize,
    citation: bool,
    /// Where the label's words are.
    label: Option<Range<usize>>,
    attributes: Vec<(String, String)>,
    len: usize,
    /// The label itself, for whether it says anything.
    named: bool,
}

enum Said {
    Link(String),
    Label(Range<usize>),
}

impl Directive {
    fn attribute(&self, name: &str) -> Option<&str> {
        let found = { self.attributes.iter().rev() }.find(|(one, _)| one == name);
        found.map(|(_, value)| value.as_str())
    }

    /// `before`: the text up to it.
    fn said(&self, before: &str, drawn: bool) -> Option<Said> {
        // Two colons make a block of its own, so it begins its line.
        let begins_line = || {
            let line = before.rfind('\n').map_or(before, |end| &before[end + 1..]);
            line.trim_start_matches([' ', '>']).is_empty()
        };
        if self.colons == 2 && !begins_line() {
            return None;
        }
        if !self.citation {
            let prompt = self.attribute("prompt")?;
            let label = self.label.clone()?;
            return (self.named && !prompt.trim().is_empty()).then_some(Said::Label(label));
        }
        let path = self
            .attribute("path")
            .filter(|path| !path.trim().is_empty())?;
        let line = self.attribute("line_range_start").and_then(|value| {
            let number = value.trim().parse::<u64>().ok()?;
            (number > 0).then_some(number)
        });
        Some(Said::Link(citation(path, line, drawn)))
    }
}

type Attributes = Vec<(String, String)>;

/// The most attributes that are read, and the most letters of a name: far more than any has. A list
/// that is never closed would be gone through for each directive before its end.
const ATTRIBUTES: usize = 64;
const NAME: usize = 256;

/// `{name="value" …}` and the bytes it takes.
fn attributes_of(text: &str) -> Option<(Attributes, usize)> {
    let mut rest = text.strip_prefix('{')?;
    let mut found = Vec::new();
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix('}') {
            return Some((found, text.len() - after.len()));
        }
        let ends = |next: char| next.is_whitespace() || matches!(next, '=' | '}' | '"');
        let (end, _) = { rest.char_indices().take(NAME) }.find(|(_, next)| ends(*next))?;
        let (name, after) = rest.split_at(end);
        if name.is_empty() || found.len() >= ATTRIBUTES {
            return None;
        }
        let Some(value) = after.trim_start().strip_prefix('=') else {
            found.push((name.to_owned(), String::new()));
            rest = after;
            continue;
        };
        let value = value.trim_start();
        let quote = value
            .chars()
            .next()
            .filter(|next| matches!(next, '"' | '\''));
        let (value, after) = match quote {
            Some(quote) => value[1..].split_once(quote)?,
            None => {
                let ends = |next: char| {
                    next.is_whitespace()
                        || matches!(next, '"' | '\'' | '=' | '<' | '>' | '`' | '{' | '}')
                };
                value.split_at(value.find(ends)?)
            }
        };
        found.push((name.to_owned(), unescape(value)));
        rest = after;
    }
}

/// The character references a value may be written with.
fn unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The Markdown link to a cited file (`codexFileCitationMarkdown`).
fn citation(path: &str, line: Option<u64>, drawn: bool) -> String {
    let starts = |prefix: &str| {
        let head = path.get(..prefix.len());
        head.is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    let encoded = starts("file:/") || code_path::is_sandbox(path);
    let decoded = encoded.then(|| code_path::decode(path)).flatten();
    let destination = destination(path, decoded.is_some());
    let href = match line.filter(|_| !destination.contains('#')) {
        Some(line) => format!("{destination}#L{line}"),
        None => destination,
    };

    let normalized = decoded.as_deref().unwrap_or(path).replace('\\', "/");
    let normalized = normalized.trim_end_matches('/');
    let name = normalized.rsplit('/').next().unwrap_or_default();
    let name = [name, normalized, "File"]
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_default();

    let mut label = String::new();
    for next in name.chars() {
        match next {
            '\r' => label.push_str("&#13;"),
            '\n' => label.push_str("&#10;"),
            '[' if drawn => label.push_str("&#91;"),
            ']' if drawn => label.push_str("&#93;"),
            '\\' | '[' | ']' | '*' | '_' | '`' | '~' | '<' | '&' | '|' | '$' | '^' => {
                label.push('\\');
                label.push(next);
            }
            _ => label.push(next),
        }
    }
    format!("[{label}](<{}>)", address(&href))
}

fn web(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn destination(path: &str, encoded: bool) -> String {
    if web(path) {
        return path.to_owned();
    }
    let mut destination = if encoded {
        path.to_owned()
    } else {
        path.replace('%', "%25")
    };
    destination = destination.replace('#', "%23").replace('?', "%3F");
    destination = edges_encoded(&destination);
    let slash = |next: char| matches!(next, '/' | '\\');
    let share = path.strip_prefix("//").is_some_and(|rest| {
        let mut parts = rest.splitn(2, slash);
        let host = parts.next().unwrap_or_default();
        let folder = parts.next().unwrap_or_default();
        !host.is_empty() && !folder.is_empty() && !folder.starts_with(slash)
    });
    if share {
        return format!("\\\\{}", destination[2..].replace('/', "\\"));
    }
    let is_file = code_path::parse(&destination).is_some();
    if encoded || absolute_or_uri(path) {
        // A citation always names a file, so a path the link rules do not know is marked.
        let posix = destination.starts_with('/') && !destination.starts_with("//");
        return if posix && !is_file {
            format!("file://{destination}")
        } else {
            destination
        };
    }
    // A colon before the first slash reads as an address's scheme.
    let scheme = path
        .split('/')
        .next()
        .is_some_and(|head| head.contains(':'));
    if scheme || !is_file {
        format!("./{destination}")
    } else {
        destination
    }
}

fn absolute_or_uri(path: &str) -> bool {
    let drive = path.as_bytes().get(1) == Some(&b':')
        && path.starts_with(|next: char| next.is_ascii_alphabetic())
        && matches!(path.as_bytes().get(2), Some(b'/' | b'\\'));
    let uri = path.split_once("://").is_some_and(|(scheme, _)| {
        scheme.starts_with(|next: char| next.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|next| next.is_ascii_alphanumeric() || "+.-".contains(next))
    });
    drive
        || uri
        || path.starts_with(['/', '\\'])
        || path.to_ascii_lowercase().starts_with("file:/")
        || code_path::is_sandbox(path)
}

/// Spaces at either end, encoded.
fn edges_encoded(text: &str) -> String {
    let encode =
        |edge: &str| -> String { edge.bytes().map(|byte| format!("%{byte:02X}")).collect() };
    let inner = text.trim_start();
    let head = &text[..text.len() - inner.len()];
    let body = inner.trim_end();
    format!("{}{body}{}", encode(head), encode(&inner[body.len()..]))
}

/// A link's address between `<` and `>`.
fn address(href: &str) -> String {
    let href = href.replace('\\', "%5C");
    let mut written = String::with_capacity(href.len());
    for (at, next) in href.char_indices() {
        match next {
            // In a web address only one that would read as a character reference.
            '&' if web(&href) && !referred(&href[at + 1..]) => written.push('&'),
            '&' => written.push_str("%26"),
            '<' => written.push_str("%3C"),
            '>' => written.push_str("%3E"),
            '|' => written.push_str("%7C"),
            '\r' => written.push_str("%0D"),
            '\n' => written.push_str("%0A"),
            _ => written.push(next),
        }
    }
    written
}

fn referred(after: &str) -> bool {
    let after = after.strip_prefix('#').unwrap_or(after);
    let rest = after.trim_start_matches(|next: char| next.is_ascii_alphanumeric());
    rest.len() < after.len() && rest.starts_with(';')
}

/// Where the code is: fenced and indented blocks, and spans between backticks.
fn code(words: &str) -> Vec<Range<usize>> {
    let mut blocks = Vec::new();
    let mut fence: Option<(u8, usize, usize)> = None;
    let (mut at, mut blank) = (0, true);
    // The stretch of running text that spans may cross lines in.
    let mut running = 0;
    for line in words.split_inclusive('\n') {
        let inner = line.trim_start_matches([' ', '>']).trim_end();
        let mark = inner
            .bytes()
            .next()
            .filter(|mark| matches!(mark, b'`' | b'~'));
        let count = mark.map_or(0, |mark| {
            inner.bytes().take_while(|one| *one == mark).count()
        });
        let end = at + line.len();
        if let Some((open, length, from)) = fence {
            if mark == Some(open) && count >= length && count == inner.len() {
                blocks.push(from..end);
                fence = None;
                running = end;
            }
        } else if let Some(mark) = mark.filter(|_| count >= 3) {
            spans(words, running..at, &mut blocks);
            fence = Some((mark, count, at));
        } else if line.starts_with("    ") && blank && !inner.is_empty() {
            spans(words, running..at, &mut blocks);
            blocks.push(at..end);
            running = end;
            at = end;
            continue;
        } else if inner.is_empty() {
            spans(words, running..at, &mut blocks);
            running = end;
        }
        blank = inner.is_empty();
        at = end;
    }
    match fence {
        Some((_, _, from)) => blocks.push(from..words.len()),
        None => spans(words, running..words.len(), &mut blocks),
    }
    blocks
}

fn spans(words: &str, range: Range<usize>, all: &mut Vec<Range<usize>>) {
    let text = words.as_bytes();
    let run = |from: usize| {
        text[from..range.end]
            .iter()
            .take_while(|one| **one == b'`')
            .count()
    };
    let mut at = range.start;
    while at < range.end {
        match text[at] {
            b'\\' => at += 2,
            b'`' => {
                let length = run(at);
                let mut close = at + length;
                while close < range.end && run(close) != length {
                    close += run(close).max(1);
                }
                if close < range.end {
                    all.push(at..close + length);
                    at = close;
                }
                at += length;
            }
            _ => at += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    #[test]
    fn directives_are_written_out_as_the_web_app_writes_them() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/directives.json"))
                .expect("the expected file");
        let cases = cases.as_array().expect("cases");
        assert!(cases.len() > 30);
        for case in cases {
            let words = case["words"].as_str().expect("words");
            assert_eq!(
                super::shown(words),
                case["shown"].as_str().expect("shown"),
                "{words}"
            );
        }
    }

    /// Each of these took from two to twelve seconds when every bracket looked for its other half.
    /// With the time growing by the square, this many would take minutes.
    #[test]
    fn what_is_never_closed_is_gone_through_once() {
        let one = ":codex-followup[a]{prompt=\"x\"}";
        let forms = [
            (String::new(), ":codex-followup["),
            (String::new(), ":codex-followup{a "),
            (String::new(), ":codex-followup{a"),
            (one.to_owned(), "["),
            (one.to_owned(), "`b` "),
        ];
        for (before, open) in forms {
            let rest = open.repeat(1_000_000 / open.len());
            let shown = super::shown(&format!("{before}{rest}")).into_owned();
            let label = if before.is_empty() { "" } else { "a" };
            assert!(shown == format!("{label}{rest}"), "{open}");
        }
    }

    /// On as much stack as the smallest thread has.
    #[test]
    fn labels_inside_each_other_without_end_are_written_out() {
        let nested = |levels: usize| {
            let (open, close) = (":codex-followup[", "]{prompt=\"x\"}");
            format!(
                "before {}deep{} after",
                open.repeat(levels),
                close.repeat(levels)
            )
        };
        let reading = std::thread::Builder::new().stack_size(2 << 20);
        let reading = reading.spawn(move || {
            assert_eq!(super::shown(&nested(super::LEVELS)), "before deep after");
            // Of the rest only the levels that were read are gone.
            let rest = 100_000 - super::LEVELS - 1;
            assert!(super::shown(&nested(100_000)) == nested(rest));
        });
        reading.expect("started").join().expect("no overflow");
    }
}
