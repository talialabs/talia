//! What the message field takes of a clipboard that has formatted text (`markdownClipboard.ts`
//! `restorePastedMarkdownLinks`, `composerAttachmentFiles.ts`): the addresses of its links, and
//! whether its picture goes with the words.
//!
//! The HTML is somebody else's text. It is only read, once from front to back: nothing in it is
//! fetched or run, and only `http`, `https` and `mailto` addresses are taken from it. What is read
//! wrongly here does not match the plain text, and then the plain text is pasted as it is.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use url::Url;

use crate::code_blocks::table::{autolinks_bare, escape_prose, markdown_anchor};

/// A longer paste keeps its plain text: the window does not wait for it.
const MOST_PLAIN: usize = 512 * 1024;
const MOST_HTML: usize = 4 * 1024 * 1024;
/// A link with more words than this stays as words.
const MOST_LABEL: usize = 8 * 1024;
const MOST_OPEN: usize = 512;
const MOST_FORMATTING: usize = 64;

/// What JavaScript's `\s` matches.
fn space(letter: char) -> bool {
    (letter.is_whitespace() && letter != '\u{85}') || letter == '\u{feff}'
}

/// The plain text of a clipboard with the addresses of its links written in, `[words](url)`, if
/// the HTML and the plain text say the same words; else the plain text.
#[must_use]
pub fn restore_links<'a>(plain: &'a str, html: &str) -> Cow<'a, str> {
    let linked = !plain.is_empty()
        && plain.len() <= MOST_PLAIN
        && html.len() <= MOST_HTML
        && html.as_bytes().windows(3).any(|window| {
            window[0] == b'<'
                && window[1].eq_ignore_ascii_case(&b'a')
                && (window[2].is_ascii_whitespace() || window[2] == b'>')
        });
    if !linked {
        return Cow::Borrowed(plain);
    }
    match read(html).and_then(|page| written(plain, &page)) {
        Some(text) => Cow::Owned(text),
        None => Cow::Borrowed(plain),
    }
}

/// What a paste does with a picture that is on the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureRole {
    /// It is attached, and no text is pasted: there is none, or it only names the picture.
    Instead,
    /// It is attached and the text is pasted: a message copied with its picture.
    Beside,
    /// The text is pasted: the picture is one of that text.
    Left,
}

/// `shouldHandleComposerAttachmentPaste` and `imagesToAttachBesidePastedText`.
#[must_use]
pub fn picture_role(plain: &str, html: Option<&str>) -> PictureRole {
    if plain.split(['\r', '\n']).all(str::is_empty) {
        return PictureRole::Instead;
    }
    let pictured = html
        .filter(|html| html.len() <= MOST_HTML)
        .and_then(read)
        .filter(|page| page.picture);
    match pictured {
        None => PictureRole::Left,
        Some(page) => {
            let words = { page.runs.iter() }.any(|run| run.in_body && !run.text.chars().all(space));
            if words {
                PictureRole::Beside
            } else {
                PictureRole::Instead
            }
        }
    }
}

/// Whether the caret at this byte stands in code, where a paste is taken as it is.
#[must_use]
pub fn in_code(markdown: &str, at: usize) -> bool {
    use rune_markdown::{Event, Options, Parser};
    crate::quotes::in_code(markdown, at)
        || Parser::new_ext(markdown, Options::ENABLE_TABLES)
            .into_offset_iter()
            .any(|(event, range)| {
                matches!(event, Event::Code(_)) && range.start < at && at < range.end
            })
}

