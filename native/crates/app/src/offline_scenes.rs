//! The local copy of the list and the last threads, and why there is no connection: made-up data for its pictures.

use std::time::Duration;

use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::failure::{Cause, Class, Code, Failure, Hop, Stop, Via};
use talia_native_client::thread::RunStatus;

use crate::app::App;
use crate::scenes::{Scene, show, thread_of, user};
use crate::spread_scenes::not_reached;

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
        reason: "Connection refused (os error 111)".into(),
    }
}

fn refused() -> Connection {
    Connection::Blocked {
        reason: Failure::sign_in(),
        way_out: WayOut::Pair,
    }
}

fn over_connect(words: &str, stop: Stop) -> Failure {
    Failure {
        via: Via::Connect,
        ..Failure::new(words, stop)
    }
}

/// The machine sleeps, as Talia Connect says.
fn tunnel_down() -> Connection {
    Connection::Waiting {
        failures: 2,
        reason: over_connect(
            "Relay could not reach the environment endpoint (endpoint_request_failed).",
            Stop::at(Hop::Tunnel).cause(Cause::TunnelDown),
        ),
    }
}

fn no_service() -> Connection {
    Connection::Waiting {
        failures: 2,
        reason: over_connect(
            "Talia Connect did not answer in time.",
            Stop::at(Hop::Service).class(Class::Unreachable),
        ),
    }
}

fn unapproved(host: &str) -> Connection {
    Connection::Waiting {
        failures: 0,
        reason: Failure {
            code: Some(Code::new("K7QX-29MD")),
            ..over_connect(
                &format!("Approve this device on {host}."),
                Stop::at(Hop::Machine).cause(Cause::ApprovalPending),
            )
        },
    }
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("offline-banner", |app| away(app, false, waiting())),
    ("offline-banner-dark", |app| away(app, true, waiting())),
    ("offline-refused", |app| away(app, false, refused())),
    ("offline-refused-dark", |app| away(app, true, refused())),
    ("offline-tunnel", |app| away(app, false, tunnel_down())),
    ("offline-service", |app| away(app, false, no_service())),
    ("offline-unapproved", |app| {
        away(app, false, unapproved("Workshop"))
    }),
    ("offline-unapproved-dark", |app| {
        away(app, true, unapproved("Workshop"));
    }),
    ("offline-row-tunnel", |app| not_reached(app, tunnel_down())),
    ("offline-row-unapproved", |app| {
        not_reached(app, unapproved("Tower"));
    }),
];
