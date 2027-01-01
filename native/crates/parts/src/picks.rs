//! One of many that are seen and not read: icons, emoji, colours ([`Picks`]). Each has a name all the
//! same, which is its tooltip and what is read aloud.
//!
//! All of them are one group of radios, also over several headings: Tab comes in once, at the chosen
//! one. Left and Right go from one to the next, Up and Down to the one above or below, Home and End to
//! the first and the last. At the edges they stop. Going there chooses nothing, as in `choices`: Space
//! and Enter do.
//!
//! The sizes are the web app's (`ProjectIconPickerDialog.tsx`), where each is a button and a Tab of its
//! own.

use std::rc::Rc;

use rune::tok::TextStyle;
use rune::{Align, Color, Cursor, El, Key, KeyEvent, Mods, Tx, col, el, row, text};
use rune_kit::{Acts, headless};

use crate::Paint;
use crate::choices::EDGE;
use crate::values::{ITEM, PICK_ACROSS, PICK_COLOR, PICK_DOT, PICK_GAP, RING, TEXT_META};

/// How high a cell is, and how wide at the least. The web app's are an eighth of their room.
const CELL: f32 = 40.0;
/// Between a heading and what is under it, and between that and the next heading.
const APART: f32 = 8.0;
/// Over and under a sign with its name, and between the two.
const INNER: f32 = 6.0;
/// The ring around the chosen colour.
const AROUND: f32 = 1.5;

/// What is seen of one.
enum Face {
    Drawn(El),
    Color(Color),
}

/// One of them.
pub struct Pick {
    key: String,
    name: String,
    face: Face,
    on: bool,
    acts: Acts,
}

impl Pick {
    fn of(key: String, name: String, face: Face, on: bool) -> Self {
        Self {
            key,
            name,
            face,
            on,
            acts: Acts::default(),
        }
    }

    /// `face` is what is seen, `name` what it is called.
    #[must_use]
    pub fn new(key: impl Into<String>, name: impl Into<String>, face: El, on: bool) -> Self {
        Self::of(key.into(), name.into(), Face::Drawn(face), on)
    }

    /// A colour: its dot.
    #[must_use]
    pub fn color(key: impl Into<String>, name: impl Into<String>, color: Color, on: bool) -> Self {
        Self::of(key.into(), name.into(), Face::Color(color), on)
    }

    #[must_use]
    pub fn on_press<S: 'static>(mut self, press: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(press);
        self
    }

    #[must_use]
    pub fn on_press_tx<S: 'static>(mut self, press: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(press);
        self
    }
}

/// How they are drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Cells,
    /// With their names under them.
    Named,
    Colors,
}

/// As many as the room has place for in a row, under headings or without.
pub struct Picks {
    key: String,
    name: String,
    look: Look,
    /// How many stand in a row at the most.
    across: usize,
    parts: Vec<(Option<String>, Vec<Pick>)>,
}

/// How many of `one` with `gap` between two have place in `room`: one at the least.
fn across(room: f32, one: f32, gap: f32) -> usize {
    let mut count = 1;
    let mut taken = one + gap + one;
    while taken <= room && count < 64 {
        count += 1;
        taken += gap + one;
    }
    count
}

/// Where Up or Down leads from `at`: the same place in the next row, or its last one where that row is
/// shorter. None at the edge.
fn beside(rows: &[Vec<String>], at: &str, down: bool) -> Option<String> {
    let place = |row: &Vec<String>| row.iter().position(|key| key == at);
    let (line, column) = { rows.iter().enumerate() }
        .find_map(|(line, row)| place(row).map(|column| (line, column)))?;
    let next = if down { line + 1 } else { line.checked_sub(1)? };
    let row = rows.get(next)?;
    row.get(column).or(row.last()).cloned()
}

