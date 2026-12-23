//! A terminal in the panel: its grid of letters, what the keyboard and the pointer do on it, and
//! the question before one is closed.

use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, Key, KeyEvent, Phase, PointerEvent, PointerPress, TextEdit, TextStyle,
    Tx, WheelEvent, col, el, icon, row, text,
};
use rune_kit::{Button, ButtonVariant, Dialog, Menu, MenuItem, TextInput};
use talia_native_client::terminal::{Color as Ink, Row, Screen, Shape};

use crate::app::terminal::Pressed;
use crate::app::terminal::select::Find;
use crate::app::{App, Main, Screen as Page};
use crate::look::{Look, SMALL};
use crate::{composer, icons, links_view};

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

/// What the keys of the grids begin with.
pub(crate) const KEYS: &str = "screen:";

/// The key of the grid of a terminal of the open thread, which takes the keyboard. Terminals are
/// numbered in each thread, and the keyboard must not go over to another thread's of the same
/// number.
#[must_use]
pub fn key(main: &Main, terminal: &str) -> String {
    format!("{KEYS}{terminal}@{}", main.thread_id().unwrap_or_default())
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

/// The key of the field that searches a terminal.
fn find_key(thread: &str, terminal: &str) -> String {
    format!("terminal-find:{terminal}@{thread}")
}

fn open_find(main: &mut Main, tx: &mut Tx, terminal: &str) {
    main.open_terminal_find(terminal);
    let thread = main.thread_id().unwrap_or_default();
    tx.focus_when_shown(find_key(thread, terminal), false);
}

fn close_find(app: &mut App, tx: &mut Tx, terminal: &str) {
    if let Some(main) = app.main_mut() {
        main.close_terminal_find(terminal);
        tx.focus(key(main, terminal), false);
    }
}

/// A small button of the search bar.
fn find_button(
    look: &Look,
    name: String,
    label: &'static str,
    glyph: &'static rune::Icon,
    on: bool,
) -> El {
    el().key(name)
        .size(22.0, 22.0)
        .radius(5.0)
        .center()
        .role("button")
        .label(label)
        .aria_disabled(!on)
        .focusable(on)
        .hover_fill(look.hover)
        .child(icon(glyph, 14.0).color(if on { look.muted } else { look.faint }))
}

/// Where the field's words are.
fn query_field(
    thread: String,
    terminal: String,
) -> impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit {
    move |app| match &mut app.screen {
        Page::Main(main) => match main.terminal_query_of(&thread, &terminal) {
            Some(query) => query,
            None => &mut app.nowhere,
        },
        Page::Pairing(_) => &mut app.nowhere,
    }
}

/// `FindBar.tsx`: over the grid, above and to the right.
fn find_bar(look: &Look, find: &Find, thread: &str, terminal: &str) -> El {
    let query = query_field(thread.to_owned(), terminal.to_owned());
    let (edited, pressed) = (terminal.to_owned(), terminal.to_owned());
    let field = TextInput::new(&find.query)
        .label("Find in terminal")
        .placeholder("Find in terminal")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .on_edit(query)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.terminal_find_changed(&edited);
            }
        })
        .build(&look.kit)
        .key(find_key(thread, terminal))
        .grow(1.0)
        .min_w(0.0);
    let count = text(find.count()).font(SMALL).color(if find.nothing() {
        look.failed
    } else {
        look.muted
    });
    let step = |name: &str, label, glyph, forward: bool| {
        let of = terminal.to_owned();
        find_button(
            look,
            format!("{name}:{terminal}"),
            label,
            glyph,
            find.steps(),
        )
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.terminal_find_step(&of, forward);
            }
        })
    };
    let closed = terminal.to_owned();
    let close = find_button(
        look,
        format!("find-close:{terminal}"),
        "Close find",
        &icons::CLOSE,
        true,
    )
    .on_press(move |app: &mut App, tx: &mut Tx| close_find(app, tx, &closed));
    let bar = row()
        .role("search")
        .label("Find in terminal")
        .w(320.0)
        .h(36.0)
        .px(4.0)
        .gap(2.0)
        .items_center()
        .radius(8.0)
        .fill(look.card)
        .box_shadow(look.raised_shadow)
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            match event.key {
                Key::Escape => close_find(app, tx, &pressed),
                Key::Enter => main.terminal_find_step(&pressed, !event.mods.shift),
                _ => return false,
            }
            true
        })
        .child(field)
        .child(row().min_w(40.0).justify_center().child(count))
        .child(step(
            "find-previous",
            "Previous match",
            &icons::CHEVRON_UP,
            false,
        ))
        .child(step("find-next", "Next match", &icons::CHEVRON_DOWN, true))
        .child(close);
    // Above the letters, to the right.
    row()
        .key(format!("find:{terminal}"))
        .absolute(0.0, 8.0)
        .w_full()
        .px(8.0)
        .justify_end()
        .child(bar)
}

