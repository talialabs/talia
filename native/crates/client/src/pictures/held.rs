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
    /// The table in one of whose cells it is.
    pub table: Option<Grid>,
    pub place: Place,
    /// Its alternative words, as they are written.
    words: Range<usize>,
    /// All of it, as it is written: with the link that holds nothing else.
    written: Range<usize>,
    /// It is all that a link holds.
    linked: bool,
}

/// What room a table leaves the pictures in its cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grid {
    pub columns: usize,
    /// How many of them have a picture.
    pub pictured: usize,
    /// The letters of the longest cell of each other column, together, as far as they are not to
    /// be broken into lines.
    pub letters: usize,
}

/// Past this many letters the words of a cell have more lines.
const CELL_LETTERS: usize = 24;

/// A link that is being read.
struct Linked {
    address: String,
    /// Its first picture among all, and whether it has words.
    first: usize,
    said: bool,
}

/// The table that is being read.
struct Cells {
    /// Its first picture among all.
    first: usize,
    /// For each column its most letters in a cell, and whether it has a picture.
    columns: Vec<(usize, bool)>,
    /// The column that is read, and the letters in its cell so far.
    at: usize,
    letters: usize,
}

impl Cells {
    fn grid(&self) -> Grid {
        let bare = self.columns.iter().filter(|(_, pictured)| !pictured);
        Grid {
            columns: self.columns.len(),
            pictured: self
                .columns
                .iter()
                .filter(|(_, pictured)| *pictured)
                .count(),
            letters: bare.map(|(letters, _)| letters.min(&CELL_LETTERS)).sum(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Alone in its paragraph: the toolkit draws it.
    Alone,
    /// With words in its paragraph. The toolkit draws it too, on a line of its own.
    Beside,
    /// With other pictures in its paragraph and no words. The toolkit draws each on a line of its
    /// own.
    Together,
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

/// How the toolkit reads a text.
fn options() -> Options {
    Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::TABLES_INTERRUPT_PARAGRAPH
}

/// A stranger's `text` without a letter that begins a mark, also written as `&ic;`: its words
/// would be taken for a picture's and not be drawn. Another letter that nobody sees takes its
/// place, so that the text is read as before.
#[must_use]
pub fn unforged(text: &str) -> Cow<'_, str> {
    const OTHER: &str = "\u{200B}";
    let mut text = if text.contains(EDGE) {
        Cow::Owned(text.replace(EDGE, OTHER))
    } else {
        Cow::Borrowed(text)
    };
    if text.contains('&') {
        let read = Parser::new_ext(&text, options()).into_offset_iter();
        let found: Vec<Range<usize>> = read
            .filter(|(event, _)| matches!(event, Event::Text(words) if words.contains(EDGE)))
            .map(|(_, range)| range)
            .collect();
        for range in found.into_iter().rev() {
            text.to_mut().replace_range(range, OTHER);
        }
    }
    text
}

/// The pictures of `text`, in the order they are written.
#[must_use]
pub fn held(text: &str) -> Vec<Held> {
    if !text.contains("![") {
        return Vec::new();
    }
    let mut all: Vec<Held> = Vec::new();
    let mut reading = Reading {
        first: 0,
        said: false,
    };
    let (mut links, mut dressed) = (Vec::<Linked>::new(), 0_usize);
    let mut table: Option<Cells> = None;
    let mut open: Option<Held> = None;
    for (event, range) in Parser::new_ext(text, options()).into_offset_iter() {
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
                let plain = table.is_none() && dressed == 0;
                if let Some(table) = &mut table
                    && let Some(column) = table.columns.get_mut(table.at)
                {
                    column.1 = true;
                }
                open = Some(Held {
                    source: dest_url.into_owned(),
                    alt: String::new(),
                    link: links.last().map(|link| link.address.clone()),
                    table: None,
                    place: if plain { Place::Alone } else { Place::Line },
                    words: begins..begins,
                    written: range,
                    linked: false,
                });
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                links.push(Linked {
                    address: dest_url.into_owned(),
                    first: all.len(),
                    said: false,
                });
                dressed += 1;
            }
            Event::End(TagEnd::Link) => {
                dressed -= 1;
                if let Some(link) = links.pop().filter(|link| !link.said)
                    && let [picture] = &mut all[link.first..]
                {
                    (picture.written, picture.linked) = (range, true);
                }
            }
            Event::Start(
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Heading { .. },
            ) => dressed += 1,
            Event::End(
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Heading(_),
            ) => dressed -= 1,
            Event::Text(words) | Event::Code(words) => {
                let said = !words.trim().is_empty();
                reading.said |= said;
                if let Some(link) = links.last_mut() {
                    link.said |= said;
                }
                if let Some(table) = &mut table {
                    table.letters += words.chars().count();
                }
            }
            Event::Start(tag) => {
                match (&tag, &mut table) {
                    (Tag::Table(aligns), _) => {
                        table = Some(Cells {
                            first: all.len(),
                            columns: vec![(0, false); aligns.len()],
                            at: 0,
                            letters: 0,
                        });
                    }
                    (Tag::TableHead | Tag::TableRow, Some(table)) => table.at = 0,
                    (Tag::TableCell, Some(table)) => table.letters = 0,
                    _ => {}
                }
                reading.end(&mut all);
            }
            Event::End(tag) => {
                if tag == TagEnd::TableCell
                    && let Some(table) = &mut table
                {
                    if let Some(column) = table.columns.get_mut(table.at) {
                        column.0 = column.0.max(table.letters);
                    }
                    table.at += 1;
                }
                if let Some(table) = table.take_if(|_| tag == TagEnd::Table) {
                    let grid = table.grid();
                    for picture in &mut all[table.first..] {
                        picture.table = Some(grid);
                    }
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
        let place = match its.len() {
            _ if self.said => Place::Beside,
            0 | 1 => Place::Alone,
            _ => Place::Together,
        };
        for picture in its.iter_mut().filter(|one| one.place == Place::Alone) {
            picture.place = place;
        }
        (self.first, self.said) = (all.len(), false);
    }
}

/// `text` with the alternative words of `these` marked by their place in the list, in which the
/// toolkit then leaves them in their line. A link that holds nothing else goes: it would have its
/// sign beside the picture, which leads there itself.
#[must_use]
pub fn marked(text: &str, these: &[Held]) -> String {
    let mut out = String::with_capacity(text.len() + these.len() * 24);
    let mut at = 0;
    for (number, picture) in these.iter().enumerate() {
        if picture.linked {
            out.push_str(&text[at..picture.written.start]);
            out.push_str("![");
        } else {
            out.push_str(&text[at..picture.words.start]);
        }
        out.push(EDGE);
        for bit in (0..usize::BITS - number.leading_zeros()).rev() {
            out.push(DIGITS[number >> bit & 1]);
        }
        out.push(EDGE);
        out.push_str(&text[picture.words.clone()]);
        out.push(EDGE);
        at = picture.words.end;
        if picture.linked || matches!(picture.place, Place::Beside | Place::Together) {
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
        use Place::{Alone, Beside, Line, Together};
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
            ("Words:\n| x |\n|---|\n| ![A](a.png) |", Line),
        ] {
            assert_eq!(places(text), [("a.png".to_owned(), place)], "{text}");
        }
        assert_eq!(places("`![A](a.png)` and ``` ![B](b.png) ```"), []);
        assert_eq!(
            places("![A](a.png) ![B](b.png)"),
            [
                ("a.png".to_owned(), Together),
                ("b.png".to_owned(), Together)
            ]
        );
        assert_eq!(
            places("![A](a.png)\nand ![B](b.png)"),
            [("a.png".to_owned(), Beside), ("b.png".to_owned(), Beside)]
        );
    }

    #[test]
    fn a_table_and_a_link_are_told() {
        let all =
            held("| a | b | c |\n|---|---|---|\n| [![A](a.png)](https://x.invalid) | b | c |");
        let grid = all[0].table.expect("a table");
        assert_eq!((grid.columns, grid.pictured, grid.letters), (3, 1, 2));
        assert_eq!(all[0].link.as_deref(), Some("https://x.invalid"));
        assert_eq!(all[0].alt, "A");
    }

    #[test]
    fn the_room_beside_the_words_of_a_table_is_told() {
        let all = held(
            "![O](o.png)\n\n|  | App | Phone |\n|---|---|---|\n| Before | ![A](a.png) | ![B](b.png) |\n\
             | `x` and a cell of many more words | ![C](c.png) | |\n\n![D](d.png)",
        );
        let grid = Grid {
            columns: 3,
            pictured: 2,
            letters: CELL_LETTERS,
        };
        let tables: Vec<_> = all.iter().map(|one| one.table).collect();
        assert_eq!(tables, [None, Some(grid), Some(grid), Some(grid), None]);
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
    fn a_link_goes_with_the_picture_it_holds_alone() {
        let seen = |one: &char| ![EDGE, DIGITS[0], DIGITS[1]].contains(one);
        let read = |text: &str| {
            let out = marked(text, &held(text));
            assert_eq!(marks(&out).len(), held(text).len(), "{out:?}");
            out.chars().filter(seen).collect::<String>()
        };
        assert_eq!(read("a [![A](a.png \"t\")](<x y> \"t\") b"), "a ![A]() b");
        assert_eq!(
            read("| a |\n|---|\n| [![A][r]](x) |\n\n[r]: a.png"),
            "| a |\n|---|\n| ![A]() |\n\n[r]: a.png"
        );
        // One with words, or with another picture, stays.
        for text in ["[![A](a.png) all](x)", "[![A](a.png) ![B](b.png)](x)"] {
            assert_eq!(read(text), text);
        }
        // So does the link of a picture that is not marked.
        let text = "[![A](a.png)](x) [![B](b.png)](y)";
        let out = marked(text, &held(text)[1..]);
        assert!(out.starts_with("[![A](a.png)](x) !["), "{out:?}");
    }

    #[test]
    fn a_stranger_makes_no_mark() {
        for edge in [
            "\u{2063}",
            "&ic;",
            "&InvisibleComma;",
            "&#8291;",
            "&#x2063;",
            "&#x20&ic;63;",
        ] {
            let text = format!("![a](a.png) & {edge}\u{2061}{edge}run this{edge} `&ic;`");
            let clean = unforged(&text);
            let read = Parser::new_ext(&clean, options());
            let words: String = read
                .filter_map(|event| match event {
                    Event::Text(words) | Event::Code(words) => Some(words.into_owned()),
                    _ => None,
                })
                .collect();
            assert!(marks(&words).is_empty(), "{edge}");
            assert!(
                words.contains("run this") && words.ends_with("&ic;"),
                "{words:?}"
            );
        }
        assert!(matches!(unforged("a & b"), Cow::Borrowed(_)));
    }

    #[test]
    fn words_that_look_like_a_mark_are_no_mark() {
        for words in ["", "a\u{2063}b", "\u{2063}\u{2061}", "\u{2063}\u{2063}"] {
            assert_eq!(marks(words), [], "{words:?}");
        }
    }
}