/// The words of the HTML, matched against the plain text in order.
fn written(plain: &str, page: &Page) -> Option<String> {
    // Where the plain text is read to, and the next of its characters that is not space.
    let mut cursor = 0;
    let next = |cursor: &mut usize| {
        let (at, letter) = { plain[*cursor..].char_indices() }.find(|(_, c)| !space(*c))?;
        let at = *cursor + at;
        *cursor = at + letter.len_utf8();
        Some((at, letter))
    };
    let mut marked = HashSet::new();
    let mut out = String::new();
    let (mut result_end, mut links) = (0, 0);
    let runs: Vec<&Run> = page.runs.iter().filter(|run| run.shown).collect();
    let mut index = 0;
    while index < runs.len() {
        let first = runs[index];
        // All the words of one link are one text.
        let length = match first.link {
            Some(link) => runs[index..]
                .iter()
                .take_while(|run| run.link == Some(link))
                .count(),
            None => 1,
        };
        let item = first.link.map_or(first.item, |link| page.links[link].item);
        let (mut start, mut end) = (None, 0);
        for run in &runs[index..index + length] {
            for letter in run.text.chars().filter(|letter| !space(*letter)) {
                let mut found = next(&mut cursor);
                // List markers are not HTML text, but some apps write them into the plain text.
                if let (Some((at, other)), Some(item)) = (found, item)
                    && other != letter
                    && !marked.contains(&item)
                    && let Some(marker) = list_marker(&plain[at..])
                {
                    cursor = at + marker;
                    found = next(&mut cursor);
                }
                if let Some(item) = item {
                    marked.insert(item);
                }
                let (at, other) = found?;
                if other != letter {
                    return None;
                }
                start.get_or_insert(at);
                end = at + other.len_utf8();
            }
        }
        index += length;
        let (Some(link), Some(start)) = (first.link, start) else {
            continue;
        };
        let href = &page.links[link].href;
        let label = &plain[start..end];
        if label.len() > MOST_LABEL || stays_bare(label, href, &plain[end..]) {
            continue;
        }
        push_prefix(&mut out, &plain[result_end..start]);
        for (line, words) in label.split('\n').enumerate() {
            if line > 0 {
                out.push('\n');
            }
            let trimmed = words.trim_matches(space);
            if trimmed.is_empty() {
                out.push_str(words);
                continue;
            }
            let lead = words.len() - words.trim_start_matches(space).len();
            out.push_str(&words[..lead]);
            let (label, destination) = markdown_anchor(&escape_prose(trimmed), href);
            out.push('[');
            out.push_str(&label);
            out.push_str("](");
            out.push_str(&destination);
            out.push(')');
            out.push_str(&words[lead + trimmed.len()..]);
        }
        result_end = end;
        links += 1;
    }
    if next(&mut cursor).is_some() || links == 0 {
        return None;
    }
    out.push_str(&plain[result_end..]);
    Some(out)
}

/// The bytes of a list marker at the start of `text`: a number with `.` or `)`, or a bullet,
/// before a space.
fn list_marker(text: &str) -> Option<usize> {
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let length = match digits {
        0 => text
            .chars()
            .next()
            .filter(|letter| "•◦▪‣·*+-".contains(*letter))?
            .len_utf8(),
        1..=9 if text[digits..].starts_with(['.', ')']) => digits + 1,
        _ => return None,
    };
    text[length..].starts_with(space).then_some(length)
}

/// The words before a link. A `!` or a `\` at their end would change what the link is.
fn push_prefix(out: &mut String, prefix: &str) {
    let Some(last) = prefix
        .chars()
        .next_back()
        .filter(|c| matches!(c, '!' | '\\'))
    else {
        out.push_str(prefix);
        return;
    };
    let before = &prefix[..prefix.len() - 1];
    out.push_str(before);
    if (before.len() - before.trim_end_matches('\\').len()).is_multiple_of(2) {
        out.push('\\');
    }
    out.push(last);
}

/// Whether the address alone is the link, when the words are the address (`autolinksBare`).
fn stays_bare(label: &str, href: &str, following: &str) -> bool {
    if !autolinks_bare(label, href, "") {
        return false;
    }
    if !href.starts_with("http") {
        return true;
    }
    ends_the_link(label, following)
}

