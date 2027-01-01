//! The text of a message as the chat shows it, one entry per block
//! (`shared/threadFindText.ts`): what find in a thread searches.
//!
//! Plain prose is split as upstream splits it. Other Markdown is parsed and
//! walked as upstream walks the rendered tree; the chat's less common
//! rewrites are not reproduced (see `docs/design/as-built/talia-search.md`).

use std::sync::LazyLock;

use pulldown_cmark::{CowStr, Event, Options, Parser, Tag, TagEnd};
use regress::Regex;

use super::links::{self, regex};
use super::proposed;

const ATTACHMENT_ONLY: &str = "[User attached one or more files without additional text. \
     Respond using the conversation context and the attached files.]";

/// Text in these never joins the text before it (`threadFindBlockTags.ts`).
const BLOCK_TAGS: [&str; 38] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "br",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "th",
    "thead",
    "tr",
    "ul",
    "caption",
    "tfoot",
];

/// Media the chat shows as itself, not as a file chip.
const MEDIA: [&str; 16] = [
    "png", "jpg", "jpeg", "gif", "webp", "svg", "avif", "bmp", "ico", "mp4", "webm", "mov", "mp3",
    "wav", "ogg", "m4a",
];

/// How deep the elements of a message may nest. The tree is built and walked by
/// functions that call themselves, and one that outgrows its thread's stack
/// ends the whole server.
const LEVELS: usize = 128;

static DISQUALIFIER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"[\u0000-\u0009\u000B-\u001F\u007F\uFEFF*~<\\\/@★\p{Sc}]|&(?:#|[a-z][a-z0-9]*;)|(?:^|\n)(?: |[#>=:]|\| *[:\-]|[+\-](?!\d)|\d{1,9}[.)](?:[ \n]|$))| (?=\n|$)|\][(:]|:[A-Za-z:]|\bwww\.|\b(?:mailto|xmpp):",
        "iu",
    )
});
static UNSAFE_UNDERSCORE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?<![a-z0-9])_|_(?![a-z0-9])|_www\.", "i"));
static WORD_SPAN: LazyLock<Regex> = LazyLock::new(|| regex(r"`(\w+)`", "g"));
static INSIGHT: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^★ Insight(?:\s|─)|(?<![^\r\n])`★ Insight[ \t]+─{3,}`[ \t]*(?![^\r\n])",
        "mu",
    )
});
static INSIGHT_OPEN: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^( {0,3})(`?)★ Insight[ \t]+─{3,}\2[ \t]*$", "u"));
static INSIGHT_CLOSE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^( {0,3})(`?)─{3,}\2[ \t]*$", "u"));
/// `$name` in prose (`SKILL_MENTION_PATTERN`).
static SKILL: LazyLock<Regex> = LazyLock::new(|| {
    let script = r"(?=[\u3000-\u303f\uff00-\uffef\u060c\u061b\u061f\u06d4])[\p{P}\p{S}]";
    let amount = r"[0-9][0-9_]*(?:[kK]|[mMbBtT]n?|[eE][0-9]+)?";
    let end = format!(r"\s|$|{script}");
    let punctuation = r#"*~.,;:!?…)\]}"'’”»`"#;
    regex(
        &format!(
            r"((?:^|\s|{script})[*~]*)\p{{Sc}}(?!{amount}(?:-{amount})?(?![a-zA-Z0-9_\-]|:[a-zA-Z0-9_\-]))(?=[a-zA-Z0-9:_\-]*[a-zA-Z])([a-zA-Z0-9][a-zA-Z0-9_\-]*(?::[a-zA-Z0-9_\-]+)*)(?={end}|[{punctuation}]+(?={end}))"
        ),
        "u",
    )
});

/// A skill the provider knows, which the chat shows by its display name.
#[derive(Clone, Debug)]
pub(crate) struct Skill {
    pub(crate) name: String,
    pub(crate) display_name: Option<String>,
}

