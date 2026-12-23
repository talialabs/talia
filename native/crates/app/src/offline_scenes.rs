//! The local copy of the list and the last threads, and why there is no connection: made-up data for its pictures.

use std::time::Duration;

use talia_native_client::connection::State as Connection;

use crate::app::App;
use crate::scenes::{Scene, tools};

/// A thread on screen while its server is away.
fn away(app: &mut App, dark: bool, connection: Connection) {
    tools(app, dark);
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
        pair_again: true,
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("offline", |app| away(app, false, waiting())),
    ("offline-dark", |app| away(app, true, waiting())),
    ("offline-refused", |app| away(app, false, refused())),
    ("offline-refused-dark", |app| away(app, true, refused())),
];
