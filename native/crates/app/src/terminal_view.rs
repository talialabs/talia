//! A terminal: its grid of letters, what the keyboard and the pointer do on it, and
//! the question before one is closed.

use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, Key, KeyEvent, Phase, PointerEvent, PointerPress, TextEdit, Tx,
    WakeKey, WheelEvent, col, el, icon, row, text,
};
use rune_kit::{Dialog, Menu, MenuItem, TextInput};
use talia_native_client::terminal::{Color as Ink, Row, Screen, Shape};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::terminal::Pressed;
use crate::app::terminal::scroll;
use crate::app::terminal::select::Find;
use crate::app::{App, Main, PaneId};
use crate::floats::Floats as _;
use crate::look::{Look, SMALL};
use crate::{composer, icons, links_view, pane_view, tabs_view};

/// Between the panel's edge and the letters.
pub(crate) const PAD_X: f32 = 12.0;
pub(crate) const PAD_Y: f32 = 8.0;
/// The width of the scrollbar, and the room above and below it.
const BAR_WIDE: f32 = 10.0;
const BAR_GAP: f32 = 4.0;
/// Letters of the line that is measured to know how wide one is.
pub(crate) const PROBE: usize = 40;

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

/// The key of the grid of a terminal, which takes the keyboard.
#[must_use]
pub fn key(terminal: &str) -> String {
    format!("{KEYS}{terminal}")
}

