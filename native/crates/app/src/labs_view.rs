//! The Labs page (`LabsSettingsPanel.tsx`): the warning once on a device, then the switches of
//! the unfinished features. Only switches that do something in this app are listed.

use rune::{El, col, icon, row, text};
use serde_json::json;
use talia_native_client::connect::SignIn;
use talia_native_client::preferences::TABLE;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::preferences_view;

/// This device has read what Labs is (`labsWarningAccepted`).
pub(crate) const ACCEPTED: &str = "labsWarningAccepted";

pub(crate) fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let page = col().key("settings-labs").gap(values::GROUP_APART);
    if !main.device().on(ACCEPTED) {
        return page.child(warning(look));
    }
    let mut sections: Vec<&str> = { TABLE.iter() }
        .filter(|one| one.page == "labs")
        .map(|one| one.section)
        .collect();
    sections.dedup();
    page.children(sections.into_iter().map(|name| {
        // "Guest links" is the last of them.
        let rows = { name == "Beta" }.then(|| sign_in(look, app)).flatten();
        let rows = rows.into_iter().collect();
        preferences_view::section_then(look, main, layer, "labs", name, rows)
    }))
}

/// Under "Guest links" while nobody is signed in to Talia Connect here.
fn sign_in(look: &Look, app: &App) -> Option<El> {
    let under = match app.connect_sign_in()? {
        SignIn::Out { .. } => false,
        SignIn::Under(_) => true,
        SignIn::In { .. } | SignIn::Loading => return None,
    };
    let button = Button::new(if under { "Signing in…" } else { "Sign in" })
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(under)
        .build(look.paint())
        .label("Sign in to Talia Connect")
        .on_press(|app: &mut App| app.sign_in_to_connect(|_, _, _| ()))
        .key("guest-links-sign-in");
    let words = "Guests come in through Talia Connect, and you are not signed in.";
    Some(
        row()
            .key("guest-links-account")
            .px(16.0)
            .py(12.0)
            .gap(12.0)
            .items_center()
            .child(
                text(words)
                    .font(SMALL.lh(18.0))
                    .color(look.muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
            .child(button),
    )
}

fn warning(look: &Look) -> El {
    let button = |key: &str, label: &str, variant, press: fn(&mut App)| {
        Button::new(label)
            .variant(variant)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(press)
            .key(key.to_owned())
            .press_on_return()
    };
    let said = |words: &str| {
        text(words.to_owned())
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap()
    };
    let back = button("labs-back", "Go back", Variant::Secondary, |app| {
        if let Some(main) = app.main_mut() {
            main.open_settings(Page::General);
        }
    });
    let accept = button("labs-accept", "I understand", Variant::Default, |app| {
        if let Some(main) = app.main_mut() {
            main.keep_preference(ACCEPTED, json!(true));
        }
    });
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
