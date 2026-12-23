//! The remaining entries of a thread's menu: new title, copying, a new thread on its branch: made-up
//! data for its pictures.

use std::sync::Arc;

use serde_json::json;

use crate::app::{App, Main};
use crate::scenes::{Scene, tools};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("title-menu", |app| menu(app, false)),
    ("title-menu-dark", |app| menu(app, true)),
    ("move-thread", |app| moving(app, false)),
    ("move-thread-dark", |app| moving(app, true)),
];

/// A server that offers everything, and the open thread as one that can be moved.
fn offered(app: &mut App, dark: bool) -> Option<&mut Main> {
    tools(app, dark);
    let main = app.main_mut()?;
    let mut config = main.server_config().value().clone();
    for name in [
        "threadTitleRegeneration",
        "threadAutoSettleOptOut",
        "threadWorkspaceMoves",
    ] {
        config["environment"]["capabilities"][name] = json!(true);
    }
    main.set_config(&config);
    main.origin = "http://127.0.0.1:3773".into();
    main.quotes.environment = "env-1".into();
    let mut shell = (*main.view.shell).clone();
    if let Some(row) = shell.threads.first_mut() {
        let row = Arc::make_mut(row);
        row.menu.movable = true;
        row.branch = Some("fix/fog-signal".into());
    }
    main.view.shell = Arc::new(shell);
    Some(main)
}

fn menu(app: &mut App, dark: bool) {
    let now = app.now;
    let Some(main) = offered(app, dark) else {
        return;
    };
    let shown = main.tab_pane().and_then(|pane| pane.active.clone());
    if let Some(tab) = shown {
        main.open_title_of_tab(&tab, now, 0.0);
    }
}

fn moving(app: &mut App, dark: bool) {
    if let Some(main) = offered(app, dark) {
        main.open_move("t1");
    }
}
