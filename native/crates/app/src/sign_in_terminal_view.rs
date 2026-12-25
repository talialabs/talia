//! The box of a sign-in's terminal: the letters as the app's other terminals draw them, what the
//! keyboard and the pointer do on them, and the menu of a right click.

use std::rc::Rc;

use rune::{
    Cursor, Drag, El, KeyEvent, Phase, PointerEvent, PointerPress, Tx, WheelEvent, col, el, row,
    text,
};
use rune_kit::{Menu, MenuItem};

use crate::app::sign_in::terminal::Typed;
use crate::app::{App, Main};
use crate::look::Look;
use crate::sign_in_view;
use crate::terminal_view::{self, PAD_X, PAD_Y, PROBE};

/// The key of the grid. While it has the keyboard its keys are the program's.
pub(crate) const KEY: &str = "sign-in-screen";

/// Starts the sign-in with `begin`. A terminal that comes of it, in the dialog, gets the keyboard.
pub(crate) fn start(app: &mut App, tx: &mut Tx, begin: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        begin(main);
        tx.focus_when_shown(KEY, false);
    }
}

/// As high as the web app's (`h-64`) where the window has room for the dialog's buttons too.
fn height(window: f32) -> f32 {
    (window - 320.0).clamp(100.0, 256.0)
}

fn paste_from_clipboard(app: &App, tx: &mut Tx, number: u64) {
    let from = app.place();
    tx.read_clipboard(move |app: &mut App, content, _| {
        if app.place() == from
            && let Some(main) = app.main_mut()
        {
            main.sign_in_paste(number, content.text());
        }
    });
}

fn menu(look: &Look, main: &Main, layers: &mut Vec<El>) {
    let Some(terminal) = main.sign_in_terminal() else {
        return;
    };
    let (Some(at), Some(number)) = (terminal.menu(), main.sign_in_terminal_number()) else {
        return;
    };
    let selected = terminal.selected();
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.close_sign_in_menu();
        }
    };
    let copy = MenuItem::new("Copy")
        .key("sign-in-menu-copy")
        .aria_disabled(selected.is_none())
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(words) = selected.clone() {
                tx.copy(words);
            }
            close(app);
        });
    let paste = MenuItem::new("Paste")
        .key("sign-in-menu-paste")
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            paste_from_clipboard(app, tx, number);
            close(app);
        });
    Menu::new("sign-in-menu")
        .label("Terminal")
        .at(at.x, at.y)
        .open(true)
        .focus_return(KEY.to_owned())
        .on_close(close)
        .item(copy)
        .item(paste)
        .build_overlay(&look.kit, layers);
}

/// The terminal of the sign-in that runs; its menu goes to `layers`.
pub(crate) fn terminal(look: &Look, main: &Main, layers: &mut Vec<El>, window: f32) -> Option<El> {
    let terminal = main.sign_in_terminal()?;
    menu(look, main, layers);
    let number = main.sign_in_terminal_number()?;
    let font = look.terminal_font;
    let high = font.line_height;
    let wide = terminal.cell_width().unwrap_or(font.size * 0.6);
    let screen = Rc::clone(&terminal.screen);
    let dark = look.kit.dark;
    // One line, as wide as its letters.
    let probe =
        row()
            .key("sign-in-probe")
            .absolute(0.0, 0.0)
            .opacity(0.0)
            .child(text("M".repeat(PROBE)).font(font).on_layout(
                |app: &mut App, rect: [f32; 4]| {
                    if let Some(main) = app.main_mut() {
                        #[expect(clippy::cast_precision_loss, reason = "forty")]
                        let one = rect[2] / PROBE as f32;
                        main.sign_in_terminal_cell(one);
                    }
                },
            ));
    let mut grid = el()
        .key(KEY)
        .role("textbox")
        .label("Provider sign-in terminal")
        .w_full()
        .h(height(window))
        .clip_rounded(0.0)
        .cursor(if terminal.link().is_empty() {
            Cursor::Text
        } else {
            Cursor::Pointer
        })
        .focusable(true)
        .autofocus()
        .on_layout(move |app: &mut App, rect: [f32; 4]| {
            if let Some(main) = app.main_mut() {
                let (wide, room) = (rect[2] - 2.0 * PAD_X, rect[3] - 2.0 * PAD_Y);
                main.sign_in_terminal_area(wide, room, high, dark);
            }
        })
        .on_pointer_move_local({
            let screen = Rc::clone(&screen);
            move |app: &mut App, event: PointerEvent, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    let (col, row, _) =
                        terminal_view::cell(&screen, (wide, high), event.x, event.y);
                    main.sign_in_point(col, row);
                }
            }
        })
        .on_hover_change(|app: &mut App, over: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut()
                && !over
            {
                main.sign_in_unpoint();
            }
        })
        .on_drag({
            let screen = Rc::clone(&screen);
            move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
                let Some(main) = app.main_mut() else { return };
                let at = terminal_view::cell(&screen, (wide, high), drag.x, drag.y);
                match drag.phase {
                    Phase::Down => {
                        tx.focus(KEY, false);
                        main.sign_in_press(at, drag.clicks, drag.press_mods.shift);
                    }
                    Phase::Move => {
                        let past = if drag.y < 0.0 {
                            1
                        } else {
                            -i32::from(drag.y > drag.h)
                        };
                        main.sign_in_drag(at, past);
                    }
                    Phase::Up => {
                        if let Some(url) = main.sign_in_release(at) {
                            sign_in_view::open_from_terminal(app, tx, &url);
                        }
                    }
                }
            }
        })
        .on_secondary_press(|app: &mut App, at: PointerPress, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_sign_in_menu(at);
            }
        })
        .on_wheel({
            let screen = Rc::clone(&screen);
            move |app: &mut App, event: WheelEvent, _: &mut Tx| {
                let Some(main) = app.main_mut() else {
                    return false;
                };
                let (col, row, _) = terminal_view::cell(&screen, (wide, high), event.x, event.y);
                main.sign_in_wheel(event.dy / high, col, row);
                true
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            match main.sign_in_key(event) {
                Typed::No => false,
                Typed::Done => true,
                Typed::Copy(words) => {
                    tx.copy(words);
                    true
                }
                Typed::Paste => {
                    paste_from_clipboard(app, tx, number);
                    true
                }
            }
        });
    let rows = (0u16..)
        .zip(&screen.rows)
        .flat_map(|(at, row)| terminal_view::line(look, row, at, wide));
    grid = grid
        .children(rows)
        .children(terminal_view::cursor(look, &screen, wide));
    for &(row, from, to) in terminal.link() {
        let left = PAD_X + f32::from(from) * wide;
        let top = PAD_Y + f32::from(row) * high + high - 2.0;
        grid = grid.child(
            el().key(format!("sign-in-link:{row}"))
                .absolute(left, top)
                .size(f32::from(to - from) * wide, 1.0)
                .fill(look.text),
        );
    }
    Some(
        col()
            .key("sign-in-terminal")
            .radius(8.0)
            .border(1.0, look.line)
            .fill(look.terminal_back)
            .clip_rounded(8.0)
            .child(probe)
            .child(grid),
    )
}
