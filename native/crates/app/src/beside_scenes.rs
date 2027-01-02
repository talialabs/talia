//! Two servers side by side on the window: made-up data for its pictures.

use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;
use talia_native_client::layout_prefs::SidePanePlacement;
use talia_native_client::tabs::Where;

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
        beside_of(app, false, None, |app| {
            linked_scenes::running(app, false);
            if let Some(main) = app.main_mut() {
                to_tabs(main);
            }
        });
        // That scene has put "Reef" aside, whose threads are in the list: it is saved here too.
        app.machines.known.push(known("env-reef", "Reef"));
    }),
    ("two-servers-turns", |app| {
        both(app, |app| scenes::long(app, 40), |_| ());
    }),
];

pub(crate) fn known(id: &str, label: &str) -> Machine {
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
    let mut main = taken(app);
    let mut view = main.view.clone();
    view.connection = if away {
        Connection::Waiting {
            failures: 2,
            reason: "Connection refused (os error 111)".into(),
        }
    } else {
        Connection::Connected { failures: 0 }
    };
    main.show_at_once(view);
    main.offline_tick(now - 3_000);
    main.offline_tick(now);
    main
}

/// Takes the screen that a scene has filled as that of "Tower".
pub(crate) fn taken(app: &mut App) -> Box<Main> {
    let screen = std::mem::replace(&mut app.screen, Screen::Pairing(Box::default()));
    let Screen::Main(mut main) = screen else {
        unreachable!("a scene has a main screen");
    };
    main.environment = "Tower".into();
    let open = main.thread_id().unwrap_or_default().to_owned();
    main.count_tabs_from(100, &open);
    main
}

/// Both servers with the same scene and then the same done to each, "Desk" with the keyboard.
/// What it has in the side panel, which is of one thread alone, stands among its tabs. `then` comes
/// after "Tower" has its own tabs, so what it opens stays.
pub(crate) fn both(app: &mut App, scene: impl Fn(&mut App), then: impl Fn(&mut Main)) {
    scene(app);
    // A window that moves asks again for what it shows, so what is opened goes there at once.
    let then = |main: &mut Main| {
        to_tabs(main);
        main.change_layout(|prefs| prefs.side_pane_placement = SidePanePlacement::NewTab);
        then(main);
        main.change_layout(|prefs| prefs.side_pane_placement = SidePanePlacement::default());
    };
    let mut other = taken(app);
    then(&mut other);
    scene(app);
    if let Some(main) = app.main_mut() {
        then(main);
    }
    lay_out(app, other, None);
}

/// What is in the side panel stands among the tabs of its thread instead.
pub(crate) fn to_tabs(main: &mut Main) {
    let panel = main.layout().and_then(|layout| layout.panel());
    let tabs: Vec<_> = { panel.into_iter() }
        .flat_map(|panel| panel.tabs.iter().map(|tab| tab.id.clone()))
        .collect();
    if !tabs.is_empty() {
        main.move_windows(&tabs, Where::Tabs);
    }
}

/// "Desk" with the keyboard, right of it "Tower", and where one is named, a third that could not be
/// opened; then "Tower" is away.
fn beside(app: &mut App, dark: bool, closed: Option<&str>) {
    beside_of(app, dark, closed, |app| scenes::streaming(app, dark));
}

fn beside_of(app: &mut App, dark: bool, closed: Option<&str>, desk: impl FnOnce(&mut App)) {
    let other = tower(app, dark, closed.is_some());
    desk(app);
    lay_out(app, other, closed);
}

fn lay_out(app: &mut App, other: Box<Main>, closed: Option<&str>) {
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
