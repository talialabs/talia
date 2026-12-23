//! A terminal in the panel: its grid of letters, what the keyboard and the pointer do on it, and
//! the question before one is closed.

use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, KeyEvent, Phase, TextStyle, Tx, WheelEvent, col, el, row, text,
};
use rune_kit::{Button, ButtonVariant, Dialog};
use talia_native_client::terminal::{Color as Ink, Row, Screen, Shape};

use crate::app::terminal::Pressed;
use crate::app::{App, Main};
use crate::keys;
use crate::look::{Look, SMALL};

/// The web app's code font, without the joining of letters.
const FONT: TextStyle = TextStyle::new(13.0, 400.0)
    .mono()
    .lh(LINE)
    .features("'liga' 0, 'calt' 0");
const LINE: f32 = 17.0;
/// Between the panel's edge and the letters.
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 8.0;
/// Letters of the line that is measured to know how wide one is.
const PROBE: usize = 40;

/// The sixteen colours of the web app's terminal (`TERMINAL_PALETTES`), light and dark.
const PALETTE: [[u32; 16]; 2] = [
    [
        0x00_0000, 0xcd_3131, 0x10_7c10, 0x94_9800, 0x04_51a5, 0xbc_05bc, 0x05_98bc, 0x55_5555,
        0x66_6666, 0xcd_3131, 0x14_ce14, 0xb5_ba00, 0x04_51a5, 0xbc_05bc, 0x05_98bc, 0xa5_a5a5,
    ],
    [
        0x00_0000, 0xcd_3131, 0x0d_bc79, 0xe5_e510, 0x24_72c8, 0xbc_3fbc, 0x11_a8cd, 0xe5_e5e5,
        0x66_6666, 0xf1_4c4c, 0x23_d18b, 0xf5_f543, 0x3b_8eea, 0xd6_70d6, 0x29_b8db, 0xe5_e5e5,
    ],
];

/// The key of the grid of a terminal, which takes the keyboard.
#[must_use]
pub fn key(terminal: &str) -> String {
    format!("screen:{terminal}")
}

fn ink(look: &Look, color: Ink) -> Color {
    match color {
        Ink::Fg => look.text,
        Ink::Bg => look.panel,
        Ink::Rgb(r, g, b) => Color::srgb_u8(r, g, b),
        Ink::Indexed(index) => match index {
            0..=15 => Color::srgb(PALETTE[usize::from(look.kit.dark)][usize::from(index)]),
            16..=231 => {
                let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
                let cube = index - 16;
                Color::srgb_u8(level(cube / 36), level(cube / 6 % 6), level(cube % 6))
            }
            gray => {
                let level = 8 + 10 * (gray - 232);
                Color::srgb_u8(level, level, level)
            }
        },
    }
}

/// The cell under a point of the grid, and whether it is its right half.
fn cell(screen: &Screen, wide: f32, x: f32, y: f32) -> (u16, u16, bool) {
    let across = ((x - PAD_X) / wide).max(0.0);
    let down = ((y - PAD_Y) / LINE).max(0.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a cell"
    )]
    let (col, row) = (across as u16, down as u16);
    (
        col.min(screen.size.cols.saturating_sub(1)),
        row.min(screen.size.rows.saturating_sub(1)),
        across.fract() > 0.5,
    )
}

