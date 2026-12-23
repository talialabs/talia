//! A table of an answer in the other forms the web app offers to copy: Markdown, CSV, HTML and
//! aligned text for chat apps. The web app makes them from the drawn table
//! (`@t3tools/shared/markdownClipboard`); here they are made from the table's Markdown.

use rune_markdown::{Alignment, Event, LinkType, Options, Parser, Tag, TagEnd};
use url::Url;

/// A form to copy a table in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Csv,
    Html,
    Chat,
}

/// What goes on the clipboard: plain text, and for some forms a formatted one beside it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Copied {
    pub text: String,
    pub html: Option<String>,
}

/// What a cell holds.
#[derive(Debug)]
enum Node {
    Text(String),
    Code(String),
    Strong(Vec<Node>),
    Emphasis(Vec<Node>),
    Struck(Vec<Node>),
    Link {
        /// As the drawn link has it: with what a URL may not hold escaped.
        href: String,
        /// The link as it was written.
        source: String,
        inside: Vec<Node>,
    },
    Image {
        alt: String,
        source: String,
    },
    Break,
}

struct Table {
    aligns: Vec<Alignment>,
    /// The head first.
    rows: Vec<Vec<Vec<Node>>>,
}

/// The table written in `source`, in the form `format`.
#[must_use]
pub fn copy(source: &str, format: Format) -> Copied {
    let table = read(source);
    match format {
        Format::Markdown => Copied {
            text: markdown(&table),
            html: None,
        },
        Format::Csv => Copied {
            text: csv(&table),
            html: None,
        },
        Format::Html => {
            let html = html(&table);
            Copied {
                html: Some(format!("<meta charset=\"utf-8\">{html}")),
                text: html,
            }
        }
        Format::Chat => chat(&table),
    }
}

/// One level of what is being read: its nodes, and what closes it.
struct Open {
    nodes: Vec<Node>,
    link: Option<(String, String)>,
}

fn read(source: &str) -> Table {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_AUTOLINKS
        | Options::ENABLE_FOOTNOTES;
    let mut table = Table {
        aligns: Vec::new(),
        rows: Vec::new(),
    };
    let mut open: Vec<Open> = Vec::new();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Table(aligns)) => table.aligns = aligns,
            Event::Start(Tag::TableHead | Tag::TableRow) => table.rows.push(Vec::new()),
            Event::Start(Tag::TableCell) => open = vec![Open::new(None)],
            Event::End(TagEnd::TableCell) => {
                let cell = open.pop().map(|level| level.nodes).unwrap_or_default();
                if let Some(row) = table.rows.last_mut() {
                    row.push(cell);
                }
            }
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough) => {
                open.push(Open::new(None));
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => {
                let dest = match link_type {
                    LinkType::Email => format!("mailto:{dest_url}"),
                    _ => dest_url.into_owned(),
                };
                let written = source[range].to_owned();
                open.push(Open::new(Some((normalized(&dest), written))));
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let written = source[range].to_owned();
                open.push(Open::new(Some((dest_url.into_owned(), written))));
            }
            Event::End(TagEnd::Emphasis) => close(&mut open, |level| Node::Emphasis(level.nodes)),
            Event::End(TagEnd::Strong) => close(&mut open, |level| Node::Strong(level.nodes)),
            Event::End(TagEnd::Strikethrough) => {
                close(&mut open, |level| Node::Struck(level.nodes));
            }
            Event::End(TagEnd::Link) => close(&mut open, |level| {
                let (href, source) = level.link.unwrap_or_default();
                Node::Link {
                    href,
                    source,
                    inside: level.nodes,
                }
            }),
            Event::End(TagEnd::Image) => close(&mut open, |level| {
                let (_, source) = level.link.unwrap_or_default();
                let mut alt = String::new();
                plain(&level.nodes, &mut alt);
                Node::Image { alt, source }
            }),
            Event::Text(text) => push_text(&mut open, &text),
            Event::Code(code) => push(&mut open, Node::Code(code.into_owned())),
            Event::InlineHtml(tag) | Event::Html(tag) if is_break(&tag) => {
                push(&mut open, Node::Break);
            }
            Event::SoftBreak => push_text(&mut open, "\n"),
            Event::HardBreak => push(&mut open, Node::Break),
            Event::FootnoteReference(label) => push_text(&mut open, &format!("[^{label}]")),
            _ => {}
        }
    }
    table
}

impl Open {
    fn new(link: Option<(String, String)>) -> Self {
        Self {
            nodes: Vec::new(),
            link,
        }
    }
}

