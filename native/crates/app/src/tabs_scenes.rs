//! Tabs and split panes: several threads, terminals, diffs and pages at once, kept over a restart: made-up data for its pictures.

use std::collections::HashMap;
use std::sync::Arc;

use rune::PointerPress;
use talia_native_client::Beside;
use talia_native_client::tabs::Direction;

use crate::app::App;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("tabs", |app| tabs(app, false)),
    ("tabs-dark", |app| tabs(app, true)),
    ("new-tab", |app| new_tab(app, false)),
    ("new-tab-dark", |app| new_tab(app, true)),
    ("beside-approval", |app| beside(app, scenes::approval)),
    ("beside-question", |app| beside(app, scenes::question)),
    ("beside-streaming", |app| beside(app, scenes::streaming)),
    ("tab-menu", |app| {
        tabs(app, false);
        let now = app.now;
        let Some(main) = app.main_mut() else { return };
        let shown = main.tab_pane().and_then(|pane| pane.active.clone());
        if let Some(shown) = shown {
            main.open_tab_menu(&shown, PointerPress { x: 320.0, y: 30.0 }, now);
        }
    }),
];

/// Two threads whose tabs stay, a third that is only looked at, and the first one in front.
fn tabs(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_in_tab("t1");
    main.open_in_tab("t4");
    main.open_row("t3");
    main.open_row("t1");
}

/// Thread t1, which has the keyboard, and right of it t3 with what `right` shows.
fn beside(app: &mut App, right: fn(&mut App, bool)) {
    right(app, false);
    let thread = app.main().and_then(|main| main.view.thread.clone());
    scenes::tools(app, false);
    let (Some(main), Some(mut thread)) = (app.main_mut(), thread) else {
        return;
    };
    Arc::make_mut(&mut thread).id = "t3".to_owned();
    let beside = Beside {
        thread,
        changes: None,
        details: Arc::default(),
    };
    main.open_in_tab("t1");
    let left = main.pane();
    main.open_beside("t3", Direction::Right);
    main.focus_pane(left);
    let mut view = main.view.clone();
    view.beside = Arc::new(HashMap::from([("t3".to_owned(), beside)]));
    main.show_at_once(view);
}

fn new_tab(app: &mut App, dark: bool) {
    tabs(app, dark);
    if let Some(main) = app.main_mut() {
        main.new_tab();
    }
}
