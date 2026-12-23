//! The browser tab while its page is drawn on: the tools, the picture and what is said of it.

use rune::{
    Color, Drag, El, Key, KeyEvent, LineCap, Phase, PointerButton, Shape, SurfaceFit, Tx, col, el,
    icon, row, text,
};
use rune_kit::{Button, ButtonVariant, TextInput};
use talia_native_client::browser_draw::{INK, lines};

use crate::app::browser_draw::{Sheet, Tool, WIDTH};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY_MEDIUM};
use crate::pane_view;

const ROOM: &str = "browser-draw-room";

/// The button beside the address. None where a drawing has nowhere to go or no page to be on.
pub fn button(look: &Look, main: &Main, tab: &str) -> Option<El> {
    let live = main.page.live.as_ref().filter(|live| live.tab == tab)?;
    live.size?;
    if !main.takes_drawing() || main.browser_tab(tab)?.url.is_empty() {
        return None;
    }
    let tab = tab.to_owned();
    Some(
        el().key("browser-draw")
            .role("button")
            .label("Draw on the page")
            .focusable(true)
            .size(28.0, 28.0)
            .radius(7.0)
            .center()
            .hover_fill(look.hover)
            .child(icon(&icons::PENCIL, 14.0).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.start_page_drawing(&tab);
                    pane_view::focus(main, tx, ROOM);
                }
            }),
    )
}

/// The button that picks an element of the page.
pub fn pick_button(look: &Look, main: &Main, tab: &str) -> Option<El> {
    let live = main.page.live.as_ref().filter(|live| live.tab == tab)?;
    live.size?;
    if !main.takes_drawing() || main.browser_tab(tab)?.url.is_empty() {
        return None;
    }
    let on = main.picking_element();
    let button = el()
        .key("browser-pick")
        .role("button")
        .label(if on {
            "Stop picking an element"
        } else {
            "Pick an element"
        })
        .checked(on)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::POINTER, 14.0).color(if on { look.text } else { look.muted }))
        .on_press(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.toggle_element_pick(now);
                // The page has the keyboard, so that Escape ends it.
                if main.asked_to_pick() {
                    tx.focus_in(main.pane_key(), crate::app::browser::PAGE, false);
                }
            }
        });
    Some(if on { button.fill(look.hover) } else { button })
}

/// The whole tab while a drawing is being made on it.
pub fn view(look: &Look, main: &Main, tab: &str) -> Option<El> {
    let sheet = main.page_drawing(tab)?;
    Some(
        col()
            .key("browser-drawing")
            .grow(1.0)
            .min_h(0.0)
            .child(tools(look, sheet, tab))
            .child(page(sheet, tab))
            .child(said(look, main, sheet, tab)),
    )
}

fn press(
    look: &Look,
    words: &'static str,
    key: &'static str,
    variant: ButtonVariant,
    off: bool,
    tab: &str,
    then: impl Fn(&mut Main, &str, &mut Tx) + 'static,
) -> El {
    let tab = tab.to_owned();
    Button::new(words)
        .variant(variant)
        .disabled(off)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                then(main, &tab, tx);
            }
        })
        .build(&look.kit)
        .key(key)
}