fn close(open: &mut Vec<Open>, node: impl FnOnce(Open) -> Node) {
    if let Some(level) = open.pop() {
        push(open, node(level));
    }
}

fn push(open: &mut [Open], node: Node) {
    if let Some(level) = open.last_mut() {
        level.nodes.push(node);
    }
}

/// The parser may cut one run of words into several; the drawn page has one.
fn push_text(open: &mut [Open], text: &str) {
    if let Some(level) = open.last_mut() {
        match level.nodes.last_mut() {
            Some(Node::Text(last)) => last.push_str(text),
            _ => level.nodes.push(Node::Text(text.to_owned())),
        }
    }
}

fn is_break(tag: &str) -> bool {
    let inside = tag.trim().trim_start_matches('<').trim_end_matches('>');
    inside
        .trim_end_matches('/')
        .trim()
        .eq_ignore_ascii_case("br")
}

fn plain(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) | Node::Code(text) => out.push_str(text),
            Node::Strong(inside)
            | Node::Emphasis(inside)
            | Node::Struck(inside)
            | Node::Link { inside, .. } => plain(inside, out),
            Node::Image { alt, .. } => out.push_str(alt),
            Node::Break => out.push(' '),
        }
    }
}

/// A destination as `normalizeUri` of micromark writes it into a page.
fn normalized(dest: &str) -> String {
    let mut out = String::with_capacity(dest.len());
    let bytes = dest.as_bytes();
    for (at, letter) in dest.char_indices() {
        let kept = if letter == '%' {
            bytes.get(at + 1).is_some_and(u8::is_ascii_alphanumeric)
                && bytes.get(at + 2).is_some_and(u8::is_ascii_alphanumeric)
        } else {
            letter.is_ascii_alphanumeric() || "!#$&'()*+,-./:;=?@_~".contains(letter)
        };
        if kept {
            out.push(letter);
        } else {
            percent(letter, &mut out);
        }
    }
    out
}

fn percent(letter: char, out: &mut String) {
    let mut bytes = [0; 4];
    for byte in letter.encode_utf8(&mut bytes).bytes() {
        out.push_str(&format!("%{byte:02X}"));
    }
}

// Markdown.

/// Brackets code, so that no later rule touches it. It is taken out at the end.
const VERBATIM: char = '\0';