fn ink(look: &Look, color: Ink) -> Color {
    match color {
        Ink::Fg => look.terminal_text,
        Ink::Bg => look.terminal_back,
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
fn find_key(terminal: &str) -> String {
    format!("terminal-find:{terminal}")
}

fn open_find(main: &mut Main, tx: &mut Tx, terminal: &str) {
    main.open_terminal_find(terminal);
    pane_view::focus(main, tx, &find_key(terminal));
}

fn close_find(app: &mut App, tx: &mut Tx, terminal: &str) {
    if let Some(main) = app.main_mut() {
        main.close_terminal_find(terminal);
        pane_view::focus_now(main, tx, &key(terminal), false);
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
fn query_field(pane: PaneId, terminal: String) -> impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit {
    move |app| app.field_of(pane, |main| main.terminal_query(&terminal))
}

/// `FindBar.tsx`: over the grid, above and to the right.
fn find_bar(look: &Look, pane: PaneId, find: &Find, terminal: &str) -> El {
    let query = query_field(pane, terminal.to_owned());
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
        .key(find_key(terminal))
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
        .surface("search")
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
    let grid = key(&terminal);
    let item = |words: &'static str, on: bool, run: fn(&mut Main, &mut Tx, &str)| {
        let (of, grid) = (terminal.clone(), grid.clone());
        MenuItem::new(words)
            .key(format!("terminal-menu-{words}"))
            .aria_disabled(!on)
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    pane_view::focus_now(main, tx, &grid, false);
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
        .focus_return(pane_view::way_back(main, &grid))
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_terminal_menu();
            }
        });
    menu = menu.item(item(
        "Add to chat",
        offers.selected,
        |main, tx, terminal| {
            if main.terminal_add_to_chat(terminal) {
                // Of the thread's conversation, not of the pane with the terminal.
                main.focus_pane(main.talk_pane());
                composer::focus(main, tx);
            }
        },
    ));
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
            if let Some(main) = app.main() {
                pane_view::focus_now(main, tx, &back, false);
            }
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
    let asked = pane_view::Asked::from(app.main());
    tx.read_clipboard(move |app: &mut App, content, _| {
        asked.there(app, |main| main.terminal_paste(&terminal, content.text()));
    });
}

/// The cell under a point of the grid, and whether it is its right half.
pub(crate) fn cell(screen: &Screen, (wide, high): (f32, f32), x: f32, y: f32) -> (u16, u16, bool) {
    let across = ((x - PAD_X) / wide).max(0.0);
    let down = ((y - PAD_Y) / high).max(0.0);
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
pub(crate) fn line(look: &Look, row: &Row, at: u16, wide: f32) -> Vec<El> {
    let high = look.terminal_font.line_height;
    let top = PAD_Y + f32::from(at) * high;
    let left = |col: u16| PAD_X + f32::from(col) * wide;
    let mut parts = Vec::with_capacity(row.runs.len() + 1);
    for run in &row.runs {
        if run.bg != Ink::Bg {
            parts.push(
                el().absolute(left(run.col), top)
                    .size(f32::from(run.width) * wide, high)
                    .fill(ink(look, run.bg)),
            );
        }
    }
    if let Some((from, to)) = row.selected {
        let over = look.terminal_selection;
        parts.push(
            el().key(format!("selected:{at}"))
                .absolute(left(from), top)
                .size(f32::from(to - from) * wide, high)
                .fill(over),
        );
    }
    for run in &row.runs {
        let mut color = ink(look, run.fg);
        if run.style.dim {
            color = color.alpha(0.6);
        }
        let mut font = look.terminal_font;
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
            (run.style.underline, high - 2.0),
            (run.style.strikeout, high / 2.0),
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

/// Where the app is woken for what of a terminal goes by time.
pub(crate) const WAKE: WakeKey = WakeKey::new(212);

/// How many lines a tick scrolls a selection held at `y` of a grid `high`, up when positive:
/// from 1 to 15 over the first 50 points past an edge, as upstream and xterm.js do.
fn scrolls(y: f32, high: f32) -> i32 {
    let (top, bottom) = (PAD_Y, high - PAD_Y);
    let past = if y < top {
        top - y
    } else if y > bottom {
        bottom - y
    } else {
        return 0;
    };
    let ramp = (past / 50.0).clamp(-1.0, 1.0);
    #[expect(clippy::cast_possible_truncation, reason = "up to fourteen")]
    let more = (ramp * 14.0).round() as i32;
    if past > 0.0 { 1 + more } else { more - 1 }
}

pub(crate) fn cursor(look: &Look, screen: &Screen, wide: f32) -> Option<El> {
    let cursor = screen.cursor?;
    let color = look.terminal_cursor;
    let left = PAD_X + f32::from(cursor.col) * wide;
    let high = look.terminal_font.line_height;
    let top = PAD_Y + f32::from(cursor.row) * high;
    let shape = match cursor.shape {
        Shape::Block => el()
            .absolute(left, top)
            .size(wide, high)
            .fill(color.alpha(0.5)),
        Shape::Underline => el()
            .absolute(left, top + high - 2.0)
            .size(wide, 2.0)
            .fill(color),
        Shape::Beam => el().absolute(left, top).size(2.0, high).fill(color),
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
                    .key(pane_view::way_back(main, &key(terminal)))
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
    let font = look.terminal_font;
    let high = font.line_height;
    let wide = main.terminal.cell_width().unwrap_or(font.size * 0.6);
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
            .child(text("M".repeat(PROBE)).font(font).on_layout(
                move |app: &mut App, rect: [f32; 4]| {
                    if let Some(main) = app.main_mut() {
                        #[expect(clippy::cast_precision_loss, reason = "forty")]
                        let one = rect[2] / PROBE as f32;
                        main.terminal_cell(&of, one, high);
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
    let own = key(terminal);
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
                    let (col, row, _) = cell(screen, (wide, high), event.x, event.y);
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
                main.terminal_area(&laid, columns.0, columns.1, high);
            }
        })
        .on_focus_change({
            let of = terminal.to_owned();
            move |app: &mut App, focused: bool, tx: &mut Tx| {
                let now = app.time();
                if let Some(main) = app.main_mut() {
                    if focused {
                        main.activate_terminal(&of);
                    }
                    main.terminal_focused(&of, focused);
                    tx.wake_at_unix_key(WAKE, now);
                }
            }
        })
        .on_drag({
            let screen = screen.clone();
            move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
                let (Some(main), Some(screen)) = (app.main_mut(), &screen) else {
                    return;
                };
                let at = cell(screen, (wide, high), drag.x, drag.y);
                match drag.phase {
                    Phase::Down => {
                        // Another thread's can have the same id.
                        pane_view::focus_now(main, tx, &own, false);
                        main.terminal_press(&pointer, at, drag.clicks, drag.press_mods.shift);
                    }
                    Phase::Move => {
                        let past = scrolls(drag.y, drag.h);
                        let now = app.time();
                        if let Some(main) = app.main_mut() {
                            main.terminal_drag(&pointer, at, past, now);
                        }
                        if past != 0 {
                            tx.wake_at_unix_key(WAKE, now);
                        }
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
        .on_middle_press({
            let of = terminal.to_owned();
            move |app: &mut App, tx: &mut Tx| {
                let shift = tx.mods().shift;
                if let Some(main) = app.main_mut()
                    && cfg!(target_os = "linux")
                {
                    pane_view::focus_now(main, tx, &key(&of), false);
                    main.terminal_paste_selection(&of, shift);
                }
            }
        })
        .on_wheel({
            let screen = screen.clone();
            move |app: &mut App, event: WheelEvent, _: &mut Tx| {
                let (Some(main), Some(screen)) = (app.main_mut(), &screen) else {
                    return false;
                };
                let (col, row, _) = cell(screen, (wide, high), event.x, event.y);
                main.terminal_wheel(&wheel, event.dy / high, col, row);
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
    // The web app draws its terminal on a canvas, which broadcast mode does not reach.
    grid = grid.data(crate::broadcast_view::Mask::Canvas);
    if let Some(screen) = &screen {
        let rows = (0u16..)
            .zip(&screen.rows)
            .flat_map(|(at, row)| line(look, row, at, wide));
        let shown = (!main.terminal_cursor_off(terminal)).then(|| cursor(look, screen, wide));
        grid = grid.children(rows).children(shown.flatten());
        for &(row, from, to) in link.iter().flat_map(|spans| spans.iter()) {
            let left = PAD_X + f32::from(from) * wide;
            let top = PAD_Y + f32::from(row) * high + high - 2.0;
            grid = grid.child(
                el().key(format!("link:{row}"))
                    .absolute(left, top)
                    .size(f32::from(to - from) * wide, 1.0)
                    .fill(look.text),
            );
        }
    }
    let bar = screen
        .as_deref()
        .zip(main.terminal_room(terminal))
        .and_then(|(screen, room)| scrollbar(look, terminal, screen, room));
    grid = grid.children(bar);
    let problem = problem.map(|problem| {
        col()
            .px(PAD_X)
            .py(6.0)
            .child(text(problem).font(SMALL).color(look.failed).wrap())
    });
    let find = main
        .terminal_find(terminal)
        .map(|find| find_bar(look, main.pane(), find, terminal));
    col()
        .grow(1.0)
        .min_h(0.0)
        .fill(look.terminal_back)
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

/// The bar at the right edge, where there is something to scroll back to.
fn scrollbar(look: &Look, terminal: &str, screen: &Screen, (wide, high): (f32, f32)) -> Option<El> {
    let track = high + 2.0 * PAD_Y - 2.0 * BAR_GAP;
    let (top, long) = scroll::thumb(track, screen.above, screen.history, screen.size.rows)?;
    let (of, rows) = (terminal.to_owned(), i32::from(screen.size.rows.max(2) - 1));
    let keyed = terminal.to_owned();
    let bar = el()
        .key(format!("scrollbar:{terminal}"))
        .role("scrollbar")
        .label("Terminal scrollback")
        .absolute(wide + 2.0 * PAD_X - BAR_WIDE - 1.0, BAR_GAP)
        .size(BAR_WIDE, track)
        .cursor(Cursor::Default)
        .focusable(true)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            match drag.phase {
                Phase::Down => main.terminal_grab_scrollbar(&of, drag.y, drag.h),
                Phase::Move => main.terminal_drag_scrollbar(&of, drag.y, drag.h),
                Phase::Up => {}
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let lines = match event.key {
                Key::Up => 1,
                Key::Down => -1,
                Key::PageUp => rows,
                Key::PageDown => -rows,
                Key::Home => i32::MAX / 2,
                Key::End => i32::MIN / 2,
                _ => return false,
            };
            if let Some(main) = app.main_mut() {
                main.terminal_scroll(&keyed, lines);
            }
            true
        })
        .child(
            el().absolute(1.0, top)
                .size(BAR_WIDE - 2.0, long)
                .radius(3.0)
                .fill(look.faint),
        );
    Some(bar)
}

/// Shows a terminal and gives it the keyboard, or hides it. False where there is no panel to see.
pub(crate) fn toggle(app: &mut App, tx: &mut Tx) -> bool {
    // The settings, or the usage, are in front of the panes.
    let shown = app.main_mut().filter(|main| !main.panes_covered());
    let Some(main) = shown else {
        return false;
    };
    if main.toggle_terminal() {
        tabs_view::focus(main, tx);
    }
    true
}

fn button(
    look: &Look,
    key: &str,
    words: &'static str,
    variant: Variant,
    press: fn(&mut Main),
) -> El {
    Button::new(words)
        .variant(variant)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .key(key.to_owned())
}

/// The question before a terminal is closed, as the web app asks it (`confirmTerminalClose`).
pub fn layers(app: &App, main: &Main, dark: bool) -> Vec<El> {
    let mut layers = Vec::new();
    menu(app.look(dark), main, &mut layers);
    // A tab of any server is closed from any pane.
    let asked = app.screen_with(main, |main| main.closing_question().is_some());
    let Some((server, main)) = asked else {
        return layers;
    };
    let Some((title, description)) = main.closing_question() else {
        return layers;
    };
    let mut question = Vec::new();
    let look = app.look(dark);
    let footer = row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .child(button(
            look,
            "close-cancel",
            "Cancel",
            Variant::Ghost,
            |main| main.terminal.closing.clear(),
        ))
        .child(
            Button::new("Confirm")
                .variant(Variant::DestructiveOutline)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.confirm_close_terminal();
                        composer::focus(main, tx);
                    }
                })
                .key("close-confirm"),
        );
    Dialog::new("terminal-close", title)
        .description(description)
        .open(true)
        .fit()
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.terminal.closing.clear();
            }
        })
        .footer(footer)
        .build(&look.kit, &mut question);
    if *server == *app.fronted() {
        layers.append(&mut question);
    } else {
        let question = question.into_iter();
        layers.extend(question.map(|drawn| crate::pane_view::own_machine(&server, drawn)));
    }
    layers
}