/// What rendering depends on besides the text.
#[derive(Clone, Copy)]
pub(crate) struct Context<'a> {
    /// The folder relative links are read from.
    pub(crate) cwd: Option<&'a str>,
    pub(crate) skills: &'a [Skill],
}

/// How a message is shown.
#[derive(Clone, Copy)]
struct Mode {
    user: bool,
    /// A line ending starts a new line.
    breaks: bool,
}

/// `plainTextThreadFindSegments`: `None` when the text needs the parser.
fn plain(markdown: &str, preserve_breaks: bool) -> Option<Vec<String>> {
    let mut markdown = markdown.replace("\r\n", "\n");
    if DISQUALIFIER.find(&markdown).is_some()
        || (markdown.contains('_') && UNSAFE_UNDERSCORE.find(&markdown).is_some())
    {
        return None;
    }
    if markdown.contains('`') {
        if markdown.contains("``") {
            return None;
        }
        markdown = WORD_SPAN.replace_all(&markdown, "$1");
        if markdown.contains('`') {
            return None;
        }
    }
    let trimmed = markdown.trim_matches('\n');
    let mut segments = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut finish = |lines: &mut Vec<&str>| {
        if preserve_breaks {
            for (at, line) in lines.iter().enumerate() {
                if !talia_prims::js::trim(line).is_empty() {
                    segments.push(match at {
                        0 => (*line).to_owned(),
                        _ => format!(" {line}"),
                    });
                }
            }
        } else {
            let joined = lines.join(" ");
            if !talia_prims::js::trim(&joined).is_empty() {
                segments.push(joined);
            }
        }
        lines.clear();
    };
    for line in trimmed.split('\n') {
        match line.is_empty() {
            true => finish(&mut paragraph),
            false => paragraph.push(line),
        }
    }
    finish(&mut paragraph);
    Some(segments)
}

enum Node {
    Element {
        tag: &'static str,
        href: Option<String>,
        alt: String,
        children: Vec<Node>,
    },
    Text(String),
    /// HTML shown as written, in a user's message.
    Raw(String),
}

fn element(tag: &'static str, children: Vec<Node>) -> Node {
    Node::Element {
        tag,
        href: None,
        alt: String::new(),
        children,
    }
}

fn block_tag(name: &str) -> Option<&'static str> {
    BLOCK_TAGS.into_iter().find(|tag| *tag == name)
}

/// Joins text to the text before it, as one node of the parsed tree holds it.
fn push_text(children: &mut Vec<Node>, text: &str) {
    match children.last_mut() {
        Some(Node::Text(last)) => last.push_str(text),
        _ => children.push(Node::Text(text.to_owned())),
    }
}