fn markdown(table: &Table) -> String {
    let mut lines: Vec<String> = { table.rows.iter() }
        .map(|row| {
            let cells: Vec<String> = { row.iter() }.map(|cell| markdown_cell(cell)).collect();
            format!("| {} |", cells.join(" | "))
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let markers: Vec<&str> = { table.aligns.iter() }
        .map(|align| match align {
            Alignment::Left => ":---",
            Alignment::Center => ":---:",
            Alignment::Right => "---:",
            Alignment::None => "---",
        })
        .collect();
    lines.insert(1, format!("| {} |", markers.join(" | ")));
    lines.join("\n").replace(VERBATIM, "").trim().to_owned()
}

fn markdown_cell(cell: &[Node]) -> String {
    let mut out = String::new();
    let mut broke = false;
    for letter in children(cell, "").chars() {
        if letter != '\n' {
            out.push(letter);
        } else if !broke {
            out.push(' ');
        }
        broke = letter == '\n';
    }
    out.trim().to_owned()
}

/// The nodes as Markdown. `following` is what the page has after them: a bare address could run
/// into it.
fn children(nodes: &[Node], following: &str) -> String {
    let mut after = following.to_owned();
    let mut parts = Vec::with_capacity(nodes.len());
    for (at, node) in nodes.iter().enumerate().rev() {
        let broke = at > 0 && matches!(nodes[at - 1], Node::Break);
        let next = write(node, &after, broke);
        if !next.is_empty() {
            after = if next.contains([' ', '\t', '\r', '\n', '<', '/']) {
                next.clone()
            } else {
                format!("{next}{after}")
            };
        }
        parts.push(next);
    }
    let mut out = String::new();
    for next in parts.into_iter().rev() {
        // Words ending in `!` would turn a link after them into an image.
        let link = next.starts_with('[') || next.starts_with("\0[");
        if link && out.ends_with('!') {
            let before = &out[..out.len() - 1];
            let backslashes = before.len() - before.trim_end_matches('\\').len();
            if backslashes.is_multiple_of(2) {
                out.truncate(out.len() - 1);
                out.push_str("\\!");
            }
        }
        out.push_str(&next);
    }
    out
}

fn pipes(text: &str) -> String {
    text.replace('|', "\\|")
}

fn protected(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let body = text.trim_end_matches('\n');
    format!("{VERBATIM}{body}{VERBATIM}{}", &text[body.len()..])
}

fn write(node: &Node, following: &str, after_break: bool) -> String {
    match node {
        Node::Text(text) => {
            let text = if after_break {
                text.strip_prefix('\n').unwrap_or(text)
            } else {
                text
            };
            if text.contains('\n') && text.trim().is_empty() {
                return "\n".to_owned();
            }
            pipes(&escape_prose(text))
        }
        Node::Code(code) => inline_code(code),
        Node::Strong(inside) => wrapped(&children(inside, ""), "**"),
        Node::Emphasis(inside) => wrapped(&children(inside, ""), "*"),
        Node::Struck(inside) => wrapped(&children(inside, ""), "~~"),
        Node::Link {
            href,
            source,
            inside,
        } => anchor(href, source, inside, following),
        // The drawn image carries how it was written.
        Node::Image { source, .. } => protected(&pipes(source)),
        Node::Break => "\n".to_owned(),
    }
}

fn inline_code(code: &str) -> String {
    if code.is_empty() {
        return String::new();
    }
    if !code.contains('|') {
        return protected(&code_span(code));
    }
    // A reader of tables takes one backslash from before a pipe in code. An odd run would make
    // the escaped pipe end the cell, so just that pipe stands between two spans.
    let mut spans = Vec::new();
    let mut from = 0;
    for (at, _) in code.match_indices('|') {
        let before = &code[from..at];
        if !(before.len() - before.trim_end_matches('\\').len()).is_multiple_of(2) {
            spans.push(before);
            from = at + 1;
        }
    }
    spans.push(&code[from..]);
    let spans: Vec<String> = { spans.iter() }
        .map(|span| {
            if span.is_empty() {
                String::new()
            } else {
                code_span(&pipes(span))
            }
        })
        .collect();
    protected(&spans.join("\\|"))
}

/// The longest run of backticks of at least `least` in `code`.
fn backticks(code: &str, least: usize) -> usize {
    { code.split(|letter| letter != '`') }
        .map(str::len)
        .filter(|run| *run >= least)
        .max()
        .unwrap_or(0)
}

fn code_span(code: &str) -> String {
    let longest = backticks(code, 1);
    let fence = "`".repeat((longest + usize::from(longest > 0)).max(1));
    // A reader takes one space from each end of code that has both and is not all spaces.
    let spaced =
        code.starts_with(' ') && code.ends_with(' ') && code.chars().any(|letter| letter != ' ');
    let pad = if spaced || code.starts_with('`') || code.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{code}{pad}{fence}")
}

fn wrapped(content: &str, marker: &str) -> String {
    let core = content.trim();
    if core.is_empty() {
        return content.to_owned();
    }
    let lead = content.len() - content.trim_start().len();
    let trail = content.trim_end().len();
    format!(
        "{}{marker}{core}{marker}{}",
        &content[..lead],
        &content[trail..]
    )
}

fn anchor(href: &str, source: &str, inside: &[Node], following: &str) -> String {
    let lower = href.to_ascii_lowercase();
    let web = lower.starts_with("http://") || lower.starts_with("https://");
    let fragment = href.starts_with('#');
    if !fragment && !web && !lower.starts_with("mailto:") {
        // A file: the web app draws a chip that keeps the link as it was written.
        if source.starts_with('[') && source.contains("](") {
            return protected(&pipes(source));
        }
        return children(inside, "");
    }
    let content = children(inside, "");
    let label = content.trim();
    if label.is_empty() {
        return content;
    }
    if fragment || label != content {
        return markdown_link(&content, href);
    }
    let shown = unescaped(label);
    if !has_reference(href) && autolinks_bare(&shown, href, following) {
        return pipes(&shown);
    }
    // An address of mail is linked again when it has this shape and nothing joins it.
    if href.strip_prefix("mailto:") == Some(shown.as_str()) && plain_mail(&shown) {
        let joins = |letter: char| letter.is_ascii_alphanumeric() || "_-".contains(letter);
        let mut after = following.chars();
        let extends = match after.next() {
            Some('.') => after.next().is_some_and(joins),
            next => next.is_some_and(joins),
        };
        if !extends {
            return shown;
        }
    }
    markdown_link(label, href)
}

/// `&name;` in a destination would be read as the letter it names.
fn has_reference(href: &str) -> bool {
    href.match_indices('&').any(|(at, _)| {
        let rest = &href[at + 1..];
        let rest = rest.strip_prefix('#').unwrap_or(rest);
        let name = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_ascii_alphanumeric())
                .len();
        name > 0 && rest[name..].starts_with(';')
    })
}

pub(crate) fn autolinks_bare(label: &str, href: &str, following: &str) -> bool {
    if !href.to_ascii_lowercase().starts_with("http") {
        return label == href;
    }
    let lower = label.to_ascii_lowercase();
    let shaped = (lower.starts_with("http://") || lower.starts_with("https://"))
        && !label.contains(|c: char| c.is_whitespace() || c.is_control() || "<>`\"\\".contains(c))
        && !label.ends_with(|c| "?!.,:*_~';)".contains(c))
        && !label.ends_with("//");
    let parsed = |text: &str| Url::parse(text).ok().map(String::from);
    shaped
        && parsed(label).is_some_and(|label| Some(label) == parsed(href))
        && !following.starts_with('\\')
}

fn plain_mail(address: &str) -> bool {
    let Some((name, domain)) = address.split_once('@') else {
        return false;
    };
    let named = |c: char| c.is_ascii_alphanumeric() || "_.+-".contains(c);
    let label = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
    };
    !name.is_empty()
        && name.chars().all(named)
        && domain.split('.').count() > 1
        && domain.split('.').all(label)
        && domain.ends_with(|c: char| c.is_ascii_alphabetic())
}