/// Whether a bare address before `following` still ends where `label` ends, as GFM reads it.
fn ends_the_link(label: &str, following: &str) -> bool {
    let opened = label.matches('(').count();
    let mut closed = label.matches(')').count();
    let mut rest = following.chars().peekable();
    while let Some(letter) = rest.next() {
        match letter {
            '<' => return true,
            c if space(c) => return true,
            '!' | '"' | '\'' | '*' | ',' | '.' | ':' | ';' | '?' | '_' | '~' => {}
            // One that closes a bracket of the address belongs to it.
            ')' if closed >= opened => closed += 1,
            ']' => {
                if rest
                    .peek()
                    .is_none_or(|next| matches!(next, '(' | '[') || space(*next))
                {
                    return true;
                }
            }
            '&' => {
                let mut named = false;
                while rest.peek().is_some_and(char::is_ascii_alphabetic) {
                    rest.next();
                    named = true;
                }
                if !named || rest.next() != Some(';') {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// A text of the HTML, in the order of the page.
struct Run {
    text: String,
    /// Not hidden by its own or a surrounding element.
    shown: bool,
    in_body: bool,
    item: Option<usize>,
    link: Option<usize>,
}

struct Link {
    href: String,
    item: Option<usize>,
}

#[derive(Default)]
struct Page {
    runs: Vec<Run>,
    links: Vec<Link>,
    picture: bool,
}

/// An open element, with what it and those around it make of the text in it.
#[derive(Clone, Default)]
struct Open {
    name: String,
    hidden: bool,
    pre: bool,
    template: bool,
    item: Option<usize>,
    /// Its place among the elements, and whether it is invisible.
    visibility: Option<(usize, bool)>,
}

/// An open element of the kind that stays open when what is around it ends.
struct Formatting {
    name: String,
    /// How many elements were open around it.
    depth: usize,
    hidden: bool,
    visibility: Option<(usize, bool)>,
    link: Option<usize>,
}

struct Attributes<'a> {
    href: Option<&'a str>,
    style: Option<&'a str>,
    hidden: bool,
}

#[derive(Default)]
struct Reader {
    page: Page,
    open: Vec<Open>,
    names: HashMap<String, usize>,
    formatting: Vec<Formatting>,
    /// Whether the body of the document has begun: what stands before it is its head.
    body: bool,
    elements: usize,
    items: usize,
}

const FORMATTING: &[&str] = &[
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];
const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "hr", "img", "image", "input",
    "keygen", "link", "meta", "param", "source", "track", "wbr",
];
const SPECIAL: &[&str] = &[
    "address",
    "applet",
    "article",
    "aside",
    "blockquote",
    "body",
    "button",
    "caption",
    "center",
    "colgroup",
    "dd",
    "details",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "html",
    "li",
    "listing",
    "main",
    "marquee",
    "menu",
    "nav",
    "object",
    "ol",
    "p",
    "pre",
    "search",
    "section",
    "select",
    "summary",
    "table",
    "tbody",
    "td",
    "template",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];
/// What an end tag does not reach across.
const BOUNDS: &[&str] = &[
    "applet", "caption", "marquee", "object", "table", "td", "template", "th",
];
const ENDS_A_PARAGRAPH: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "li",
    "listing",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "search",
    "section",
    "summary",
    "table",
    "ul",
    "xmp",
];

fn heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

impl Reader {
    fn top(&self) -> Open {
        self.open.last().cloned().unwrap_or_default()
    }

    fn is_open(&self, name: &str) -> bool {
        self.names.get(name).is_some_and(|count| *count > 0)
    }

    fn close_from(&mut self, index: usize) {
        for element in self.open.drain(index..) {
            if let Some(count) = self.names.get_mut(&element.name) {
                *count -= 1;
            }
        }
        // What a cell of a table holds ends with it.
        let depth = self.open.len();
        while self.formatting.last().is_some_and(|one| one.depth > depth) {
            self.formatting.pop();
        }
    }

    /// Closes the nearest open element that `wanted` names, unless one that `stops` is nearer.
    fn close(&mut self, wanted: impl Fn(&str) -> bool, stops: impl Fn(&str) -> bool) {
        for index in (0..self.open.len()).rev() {
            let name = self.open[index].name.as_str();
            if wanted(name) {
                self.close_from(index);
                return;
            }
            if stops(name) {
                return;
            }
        }
    }

    /// Text that stands in the body, and so begins it.
    fn words(&mut self, text: Cow<'_, str>) {
        self.body |= !self.top().template && !text.chars().all(space);
        self.text(text, true);
    }

    fn text(&mut self, text: Cow<'_, str>, walked: bool) {
        if text.is_empty() {
            return;
        }
        let top = self.top();
        let hidden = top.hidden || self.formatting.iter().any(|one| one.hidden);
        let invisible = { self.formatting.iter() }
            .filter_map(|one| one.visibility)
            .chain(top.visibility)
            .max_by_key(|(element, _)| *element)
            .is_some_and(|(_, invisible)| invisible);
        let link = { self.formatting.iter().rev() }
            .find(|one| one.name == "a")
            .and_then(|one| one.link);
        self.page.runs.push(Run {
            text: text.into_owned(),
            shown: walked && !hidden && !invisible,
            in_body: self.body && !top.template,
            item: top.item,
            link,
        });
    }

    /// A start tag. None when the page is nested deeper than is read.
    fn start(&mut self, name: &str, attributes: &Attributes<'_>) -> Option<()> {
        if matches!(name, "html" | "head" | "body" | "frameset" | "frame") {
            return Some(());
        }
        self.body |= !matches!(name, "base" | "link" | "meta" | "noscript" | "template");
        if self.is_open("p") && ENDS_A_PARAGRAPH.contains(&name) {
            self.close(
                |open| open == "p",
                |open| BOUNDS.contains(&open) || open == "button",
            );
        }
        let breaks =
            |open: &str| SPECIAL.contains(&open) && !matches!(open, "address" | "div" | "p");
        match name {
            "li" if self.is_open("li") => self.close(|open| open == "li", breaks),
            "dd" | "dt" => self.close(|open| matches!(open, "dd" | "dt"), breaks),
            "tr" if self.is_open("tr") => self.close(|open| open == "tr", |open| open == "table"),
            "td" | "th" => self.close(|open| matches!(open, "td" | "th"), |open| open == "table"),
            "tbody" | "thead" | "tfoot" => self.close(
                |open| matches!(open, "tbody" | "thead" | "tfoot"),
                |open| open == "table",
            ),
            _ => {}
        }
        if heading(name) && self.open.last().is_some_and(|open| heading(&open.name)) {
            self.close_from(self.open.len() - 1);
        }
        if VOID.contains(&name) {
            if matches!(name, "img" | "image") && !self.top().template {
                self.page.picture = true;
            }
            return Some(());
        }
        self.elements += 1;
        let style = attributes.style.map(|style| decoded(style, true));
        let (display, visibility) = style.as_deref().map_or((None, None), declared);
        let hidden = attributes.hidden || display.as_deref() == Some("none");
        let visibility = match visibility.as_deref() {
            Some("hidden" | "collapse") => Some((self.elements, true)),
            Some("visible" | "initial") => Some((self.elements, false)),
            _ => None,
        };
        if FORMATTING.contains(&name) {
            let mut link = None;
            if name == "a" {
                self.formatting.retain(|one| one.name != "a");
                link = self.link(attributes.href);
            }
            if self.formatting.len() >= MOST_FORMATTING {
                return None;
            }
            self.formatting.push(Formatting {
                name: name.to_owned(),
                depth: self.open.len(),
                hidden,
                visibility,
                link,
            });
            return Some(());
        }
        if self.open.len() >= MOST_OPEN {
            return None;
        }
        let mut element = self.top();
        name.clone_into(&mut element.name);
        element.hidden |= hidden || name == "template";
        element.template |= name == "template";
        element.pre |= name == "pre";
        element.visibility = visibility.or(element.visibility);
        if name == "li" {
            self.items += 1;
            element.item = Some(self.items);
        }
        *self.names.entry(element.name.clone()).or_default() += 1;
        self.open.push(element);
        Some(())
    }

    /// The link that an `a` with this `href` is, if it is one that is taken.
    fn link(&mut self, href: Option<&str>) -> Option<usize> {
        // Linked identifiers in API docs code samples must stay literal code.
        let top = self.top();
        if top.pre || self.formatting.iter().any(|one| one.name == "code") {
            return None;
        }
        let href = decoded(href?, true);
        let href = href.trim_matches(space);
        let scheme = |name: &str| {
            href.get(..name.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(name))
        };
        if !(scheme("http://") || scheme("https://") || scheme("mailto:")) {
            return None;
        }
        let href = Url::parse(href).ok()?;
        self.page.links.push(Link {
            href: href.into(),
            item: top.item,
        });
        Some(self.page.links.len() - 1)
    }

    fn end(&mut self, name: &str) {
        if FORMATTING.contains(&name) {
            if let Some(index) = self.formatting.iter().rposition(|one| one.name == name) {
                self.formatting.remove(index);
            }
        } else if heading(name) {
            self.close(heading, |open| BOUNDS.contains(&open));
        } else if self.is_open(name) {
            let special = SPECIAL.contains(&name);
            let table = matches!(
                name,
                "table" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr"
            );
            self.close(
                |open| open == name,
                |open| {
                    if !special {
                        SPECIAL.contains(&open)
                    } else if table {
                        matches!(open, "table" | "template")
                    } else {
                        BOUNDS.contains(&open) || (name == "li" && matches!(open, "ol" | "ul"))
                    }
                },
            );
        }
    }
}

/// What a `style` attribute says of `display` and `visibility`, lowercase.
fn declared(style: &str) -> (Option<String>, Option<String>) {
    let mut found: [Option<(bool, String)>; 2] = [None, None];
    let (mut quote, mut depth, mut from) = (None, 0_usize, 0);
    let ends = style.char_indices().chain([(style.len(), ';')]);
    for (at, letter) in ends {
        match (quote, letter) {
            (Some(open), _) if letter == open && at < style.len() => quote = None,
            (None, '"' | '\'') => quote = Some(letter),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            _ => {}
        }
        if at < style.len() && (letter != ';' || quote.is_some() || depth > 0) {
            continue;
        }
        let declaration = &style[from..at];
        from = (at + 1).min(style.len());
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim();
        let place = if property.eq_ignore_ascii_case("display") {
            0
        } else if property.eq_ignore_ascii_case("visibility") {
            1
        } else {
            continue;
        };
        let (value, important) = match value.split_once('!') {
            Some((value, rest)) => (value, rest.trim().eq_ignore_ascii_case("important")),
            None => (value, false),
        };
        if important || found[place].as_ref().is_none_or(|(strong, _)| !strong) {
            found[place] = Some((important, value.trim().to_ascii_lowercase()));
        }
    }
    let [display, visibility] = found;
    (
        display.map(|(_, value)| value),
        visibility.map(|(_, value)| value),
    )
}

/// The character references of HTML that clipboards write. Another one stays as it is, and the
/// paste then keeps its plain text.
fn decoded(text: &str, attribute: bool) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let (letter, length) = reference(&rest[1..], attribute).unwrap_or(('&', 0));
        out.push(letter);
        rest = &rest[1 + length..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// The character named after a `&`, and the bytes of its name.
fn reference(text: &str, attribute: bool) -> Option<(char, usize)> {
    if let Some(number) = text.strip_prefix('#') {
        let (digits, radix, lead) = match number.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16, 2),
            None => (number, 10, 1),
        };
        let length = digits.len() - digits.trim_start_matches(|c: char| c.is_digit(radix)).len();
        if length == 0 {
            return None;
        }
        let code = u32::from_str_radix(&digits[..length], radix).unwrap_or(u32::MAX);
        let semicolon = usize::from(digits[length..].starts_with(';'));
        return Some((numbered(code), lead + length + semicolon));
    }
    let length = text.len()
        - text
            .trim_start_matches(|c: char| c.is_ascii_alphanumeric())
            .len();
    let name = &text[..length];
    if text[length..].starts_with(';') {
        let letter = NAMED.iter().find(|(known, _)| *known == name)?.1;
        return Some((letter, length + 1));
    }
    // A few old names stand without their `;`.
    let (name, letter) = NAMED[..6]
        .iter()
        .find(|(known, _)| *known != "apos" && name.starts_with(known))?;
    let after = text[name.len()..].chars().next();
    if attribute && after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '=') {
        return None;
    }
    Some((*letter, name.len()))
}