/// What `&name;` reads as, by the Markdown parser's own table.
fn entity(name: &str) -> Option<String> {
    let digits = name.strip_prefix('#').unwrap_or(name);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let source = format!("&{name};");
    let read: String = Parser::new(&source)
        .filter_map(|event| match event {
            Event::Text(text) => Some(text.into_string()),
            _ => None,
        })
        .collect();
    Some(read).filter(|read| !read.is_empty() && *read != source)
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let found = rest
            .find(';')
            .filter(|&end| end <= 33)
            .and_then(|end| Some((end, entity(&rest[1..end])?)));
        match found {
            Some((end, read)) => {
                out.push_str(&read);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text of HTML in an assistant's message: tags go, their text stays.
fn html(source: &str, children: &mut Vec<Node>) {
    let mut rest = source;
    while let Some(at) = rest.find('<') {
        if at > 0 {
            push_text(children, &decode_entities(&rest[..at]));
        }
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        let tag = rest[1..].trim_start_matches('/');
        let name: String = tag
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let closing = rest.starts_with("</");
        let end = rest.find('>');
        let (false, Some(end)) = (name.is_empty() && !rest.starts_with("<!"), end) else {
            push_text(children, "<");
            rest = &rest[1..];
            continue;
        };
        rest = &rest[end + 1..];
        if !closing && matches!(name.as_str(), "script" | "style") {
            let close = format!("</{name}");
            let at = rest.to_ascii_lowercase().find(&close).unwrap_or(rest.len());
            rest = &rest[at..];
            continue;
        }
        if let Some(tag) = block_tag(&name) {
            children.push(element(tag, Vec::new()));
        }
    }
    if !rest.is_empty() {
        push_text(children, &decode_entities(rest));
    }
}

struct Builder<'a> {
    events: std::vec::IntoIter<Event<'a>>,
    mode: Mode,
    /// Footnotes in the order first referred to, with their content.
    referred: Vec<String>,
    notes: Vec<(String, Vec<Node>)>,
}

impl<'a> Builder<'a> {
    /// The nodes up to the end of the open tag.
    fn children(&mut self) -> Vec<Node> {
        let mut children = Vec::new();
        while let Some(event) = self.events.next() {
            match event {
                Event::End(_) => break,
                Event::Start(tag) => self.start(tag, &mut children),
                Event::Text(text) => push_text(&mut children, &text),
                Event::Code(code) => children.push(element("code", vec![Node::Text(code.into())])),
                Event::InlineHtml(source) | Event::Html(source) => self.raw(source, &mut children),
                Event::SoftBreak if !self.mode.breaks => push_text(&mut children, "\n"),
                Event::SoftBreak | Event::HardBreak => {
                    children.push(element("br", Vec::new()));
                    children.push(Node::Text("\n".to_owned()));
                }
                Event::Rule => children.push(element("hr", Vec::new())),
                Event::TaskListMarker(_) => {
                    children.push(element("input", Vec::new()));
                    children.push(Node::Text(" ".to_owned()));
                }
                Event::FootnoteReference(label) => {
                    let label = label.to_string();
                    let number = match self.referred.iter().position(|l| *l == label) {
                        Some(at) => at + 1,
                        None => {
                            self.referred.push(label);
                            self.referred.len()
                        }
                    };
                    let number = Node::Text(number.to_string());
                    children.push(element("sup", vec![element("a", vec![number])]));
                }
                _ => {}
            }
        }
        children
    }

    fn raw(&self, source: CowStr<'a>, children: &mut Vec<Node>) {
        match self.mode.user {
            true => children.push(Node::Raw(source.into())),
            false => html(&source, children),
        }
    }

    fn start(&mut self, tag: Tag<'a>, children: &mut Vec<Node>) {
        let node = match tag {
            Tag::Paragraph => element("p", self.children()),
            Tag::Heading { level, .. } => {
                let names = ["h1", "h2", "h3", "h4", "h5", "h6"];
                element(names[level as usize - 1], self.children())
            }
            Tag::BlockQuote(_) => element("blockquote", self.children()),
            Tag::CodeBlock(_) => {
                let mut code = self.children();
                // The parsed tree ends a code block's text with a line ending.
                if let Some(Node::Text(text)) = code.last_mut()
                    && !text.ends_with('\n')
                {
                    text.push('\n');
                }
                element("pre", vec![element("code", code)])
            }
            Tag::HtmlBlock => {
                let mut source = String::new();
                for event in self.events.by_ref() {
                    match event {
                        Event::End(TagEnd::HtmlBlock) => break,
                        Event::Html(line) | Event::Text(line) => source.push_str(&line),
                        _ => {}
                    }
                }
                // The parsed tree keeps no line ending at the end of the block.
                let source = source.strip_suffix('\n').unwrap_or(&source).to_owned();
                self.raw(source.into(), children);
                return;
            }
            Tag::List(start) => {
                let tag = if start.is_some() { "ol" } else { "ul" };
                element(tag, self.children())
            }
            Tag::Item => element("li", item(self.children())),
            Tag::Table(_) => element("table", self.children()),
            Tag::TableHead => element("thead", vec![element("tr", self.children())]),
            Tag::TableRow => element("tr", self.children()),
            Tag::TableCell => element("td", self.children()),
            Tag::Emphasis => element("em", self.children()),
            Tag::Strong => element("strong", self.children()),
            Tag::Strikethrough => element("del", self.children()),
            Tag::Link { dest_url, .. } => Node::Element {
                tag: "a",
                href: Some(dest_url.into()),
                alt: String::new(),
                children: self.children(),
            },
            Tag::Image { dest_url, .. } => {
                let mut alt = String::new();
                label_text(&self.children(), &mut alt);
                Node::Element {
                    tag: "img",
                    href: Some(dest_url.into()),
                    alt,
                    children: Vec::new(),
                }
            }
            Tag::FootnoteDefinition(label) => {
                let content = self.children();
                self.notes.push((label.into(), content));
                return;
            }
            _ => element("span", self.children()),
        };
        children.push(node);
    }

    /// The footnotes section, whose heading only screen readers get.
    fn footnotes(&mut self) -> Option<Node> {
        let mut items = Vec::new();
        for label in std::mem::take(&mut self.referred) {
            let Some(at) = self.notes.iter().position(|(l, _)| *l == label) else {
                continue;
            };
            let (_, mut content) = self.notes.remove(at);
            match content.last_mut() {
                Some(Node::Element {
                    tag: "p", children, ..
                }) => push_text(children, " ↩"),
                _ => content.push(Node::Text("↩".to_owned())),
            }
            items.push(element("li", content));
        }
        (!items.is_empty()).then(|| element("section", vec![element("ol", items)]))
    }
}

fn is_block(node: &Node) -> bool {
    matches!(node, Node::Element { tag, .. } if block_tag(tag).is_some() && *tag != "br")
}

/// A list item's children with the line endings the rendered tree puts
/// between its blocks.
fn item(children: Vec<Node>) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    let mut tail_is_block = false;
    for child in children {
        let block = is_block(&child);
        if block && !out.is_empty() {
            out.push(Node::Text("\n".to_owned()));
        }
        tail_is_block = block;
        out.push(child);
    }
    if tail_is_block {
        out.push(Node::Text("\n".to_owned()));
    }
    out
}

fn label_text(nodes: &[Node], out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) | Node::Raw(text) => out.push_str(text),
            Node::Element { children, .. } => label_text(children, out),
        }
    }
}