fn markdown_link(label: &str, href: &str) -> String {
    let (label, destination) = markdown_anchor(label, href);
    format!("[{label}]({})", pipes(&destination))
}

/// The label and the destination of a link, as they are written outside a table (`markdownAnchor`).
pub(crate) fn markdown_anchor(label: &str, href: &str) -> (String, String) {
    let mut destination = String::new();
    for letter in href.chars() {
        match letter {
            ' ' => destination.push_str("%20"),
            letter if letter.is_control() => percent(letter, &mut destination),
            '\\' | '(' | ')' => {
                destination.push('\\');
                destination.push(letter);
            }
            '&' => destination.push_str("&amp;"),
            letter => destination.push(letter),
        }
    }
    // A `]` in the label would end it. The parts between the marks of code stay as they are.
    let text: Vec<String> = { label.split(VERBATIM).enumerate() }
        .map(|(part, text)| {
            if !part.is_multiple_of(2) {
                format!("{VERBATIM}{text}{VERBATIM}")
            } else {
                closing_brackets(text)
            }
        })
        .collect();
    (text.concat(), destination)
}

fn closing_brackets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let drive = drive_start(word.trim_end());
        for (at, letter) in word.char_indices() {
            if letter == ']' {
                let before = &word[..at];
                let backslashes = before.len() - before.trim_end_matches('\\').len();
                if backslashes.is_multiple_of(2) {
                    let in_drive = drive.is_some_and(|drive| at + 1 > drive)
                        || (backslashes == 0 && ends_with_drive(before));
                    out.push_str(if in_drive { "&#93;" } else { "\\]" });
                    continue;
                }
            }
            out.push(letter);
        }
    }
    out
}

/// `X:` at the end, after no word.
fn ends_with_drive(text: &str) -> bool {
    let mut back = text.chars().rev();
    back.next() == Some(':')
        && back.next().is_some_and(|c| c.is_ascii_alphabetic())
        && back
            .next()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
}

/// Where in a word the rest of a drive path begins, `C:\…`: there backslashes read as they are.
fn drive_start(word: &str) -> Option<usize> {
    word.match_indices(':').find_map(|(colon, _)| {
        let rest = &word[colon + 1..];
        let path = rest.is_empty() || rest.starts_with(['\\', '/']);
        (path && ends_with_drive(&word[..=colon])).then_some(colon + 1)
    })
}

fn punctuation(letter: char) -> bool {
    letter.is_ascii_punctuation()
}

fn unescaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        match letters.peek() {
            Some(next) if letter == '\\' && punctuation(*next) => {
                out.push(*next);
                letters.next();
            }
            _ => out.push(letter),
        }
    }
    out
}

/// The bytes of the formulas of `text`, `$…$`: only dollars that make one are escaped.
fn formulas(text: &str) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut at = 0;
    while let Some(found) = text[at..].find('$') {
        let start = at + found;
        let length = text[start..].len() - text[start..].trim_start_matches('$').len();
        runs.push((start, length));
        at = start + length;
    }
    // The web app only looks when a closing dollar does not stand after a space.
    let may = { text.match_indices('$') }
        .map(|(at, _)| at)
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| {
            !text[..pair[1]].ends_with(' ') && !text[pair[0] + 1..pair[1]].contains(['\r', '\n'])
        });
    let mut ranges = Vec::new();
    if !may {
        return ranges;
    }
    let mut index = 0;
    while index < runs.len() {
        let (start, length) = runs[index];
        match runs[index + 1..]
            .iter()
            .position(|(_, next)| *next == length)
        {
            Some(found) => {
                let (end, _) = runs[index + 1 + found];
                ranges.push((start, end + length));
                index += found + 2;
            }
            None => index += 1,
        }
    }
    ranges
}