fn numbered(code: u32) -> char {
    const WINDOWS: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match code {
        0 => '\u{fffd}',
        0x80..=0x9f => WINDOWS[(code - 0x80) as usize],
        code => char::from_u32(code).unwrap_or('\u{fffd}'),
    }
}

/// All of the first six but `apos` may stand without `;`.
const NAMED: &[(&str, char)] = &[
    ("amp", '&'),
    ("lt", '<'),
    ("gt", '>'),
    ("quot", '"'),
    ("nbsp", '\u{a0}'),
    ("apos", '\''),
    ("copy", '©'),
    ("reg", '®'),
    ("trade", '™'),
    ("ndash", '–'),
    ("mdash", '—'),
    ("hellip", '…'),
    ("lsquo", '‘'),
    ("rsquo", '’'),
    ("sbquo", '‚'),
    ("ldquo", '“'),
    ("rdquo", '”'),
    ("bdquo", '„'),
    ("middot", '·'),
    ("bull", '•'),
    ("laquo", '«'),
    ("raquo", '»'),
    ("lsaquo", '‹'),
    ("rsaquo", '›'),
    ("times", '×'),
    ("divide", '÷'),
    ("deg", '°'),
    ("plusmn", '±'),
    ("euro", '€'),
    ("pound", '£'),
    ("yen", '¥'),
    ("cent", '¢'),
    ("sect", '§'),
    ("para", '¶'),
    ("larr", '←'),
    ("rarr", '→'),
    ("uarr", '↑'),
    ("darr", '↓'),
    ("harr", '↔'),
    ("shy", '\u{ad}'),
    ("ensp", '\u{2002}'),
    ("emsp", '\u{2003}'),
    ("thinsp", '\u{2009}'),
    ("zwnj", '\u{200c}'),
    ("zwj", '\u{200d}'),
    ("eacute", 'é'),
    ("egrave", 'è'),
    ("agrave", 'à'),
    ("aacute", 'á'),
    ("auml", 'ä'),
    ("ouml", 'ö'),
    ("uuml", 'ü'),
    ("ccedil", 'ç'),
    ("ntilde", 'ñ'),
    ("oacute", 'ó'),
    ("iacute", 'í'),
    ("uacute", 'ú'),
    ("szlig", 'ß'),
];

