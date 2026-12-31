//! Jira Cloud's rich text (Atlassian Document Format) to and from the Markdown
//! every client edits (`adf.ts`). Reading keeps what Markdown can say and names
//! the rest; writing produces only nodes Jira's schema accepts where Markdown
//! put them, since Jira refuses a whole document over one bad node.

use serde_json::{Value, json};
use talia_prims::DateTimeUtc;
use talia_prims::js::is_js_whitespace;

use super::markdown::{self, Kind, Node};

const ATTACHMENT: &str = "_(attachment, open in Jira to view)_";

fn is_node(value: &Value) -> bool {
    value.is_object() && value["type"].is_string()
}

fn kind(node: &Value) -> &str {
    node["type"].as_str().unwrap_or_default()
}

fn children(node: &Value) -> impl Iterator<Item = &Value> {
    let content = node["content"].as_array().map(Vec::as_slice);
    content
        .unwrap_or_default()
        .iter()
        .filter(|child| is_node(child))
}

fn attr<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node["attrs"][key]
        .as_str()
        .filter(|value| !value.is_empty())
}

/// `Number(value)` of an attribute.
fn number(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(on)) => f64::from(u8::from(*on)),
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => {
            let text = talia_prims::js::trim(text);
            if text.is_empty() {
                0.0
            } else {
                text.parse().unwrap_or(f64::NAN)
            }
        }
        Some(_) => f64::NAN,
    }
}

/// `Number(node.attrs?.[key]) || 1`.
fn number_or_one(node: &Value, key: &str) -> i64 {
    let found = number(node["attrs"].get(key));
    if found.is_nan() || found == 0.0 {
        1
    } else {
        #[allow(clippy::cast_possible_truncation)]
        let found = found as i64;
        found
    }
}

fn letter_or_number(ch: Option<char>) -> bool {
    static CLASS: std::sync::LazyLock<Option<regex::Regex>> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^[\p{L}\p{N}]$").ok());
    let mut buffer = [0; 4];
    match (ch, CLASS.as_ref()) {
        (Some(ch), Some(class)) => class.is_match(ch.encode_utf8(&mut buffer)),
        _ => false,
    }
}

/// Jira's literal characters that Markdown would read as syntax; `_` inside a
/// word is inert.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let special = match ch {
            '\\' | '`' | '*' | '~' | '[' | ']' | '<' | '&' => true,
            '_' => !letter_or_number(before) || !letter_or_number(chars.peek().copied()),
            _ => false,
        };
        if special {
            out.push('\\');
        }
        out.push(ch);
        before = Some(ch);
    }
    out
}