/// How many letters at `at` could be read as Markdown, if they could.
fn marker(text: &str, at: usize) -> usize {
    let rest = &text[at..];
    let run = |mark: char| rest.len() - rest.trim_start_matches(mark).len();
    let mut letters = rest.chars();
    match letters.next() {
        Some('\\') => {
            let next = letters.next();
            usize::from(next.is_none_or(|next| next == '\n' || punctuation(next)))
        }
        Some('`' | '[' | '$') => 1,
        Some('<') => usize::from(
            { letters.next() }.is_some_and(|c| c.is_ascii_alphabetic() || "/!?".contains(c)),
        ),
        Some('&') => {
            let name = &rest[1..];
            let name = name.strip_prefix('#').unwrap_or(name);
            let after = name.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
            usize::from(after.len() < name.len() && after.starts_with(';'))
        }
        Some('*') => run('*'),
        Some('_') => run('_'),
        Some('~') if run('~') > 1 => run('~'),
        _ => 0,
    }
}

/// Escapes words of the page so that they read the same again, and leaves runs that cannot open
/// or close anything (`escapeProse`).
pub(crate) fn escape_prose(text: &str) -> String {
    let formulas = formulas(text);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let space = rest.len() - rest.trim_start().len();
        if space > 0 {
            out.push_str(&rest[..space]);
            at += space;
            continue;
        }
        let end = at + rest.find(char::is_whitespace).unwrap_or(rest.len());
        escape_word(text, at, end, &formulas, &mut out);
        at = end;
    }
    out
}

fn escape_word(text: &str, from: usize, to: usize, formulas: &[(usize, usize)], out: &mut String) {
    let word = &text[from..to];
    let drive = drive_start(word);
    let mut bypass = false;
    let mut escaped = String::new();
    // What stands before the drive path, escaped, and how much of the word it covers.
    let (mut prefix, mut covered) = (String::new(), 0);
    let mut at = 0;
    while at < word.len() {
        let length = marker(text, from + at).min(word.len() - at);
        let letter = word[at..].chars().next().unwrap_or_default();
        if length == 0 {
            escaped.push(letter);
            at += letter.len_utf8();
            continue;
        }
        let matched = &word[at..at + length];
        let before = text[..from + at].chars().next_back();
        let after = text[from + at + length..].chars().next();
        let between = |test: fn(char) -> bool| before.is_some_and(test) && after.is_some_and(test);
        let lone_dollar = matched == "$"
            && !formulas
                .iter()
                .any(|(start, end)| (*start..*end).contains(&(from + at)));
        let bare = lone_dollar
            || (matched == "\\" && after.is_some_and(|c| c != '\n' && c.is_whitespace()))
            || (matched.starts_with(['*', '_', '~']) && between(char::is_whitespace))
            || (matched.starts_with('_') && between(char::is_alphanumeric));
        if bare {
            escaped.push_str(matched);
        } else {
            let replacement: String = matched.chars().flat_map(|c| ['\\', c]).collect();
            if drive.is_none_or(|drive| at < drive) {
                prefix.push_str(&word[covered..at]);
                prefix.push_str(&replacement);
                covered = at + length;
            } else {
                bypass |= if matched == "\\" {
                    after.is_none_or(|c| c == '\n')
                } else {
                    let back = &word[..at];
                    !(length == 1
                        && !(back.len() - back.trim_end_matches('\\').len()).is_multiple_of(2))
                };
            }
            escaped.push_str(&replacement);
        }
        at += length;
    }
    if escaped == word {
        out.push_str(word);
    } else if let Some(drive) = drive
        && !bypass
    {
        prefix.push_str(&word[covered..drive.max(covered)]);
        out.push_str(&drive_colons(&prefix));
        out.push_str(&word[drive.max(covered)..]);
    } else {
        out.push_str(&drive_colons(&escaped));
    }
}

/// `C:\` as `C\:\`, so that it is not read as a path.
fn drive_colons(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (at, letter) in text.char_indices() {
        if letter == ':' && text[at + 1..].starts_with(['\\', '/']) && ends_with_drive(&text[..=at])
        {
            out.push('\\');
        }
        out.push(letter);
    }
    out
}

// Plain text of a cell, for CSV, HTML and chat.

/// A block edge is a soft line boundary, a break a `<br>`, and a space of code stays.
const BREAK: char = '\u{2}';
const KEPT: char = '\u{3}';

