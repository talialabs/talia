//! The local copy of the list and the last threads, and why there is no connection: made-up data for its pictures.

use std::time::Duration;

use rune::NetworkStatus;
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::failure::{Cause, Class, Code, Failure, Hop, Stop, Via};
use talia_native_client::thread::RunStatus;

use crate::app::App;
use crate::scenes::{Scene, show, thread_of, user};
use crate::spread_scenes::not_reached;
use crate::{handoff_request_scenes, link_scenes, navigate_scenes, secret_scenes};

/// A thread on screen while its server is away, in the middle of a turn.
pub(crate) fn away(app: &mut App, dark: bool, connection: Connection) {
    let items = vec![user(
        "asked",
        "r1",
        "Why does the fog signal start so late?",
    )];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
    cut(app, connection);
}

/// What is asked or read while the connection is gone.
fn cut_over(app: &mut App, dark: bool, shown: fn(&mut App, bool)) {
    shown(app, dark);
    cut(app, waiting());
}

/// The server of what is shown is away.
fn cut(app: &mut App, connection: Connection) {
    let now = app.now;
    if let Some(main) = app.main_mut() {
        main.environment = "Workshop".to_owned();
        if is_over_connect(&connection) {
            main.sharing.saved = Some(OF_ACCOUNT.to_owned());
        }
        let mut view = main.view.clone();
        view.connection = connection;
        view.retry_in = Duration::from_secs(7);
        main.show_at_once(view);
        // It began three seconds ago.
        main.offline_tick(now - 3_000);
        main.offline_tick(now);
    }
}

/// What a machine of the account is saved under.
pub(crate) const OF_ACCOUNT: &str = "https://made-up.connect.invalid";

