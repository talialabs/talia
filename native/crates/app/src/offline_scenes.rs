//! The local copy of the list and the last threads, and why there is no connection: made-up data for its pictures.

use std::time::Duration;

use talia_native_client::connection::State as Connection;
use talia_native_client::thread::RunStatus;

use crate::app::App;
use crate::scenes::{Scene, show, thread_of, user};

/// A thread on screen while its server is away, in the middle of a turn.
fn away(app: &mut App, dark: bool, connection: Connection) {
    let items = vec![user(
        "asked",
        "r1",
        "Why does the fog signal start so late?",
    )];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
    let now = app.now;
    if let Some(main) = app.main_mut() {
        main.environment = "Workshop".to_owned();
        let mut view = main.view.clone();
        view.connection = connection;
        view.retry_in = Duration::from_secs(7);
        main.show_at_once(view);
        // It began three seconds ago.
        main.offline_tick(now - 3_000);
        main.offline_tick(now);
    }
}

fn waiting() -> Connection {
    Connection::Waiting {
        failures: 2,
        reason: "Connection refused (os error 111)".to_owned(),
    }
}

fn refused() -> Connection {
    Connection::Blocked {
        reason: talia_native_client::offline::SIGN_IN.to_owned(),
        way_out: talia_native_client::connection::WayOut::Pair,
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("offline-banner", |app| away(app, false, waiting())),
    ("offline-banner-dark", |app| away(app, true, waiting())),
    ("offline-refused", |app| away(app, false, refused())),
    ("offline-refused-dark", |app| away(app, true, refused())),
];