/// The menu of a right click, as the web app lists it.
fn menu(look: &Look, main: &Main, layers: &mut Vec<El>) {
    let Some(offers) = main.terminal_menu() else {
        return;
    };
    let terminal = offers.terminal.clone();
    let grid = key(main, &terminal);
    let item = |words: &'static str, on: bool, run: fn(&mut Main, &mut Tx, &str)| {
        let (of, grid) = (terminal.clone(), grid.clone());
        MenuItem::new(words)
            .key(format!("terminal-menu-{words}"))
            .aria_disabled(!on)
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    tx.focus(grid.clone(), false);
                    run(main, tx, &of);
                    // Only after: "Add to chat" asks the menu what was selected.
                    main.close_terminal_menu();
                }
            })
    };
    let mut menu = Menu::new("terminal-menu")
        .label("Terminal")
        .at(offers.at.x, offers.at.y)
        .open(true)
        .focus_return(grid.clone())
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_terminal_menu();
            }
        });
    if offers.chat {
        menu = menu.item(item(
            "Add to chat",
            offers.selected,
            |main, tx, terminal| {
                if main.terminal_add_to_chat(terminal) {
                    composer::focus(main, tx);
                }
            },
        ));
    }
    let copy = item("Copy", offers.selected, |main, tx, terminal| {
        if let Some(words) = main.terminal_selected(terminal) {
            tx.copy(words);
        }
    });
    let (of, back) = (terminal.clone(), grid.clone());
    let paste = MenuItem::new("Paste")
        .key("terminal-menu-Paste")
        .aria_disabled(!offers.paste)
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            tx.focus(back.clone(), false);
            paste_from_clipboard(app, tx, of.clone());
            if let Some(main) = app.main_mut() {
                main.close_terminal_menu();
            }
        });
    menu.item(copy)
        .item(paste)
        .item(item("Select all", true, |main, _, terminal| {
            main.terminal_select_all(terminal);
        }))
        .item(item("Jump to latest", true, |main, _, terminal| {
            main.terminal_to_end(terminal);
        }))
        .build_overlay(&look.kit, layers);
}

