//! The Labs page (`LabsSettingsPanel.tsx`): the warning once on a device, then the switches of
//! the unfinished features. Only switches that do something in this app are listed.

use rune::{El, col, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use serde_json::json;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::preferences_view;

/// This device has read what Labs is (`labsWarningAccepted`).
pub(crate) const ACCEPTED: &str = "labsWarningAccepted";

pub(crate) fn page(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    if main.device().on(ACCEPTED) {
        return preferences_view::page(look, main, layer, "labs");
    }
    col().key("settings-labs").gap(16.0).child(warning(look))
}

fn warning(look: &Look) -> El {
    let button = |key: &str, label: &str, variant, press: fn(&mut App)| {
        Button::new(label)
            .variant(variant)
            .on_press(press)
            .build(&look.kit)
            .key(key.to_owned())
            .press_on_return()
    };
    let said = |words: &str| {
        text(words.to_owned())
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap()
    };
    let back = button("labs-back", "Go back", ButtonVariant::Neutral, |app| {
        if let Some(main) = app.main_mut() {
            main.open_settings(Page::General);
        }
    });
    let accept = button(
        "labs-accept",
        "I understand",
        ButtonVariant::Submit,
        |app| {
            if let Some(main) = app.main_mut() {
                main.keep_preference(ACCEPTED, json!(true));
            }
        },
    );
    col()
        .key("labs-warning")
        .role("dialog")
        .label("Labs features are not stable")
        .gap(12.0)
        .padding(24.0)
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(icon(&icons::FLASK, 24.0).color(look.muted))
        .child(
            text("Labs features are not stable")
                .font(TITLE)
                .color(look.text),
        )
        .child(said(
            "Everything in Labs is still being built. Features here can change, break, or go away \
             in any update, and some act on your threads and machines.",
        ))
        .child(said(
            "Turn on only what you want to try. You can turn any of them off here later.",
        ))
        .child(
            row()
                .gap(8.0)
                .pt(6.0)
                .justify_end()
                .child(back)
                .child(accept.autofocus()),
        )
}
