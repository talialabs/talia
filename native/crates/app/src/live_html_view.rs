//! An app of an MCP server that runs: the pointer, the wheel and the keys go to it.

use rune::{
    Cursor, Drag, El, KeyEvent, Mods, Phase, PointerButton, PointerEvent, SurfaceFit, Tx,
    WheelEvent, col, el, text,
};
use talia_native_client::browser::{Act, Button, modifiers};
use talia_native_client::html::Page;

use crate::app::App;
use crate::app::browser::Pressed;
use crate::app::live_html::Live;
use crate::look::{Look, SMALL};
use crate::pane_view::Asked;

/// The key of the card of the enlarged page, which a page's scroll moves.
pub const LARGE_SCROLL: &str = "page-card";

/// Where the list of a `<select>` starts and how high it may be: below what was pressed, or above
/// it where there is more room, and never beyond the page.
fn list_place(above: f32, below: f32, page: f32, choices: f32) -> (f32, f32) {
    let wanted = (choices * 26.0).min(240.0);
    let under = (page - below).max(0.0);
    if wanted <= under || under >= above {
        (below.max(0.0), under.min(240.0))
    } else {
        let tall = above.min(wanted);
        (above - tall, tall)
    }
}

fn cursor(css: &str) -> Cursor {
    match css {
        "pointer" => Cursor::Pointer,
        "text" => Cursor::Text,
        _ => Cursor::Default,
    }
}

fn pressed(button: PointerButton) -> Button {
    match button {
        PointerButton::Secondary => Button::Right,
        PointerButton::Middle => Button::Middle,
        _ => Button::Left,
    }
}

fn held(mods: Mods) -> u8 {
    modifiers(mods.alt, mods.ctrl, mods.logo, mods.shift)
}

fn key(app: &mut App, number: u64, down: bool, event: &KeyEvent, tx: &mut Tx) -> bool {
    let now = app.time();
    let Some(main) = app.main_mut() else {
        return false;
    };
    let asked = Asked::from(Some(main));
    match main.page_key(number, down, event, now) {
        Pressed::No => false,
        Pressed::Done => true,
        Pressed::Leave => {
            tx.blur();
            true
        }
        Pressed::Paste => {
            tx.read_clipboard(move |app: &mut App, content, _| {
                asked.there(app, |main| {
                    main.page_type(number, content.text().to_owned());
                });
            });
            true
        }
    }
}

/// The key of a running page's pictures, which also takes the keyboard.
pub(crate) fn key_of(number: u64) -> String {
    format!("live-page-{number}")
}

/// The running page's pictures.
pub(crate) fn running(look: &Look, page: &Page, live: &Live) -> El {
    let number = live.number;
    let name = key_of(number);
    #[expect(clippy::cast_precision_loss, reason = "a page's width and height")]
    let ratio = live.size.width.max(1) as f32 / live.height.max(1) as f32;
    let focus = name.clone();
    let room = el()
        .key(name)
        .w_full()
        .aspect_ratio(ratio)
        .role("document")
        .label(format!("{}, running", page.title))
        .focusable(true)
        .cursor(cursor(&live.cursor))
        .pointer_buttons([
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
        ])
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.page_laid_out(number, rect[2]);
            }
        })
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            let button = pressed(tx.button());
            let now = app.time();
            let Some(main) = app.main_mut() else { return };
            let act = match drag.phase {
                Phase::Down => {
                    tx.focus(focus.clone(), false);
                    Act::Down
                }
                Phase::Move => Act::Move,
                Phase::Up => Act::Up,
            };
            let at = (drag.x, drag.y);
            main.page_mouse(
                number,
                act,
                at,
                button,
                drag.clicks,
                held(drag.press_mods),
                now,
            );
        })
        .on_pointer_move_local(move |app: &mut App, event: PointerEvent, _: &mut Tx| {
            if event.pressing {
                return;
            }
            let now = app.time();
            if let Some(main) = app.main_mut() {
                let at = (event.x, event.y);
                main.page_mouse(number, Act::Move, at, Button::None, 0, 0, now);
            }
        })
        .on_wheel(move |app: &mut App, event: WheelEvent, _: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            // The wheel says where the content goes; the page hears where the view goes.
            main.page_wheel(
                number,
                (event.x, event.y),
                (-event.dx, -event.dy),
                held(event.mods),
            );
            true
        })
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            key(app, number, true, event, tx)
        })
        .on_key_up(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            key(app, number, false, event, tx)
        })
        .on_focus_change(move |app: &mut App, focused: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut()
                && !focused
            {
                main.leave_page(number);
            }
        })
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(&live.picture, SurfaceFit::Fit),
        );
    let mut over = col()
        .key("running")
        .absolute(0.0, 0.0)
        .w_full()
        .fill(look.panel)
        .child(room)
        // The list of a `<select>` goes with the keyboard, however it leaves.
        .on_focus_within_change(move |app: &mut App, within: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut()
                && !within
            {
                main.page_unlist(number);
            }
        });
    if let Some(menu) = &live.select {
        // The list of a `<select>` of the page, which its pictures do not show.
        let choices = menu
            .options
            .iter()
            .enumerate()
            .map(|(index, (label, off))| {
                let row = el()
                    .key(format!("choice-{index}"))
                    .w_full()
                    .px(10.0)
                    .py(4.0)
                    .role("option")
                    .label(label.clone())
                    .child(text(label.clone()).font(SMALL).color(if *off {
                        look.muted
                    } else {
                        look.text
                    }));
                if *off {
                    row
                } else {
                    row.focusable(true)
                        .hover_fill(look.line)
                        .on_press(move |app: &mut App| {
                            if let Some(main) = app.main_mut() {
                                main.page_choose(number, index);
                            }
                        })
                }
            });
        #[expect(clippy::cast_possible_truncation, reason = "points of a page")]
        let (left, above, below) = (
            menu.rect[0] as f32,
            menu.rect[1] as f32,
            (menu.rect[1] + menu.rect[3]) as f32,
        );
        // Inside the page: what holds it may cut what stands out.
        #[expect(clippy::cast_precision_loss, reason = "a height and a count")]
        let (top, tall) = list_place(above, below, live.height as f32, menu.options.len() as f32);
        over = over.child(
            col()
                .key("choices")
                .absolute(left.max(0.0), top)
                .max_h(tall)
                .min_w(160.0)
                .radius(8.0)
                .fill(look.raised)
                .border(1.0, look.line)
                .role("listbox")
                .on_escape(move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.page_unlist(number);
                    }
                })
                .scroll(rune::ScrollSpec::default())
                .children(choices),
        );
    }
    over
}
