//! The link under a cell of the screen. A line that wraps is read as one, as the web app joins its
//! rows (`collectWrappedTerminalLinkLine` and `terminalLinkAt`).

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;

use super::Vt;
use crate::terminal::links::{self, Link};

/// One reading of what is under the pointer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    pub url: bool,
    pub text: String,
    /// What of the screen it covers, by row: the columns from and before.
    pub spans: Vec<(u16, u16, u16)>,
}

/// A letter of a joined line: the byte it starts at, its cell and how many columns it takes.
struct Place {
    byte: usize,
    line: i32,
    col: u16,
    width: u16,
}

impl Vt {
    fn wraps(&self, line: i32) -> bool {
        let last = Column(usize::from(self.size.cols) - 1);
        self.term.grid()[Line(line)][last]
            .flags
            .contains(Flags::WRAPLINE)
    }

    /// The line that goes through a line of the grid, over its wraps.
    fn joined(&self, through: i32) -> (String, Vec<Place>) {
        let grid = self.term.grid();
        let oldest = -i32::try_from(grid.history_size()).unwrap_or_default();
        let newest = i32::from(self.size.rows) - 1;
        let mut first = through;
        while first > oldest && self.wraps(first - 1) {
            first -= 1;
        }
        let mut last = through;
        while last < newest && self.wraps(last) {
            last += 1;
        }
        let (mut text, mut places) = (String::new(), Vec::new());
        for line in first..=last {
            for column in 0..usize::from(self.size.cols) {
                let cell = &grid[Line(line)][Column(column)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let hidden = cell.flags.contains(Flags::HIDDEN) || cell.c == '\t';
                let letter = if hidden { ' ' } else { cell.c };
                let marks = cell.zerowidth().into_iter().flatten().copied();
                for letter in std::iter::once(letter).chain(marks) {
                    places.push(Place {
                        byte: text.len(),
                        line,
                        col: u16::try_from(column).unwrap_or_default(),
                        width: if cell.flags.contains(Flags::WIDE_CHAR) {
                            2
                        } else {
                            1
                        },
                    });
                    text.push(letter);
                }
            }
        }
        let end = text.trim_end_matches(' ').len();
        text.truncate(end);
        places.retain(|place| place.byte < end);
        (text, places)
    }

    /// What is a link at a cell of what is in sight: the longest reading first, then those that
    /// stand in for it when it is no file. `folder` is the terminal's.
    #[must_use]
    pub fn link_at(&self, col: u16, row: u16, folder: Option<&str>) -> Vec<Reading> {
        let offset = i32::try_from(self.term.grid().display_offset()).unwrap_or_default();
        let point = self.point(col, row);
        let (text, places) = self.joined(point.line.0);
        let under = places.iter().find(|place| {
            let col = u16::try_from(point.column.0).unwrap_or_default();
            place.line == point.line.0 && col >= place.col && col < place.col + place.width
        });
        let Some(at) = under.map(|place| place.byte) else {
            return Vec::new();
        };
        let contains = |start: usize, end: usize| at >= start && at < end;
        let spans = |start: usize, end: usize| {
            let mut spans: Vec<(u16, u16, u16)> = Vec::new();
            for place in places.iter().filter(|p| p.byte >= start && p.byte < end) {
                let Ok(row) = u16::try_from(place.line + offset) else {
                    continue;
                };
                if row >= self.size.rows {
                    continue;
                }
                let to = place.col + place.width;
                match spans.last_mut() {
                    Some(last) if last.0 == row => last.2 = to,
                    _ => spans.push((row, place.col, to)),
                }
            }
            spans
        };
        let found = links::extract(&text, folder, false);
        let mut next = found
            .into_iter()
            .find(|link| contains(link.start, link.end));
        let mut readings = Vec::new();
        while let Some(link) = next {
            readings.push(Reading {
                url: link.url,
                spans: spans(link.start, link.end),
                text: link.text,
            });
            next = match link.fallback {
                Some((text, end)) => Some(Link {
                    url: false,
                    text,
                    start: link.start,
                    end,
                    fallback: None,
                    inner: link.inner,
                }),
                None => (link.inner.into_iter()).find(|one| contains(one.start, one.end)),
            }
            .filter(|shorter| contains(shorter.start, shorter.end));
        }
        readings
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Size, Vt};

    #[test]
    fn a_link_that_wraps_is_one_on_both_rows() {
        let mut vt = Vt::new(Size::new(20, 4));
        let _ = vt.feed("see 世 https://example.com/a/long/way ok\r\nsrc/lamp.rs:3");
        let found = vt.link_at(2, 1, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "https://example.com/a/long/way");
        assert_eq!(found[0].spans, [(0, 7, 20), (1, 0, 17)]);
        assert_eq!(vt.link_at(8, 0, None), found);
        assert_eq!(vt.link_at(1, 0, None), []);
        let path = vt.link_at(3, 2, None);
        assert_eq!(
            (path[0].url, path[0].text.as_str()),
            (false, "src/lamp.rs:3")
        );
        assert_eq!(path[0].spans, [(2, 0, 13)]);
    }
}
