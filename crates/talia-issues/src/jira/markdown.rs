//! Markdown as the tree upstream's parser (`remark-parse` with `remark-gfm`)
//! makes of it, as far as [`adf`](super::adf) reads it: adjacent text is one
//! node, every item's text is in a paragraph, and bare addresses are links.

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

/// How deep the tree may nest. Whatever reads it calls itself for each level,
/// and one that outgrows its thread's stack ends the whole server. What is
/// deeper is one text, as it is written.
pub(super) const LEVELS: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Root,
    Paragraph,
    Heading(u8),
    Code {
        language: Option<String>,
        value: String,
    },
    ThematicBreak,
    Blockquote,
    /// The number an ordered list starts at; `None` for a bullet list.
    List(Option<u64>),
    /// Whether its box is ticked; `None` without one.
    Item(Option<bool>),
    Table,
    Row,
    Cell,
    /// A block of HTML.
    Html(String),
    InlineHtml(String),
    Text(String),
    InlineCode(String),
    Strong,
    Emphasis,
    Delete,
    Link(String),
    Image(String),
    Break,
    /// Read through: only its children count.
    Other,
}

#[derive(Clone, Debug)]
pub(super) struct Node {
    pub(super) kind: Kind,
    /// Where it starts, in UTF-16 code units as JavaScript counts.
    pub(super) offset: usize,
    pub(super) children: Vec<Node>,
}

impl Node {
    fn new(kind: Kind, offset: usize) -> Self {
        Self {
            kind,
            offset,
            children: Vec::new(),
        }
    }

    pub(super) fn plain_text(&self) -> String {
        match &self.kind {
            Kind::Text(value) | Kind::InlineCode(value) => value.clone(),
            _ => self.children.iter().map(Node::plain_text).collect(),
        }
    }

    fn is_inline(&self) -> bool {
        matches!(
            self.kind,
            Kind::InlineHtml(_)
                | Kind::Text(_)
                | Kind::InlineCode(_)
                | Kind::Strong
                | Kind::Emphasis
                | Kind::Delete
                | Kind::Link(_)
                | Kind::Image(_)
                | Kind::Break
        )
    }

    /// Appends a child, text to the text before it.
    fn push(&mut self, child: Node) {
        if let (
            Kind::Text(more),
            Some(Node {
                kind: Kind::Text(text),
                ..
            }),
        ) = (&child.kind, self.children.last_mut())
        {
            text.push_str(more);
            return;
        }
        self.children.push(child);
    }

    /// A tight list's items hold their text bare; the tree upstream reads has
    /// it in a paragraph.
    fn wrap_inline(&mut self) {
        let mut wrapped: Vec<Node> = Vec::new();
        let mut open = false;
        for child in std::mem::take(&mut self.children) {
            if !child.is_inline() {
                open = false;
                wrapped.push(child);
                continue;
            }
            if !open {
                wrapped.push(Node::new(Kind::Paragraph, child.offset));
                open = true;
            }
            if let Some(paragraph) = wrapped.last_mut() {
                paragraph.children.push(child);
            }
        }
        self.children = wrapped;
    }
}

/// Whether an element that starts below [`LEVELS`] is read as text. An item
/// goes with its list, and a row and a cell with their table.
fn is_text_below(tag: &Tag<'_>) -> bool {
    !matches!(
        tag,
        Tag::Item | Tag::TableHead | Tag::TableRow | Tag::TableCell
    )
}

/// What an element is that is not read further.
fn as_written(tag: &Tag<'_>, written: &str, offset: usize) -> Node {
    let text = Kind::Text(written.trim_end_matches('\n').to_owned());
    let text = Node::new(text, offset);
    if matches!(
        tag,
        Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
    ) {
        return text;
    }
    let mut paragraph = Node::new(Kind::Paragraph, offset);
    paragraph.push(text);
    paragraph
}

