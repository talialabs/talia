//! "Add environment" over SSH, and what `ssh` asks, for pictures. Invented hosts.

use rune::TextEdit;
use talia_native_client::ssh::{Found, From, Host, Kind, Question, Target};

use crate::app::settings::Page;
use crate::app::ssh::Form;
use crate::app::ssh_many::{How, Many, Row};
use crate::app::{App, Screen};
use crate::scenes::Scene;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("ssh-add", |app| add(app, false)),
    ("ssh-add-dark", |app| add(app, true)),
    ("ssh-password", |app| asks(app, false, Kind::Password)),
    ("ssh-host-key-dark", |app| asks(app, true, Kind::HostKey)),
    ("ssh-many", |app| many(app, false)),
    ("ssh-many-dark", |app| many(app, true)),
];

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