/// The page of `html`. None when it is nested deeper than is read.
fn read(html: &str) -> Option<Page> {
    let mut reader = Reader::default();
    let mut rest = html;
    // Text up to here belongs together.
    let mut plain = 0;
    while let Some(found) = rest[plain..].find('<') {
        let at = plain + found;
        let tag = &rest[at..];
        let second = tag.as_bytes().get(1).copied().unwrap_or(0);
        let third = tag.as_bytes().get(2).copied();
        let markup = second.is_ascii_alphabetic()
            || matches!(second, b'!' | b'?')
            || (second == b'/' && third.is_some());
        if !markup {
            plain = at + 1;
            continue;
        }
        reader.words(decoded(&rest[..at], false));
        plain = 0;
        if let Some(comment) = tag.strip_prefix("<!--") {
            rest = after_comment(comment);
        } else if matches!(second, b'!' | b'?')
            || (second == b'/' && third.is_some_and(|c| !c.is_ascii_alphabetic()))
        {
            rest = tag.find('>').map_or("", |end| &tag[end + 1..]);
        } else {
            let closing = second == b'/';
            let Some((name, attributes, after)) = parse_tag(&tag[1 + usize::from(closing)..])
            else {
                rest = "";
                break;
            };
            rest = after;
            if closing {
                reader.end(&name);
                continue;
            }
            match name.as_str() {
                "script" | "style" | "xmp" | "iframe" | "noembed" | "noframes" | "textarea"
                | "title" => {
                    let (inner, after) = raw_text(rest, &name);
                    rest = after;
                    // The head has a title, a script and a style; in the body their text is
                    // the body's, though that of a script or a style is not on the page.
                    match name.as_str() {
                        "script" | "style" => reader.text(Cow::Borrowed(inner), false),
                        "title" => reader.text(decoded(inner, false), true),
                        "textarea" => reader.words(decoded(inner, false)),
                        _ => reader.words(Cow::Borrowed(inner)),
                    }
                }
                "plaintext" => {
                    reader.words(Cow::Borrowed(rest));
                    rest = "";
                }
                _ => reader.start(&name, &attributes)?,
            }
        }
    }
    reader.words(decoded(rest, false));
    Some(reader.page)
}

