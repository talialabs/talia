//! An answer as the web app reads it off the page (`readAssistantText`), from its Markdown: the
//! texts of its blocks with a line break between blocks, and the line breaks its HTML has between
//! elements. Positions of a quote are counted in this.

use rune_markdown::{Event, Options, Parser, Tag};

use super::{Selector, selector, space};

/// A selected part of one of the texts an answer is drawn in.
#[derive(Clone, Copy, Debug)]
pub struct Part<'a> {
    /// What is selected of it, and from which byte of the text.
    pub text: &'a str,
    pub from: usize,
    /// The length of the whole text.
    pub len: usize,
    /// Where the screen has the text: the number of its block, then of each list item around it,
    /// then in a table of its row (the head's is 0) and cell. It tells texts with the same words
    /// apart. Empty when not known.
    pub place: &'a [usize],
}

fn parser(markdown: &str) -> Parser<'_> {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    Parser::new_ext(markdown, options)
}

/// Whether a chip at this byte would be part of a code block (`isInsideMarkdownCode`). A fence
/// that was not closed goes on past the last byte.
pub(crate) fn in_code(markdown: &str, at: usize) -> bool {
    parser(markdown).into_offset_iter().any(|(event, range)| {
        if !matches!(event, Event::Start(Tag::CodeBlock(_))) || at <= range.start {
            return false;
        }
        let block = markdown[range.clone()].trim_end();
        let closed = block.lines().count() > 1 && block.lines().last().is_some_and(super::fence);
        // A closed block ends with its fence, not with the line break after it.
        if closed {
            at < range.start + block.len()
        } else {
            at <= range.end
        }
    })
}

/// What an element of the page is, as far as the reading cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Name {
    Root,
    /// A paragraph; `true` in a tight list, where the page has none.
    Paragraph(bool),
    /// A list or a quotation: line breaks between and around its children.
    Spread,
    Item,
    Table,
    /// Of a table; the head is one too.
    Row,
    Cell,
    /// Another element that starts and ends a line: headings, code, rules.
    Block,
    Break,
    Inline,
    /// Not read: a picture, a checkbox.
    Left,
}

