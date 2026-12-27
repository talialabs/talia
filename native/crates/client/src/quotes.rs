//! A part of an answer quoted into the next message (`shared/assistantCitations.ts`). The words of
//! a message carry it as a link, which the app shows as a chip in the message field and as a card in
//! the sent message, and which the server writes out for the agent.

use std::collections::BTreeSet;
use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};

mod stream;

pub(crate) use stream::in_code;
pub use stream::{Part, blocks, opening, selected};

/// The longest text that can be quoted, and the longest comment on it, in UTF-16 units.
pub const LONGEST: usize = 8_000;
/// How much of what stands around a quote goes with it, to find it again.
const AROUND: usize = 32;
/// How long a quote's chip is.
const LABEL: usize = 64;
const LONGEST_ID: usize = 4_096;
const HEAD: &str = "t3-citation://v1/";
const OPEN: &str = "[Assistant quote](";
/// `MAX_CITATION_HREF_LENGTH`.
const LONGEST_LINK: usize = 9 * (2 * LONGEST + 3 * LONGEST_ID + 2 * AROUND) + 1_000;

/// Which text of an answer is meant. Positions are UTF-16 units of the answer as read, each run of
/// white space counted as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    pub text: String,
    pub start: usize,
    pub end: usize,
    pub prefix: String,
    pub suffix: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub environment: String,
    pub thread: String,
    pub message: String,
    pub selector: Selector,
    /// What the user wrote about it.
    pub comment: Option<String>,
}

/// A quote's link in a message, at these bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub range: Range<usize>,
    pub quote: Quote,
}

/// What JavaScript's `\s` matches.
pub(crate) fn space(letter: char) -> bool {
    matches!(
        letter,
        '\t'..='\r'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// Every run of white space as one blank.
fn folded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for letter in text.chars() {
        if !space(letter) {
            out.push(letter);
        } else if !blank {
            out.push(' ');
        }
        blank = space(letter);
    }
    out
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The byte at which `units` UTF-16 units are over, rounded up past a letter they would split.
fn byte_up(text: &str, units: usize) -> usize {
    let mut counted = 0;
    for (at, letter) in text.char_indices() {
        if counted >= units {
            return at;
        }
        counted += letter.len_utf16();
    }
    text.len()
}

/// The same rounded down.
fn byte_down(text: &str, units: usize) -> usize {
    let mut counted = 0;
    for (at, letter) in text.char_indices() {
        counted += letter.len_utf16();
        if counted > units {
            return at;
        }
    }
    text.len()
}

/// The selector of the bytes `from..to` of `text` (`createAssistantTextSelector`). None when
/// there is nothing but white space.
#[must_use]
pub fn selector(text: &str, from: usize, to: usize) -> Option<Selector> {
    let quote = text.get(from..to)?;
    if quote.chars().all(space) {
        return None;
    }
    let all = folded(text);
    let mut start = units(&folded(&text[..from]));
    let before = text[..from].chars().next_back();
    if before.is_some_and(space) && quote.chars().next().is_some_and(space) {
        start -= 1;
    }
    let end = units(&folded(&text[..to]));
    let prefix = byte_up(&all, start.saturating_sub(AROUND));
    let suffix = byte_down(&all, end + AROUND);
    Some(Selector {
        text: quote.to_owned(),
        start,
        end,
        prefix: all[prefix..byte_down(&all, start)].to_owned(),
        suffix: all[byte_down(&all, end)..suffix].to_owned(),
    })
}

/// `encodeURIComponent`, and also `!'()*`.
fn path(value: &str, out: &mut String) {
    encode(value, out, b"-_.~", false);
}

fn encode(value: &str, out: &mut String, kept: &[u8], plus: bool) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || kept.contains(&byte) {
            out.push(char::from(byte));
        } else if plus && byte == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
}

/// Percent decoding. `form` is how `URLSearchParams` reads: `+` is a blank and a `%` that says
/// nothing stays.
fn decoded(value: &str, form: bool) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        let hex = |at: usize| char::from(*rest.get(at)?).to_digit(16);
        match (byte, hex(0), hex(1)) {
            (b'%', Some(high), Some(low)) => {
                bytes.push(u8::try_from(high * 16 + low).unwrap_or_default());
                rest = &rest[2..];
            }
            (b'%', ..) if !form => return None,
            (b'+', ..) if form => bytes.push(b' '),
            _ => bytes.push(byte),
        }
    }
    match String::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(broken) => form.then(|| String::from_utf8_lossy(broken.as_bytes()).into_owned()),
    }
}

