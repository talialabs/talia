//! "Notifications" of the settings' General page, as the web app's.

use rune::{El, col, text};
use rune_kit::SelectOption;
use talia_native_client::alerts::{Mode, Preferences};
use talia_native_client::preferences::JOIN_REQUESTS;

use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::look::{Look, TINY};
use crate::preferences_view::marked;
use crate::settings_page::{Pick, card, heading, pick, setting, switch};

pub fn settings(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let chosen = app.alerts_shown();
    let options = Mode::ALL
        .into_iter()
        .map(|mode| SelectOption::new(mode.word(), mode.label()))
        .collect();
    let mode = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Notifications,
            key: "notification-mode",
            name: "Thread notifications",
            options,
            current: Some(chosen.mode.word().to_owned()),
            words: None,
            sign: None,
        },
        move |main, word| {
            if let Some(mode) = Mode::ALL.into_iter().find(|mode| mode.word() == word) {
                main.choose_alerts(Preferences { mode, ..chosen });
            }
        },
    );
    let mode = setting(
        look,
        "Thread notifications",
        "System alerts when a thread finishes, fails, or needs you.",
        None,
        vec![mode],
    );
    let mut rows = vec![marked(look, main, "thread-notifications", mode)];
    // Without notifications there is nothing for it to narrow.
    if chosen.mode != Mode::Off {
        let only = switch(look, chosen.only_when_needed)
            .key("only-when-needed")
            .label("Only when a thread needs you")
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    let only_when_needed = !chosen.only_when_needed;
                    main.choose_alerts(Preferences {
                        only_when_needed,
                        ..chosen
                    });
                }
            });
        let only = setting(
            look,
            "Only when a thread needs you",
            "Approvals, questions and failures. Finished turns stay quiet.",
            None,
            vec![only],
        );
        rows.push(marked(look, main, "notifications-only-when-needed", only));
    }
    let in_app = switch(look, chosen.in_app)
        .key("in-app-notifications")
        .label("In-app notifications")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                let in_app = !chosen.in_app;
                main.choose_alerts(Preferences { in_app, ..chosen });
            }
        });
    let in_app = setting(
        look,
        "In-app notifications",
        "Show a toast when another thread finishes, fails, or needs you.",
        None,
        vec![in_app],
    );
    rows.push(marked(look, main, "in-app-notifications", in_app));
    let joins = switch(look, chosen.join_requests)
        .key("join-requests")
        .label("Talia Connect join requests")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                let join_requests = !chosen.join_requests;
                main.choose_alerts(Preferences {
                    join_requests,
                    ..chosen
                });
            }
        });
    let joins = setting(
        look,
        "Talia Connect join requests",
        "Show a notification when a machine asks to join. Dismissing or rejecting a request silences \
         new notifications for 24 hours.",
        None,
        vec![joins],
    );
    rows.push(marked(look, main, JOIN_REQUESTS, joins));
    let problem = app.notices.problem.clone().map(|words| {
        text(words)
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    col()
        .gap(12.0)
        .child(heading(look, "Notifications"))
        .child(card(look, rows))
        .children(problem)
}
