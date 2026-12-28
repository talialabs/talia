//! The dialog "Rename environment".

use rune::{Color, El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::TextInput;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::look::{SMALL, TINY, TINY_MEDIUM, TITLE};

/// Return saves, as the button does.
fn submits(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if event.key != Key::Enter {
        return false;
    }
    app.save_rename();
    true
}

pub(crate) fn dialog(app: &App, dark: bool, layer: &mut Vec<El>) {
    let Some(shown) = app.rename_shown() else {
        return;
    };
    let look = &app.look(dark);
    let off = shown.saving || shown.blocked.is_some();
    let field = TextInput::new(&shown.text)
        .label("Name")
        .placeholder("Machine name")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .read_only(off)
        .on_edit(App::rename_text)
        .on_change(|app: &mut App, _: &mut Tx| app.rename_typed())
        .build(&look.kit)
        .key("rename-name")
        .on_key_preview(submits);
    let field = if off {
        field.opacity(0.6)
    } else {
        field.autofocus()
    };
    let note = (shown.blocked.map(|why| (why.to_owned(), look.muted)))
        .or_else(|| shown.failed.map(|why| (why, look.failed)));
    let save = Button::new(if shown.saving { "Saving…" } else { "Save" })
        .variant(Variant::Default)
        .size(Size::Micro)
        .disabled(!shown.can_save)
        .build(look.paint())
        .on_press(App::save_rename)
        .key("rename-save");
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(App::close_rename)
        .key("rename-cancel");
    let card = col()
        .key("rename-question")
        .role("dialog")
        .label("Rename environment")
        .w(420.0)
        .max_w_full()
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(false, App::close_rename)
        .child(text("Rename environment").font(TITLE).color(look.text))
        .child(text("Name").font(TINY_MEDIUM).color(look.muted))
        .child(field)
        .children(note.map(|(words, color)| {
            text(words)
                .font(TINY.lh(16.0))
                .color(color)
                .wrap()
                .key("rename-note")
        }))
        .child(
            row()
                .key("rename-buttons")
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(cancel)
                .child(save),
        );
    layer.push(
        col()
            .key("rename-over")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(16.0)
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}
