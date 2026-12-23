//! What is shown over the live page while its elements are marked: how many are selected, what is
//! said of them, and the buttons that add it all to the message.

use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, TextArea};

use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, TINY};

const FIELD: &str = "browser-mark-comment";

/// The panel at the bottom of the page. None while nothing is being picked.
pub fn panel(look: &Look, main: &Main, tab: &str) -> Option<El> {
    if !main.picking_element() {
        return None;
    }
    let thread = main.thread_id()?.to_owned();
    let count = main.marked_elements();
    let body = if count == 0 {
        row().key("browser-mark-hint").child(
            text("Press an element of the page. Shift adds more; Esc ends.")
                .font(TINY)
                .color(look.muted),
        )
    } else {
        said(look, main, &thread, tab, count)?
    };
    Some(
        col()
            .key("browser-mark")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .justify_end()
            .items_center()
            .px(8.0)
            .py(10.0)
            .child(
                col()
                    .key("browser-mark-panel")
                    .role("group")
                    .label("Annotation")
                    .hit()
                    .max_w(420.0)
                    .w_full()
                    .px(8.0)
                    .py(8.0)
                    .gap(6.0)
                    .radius(10.0)
                    .fill(look.raised)
                    .border(1.0, look.line)
                    .child(body),
            ),
    )
}

fn said(look: &Look, main: &Main, thread: &str, tab: &str, count: usize) -> Option<El> {
    let comment = main.mark_comment(thread, tab)?;
    let (of_thread, of_tab) = (thread.to_owned(), tab.to_owned());
    let field = TextArea::new(comment)
        .label("Comment on what is selected")
        .placeholder("Describe the change…")
        .width(None)
        .auto_grow(1, 4)
        // Return adds; Shift+Return begins a line; with ⌘ or Ctrl it sends.
        .on_submit(|app: &mut App, _: &mut Tx| submit(app, false))
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let sends = event.key == Key::Enter && (event.mods.logo || event.mods.ctrl);
            let ends = event.key == Key::Escape;
            if sends {
                submit(app, true);
            } else if ends && let Some(main) = app.main_mut() {
                main.end_element_pick();
            }
            sends || ends
        })
        .on_edit(move |app: &mut App| {
            let field = match &mut app.screen {
                Screen::Main(main) => main.mark_comment_mut(&of_thread, &of_tab),
                Screen::Pairing(_) => None,
            };
            field.unwrap_or(&mut app.nowhere)
        })
        .build(&look.kit)
        .key(FIELD);
    let elements = if count == 1 {
        "1 element".to_owned()
    } else {
        format!("{count} elements")
    };
    let off = main.mark_going() || !main.takes_drawing();
    let press = |words: &'static str, key: &'static str, variant, off: bool, send: bool| {
        Button::new(words)
            .variant(variant)
            .disabled(off)
            .on_press(move |app: &mut App, _: &mut Tx| submit(app, send))
            .build(&look.kit)
            .key(key)
    };
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.discard_marking();
            }
        })
        .build(&look.kit)
        .key("browser-mark-cancel");
    let buttons = row()
        .key("browser-mark-buttons")
        .gap(6.0)
        .items_center()
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .child(text(elements).font(SMALL).color(look.muted)),
        )
        .child(crate::browser_style_view::toggle(look, main))
        .child(cancel)
        .child(press(
            "Add to message",
            "browser-mark-add",
            ButtonVariant::Outline,
            off,
            false,
        ))
        .child(press(
            "Send",
            "browser-mark-send",
            ButtonVariant::Submit,
            off,
            true,
        ));
    Some(
        col()
            .key("browser-mark-said")
            .gap(6.0)
            .children(crate::browser_style_view::panel(look, main))
            .child(field)
            .child(buttons),
    )
}

fn submit(app: &mut App, send: bool) {
    let now = app.time();
    if let Screen::Main(main) = &mut app.screen {
        main.submit_marking(send, now);
    }
}
