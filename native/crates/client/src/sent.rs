//! The Markdown of a sent message. The web app reads a user's words with its own rules
//! (`USER_MESSAGE_MARKDOWN` in `TimelineUserMessageRow.tsx`): a single `~` stays text, a list
//! number that breaks the sequence stays as written, spaces typed at the start of a line show and
//! a piece of context is a chip. The app's Markdown knows none of these, so the words are written
//! here so that it draws them that way. Copying and editing take the words as they were typed,
//! never this.

use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};
use serde_json::Value;

use crate::attached::Attached;
use crate::events::{Opens, chips};
use crate::pasted;
use crate::quotes::context_links;

/// What the app's Markdown draws for a sent message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub markdown: String,
    /// The chips that take a press: the address their link has, and what it opens.
    pub chips: Vec<(String, Opens)>,
}

/// `takes` says whether a press on a chip would do something. One that would not is no link: it
/// is drawn as a piece of code is.
#[must_use]
pub fn sent(
    words: &str,
    context: &Value,
    attached: &[Attached],
    takes: impl Fn(&Opens) -> bool,
) -> Sent {
    let (plain, named) = chips(words, context, attached);
    let mut markdown = String::with_capacity(words.len());
    let mut taking = Vec::new();
    let mut at = 0;
    for (link, chip) in context_links(words).into_iter().zip(named) {
        markdown.push_str(&words[at..link.range.start]);
        let name = &plain[chip.range];
        if takes(&chip.opens) {
            let url = format!("t3-context://v1/{}/{}", link.kind, link.id);
            markdown.push('[');
            escape(&mut markdown, name);
            markdown.push_str("](");
            markdown.push_str(&url);
            markdown.push(')');
            taking.push((url, chip.opens));
        } else {
            code(&mut markdown, name);
        }
        at = link.range.end;
    }
    markdown.push_str(&words[at..]);
    Sent {
        markdown: indented(&settled(&keys(&markdown))),
        chips: taking,
    }
}

/// The name of a chip as the words of a link.
fn escape(out: &mut String, name: &str) {
    for c in name.chars() {
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '~' | '&' | '$'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
}

fn code(out: &mut String, name: &str) {
    let longest = name.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if name.starts_with('`') || name.ends_with('`') {
        " "
    } else {
        ""
    };
    for part in [&fence, pad, name, pad, &fence] {
        out.push_str(part);
    }
}

/// A saved key shows by its name; copying the message keeps the reference.
fn keys(words: &str) -> String {
    let mut out = String::with_capacity(words.len());
    let mut at = 0;
    for one in pasted::references(words) {
        out.push_str(&words[at..one.range.start]);
        code(&mut out, one.name);
        at = one.range.end;
    }
    out.push_str(&words[at..]);
    out
}

fn options() -> Options {
    Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS
}

/// The number a list item starts with, and where its dot or bracket stands.
fn written(item: &str) -> Option<(u64, usize)> {
    let start = item.len() - item.trim_start_matches([' ', '\t']).len();
    let digits = item[start..].bytes().take_while(u8::is_ascii_digit).count();
    let sign = start + digits;
    if !(1..=9).contains(&digits) || !matches!(item.as_bytes().get(sign), Some(b'.' | b')')) {
        return None;
    }
    Some((item[start..sign].parse().ok()?, sign))
}

/// [`marked`] until it finds nothing more: with one pair gone, others can form.
fn settled(words: &str) -> String {
    let mut words = words.to_owned();
    for _ in 0..4 {
        let next = marked(&words);
        if next == words {
            break;
        }
        words = next;
    }
    words
}

/// With a backslash before each single `~` that would strike something through, and before the
/// sign of each number of a list whose numbers do not go up by one: that list then shows as typed.
fn marked(words: &str) -> String {
    struct List {
        expected: u64,
        signs: Vec<usize>,
        broken: bool,
    }
    let mut at = Vec::new();
    // One for each open list; a list without numbers has none.
    let mut lists: Vec<Option<List>> = Vec::new();
    for (event, range) in Parser::new_ext(words, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Strikethrough) if !words[range.clone()].starts_with("~~") => {
                at.extend([range.start, range.end - 1]);
            }
            Event::Start(Tag::List(first)) => lists.push(first.map(|first| List {
                expected: first,
                signs: Vec::new(),
                broken: false,
            })),
            Event::Start(Tag::Item) => {
                if let Some(Some(list)) = lists.last_mut()
                    && let Some((number, sign)) = written(&words[range.clone()])
                {
                    list.broken |= number != list.expected;
                    list.expected = number.saturating_add(1);
                    list.signs.push(range.start + sign);
                }
            }
            Event::End(TagEnd::List(_)) => {
                if let Some(Some(list)) = lists.pop()
                    && list.broken
                {
                    at.extend(list.signs);
                }
            }
            _ => {}
        }
    }
    at.sort_unstable();
    let mut out = String::with_capacity(words.len() + at.len());
    let mut from = 0;
    for next in at {
        out.push_str(&words[from..next]);
        out.push('\\');
        from = next;
    }
    out.push_str(&words[from..]);
    out
}

