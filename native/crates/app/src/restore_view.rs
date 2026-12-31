//! "Restore device defaults": the button, and the question before anything is put back
//! (`RestoreDeviceDefaultsButton`, `ConfirmDialogHost`).

use std::fmt::Write as _;

use rune::El;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::dialog::Question;

use crate::app::{App, Main};
use crate::icons;
use crate::keys;
use crate::look::Look;

/// Cannot be pressed where everything is as it starts. In a narrow window it is its sign alone, as
/// in the web app (`labelBreakpoint="md"`).
pub(crate) fn button(look: &Look, app: &App, main: &Main, sign: bool) -> El {
    let none = app.restore_lines(main).is_empty();
    if sign {
        let button = IconButton::new(&icons::RESET, "Restore device defaults")
            .size(Square::Sm)
            .icon_size(14.0)
            .disabled(none)
            .help(if none {
                "Device settings already use their defaults."
            } else {
                "Restore device defaults"
            })
            .build(look.paint())
            .key("restore-defaults");
        return button.on_press(|app: &mut App| app.ask_to_restore());
    }
    Button::new("Restore device defaults")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .icon(&icons::RESET)
        .icon_size(14.0)
        .disabled(none)
        .help(if none {
            "Device settings already use their defaults."
        } else {
            "Restore device defaults"
        })
        .build(look.paint())
        .on_press(|app: &mut App| app.ask_to_restore())
        .key("restore-defaults")
}

pub(crate) fn question(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(asked) = main.restore_asked() else {
        return;
    };
    let mut said = format!("This will reset: {}.", asked.lines.join(", "));
    if !asked.on.is_empty() {
        let on = crate::preferences_view::listed(&asked.on);
        let _ = write!(said, " Settings of the environments are reset on {on}.");
    }
    let keep = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.keep_settings();
        }
    };
    let title = "Restore default settings?";
    let no = (
        "restore-cancel",
        "Cancel",
        keys::meant(move |app, _| keep(app)),
    );
    let yes = keys::act("restore-confirm", "Confirm", |app, _| {
        app.restore_defaults();
    });
    layer.push(
        Question::new("restore-over", "restore-question", title, keep, no)
            .words(said)
            .act(yes.variant(Variant::DestructiveOutline))
            .build(app.look(dark).paint()),
    );
}