fn paste_from_clipboard(app: &App, tx: &mut Tx, terminal: String) {
    // Terminals are numbered in each thread: the same number is another shell of another thread
    // or server.
    let from = app.place();
    tx.read_clipboard(move |app: &mut App, content, _| {
        if app.place() == from
            && let Some(main) = app.main_mut()
        {
            main.terminal_paste(&terminal, content.text());
        }
    });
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

/// What the tab of a terminal holds: its terminal, or the parts it was split into, each as large
/// as the others.
pub fn body(app: &App, main: &Main, dark: bool, tab: &str) -> El {
    // One part is drawn as several are, so that a split moves nothing of what was there.
    let parts = main.terminal_parts(tab);
    let look = app.look(dark);
    let stacked = main.terminal_stacked(tab);
    let active = main.terminal_active(tab);
    let drawn = parts.iter().enumerate().map(|(at, terminal)| {
        let line = if *terminal == active {
            look.muted
        } else {
            look.edge
        };
        let whole = if stacked { col() } else { row() };
        let rule = (at > 0).then(|| {
            let line = el().key("rule").fill(line);
            if stacked {
                line.h(1.0).w_full()
            } else {
                line.w(1.0).h_full()
            }
        });
        whole
            .key(format!("part:{terminal}"))
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(0.0)
            .min_h(0.0)
            .children(rule)
            .child(
                part(app, main, dark, terminal)
                    .key("shell")
                    .min_w(0.0)
                    .h_full(),
            )
    });
    let all = if stacked { col() } else { row() };
    all.key("split")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .children(drawn.collect::<Vec<_>>())
}

/// One terminal: its letters, what is said of it and its search.
fn part(app: &App, main: &Main, dark: bool, terminal: &str) -> El {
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
    let link = main.terminal_link(terminal);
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
    let own = key(main, terminal);
    let mut grid = el()
        .key(own.clone())
        .role("textbox")
        .label("Terminal")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .cursor(if link.is_some() {
            Cursor::Pointer
        } else {
            Cursor::Text
        })
        .on_pointer_move_local({
            let (screen, of) = (screen.clone(), terminal.to_owned());
            move |app: &mut App, event: PointerEvent, _: &mut Tx| {
                if let (Some(main), Some(screen)) = (app.main_mut(), &screen) {
                    let (col, row, _) = cell(screen, wide, event.x, event.y);
                    main.terminal_point(&of, col, row);
                }
            }
        })
        .on_hover_change({
            let of = terminal.to_owned();
            move |app: &mut App, over: bool, _: &mut Tx| {
                if let Some(main) = app.main_mut()
                    && !over
                {
                    main.terminal_unpoint(&of);
                }
            }
        })
        .on_layout(move |app: &mut App, rect: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                main.terminal_dark(&laid, dark);
                let columns = (rect[2] - 2.0 * PAD_X, rect[3] - 2.0 * PAD_Y);
                main.terminal_area(&laid, columns.0, columns.1, LINE);
            }
        })
        .on_focus_change({
            let of = terminal.to_owned();
            move |app: &mut App, focused: bool, _: &mut Tx| {
                if let Some(main) = app.main_mut()
                    && focused
                {
                    main.activate_terminal(&of);
                }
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
                        tx.focus(own.clone(), false);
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
                    Phase::Up => {
                        if let Some(url) = main.terminal_release(&pointer, at) {
                            links_view::press(app, &url, tx);
                        }
                    }
                }
            }
        })
        .focusable(true)
        .on_secondary_press({
            let of = terminal.to_owned();
            move |app: &mut App, at: PointerPress, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.open_terminal_menu(&of, at);
                }
            }
        })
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
                    paste_from_clipboard(app, tx, keys.clone());
                    true
                }
                Pressed::Find => {
                    open_find(main, tx, &keys);
                    true
                }
            }
        });
    if let Some(screen) = &screen {
        let rows = (0u16..)
            .zip(&screen.rows)
            .flat_map(|(at, row)| line(look, row, at, wide));
        grid = grid.children(rows).children(cursor(look, screen, wide));
        for &(row, from, to) in link.iter().flat_map(|spans| spans.iter()) {
            let left = PAD_X + f32::from(from) * wide;
            let top = PAD_Y + f32::from(row) * LINE + LINE - 2.0;
            grid = grid.child(
                el().key(format!("link:{row}"))
                    .absolute(left, top)
                    .size(f32::from(to - from) * wide, 1.0)
                    .fill(look.text),
            );
        }
    }
    let problem = problem.map(|problem| {
        row()
            .px(PAD_X)
            .py(6.0)
            .child(text(problem).font(SMALL).color(look.failed).wrap())
    });
    let find = main
        .terminal_find(terminal)
        .map(|find| find_bar(look, find, main.thread_id().unwrap_or_default(), terminal));
    col()
        .grow(1.0)
        .min_h(0.0)
        .on_focus_within_change({
            let of = terminal.to_owned();
            move |app: &mut App, within: bool, _: &mut Tx| {
                if let Some(main) = app.main_mut()
                    && within
                {
                    main.activate_terminal(&of);
                }
            }
        })
        .child(probe)
        .child(grid)
        .children(problem)
        .children(find)
}

/// Shows a terminal and gives it the keyboard, or hides it. False where there is no panel to see.
pub(crate) fn toggle(app: &mut App, tx: &mut Tx) -> bool {
    // The settings page is in front of the panel.
    let shown = app.main_mut().filter(|main| main.settings_page().is_none());
    let Some(main) = shown else {
        return false;
    };
    if let Some(terminal) = main.toggle_terminal() {
        tx.focus(key(main, &terminal), false);
    }
    true
}

/// Gives the keyboard to the terminal in use of the tab that is shown, once it is drawn.
pub(crate) fn focus_shown(main: &Main, tx: &mut Tx) {
    if let Some(terminal) = main.shown_terminal() {
        tx.focus_when_shown(key(main, &terminal), false);
    }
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
    menu(app.look(dark), main, &mut layers);
    let Some((title, description)) = main.closing_question() else {
        return layers;
    };
    let look = app.look(dark);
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
        .child(
            Button::new("Confirm")
                .variant(ButtonVariant::Danger)
                .on_press(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.confirm_close_terminal();
                        focus_shown(main, tx);
                    }
                })
                .build(&look.kit)
                .key("close-confirm"),
        );
    Dialog::new("terminal-close", title)
        .description(description)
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