#[derive(Debug)]
enum Node {
    /// Words of the answer.
    Text(String),
    /// A line break of the HTML, which no text on the screen has.
    Space(&'static str),
    Element(Name, Vec<Node>),
}

fn name(tag: &Tag) -> Name {
    match tag {
        Tag::Paragraph => Name::Paragraph(false),
        Tag::List(_) | Tag::BlockQuote(_) => Name::Spread,
        Tag::Item => Name::Item,
        Tag::Heading { .. } | Tag::CodeBlock(_) => Name::Block,
        Tag::Table(_) => Name::Table,
        // The page has a `tr` in its head, and no element that the reading minds around it.
        Tag::TableHead | Tag::TableRow => Name::Row,
        Tag::TableCell => Name::Cell,
        Tag::Image { .. } | Tag::HtmlBlock => Name::Left,
        _ => Name::Inline,
    }
}

fn tree(markdown: &str) -> Node {
    let mut stack = vec![(Name::Root, Vec::new())];
    for event in parser(markdown) {
        let node = match event {
            Event::Start(tag) => {
                stack.push((name(&tag), Vec::new()));
                continue;
            }
            Event::End(_) => {
                let Some((name, children)) = stack.pop() else {
                    continue;
                };
                Node::Element(name, children)
            }
            Event::Text(text) | Event::Code(text) => Node::Text(text.to_string()),
            Event::InlineMath(text) | Event::DisplayMath(text) => Node::Text(text.to_string()),
            Event::SoftBreak => Node::Text("\n".to_owned()),
            Event::HardBreak => {
                if let Some((_, children)) = stack.last_mut() {
                    children.push(Node::Element(Name::Break, Vec::new()));
                }
                Node::Text("\n".to_owned())
            }
            Event::Rule => Node::Element(Name::Block, Vec::new()),
            Event::TaskListMarker(_) => Node::Space(" "),
            _ => continue,
        };
        if let Some((_, children)) = stack.last_mut() {
            children.push(node);
        }
    }
    let (name, children) = stack.swap_remove(0);
    html(Node::Element(name, children))
}

/// Line breaks between the children, and with `around` also before and after them.
fn wrapped(children: Vec<Node>, around: bool) -> Vec<Node> {
    let mut out = Vec::with_capacity(children.len() * 2 + 2);
    let any = !children.is_empty();
    if around {
        out.push(Node::Space("\n"));
    }
    for (index, child) in children.into_iter().enumerate() {
        if index > 0 {
            out.push(Node::Space("\n"));
        }
        out.push(child);
    }
    if around && any {
        out.push(Node::Space("\n"));
    }
    out
}

fn is_block(node: &Node) -> bool {
    !matches!(
        node,
        Node::Text(_) | Node::Space(_) | Node::Element(Name::Inline | Name::Break | Name::Left, _)
    )
}

/// An item's children as the page has them: the words of a tight one without a paragraph.
fn item(children: Vec<Node>) -> Vec<Node> {
    let loose = { children.iter() }.any(|one| matches!(one, Node::Element(Name::Paragraph(_), _)));
    let mut grouped: Vec<Node> = Vec::with_capacity(children.len());
    for child in children {
        if loose || is_block(&child) {
            grouped.push(child);
        } else if let Some(Node::Element(Name::Paragraph(true), words)) = grouped.last_mut() {
            words.push(child);
        } else {
            grouped.push(Node::Element(Name::Paragraph(true), vec![child]));
        }
    }
    let paragraph = |one: &Node| matches!(one, Node::Element(Name::Paragraph(_), _));
    let tail = grouped.last().is_some_and(|last| loose || !paragraph(last));
    let mut out = Vec::new();
    for (index, child) in grouped.into_iter().enumerate() {
        if loose || index != 0 || !paragraph(&child) {
            out.push(Node::Space("\n"));
        }
        match child {
            Node::Element(Name::Paragraph(true), words) => out.extend(words),
            other => out.push(other),
        }
    }
    if tail {
        out.push(Node::Space("\n"));
    }
    out
}

fn html(node: Node) -> Node {
    let Node::Element(name, children) = node else {
        return node;
    };
    let children: Vec<Node> = children.into_iter().map(html).collect();
    let children = match name {
        Name::Root => wrapped(children, false),
        Name::Spread => wrapped(children, true),
        Name::Item => item(children),
        _ => children,
    };
    Node::Element(name, children)
}

/// The words of one block: what a text on the screen shows, and where its bytes stand in the whole.
#[derive(Debug, Default)]
struct Leaf {
    /// Its numbers, as in [`Part::place`].
    chain: Vec<usize>,
    visible: String,
    /// Where each piece starts, in `visible` and in the whole.
    at: Vec<(usize, usize)>,
}

#[derive(Debug, Default)]
struct Reading {
    text: String,
    leaves: Vec<Leaf>,
    open: bool,
    separator: bool,
    chain: Vec<usize>,
}

impl Reading {
    fn append(&mut self, piece: &str, said: bool) {
        if self.separator && !self.text.is_empty() {
            self.text.push('\n');
        }
        self.separator = false;
        if said {
            if !self.open {
                self.leaves.push(Leaf {
                    chain: self.chain.clone(),
                    ..Leaf::default()
                });
                self.open = true;
            }
            if let Some(leaf) = self.leaves.last_mut() {
                leaf.at.push((leaf.visible.len(), self.text.len()));
                leaf.visible.push_str(piece);
            }
        }
        self.text.push_str(piece);
    }

