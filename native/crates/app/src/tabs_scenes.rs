//! Tabs and split panes: several threads, terminals, diffs and pages at once, kept over a restart: made-up data for its pictures.

use rune::PointerPress;

use crate::app::App;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("tabs", |app| tabs(app, false)),
    ("tabs-dark", |app| tabs(app, true)),
    ("new-tab", |app| new_tab(app, false)),
    ("new-tab-dark", |app| new_tab(app, true)),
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

fn new_tab(app: &mut App, dark: bool) {
    tabs(app, dark);
    if let Some(main) = app.main_mut() {
        main.new_tab();
    }
}
