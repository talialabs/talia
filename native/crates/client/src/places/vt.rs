//! A terminal's screen, from what a program wrote into it, and what keys, the mouse and a paste
//! write back. The reading of escape sequences is Alacritty's.

use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as Ansi, NamedColor, Processor, Rgb};

/// Lines kept above the screen, as the web app's terminal keeps them.
const HISTORY: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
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
            Event::PtyWrite(_)
                | Event::ColorRequest(..)
                | Event::TextAreaSizeRequest(_)
                | Event::Title(_)
                | Event::ResetTitle
                | Event::ClipboardStore(..)
        ) {
            let mut events = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            events.push(event);
        }
    }
}

/// What feeding gave besides the screen.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Said {
    /// Goes back to the program.
    pub reply: String,
    /// A program asked for this to be copied.
    pub copy: Option<String>,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Its character with what combines with it.
    pub text: String,
    /// 2 for a wide one.
    pub width: u8,
    pub fg: Color,
    pub bg: Color,
    pub look: Look,
}

/// One row of what is in sight.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// By column, without the columns a wide one also covers.
    pub cells: Vec<(u16, Cell)>,
    /// The columns from and before which the row is selected.
    pub selected: Option<(u16, u16)>,
    /// The line goes on in the next row.
    pub wraps: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screen {
    pub size: Size,
    pub rows: Vec<Row>,
    /// Column and row, unless the program hides it or it is scrolled out of sight.
    pub cursor: Option<(u16, u16)>,
    /// How many lines above the end the screen stands, and how many there are to go.
    pub above: usize,
    pub history: usize,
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
    title: Option<String>,
}

/// `default` is what the place a colour stands in has when the program says nothing.
fn color(color: Ansi, default: Color) -> Color {
    match color {
        Ansi::Spec(Rgb { r, g, b }) => Color::Rgb(r, g, b),
        Ansi::Indexed(index) => Color::Indexed(index),
        Ansi::Named(named) => match named {
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => {
                Color::Fg
            }
            NamedColor::Background => Color::Bg,
            NamedColor::Cursor => default,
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
            title: None,
        }
    }

    /// Starts over with what the server kept of the terminal.
    pub fn restart(&mut self, history: &str) {
        *self = Self::new(self.size);
        // What the screen answered when this was first written was answered then.
        let _ = self.feed(history);
    }

    pub fn feed(&mut self, output: &str) -> Said {
        self.parser.advance(&mut self.term, output.as_bytes());
        let events = {
            let mut events = self.replies.0.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *events)
        };
        let mut said = Said::default();
        for event in events {
            match event {
                Event::PtyWrite(text) => said.reply.push_str(&text),
                Event::TextAreaSizeRequest(write) => said.reply.push_str(&write(WindowSize {
                    num_lines: self.size.rows,
                    num_cols: self.size.cols,
                    cell_width: 8,
                    cell_height: 16,
                })),
                // Programs ask for the background to choose light or dark words.
                Event::ColorRequest(index, write) => {
                    let dark = index != NamedColor::Foreground as usize;
                    let level = if dark { 0x15 } else { 0xd4 };
                    said.reply.push_str(&write(Rgb {
                        r: level,
                        g: level,
                        b: level,
                    }));
                }
                Event::Title(title) => self.title = Some(title),
                Event::ResetTitle => self.title = None,
                Event::ClipboardStore(_, text) => said.copy = Some(text),
                _ => {}
            }
        }
        said
    }

    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    #[must_use]
    pub fn size(&self) -> Size {
        self.size
    }

    /// True when it is another size than before.
    pub fn resize(&mut self, size: Size) -> bool {
        let changed = size != self.size && size.cols > 1 && size.rows > 0;
        if changed {
            self.size = size;
            self.term.resize(size);
        }
        changed
    }

    fn mode(&self) -> TermMode {
        *self.term.mode()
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
        let line = Line(i32::from(row.min(self.size.rows.saturating_sub(1))) - offset);
        let column = Column(usize::from(col.min(self.size.cols.saturating_sub(1))));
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

    #[must_use]
    pub fn screen(&self) -> Screen {
        let content = self.term.renderable_content();
        let offset = i32::try_from(content.display_offset).unwrap_or_default();
        let mut rows = vec![Row::default(); usize::from(self.size.rows)];
        for indexed in content.display_iter {
            let line = indexed.point.line.0 + offset;
            let (Ok(line), Ok(col)) = (
                usize::try_from(line),
                u16::try_from(indexed.point.column.0),
            ) else {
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
            if cell.flags.contains(Flags::WRAPLINE) {
                row.wraps = true;
            }
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let mut fg = color(cell.fg, Color::Fg);
            let mut bg = color(cell.bg, Color::Bg);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            let mut text = String::new();
            text.push(if cell.flags.contains(Flags::HIDDEN) || cell.c == '\t' {
                ' '
            } else {
                cell.c
            });
            text.extend(cell.zerowidth().into_iter().flatten());
            let look = Look {
                bold: cell.flags.contains(Flags::BOLD),
                dim: cell.flags.contains(Flags::DIM),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                strikeout: cell.flags.contains(Flags::STRIKEOUT),
            };
            // A blank that shows nothing is left out.
            if text == " " && bg == Color::Bg && !look.underline && !look.strikeout {
                continue;
            }
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            row.cells.push((
                col,
                Cell {
                    text,
                    width,
                    fg,
                    bg,
                    look,
                },
            ));
        }
        let cursor = content.cursor.point;
        let shown = content.mode.contains(TermMode::SHOW_CURSOR);
        let cursor = u16::try_from(cursor.line.0 + offset)
            .ok()
            .filter(|row| shown && *row < self.size.rows)
            .zip(u16::try_from(cursor.column.0).ok())
            .map(|(row, col)| (col, row));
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
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            // Without escapes the text cannot end the bracket itself.
            let text = text.replace('\x1b', "");
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.replace("\r\n", "\r").replace('\n', "\r")
        }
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
        // The old form has no room past 223, and no button on release.
        let byte = |value: u16| char::from(u8::try_from(value + 32).unwrap_or(u8::MAX).min(127));
        let button = if release { 3 } else { button };
        format!(
            "\x1b[M{}{}{}",
            byte(u16::from(button)),
            byte(col.min(95)),
            byte(row.min(95))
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
            return self
                .key(key, Mods::default())
                .map(|key| key.repeat(times));
        }
        self.scroll(lines);
        None
    }
}

#[cfg(test)]
mod tests;