/// Line openers that would make a paragraph a heading, quote, list or setext
/// underline.
fn escape_line_starts(text: &str) -> String {
    let lines = text.split('\n').map(|line| {
        let rest = line.trim_start_matches([' ', '\t']);
        let lead = line.len() - rest.len();
        if rest.starts_with(['#', '>', '+', '=', '-']) {
            return format!("{}\\{rest}", &line[..lead]);
        }
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 && rest[digits..].starts_with(['.', ')']) {
            return format!("{}\\{}", &line[..lead + digits], &rest[digits..]);
        }
        line.to_owned()
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// A backtick run longer than any inside `code`, so the code cannot close its
/// own fence.
fn fence(code: &str, least: usize) -> String {
    let runs = code.split(|c| c != '`').map(str::len);
    let longest = runs.filter(|len| *len > 0).map(|len| len + 1).max();
    "`".repeat(longest.unwrap_or(0).max(least))
}

fn code_span(code: &str) -> String {
    // A space keeps an edge backtick off the fence; Markdown strips one from
    // each end.
    let spaced = code.len() >= 3
        && code.starts_with(' ')
        && code.ends_with(' ')
        && code[1..code.len() - 1].chars().any(|c| c != ' ');
    let pad = if code.starts_with('`') || code.ends_with('`') || spaced {
        " "
    } else {
        ""
    };
    let ticks = fence(code, 1);
    format!("{ticks}{pad}{code}{pad}{ticks}")
}

fn backslashed(text: &str, which: &[char]) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if which.contains(&ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn marks(node: &Value) -> &[Value] {
    node["marks"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// A link destination Markdown reads back whole: parentheses escaped, spaces
/// in angle brackets.
fn linked(text: String, marks: &[Value]) -> String {
    let link = marks.iter().find(|mark| mark["type"] == "link");
    let Some(href) = link.and_then(|mark| mark["attrs"]["href"].as_str()) else {
        return text;
    };
    let target = if href.chars().any(is_js_whitespace) {
        format!("<{}>", backslashed(href, &['\\', '<', '>']))
    } else {
        backslashed(href, &['\\', '(', ')'])
    };
    format!("[{text}]({target})")
}

fn inline(node: &Value) -> String {
    match kind(node) {
        "text" => {
            let marks = marks(node);
            let raw = node["text"].as_str().unwrap_or_default();
            if marks.iter().any(|mark| mark["type"] == "code") {
                return linked(code_span(raw), marks);
            }
            // A delimiter beside whitespace does not close, so edge spaces stay
            // outside the marks.
            let core = raw.trim_matches(is_js_whitespace);
            if core.is_empty() {
                return raw.to_owned();
            }
            let start = raw.len() - raw.trim_start_matches(is_js_whitespace).len();
            let mut text = escape(core);
            for mark in marks {
                match mark["type"].as_str() {
                    Some("strong") => text = format!("**{text}**"),
                    Some("em") => text = format!("*{text}*"),
                    Some("strike") => text = format!("~~{text}~~"),
                    _ => {}
                }
            }
            let (before, after) = (&raw[..start], &raw[start + core.len()..]);
            format!("{before}{}{after}", linked(text, marks))
        }
        "hardBreak" => "\\\n".to_owned(),
        "mention" => attr(node, "text").unwrap_or("@someone").to_owned(),
        "emoji" => attr(node, "text")
            .or_else(|| attr(node, "shortName"))
            .unwrap_or_default()
            .to_owned(),
        "inlineCard" => attr(node, "url").unwrap_or_default().to_owned(),
        "status" => attr(node, "text").unwrap_or_default().to_owned(),
        "date" => {
            let at = number(node["attrs"].get("timestamp"));
            #[allow(clippy::cast_possible_truncation)]
            let date = at
                .is_finite()
                .then_some(at as i64)
                .and_then(DateTimeUtc::from_millis);
            date.map(|date| date.format_iso().chars().take(10).collect())
                .unwrap_or_default()
        }
        "mediaInline" => ATTACHMENT.to_owned(),
        _ => inlines(node),
    }
}

fn inlines(node: &Value) -> String {
    children(node).map(inline).collect()
}

fn indent(text: &str, prefix: &str) -> String {
    let lines = text.split('\n').map(|line| {
        if line.is_empty() {
            talia_prims::js::trim_end(prefix).to_owned()
        } else {
            format!("{prefix}{line}")
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn list(node: &Value, marker: impl Fn(usize) -> String) -> String {
    let items = children(node).enumerate().map(|(index, item)| {
        let lead = marker(index);
        // Paragraphs keep a blank line between them, or they read back as one;
        // so does a nested ordered list not starting at 1, which Markdown would
        // read as the paragraph's next line.
        let parts: Vec<&Value> = children(item).collect();
        let body: String = parts
            .iter()
            .enumerate()
            .map(|(at, child)| {
                let text = block(child);
                let Some(next) = parts.get(at + 1) else {
                    return text;
                };
                let loose = kind(next) == "paragraph"
                    || (kind(next) == "orderedList" && number_or_one(next, "order") != 1);
                text + if loose { "\n\n" } else { "\n" }
            })
            .collect();
        let width = lead.encode_utf16().count();
        let indented = indent(&body, &" ".repeat(width));
        lead + &talia_prims::js::slice(&indented, i64::try_from(width).unwrap_or(0), None)
    });
    items.collect::<Vec<_>>().join("\n")
}

fn table(node: &Value) -> String {
    let rows: Vec<Vec<String>> = children(node)
        .map(|row| {
            children(row)
                .map(|cell| {
                    blocks(children(cell), " ")
                        .replace("\\\n", " ")
                        .replace('\n', " ")
                        .replace('|', "\\|")
                })
                .collect()
        })
        .collect();
    // Merged cells leave rows of different lengths; the widest row sets the
    // column count.
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let Some((head, rest)) = rows.split_first().filter(|_| width > 0) else {
        return String::new();
    };
    let line = |cells: &[String]| {
        let mut cells = cells.to_vec();
        cells.resize(width, String::new());
        format!("| {} |", cells.join(" | "))
    };
    let mut lines = vec![line(head), line(&vec!["---".to_owned(); width])];
    lines.extend(rest.iter().map(|row| line(row)));
    lines.join("\n")
}

fn block(node: &Value) -> String {
    match kind(node) {
        "paragraph" => escape_line_starts(&inlines(node)),
        "heading" => {
            let level = number_or_one(node, "level").clamp(1, 6);
            // A trailing `#` would read as the heading's closing sequence.
            let mut text = inlines(node);
            let head = text.trim_end_matches('#').len();
            if head < text.len() {
                text.insert(head, '\\');
            }
            let level = usize::try_from(level).unwrap_or(1);
            format!("{} {text}", "#".repeat(level))
        }
        "bulletList" => list(node, |_| "- ".to_owned()),
        "orderedList" => {
            let start = number_or_one(node, "order");
            list(node, |index| {
                format!("{}. ", start + i64::try_from(index).unwrap_or(0))
            })
        }
        "taskList" => {
            let items = children(node).map(|item| {
                let done = item["attrs"]["state"] == "DONE";
                format!("- [{}] {}", if done { "x" } else { " " }, inlines(item))
            });
            items.collect::<Vec<_>>().join("\n")
        }
        "codeBlock" => {
            let code: String = children(node)
                .filter_map(|child| child["text"].as_str())
                .collect();
            let ticks = fence(&code, 3);
            let language = attr(node, "language").unwrap_or_default();
            format!("{ticks}{language}\n{code}\n{ticks}")
        }
        "blockquote" | "panel" => indent(&blocks(children(node), "\n\n"), "> "),
        "rule" => "---".to_owned(),
        "expand" | "nestedExpand" => {
            let body = blocks(children(node), "\n\n");
            match attr(node, "title") {
                Some(title) => format!("**{title}**\n\n{body}"),
                None => body,
            }
        }
        "table" => table(node),
        "mediaSingle" | "mediaGroup" => ATTACHMENT.to_owned(),
        "blockCard" | "embedCard" => attr(node, "url").unwrap_or_default().to_owned(),
        _ if node.get("content").is_none() => inline(node),
        _ => blocks(children(node), "\n\n"),
    }
}

fn blocks<'a>(nodes: impl Iterator<Item = &'a Value>, separator: &str) -> String {
    let texts = nodes.map(block).filter(|text| !text.is_empty());
    texts.collect::<Vec<_>>().join(separator)
}

/// Markdown for a description or comment body; empty for none. Jira sends null
/// for no text.
pub(super) fn to_markdown(document: &Value) -> String {
    match document {
        Value::String(text) => text.clone(),
        node if is_node(node) => blocks(children(node), "\n\n"),
        _ => String::new(),
    }
}

/// What [`from_markdown`] cannot write back, so rewriting the text would drop
/// it from Jira.
const UNWRITABLE: [&str; 19] = [
    "media",
    "mediaSingle",
    "mediaGroup",
    "mediaInline",
    "extension",
    "bodiedExtension",
    "inlineExtension",
    "layoutSection",
    "decisionList",
    "mention",
    "emoji",
    "status",
    "date",
    "expand",
    "nestedExpand",
    "panel",
    "inlineCard",
    "blockCard",
    "embedCard",
];
const WRITABLE_MARKS: [&str; 5] = ["link", "code", "strong", "em", "strike"];

fn merged(node: &Value) -> bool {
    ["colspan", "rowspan"].iter().any(|key| {
        let span = node["attrs"].get(*key).filter(|value| !value.is_null());
        span.map_or(1.0, |value| number(Some(value))) > 1.0
    })
}

pub(super) fn has_unwritable(document: &Value) -> bool {
    if !is_node(document) {
        return false;
    }
    let name = kind(document);
    // Markdown tables always write the first row as headers and all later rows
    // as data.
    let headed_wrong = name == "table"
        && children(document).enumerate().any(|(index, row)| {
            let wanted = if index == 0 {
                "tableHeader"
            } else {
                "tableCell"
            };
            children(row).any(|cell| kind(cell) != wanted)
        });
    // A table cell is written back as one paragraph, a line break in it as a
    // space.
    let cell_lost = (name == "tableCell" || name == "tableHeader")
        && (children(document).count() > 1
            || children(document).any(|child| kind(child) != "paragraph")
            || children(document)
                .any(|child| children(child).any(|leaf| kind(leaf) == "hardBreak")));
    // A checklist is written back flat, so one nested in another would be lost.
    let nested_tasks =
        name == "taskList" && children(document).any(|child| kind(child) == "taskList");
    UNWRITABLE.contains(&name)
        || merged(document)
        || headed_wrong
        || cell_lost
        || nested_tasks
        || marks(document)
            .iter()
            .any(|mark| !WRITABLE_MARKS.contains(&mark["type"].as_str().unwrap_or_default()))
        || children(document).any(has_unwritable)
}

/// Jira takes one mark of each type, and code beside nothing but a link; the
/// outer mark wins.
fn text(value: &str, marks: &[Value]) -> Option<Value> {
    if value.is_empty() {
        return None;
    }
    let code = marks.iter().any(|mark| mark["type"] == "code");
    let kept: Vec<&Value> = marks
        .iter()
        .enumerate()
        .filter(|(index, mark)| {
            let first = marks.iter().position(|other| other["type"] == mark["type"]);
            first == Some(*index) && (!code || mark["type"] == "code" || mark["type"] == "link")
        })
        .map(|(_, mark)| mark)
        .collect();
    Some(match kept.is_empty() {
        true => json!({ "type": "text", "text": value }),
        false => json!({ "type": "text", "text": value, "marks": kept }),
    })
}

fn to_inline(node: &Node, marks: &[Value], out: &mut Vec<Value>) {
    let with = |mark: Value| {
        let mut marks = marks.to_vec();
        marks.push(mark);
        marks
    };
    let within = |mark: Value, out: &mut Vec<Value>| {
        let marks = with(mark);
        for child in &node.children {
            to_inline(child, &marks, out);
        }
    };
    match &node.kind {
        Kind::Text(value) | Kind::Html(value) | Kind::InlineHtml(value) => {
            out.extend(text(value, marks));
        }
        Kind::InlineCode(value) => out.extend(text(value, &with(json!({ "type": "code" })))),
        Kind::Strong => within(json!({ "type": "strong" }), out),
        Kind::Emphasis => within(json!({ "type": "em" }), out),
        Kind::Delete => within(json!({ "type": "strike" }), out),
        Kind::Link(url) => within(json!({ "type": "link", "attrs": { "href": url } }), out),
        Kind::Image(url) => {
            let alt = node.plain_text();
            let shown = if alt.is_empty() { url } else { &alt };
            let link = json!({ "type": "link", "attrs": { "href": url } });
            out.extend(text(shown, &with(link)));
        }
        Kind::Break => out.push(json!({ "type": "hardBreak" })),
        _ => {
            for child in &node.children {
                to_inline(child, marks, out);
            }
        }
    }
}

fn inline_content(node: &Node, lead: &str) -> Vec<Value> {
    let mut content: Vec<Value> = text(lead, &[]).into_iter().collect();
    for child in &node.children {
        to_inline(child, &[], &mut content);
    }
    content
}

fn paragraph(node: &Node, lead: &str) -> Value {
    json!({ "type": "paragraph", "content": inline_content(node, lead) })
}

/// Where the node starts in the Markdown: unique within the document, as Jira
/// asks of task ids.
fn local_id(node: &Node) -> String {
    format!("task-{}", node.offset)
}

/// Every item a box with a single line of text: what a Jira task list holds.
fn is_checklist(node: &Node) -> bool {
    !node.children.is_empty()
        && node.children.iter().all(|item| {
            matches!(item.kind, Kind::Item(Some(_)))
                && item.children.len() == 1
                && matches!(item.children[0].kind, Kind::Paragraph)
        })
}

fn list_item(item: &Node) -> Value {
    // A box Jira's task nodes cannot hold (nested content, a mixed list) stays
    // as text.
    let lead = match item.kind {
        Kind::Item(Some(true)) => "[x] ",
        Kind::Item(Some(false)) => "[ ] ",
        _ => "",
    };
    let (first, rest) = match item.children.split_first() {
        Some((first, rest)) if matches!(first.kind, Kind::Paragraph) => {
            (paragraph(first, lead), rest)
        }
        _ => {
            let content: Vec<Value> = text(lead, &[]).into_iter().collect();
            (
                json!({ "type": "paragraph", "content": content }),
                item.children.as_slice(),
            )
        }
    };
    let mut body = vec![first];
    for child in rest {
        to_blocks(child, true, &mut body);
    }
    json!({ "type": "listItem", "content": body })
}

/// `nested` is inside a list item or quote, where Jira takes only text, lists
/// and code.
fn to_blocks(node: &Node, nested: bool, out: &mut Vec<Value>) {
    match &node.kind {
        Kind::Paragraph => out.push(paragraph(node, "")),
        Kind::Heading(_) if nested => out.push(paragraph(node, "")),
        Kind::Heading(level) => out.push(json!({
            "type": "heading",
            "content": inline_content(node, ""),
            "attrs": { "level": level },
        })),
        Kind::Code { language, value } => {
            let content: Vec<Value> = text(value, &[]).into_iter().collect();
            out.push(match language {
                Some(language) => json!({
                    "type": "codeBlock",
                    "attrs": { "language": language },
                    "content": content,
                }),
                None => json!({ "type": "codeBlock", "content": content }),
            });
        }
        Kind::ThematicBreak => {
            if !nested {
                out.push(json!({ "type": "rule" }));
            }
        }
        Kind::Blockquote => {
            let mut content = Vec::new();
            for child in &node.children {
                to_blocks(child, true, &mut content);
            }
            if nested {
                out.append(&mut content);
            } else {
                out.push(json!({ "type": "blockquote", "content": content }));
            }
        }
        Kind::List(start) if !nested && start.is_none() && is_checklist(node) => {
            let items: Vec<Value> = node
                .children
                .iter()
                .map(|item| {
                    let done = item.kind == Kind::Item(Some(true));
                    json!({
                        "type": "taskItem",
                        "attrs": {
                            "localId": local_id(item),
                            "state": if done { "DONE" } else { "TODO" },
                        },
                        "content": inline_content(&item.children[0], ""),
                    })
                })
                .collect();
            out.push(json!({
                "type": "taskList",
                "attrs": { "localId": local_id(node) },
                "content": items,
            }));
        }
        Kind::List(start) => {
            let content: Vec<Value> = node.children.iter().map(list_item).collect();
            out.push(match start {
                None => json!({ "type": "bulletList", "content": content }),
                Some(1) => json!({ "type": "orderedList", "content": content }),
                Some(start) => json!({
                    "type": "orderedList",
                    "attrs": { "order": start },
                    "content": content,
                }),
            });
        }
        Kind::Table => {
            let rows = node.children.iter().enumerate().map(|(index, row)| {
                let kind = if index == 0 {
                    "tableHeader"
                } else {
                    "tableCell"
                };
                let cells = row.children.iter();
                cells
                    .map(|cell| json!({ "type": kind, "content": [paragraph(cell, "")] }))
                    .collect::<Vec<_>>()
            });
            if nested {
                for cells in rows {
                    for cell in cells {
                        out.extend(cell["content"].as_array().cloned().unwrap_or_default());
                    }
                }
            } else {
                let rows: Vec<Value> = rows
                    .map(|cells| json!({ "type": "tableRow", "content": cells }))
                    .collect();
                out.push(json!({ "type": "table", "content": rows }));
            }
        }
        Kind::Html(value) => {
            let content: Vec<Value> = text(value, &[]).into_iter().collect();
            out.push(json!({ "type": "paragraph", "content": content }));
        }
        _ => {
            for child in &node.children {
                to_blocks(child, nested, out);
            }
        }
    }
}

/// The document Markdown is written to Jira as.
pub(super) fn from_markdown(source: &str) -> Value {
    let root = markdown::parse(source);
    let mut content = Vec::new();
    for child in &root.children {
        to_blocks(child, false, &mut content);
    }
    json!({ "version": 1, "type": "doc", "content": content })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What upstream's converter made of the documents and texts of
    /// `tests/upstream/adf-cases.mjs`.
    #[test]
    fn documents_and_markdown_are_upstreams() {
        let recorded: Value =
            serde_json::from_str(include_str!("../../tests/upstream/expected/adf.json")).unwrap();
        let mut differing = Vec::new();
        for case in recorded["toMarkdown"].as_array().unwrap() {
            let document = &case["document"];
            let found = json!([to_markdown(document), has_unwritable(document)]);
            let wanted = json!([case["markdown"], case["unwritable"]]);
            if found != wanted {
                differing.push(format!(
                    "{document}\n  upstream {wanted}\n  talia    {found}"
                ));
            }
        }
        for case in recorded["toAdf"].as_array().unwrap() {
            let source = case["markdown"].as_str().unwrap();
            let found = from_markdown(source);
            if found != case["document"] {
                differing.push(format!(
                    "{source:?}\n  upstream {}\n  talia    {found}",
                    case["document"]
                ));
            }
        }
        assert!(differing.is_empty(), "\n{}", differing.join("\n"));
    }

    /// Every text of a document, one after the other.
    fn words(document: &Value) -> String {
        let mut words = String::new();
        let mut rest = vec![document];
        while let Some(node) = rest.pop() {
            words.push_str(node["text"].as_str().unwrap_or_default());
            rest.extend(node["content"].as_array().into_iter().flatten().rev());
        }
        words
    }

    /// On as much stack as the smallest thread has.
    #[test]
    fn markdown_nested_without_end_is_written_whole() {
        let forms = [
            ("> ", ""),
            ("- ", ""),
            ("1. ", ""),
            ("> - ", ""),
            ("*a ", " a*"),
            ("![", "](x)"),
        ];
        let writing = std::thread::Builder::new().stack_size(2 << 20);
        let writing = writing.spawn(move || {
            for (open, close) in forms {
                let mut written = Vec::new();
                for levels in [markdown::LEVELS - 1, markdown::LEVELS + 1, 100_000] {
                    let (open, close) = (open.repeat(levels), close.repeat(levels));
                    let source = format!("before\n\n{open}deep words{close}\n\nafter");
                    let document = from_markdown(&source);
                    let words = words(&document);
                    assert!(words.starts_with("before"), "{levels} {open}");
                    assert!(words.contains("deep words"), "{levels} {open}");
                    assert!(words.ends_with("after"), "{levels} {open}");
                    written.push(words.len());
                }
                // Nothing of the levels that are not read is lost: all but
                // those read stand there as they were written.
                let all = (open.len() + close.len()) * (100_000 - markdown::LEVELS);
                assert!(written[2] >= all, "{open}: {written:?}, not {all}");
            }
        });
        writing.expect("started").join().expect("no overflow");
    }
}