/// The quote of a link's address (`parseAssistantCitationHref`).
#[must_use]
pub fn parse(href: &str) -> Option<Quote> {
    let rest = href.strip_prefix(HEAD)?;
    if units(href) > LONGEST_LINK || rest.contains('#') {
        return None;
    }
    let (names, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut names = names.split('/');
    let id = |name: &str| {
        let id = decoded(name, false)?;
        let id = id.trim_matches(space);
        (!id.is_empty() && units(id) <= LONGEST_ID).then(|| id.to_owned())
    };
    let (environment, thread, message) = (names.next()?, names.next()?, names.next()?);
    if names.next().is_some() {
        return None;
    }
    let mut pairs = Vec::new();
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        pairs.push((decoded(name, true)?, decoded(value, true)?));
    }
    let value = |wanted: &str| {
        let mut found = pairs.iter().filter(|(name, _)| name == wanted);
        let value = found.next()?;
        found.next().is_none().then_some(value.1.as_str())
    };
    let comment = pairs.iter().find(|(name, _)| name == "comment");
    let comment = comment.map(|(_, value)| value.clone());
    if pairs.len() != 5 + usize::from(comment.is_some()) {
        return None;
    }
    let number = |wanted: &str| {
        let digits = value(wanted)?;
        let plain = (1..=16).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        let number: u64 = plain.then(|| digits.parse().ok()).flatten()?;
        (number < (1 << 53))
            .then(|| usize::try_from(number).ok())
            .flatten()
    };
    let (start, end) = (number("start")?, number("end")?);
    let text = value("text")?;
    let (prefix, suffix) = (value("prefix")?, value("suffix")?);
    let fits = text.chars().any(|letter| !space(letter))
        && units(text) <= LONGEST
        && units(prefix) <= AROUND
        && units(suffix) <= AROUND
        && comment.as_deref().is_none_or(|one| units(one) <= LONGEST)
        && end > start;
    fits.then_some(())?;
    Some(Quote {
        environment: id(environment)?,
        thread: id(thread)?,
        message: id(message)?,
        selector: Selector {
            text: text.to_owned(),
            start,
            end,
            prefix: prefix.to_owned(),
            suffix: suffix.to_owned(),
        },
        comment,
    })
}

/// The quotes of an answer that are links of its Markdown and stand outside a table: a card
/// can stand in their place. In code a link is only letters.
#[must_use]
pub fn linked(text: &str) -> Vec<Found> {
    let mut found = collect(text);
    if found.is_empty() {
        return found;
    }
    let mut tables = 0usize;
    let mut links = BTreeSet::new();
    for (event, range) in Parser::new_ext(text, Options::ENABLE_TABLES).into_offset_iter() {
        match event {
            Event::Start(Tag::Table(_)) => tables += 1,
            Event::End(TagEnd::Table) => tables -= 1,
            Event::Start(Tag::Link { .. }) if tables == 0 => {
                links.insert(range.start);
            }
            _ => {}
        }
    }
    found.retain(|one| links.contains(&one.range.start));
    found
}

/// The quotes written in a message (`collectAssistantCitations`).
#[must_use]
pub fn collect(text: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(OPEN) {
        let start = from + at;
        let link = start + OPEN.len();
        let rest = &text[link..];
        let end = rest.find(|letter: char| space(letter) || letter == ')');
        let end = end.filter(|&end| {
            rest[end..].starts_with(')')
                && rest.starts_with(HEAD)
                && end > HEAD.len()
                && units(&rest[..end]) <= LONGEST_LINK
        });
        let Some(end) = end else {
            from = start + 1;
            continue;
        };
        from = link + end + 1;
        if let Some(quote) = parse(&rest[..end]) {
            found.push(Found {
                range: start..from,
                quote,
            });
        }
    }
    found
}

/// The message as a person reads it: each link as what it quotes (`assistantCitationsToPlainText`).
#[must_use]
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for Found { range, quote } in collect(text) {
        out.push_str(&text[at..range.start]);
        out.push_str(&quote.selector.text);
        if let Some(comment) = &quote.comment {
            out.push_str("\nComment: ");
            out.push_str(comment);
        }
        at = range.end;
    }
    out.push_str(&text[at..]);
    out
}

