//! The window itself: what is drawn, which is what a quit that is not confirmed yet says
//! (`QuitHoldOverlay`), and on the settings' General page how it is confirmed. The state is in
//! `app/window_frame.rs`.

use rune::{El, col, el, icon, text};
use rune_kit::{Select, SelectOption};
use talia_native_client::window_frame::{Confirm, Hint};

use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM};
use crate::preferences_view;
use crate::settings_page::{card, heading, setting};

/// The "Confirmations" of the General page: of the web app's, the one about quitting.
pub fn confirmations(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    const ID: &str = "quit-confirmation";
    let chosen = app.window_frame.confirm_quit();
    let options = (Confirm::ALL.into_iter())
        .map(|one| SelectOption::new(one.word(), one.label()))
        .collect::<Vec<_>>();
    let choice = Choice::Setting(ID);
    let select = Select::options("quit-shortcut", options)
        .label("Quit shortcut behavior")
        .current(Some(chosen.word()))
        .open(main.choosing() == Some(choice))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(choice);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        })
        .on_choose(|app: &mut App, word, _| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
            if let Some(one) = Confirm::ALL.into_iter().find(|one| one.word() == word) {
                app.set_confirm_quit(one);
            }
        })
        .build(&look.kit, layer);
    let back = (chosen != Confirm::default()).then(|| {
        const WORDS: &str = "Reset quit shortcut behavior to default";
        el().key("reset-quit-shortcut")
            .size(20.0, 20.0)
            .radius(5.0)
            .center()
            .role("button")
            .focusable(true)
            .label(WORDS)
            .help(WORDS)
            .hover_fill(look.hover)
            .child(icon(&icons::RESET, 12.0).color(look.muted))
            .on_press(|app: &mut App| app.set_confirm_quit(Confirm::default()))
    });
    let row = setting(
        look,
        "Quit shortcut",
        "Hold mode also quits on two quick presses.",
        back,
        vec![select],
    );
    col()
        .key("confirmations")
        .gap(10.0)
        .child(heading(look, "Confirmations"))
        .child(card(
            look,
            vec![preferences_view::marked(look, main, ID, row)],
        ))
}

/// Over the middle of the window; it takes no presses.
pub fn quit_hint(app: &App, dark: bool) -> Option<El> {
    let words = match app.window_frame.quit_hint()? {
        Hint::Hold => "Hold ⌘Q to quit",
        Hint::Release => "Release ⌘Q to quit",
        Hint::Again => "Press ⌘Q again to quit",
    };
    let look = app.look(dark);
    let pill = el()
        .key("pill")
        .px(20.0)
        .py(12.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(text(words).font(SMALL_MEDIUM).color(look.text));
    Some(
        col()
            .key("quit-hint")
            .role("status")
            .label(words)
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .raise()
            .modal_exempt(true)
            .child(pill),
    )
}