/// The letters of one row and what is behind them.
fn line(look: &Look, row: &Row, at: u16, wide: f32) -> Vec<El> {
    let top = PAD_Y + f32::from(at) * LINE;
    let left = |col: u16| PAD_X + f32::from(col) * wide;
    let mut parts = Vec::with_capacity(row.runs.len() + 1);
    for run in &row.runs {
        if run.bg != Ink::Bg {
            parts.push(
                el().absolute(left(run.col), top)
                    .size(f32::from(run.width) * wide, LINE)
                    .fill(ink(look, run.bg)),
            );
        }
    }
    if let Some((from, to)) = row.selected {
        let over = if look.kit.dark {
            Color::srgb(0xcb_cbcb).alpha(0.25)
        } else {
            Color::srgb(0x3e_3e3e).alpha(0.2)
        };
        parts.push(
            el().key(format!("selected:{at}"))
                .absolute(left(from), top)
                .size(f32::from(to - from) * wide, LINE)
                .fill(over),
        );
    }
    for run in &row.runs {
        let mut color = ink(look, run.fg);
        if run.style.dim {
            color = color.alpha(0.6);
        }
        let mut font = FONT;
        if run.style.bold {
            font.weight = 700.0;
        }
        if run.style.italic {
            font = font.italic();
        }
        parts.push(
            text(run.text.as_str())
                .absolute(left(run.col), top)
                .font(font)
                .color(color),
        );
        for (on, down) in [
            (run.style.underline, LINE - 2.0),
            (run.style.strikeout, LINE / 2.0),
        ] {
            if on {
                parts.push(
                    el().absolute(left(run.col), top + down)
                        .size(f32::from(run.width) * wide, 1.0)
                        .fill(color),
                );
            }
        }
    }
    parts
}

fn cursor(look: &Look, screen: &Screen, wide: f32) -> Option<El> {
    let cursor = screen.cursor?;
    let color = if look.kit.dark {
        Color::srgb(0xcb_cbcb)
    } else {
        Color::srgb(0x37_3737)
    };
    let left = PAD_X + f32::from(cursor.col) * wide;
    let top = PAD_Y + f32::from(cursor.row) * LINE;
    let shape = match cursor.shape {
        Shape::Block => el()
            .absolute(left, top)
            .size(wide, LINE)
            .fill(color.alpha(0.5)),
        Shape::Underline => el()
            .absolute(left, top + LINE - 2.0)
            .size(wide, 2.0)
            .fill(color),
        Shape::Beam => el().absolute(left, top).size(2.0, LINE).fill(color),
    };
    Some(shape.key("cursor"))
}

/// What the tab of a terminal holds.
pub fn body(app: &App, main: &Main, dark: bool, terminal: &str) -> El {
    let look = app.look(dark);
    let term = main.terminal(terminal);
    let wide = main.terminal.cell_width().unwrap_or(7.8);
    let screen = term.map(|term| Rc::clone(&term.screen));
    let problem = term.and_then(|term| term.problem.clone()).or_else(|| {
        (term.is_none() && main.terminal_place().is_none())
            .then(|| "This thread has no folder to open a terminal in.".to_owned())
    });
    let problem = match (problem, main.terminal_unrun(terminal)) {
        (Some(problem), Some(unrun)) => Some(format!("{problem}\n{unrun}")),
        (problem, unrun) => problem.or(unrun),
    };
    // One line, as wide as its letters.
    let probe = {
        let of = terminal.to_owned();
        row()
            .key(format!("probe:{terminal}"))
            .absolute(0.0, 0.0)
            .opacity(0.0)
            .child(text("M".repeat(PROBE)).font(FONT).on_layout(
                move |app: &mut App, rect: [f32; 4]| {
                    if let Some(main) = app.main_mut() {
                        #[expect(clippy::cast_precision_loss, reason = "forty")]
                        let one = rect[2] / PROBE as f32;
                        main.terminal_cell(&of, one);
                    }
                },
            ))
    };
    let (laid, keys, wheel, pointer) = (
        terminal.to_owned(),
        terminal.to_owned(),
        terminal.to_owned(),
        terminal.to_owned(),
    );
    let mut grid = el()
        .key(key(terminal))
        .role("textbox")
        .label("Terminal")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .cursor(Cursor::Text)
        .on_layout(move |app: &mut App, rect: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                main.terminal_dark(&laid, dark);
                let columns = (rect[2] - 2.0 * PAD_X, rect[3] - 2.0 * PAD_Y);
                main.terminal_area(&laid, columns.0, columns.1, LINE);
            }
        })
        .on_drag({
            let screen = screen.clone();
            move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
                let (Some(main), Some(screen)) = (app.main_mut(), &screen) else {
                    return;
                };
                let at = cell(screen, wide, drag.x, drag.y);
                match drag.phase {
                    Phase::Down => {
                        tx.focus(key(&pointer), false);
                        main.terminal_press(&pointer, at, drag.clicks, drag.press_mods.shift);
                    }
                    Phase::Move => {
                        let past = if drag.y < 0.0 {
                            1
                        } else {
                            -i32::from(drag.y > drag.h)
                        };
                        main.terminal_drag(&pointer, at, past);
                    }
                    Phase::Up => main.terminal_release(&pointer, at),
                }
            }
        })
        .focusable(true)
        .on_wheel({
            let screen = screen.clone();
            move |app: &mut App, event: WheelEvent, _: &mut Tx| {
                let (Some(main), Some(screen)) = (app.main_mut(), &screen) else {
                    return false;
                };
                let (col, row, _) = cell(screen, wide, event.x, event.y);
                main.terminal_wheel(&wheel, event.dy / LINE, col, row);
                true
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            match main.terminal_key(&keys, event) {
                Pressed::No => false,
                Pressed::Done => true,
                Pressed::Copy(words) => {
                    tx.copy(words);
                    true
                }
                Pressed::Paste => {
                    let of = keys.clone();
                    // Terminals are numbered in each thread: the same number is another shell
                    // of another thread or server.
                    let from = app.place();
                    tx.read_clipboard(move |app: &mut App, content, _| {
                        if app.place() == from
                            && let Some(main) = app.main_mut()
                        {
                            main.terminal_paste(&of, content.text());
                        }
                    });
                    true
                }
            }
        });
    if let Some(screen) = &screen {
        let rows = (0u16..)
            .zip(&screen.rows)
            .flat_map(|(at, row)| line(look, row, at, wide));
        grid = grid.children(rows).children(cursor(look, screen, wide));
    }
    let problem = problem.map(|problem| {
        row()
            .px(PAD_X)
            .py(6.0)
            .child(text(problem).font(SMALL).color(look.failed).wrap())
    });
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(probe)
        .child(grid)
        .children(problem)
}