    fn visit(&mut self, node: &Node) {
        match node {
            Node::Text(text) if !text.is_empty() => self.append(text, true),
            Node::Text(_) => {}
            Node::Space(text) => self.append(text, false),
            Node::Element(Name::Left, _) => {}
            Node::Element(name, children) => {
                let block = !matches!(name, Name::Inline | Name::Break);
                if block || *name == Name::Break {
                    self.separator = true;
                }
                if block {
                    self.open = false;
                }
                // Blocks are numbered in the answer, items in their list, rows in their table and
                // cells in their row.
                let mut number = 0;
                for child in children {
                    let counted = matches!(
                        (name, child),
                        (Name::Root, Node::Element(..))
                            | (Name::Spread, Node::Element(Name::Item, _))
                            | (Name::Table, Node::Element(Name::Row, _))
                            | (Name::Row, Node::Element(Name::Cell, _))
                    );
                    if counted {
                        self.chain.push(number);
                        number += 1;
                    }
                    self.visit(child);
                    if counted {
                        self.chain.pop();
                    }
                }
                if block {
                    self.separator = true;
                    self.open = false;
                }
            }
        }
    }
}

/// How many blocks an answer has, for numbering those of a text that goes on from it.
#[must_use]
pub fn blocks(markdown: &str) -> usize {
    match tree(markdown) {
        Node::Element(_, children) => { children.iter() }
            .filter(|child| matches!(child, Node::Element(..)))
            .count(),
        Node::Text(_) | Node::Space(_) => 0,
    }
}

fn read(markdown: &str) -> Reading {
    let mut reading = Reading::default();
    reading.visit(&tree(markdown));
    reading
}

/// The whole answer as the web app reads it.
#[cfg(test)]
pub(super) fn text(markdown: &str) -> String {
    read(markdown).text
}

impl Leaf {
    /// The byte of the whole that byte `at` of this block is; with `end`, where a part ends there.
    fn place(&self, at: usize, end: bool) -> Option<usize> {
        let mut found = None;
        for &(visible, whole) in &self.at {
            if visible < at || visible == at && !end {
                found = Some(whole + (at - visible));
            }
        }
        found
    }
}

/// How much of a response a reply carries, in UTF-16 units: enough to know it by.
const OPENING: usize = 300;

/// The selector of how an answer starts (`captureAssistantMessageOpening`). One that renders no
/// text, such as an image, is taken as written.
#[must_use]
pub fn opening(markdown: &str) -> Option<Selector> {
    let read = read(markdown).text;
    let text = if read.trim_matches(space).is_empty() {
        markdown
    } else {
        &read
    };
    let from = text.len() - text.trim_start_matches(space).len();
    let mut units = 0;
    let taken = text[from..].chars().take_while(|letter| {
        units += letter.len_utf16();
        units <= OPENING
    });
    let to = from + taken.map(char::len_utf8).sum::<usize>();
    selector(text, from, to.min(text.trim_end_matches(space).len()))
}

/// Blanks for line breaks, byte for byte: a screen shows a line break of the source as a blank.
fn level(text: &str) -> String {
    text.replace(['\n', '\t', '\r'], " ")
}

/// Where in `leaves` the words of a part are: the block and byte that fit the part best, from
/// `after` on. What is drawn can have bytes of its own, such as the room around code in a line, so
/// the block's length and the byte need not be exact.
fn find(leaves: &[Leaf], part: Part, words: &str, after: (usize, usize)) -> Option<(usize, usize)> {
    let words = level(words);
    // A block in the screen's place comes before one that fits better elsewhere.
    let mut best: Option<((bool, usize), (usize, usize))> = None;
    for (index, leaf) in leaves.iter().enumerate().skip(after.0) {
        let visible = level(&leaf.visible);
        let elsewhere = !part.place.is_empty() && leaf.chain != part.place;
        let off = visible.len().abs_diff(part.len);
        for (at, _) in visible.match_indices(&words) {
            if (index, at) < after {
                continue;
            }
            let score = (elsewhere, off + at.abs_diff(part.from));
            if best.is_none_or(|(known, _)| score < known) {
                best = Some((score, (index, at)));
            }
        }
    }
    best.map(|(_, place)| place)
}

/// The selector of what is selected of an answer: `parts` in the order they stand.
#[must_use]
pub fn selected(markdown: &str, parts: &[Part]) -> Option<Selector> {
    let reading = read(markdown);
    let mut after = (0, 0);
    let (mut from, mut to) = (None, None);
    for part in parts {
        let words = part.text.trim_matches(space);
        if words.is_empty() {
            continue;
        }
        let (index, at) = find(&reading.leaves, *part, words, after)?;
        let leaf = &reading.leaves[index];
        // The blanks around the words are part of what was selected.
        let lead = part.text.len() - part.text.trim_start_matches(space).len();
        let trail = part.text.len() - part.text.trim_end_matches(space).len();
        let start = at.saturating_sub(lead);
        let end = (at + words.len() + trail).min(leaf.visible.len());
        if from.is_none() {
            from = Some(leaf.place(start, false)?);
        }
        to = Some(leaf.place(end, true)?);
        after = (index, at + words.len());
    }
    selector(&reading.text, from?, to?)
}