/// The file an element leads to, if the chat may show it as a chip.
fn candidate(
    tag: &str,
    href: Option<&str>,
    children: &[Node],
    in_pre: bool,
    in_anchor: bool,
) -> Option<String> {
    match tag {
        "a" => href.map(str::to_owned),
        "img" => href
            .filter(|href| {
                let name = href.split(['?', '#']).next().unwrap_or_default();
                let extension = name.rsplit('.').next().unwrap_or_default();
                !MEDIA.contains(&extension.to_ascii_lowercase().as_str())
            })
            .map(str::to_owned),
        "code" if !in_pre && !in_anchor => {
            let mut text = String::new();
            label_text(children, &mut text);
            links::inline_code_candidate(&text)
        }
        _ => None,
    }
}

fn chip_paths(nodes: &[Node], cwd: Option<&str>, in_pre: bool, paths: &mut Vec<String>) {
    for node in nodes {
        let Node::Element {
            tag,
            href,
            children,
            ..
        } = node
        else {
            continue;
        };
        let found = candidate(tag, href.as_deref(), children, in_pre, false);
        if let Some(position) = found.and_then(|found| links::resolve(&found, cwd)) {
            paths.push(position.path);
        }
        chip_paths(children, cwd, in_pre || *tag == "pre", paths);
    }
}

