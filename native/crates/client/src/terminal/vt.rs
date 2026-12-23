//! A terminal's screen, from what a program wrote into it, and what keys, the mouse and a paste
//! write back. The reading of escape sequences is Alacritty's (`alacritty_terminal`, Apache-2.0).

use crate::outside::link::visible;
use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color as Ansi, CursorShape, CursorStyle, NamedColor, Processor, Rgb,
};

mod links;

pub use links::Reading;

use super::context;
use super::search::occurrences;

/// Lines kept above the screen, as the web app's terminal keeps them.
const HISTORY: usize = 5_000;

/// The grid of a terminal, in letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Size {
    /// What the screen can be: at least two columns and a row, at most what the server takes.
    #[must_use]
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.clamp(2, 1_000),
            rows: rows.clamp(1, 500),
        }
    }
}

/// Before the view has measured itself.
impl Default for Size {
    fn default() -> Self {
        Self::new(80, 24)
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

/// What the screen wants to say back to the program.
#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<Event>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if matches!(
            event,
            Event::PtyWrite(_) | Event::ColorRequest(..) | Event::TextAreaSizeRequest(_)
        ) {
            let mut events = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            events.push(event);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// The terminal's own text colour.
    Fg,
    /// The terminal's own background.
    Bg,
    /// One of the 256.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

/// Cells of one look that stand side by side.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// The column it starts at.
    pub col: u16,
    /// How many columns it covers.
    pub width: u16,
    pub text: String,
    pub fg: Color,
    pub bg: Color,
    pub style: Style,
}

/// One row of what is in sight.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// By column. A letter that is not plain ASCII has a run of its own, so that a font which
    /// draws it wider or narrower moves nothing else.
    pub runs: Vec<Run>,
    /// The columns from and before which the row is selected.
    pub selected: Option<(u16, u16)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Block,
    Underline,
    Beam,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: Shape,
    /// The program has not asked for a steady one.
    pub blinks: bool,
}

/// A match of a search: its row, counted from the oldest line kept, and which of the row's it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    pub row: usize,
    pub index: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub size: Size,
    pub rows: Vec<Row>,
    /// None while the program hides it or it is scrolled out of sight.
    pub cursor: Option<Cursor>,
    /// How many lines above the end the screen stands.
    pub above: usize,
    /// How many lines there are to go back to.
    pub history: usize,
}

