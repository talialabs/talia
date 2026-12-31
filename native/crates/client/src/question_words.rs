//! The words of an agent's question where it stands on one line, without the signs of its
//! Markdown. Questions name globs, types, tags and files, and Markdown reads some of those as
//! signs: no word may go, and where it is in doubt whether something is a sign it stays.

use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};

fn options() -> Options {
    Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS
}

/// More passes than any question needs: each takes a layer of nested pairs.
const PASSES: usize = 8;

/// The question on one line. A tag is its letters, and an entry of a list keeps its number or dot.
#[must_use]
pub fn line(question: &str) -> String {
    let on_a_line = |words: &str| words.split_whitespace().collect::<Vec<_>>().join(" ");
    let typed = question;
    let question = &*whole(typed);
    let mut words = String::new();
    for (event, range) in Parser::new_ext(question, options()).into_offset_iter() {
        match event {
            Event::Start(Tag::Item) => {
                let mark = question[range].split_whitespace().next();
                words.push(' ');
                words.push_str(mark.unwrap_or_default());
                words.push(' ');
            }
            // "> 5 MB" compares, and "# of retries" counts.
            Event::Start(Tag::BlockQuote(_) | Tag::Heading { .. }) => {
                words.push(' ');
                let source = question[range].trim_start();
                let said = source.trim_start_matches(['>', '#']).trim_start();
                let sign = &source[..source.len() - source.trim_start_matches(['>', '#']).len()];
                let next = said.chars().next();
                if next
                    .is_some_and(|next| next.is_ascii_digit() || sign == "#" && next.is_lowercase())
                {
                    words.push_str(sign);
                    words.push(' ');
                }
            }
            Event::Start(Tag::Paragraph | Tag::CodeBlock(_) | Tag::HtmlBlock) => words.push(' '),
            Event::Text(text) | Event::Code(text) | Event::Html(text) | Event::InlineHtml(text) => {
                words.push_str(&text);
            }
            Event::TaskListMarker(done) => words.push_str(if done { " [x] " } else { " [ ] " }),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::TableCell
                | TagEnd::CodeBlock
                | TagEnd::HtmlBlock
                | TagEnd::BlockQuote(_),
            ) => words.push(' '),
            _ => {}
        }
    }
    match on_a_line(&words) {
        // Nothing but signs: better those than an empty line.
        words if words.is_empty() => on_a_line(typed),
        words => words,
    }
}

/// The question as Markdown that loses none of its words: what it would read as heavy or slanted
/// and may be a glob, a product or a name is written so that its signs show.
#[must_use]
pub fn whole(question: &str) -> String {
    let mut question = question.to_owned();
    for _ in 0..PASSES {
        let mut letters: Vec<usize> = Parser::new_ext(&question, options())
            .into_offset_iter()
            .filter_map(|(event, range)| {
                let sign = match event {
                    Event::Start(Tag::Strong) => 2,
                    Event::Start(Tag::Emphasis) => 1,
                    Event::Start(Tag::Strikethrough)
                        if question[range.clone()].starts_with("~~") =>
                    {
                        2
                    }
                    Event::Start(Tag::Strikethrough) => 1,
                    _ => return None,
                };
                (!is_marked(&question, &range, sign)).then_some((range, sign))
            })
            .flat_map(|(range, sign)| {
                (range.start..range.start + sign).chain(range.end - sign..range.end)
            })
            .collect();
        if letters.is_empty() {
            break;
        }
        letters.sort_unstable();
        letters.dedup();
        // From the end, so that the places of the others stay.
        for at in letters.into_iter().rev() {
            question.insert(at, '\\');
        }
    }
    question
}

const SIGNS: [char; 3] = ['*', '_', '~'];

/// Whether the pair of `sign` letters around `range` surely marks words: it stands at the edges of
/// words, not inside one, a path or a number.
fn is_marked(question: &str, range: &Range<usize>, sign: usize) -> bool {
    // These scripts have no spaces between words.
    let unspaced = |one: char| one >= '\u{2e80}';
    let before = question[..range.start]
        .trim_end_matches(SIGNS)
        .chars()
        .next_back();
    let opens = before
        .is_none_or(|one| one.is_whitespace() || unspaced(one) || "([{\"'“‘«¿¡—–".contains(one));
    let mut after = question[range.end..].trim_start_matches(SIGNS).chars();
    let closes = match after.next() {
        None => true,
        Some('.' | ',' | ';' | ':' | '!' | '?' | '…') => {
            // "*.rs" goes on after its dot.
            let next = after.next();
            next.is_none_or(|next| !(next.is_ascii_alphanumeric() || "/\\*_".contains(next)))
        }
        Some(one) => one.is_whitespace() || unspaced(one) || ")]}\"'”’»—–".contains(one),
    };
    let inside = &question[range.start + sign..range.end - sign];
    let words = inside.trim_matches(SIGNS);
    let path = words.starts_with(['/', '\\', '.']) || words.ends_with(['/', '\\']);
    // `__init__` is a name.
    let name = question[range.clone()].starts_with('_') && !words.contains(char::is_whitespace);
    opens && closes && !path && !name && !words.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_only_looks_like_a_sign_stays() {
        for question in [
            "Use <div> or <span>?",
            "Return Option<String> or Vec<T>?",
            "<details> or <summary>?",
            "src/*.rs and tests/*.rs",
            "**/*.rs and src/**",
            "*.rs/*.ts or *?",
            "2*3*4",
            "2**3**4",
            "2~3 days or 4~5 days?",
            "__init__.py",
            "Is __init__ or _private_ right?",
            "my_long_name or my__other__name?",
            "1. Keep or 2. drop?",
            "> 5 MB?",
            "# of retries?",
            "#5 or #6?",
        ] {
            assert_eq!(line(question), question);
        }
    }

    #[test]
    fn signs_at_the_edges_of_words_go() {
        for (question, words) in [
            ("Should the signal **start**?", "Should the signal start?"),
            (
                "Is *this* or (__that one__) meant?",
                "Is this or (that one) meant?",
            ),
            ("***Both*** of ~~them~~, **now**.", "Both of them, now."),
            ("Keep `src/*.rs`\nor `Vec<T>`?", "Keep src/*.rs or Vec<T>?"),
            ("See [the notes](https://example.test/a)?", "See the notes?"),
            ("## Which one?\n\n- **a**\n- b", "Which one? - a - b"),
            ("保留**旧的**吗?", "保留旧的吗?"),
            (
                "```rust\nlet a = b * c;\n```\nIs it right?",
                "let a = b * c; Is it right?",
            ),
            ("**The glob src/*.rs** or not?", "The glob src/*.rs or not?"),
            ("**", "**"),
            ("", ""),
        ] {
            assert_eq!(line(question), words, "{question:?}");
        }
    }

    #[test]
    fn a_question_written_out_keeps_its_signs() {
        assert_eq!(whole("2*3*4, **now**"), "2\\*3\\*4, **now**");
        assert_eq!(whole("`2*3*4`"), "`2*3*4`");
    }
}