/// `parseComposerContextHref`.
fn is_context_href(href: &str) -> bool {
    let Some(rest) = href.strip_prefix("t3-context://v1/") else {
        return false;
    };
    let mut parts = rest.split('/');
    let (Some(kind), Some(id), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let kind_ok = kind.len() <= 40
        && kind.starts_with(|c: char| c.is_ascii_lowercase())
        && kind
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    let id_ok = (1..=128).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    kind_ok && id_ok
}

/// The comment of an assistant citation link (`parseAssistantCitationHref`).
fn citation(href: &str) -> Option<String> {
    let rest = href.strip_prefix("t3-citation://v1/")?;
    let url = url::Url::parse(href).ok()?;
    if rest.split('?').next()?.split('/').count() != 3 || url.fragment().is_some() {
        return None;
    }
    let value = |key: &str| {
        url.query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
    };
    for required in ["text", "start", "end", "prefix", "suffix"] {
        value(required)?;
    }
    Some(value("comment").unwrap_or_default())
}

fn with_skills(value: &str, skills: &[Skill]) -> String {
    let units = crate::js::units(value);
    let mut out: Vec<u16> = Vec::new();
    let mut cursor = 0;
    let mut from = 0;
    while let Some(found) = SKILL.find_from_utf16(&units, from).next() {
        let (Some(prefix), Some(name)) = (found.group(1), found.group(2)) else {
            break;
        };
        let name = crate::js::string(&units[name]);
        from = found.range.end.max(found.range.start + 1);
        let Some(skill) = skills.iter().find(|skill| skill.name == name) else {
            continue;
        };
        let shown = skill
            .display_name
            .as_deref()
            .map(talia_prims::js::trim)
            .filter(|shown| !shown.is_empty())
            .unwrap_or(&skill.name);
        out.extend_from_slice(&units[cursor..prefix.end]);
        out.extend(shown.encode_utf16());
        cursor = found.range.end;
    }
    out.extend_from_slice(&units[cursor..]);
    crate::js::string(&out)
}

struct Walk<'a> {
    mode: Mode,
    context: Context<'a>,
    suffixes: std::collections::HashMap<String, String>,
    segments: Vec<String>,
    text: String,
}

/// Where in the tree a node is.
#[derive(Clone, Copy, Default)]
struct Place {
    in_pre: bool,
    skills: bool,
    in_anchor: bool,
    /// In a user's paragraph or list item, where HTML keeps its lines.
    lines: bool,
}

impl Walk<'_> {
    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        if !talia_prims::js::trim(&text).is_empty() {
            self.segments.push(text);
        }
    }

    fn append(&mut self, value: &str, place: Place) {
        match place.in_pre {
            true => self.text.push_str(value),
            false => self
                .text
                .push_str(&value.replace("\r\n", " ").replace(['\r', '\n'], " ")),
        }
    }

    /// A chip, or nothing when the node is no file.
    fn chip(&mut self, node: &Node, place: Place) -> bool {
        let Node::Element {
            tag,
            href,
            alt,
            children,
        } = node
        else {
            return false;
        };
        let found = candidate(
            tag,
            href.as_deref(),
            children,
            place.in_pre,
            place.in_anchor,
        );
        let Some(found) = found else {
            return false;
        };
        let Some(position) = links::resolve(&found, self.context.cwd) else {
            return false;
        };
        if *tag == "a" {
            let mut label = String::new();
            label_text(children, &mut label);
            // A descriptive label is the link itself.
            if !links::is_link_label(&label, &found) {
                let inside = Place {
                    in_anchor: true,
                    skills: false,
                    ..place
                };
                for child in children {
                    self.visit(child, inside);
                }
                return true;
            }
        }
        if *tag == "img" && place.in_anchor {
            match alt.is_empty() {
                true => self.text.push_str(links::basename(&position.path)),
                false => self.text.push_str(alt),
            }
        } else {
            let label = links::label(&position, &self.suffixes);
            self.text.push_str(&label);
        }
        true
    }

    fn visit(&mut self, node: &Node, place: Place) {
        let (tag, href, children) = match node {
            Node::Text(value) => {
                match place.skills {
                    true => self.append(&with_skills(value, self.context.skills), place),
                    false => self.append(value, place),
                }
                return;
            }
            Node::Raw(value) => {
                if place.lines {
                    let mut lines = value.split(['\r', '\n']).filter(|l| !l.is_empty());
                    self.text.push_str(lines.next().unwrap_or_default());
                    for line in lines {
                        self.text
                            .truncate(self.text.trim_end_matches([' ', '\t']).len());
                        self.flush();
                        self.text = format!(" {}", line.trim_start_matches([' ', '\t']));
                    }
                } else {
                    self.append(value, place);
                }
                return;
            }
            Node::Element {
                tag,
                href,
                children,
                ..
            } => (*tag, href.as_deref(), children),
        };
        if let Some(href) = href {
            if self.mode.user && is_context_href(href) {
                self.flush();
                return;
            }
            if tag == "a"
                && let Some(comment) = citation(href)
            {
                // The quote card is not searched, and it splits the text.
                self.flush();
                self.text
                    .push_str(&comment.replace("\r\n", " ").replace('\n', " "));
                return;
            }
        }
        if self.chip(node, place) {
            return;
        }
        let block = block_tag(tag).is_some();
        if block {
            self.flush();
        }
        let skills = !matches!(tag, "code" | "a")
            && (place.skills || matches!(tag, "p" | "li" | "th" | "td"));
        let inside = Place {
            in_pre: place.in_pre || tag == "pre",
            skills,
            in_anchor: place.in_anchor || tag == "a",
            lines: self.mode.user
                && (matches!(tag, "p" | "li" | "h1" | "h2") || (place.lines && !block)),
        };
        for child in children {
            self.visit(child, inside);
        }
        if block {
            self.flush();
        }
    }
}

