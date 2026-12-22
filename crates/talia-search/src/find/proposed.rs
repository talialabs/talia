//! A proposed plan's title, and its body as the chat shows it under that title
//! (`shared/proposedPlanText.ts`).

use std::collections::HashSet;
use std::ops::Range;
use std::sync::LazyLock;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use regress::Regex;
use talia_prims::js::{is_js_whitespace, trim};

use super::links::regex;

static HEADING: LazyLock<Regex> = LazyLock::new(|| regex(r"^ {0,3}#{1,6}([ \t].*)?$", "s"));
static CLOSING_HASHES: LazyLock<Regex> = LazyLock::new(|| regex(r"[ \t]#+[ \t]*$", ""));

/// The text of an ATX heading line.
fn heading_text(line: &str) -> Option<String> {
    let found = HEADING.find(line)?;
    let text = found.group(1).map_or("", |range| &line[range]);
    let text = match CLOSING_HASHES.find(text) {
        Some(hashes) => &text[..hashes.range().start],
        None => text,
    };
    Some(trim(text).to_owned())
}

struct Heading {
    /// Its first and last line.
    index: usize,
    end: usize,
    /// As written.
    text: String,
    /// With escapes and character references read as their characters.
    plain: String,
}

/// One part of a heading's inline content: where it is in the source, and for
/// a text run what it reads as.
type Part = (Range<usize>, Option<String>);

/// The inline content of a heading, taken from the source with each text run
/// replaced by what it reads as.
fn plain_content(source: &str, inner: &[Part]) -> String {
    let Some(start) = inner.iter().map(|(range, _)| range.start).min() else {
        return String::new();
    };
    let end = inner
        .iter()
        .map(|(range, _)| range.end)
        .max()
        .unwrap_or(start);
    let mut out = String::new();
    let mut cursor = start;
    for (range, text) in inner {
        let Some(text) = text else { continue };
        if range.start < cursor {
            continue;
        }
        let mut gap = &source[cursor..range.start];
        if text.starts_with(|c: char| c.is_ascii_punctuation()) {
            gap = gap.strip_suffix('\\').unwrap_or(gap);
        }
        out.push_str(gap);
        out.push_str(text);
        cursor = range.end;
    }
    out.push_str(&source[cursor..end.max(cursor)]);
    out
}

/// The headings at the top level of a plan.
fn headings(lines: &[&str]) -> Vec<Heading> {
    let title_line = lines
        .iter()
        .position(|line| !line.chars().all(|c| c == ' ' || c == '\t'));
    // A plain first heading needs nothing after it to be read.
    let title_only = title_line.filter(|&at| {
        let first = lines[at];
        heading_text(first).is_some_and(|text| !text.is_empty())
            && (!first.contains('[') || !lines.iter().any(|line| line.contains("]:")))
            && lines[at + 1..]
                .iter()
                .find(|line| !trim(line).is_empty())
                .is_none_or(|line| !trim(line).eq_ignore_ascii_case("summary"))
    });
    let source = match title_only {
        Some(at) => lines[..=at].join("\n"),
        None => lines.join("\n"),
    };
    let line_of = |at: usize| source[..at].matches('\n').count();
    let mut found = Vec::new();
    let mut depth = 0_usize;
    let mut open: Option<(Range<usize>, Vec<Part>)> = None;
    for (event, range) in Parser::new(&source).into_offset_iter() {
        match &event {
            Event::Start(tag) => {
                if depth == 0 && matches!(tag, Tag::Heading { .. }) {
                    open = Some((range, Vec::new()));
                } else if let Some((_, inner)) = &mut open {
                    inner.push((range, None));
                }
                depth += 1;
                continue;
            }
            Event::End(tag) => {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && matches!(tag, TagEnd::Heading(_))
                    && let Some((whole, inner)) = open.take()
                {
                    let index = line_of(whole.start);
                    let last = whole.start + source[whole].trim_end_matches('\n').len();
                    let end = line_of(last);
                    let text = match end > index {
                        true => lines[index..end]
                            .iter()
                            .map(|line| trim(line))
                            .filter(|line| !line.is_empty())
                            .collect::<Vec<_>>()
                            .join(" "),
                        false => heading_text(lines[index]).unwrap_or_default(),
                    };
                    if !text.is_empty() {
                        found.push(Heading {
                            index,
                            end,
                            text,
                            plain: plain_content(&source, &inner),
                        });
                    }
                }
                continue;
            }
            _ => {}
        }
        if let Some((_, inner)) = &mut open {
            let text = match event {
                Event::Text(text) => Some(text.into_string()),
                _ => None,
            };
            inner.push((range, text));
        }
    }
    found
}

