//! The update of the app: its sign at the foot of the sidebar (`SidebarUpdatePill.tsx`), its words
//! and button on the About page, and the question before the restart.

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::updater::states::{Action, Failed, Status, Update};

use crate::app::App;
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::release_view::{SIGN, foot_button, notes};

/// The sign, while there is something to do or it is being fetched.
pub fn sign(app: &App, look: &Look) -> Option<El> {
    let update = app.updater.update()?;
    let words = words(app, update);
    let button = |drawn, color| {
        let drawn = icon(drawn, 16.0).color(color);
        foot_button(look, SIGN)
            .label(words.clone())
            .help(words.clone())
            .child(drawn)
    };
    let failed = matches!(update.failed, Some(Failed::Download | Failed::Install));
    let color = if failed { look.failed } else { look.waiting };
    match (update.status, update.action()) {
        (Status::Downloading, _) => Some(button(&icons::DOWNLOAD, look.muted).aria_disabled(true)),
        (_, Action::Download) => Some(button(&icons::DOWNLOAD, color).on_press(App::press_update)),
        (_, Action::Install) => Some(
            button(&icons::UPDATE, color)
                .expanded(app.updater.asking())
                .on_press(App::press_update),
        ),
        (_, Action::None) => None,
    }
}

fn words(app: &App, update: &Update) -> String {
    if app.updater.versions.waits() {
        let version = update.version().unwrap_or_default();
        return format!("Update {version} is installed when no agent is working.");
    }
    update.words()
}

/// What the About page says of the update, while there is something to say, and its button when that
/// does not look for one (`AboutVersionSection` in `SettingsPanels.tsx`).
pub fn about(app: &App, update: &Update) -> (Option<String>, Option<&'static str>) {
    let button = match (update.status, update.action()) {
        (Status::Downloading, _) => Some("Downloading…"),
        (_, Action::Download) => Some("Download"),
        (_, Action::Install) => Some("Install"),
        (_, Action::None) => None,
    };
    let says = button.is_some() || update.status == Status::Disabled || update.refused.is_some();
    (says.then(|| words(app, update)), button)
}

/// Asked before the app restarts into the new version. Nothing else installs one.
pub fn question(app: &App, dark: bool) -> Option<El> {
    let state = &app.updater;
    let update = state.update().filter(|_| state.asking())?;
    let look = &app.look(dark);
    let (here, elsewhere) = app.threads_running();
    let (title, said) = update.question(here, elsewhere);
    let preparing = state.preparing();
    let words = state.release().map_or("", |release| release.notes.trim());
    let later = Button::new("Later")
        .on_press(App::update_later)
        .build(&look.kit)
        .key("update-later")
        .press_on_return();
    let when_done = (here > 0 && !preparing).then(|| {
        Button::new("When they are done")
            .on_press(App::update_when_done)
            .build(&look.kit)
            .key("update-when-done")
            .press_on_return()
    });
    let restart = Button::new(if preparing {
        "Restarting…"
    } else {
        "Restart to update"
    })
    .variant(ButtonVariant::Contrast)
    .disabled(preparing)
    .on_press(App::restart_to_update)
    .build(&look.kit)
    .key("update-restart")
    .press_on_return()
    .autofocus();
    let card = col()
        .key("update-card")
        .role("alertdialog")
        .label(title.clone())
        .w(420.0)
        .padding(20.0)
        .gap(8.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal_tx(true, |app: &mut App, _: &mut Tx| app.update_later())
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(text(said).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .children((!words.is_empty()).then(|| notes(look, words)))
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(later)
                .children(when_done)
                .child(restart),
        );
    Some(
        col()
            .key("update-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}