/// A link to something the words have beside them, such as a comment on a diff
/// (`collectComposerContextReferences`): `[label](t3-context://v1/<kind>/<id>)`.
#[derive(Debug, PartialEq, Eq)]
pub struct ContextLink<'a> {
    pub range: Range<usize>,
    pub label: &'a str,
    pub kind: &'a str,
    pub id: &'a str,
}

impl ContextLink<'_> {
    /// What its chip says (`sanitizeComposerContextLabel`).
    #[must_use]
    pub fn name(&self) -> String {
        let words: Vec<&str> = { self.label.split(|c| space(c) || c == '\\') }
            .filter(|word| !word.is_empty())
            .collect();
        if words.is_empty() {
            self.kind.to_owned()
        } else {
            words.join(" ")
        }
    }
}

/// The context links of a text, without those in a closed block of code.
#[must_use]
pub fn context_links(text: &str) -> Vec<ContextLink<'_>> {
    const HREF: &str = "](t3-context://v1/";
    let kind_of = |kind: &str| {
        let mut bytes = kind.bytes();
        bytes.next().is_some_and(|one| one.is_ascii_lowercase())
            && kind.len() <= 40
            && bytes.all(|one| one.is_ascii_lowercase() || one.is_ascii_digit() || one == b'-')
    };
    let id_of = |id: &str| {
        let fits = |one: u8| one.is_ascii_alphanumeric() || one == b'_' || one == b'-';
        !id.is_empty() && id.len() <= 128 && id.bytes().all(fits)
    };
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(HREF) {
        let close = from + at;
        from = close + HREF.len();
        let before = &text[..close];
        let open = before.rfind(['[', ']', '\n']);
        let Some(open) = open.filter(|&open| before[open..].starts_with('[')) else {
            continue;
        };
        let label = &before[open + 1..];
        let rest = &text[from..];
        let end = rest.find(|letter: char| space(letter) || letter == ')');
        let Some(end) = end.filter(|&end| rest[end..].starts_with(')')) else {
            continue;
        };
        let Some((kind, id)) = rest[..end].split_once('/') else {
            continue;
        };
        if units(label) > 512 || !kind_of(kind) || !id_of(id) {
            continue;
        }
        // A picture's `!` belongs to its link.
        let start = open - usize::from(text[..open].ends_with('!'));
        // Upstream looks at the blocks only while a fence's marks still follow.
        let marks = |marks| text[start..].contains(marks);
        if (marks("```") || marks("~~~")) && stream::in_code(text, start) {
            continue;
        }
        from += end + 1;
        found.push(ContextLink {
            range: start..from,
            label,
            kind,
            id,
        });
    }
    found
}

/// What the words show as chips: where each link stands, and what its chip says.
#[must_use]
pub fn chips(text: &str) -> Vec<(Range<usize>, String)> {
    let quotes = collect(text).into_iter();
    let quotes = quotes.map(|found| (found.range, found.quote.label()));
    let records = context_links(text).into_iter();
    let records = records.map(|link| (link.range.clone(), link.name()));
    let saved = crate::pasted::references(text).into_iter();
    let saved = saved.map(|one| (one.range, one.name.to_owned()));
    let mut chips: Vec<_> = quotes.chain(records).chain(saved).collect();
    chips.sort_by_key(|(range, _)| range.start);
    // Not one inside a link that is a chip already.
    let mut end = 0;
    chips.retain(|(range, _)| {
        let apart = range.start >= end;
        if apart {
            end = range.end;
        }
        apart
    });
    chips
}

/// The words with every link as what its chip says.
#[must_use]
pub fn labelled(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, label) in chips(text) {
        out.push_str(&text[at..range.start]);
        out.push_str(&label);
        at = range.end;
    }
    out.push_str(&text[at..]);
    out
}

impl Quote {
    /// The same quote with what was written about it (`withAssistantCitationComment`).
    #[must_use]
    pub fn with_comment(&self, comment: &str) -> Self {
        let comment = comment.trim_matches(space);
        Self {
            comment: (!comment.is_empty()).then(|| comment.to_owned()),
            ..self.clone()
        }
    }