fn without_mark(markdown: &str) -> &str {
    markdown.strip_prefix('\u{feff}').unwrap_or(markdown)
}

fn normalized(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// `proposedPlanTitle`.
pub(super) fn title(markdown: &str) -> Option<String> {
    let markdown = without_mark(markdown);
    let first = markdown.split(['\r', '\n']).next().unwrap_or_default();
    let self_contained =
        !first.contains('[') && heading_text(first).is_some_and(|text| !text.is_empty());
    let source = match self_contained {
        true => first.to_owned(),
        false => normalized(markdown),
    };
    let lines: Vec<&str> = source.split('\n').collect();
    let heading = headings(&lines).into_iter().next()?;
    let joined = heading
        .plain
        .split('\n')
        .map(trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Some(joined).filter(|title| !title.is_empty())
}

/// `stripDisplayedPlanMarkdown`: the plan without its title and a "Summary"
/// heading. HTML comments before the title stay.
pub(super) fn displayed(markdown: &str) -> String {
    let source = without_mark(markdown);
    let trimmed = source.trim_end_matches(is_js_whitespace);
    let text = normalized(trimmed);
    let lines: Vec<&str> = text.split('\n').collect();
    let whole = normalized(source);
    let mut found = headings(&whole.split('\n').collect::<Vec<_>>()).into_iter();
    let title = found.next();
    let next = found.next();

    let mut start = 0;
    let mut comment: Option<usize> = None;
    let mut preamble: Vec<(usize, usize)> = Vec::new();
    for line in &lines {
        let spaces = line.len() - line.trim_start_matches(' ').len();
        if comment.is_none() && spaces <= 3 && line[spaces..].starts_with("<!--") {
            comment = Some(start);
        }
        if comment.is_none() && !trim(line).is_empty() && heading_text(line).as_deref() != Some("")
        {
            break;
        }
        let mut cursor = 0;
        while let Some(opened) = comment {
            let Some(end) = line[cursor..].find("-->").map(|at| at + cursor) else {
                break;
            };
            let rest = line[end + 3..].trim_start_matches(is_js_whitespace);
            if rest.starts_with("<!--") && rest[4..].contains("-->") {
                cursor = line.len() - rest.len();
                continue;
            }
            if !preamble.is_empty() || !rest.is_empty() {
                preamble.push((opened, start + 1));
            }
            comment = None;
        }
        start += 1;
    }

    let first_block = preamble.first().map(|&(at, _)| at);
    if title.is_none()
        && let Some(at) = first_block
    {
        return lines[at..].join("\n");
    }
    let content_start = start;
    if let Some(title) = &title {
        start = title.end + 1;
    }
    let blank = |at: usize| lines.get(at).is_some_and(|line| trim(line).is_empty());
    while blank(start) {
        start += 1;
    }
    let summary = |text: &str| text.eq_ignore_ascii_case("summary");
    if lines
        .get(start)
        .and_then(|line| heading_text(line))
        .is_some_and(|text| summary(&text))
    {
        start += 1;
    } else if let Some(next) = next.filter(|next| next.index == start && summary(&next.text)) {
        start = next.end + 1;
    }
    while blank(start) {
        start += 1;
    }
    let body = lines.get(start..).unwrap_or_default().join("\n");
    if let Some(title) = title.filter(|title| title.index > content_start) {
        let from = first_block.unwrap_or(content_start);
        let mut before = &lines[from..title.index];
        while before.last().is_some_and(|line| trim(line).is_empty()) {
            before = &before[..before.len() - 1];
        }
        let before = before.join("\n");
        if body.is_empty() {
            return before;
        }
        // A link definition no one refers to keeps the two parts' lists apart.
        let used: HashSet<&str> = before
            .split(|c: char| !c.is_ascii_digit())
            .chain(body.split(|c: char| !c.is_ascii_digit()))
            .collect();
        let mut label = 0_u64;
        while used.contains(label.to_string().as_str()) {
            label += 1;
        }
        return format!("{before}\n\n[{label}]: <>\n\n{body}");
    }
    if first_block.is_none() {
        return body;
    }
    let preamble = preamble
        .iter()
        .map(|&(start, end)| lines[start..end].join("\n"))
        .collect::<Vec<_>>()
        .join("\n");
    match body.is_empty() {
        true => preamble,
        false => format!("{preamble}\n\n{body}"),
    }
}