impl Screen {
    /// The words in sight, a line for each row, without the blanks at their ends.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for (index, row) in self.rows.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            let mut column = 0;
            let start = text.len();
            for run in &row.runs {
                text.extend(std::iter::repeat_n(' ', usize::from(run.col - column)));
                text.push_str(&run.text);
                column = run.col + run.width;
            }
            let end = start + text[start..].trim_end().len();
            text.truncate(end);
        }
        text.trim_end().to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key<'a> {
    Text(&'a str),
    Enter,
    Backspace,
    Tab,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    Function(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Press,
    Drag,
    Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Select {
    Letters,
    Words,
    Lines,
}

pub struct Vt {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
    size: Size,
    /// Programs ask for the colours to choose light or dark words.
    pub dark: bool,
}

fn color(color: Ansi) -> Color {
    match color {
        Ansi::Spec(Rgb { r, g, b }) => Color::Rgb(r, g, b),
        Ansi::Indexed(index) => Color::Indexed(index),
        Ansi::Named(named) => match named {
            NamedColor::Foreground
            | NamedColor::BrightForeground
            | NamedColor::DimForeground
            | NamedColor::Cursor => Color::Fg,
            NamedColor::Background => Color::Bg,
            NamedColor::DimBlack => Color::Indexed(0),
            NamedColor::DimRed => Color::Indexed(1),
            NamedColor::DimGreen => Color::Indexed(2),
            NamedColor::DimYellow => Color::Indexed(3),
            NamedColor::DimBlue => Color::Indexed(4),
            NamedColor::DimMagenta => Color::Indexed(5),
            NamedColor::DimCyan => Color::Indexed(6),
            NamedColor::DimWhite => Color::Indexed(7),
            // The first sixteen have their own numbers.
            named => Color::Indexed(u8::try_from(named as usize).unwrap_or_default()),
        },
    }
}

/// A cell of a selection by what is written: the whole lines between it and the cursor's, and the
/// letters before it in its own.
struct Place {
    lines: isize,
    letters: usize,
    /// It is the last cell of its line, whatever the width.
    to_end: bool,
}

impl Vt {
    #[must_use]
    pub fn new(size: Size) -> Self {
        let replies = Replies::default();
        let config = Config {
            scrolling_history: HISTORY,
            // Upstream's cursor blinks unless the program asks for a steady one.
            default_cursor_style: CursorStyle {
                shape: CursorShape::Block,
                blinking: true,
            },
            ..Config::default()
        };
        Self {
            term: Term::new(config, &size, replies.clone()),
            parser: Processor::new(),
            replies,
            size,
            dark: true,
        }
    }

    /// Starts over with what the server kept of the terminal.
    pub fn restart(&mut self, history: &str) {
        let dark = self.dark;
        *self = Self::new(self.size);
        self.dark = dark;
        // What the screen answered when this was first written was answered then.
        let _ = self.feed(history);
    }

    /// Takes what the program wrote, and returns what goes back to it.
    pub fn feed(&mut self, output: &str) -> String {
        self.parser.advance(&mut self.term, output.as_bytes());
        let events = {
            let mut events = self
                .replies
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *events)
        };
        let mut reply = String::new();
        for event in events {
            match event {
                Event::PtyWrite(text) => reply.push_str(&text),
                Event::TextAreaSizeRequest(write) => reply.push_str(&write(WindowSize {
                    num_lines: self.size.rows,
                    num_cols: self.size.cols,
                    cell_width: 8,
                    cell_height: 16,
                })),
                Event::ColorRequest(index, write) => {
                    let foreground = index == NamedColor::Foreground as usize;
                    let level = match (foreground, self.dark) {
                        (true, true) => 0xd4,
                        (true, false) => 0x25,
                        (false, true) => 0x15,
                        (false, false) => 0xf5,
                    };
                    reply.push_str(&write(Rgb {
                        r: level,
                        g: level,
                        b: level,
                    }));
                }
                _ => {}
            }
        }
        reply
    }

    #[must_use]
    pub fn size(&self) -> Size {
        self.size
    }

    /// True when it is another size than before.
    pub fn resize(&mut self, size: Size) -> bool {
        let changed = size != self.size;
        if changed {
            // With the columns the same, the grid keeps the selection where it is.
            let held = (size.cols != self.size.cols)
                .then(|| self.hold_selection())
                .flatten();
            self.size = size;
            self.term.resize(size);
            if let Some(held) = held {
                self.put_back_selection(held);
            }
        }
        changed
    }

    fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// A full-screen program has the screen.
    #[must_use]
    pub fn full_screen(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Scrolls back with a positive number of lines, forward with a negative one.
    pub fn scroll(&mut self, lines: i32) {
        self.term.scroll_display(Scroll::Delta(lines));
    }

    pub fn scroll_to_end(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    fn point(&self, col: u16, row: u16) -> Point {
        let offset = i32::try_from(self.term.grid().display_offset()).unwrap_or_default();
        let line = Line(i32::from(row.min(self.size.rows - 1)) - offset);
        let column = Column(usize::from(col.min(self.size.cols - 1)));
        Point::new(line, column)
    }

    /// Starts a selection at a cell of what is in sight. `right` when in the cell's right half.
    pub fn select(&mut self, col: u16, row: u16, right: bool, unit: Select) {
        let kind = match unit {
            Select::Letters => SelectionType::Simple,
            Select::Words => SelectionType::Semantic,
            Select::Lines => SelectionType::Lines,
        };
        let side = if right { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(kind, self.point(col, row), side));
    }

    pub fn select_to(&mut self, col: u16, row: u16, right: bool) {
        let point = self.point(col, row);
        let side = if right { Side::Right } else { Side::Left };
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    /// Where the selection is in the words, which a change of size wraps anew. The program's own
    /// screen is not wrapped anew.
    fn hold_selection(&self) -> Option<(Place, Place)> {
        let range = self.term.selection.as_ref()?.to_range(&self.term)?;
        (!self.full_screen()).then(|| (self.place(range.start), self.place(range.end)))
    }

    fn put_back_selection(&mut self, (start, end): (Place, Place)) {
        let (Some(start), Some(end)) = (self.point_of(&start), self.point_of(&end)) else {
            self.term.selection = None;
            return;
        };
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        self.term.selection = Some(selection);
    }

    /// The line goes on in the next one.
    fn goes_on(&self, line: Line) -> bool {
        let last = Column(usize::from(self.size.cols) - 1);
        self.term.grid()[line][last].flags.contains(Flags::WRAPLINE)
    }

    /// The first line of the grid that holds a part of what `line` holds.
    fn first_of(&self, mut line: Line) -> Line {
        let top = self.line_of(0);
        while line > top && self.goes_on(line - 1) {
            line -= 1;
        }
        line
    }

    fn filler(&self, point: Point) -> bool {
        let flags = self.term.grid()[point.line][point.column].flags;
        flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    }

    fn place(&self, point: Point) -> Place {
        let cursor = self.term.grid().cursor.point.line;
        let (from, to) = (point.line.min(cursor), point.line.max(cursor));
        let ends = (from.0..to.0)
            .filter(|line| !self.goes_on(Line(*line)))
            .count();
        let ends = isize::try_from(ends).unwrap_or_default();
        let cols = usize::from(self.size.cols);
        let letters = (self.first_of(point.line).0..=point.line.0)
            .flat_map(|line| (0..cols).map(move |col| Point::new(Line(line), Column(col))))
            .take_while(|one| *one < point)
            .filter(|one| !self.filler(*one))
            .count();
        Place {
            lines: if point.line < cursor { -ends } else { ends },
            letters,
            to_end: !self.goes_on(point.line) && point.column.0 + 1 == cols,
        }
    }

    fn point_of(&self, place: &Place) -> Option<Point> {
        let top = self.line_of(0);
        let bottom = self.line_of(self.lines() - 1);
        let mut line = self.first_of(self.term.grid().cursor.point.line);
        for _ in 0..place.lines.unsigned_abs() {
            if place.lines < 0 {
                if line <= top {
                    return None;
                }
                line = self.first_of(line - 1);
            } else {
                while line < bottom && self.goes_on(line) {
                    line += 1;
                }
                // Blank rows below the cursor, which a shorter screen no longer has.
                if line >= bottom {
                    return Some(Point::new(bottom, Column(usize::from(self.size.cols) - 1)));
                }
                line += 1;
            }
        }
        let cols = usize::from(self.size.cols);
        let mut left = place.letters;
        loop {
            for col in 0..cols {
                let point = Point::new(line, Column(col));
                if self.filler(point) {
                    continue;
                }
                if left == 0 && !place.to_end {
                    return Some(point);
                }
                left = left.saturating_sub(1);
            }
            if !self.goes_on(line) || line >= bottom {
                return Some(Point::new(line, Column(cols - 1)));
            }
            line += 1;
        }
    }

    #[must_use]
    pub fn selected(&self) -> Option<String> {
        let text = self.term.selection_to_string()?;
        (!text.is_empty()).then_some(text)
    }

    /// How many lines there are, kept and on the screen.
    fn lines(&self) -> usize {
        self.term.grid().history_size() + usize::from(self.size.rows)
    }

    /// The line of the grid that is `row` lines after the oldest.
    fn line_of(&self, row: usize) -> Line {
        let history = i32::try_from(self.term.grid().history_size()).unwrap_or_default();
        Line(i32::try_from(row).unwrap_or_default() - history)
    }

    /// The letters of a line from one column to before another, and the column of each.
    fn letters(&self, line: Line, from: usize, to: usize) -> (String, Vec<u16>) {
        let mut text = String::new();
        let mut columns = Vec::new();
        for column in from..to.min(usize::from(self.size.cols)) {
            let cell = &self.term.grid()[line][Column(column)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let hidden = cell.flags.contains(Flags::HIDDEN) || cell.c == '\t';
            let letter = if hidden { ' ' } else { cell.c };
            // What is put on a concealed letter is concealed with it.
            let marks = cell.zerowidth().filter(|_| !hidden);
            for letter in std::iter::once(letter).chain(marks.into_iter().flatten().copied()) {
                text.push(letter);
                columns.push(u16::try_from(column).unwrap_or_default());
            }
        }
        (text, columns)
    }

    /// Where `query` stands, in all the lines kept, oldest first. A match does not go over a wrap.
    #[must_use]
    pub fn find(&self, query: &str) -> Vec<Match> {
        let mut found = Vec::new();
        for row in 0..self.lines() {
            let (text, _) = self.letters(self.line_of(row), 0, usize::from(self.size.cols));
            let count = occurrences(&text, query).len();
            found.extend((0..count).map(|index| Match { row, index }));
        }
        found
    }

    /// Brings a match into sight and selects it.
    pub fn reveal(&mut self, found: Match, query: &str) {
        if found.row >= self.lines() {
            return;
        }
        let history = self.term.grid().history_size();
        let offset = self.term.grid().display_offset();
        let top = history - offset;
        let rows = usize::from(self.size.rows);
        if found.row < top || found.row >= top + rows {
            // In the middle.
            let wanted = history.saturating_sub(found.row.saturating_sub(rows / 2));
            let wanted = i32::try_from(wanted).unwrap_or_default();
            let offset = i32::try_from(offset).unwrap_or_default();
            self.scroll(wanted - offset);
        }
        let line = self.line_of(found.row);
        let (text, columns) = self.letters(line, 0, usize::from(self.size.cols));
        let matches = occurrences(&text, query);
        let Some(&(from, to)) = matches.get(found.index).or(matches.last()) else {
            return;
        };
        let (Some(&start), Some(&end)) = (columns.get(from), columns.get(to - 1)) else {
            return;
        };
        let mut selection = Selection::new(
            SelectionType::Simple,
            Point::new(line, Column(usize::from(start))),
            Side::Left,
        );
        selection.update(Point::new(line, Column(usize::from(end))), Side::Right);
        self.term.selection = Some(selection);
    }

    /// Selects every line kept.
    pub fn select_all(&mut self) {
        let first = Point::new(self.line_of(0), Column(0));
        let last = Point::new(
            self.line_of(self.lines() - 1),
            Column(usize::from(self.size.cols) - 1),
        );
        let mut selection = Selection::new(SelectionType::Simple, first, Side::Left);
        selection.update(last, Side::Right);
        self.term.selection = Some(selection);
    }

    /// The selection as "Add to chat" takes it.
    #[must_use]
    pub fn selection(&self) -> Option<context::Selection> {
        let mut text = self.selected()?;
        let range = self.term.selection.as_ref()?.to_range(&self.term)?;
        let history = i32::try_from(self.term.grid().history_size()).unwrap_or_default();
        let row = usize::try_from(range.start.line.0 + history).unwrap_or_default();
        let width = usize::from(self.size.cols);
        // Words the program conceals (SGR 8) are drawn blank and do not go along: the message
        // gets what was in sight. A copy keeps them.
        let mut concealed = false;
        let mut seen = String::new();
        let rows: Vec<String> = (range.start.line.0..=range.end.line.0)
            .map(|line| {
                let first = range.is_block || line == range.start.line.0;
                let last = range.is_block || line == range.end.line.0;
                let from = if first { range.start.column.0 } else { 0 };
                let to = if last { range.end.column.0 + 1 } else { width };
                concealed |= (from..to.min(width)).any(|column| {
                    let cell = &self.term.grid()[Line(line)][Column(column)];
                    cell.flags.contains(Flags::HIDDEN)
                });
                let (letters, _) = self.letters(Line(line), from, to);
                // A row that the program wrapped goes on in the next without a break.
                let wraps = !range.is_block && self.goes_on(Line(line));
                seen.push_str(if wraps { &letters } else { letters.trim_end() });
                if !wraps && line != range.end.line.0 {
                    seen.push('\n');
                }
                letters.trim_end().to_owned()
            })
            .collect();
        if concealed {
            text = seen;
        }
        // Nor do letters that show as nothing: nobody saw them either.
        Some(context::Selection {
            text: visible(&text),
            row,
            rows: visible(&rows.join("\n")),
        })
    }

    #[must_use]
    pub fn screen(&self) -> Screen {
        let content = self.term.renderable_content();
        let offset = i32::try_from(content.display_offset).unwrap_or_default();
        let mut rows = vec![Row::default(); usize::from(self.size.rows)];
        for indexed in content.display_iter {
            let line = indexed.point.line.0 + offset;
            let (Ok(line), Ok(col)) =
                (usize::try_from(line), u16::try_from(indexed.point.column.0))
            else {
                continue;
            };
            let Some(row) = rows.get_mut(line) else {
                continue;
            };
            let cell = indexed.cell;
            if content
                .selection
                .is_some_and(|selection| selection.contains(indexed.point))
            {
                let (from, to) = row.selected.get_or_insert((col, col + 1));
                *from = (*from).min(col);
                *to = (*to).max(col + 1);
            }
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let mut fg = color(cell.fg);
            let mut bg = color(cell.bg);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
                // The text's colour as a background is the text's colour.
                if fg == bg {
                    fg = Color::Bg;
                    bg = Color::Fg;
                }
            }
            let style = Style {
                bold: cell.flags.contains(Flags::BOLD),
                dim: cell.flags.contains(Flags::DIM),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: cell.flags.contains(Flags::STRIKEOUT),
            };
            let letter = if cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' {
                ' '
            } else {
                cell.c
            };
            let concealed = cell.flags.contains(Flags::HIDDEN);
            let combining = cell.zerowidth().filter(|_| !concealed);
            // A blank that shows nothing is left out.
            if letter == ' ' && bg == Color::Bg && !style.underline && !style.strikeout {
                continue;
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let plain = letter.is_ascii() && combining.is_none() && width == 1;
            if plain
                && let Some(run) = row.runs.last_mut()
                && run.col + run.width == col
                && (run.fg, run.bg, run.style) == (fg, bg, style)
                && run.text.is_ascii()
                && run.text.len() == usize::from(run.width)
            {
                run.text.push(letter);
                run.width += 1;
                continue;
            }
            let mut text = String::from(letter);
            text.extend(combining.into_iter().flatten());
            row.runs.push(Run {
                col,
                width,
                text,
                fg,
                bg,
                style,
            });
        }
        let cursor = content.cursor;
        let shape = match cursor.shape {
            CursorShape::Block | CursorShape::HollowBlock => Some(Shape::Block),
            CursorShape::Underline => Some(Shape::Underline),
            CursorShape::Beam => Some(Shape::Beam),
            CursorShape::Hidden => None,
        };
        let cursor = u16::try_from(cursor.point.line.0 + offset)
            .ok()
            .filter(|row| *row < self.size.rows)
            .zip(u16::try_from(cursor.point.column.0).ok())
            .zip(shape)
            .map(|((row, col), shape)| Cursor {
                col,
                row,
                shape,
                blinks: self.term.cursor_style().blinking,
            });
        Screen {
            size: self.size,
            rows,
            cursor,
            above: content.display_offset,
            history: self.term.grid().history_size(),
        }
    }

    /// The bytes of a key, as xterm sends them.
    #[must_use]
    pub fn key(&self, key: Key<'_>, mods: Mods) -> Option<String> {
        let parameter = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
        let alt = if mods.alt { "\x1b" } else { "" };
        let letter = |letter: char| {
            if parameter > 1 {
                format!("\x1b[1;{parameter}{letter}")
            } else if self.mode().contains(TermMode::APP_CURSOR) {
                format!("\x1bO{letter}")
            } else {
                format!("\x1b[{letter}")
            }
        };
        let number = |number: u8| {
            if parameter > 1 {
                format!("\x1b[{number};{parameter}~")
            } else {
                format!("\x1b[{number}~")
            }
        };
        Some(match key {
            Key::Text(text) if mods.ctrl => {
                let mut chars = text.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                let code = match c {
                    'a'..='z' | 'A'..='Z' => c.to_ascii_lowercase() as u8 - b'a' + 1,
                    ' ' | '@' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '-' | '/' | '7' => 0x1f,
                    '?' | '8' => 0x7f,
                    _ => return None,
                };
                format!("{alt}{}", char::from(code))
            }
            Key::Text(text) => format!("{alt}{text}"),
            Key::Enter => format!("{alt}\r"),
            Key::Backspace if mods.ctrl => format!("{alt}\x08"),
            Key::Backspace => format!("{alt}\x7f"),
            Key::Tab if mods.shift => "\x1b[Z".to_owned(),
            Key::Tab => format!("{alt}\t"),
            Key::Escape => format!("{alt}\x1b"),
            Key::Up => letter('A'),
            Key::Down => letter('B'),
            Key::Right => letter('C'),
            Key::Left => letter('D'),
            Key::Home => letter('H'),
            Key::End => letter('F'),
            Key::Insert => number(2),
            Key::Delete => number(3),
            Key::PageUp => number(5),
            Key::PageDown => number(6),
            Key::Function(n @ 1..=4) => {
                let letter = char::from(b'P' + n - 1);
                if parameter > 1 {
                    format!("\x1b[1;{parameter}{letter}")
                } else {
                    format!("\x1bO{letter}")
                }
            }
            Key::Function(n) => {
                let codes = [15, 17, 18, 19, 20, 21, 23, 24];
                number(*codes.get(usize::from(n.checked_sub(5)?))?)
            }
        })
    }

    /// Pasted text as it goes to the program.
    #[must_use]
    pub fn paste(&self, text: &str) -> String {
        // An escape could end the bracket, and the terminal device acts on the others itself (an
        // interrupt drops the paste and runs what is left of it): each becomes a space, as in
        // the web app.
        let text = text.replace("\r\n", "\n").replace(acted_on, " ");
        if self.bracketed() {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.replace('\n', "\r")
        }
    }

    /// The program wants to know that text was pasted.
    #[must_use]
    pub fn bracketed(&self) -> bool {
        self.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Whether the program takes clicks itself.
    #[must_use]
    pub fn takes_mouse(&self) -> bool {
        self.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn report(&self, button: u8, col: u16, row: u16, release: bool) -> String {
        let (col, row) = (col + 1, row + 1);
        if self.mode().contains(TermMode::SGR_MOUSE) {
            let end = if release { 'm' } else { 'M' };
            return format!("\x1b[<{button};{col};{row}{end}");
        }
        // The old form has no room past 223, and no button on release. Past 95 it would need bytes
        // that are not text, which cannot be sent.
        let byte = |value: u16| char::from(u8::try_from(value.min(95) + 32).unwrap_or(127));
        let button = if release { 3 } else { button };
        format!(
            "\x1b[M{}{}{}",
            byte(u16::from(button)),
            byte(col),
            byte(row)
        )
    }

    /// What a click at a cell writes, if the program takes it. `button` is 0 for the first.
    #[must_use]
    pub fn mouse(&self, what: Pointer, button: u8, col: u16, row: u16) -> Option<String> {
        let mode = self.mode();
        let wanted = match what {
            Pointer::Press | Pointer::Release => mode.intersects(TermMode::MOUSE_MODE),
            Pointer::Drag => mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
        };
        let button = if what == Pointer::Drag {
            button + 32
        } else {
            button
        };
        let col = col.min(self.size.cols - 1);
        let row = row.min(self.size.rows - 1);
        wanted.then(|| self.report(button, col, row, what == Pointer::Release))
    }

    /// The wheel over a cell, `lines` up when positive. What it writes to the program; nothing
    /// when it scrolls the history instead.
    pub fn wheel(&mut self, lines: i32, col: u16, row: u16) -> Option<String> {
        if lines == 0 {
            return None;
        }
        let times = lines.unsigned_abs().min(10) as usize;
        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            let button = if lines > 0 { 64 } else { 65 };
            return Some(self.report(button, col, row, false).repeat(times));
        }
        // A full-screen program has no history: the wheel moves in it.
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 { Key::Up } else { Key::Down };
            return self.key(key, Mods::default()).map(|key| key.repeat(times));
        }
        self.scroll(lines);
        None
    }
}

/// The characters of a paste that end its bracket or that a terminal device acts on itself.
fn acted_on(letter: char) -> bool {
    matches!(
        letter,
        '\0' | '\x03'..='\x05'
            | '\x08'
            | '\x0f'
            | '\x11'..='\x13'
            | '\x15'..='\x17'
            | '\x1a'..='\x1c'
            | '\x7f'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vt(output: &str) -> Vt {
        let mut vt = Vt::new(Size::new(20, 4));
        let _ = vt.feed(output);
        vt
    }

    #[test]
    fn letters_that_show_as_nothing_are_not_taken_from_a_selection() {
        let mut vt = vt("ru\u{200B}n\u{E0052}\u{E0055}\u{E004E} it\r\n");
        vt.select_all();
        let taken = vt.selection().expect("a selection");
        assert_eq!(taken.text.trim_end(), "run it");
        assert_eq!(taken.rows.trim_end(), "run it");
    }

    #[test]
    fn colours_split_a_line_into_runs() {
        let screen = vt("ab \x1b[31;1mred\x1b[0m ok\r\n\x1b[38;2;1;2;3mx\x1b[48;5;200my").screen();
        assert_eq!(screen.text(), "ab red ok\nxy");
        let first = &screen.rows[0].runs;
        assert_eq!((first[0].col, first[0].text.as_str()), (0, "ab"));
        assert_eq!(first[1].col, 3);
        assert_eq!(first[1].fg, Color::Indexed(1));
        assert!(first[1].style.bold);
        assert_eq!(screen.rows[1].runs[0].fg, Color::Rgb(1, 2, 3));
        assert_eq!(screen.rows[1].runs[1].bg, Color::Indexed(200));
        let cursor = screen.cursor.expect("a cursor");
        assert_eq!((cursor.col, cursor.row, cursor.shape), (2, 1, Shape::Block));
    }

    #[test]
    fn a_wide_letter_has_a_run_of_its_own() {
        let screen = vt("a世b").screen();
        let runs: Vec<_> = { screen.rows[0].runs.iter() }
            .map(|run| (run.col, run.width, run.text.as_str()))
            .collect();
        assert_eq!(runs, [(0, 1, "a"), (1, 2, "世"), (3, 1, "b")]);
    }

    #[test]
    fn keys_are_what_xterm_sends() {
        let mut vt = vt("");
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        assert_eq!(vt.key(Key::Text("c"), ctrl).as_deref(), Some("\x03"));
        assert_eq!(vt.key(Key::Text("d"), ctrl).as_deref(), Some("\x04"));
        assert_eq!(vt.key(Key::Text("w"), ctrl).as_deref(), Some("\x17"));
        assert_eq!(vt.key(Key::Enter, Mods::default()).as_deref(), Some("\r"));
        assert_eq!(vt.key(Key::Up, Mods::default()).as_deref(), Some("\x1b[A"));
        assert_eq!(vt.key(Key::Up, ctrl).as_deref(), Some("\x1b[1;5A"));
        let _ = vt.feed("\x1b[?1h");
        assert_eq!(vt.key(Key::Up, Mods::default()).as_deref(), Some("\x1bOA"));
    }

    #[test]
    fn a_question_of_the_program_is_answered_once() {
        let mut vt = vt("");
        assert_eq!(vt.feed("\x1b[6n"), "\x1b[1;1R");
        vt.restart("$ \x1b[6n");
        assert_eq!(vt.feed("x"), "");
        assert_eq!(vt.screen().text(), "$ x");
    }

    #[test]
    fn what_left_the_screen_can_be_scrolled_back_to_and_selected() {
        let mut vt = vt("one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
        assert_eq!(vt.screen().text(), "three\nfour\nfive\nsix");
        assert_eq!(vt.screen().history, 2);
        vt.scroll(10);
        assert_eq!(vt.screen().text(), "one\ntwo\nthree\nfour");
        assert_eq!(vt.screen().above, 2);
        assert!(vt.screen().cursor.is_none());
        vt.select(0, 0, false, Select::Letters);
        vt.select_to(2, 1, true);
        assert_eq!(vt.selected().as_deref(), Some("one\ntwo"));
        assert_eq!(vt.screen().rows[0].selected, Some((0, 20)));
        assert_eq!(vt.screen().rows[1].selected, Some((0, 3)));
        vt.select(1, 2, false, Select::Words);
        assert_eq!(vt.selected().as_deref(), Some("three"));
        vt.scroll_to_end();
        assert_eq!(vt.screen().above, 0);
    }

    #[test]
    fn a_search_reaches_what_scrolled_away_and_selects_it() {
        let mut vt = vt("Lamp one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nthe 世 lamp lamp");
        let found = vt.find("LAMP");
        let at: Vec<_> = found.iter().map(|one| (one.row, one.index)).collect();
        assert_eq!(at, [(0, 0), (5, 0), (5, 1)]);
        vt.reveal(found[0], "LAMP");
        assert_eq!(vt.selected().as_deref(), Some("Lamp"));
        assert_eq!(vt.screen().above, 2);
        vt.reveal(found[2], "LAMP");
        assert_eq!(vt.screen().above, 0);
        assert_eq!(vt.screen().rows[3].selected, Some((12, 16)));
        let taken = vt.selection().expect("a selection");
        assert_eq!((taken.row, taken.rows.as_str()), (5, "lamp"));
    }

    #[test]
    fn a_selection_has_one_line_for_each_row() {
        let mut vt = vt("");
        let _ = vt.feed("a line that is longer than the screen\r\n\r\nend");
        vt.select_all();
        let taken = vt.selection().expect("a selection");
        assert_eq!(taken.row, 0);
        assert_eq!(taken.rows, "a line that is longe\nr than the screen\n\nend");
        assert!(
            taken
                .text
                .starts_with("a line that is longer than the screen\n\nend")
        );
    }

    #[test]
    fn a_full_screen_program_takes_the_screen_and_gives_it_back() {
        let mut vt = vt("$ vim\r\n");
        let _ = vt.feed("\x1b[?1049h\x1b[2J\x1b[H~ file");
        assert!(vt.full_screen());
        assert_eq!(vt.screen().text(), "~ file");
        // Without the mouse the wheel moves the cursor.
        assert_eq!(vt.wheel(2, 0, 0).as_deref(), Some("\x1b[A\x1b[A"));
        let _ = vt.feed("\x1b[?1000h\x1b[?1006h");
        assert!(vt.takes_mouse());
        assert_eq!(
            vt.mouse(Pointer::Press, 0, 3, 1).as_deref(),
            Some("\x1b[<0;4;2M")
        );
        assert_eq!(vt.wheel(-1, 3, 1).as_deref(), Some("\x1b[<65;4;2M"));
        let _ = vt.feed("\x1b[?1000l\x1b[?1049l");
        assert!(!vt.full_screen());
        assert_eq!(vt.screen().text(), "$ vim");
    }

    #[test]
    fn a_paste_is_marked_when_the_program_asks() {
        let mut vt = vt("");
        assert_eq!(vt.paste("a\r\nb\nc"), "a\rb\rc");
        let _ = vt.feed("\x1b[?2004h");
        assert_eq!(vt.paste("a\x1b[201~b"), "\x1b[200~a [201~b\x1b[201~");
    }

    /// The bytes are those upstream's `encodePaste` makes a space of, run under Node.
    #[test]
    fn a_paste_carries_nothing_the_terminal_device_acts_on() {
        let acted_on = [
            0x00, 0x03, 0x04, 0x05, 0x08, 0x0f, 0x11, 0x12, 0x13, 0x15, 0x16, 0x17, 0x1a, 0x1b,
            0x1c, 0x7f,
        ];
        let mut vt = vt("");
        for _ in 0..2 {
            for byte in 0..=0x7f_u8 {
                let went = vt.paste(&format!("a{}b", char::from(byte)));
                assert_eq!(
                    went.contains("a b"),
                    byte == b' ' || acted_on.contains(&byte),
                    "{byte}"
                );
            }
            let _ = vt.feed("\x1b[?2004h");
        }
        assert_eq!(
            vt.paste("echo hi\x1ctouch ran\r\n"),
            "\x1b[200~echo hi touch ran\n\x1b[201~"
        );
    }

    #[test]
    fn a_mark_on_a_concealed_letter_is_concealed_with_it() {
        let mut vt = vt("a\x1b[8mb\u{301}\x1b[0mc");
        assert_eq!(vt.screen().text(), "a c");
        vt.select_all();
        let taken = vt.selection().map(|taken| taken.text);
        assert!(taken.is_some_and(|text| text.starts_with("a c")));
    }

    #[test]
    fn another_size_keeps_the_words() {
        let mut vt = vt("a long line of words");
        assert!(vt.resize(Size::new(10, 4)));
        assert!(!vt.resize(Size::new(10, 4)));
        // The line that no longer fits moves up, as in Alacritty.
        assert_eq!(vt.screen().text(), "e of words");
        vt.scroll(1);
        assert_eq!(vt.screen().text(), "a long lin\ne of words");
    }

    #[test]
    fn a_selection_stays_on_its_letters_when_the_width_changes() {
        let mut vt = vt("one two three four five\r\nsix seven\r\n$ ");
        // "three" and on to "four", over the wrap at 20 columns.
        let row = vt
            .find("seven")
            .first()
            .map_or(0, |found| u16::try_from(found.row).unwrap_or_default());
        vt.select(4, row, false, Select::Letters);
        vt.select_to(8, row, true);
        assert_eq!(vt.selected().as_deref(), Some("seven"));
        for cols in [8, 40, 5, 20] {
            vt.resize(Size::new(cols, 4));
            assert_eq!(vt.selected().as_deref(), Some("seven"), "at {cols}");
        }
        vt.select_all();
        let all = vt.selected();
        vt.resize(Size::new(9, 4));
        assert_eq!(vt.selected(), all);
        // All of it reaches the blank rows below the cursor, which a shorter screen drops.
        vt.resize(Size::new(40, 30));
        vt.select_all();
        vt.resize(Size::new(50, 6));
        let kept = vt.selected().unwrap_or_default();
        assert!(kept.starts_with("one two"), "{kept:?}");
        assert!(kept.contains("six seven"), "{kept:?}");
    }

    #[test]
    fn the_cursor_blinks_until_the_program_asks_for_a_steady_one() {
        let mut vt = Vt::new(Size { cols: 10, rows: 3 });
        let mut after = |bytes: &str| {
            let _ = vt.feed(bytes);
            vt.screen().cursor.expect("a cursor").blinks
        };
        assert!(after(""));
        assert!(!after("\x1b[2 q"));
        assert!(after("\x1b[5 q"));
        assert!(!after("\x1b[6 q"));
        // DECSCUSR 0 is the terminal's own again.
        assert!(after("\x1b[0 q"));
        assert!(!after("\x1b[?12l"));
        assert!(after("\x1b[?12h"));
    }
}