pub(crate) fn is_over_connect(connection: &Connection) -> bool {
    matches!(
        connection,
        Connection::Waiting { reason, .. } | Connection::Blocked { reason, .. }
            if reason.via == Via::Connect
    )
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

/// The same without a cause, as a service says it that does not know one.
fn tunnel_unknown() -> Connection {
    Connection::Waiting {
        failures: 2,
        reason: over_connect(
            "Relay could not reach the environment endpoint (endpoint_request_failed).",
            Stop::at(Hop::Tunnel),
        ),
    }
}

fn expired() -> Connection {
    Connection::Blocked {
        reason: over_connect(
            "The environment session has expired.",
            Stop::at(Hop::Machine)
                .class(Class::Authentication)
                .cause(Cause::SessionExpired),
        ),
        way_out: WayOut::None,
    }
}

fn revoked() -> Connection {
    Connection::Blocked {
        reason: over_connect(
            "The environment session was revoked.",
            Stop::at(Hop::Machine)
                .class(Class::Authentication)
                .cause(Cause::SessionRevoked),
        ),
        way_out: WayOut::None,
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

/// With "Details" open: `there` is the server that is not reached, none for the shown one.
pub(crate) fn with_details(app: &mut App, there: Option<&str>) {
    let main = match there {
        Some(id) => app.screen_of_mut(id),
        None => app.main_mut(),
    };
    if let Some(main) = main {
        main.toggle_details();
    }
}

fn row_details(app: &mut App, connection: Connection) {
    not_reached(app, connection);
    with_details(app, Some("env-tower"));
}

/// It has been so for longer than a moment.
fn long(app: &mut App, dark: bool, connection: Connection) {
    away(app, dark, connection);
    let now = app.now;
    if let Some(main) = app.main_mut() {
        main.away_since(now - 25_000);
    }
}

/// Whatever the computer has that draws the picture.
fn no_network(app: &mut App) {
    app.internet.in_a_network = || false;
    app.network_changed(NetworkStatus::OFFLINE);
}

/// The machines where this computer's own network is at fault: "Desk" is in the same house and
/// connected, "Tower" is farther away and not.
fn cut_off(app: &mut App, map: bool, page: bool) {
    not_reached(app, waiting());
    app.machines.map.as_list = !map;
    app.machines.known[0].origin = "http://192.168.1.20:3773".to_owned();
    if !page && let Some(main) = app.main_mut() {
        main.close_settings();
    }
    app.lose_internet();
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("offline-long", |app| long(app, false, waiting())),
    ("offline-long-dark", |app| long(app, true, waiting())),
    ("offline-long-refused", |app| long(app, false, refused())),
    ("offline-banner", |app| away(app, false, waiting())),
    ("offline-secret", |app| {
        cut_over(app, false, secret_scenes::asked);
    }),
    ("offline-secret-dark", |app| {
        cut_over(app, true, secret_scenes::asked);
    }),
    ("offline-link", |app| {
        cut_over(app, false, link_scenes::asked);
    }),
    ("offline-link-dark", |app| {
        cut_over(app, true, link_scenes::asked);
    }),
    ("offline-handoff", |app| {
        cut_over(app, false, handoff_request_scenes::named);
    }),
    ("offline-handoff-dark", |app| {
        cut_over(app, true, handoff_request_scenes::named);
    }),
    ("offline-run-thread", |app| {
        cut_over(app, false, navigate_scenes::found_twice);
    }),
    ("offline-run-thread-dark", |app| {
        cut_over(app, true, navigate_scenes::found_twice);
    }),
    ("offline-banner-dark", |app| away(app, true, waiting())),
    ("offline-no-network", |app| {
        long(app, false, waiting());
        no_network(app);
    }),
    ("offline-no-network-dark", |app| {
        long(app, true, waiting());
        no_network(app);
    }),
    ("offline-no-internet", |app| {
        long(app, false, no_service());
        app.lose_internet();
    }),
    ("offline-no-internet-dark", |app| {
        long(app, true, no_service());
        app.lose_internet();
    }),
    ("offline-no-internet-details", |app| {
        away(app, false, no_service());
        app.lose_internet();
        with_details(app, None);
    }),
    ("offline-no-internet-list", |app| cut_off(app, false, true)),
    ("offline-no-internet-map", |app| cut_off(app, true, true)),
    ("offline-no-internet-sidebar", |app| {
        cut_off(app, false, false);
    }),
    ("offline-refused", |app| away(app, false, refused())),
    ("offline-refused-dark", |app| away(app, true, refused())),
    ("offline-tunnel", |app| away(app, false, tunnel_down())),
    ("offline-service", |app| away(app, false, no_service())),
    ("offline-unknown", |app| away(app, false, tunnel_unknown())),
    ("offline-expired", |app| away(app, false, expired())),
    ("offline-unapproved", |app| {
        away(app, false, unapproved("Workshop"))
    }),
    ("offline-unapproved-dark", |app| {
        away(app, true, unapproved("Workshop"));
    }),
    ("offline-row-tunnel", |app| not_reached(app, tunnel_down())),
    ("offline-row-banner", |app| not_reached(app, waiting())),
    ("offline-row-unknown", |app| {
        not_reached(app, tunnel_unknown());
    }),
    ("offline-row-expired", |app| not_reached(app, expired())),
    ("offline-row-unapproved", |app| {
        not_reached(app, unapproved("Tower"));
    }),
    ("offline-map-unapproved", |app| {
        not_reached(app, unapproved("Tower"));
        app.machines.map.as_list = false;
    }),
    ("offline-details", |app| {
        away(app, false, tunnel_down());
        with_details(app, None);
    }),
    ("offline-details-dark", |app| {
        away(app, true, tunnel_down());
        with_details(app, None);
    }),
    ("offline-details-banner", |app| {
        away(app, false, waiting());
        with_details(app, None);
    }),
    ("offline-details-expired", |app| {
        away(app, false, expired());
        with_details(app, None);
    }),
    ("offline-details-revoked", |app| {
        away(app, false, revoked());
        with_details(app, None);
    }),
    ("offline-details-unapproved", |app| {
        away(app, false, unapproved("Workshop"));
        with_details(app, None);
    }),
    ("offline-row-details", |app| {
        row_details(app, tunnel_down());
    }),
    ("offline-row-details-revoked", |app| {
        row_details(app, revoked());
    }),
    ("offline-row-details-banner", |app| {
        row_details(app, waiting());
    }),
    ("offline-row-details-unapproved", |app| {
        row_details(app, unapproved("Tower"));
    }),
];
