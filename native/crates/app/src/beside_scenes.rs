//! Two servers side by side on the window: made-up data for its pictures.

use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;

use crate::app::{App, Main, Screen};
use crate::browser_scenes;
use crate::linked_scenes;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("two-servers", |app| {
        beside(app, false, None);
    }),
    ("two-servers-dark", |app| {
        beside(app, true, None);
    }),
    ("two-servers-away", |app| {
        beside(app, false, Some("env-cellar"));
    }),
    ("two-servers-away-dark", |app| {
        beside(app, true, Some("env-cellar"));
    }),
    ("two-servers-browser", |app| {
        beside_of(app, false, None, |app| browser_scenes::page(app, false));
    }),
    ("two-servers-linked", |app| {
        beside_of(app, false, None, |app| linked_scenes::running(app, false));
    }),
];

fn known(id: &str, label: &str) -> Machine {
    Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: format!("https://{id}.example.test"),
        current: id == "env-desk",
    }
}

/// The other machine, where a thread waits for an approval.
fn tower(app: &mut App, dark: bool, away: bool) -> Box<Main> {
    scenes::approval(app, dark);
    let now = app.now;
    let screen = std::mem::replace(&mut app.screen, Screen::Pairing(Box::default()));
    let Screen::Main(mut main) = screen else {
        unreachable!("a scene has a main screen");
    };
    main.environment = "Tower".into();
    let mut view = main.view.clone();
    view.connection = if away {
        Connection::Waiting {
            failures: 2,
            reason: "Connection refused (os error 111)".to_owned(),
        }
    } else {
        Connection::Connected { failures: 0 }
    };
    main.show_at_once(view);
    main.offline_tick(now - 3_000);
    main.offline_tick(now);
    let open = main.thread_id().unwrap_or_default().to_owned();
    main.count_tabs_from(100, &open);
    main
}

/// "Desk" with the keyboard, right of it "Tower", and where one is named, a third that could not be
/// opened; then "Tower" is away.
fn beside(app: &mut App, dark: bool, closed: Option<&str>) {
    beside_of(app, dark, closed, |app| scenes::streaming(app, dark));
}

fn beside_of(app: &mut App, dark: bool, closed: Option<&str>, desk: impl FnOnce(&mut App)) {
    let other = tower(app, dark, closed.is_some());
    desk(app);
    if let Some(main) = app.main_mut() {
        main.environment = "Desk".into();
    }
    app.machines.known = vec![
        known("env-desk", "Desk"),
        known("env-tower", "Tower"),
        known("env-cellar", "Cellar"),
    ];
    app.machines.current = Some("env-desk".to_owned());
    app.machines.hold_screen("env-tower", other);
    let servers = ["env-desk", "env-tower"].into_iter().chain(closed);
    app.lay_out_scripted(&servers.collect::<Vec<_>>());
}
