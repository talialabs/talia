//! The dialog "Rename environment".

use rune::{El, Key, KeyEvent, Tx, col, text};
use rune_kit::TextInput;
use talia_native_parts::button::{Button, Variant};
use talia_native_parts::dialog::Dialog;

use crate::app::App;
use crate::look::{SMALL, TINY, TINY_MEDIUM};

/// `max-w-md`, as on the web.
const WIDE: f32 = 448.0;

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
        .disabled(!shown.can_save)
        .busy(shown.saving)
        .build(look.paint())
        .on_press(App::save_rename)
        .key("rename-save");
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .build(look.paint())
        .on_press(App::close_rename)
        .key("rename-cancel");
    let body = col()
        .gap(6.0)
        .child(text("Name").font(TINY_MEDIUM).color(look.muted))
        .child(field)
        .children(note.map(|(words, color)| {
            text(words)
                .font(TINY.lh(16.0))
                .color(color)
                .wrap()
                .key("rename-note")
        }));
    let title = "Rename environment";
    layer.push(
        Dialog::new("rename-over", "rename-question", title, App::close_rename)
            .wide(WIDE)
            .body([body])
            .foot([cancel, save])
            .build(look.paint()),
    );
}
