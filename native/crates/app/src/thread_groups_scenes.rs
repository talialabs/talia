//! Groups of threads: made-up data for their pictures.

use std::sync::Arc;

use rune::PointerPress;
use serde_json::json;
use talia_native_client::thread_groups::{Group, Member};

use crate::app::App;
use crate::app::thread_groups::{Asks, Grouping};
use crate::app::threads::menu::Submenu;
use crate::scenes::{self, Scene};
use crate::settings_scenes;

/// The made-up threads with groups on: two of them in "Lamps", one in "Harbour".
pub(crate) fn grouped(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    let Some(main) = app.main_mut() else { return };
    let mut config = settings_scenes::config(46);
    config["settings"]["threadGroupsEnabled"] = json!(true);
    main.set_config(&config);
    let mut shell = (*main.view.shell).clone();
    for row in &mut shell.threads {
        let group = match row.id.as_str() {
            "t2" | "t3" => ("g-lamps", "Lamps"),
            "t5" => ("g-harbour", "Harbour"),
            _ => continue,
        };
        Arc::make_mut(row).group = Some(Arc::new(Member::sample(group.0, group.1)));
    }
    main.view.shell = Arc::new(shell);
}

fn menu(app: &mut App, dark: bool) {
    grouped(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_row_menu("t3", PointerPress { x: 90.0, y: 180.0 }, scenes::NOW);
        main.show_submenu(Submenu::Organize, true);
    }
}

fn add(app: &mut App, dark: bool) {
    grouped(app, dark);
    app.ask_group(Asks::Add(vec![Grouping {
        server: "".into(),
        thread: "t1".to_owned(),
        was: None,
    }]));
}

/// `icon`: the group has one of its own, which can be removed.
fn edit(app: &mut App, dark: bool, icon: bool) {
    grouped(app, dark);
    app.ask_group(Asks::Rename(Group {
        id: "g-lamps".to_owned(),
        name: "Lamps".to_owned(),
        icon: icon.then(|| json!({"kind": "lucide", "name": "kanban", "color": "rose"})),
    }));
}

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("thread-groups", |app| grouped(app, false)),
    ("thread-groups-dark", |app| grouped(app, true)),
    ("thread-group-menu", |app| menu(app, false)),
    ("thread-group-menu-dark", |app| menu(app, true)),
    ("thread-group-add", |app| add(app, false)),
    ("thread-group-add-dark", |app| add(app, true)),
    ("thread-group-edit", |app| edit(app, false, false)),
    ("thread-group-edit-dark", |app| edit(app, true, false)),
    ("thread-group-icon", |app| edit(app, false, true)),
    ("thread-group-icon-dark", |app| edit(app, true, true)),
];