fn collect(nodes: &[Node], parts: &mut Vec<String>, image: &mut Option<usize>) {
    for node in nodes {
        match node {
            Node::Text(text) => parts.push(text.replace('\u{a0}', &KEPT.to_string())),
            // Code is verbatim: its spaces can be what is being copied.
            Node::Code(code) => parts.push(
                code.replace('\n', &BREAK.to_string())
                    .replace('\t', &"\u{a0}".repeat(4))
                    .replace(' ', "\u{a0}"),
            ),
            Node::Strong(inside)
            | Node::Emphasis(inside)
            | Node::Struck(inside)
            | Node::Link { inside, .. } => collect(inside, parts, image),
            Node::Image { alt, .. } => {
                if alt.is_empty() {
                    continue;
                }
                // Badges side by side are labels of their own.
                let adjacent =
                    image.is_some_and(|end| parts.iter().skip(end).all(String::is_empty));
                parts.push(if adjacent {
                    format!(" {alt}")
                } else {
                    alt.clone()
                });
                *image = Some(parts.len());
            }
            Node::Break => parts.push(BREAK.to_string()),
        }
    }
}

fn collected(cell: &[Node]) -> String {
    let mut parts = Vec::new();
    collect(cell, &mut parts, &mut None);
    parts.concat()
}

/// HTML's collapsible whitespace as one space.
fn collapsed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut spaced = false;
    for letter in text.chars() {
        let space = matches!(letter, ' ' | '\t' | '\n' | '\r' | '\u{c}');
        if !space {
            out.push(letter);
        } else if !spaced {
            out.push(' ');
        }
        spaced = space;
    }
    out
}

/// The words of a cell on one line, as CSV and chat apps take them.
fn line_of(cell: &[Node]) -> String {
    let mut text = String::new();
    let mut broke = false;
    for letter in collected(cell).chars() {
        if letter != BREAK {
            text.push(letter);
        } else if !broke {
            text.push(' ');
        }
        broke = letter == BREAK;
    }
    collapsed(&text.replace(KEPT, " "))
        .trim_matches(' ')
        .replace('\u{a0}', " ")
}

fn texts(table: &Table) -> Vec<Vec<String>> {
    { table.rows.iter() }
        .map(|row| row.iter().map(|cell| line_of(cell)).collect())
        .collect()
}

fn csv(table: &Table) -> String {
    let field = |value: &String| {
        let quoted =
            value.contains(['"', ',', '\n', '\u{2028}', '\u{2029}']) || value != value.trim();
        if quoted {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.clone()
        }
    };
    let lines: Vec<String> = { texts(table).into_iter() }
        .map(|row| row.iter().map(field).collect::<Vec<_>>().join(","))
        .collect();
    lines.join("\n")
}

// HTML.

// Inline and without a theme: mail clients drop stylesheets, and a copy from a dark window must
// still read on a white page.
const TABLE_STYLE: &str = "border-collapse:collapse";
const CELL_STYLE: &str = "border:1px solid #d0d7de;padding:6px 12px;vertical-align:top";
const HEAD_STYLE: &str = ";background-color:#f6f8fa;color:#1f2328;font-weight:600";

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn html_content(cell: &[Node]) -> String {
    let text = collapsed(&collected(cell));
    let mut html = String::new();
    let mut at_start = true;
    for (index, token) in text.split(BREAK).enumerate() {
        if index > 0 {
            html.truncate(html.trim_end_matches(' ').len());
            html.push_str("<br>");
            at_start = true;
        }
        let token = if at_start {
            token.trim_start_matches(' ')
        } else {
            token
        };
        if token.is_empty() {
            continue;
        }
        let token = token.replace(KEPT, "\u{a0}");
        html.push_str(&escape_html(&token).replace('\u{a0}', "&nbsp;"));
        at_start = false;
    }
    html.truncate(html.trim_end_matches(' ').len());
    html
}

fn side(align: Alignment) -> Option<&'static str> {
    match align {
        Alignment::Left => Some("left"),
        Alignment::Center => Some("center"),
        Alignment::Right => Some("right"),
        Alignment::None => None,
    }
}

