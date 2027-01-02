//! Pictures of an opened thought and an opened command whose rest the server did not send.

use std::sync::Arc;

use talia_native_client::connection::State as Connection;
use talia_native_client::output::Detail;
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{FIXED, Scene, answer, give, item, open, show, thread_of, work};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("late-failed", |app| failed(app, false)),
    ("late-failed-dark", |app| failed(app, true)),
    ("late-again", |app| again(app, false)),
    ("late-away", |app| away(app, false)),
    ("late-away-dark", |app| away(app, true)),
    ("late-failed-away", |app| {
        failed(app, false);
        disconnect(app);
    }),
];

const WHY: &str = "The database is locked by another program.";

/// The turn of most scenes, where the thought is long and only its beginning is here.
fn opened(app: &mut App, dark: bool) {
    let mut items = work("r1");
    for one in &mut items {
        if one.id == "thought" {
            let text = "**Why it starts late**\nTwo readings are needed before it starts, and they \
                come once a minute. When the fog comes in quickly the first of them is already thick, \
                so the second one only costs time. What I do not know yet is whether…";
            *one = item(
                "thought",
                "r1",
                Status::Done,
                Kind::Reasoning {
                    text: text.into(),
                    streaming: false,
                    cut: true,
                },
            );
        }
    }
    items.push(answer("answer", "r1", FIXED));
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    open(
        app,
        &["turn-fold:r1", "group:thought", "thought", "run-tests"],
    );
}

fn failed(app: &mut App, dark: bool) {
    opened(app, dark);
    let failed = Detail::failed(WHY.to_owned());
    give(app, &[("thought", failed.clone()), ("run-tests", failed)]);
    refold(app);
}

/// "Retry" was pressed.
fn again(app: &mut App, dark: bool) {
    opened(app, dark);
    let failed = Arc::new(Detail::failed(WHY.to_owned()));
    let again = Detail::asking(Some(&failed));
    give(
        app,
        &[
            ("thought", (*again).clone()),
            ("run-tests", (*again).clone()),
        ],
    );
    refold(app);
}

fn away(app: &mut App, dark: bool) {
    opened(app, dark);
    give(
        app,
        &[
            ("thought", Detail::loading()),
            ("run-tests", Detail::loading()),
        ],
    );
    disconnect(app);
}

pub(crate) fn disconnect(app: &mut App) {
    let now = app.now;
    if let Some(main) = app.main_mut() {
        main.view.connection = Connection::Waiting {
            failures: 3,
            reason: "http://127.0.0.1:4773 cannot be reached: Connection refused".into(),
        };
        main.show_at_once(main.view.clone());
        // It began three seconds ago: the banner stands, and its buttons can be pressed.
        main.offline_tick(now - 3_000);
        main.offline_tick(now);
    }
}

pub(crate) fn refold(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.show_at_once(main.view.clone());
    }
}