/// The web app's `terminal.toggle`, ⌘J and ⌘⌥T, while no terminal has the keyboard: there
/// Control belongs to the shell.
pub fn toggle_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let toggles = match keys::letter(event) {
        Some('j') => !mods.alt,
        Some('t') => mods.alt,
        _ => false,
    };
    if !(mods.cmd || mods.ctrl) || mods.shift || !toggles {
        return false;
    }
    toggle(app, tx)
}

/// Shows a terminal and gives it the keyboard, or hides it. False where there is no panel to see.
pub(crate) fn toggle(app: &mut App, tx: &mut Tx) -> bool {
    // The settings page is in front of the panel.
    let shown = app.main_mut().filter(|main| main.settings_page().is_none());
    let Some(main) = shown else {
        return false;
    };
    if let Some(terminal) = main.toggle_terminal() {
        tx.focus(key(&terminal), false);
    }
    true
}

fn button(
    look: &Look,
    key: &str,
    words: &'static str,
    variant: ButtonVariant,
    press: fn(&mut Main),
) -> El {
    Button::new(words)
        .variant(variant)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
}

/// The question before a terminal is closed, as the web app asks it (`confirmTerminalClose`).
pub fn layers(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let mut layers = Vec::new();
    let Some(name) = main.closing_title() else {
        return layers;
    };
    let look = app.look(dark);
    let title = format!("Close \"{name}\"?");
    let footer = row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .child(button(
            look,
            "close-cancel",
            "Cancel",
            ButtonVariant::Ghost,
            |main| main.terminal.closing = None,
        ))
        .child(button(
            look,
            "close-confirm",
            "Confirm",
            ButtonVariant::Danger,
            Main::confirm_close_terminal,
        ));
    Dialog::new("terminal-close", title)
        .description("This ends its shell and anything running in it, and clears its history.")
        .open(true)
        .fit()
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.terminal.closing = None;
            }
        })
        .footer(footer)
        .build(&look.kit, &mut layers);
    layers
}