/// The events without the elements below [`LEVELS`]: their text stays, and a
/// block still parts it from the text before and after. A list item ends its
/// text with a line ending where a block follows, but not where one ends, so the
/// two ends of a block are not left as the same event.
fn bounded<'a>(events: impl Iterator<Item = Event<'a>>) -> Vec<Event<'a>> {
    let mut depth = 0_usize;
    let mut kept = Vec::new();
    for event in events {
        let left_out = match &event {
            Event::Start(tag) => {
                depth += 1;
                (depth > LEVELS).then(|| (tag.to_end(), Event::Rule))
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                (depth >= LEVELS).then_some((*tag, Event::HardBreak))
            }
            _ => None,
        };
        match left_out {
            None => kept.push(event),
            Some((
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image,
                _,
            )) => {}
            Some((_, edge)) => kept.push(edge),
        }
    }
    kept
}

fn render(markdown: &str, mode: Mode, context: Context<'_>) -> Vec<String> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let events = bounded(Parser::new_ext(markdown, options));
    let mut builder = Builder {
        events: events.into_iter(),
        mode,
        referred: Vec::new(),
        notes: Vec::new(),
    };
    let mut root = builder.children();
    root.extend(builder.footnotes());
    let mut paths = Vec::new();
    chip_paths(&root, context.cwd, false, &mut paths);
    let mut walk = Walk {
        mode,
        context,
        suffixes: links::parent_suffixes(&paths),
        segments: Vec::new(),
        text: String::new(),
    };
    for node in &root {
        walk.visit(node, Place::default());
    }
    walk.flush();
    walk.segments
}

fn markdown_text(markdown: &str, mode: Mode, context: Context<'_>) -> Vec<String> {
    plain(markdown, mode.user || mode.breaks).unwrap_or_else(|| render(markdown, mode, context))
}

/// `shouldPreserveAssistantLineBreaks`: an insight card outside code.
fn keeps_line_breaks(text: &str) -> bool {
    if !text.contains("★ Insight") {
        return false;
    }
    let source = text.trim_start_matches('\u{feff}');
    let mut prose = String::new();
    let mut fence: Option<&str> = None;
    for line in source.split(['\n', '\r']) {
        let marker = line.trim_start();
        match fence {
            Some(open) => {
                if marker.starts_with(open) {
                    fence = None;
                }
            }
            None => match ["```", "~~~"].into_iter().find(|f| marker.starts_with(f)) {
                Some(open) => fence = Some(open),
                None => {
                    prose.push_str(line);
                    prose.push('\n');
                }
            },
        }
    }
    INSIGHT.find(&prose).is_some()
}