impl Picks {
    fn of(key: impl Into<String>, name: impl Into<String>, look: Look, across: usize) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            look,
            across: across.max(1),
            parts: Vec::new(),
        }
    }

    /// `name`: what is chosen, for what reads the screen aloud. `room`: how wide the place for them is.
    #[must_use]
    pub fn new(key: impl Into<String>, name: impl Into<String>, room: f32) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a few"
        )]
        let most = PICK_ACROSS as usize;
        let fit = across(room, CELL, PICK_GAP);
        Self::of(key, name, Look::Cells, fit.min(most))
    }

    /// With their names under them, for a few that the eye does not know by themselves.
    #[must_use]
    pub fn named(key: impl Into<String>, name: impl Into<String>, across: usize) -> Self {
        Self::of(key, name, Look::Named, across)
    }

    /// Colours ([`Pick::color`]). Where one row has no place for all, the rows are equally long.
    #[must_use]
    pub fn colors(key: impl Into<String>, name: impl Into<String>, room: f32) -> Self {
        Self::of(key, name, Look::Colors, across(room, PICK_COLOR, 0.0))
    }

    /// Those without a heading.
    #[must_use]
    pub fn picks(mut self, all: impl IntoIterator<Item = Pick>) -> Self {
        self.parts.push((None, all.into_iter().collect()));
        self
    }

    /// Those under a heading.
    #[must_use]
    pub fn part(mut self, heading: impl Into<String>, all: impl IntoIterator<Item = Pick>) -> Self {
        let all = all.into_iter().collect();
        self.parts.push((Some(heading.into()), all));
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let (look, across) = (self.look, self.across);
        let kit = paint.kit;
        let small = TextStyle {
            size: kit.text_size(TEXT_META),
            line_height: 0.0,
            ..kit.ty.ui
        };
        let count = self.parts.iter().map(|(_, all)| all.len()).sum::<usize>();
        let (mut rows, mut keys, mut at) = (Vec::new(), Vec::new(), 0);
        for (heading, all) in self.parts {
            let first = rows.is_empty();
            // By its heading and not by its place: the keyboard stays where it is when a part above
            // goes.
            let part = format!("{}:{}", self.key, heading.as_deref().unwrap_or_default());
            if let Some(words) = heading {
                let words = text(words).font(small).color(paint.muted);
                let words = words.key(part.as_str());
                rows.push(words.pt(if first { 0.0 } else { APART }).pb(APART));
            }
            let across = if look == Look::Colors {
                // Never one alone under a full row.
                all.len().div_ceil(all.len().div_ceil(across).max(1)).max(1)
            } else {
                across
            };
            let mut all = all.into_iter().peekable();
            let mut line_of_part = 0;
            while all.peek().is_some() {
                line_of_part += 1;
                let line: Vec<Pick> = all.by_ref().take(across).collect();
                keys.push(line.iter().map(|one| one.key.clone()).collect::<Vec<_>>());
                let missing = if look == Look::Colors {
                    0
                } else {
                    across - line.len()
                };
                let cells = line.into_iter().map(|one| {
                    at += 1;
                    draw(one, paint, look, small).position_in_set(at, count)
                });
                let cells: Vec<El> = cells.collect();
                // As wide as the others, also in a row that is not full.
                let blanks = (0..missing).map(|_| el().w(0.0).grow(1.0));
                rows.push(
                    row()
                        .key(format!("{part}:{line_of_part}"))
                        .gap(if look == Look::Colors { 0.0 } else { PICK_GAP })
                        .children(cells)
                        .children(blanks),
                );
            }
        }
        let keys = Rc::new(keys);
        let group = self.key.clone();
        col()
            .key(self.key)
            .role("radiogroup")
            .label(self.name)
            .focus_group()
            .focus_group_wrap(false)
            .no_focus_follows()
            .gap(if look == Look::Colors { 0.0 } else { PICK_GAP })
            .on_key_any(move |event: &KeyEvent, tx: &mut Tx| {
                let down = match event.key {
                    Key::Down => true,
                    Key::Up => false,
                    _ => return false,
                };
                if event.mods != Mods::default() {
                    return false;
                }
                let next = tx.focused().and_then(|at| beside(&keys, at, down));
                if let Some(next) = next {
                    // Another thing in the window may have the key of one of them.
                    tx.focus_in(group.as_str(), next, true);
                }
                true
            })
            .children(rows)
    }
}

fn draw(one: Pick, paint: Paint, look: Look, small: TextStyle) -> El {
    let [over, on] = paint.grounds();
    let cell = match look {
        Look::Colors => col()
            .size(PICK_COLOR, PICK_COLOR)
            .radius(PICK_COLOR / 2.0)
            .help(one.name.as_str()),
        Look::Cells => col()
            .w(0.0)
            .grow(1.0)
            .h(CELL)
            .radius(ITEM)
            .help(one.name.as_str()),
        Look::Named => col()
            .w(0.0)
            .grow(1.0)
            .min_h(CELL)
            .padding(INNER)
            .gap(INNER)
            .radius(ITEM)
            .border(EDGE, paint.line),
    };
    let cell = match (one.on, look) {
        (true, Look::Colors) => cell.border(AROUND, paint.words),
        (true, _) => cell.fill(on).border(EDGE, paint.words),
        (false, _) => cell.hover_fill(over),
    };
    let name = (look == Look::Named).then(|| {
        text(one.name.as_str())
            .font(small)
            .color(paint.muted)
            .align(Align::Center)
            .wrap()
    });
    let cell = cell
        .key(one.key.as_str())
        .center()
        .cursor(Cursor::Pointer)
        .focus_ring(RING, -RING, paint.ring())
        .child(match one.face {
            Face::Drawn(face) => face,
            Face::Color(color) => el()
                .size(PICK_DOT, PICK_DOT)
                .radius(PICK_DOT / 2.0)
                .fill(color)
                .border(EDGE, paint.line),
        })
        .children(name);
    headless::RadioItem::new(one.key, one.name)
        .checked(one.on)
        .with_acts(one.acts)
        .visual(cell)
        .build()
}

#[cfg(test)]
mod tests {
    use super::{across, beside};

    #[test]
    fn as_many_stand_in_a_row_as_have_place() {
        assert_eq!(across(40.0, 40.0, 6.0), 1);
        assert_eq!(across(85.0, 40.0, 6.0), 1);
        assert_eq!(across(86.0, 40.0, 6.0), 2);
        assert_eq!(across(10.0, 40.0, 6.0), 1);
    }

    #[test]
    fn up_and_down_keep_the_place_in_the_row() {
        let rows = [vec!["a", "b", "c"], vec!["d"], vec!["e", "f", "g"]];
        let rows = rows.map(|row| row.into_iter().map(str::to_owned).collect::<Vec<_>>());
        let goes = |at: &str, down| beside(&rows, at, down);
        assert_eq!(goes("c", true).as_deref(), Some("d"));
        assert_eq!(goes("d", true).as_deref(), Some("e"));
        assert_eq!(goes("g", false).as_deref(), Some("d"));
        assert_eq!(goes("b", false), None);
        assert_eq!(goes("f", true), None);
        assert_eq!(goes("elsewhere", true), None);
    }
}