fn opened(tag: Tag<'_>) -> Kind {
    match tag {
        Tag::Paragraph => Kind::Paragraph,
        Tag::Heading { level, .. } => Kind::Heading(level as u8),
        Tag::BlockQuote(_) => Kind::Blockquote,
        Tag::CodeBlock(kind) => Kind::Code {
            language: match kind {
                CodeBlockKind::Fenced(info) => {
                    info.split_whitespace().next().map(ToOwned::to_owned)
                }
                CodeBlockKind::Indented => None,
            },
            value: String::new(),
        },
        Tag::HtmlBlock => Kind::Html(String::new()),
        Tag::List(start) => Kind::List(start),
        Tag::Item => Kind::Item(None),
        Tag::Table(_) => Kind::Table,
        Tag::TableHead | Tag::TableRow => Kind::Row,
        Tag::TableCell => Kind::Cell,
        Tag::Emphasis => Kind::Emphasis,
        Tag::Strong => Kind::Strong,
        Tag::Strikethrough => Kind::Delete,
        Tag::Link {
            link_type,
            dest_url,
            ..
        } => Kind::Link(match link_type {
            LinkType::Email => format!("mailto:{dest_url}"),
            _ => dest_url.into_string(),
        }),
        Tag::Image { dest_url, .. } => Kind::Image(dest_url.into_string()),
        _ => Kind::Other,
    }
}

pub(super) fn parse(source: &str) -> Node {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    let mut stack = vec![Node::new(Kind::Root, 0)];
    let offset_at = |byte: usize| {
        source
            .get(..byte)
            .map_or(0, |head| head.encode_utf16().count())
    };
    // How many elements are open inside one that is not read further, with it.
    let mut unread = 0_usize;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        if unread > 0 {
            match event {
                Event::Start(_) => unread += 1,
                Event::End(_) => unread -= 1,
                _ => {}
            }
            continue;
        }
        let offset = offset_at(range.start);
        let leaf = match event {
            Event::Start(tag) if stack.len() > LEVELS && is_text_below(&tag) => {
                unread = 1;
                let written = source.get(range).unwrap_or_default();
                if let Some(parent) = stack.last_mut() {
                    parent.push(as_written(&tag, written, offset));
                }
                continue;
            }
            Event::Start(tag) => {
                stack.push(Node::new(opened(tag), offset));
                continue;
            }
            Event::End(end) => {
                let Some(mut node) = stack.pop() else {
                    continue;
                };
                if matches!(end, TagEnd::Item) {
                    node.wrap_inline();
                    // A box with nothing after it is only its text upstream.
                    if matches!(node.kind, Kind::Item(Some(_))) && node.children.is_empty() {
                        let written = source.get(range.clone()).unwrap_or_default();
                        let from = written.find('[').unwrap_or_default();
                        let text = written.get(from..from + 3).unwrap_or_default();
                        let mut paragraph = Node::new(Kind::Paragraph, offset);
                        paragraph.push(Node::new(Kind::Text(text.to_owned()), offset));
                        node.kind = Kind::Item(None);
                        node.children.push(paragraph);
                    }
                }
                match &mut node.kind {
                    Kind::Code { value, .. } => {
                        if value.ends_with('\n') {
                            value.pop();
                        }
                    }
                    Kind::Html(value) => {
                        value.truncate(value.trim_end_matches('\n').len());
                    }
                    _ => {}
                }
                // A row the table had to fill: upstream keeps the cells written.
                if matches!(node.kind, Kind::Cell) && range.is_empty() {
                    continue;
                }
                if let Some(parent) = stack.last_mut() {
                    parent.push(node);
                }
                continue;
            }
            Event::Text(text) => match stack.last_mut().map(|node| &mut node.kind) {
                Some(Kind::Code { value, .. }) => {
                    value.push_str(&text);
                    continue;
                }
                _ => Kind::Text(text.into_string()),
            },
            Event::Code(code) => Kind::InlineCode(code.into_string()),
            Event::Html(html) => match stack.last_mut().map(|node| &mut node.kind) {
                Some(Kind::Html(value)) => {
                    value.push_str(&html);
                    continue;
                }
                _ => Kind::Html(html.into_string()),
            },
            Event::InlineHtml(html) => Kind::InlineHtml(html.into_string()),
            Event::SoftBreak => Kind::Text("\n".to_owned()),
            Event::HardBreak => Kind::Break,
            Event::Rule => Kind::ThematicBreak,
            Event::TaskListMarker(done) => {
                let item = stack.iter_mut().rev();
                if let Some(node) = item
                    .into_iter()
                    .find(|node| matches!(node.kind, Kind::Item(_)))
                {
                    node.kind = Kind::Item(Some(done));
                }
                continue;
            }
            Event::FootnoteReference(_) => Kind::Other,
            Event::InlineMath(_) | Event::DisplayMath(_) => continue,
        };
        if let Some(parent) = stack.last_mut() {
            parent.push(Node::new(leaf, offset));
        }
    }
    let mut root = stack.swap_remove(0);
    link_bare(&mut root);
    root
}