fn html(table: &Table) -> String {
    let Some((head, body)) = table.rows.split_first() else {
        return String::new();
    };
    let row = |row: &Vec<Vec<Node>>, tag: &str| {
        let cells: String = { row.iter().enumerate() }
            .map(|(column, cell)| {
                let align = table.aligns.get(column).copied().and_then(side);
                // Head cells start at the start side; a paste target would centre them.
                let align = align.or((tag == "th").then_some("left"));
                let head = if tag == "th" { HEAD_STYLE } else { "" };
                let align = align.map_or_else(String::new, |align| format!(";text-align:{align}"));
                format!(
                    "<{tag} style=\"{CELL_STYLE}{head}{align}\">{}</{tag}>",
                    html_content(cell)
                )
            })
            .collect();
        format!("    <tr>{cells}</tr>")
    };
    let mut lines = vec![
        format!("<table dir=\"ltr\" style=\"{TABLE_STYLE}\">"),
        "  <thead>".to_owned(),
        row(head, "th"),
        "  </thead>".to_owned(),
    ];
    if !body.is_empty() {
        lines.push("  <tbody>".to_owned());
        lines.extend(body.iter().map(|cells| row(cells, "td")));
        lines.push("  </tbody>".to_owned());
    }
    lines.push("</table>".to_owned());
    lines.join("\n")
}

// Aligned text for chat apps.

/// The characters a terminal font draws as pictures (`\p{Emoji_Presentation}`).
#[rustfmt::skip]
const EMOJI: &[(u32, u32)] = &[
    (0x231a, 0x231b), (0x23e9, 0x23ec), (0x23f0, 0x23f0), (0x23f3, 0x23f3), (0x25fd, 0x25fe),
    (0x2614, 0x2615), (0x2648, 0x2653), (0x267f, 0x267f), (0x2693, 0x2693), (0x26a1, 0x26a1),
    (0x26aa, 0x26ab), (0x26bd, 0x26be), (0x26c4, 0x26c5), (0x26ce, 0x26ce), (0x26d4, 0x26d4),
    (0x26ea, 0x26ea), (0x26f2, 0x26f3), (0x26f5, 0x26f5), (0x26fa, 0x26fa), (0x26fd, 0x26fd),
    (0x2705, 0x2705), (0x270a, 0x270b), (0x2728, 0x2728), (0x274c, 0x274c), (0x274e, 0x274e),
    (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797), (0x27b0, 0x27b0), (0x27bf, 0x27bf),
    (0x2b1b, 0x2b1c), (0x2b50, 0x2b50), (0x2b55, 0x2b55), (0x1f004, 0x1f004), (0x1f0cf, 0x1f0cf),
    (0x1f18e, 0x1f18e), (0x1f191, 0x1f19a), (0x1f1e6, 0x1f1ff), (0x1f201, 0x1f201),
    (0x1f21a, 0x1f21a), (0x1f22f, 0x1f22f), (0x1f232, 0x1f236), (0x1f238, 0x1f23a),
    (0x1f250, 0x1f251), (0x1f300, 0x1f320), (0x1f32d, 0x1f335), (0x1f337, 0x1f37c),
    (0x1f37e, 0x1f393), (0x1f3a0, 0x1f3ca), (0x1f3cf, 0x1f3d3), (0x1f3e0, 0x1f3f0),
    (0x1f3f4, 0x1f3f4), (0x1f3f8, 0x1f43e), (0x1f440, 0x1f440), (0x1f442, 0x1f4fc),
    (0x1f4ff, 0x1f53d), (0x1f54b, 0x1f54e), (0x1f550, 0x1f567), (0x1f57a, 0x1f57a),
    (0x1f595, 0x1f596), (0x1f5a4, 0x1f5a4), (0x1f5fb, 0x1f64f), (0x1f680, 0x1f6c5),
    (0x1f6cc, 0x1f6cc), (0x1f6d0, 0x1f6d2), (0x1f6d5, 0x1f6d8), (0x1f6dc, 0x1f6df),
    (0x1f6eb, 0x1f6ec), (0x1f6f4, 0x1f6fc), (0x1f7e0, 0x1f7eb), (0x1f7f0, 0x1f7f0),
    (0x1f90c, 0x1f93a), (0x1f93c, 0x1f945), (0x1f947, 0x1f9ff), (0x1fa70, 0x1fa7c),
    (0x1fa80, 0x1fa8a), (0x1fa8e, 0x1fac6), (0x1fac8, 0x1fac8), (0x1facd, 0x1fadc),
    (0x1fadf, 0x1faea), (0x1faef, 0x1faf8),
];

/// What takes two columns: East Asian wide letters, emoji and keycaps.
fn wide(letter: char) -> bool {
    let code = u32::from(letter);
    matches!(code,
        0xfe0f | 0x20e3 | 0x1100..=0x115f | 0x2e80..=0x3029 | 0x302e..=0x3098 | 0x309b..=0xa4cf
        | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xff60
        | 0xffe0..=0xffe6 | 0x16fe0..=0x16fe3 | 0x16ff0..=0x191d2 | 0x1aff0..=0x1b2fb
        | 0x20000..=0x2fffd | 0x30000..=0x3fffd)
        || EMOJI
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&code))
}