fn tool(look: &Look, sheet: &Sheet, tab: &str, words: &'static str, this: Tool) -> El {
    let on = sheet.tool == this;
    let tab = tab.to_owned();
    el().key(words)
        .role("button")
        .label(words)
        .checked(on)
        .focusable(true)
        .h(24.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .fill(if on { look.hover } else { Color::TRANSPARENT })
        .hover_fill(look.hover)
        .child(
            text(words)
                .font(TINY_MEDIUM)
                .color(if on { look.text } else { look.muted }),
        )
        .on_press(move |app: &mut App| {
            if let Some(sheet) = app.main_mut().and_then(|main| main.page_drawing_mut(&tab)) {
                sheet.tool = this;
            }
        })
}

fn tools(look: &Look, sheet: &Sheet, tab: &str) -> El {
    let none = sheet.marks.is_empty();
    row()
        .key("browser-draw-tools")
        .h(40.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(tool(look, sheet, tab, "Draw", Tool::Draw))
        .child(tool(look, sheet, tab, "Box", Tool::Region))
        .child(el().grow(1.0))
        .child(press(
            look,
            "Undo",
            "draw-undo",
            ButtonVariant::Ghost,
            none,
            tab,
            |main, tab, _| main.undo_mark(tab),
        ))
        .child(press(
            look,
            "Cancel",
            "draw-cancel",
            ButtonVariant::Ghost,
            false,
            tab,
            |main, tab, _| main.discard_drawing(tab),
        ))
}

/// What is drawn is only paint, so its name says how much there is.
fn page_label(marks: usize) -> String {
    match marks {
        0 => "The page to draw on".to_owned(),
        1 => "The page to draw on, 1 mark".to_owned(),
        _ => format!("The page to draw on, {marks} marks"),
    }
}

fn page(sheet: &Sheet, tab: &str) -> El {
    let marks = sheet.marks.clone();
    let (wide, high) = (sheet.size.0 as f32, sheet.size.1 as f32);
    let ink = Color::srgb_u8(INK[0], INK[1], INK[2]);
    let drawn = el()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .shape_with(move |[width, height], _| {
            let scale = (width / wide).min(height / high).max(0.000_1);
            let (left, top) = ((width - wide * scale) / 2.0, (height - high * scale) / 2.0);
            let place = |(x, y): (f32, f32)| [left + x * scale, top + y * scale];
            let mut shape = Shape::new();
            for mark in &marks {
                for (from, to) in lines(mark) {
                    shape = shape.line(place(from), place(to), WIDTH, LineCap::Round, ink);
                }
            }
            shape
        });
    let (down, laid, keys) = (tab.to_owned(), tab.to_owned(), tab.to_owned());
    el().key(ROOM)
        .role("img")
        .label(page_label(sheet.marks.len()))
        .focusable(true)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .clip_rounded(0.0)
        .cursor(rune::Cursor::Crosshair)
        .pointer_buttons([PointerButton::Primary])
        .on_layout_tx(move |app: &mut App, rect: [f32; 4], _: &mut Tx| {
            if let Some(sheet) = app.main_mut().and_then(|main| main.page_drawing_mut(&laid)) {
                sheet.room = (rect[2], rect[3]);
            }
        })
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                if drag.phase == Phase::Down {
                    pane_view::focus_now(main, tx, ROOM, false);
                }
                main.draw_at(&down, (drag.x, drag.y), drag.phase);
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            // Escape leaves only what has nothing on it: a drawing is not lost by one key.
            let Some(main) = app.main_mut() else {
                return false;
            };
            if event.key != Key::Escape {
                return false;
            }
            if main
                .page_drawing(&keys)
                .is_some_and(|sheet| !sheet.filled())
            {
                main.discard_drawing(&keys);
            }
            true
        })
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(&sheet.picture, SurfaceFit::Fit),
        )
        .child(drawn)
}

fn said(look: &Look, main: &Main, sheet: &Sheet, tab: &str) -> El {
    let thread = main.thread_id().unwrap_or_default().to_owned();
    let (edits, submits) = (tab.to_owned(), tab.to_owned());
    let comment = TextInput::new(&sheet.comment)
        .label("Comment on the drawing")
        .placeholder("Say what should change")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| {
            let sheet = match &mut app.screen {
                Screen::Main(main) => main.drawing_in(&thread, &edits),
                Screen::Pairing(_) => None,
            };
            match sheet {
                Some(sheet) => &mut sheet.comment,
                None => &mut app.nowhere,
            }
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.add_drawing(&submits);
            }
        })
        .build(&look.kit)
        .key("browser-draw-comment");
    let off = !sheet.filled() || !main.takes_drawing();
    row()
        .key("browser-draw-said")
        .px(8.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .child(el().grow(1.0).min_w(0.0).child(comment))
        .child(press(
            look,
            "Add to message",
            "draw-add",
            ButtonVariant::Outline,
            off,
            tab,
            |main, tab, _| {
                main.add_drawing(tab);
            },
        ))
        .child(press(
            look,
            "Send",
            "draw-send",
            ButtonVariant::Submit,
            off,
            tab,
            Main::send_drawing,
        ))
}
