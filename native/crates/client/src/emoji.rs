//! GitHub's `:alias:` emoji, as the web app expands them in the words of a GitHub change request
//! (`expandGithubEmojiAliases`): in prose, never in code.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::LazyLock;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};

/// From the web app's table, written by `tests/upstream/emoji.mjs` (github/gemoji, MIT).
static ALIASES: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    include_str!("emoji/aliases.txt")
        .lines()
        .filter_map(|line| line.split_once(' '))
        .collect()
});

fn named(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'+' | b'-')
}

/// `words` with each name that GitHub knows as its emoji. A colon closes one name only.
#[must_use]
pub fn expand(words: &str) -> Cow<'_, str> {
    let bytes = words.as_bytes();
    let mut out = String::new();
    let (mut copied, mut at) = (0, 0);
    while at < bytes.len() {
        if bytes[at] != b':' {
            at += 1;
            continue;
        }
        let end = bytes[at + 1..]
            .iter()
            .position(|byte| !named(*byte))
            .map_or(bytes.len(), |length| at + 1 + length);
        let closed = end > at + 1 && bytes.get(end) == Some(&b':');
        match closed.then(|| ALIASES.get(&words[at + 1..end])).flatten() {
            Some(emoji) => {
                out.push_str(&words[copied..at]);
                out.push_str(emoji);
                copied = end + 1;
                at = end + 1;
            }
            None => at = end.max(at + 1),
        }
    }
    if copied == 0 {
        return Cow::Borrowed(words);
    }
    out.push_str(&words[copied..]);
    Cow::Owned(out)
}

/// A Markdown text with the names of its prose expanded; its code, addresses and HTML stay.
#[must_use]
pub fn markdown(source: &str) -> Cow<'_, str> {
    if !source.contains(':') {
        return Cow::Borrowed(source);
    }
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_GFM;
    // The stretches of prose, joined where the parser cut one word in two.
    let mut prose: Vec<Range<usize>> = Vec::new();
    let mut code = false;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code = true,
            Event::End(TagEnd::CodeBlock) => code = false,
            Event::Text(_) if !code => match prose.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => prose.push(range),
            },
            _ => {}
        }
    }
    let mut out = String::new();
    let mut copied = 0;
    for range in prose {
        if let Cow::Owned(expanded) = expand(&source[range.clone()]) {
            out.push_str(&source[copied..range.start]);
            out.push_str(&expanded);
            copied = range.end;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(source);
    }
    out.push_str(&source[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_reads_as_the_web_apps() {
        let cases = include_str!("../tests/upstream/expected/emoji.json");
        let cases: serde_json::Value = serde_json::from_str(cases).expect("cases");
        for case in cases.as_array().expect("cases") {
            let line = case["line"].as_str().expect("a line");
            assert_eq!(
                expand(line),
                case["shown"].as_str().expect("words"),
                "{line}"
            );
        }
    }

    #[test]
    fn code_keeps_its_names_and_a_name_with_underscores_is_one() {
        let source = "a :white_check_mark: `:tada:` [:fire:](http://x/:tada:)\n\n```\n:tada:\n```\n    :tada:\n";
        assert_eq!(
            markdown(source),
            "a ✅ `:tada:` [🔥](http://x/:tada:)\n\n```\n:tada:\n```\n    :tada:\n"
        );
        assert!(matches!(markdown("10:30 and no more"), Cow::Borrowed(_)));
    }
}
