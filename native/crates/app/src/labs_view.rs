//! The Labs page (`LabsSettingsPanel.tsx`): the warning once on a device, then the switches of
//! the unfinished features. Only switches that do something in this app are listed.

use rune::{El, col, icon, row, text};
use serde_json::json;
use talia_native_client::connect::SignIn;
use talia_native_client::preferences::TABLE;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::dialog::Dialog;
use talia_native_parts::values;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL};
use crate::preferences_view;
use crate::sign_in_view::words;

/// This device has read what Labs is (`labsWarningAccepted`).
pub(crate) const ACCEPTED: &str = "labsWarningAccepted";

pub(crate) fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let page = col().key("settings-labs").gap(values::GROUP_APART);
    if !main.device().on(ACCEPTED) {
        // In the middle, as on the web.
        return page.child(col().w_full().items_center().child(warning(look)));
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
        .size(Size::Compact)
        .busy(under)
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

/// It stands in the place of the page, and so is never closed: Escape leaves the settings, as on
/// every page.
fn warning(look: &Look) -> El {
    const TITLE: &str = "Labs features are not stable";
    let button = |key: &str, label: &str, variant, press: fn(&mut App)| {
        Button::new(label)
            .variant(variant)
            .build(look.paint())
            .on_press(press)
            .key(key.to_owned())
            .press_on_return()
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
    Dialog::new("labs-warning-over", "labs-warning", TITLE, |_: &mut App| {})
        .wide(448.0)
        .sign(icon(&icons::FLASK, 16.0).color(look.muted))
        .words(
            "Everything in Labs is still being built. Features here can change, break, or go away \
             in any update, and some act on your threads and machines.",
        )
        .body([words(
            look,
            "Turn on only what you want to try. You can turn any of them off here later.",
        )])
        .foot([back, accept.autofocus()])
        .in_page(look.paint())
}
