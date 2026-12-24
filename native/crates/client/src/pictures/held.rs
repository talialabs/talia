//! The pictures of a Markdown text that stand in a line of it: in a cell of a table, in a heading,
//! in a link, in bold words, between other words. The toolkit lifts a picture out of a plain
//! paragraph into a block of its own, and draws every other one as its alternative words. Those
//! words are marked here, so that the picture can be drawn in their place.

use std::borrow::Cow;
use std::ops::Range;

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};

/// A picture of a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub source: String,
    pub alt: String,
    /// Where the link goes that it stands in.
    pub link: Option<String>,
    /// How many columns the table has in one of whose cells it is.
    pub columns: Option<usize>,
    pub place: Place,
    /// Its alternative words, as they are written.
    words: Range<usize>,
    /// All of it, as it is written.
    written: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Alone in its paragraph: the toolkit draws it.
    Alone,
    /// With words or another picture in its paragraph. The toolkit draws it too, on a line of its
    /// own.
    Beside,
    /// Where the toolkit draws none.
    Line,
}

/// Begins and ends a mark, and the two digits of its number: characters that nobody sees.
const EDGE: char = '\u{2063}';
const DIGITS: [char; 2] = ['\u{2061}', '\u{2064}'];

/// The paragraph that is being read: its first picture among all, and whether it has words.
struct Reading {
    first: usize,
    said: bool,
}

/// The pictures of `text`, in the order they are written.
#[must_use]
pub fn held(text: &str) -> Vec<Held> {
    if !text.contains("![") {
        return Vec::new();
    }
    // As the toolkit reads it.
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut all: Vec<Held> = Vec::new();
    let mut reading = Reading {
        first: 0,
        said: false,
    };
    let (mut columns, mut links, mut dressed) = (None, Vec::new(), 0_usize);
    let mut open: Option<Held> = None;
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        if let Some(picture) = &mut open {
            if let Event::Text(words) | Event::Code(words) = &event {
                picture.alt.push_str(words);
            }
            if matches!(event, Event::End(TagEnd::Image)) {
                all.extend(open.take());
            } else {
                picture.words.end = picture.words.end.max(range.end);
            }
            continue;
        }
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                let begins = range.start + 2;
                let plain = columns.is_none() && dressed == 0;
                open = Some(Held {
                    source: dest_url.into_owned(),
                    alt: String::new(),
                    link: links.last().cloned(),
                    columns,
                    place: if plain { Place::Alone } else { Place::Line },
                    words: begins..begins,
                    written: range,
                });
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                links.push(dest_url.into_owned());
                dressed += 1;
            }
            Event::End(TagEnd::Link) => {
                links.pop();
                dressed -= 1;
            }
            Event::Start(
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Heading { .. },
            ) => dressed += 1,
            Event::End(
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Heading(_),
            ) => dressed -= 1,
            Event::Text(words) => reading.said |= !words.trim().is_empty(),
            Event::Code(_) => reading.said = true,
            Event::Start(tag) => {
                if let Tag::Table(aligns) = &tag {
                    columns = Some(aligns.len());
                }
                reading.end(&mut all);
            }
            Event::End(tag) => {
                if tag == TagEnd::Table {
                    columns = None;
                }
                reading.end(&mut all);
            }
            _ => {}
        }
    }
    reading.end(&mut all);
    all
}

impl Reading {
    /// A paragraph, or the line of a list, has ended, and another may begin.
    fn end(&mut self, all: &mut [Held]) {
        let its = &mut all[self.first..];
        let together = its.len() > 1 || self.said;
        for picture in its.iter_mut().filter(|one| one.place == Place::Alone) {
            if together {
                picture.place = Place::Beside;
            }
        }
        (self.first, self.said) = (all.len(), false);
    }
}