/// Insight blocks become quotes, as the chat shows them
/// (`remarkAssistantInsights`).
fn insights(text: &str) -> String {
    if !text.contains("★ Insight") {
        return text.to_owned();
    }
    let mut indent: Option<usize> = None;
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let value = line.trim_end_matches(['\r', '\n']);
        let ending = &line[value.len()..];
        let spaces = value.len() - value.trim_start_matches(' ').len();
        match indent {
            None if INSIGHT_OPEN.find(value).is_some() => {
                indent = Some(spaces);
                out.push('>');
                out.push_str(ending);
            }
            Some(open) if INSIGHT_CLOSE.find(value).is_some() && spaces == open => {
                indent = None;
                out.push_str(ending);
            }
            Some(_) => {
                out.push_str("> ");
                out.push_str(line);
            }
            None => out.push_str(line),
        }
    }
    out
}

/// The segments of a user's or an assistant's message
/// (`searchableMessageSegments`).
pub(crate) fn message(
    user: bool,
    text: &str,
    streaming: bool,
    context: Context<'_>,
) -> Vec<String> {
    if user {
        // Clients hide this prompt.
        let bare = match text.get(..11) {
            Some(start) if start.eq_ignore_ascii_case("Ultrathink:") => text[11..].trim_start(),
            _ => text,
        };
        if bare == ATTACHMENT_ONLY {
            return Vec::new();
        }
        let mode = Mode {
            user: true,
            breaks: true,
        };
        return markdown_text(text, mode, context);
    }
    let shown = match !streaming && talia_prims::js::trim(text).is_empty() {
        true => "(empty response)",
        false => text,
    };
    let mode = Mode {
        user: false,
        breaks: keeps_line_breaks(text),
    };
    match plain(shown, mode.breaks) {
        Some(segments) => segments,
        None => render(&insights(shown), mode, context),
    }
}

/// A proposed plan: its title, then its body without the title and a "Summary"
/// heading (`searchablePlanSegments`).
pub(crate) fn plan(markdown: &str, context: Context<'_>) -> Vec<String> {
    let mode = Mode {
        user: false,
        breaks: false,
    };
    let title = proposed::title(markdown).unwrap_or_else(|| "Proposed plan".to_owned());
    let mut segments = vec![title];
    segments.extend(markdown_text(&proposed::displayed(markdown), mode, context));
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(markdown: &str) -> Vec<String> {
        let mode = Mode {
            user: false,
            breaks: false,
        };
        let context = Context {
            cwd: None,
            skills: &[],
        };
        render(markdown, mode, context)
    }

    /// On a stack half as large as the smallest that any thread has.
    #[test]
    fn a_message_nested_without_end_is_read_whole() {
        let forms = [
            ("> ", ""),
            ("- ", ""),
            ("1. ", ""),
            ("> - ", ""),
            ("*a ", " a*"),
            ("![", "](x)"),
        ];
        let reading = std::thread::Builder::new().stack_size(1 << 20);
        let reading = reading.spawn(move || {
            for (open, close) in forms {
                let nested = |levels: usize| {
                    let (open, close) = (open.repeat(levels), close.repeat(levels));
                    read(&format!("before\n\n{open}deep *words*{close}\n\nafter"))
                };
                // The last levels that are kept, the first that are not, and
                // far more.
                for levels in [LEVELS - 1, LEVELS, LEVELS + 1, 100_000] {
                    let found = nested(levels);
                    let ends = (found.first(), found.last());
                    let around = ("before".to_owned(), "after".to_owned());
                    assert_eq!(ends, (Some(&around.0), Some(&around.1)), "{levels} {open}");
                    // The words of a picture are not shown, however deep.
                    let words = found.concat().contains("deep words");
                    assert_eq!(words, open != "![", "{levels} {open}");
                    // What is only a block around the text changes nothing, as
                    // upstream has it for as many levels as it can read.
                    if close.is_empty() {
                        assert_eq!(found, nested(1), "{levels} {open}");
                    }
                }
            }
        });
        reading.expect("started").join().expect("no overflow");
    }
}