/// Where a bare address starts and ends in a text, and what it links to.
struct Found {
    start: usize,
    end: usize,
    url: String,
}

fn domain_end(text: &str) -> usize {
    text.find(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(text.len())
}

/// A domain's last two parts hold no `_`.
fn good_domain(domain: &str) -> bool {
    let mut parts = domain.trim_end_matches('.').rsplit('.');
    !domain.is_empty()
        && !parts.next().is_some_and(|part| part.contains('_'))
        && !parts.next().is_some_and(|part| part.contains('_'))
}

/// How much of a run up to whitespace or `<` belongs to the address: not the
/// punctuation that ends a sentence, a parenthesis it did not open, or a
/// character reference.
fn address_len(run: &str) -> usize {
    let mut end = run
        .find(|c: char| c.is_whitespace() || c == '<')
        .unwrap_or(run.len());
    loop {
        let head = &run[..end];
        let Some(last) = head.chars().next_back() else {
            return end;
        };
        let cut = match last {
            '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | '\'' | '"' | ']' => 1,
            ')' if head.matches(')').count() > head.matches('(').count() => 1,
            ';' => match head[..end - 1].rfind('&') {
                Some(at)
                    if at + 1 < end - 1
                        && head[at + 1..end - 1]
                            .chars()
                            .all(|c| c.is_ascii_alphabetic()) =>
                {
                    end - at
                }
                _ => return end,
            },
            _ => return end,
        };
        end -= cut;
    }
}

fn web_address(text: &str, at: usize) -> Option<Found> {
    let rest = &text[at..];
    let before = text[..at].chars().next_back();
    let starts = |prefix: &str| {
        rest.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    };
    let (skip, scheme) = if starts("www.") {
        let allowed = |c: char| c.is_whitespace() || matches!(c, '(' | '*' | '_' | '[' | ']' | '~');
        if !before.is_none_or(allowed) {
            return None;
        }
        (0, "http://")
    } else {
        let skip = ["http://", "https://"].iter().find(|p| starts(p))?.len();
        if before.is_some_and(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        (skip, "")
    };
    let domain = &rest[skip..domain_end(&rest[skip..]) + skip];
    if !good_domain(domain) || !domain.starts_with(char::is_alphanumeric) {
        return None;
    }
    let len = address_len(rest);
    (len > skip).then(|| Found {
        start: at,
        end: at + len,
        url: format!("{scheme}{}", &rest[..len]),
    })
}

fn email(text: &str, at: usize) -> Option<Found> {
    let local = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | '_');
    let head = &text[..at];
    let start = head.trim_end_matches(local).len();
    if start == at || text[..start].ends_with('/') {
        return None;
    }
    let tail = &text[at + 1..];
    let len = tail
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(tail.len());
    let domain = tail[..len].trim_end_matches('.');
    let dotted = domain.split('.').count() > 1 && domain.split('.').all(|part| !part.is_empty());
    if !dotted || domain.ends_with(['-', '_']) || domain.ends_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let end = at + 1 + domain.len();
    Some(Found {
        start,
        end,
        url: format!("mailto:{}", &text[start..end]),
    })
}

/// The first bare address of a text (GFM's autolink literals).
fn bare_address(text: &str) -> Option<Found> {
    let mut starts = text.char_indices();
    starts.find_map(|(at, c)| match c {
        'h' | 'H' | 'w' | 'W' => web_address(text, at),
        '@' => email(text, at),
        _ => None,
    })
}

fn link_bare(node: &mut Node) {
    if matches!(node.kind, Kind::Link(_) | Kind::Image(_)) {
        return;
    }
    let mut children = Vec::new();
    for mut child in std::mem::take(&mut node.children) {
        let Kind::Text(value) = &child.kind else {
            link_bare(&mut child);
            children.push(child);
            continue;
        };
        let mut rest = value.as_str();
        while let Some(found) = bare_address(rest) {
            if found.start > 0 {
                let head = Kind::Text(rest[..found.start].to_owned());
                children.push(Node::new(head, child.offset));
            }
            let mut link = Node::new(Kind::Link(found.url), child.offset);
            let shown = Kind::Text(rest[found.start..found.end].to_owned());
            link.children.push(Node::new(shown, child.offset));
            children.push(link);
            rest = &rest[found.end..];
        }
        if !rest.is_empty() {
            children.push(Node::new(Kind::Text(rest.to_owned()), child.offset));
        }
    }
    node.children = children;
}