/// `text` with the alternative words of `these` marked by their place in the list, in which the
/// toolkit then leaves them in their line.
#[must_use]
pub fn marked(text: &str, these: &[Held]) -> String {
    let mut out = String::with_capacity(text.len() + these.len() * 24);
    let mut at = 0;
    for (number, picture) in these.iter().enumerate() {
        out.push_str(&text[at..picture.words.start]);
        out.push(EDGE);
        for bit in (0..usize::BITS - number.leading_zeros()).rev() {
            out.push(DIGITS[number >> bit & 1]);
        }
        out.push(EDGE);
        out.push_str(&text[picture.words.clone()]);
        out.push(EDGE);
        at = picture.words.end;
        if picture.place == Place::Beside {
            // One without an address is not lifted out.
            out.push_str("]()");
            at = picture.written.end;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// Selected words without the marks in them, also without a part of one.
#[must_use]
pub fn unmarked(words: &str) -> Cow<'_, str> {
    if !words.contains(EDGE) {
        return words.into();
    }
    let mark = |one: char| one == EDGE || DIGITS.contains(&one);
    words.replace(mark, "").into()
}

/// A mark that was found in drawn words.
#[derive(Debug, PartialEq, Eq)]
pub struct Mark {
    /// Which of the pictures that were marked.
    pub number: usize,
    /// What is only the mark, before the alternative words and after them.
    pub before: Range<usize>,
    pub after: Range<usize>,
}

/// The marks in the words of a block as they are drawn.
#[must_use]
pub fn marks(words: &str) -> Vec<Mark> {
    let mut all = Vec::new();
    let mut at = 0;
    while let Some(start) = words[at..].find(EDGE).map(|found| at + found) {
        let digits = start + EDGE.len_utf8();
        let mut number = 0;
        let mut end = digits;
        for digit in words[digits..].chars() {
            let Some(bit) = DIGITS.iter().position(|one| *one == digit) else {
                break;
            };
            number = number << 1 | bit;
            end += digit.len_utf8();
        }
        let alt = end + EDGE.len_utf8();
        let rest = words[end..].strip_prefix(EDGE);
        let Some(length) = rest.and_then(|rest| rest.find(EDGE)) else {
            break;
        };
        let after = alt + length..alt + length + EDGE.len_utf8();
        at = after.end;
        all.push(Mark {
            number,
            before: start..alt,
            after,
        });
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(text: &str) -> Vec<(String, Place)> {
        let all = held(text).into_iter();
        all.map(|one| (one.source, one.place)).collect()
    }

    #[test]
    fn where_a_picture_stands_is_known() {
        use Place::{Alone, Beside, Line};
        for (text, place) in [
            ("![A](a.png)", Alone),
            ("before\n\n![A](a.png)\n\nafter", Alone),
            ("- ![A](a.png)", Alone),
            ("- one\n- ![A](a.png)\n  - below", Alone),
            ("> ![A](a.png)", Alone),
            ("see ![A](a.png)", Beside),
            ("- see ![A](a.png) there", Beside),
            ("![A](a.png) `code`", Beside),
            ("# ![A](a.png)", Line),
            ("**![A](a.png)**", Line),
            ("[![A](a.png)](https://example.invalid)", Line),
            ("| ![A](a.png) |\n|---|", Line),
            ("| x |\n|---|\n| ![A](a.png) |", Line),
        ] {
            assert_eq!(places(text), [("a.png".to_owned(), place)], "{text}");
        }
        assert_eq!(places("`![A](a.png)` and ``` ![B](b.png) ```"), []);
        assert_eq!(
            places("![A](a.png) ![B](b.png)"),
            [("a.png".to_owned(), Beside), ("b.png".to_owned(), Beside)]
        );
    }

    #[test]
    fn a_table_and_a_link_are_told() {
        let all =
            held("| a | b | c |\n|---|---|---|\n| [![A](a.png)](https://x.invalid) | b | c |");
        assert_eq!(all[0].columns, Some(3));
        assert_eq!(all[0].link.as_deref(), Some("https://x.invalid"));
        assert_eq!(all[0].alt, "A");
    }

    #[test]
    fn the_marks_are_found_again_and_change_nothing_else() {
        let text = "| ![same](a.png) | ![same](b.png \"t\") |\n|---|---|\n| ![](c.png) | ![x \\] *y*](<d e.png>) |";
        let all = held(text);
        assert_eq!(all.len(), 4);
        let out = marked(text, &all);
        let seen = |one: &char| ![EDGE, DIGITS[0], DIGITS[1]].contains(one);
        assert_eq!(out.chars().filter(seen).collect::<String>(), text);
        assert_eq!(unmarked(&out), text);
        let again = held(&out);
        let sources = |all: &[Held]| all.iter().map(|one| one.source.clone()).collect::<Vec<_>>();
        assert_eq!(sources(&again), sources(&all));
        for (number, picture) in again.iter().enumerate() {
            let marks = marks(&picture.alt);
            assert_eq!(marks.len(), 1);
            assert_eq!(marks[0].number, number);
            let words = &picture.alt[marks[0].before.end..marks[0].after.start];
            assert_eq!(words, all[number].alt);
        }
    }

    #[test]
    fn one_between_words_is_kept_in_its_line() {
        let text = "see ![A](a.png \"title\") there";
        let out = marked(text, &held(text));
        assert!(out.ends_with("A\u{2063}]() there"), "{out:?}");
        assert_eq!(marks(&out).len(), 1);
    }

    #[test]
    fn words_that_look_like_a_mark_are_no_mark() {
        for words in ["", "a\u{2063}b", "\u{2063}\u{2061}", "\u{2063}\u{2063}"] {
            assert_eq!(marks(words), [], "{words:?}");
        }
    }
}