    /// `[Assistant quote](t3-citation://v1/…)`, which stands in the message.
    #[must_use]
    pub fn link(&self) -> String {
        let mut link = format!("{OPEN}{HEAD}");
        path(&self.environment, &mut link);
        link.push('/');
        path(&self.thread, &mut link);
        link.push('/');
        path(&self.message, &mut link);
        let selector = &self.selector;
        let query = [
            ("?text=", Some(selector.text.clone())),
            ("&start=", Some(selector.start.to_string())),
            ("&end=", Some(selector.end.to_string())),
            ("&prefix=", Some(selector.prefix.clone())),
            ("&suffix=", Some(selector.suffix.clone())),
            ("&comment=", self.comment.clone()),
        ];
        for (name, value) in query {
            if let Some(value) = value {
                link.push_str(name);
                // As `URLSearchParams` writes it.
                encode(&value, &mut link, b"*-._", true);
            }
        }
        link.push(')');
        link
    }

    /// Too long to be sent: "Shorten selection".
    #[must_use]
    pub fn too_long(&self) -> bool {
        units(&self.selector.text) > LONGEST
    }

    /// What its chip says (`assistantCitationLabel`).
    #[must_use]
    pub fn label(&self) -> String {
        let said = self.comment.as_deref().map(|one| one.trim_matches(space));
        let said = said.filter(|one| !one.is_empty());
        let words = folded(said.unwrap_or(&self.selector.text));
        if units(&words) <= LABEL {
            return words;
        }
        format!("{}…", &words[..byte_down(&words, LABEL)])
    }
}

/// A closing fence of a code block, or an opening one.
fn fence(line: &str) -> bool {
    let line = line.trim_start_matches([' ', '\t', '>']);
    let line = line.trim_end_matches([' ', '\t', '\r']);
    line.len() >= 3 && (line.chars().all(|c| c == '`') || line.chars().all(|c| c == '~'))
}

/// Whether the words right before `at` open bold, slanted, struck or code words that begin there: a
/// blank would end them. A chip begins with punctuation, beside which they open only after a blank,
/// punctuation or a letter that is written without blanks.
fn opens_styled(prompt: &str, at: usize) -> bool {
    let line = prompt[..at].rfind('\n').map_or(0, |end| end + 1);
    let end = prompt[at..].find('\n').map_or(prompt.len(), |end| at + end);
    let (text, here) = (&prompt[line..end], at - line);
    let before = text[..here].trim_end_matches(['*', '~', '`']);
    if before.len() == here || stream::in_code(prompt, line) {
        return false;
    }
    let beside = before.chars().next_back().is_none_or(|one| {
        let cjk = matches!(one, '\u{2E80}'..='\u{312F}' | '\u{31A0}'..='\u{31BF}'
            | '\u{31F0}'..='\u{31FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}');
        space(one) || cjk || !one.is_alphanumeric()
    });
    if !beside {
        return false;
    }
    let mut opened = false;
    for (event, range) in Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH).into_offset_iter() {
        match event {
            Event::Start(Tag::Emphasis | Tag::Strong) => opened = true,
            Event::Start(Tag::Strikethrough) => opened = text[range.start..].starts_with("~~"),
            Event::Code(_) if text[range.start..].starts_with("``") => opened = false,
            Event::Code(_) if range.start + 1 == here => return true,
            _ if range.start == here => return opened,
            _ => opened = false,
        }
    }
    false
}

/// What goes between the words before `at` and a chip put there (`leadingBoundary`).
fn boundary(prompt: &str, at: usize) -> &'static str {
    let line = prompt[..at].rfind('\n').map_or(0, |end| end + 1);
    if fence(&prompt[line..at]) {
        let rest = &prompt[at..];
        let end = at + rest.find(|c| !matches!(c, ' ' | '\t' | '\r')).unwrap_or(0);
        if !stream::in_code(prompt, end) {
            return "\n";
        }
    }
    let before = prompt[..at].chars().next_back();
    if before.is_none_or(space) || opens_styled(prompt, at) {
        ""
    } else {
        " "
    }
}

/// The same for any link to something beside the words (`insertInlineContextReference`).
#[must_use]
pub fn reference_insertion(prompt: &str, at: usize) -> (Range<usize>, &'static str) {
    let end = at + usize::from(prompt[at..].starts_with(' '));
    (at..end, boundary(prompt, at))
}

/// Puts a quote into the written words at `at`, as "Cite" does: the bytes it replaces and what
/// comes there (`insertComposerText` with `formatAssistantCitationForComposer`).
#[must_use]
pub fn insertion(prompt: &str, at: usize, quote: &Quote) -> (Range<usize>, &'static str, String) {
    let end = at + usize::from(prompt[at..].starts_with(' '));
    (at..end, boundary(prompt, at), quote.link())
}

#[cfg(test)]
mod tests;
