//! "Add environment" over SSH, and what `ssh` asks, for pictures. Invented hosts.

use rune::TextEdit;
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::failure::{Failure, OverSsh};
use talia_native_client::ssh::{Found, From, Host, Kind, Question, Target};

use crate::app::settings::Page;
use crate::app::ssh::Form;
use crate::app::ssh::again::Told;
use crate::app::ssh_many::{How, Many, Row};
use crate::app::{App, Screen};
use crate::offline_scenes::{away, with_details};
use crate::scenes::Scene;
use crate::spread_scenes::not_reached;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("ssh-add", |app| add(app, false)),
    ("ssh-add-dark", |app| add(app, true)),
    ("ssh-password", |app| asks(app, false, Kind::Password)),
    ("ssh-host-key", |app| asks(app, false, Kind::HostKey)),
    ("ssh-host-key-dark", |app| asks(app, true, Kind::HostKey)),
    ("ssh-aside", |app| {
        add(app, false);
        aside(app);
    }),
    ("ssh-aside-dark", |app| {
        add(app, true);
        aside(app);
    }),
    ("ssh-many", |app| many(app, false)),
    ("ssh-many-dark", |app| many(app, true)),
    ("ssh-away", |app| banner(app, false, no_route())),
    ("ssh-away-dark", |app| banner(app, true, no_route())),
    ("ssh-away-details", |app| in_full(app, no_route())),
    ("ssh-no-network", |app| banner(app, false, no_network())),
    ("ssh-no-network-dark", |app| banner(app, true, no_network())),
    ("ssh-gave-up", |app| banner(app, false, cancelled())),
    ("ssh-gave-up-dark", |app| banner(app, true, cancelled())),
    ("ssh-refused", |app| banner(app, false, refused())),
    ("ssh-refused-details", |app| in_full(app, refused())),
    ("ssh-server-crashed", |app| banner(app, false, crashed())),
    ("ssh-server-crashed-details", |app| in_full(app, crashed())),
    ("ssh-server-stopped", |app| banner(app, false, stopped())),
    ("ssh-server-stopped-dark", |app| {
        banner(app, true, stopped())
    }),
    ("ssh-row-away", |app| in_row(app, no_route())),
    ("ssh-row-gave-up", |app| in_row(app, cancelled())),
];

/// Tried again by itself, `in_ms` from now where that is known.
fn waits(words: &str, how: OverSsh, in_ms: Option<i64>) -> Told {
    let why = Failure::over_ssh(words, how);
    Told {
        state: Connection::Waiting {
            failures: 4,
            reason: why.clone(),
        },
        why: Some(why),
        at: in_ms,
    }
}

fn no_route() -> Told {
    let words = "ssh: connect to host workshop port 22: No route to host";
    waits(words, OverSsh::Away, Some(12_000))
}

fn no_network() -> Told {
    waits("This device has no network.", OverSsh::NoNetwork, None)
}

fn over(words: &str, how: OverSsh) -> Told {
    let why = Failure::over_ssh(words, how);
    Told {
        state: Connection::Blocked {
            reason: why.clone(),
            way_out: WayOut::None,
        },
        why: Some(why),
        at: None,
    }
}

fn cancelled() -> Told {
    over("The sign-in was cancelled.", OverSsh::Cancelled)
}

fn crashed() -> Told {
    let words = "talia's server did not start on workshop.\nERROR: No space left on device";
    waits(words, OverSsh::Crashed, Some(32_000))
}

fn stopped() -> Told {
    let words = "It did not crash: it was stopped, or ended by itself. So it is not started again without a press.";
    over(words, OverSsh::Stopped)
}

fn refused() -> Told {
    let words = "keeper@workshop: Permission denied (publickey,password).";
    over(words, OverSsh::SignIn)
}

/// The door on this computer, which its client tries, leads nowhere.
fn shut_door() -> Connection {
    Connection::Waiting {
        failures: 3,
        reason: "Connection reset by peer (os error 104)".into(),
    }
}

fn banner(app: &mut App, dark: bool, mut told: Told) {
    away(app, dark, shut_door());
    told.at = told.at.map(|after| app.now + after);
    if let Some(main) = app.main_mut() {
        main.told_of_ssh(Some(told));
    }
}

/// The banner, opened, with its details.
fn in_full(app: &mut App, told: Told) {
    banner(app, false, told);
    with_details(app, None);
    let now = app.now;
    if let Some(main) = app.main_mut()
        && let Some(face) = main.pill_face(now)
    {
        main.turn_pill(face.about);
    }
}

fn in_row(app: &mut App, mut told: Told) {
    not_reached(app, shut_door());
    told.at = told.at.map(|after| app.now + after);
    let now = app.time();
    app.ssh.assume_tried("env-tower", &told, now);
    if let Some(tower) = app.screen_of_mut("env-tower") {
        tower.told_of_ssh(Some(told));
    }
}

/// The list in the settings, with one of each kind.
fn many(app: &mut App, dark: bool) {
    crate::environments::scene(app, dark);
    let one = |alias: &str, was_in_other_app, ticked, how| Row {
        host: Host {
            target: Target {
                alias: alias.to_owned(),
                hostname: alias.to_owned(),
                username: None,
                port: None,
            },
            was_in_other_app,
        },
        ticked,
        how,
    };
    let away = "ssh: connect to host attic port 22: Connection timed out";
    app.ssh.many = Some(Many {
        rows: vec![
            one("devbox", true, false, How::Added("Devbox".to_owned())),
            one("tower", true, false, How::Connecting),
            one("attic", false, false, How::Failed(away.to_owned())),
            one("shed", false, true, How::Offered),
            one("studio", false, false, How::Offered),
        ],
        since: 0,
    });
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Environments);
    }
}

fn add(app: &mut App, dark: bool) {
    app.dark = Some(dark);
    app.screen = Screen::Pairing(Box::default());
    let found = |alias: &str, from: From| Found {
        alias: alias.to_owned(),
        hostname: alias.to_owned(),
        port: None,
        from,
    };
    app.ssh.form = Some(Form {
        host: TextEdit::new(""),
        user: TextEdit::new(""),
        port: TextEdit::new(""),
        found: vec![
            found("devbox", From::Config),
            found("tower", From::Config),
            found("build.example.test", From::Known),
        ],
        problem: None,
    });
}

/// A question that stands aside, over what is on the screen.
pub(crate) fn aside(app: &mut App) {
    let target = Target {
        alias: "devbox".into(),
        hostname: "devbox".into(),
        username: Some("keeper".into()),
        port: None,
    };
    let question = Question {
        id: 1,
        kind: Kind::Password,
        words: "keeper@devbox's password:".into(),
    };
    app.ssh.assume_asked(target, question);
    app.ssh.assume_aside();
}

fn asks(app: &mut App, dark: bool, kind: Kind) {
    add(app, dark);
    let words = if kind == Kind::HostKey {
        "The authenticity of host 'devbox (192.0.2.7)' can't be established.\n\
         ED25519 key fingerprint is SHA256:0000000000000000000000000000000000000000000.\n\
         Are you sure you want to continue connecting (yes/no/[fingerprint])?"
    } else {
        "keeper@devbox's password:"
    };
    let target = Target {
        alias: "devbox".into(),
        hostname: "devbox".into(),
        username: Some("keeper".into()),
        port: None,
    };
    let question = Question {
        id: 1,
        kind,
        words: words.into(),
    };
    app.ssh.assume_asked(target, question);
}
