//! The pictures Codex made, put into its reply (`generatedImageMarkdown.ts`).

use std::collections::HashSet;

use percent_encoding::percent_decode_str;
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};

/// `appendGeneratedImageEmbeds`: an embed for each picture in `saved` that the
/// reply does not show yet. Upstream also sees what an `<img>` tag shows.
pub(super) fn append<'a>(text: &str, saved: impl IntoIterator<Item = &'a String>) -> String {
    let mut shown: HashSet<String> = Parser::new(text)
        .filter_map(|event| match event {
            Event::Start(Tag::Image { dest_url, .. }) => Some(key(&host_path(&dest_url))),
            _ => None,
        })
        .collect();
    let missing: Vec<&String> = { saved.into_iter() }
        .filter(|path| shown.insert(key(path)))
        .collect();
    if missing.is_empty() {
        return text.to_owned();
    }
    let mut result = text.to_owned();
    if let Some(end) = unclosed_block_end(text) {
        if !text.ends_with(['\r', '\n']) {
            result.push('\n');
        }
        result.push_str(&end);
    }
    for path in missing {
        if !result.is_empty() {
            result.push_str("\n\n");
        }
        result.push_str(&embed(path));
    }
    result
}

/// `imageEmbed`, for the paths of this machine.
fn embed(path: &str) -> String {
    let mut target = String::new();
    for ch in path.chars() {
        match ch {
            '%' => target.push_str("%25"),
            '?' => target.push_str("%3F"),
            '#' => target.push_str("%23"),
            '&' => target.push_str("%26"),
            '\\' => target.push_str("%5C"),
            '\r' => target.push_str("%0D"),
            '\n' => target.push_str("%0A"),
            '<' | '>' => target.extend(['\\', ch]),
            ch => target.push(ch),
        }
    }
    format!("![](<{target}>)")
}

/// `markdownDestinationHostPath`: the file a destination names.
fn host_path(destination: &str) -> String {
    let is_file = destination
        .get(..5)
        .is_some_and(|it| it.eq_ignore_ascii_case("file:"));
    let path = if is_file {
        destination[5..].trim_start_matches("//")
    } else {
        destination
    };
    let path = path.split(['?', '#']).next().unwrap_or_default();
    // One that does not decode is kept as it is.
    let decoded = percent_decode_str(path).decode_utf8();
    decoded.map_or_else(|_| path.to_owned(), |it| it.into_owned())
}

/// `normalizeProjectPathForComparison`
fn key(path: &str) -> String {
    let path = path.trim();
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() { path } else { trimmed }.to_owned()
}

/// An unclosed fence or block of HTML would swallow what is appended: what
/// ends it. Only one at the root can, as nested ones end with what holds them.
fn unclosed_block_end(text: &str) -> Option<String> {
    let mut depth = 0_usize;
    let mut last = None;
    for (event, range) in Parser::new(text).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    last = Some((Some(tag), range));
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            _ if depth == 0 => last = Some((None, range)),
            _ => {}
        }
    }
    let (tag, range) = last?;
    let source = text.get(range)?.trim_end_matches(['\r', '\n']);
    match tag? {
        Tag::HtmlBlock => html_end(source),
        Tag::CodeBlock(CodeBlockKind::Fenced(_)) => fence_end(source),
        _ => None,
    }
}

fn html_end(source: &str) -> Option<String> {
    let start = indented(source)?;
    let lower = start.to_ascii_lowercase();
    let raw = ["script", "pre", "style", "textarea"];
    let opened = raw.into_iter().find(|tag| {
        let rest = lower.strip_prefix('<').and_then(|it| it.strip_prefix(tag));
        rest.is_some_and(|it| {
            it.chars()
                .next()
                .is_none_or(|next| next == '>' || next.is_whitespace())
        })
    });
    if let Some(tag) = opened {
        let all = source.to_ascii_lowercase();
        let closed = raw.iter().any(|it| all.contains(&format!("</{it}>")));
        // As the reply wrote it.
        let name = start.get(1..=tag.len())?;
        return (!closed).then(|| format!("</{name}>"));
    }
    (start.starts_with("<!--") && !source.contains("-->")).then(|| "-->".to_owned())
}

/// `^ {0,3}`
fn indented(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches(' ');
    (line.len() - rest.len() <= 3).then_some(rest)
}

/// The run of backticks or tildes, three at least, that `line` begins with.
fn fence(line: &str) -> Option<&str> {
    let rest = indented(line)?;
    let mark = rest.chars().next().filter(|it| matches!(it, '`' | '~'))?;
    let length = rest.len() - rest.trim_start_matches(mark).len();
    (length >= 3).then(|| &rest[..length])
}

fn fence_end(source: &str) -> Option<String> {
    let mut lines = source.split(['\r', '\n']).filter(|line| !line.is_empty());
    let opening = fence(lines.next()?)?;
    let closed = lines.next_back().is_some_and(|line| {
        fence(line).is_some_and(|closing| {
            let after = line.trim_start_matches(' ').get(closing.len()..);
            closing.starts_with(&opening[..1])
                && closing.len() >= opening.len()
                && after.is_some_and(|it| it.trim_matches(['\t', ' ']).is_empty())
        })
    });
    (!closed).then(|| opening.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    /// `tests/oracle/images.mjs`
    #[test]
    fn a_reply_gets_the_pictures_upstream_appends() {
        let cases = include_str!("../../tests/fixtures/embeds.json");
        let cases: Vec<Value> = serde_json::from_str(cases).unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let saved: Vec<String> = serde_json::from_value(case["saved"].clone()).unwrap();
            let out = super::append(case["text"].as_str().unwrap(), &saved);
            assert_eq!(out, case["out"], "{case}");
        }
    }
}