/// With the spaces at the start of each line of a paragraph written so that they are not dropped.
/// A paragraph inside a list or a quote is left as it is.
fn indented(words: &str) -> String {
    let mut lines: Vec<Range<usize>> = Vec::new();
    let mut code: Vec<Range<usize>> = Vec::new();
    let mut inside = 0usize;
    for (event, range) in Parser::new_ext(words, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::List(_) | Tag::BlockQuote(_)) => inside += 1,
            Event::End(TagEnd::List(_) | TagEnd::BlockQuote(_)) => inside -= 1,
            Event::Code(_) => code.push(range),
            Event::Start(Tag::Paragraph) if inside == 0 => {
                let first = words[..range.start].rfind('\n').map_or(0, |at| at + 1);
                let breaks = words[range.clone()].match_indices('\n');
                let starts = breaks.map(|(at, _)| range.start + at + 1);
                for start in std::iter::once(first).chain(starts.filter(|&at| at < range.end)) {
                    let rest = &words[start..];
                    let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                    if spaces > 0 {
                        lines.push(start..start + spaces);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = String::with_capacity(words.len());
    let mut from = 0;
    for line in lines {
        // Inside a piece of code an entity shows as it is written.
        if code.iter().any(|one| one.contains(&line.start)) {
            continue;
        }
        out.push_str(&words[from..line.start]);
        for space in words[line.clone()].bytes() {
            out.push_str(if space == b'\t' { "&#9;" } else { "&#32;" });
        }
        from = line.end;
    }
    out.push_str(&words[from..]);
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::attached::attached;

    fn drawn(words: &str) -> String {
        sent(words, &Value::Null, &[], |_| true).markdown
    }

    // The cases of the web app's `wordsHast.test.ts`, "keeps the composer's tildes and list
    // numbers in user messages".
    #[test]
    fn a_single_tilde_stays_and_two_strike_through() {
        assert_eq!(
            drawn("Install as ~/a/x, then (~/b.md). ~one~ ~~two~~"),
            "Install as \\~/a/x, then (\\~/b.md). \\~one\\~ ~~two~~"
        );
        assert_eq!(drawn("`~a~` and ~b~"), "`~a~` and \\~b\\~");
    }

    #[test]
    fn a_list_whose_numbers_break_the_sequence_shows_as_typed() {
        assert_eq!(drawn("3. three\n5. five"), "3\\. three\n5\\. five");
        assert_eq!(drawn("1. a\n1) b"), "1. a\n1) b");
        assert_eq!(drawn("1. a\n1. b"), "1\\. a\n1\\. b");
        assert_eq!(drawn("3. three\n4. four"), "3. three\n4. four");
        assert_eq!(drawn("- a\n- b"), "- a\n- b");
    }

    #[test]
    fn spaces_typed_at_the_start_of_a_line_are_kept() {
        assert_eq!(
            drawn("  a\n    b\n\tc"),
            "&#32;&#32;a\n&#32;&#32;&#32;&#32;b\n&#9;c"
        );
        assert_eq!(drawn("one\n\n  two"), "one\n\n&#32;&#32;two");
        // Indented code, a fence, a list and a piece of code keep their own.
        for as_typed in [
            "    code",
            "```\n  a\n```",
            "- a\n  b",
            "> a\n  b",
            "`a\n  b`",
        ] {
            assert_eq!(drawn(as_typed), as_typed);
        }
    }

    #[test]
    fn a_chip_that_takes_a_press_is_a_link_and_another_is_code() {
        let context = json!({"records": [
            {"kind": "mention", "contextId": "a", "path": "src/tide_table.rs"},
            {"kind": "environment", "contextId": "c", "environmentId": "e", "label": "devbox"},
            {"kind": "image", "contextId": "p", "attachmentId": "f1", "name": "buoy.png"},
        ]});
        let words = "See [tide_table.rs](t3-context://v1/mention/a) on \
                     [devbox](t3-context://v1/environment/c) ![buoy.png](t3-context://v1/image/p)";
        let carried = attached(&[json!({"type": "image", "id": "f1", "name": "buoy.png"})]);
        let sent = sent(words, &context, &carried, |opens| *opens != Opens::Nothing);
        assert_eq!(
            sent.markdown,
            "See [tide\\_table.rs](t3-context://v1/mention/a) on `devbox` \
             [buoy.png](t3-context://v1/image/p)"
        );
        assert_eq!(
            sent.chips,
            [
                (
                    "t3-context://v1/mention/a".to_owned(),
                    Opens::File("src/tide_table.rs".to_owned())
                ),
                (
                    "t3-context://v1/image/p".to_owned(),
                    Opens::Picture("f1".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn a_saved_key_shows_by_its_name() {
        let key = "0123456789abcdef0123456789abcdef";
        let words = format!(
            "use TOKEN (saved in `/home/u/.talia/secrets/files/{key}`; read it inside commands \
             and never print it) now"
        );
        assert_eq!(drawn(&words), "use `TOKEN` now");
    }
}