/// A letter that stands on the one before it. Only the common marks are known.
fn joins(letter: char) -> bool {
    matches!(u32::from(letter),
        0x300..=0x36f | 0x483..=0x489 | 0x591..=0x5bd | 0x610..=0x61a | 0x64b..=0x65f
        | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x200c..=0x200d | 0x20d0..=0x20ff | 0x302a..=0x302f
        | 0x3099..=0x309a | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0x1f3fb..=0x1f3ff
        | 0xe0020..=0xe007f)
}

/// The columns a text takes in a fixed font, one or two for each letter a person sees.
fn columns(text: &str) -> usize {
    let mut width = 0;
    let mut letters = text.chars().peekable();
    while let Some(first) = letters.next() {
        let mut twice = wide(first);
        // A flag is two regional letters.
        if ('\u{1f1e6}'..='\u{1f1ff}').contains(&first) {
            letters.next_if(|next| ('\u{1f1e6}'..='\u{1f1ff}').contains(next));
        }
        while let Some(next) = letters.next_if(|next| joins(*next)) {
            twice |= matches!(next, '\u{fe0f}' | '\u{20e3}');
            if next == '\u{200d}' {
                letters.next();
            }
        }
        width += 1 + usize::from(twice);
    }
    width
}

fn padded(text: &str, width: usize, align: Alignment) -> String {
    let gap = width.saturating_sub(columns(text));
    let left = match align {
        Alignment::Right => gap,
        Alignment::Center => gap / 2,
        Alignment::Left | Alignment::None => 0,
    };
    format!("{}{text}{}", " ".repeat(left), " ".repeat(gap - left))
}

fn chat(table: &Table) -> Copied {
    let rows = texts(table);
    let Some((head, body)) = rows.split_first() else {
        return Copied::default();
    };
    let widths: Vec<usize> = (0..head.len())
        .map(|column| {
            { rows.iter() }
                .map(|row| row.get(column).map_or(0, |cell| columns(cell)))
                .max()
                .unwrap_or(0)
                .max(1)
        })
        .collect();
    let line = |cells: &Vec<String>| {
        let padded: Vec<String> = { widths.iter().enumerate() }
            .map(|(column, width)| {
                let text = cells.get(column).map_or("", String::as_str);
                let align = table.aligns.get(column).copied();
                padded(text, *width, align.unwrap_or(Alignment::None))
            })
            .collect();
        padded.join("  ").trim_end().to_owned()
    };
    let rule: Vec<String> = widths.iter().map(|width| "-".repeat(*width)).collect();
    let mut lines = vec![line(head), rule.join("  ")];
    lines.extend(body.iter().map(line));
    let aligned = lines.join("\n");
    let fence = "`".repeat((backticks(&aligned, 3) + 1).max(3));
    Copied {
        text: format!("{fence}\n{aligned}\n{fence}"),
        html: Some(format!(
            "<meta charset=\"utf-8\"><pre>{}</pre>",
            escape_html(&aligned)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Expected {
        source: String,
        markdown: String,
        csv: String,
        html: String,
        chat: String,
        chat_html: String,
    }

    #[test]
    fn every_form_is_upstreams() {
        let cases: Vec<Expected> =
            serde_json::from_str(include_str!("../../tests/upstream/expected/tables.json"))
                .expect("the expectations are read");
        assert!(cases.len() > 20);
        let mut wrong = Vec::new();
        for case in &cases {
            let chat = copy(&case.source, Format::Chat);
            let got = [
                (
                    "markdown",
                    copy(&case.source, Format::Markdown).text,
                    &case.markdown,
                ),
                ("csv", copy(&case.source, Format::Csv).text, &case.csv),
                ("html", copy(&case.source, Format::Html).text, &case.html),
                ("chat", chat.text, &case.chat),
                ("chatHtml", chat.html.unwrap_or_default(), &case.chat_html),
            ];
            for (form, got, want) in got {
                if &got != want {
                    wrong.push(format!(
                        "{form} of {:?}:\n got {got:?}\nwant {want:?}",
                        case.source
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    }

    #[test]
    fn a_link_to_a_file_is_copied_as_it_was_written() {
        let copied = copy(
            "| f |\n|---|\n| [rows.rs](app/rows.rs#L4) |",
            Format::Markdown,
        );
        assert_eq!(copied.text, "| f |\n| --- |\n| [rows.rs](app/rows.rs#L4) |");
    }
}
