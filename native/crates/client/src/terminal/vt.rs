//! A terminal's screen, from what a program wrote into it, and what keys, the mouse and a paste
//! write back. The reading of escape sequences is Alacritty's (`alacritty_terminal`, Apache-2.0).

use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as Ansi, CursorShape, NamedColor, Processor, Rgb};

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

impl Vt {
    #[must_use]
    pub fn new(size: Size) -> Self {
        let replies = Replies::default();
        let config = Config {
            scrolling_history: HISTORY,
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
            self.size = size;
            self.term.resize(size);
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

    #[must_use]
    pub fn selected(&self) -> Option<String> {
        let text = self.term.selection_to_string()?;
        (!text.is_empty()).then_some(text)
    }

    /// The numbers of the first and last row of the selection that hold text, from 1 at the
    /// oldest line that is kept ([`crate::context::line_range`]).
    #[must_use]
    pub fn selected_lines(&self) -> Option<(u64, u64)> {
        let range = self.term.selection.as_ref()?.to_range(&self.term)?;
        let (start, end) = (range.start, range.end);
        let columns = usize::from(self.size.cols);
        let rows: Vec<String> = (start.line.0..=end.line.0)
            .map(|line| {
                let line = Line(line);
                let from = if line == start.line {
                    start.column
                } else {
                    Column(0)
                };
                let to = if line == end.line {
                    end.column
                } else {
                    Column(columns - 1)
                };
                let text = self
                    .term
                    .bounds_to_string(Point::new(line, from), Point::new(line, to));
                text.trim_end_matches('\n').trim_end().to_owned()
            })
            .collect();
        let above = i64::try_from(self.term.grid().history_size()).unwrap_or_default();
        let first = u64::try_from(above + i64::from(start.line.0)).unwrap_or_default();
        let rows = rows.iter().map(String::as_str);
        Some(crate::context::line_range(first, rows))
    }

    /// Selects all that is kept.
    pub fn select_all(&mut self) {
        let above = i32::try_from(self.term.grid().history_size()).unwrap_or_default();
        let top = Point::new(Line(-above), Column(0));
        let end = Point::new(
            Line(i32::from(self.size.rows) - 1),
            Column(usize::from(self.size.cols) - 1),
        );
        let mut selection = Selection::new(SelectionType::Simple, top, Side::Left);
        selection.update(end, Side::Right);
        self.term.selection = Some(selection);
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
            let combining = cell.zerowidth();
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
            .map(|((row, col), shape)| Cursor { col, row, shape });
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
        if self.bracketed() {
            // Without escapes the text cannot end the bracket itself.
            let text = text.replace('\x1b', "");
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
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

#[cfg(test)]
mod tests {
    use super::*;

    fn vt(output: &str) -> Vt {
        let mut vt = Vt::new(Size::new(20, 4));
        let _ = vt.feed(output);
        vt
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
    fn a_selection_knows_which_rows_of_all_that_is_kept_it_covers() {
        let mut vt = vt("1\r\n2\r\n3\r\n4\r\n5\r\n\r\n7");
        assert_eq!(vt.selected_lines(), None);
        // Four rows are in sight, the third to the sixth line are above them.
        vt.select(0, 1, false, Select::Letters);
        vt.select_to(19, 3, true);
        assert_eq!(vt.selected().as_deref(), Some("5\n\n7"));
        assert_eq!(vt.selected_lines(), Some((5, 7)));
        // Blank rows at either end count for nothing.
        vt.select(0, 2, false, Select::Letters);
        vt.select_to(19, 3, true);
        assert_eq!(vt.selected_lines(), Some((7, 7)));
        vt.select_all();
        assert_eq!(vt.selected().as_deref(), Some("1\n2\n3\n4\n5\n\n7"));
        assert_eq!(vt.selected_lines(), Some((1, 7)));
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
        assert_eq!(vt.paste("a\x1b[201~b"), "\x1b[200~a[201~b\x1b[201~");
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
}