fn after_comment(comment: &str) -> &str {
    if let Some(after) = comment
        .strip_prefix('>')
        .or_else(|| comment.strip_prefix("->"))
    {
        return after;
    }
    let mut from = 0;
    while let Some(found) = comment[from..].find("--") {
        let after = &comment[from + found + 2..];
        if let Some(after) = after.strip_prefix('>').or_else(|| after.strip_prefix("!>")) {
            return after;
        }
        from += found + 1;
    }
    ""
}

/// What stands before `</name`, and what stands after that end tag.
fn raw_text<'a>(html: &'a str, name: &str) -> (&'a str, &'a str) {
    let mut from = 0;
    while let Some(found) = html[from..].find("</") {
        let at = from + found;
        let after = &html[at + 2..];
        let named = after
            .get(..name.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(name));
        if named
            && after[name.len()..]
                .starts_with(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))
        {
            let end = after.find('>').map_or("", |end| &after[end + 1..]);
            return (&html[..at], end);
        }
        from = at + 2;
    }
    (html, "")
}

/// A tag from its name on: the name, the attributes that matter, and what stands after its `>`.
/// None when it never ends.
fn parse_tag(tag: &str) -> Option<(String, Attributes<'_>, &str)> {
    let bytes = tag.as_bytes();
    let ends = |byte: u8| byte.is_ascii_whitespace() || matches!(byte, b'/' | b'>');
    let mut at = bytes.iter().position(|byte| ends(*byte))?;
    let name = tag[..at].to_ascii_lowercase();
    let mut attributes = Attributes {
        href: None,
        style: None,
        hidden: false,
    };
    loop {
        while bytes
            .get(at)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'/')
        {
            at += 1;
        }
        if *bytes.get(at)? == b'>' {
            return Some((name, attributes, &tag[at + 1..]));
        }
        let start = at;
        // A `=` may begin a name.
        at += 1;
        while bytes.get(at).is_some_and(|b| !ends(*b) && *b != b'=') {
            at += 1;
        }
        // The byte after `start` may be inside a letter; a name ends at an ASCII byte.
        let attribute = tag.get(start..at)?;
        while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
            at += 1;
        }
        let mut value = "";
        if bytes.get(at) == Some(&b'=') {
            at += 1;
            while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            match *bytes.get(at)? {
                quote @ (b'"' | b'\'') => {
                    let length = tag[at + 1..].find(char::from(quote))?;
                    value = &tag[at + 1..at + 1 + length];
                    at += length + 2;
                }
                _ => {
                    let from = at;
                    while bytes
                        .get(at)
                        .is_some_and(|b| !b.is_ascii_whitespace() && *b != b'>')
                    {
                        at += 1;
                    }
                    value = &tag[from..at];
                }
            }
        }
        if attribute.eq_ignore_ascii_case("href") {
            attributes.href.get_or_insert(value);
        } else if attribute.eq_ignore_ascii_case("style") {
            attributes.style.get_or_insert(value);
        } else if attribute.eq_ignore_ascii_case("hidden") {
            attributes.hidden = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PictureRole, in_code, picture_role, restore_links};
    use serde_json::Value;

    fn recorded(part: &str) -> Vec<Value> {
        let text = include_str!("../tests/upstream/expected/pasted_links.json");
        let all: Value = serde_json::from_str(text).expect("recorded");
        all[part].as_array().expect("cases").clone()
    }

    fn of<'a>(case: &'a Value, name: &str) -> &'a str {
        case[name].as_str().expect("a text")
    }

    #[test]
    fn the_links_are_written_as_the_web_app_writes_them() {
        let cases = recorded("links");
        let wrong: Vec<String> = { cases.iter() }
            .filter_map(|case| {
                let (plain, html) = (of(case, "plain"), of(case, "html"));
                let text = restore_links(plain, html);
                (text != of(case, "text")).then(|| {
                    format!(
                        "{html:?}\n  web    {:?}\n  native {text:?}",
                        of(case, "text")
                    )
                })
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn a_picture_goes_with_the_words_as_in_the_web_app() {
        for case in recorded("pictures") {
            let (plain, html) = (of(&case, "plain"), of(&case, "html"));
            let role = match picture_role(plain, Some(html)) {
                PictureRole::Instead => "instead",
                PictureRole::Beside => "beside",
                PictureRole::Left => "left",
            };
            assert_eq!(role, of(&case, "role"), "{plain:?} {html:?}");
        }
    }

    #[test]
    fn hostile_html_is_read_through_and_not_followed() {
        let plain = "a ".repeat(100_000);
        for html in [
            "<a href='https://example.com'>".to_owned() + &"<div>".repeat(200_000),
            "<a href='https://example.com'>".to_owned() + &"</span>".repeat(400_000),
            "<a href='https://example.com'>".to_owned() + &"<!--".repeat(200_000),
            "<a href='https://example.com'>".to_owned() + &"&".repeat(1_000_000),
            "<a href='https://example.com'>".to_owned() + &"<b>".repeat(200_000),
            "<a x=\"".repeat(200_000),
            format!("<a href='https://example.com'>{plain}</a>"),
            "<a href='https://example.com'>x</a> ".repeat(100_000),
        ] {
            let _ = restore_links(&plain, &html);
        }
        // Nothing but the three schemes becomes a link.
        for href in [
            "javascript:alert(1)",
            "JAVASCRIPT:x",
            "vbscript:x",
            "data:x",
            "file:///x",
            "//x.example",
        ] {
            let html = format!("<a href=\"{href}\">here</a>");
            assert_eq!(restore_links("here", &html), "here", "{href}");
        }
        let entity = "<a href=\"javascript&colon;alert(1)\">here</a>";
        assert_eq!(restore_links("here", entity), "here");
    }

    #[test]
    fn the_caret_in_code_takes_the_text_as_it_is() {
        for (text, at, code) in [
            ("run `x` now", 5, true),
            ("run `x` now", 4, false),
            ("run `x` now", 7, false),
            ("```\n", 4, true),
            ("```\nx\n```\nafter", 15, false),
            ("plain", 3, false),
        ] {
            assert_eq!(in_code(text, at), code, "{text:?} {at}");
        }
    }
}
