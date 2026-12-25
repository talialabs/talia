//! Arranging tabs and panes with the mouse: made-up data for its pictures.

use talia_native_client::tabs::{Direction, Drop};

use crate::app::carry::Edge;
use crate::app::{App, Main};
use crate::scenes::{self, Scene};
use crate::tabs_scenes::beside;

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("drag-columns", |app| columns(app, false)),
    ("drag-columns-dark", |app| columns(app, true)),
    ("drag-edge", |app| {
        columns(app, false);
        let Some(main) = app.main_mut() else { return };
        if let Some(column) = main.pane_columns().first() {
            main.step_edge(&Edge::Column(column.id.clone()), true);
        }
    }),
    ("drag-side", |app| side(app, false)),
    ("drag-side-dark", |app| side(app, true)),
    ("drag-tabs", |app| tab_over_pane(app, false)),
    ("drag-tabs-dark", |app| tab_over_pane(app, true)),
];

/// Two files of the side panel held over the tabs of their thread.
fn tab_over_pane(app: &mut App, dark: bool) {
    beside(app, dark, scenes::approval, Some(scenes::streaming));
    let Some(main) = app.main_mut() else { return };
    main.open_project_file("src/wick.rs", None, true);
    main.open_project_file("src/lamp.rs", None, true);
    let all = tabs(main);
    let [first, second, ..] = &*all else { return };
    main.pick_tab(first, false);
    main.carry_tab(second);
    if let Some(pane) = place_of(main, "t1") {
        let index = Some(1);
        main.hold_over([460.0, 24.0], Drop::Into { pane, index });
    }
}

/// Three threads in columns beside each other.
fn columns(app: &mut App, dark: bool) {
    beside(app, dark, scenes::approval, Some(scenes::streaming));
    let Some(main) = app.main_mut() else { return };
    let Some([first, last]) = main
        .pane_of("t1")
        .zip(main.pane_of("t4"))
        .map(<[_; 2]>::from)
    else {
        return;
    };
    main.focus_pane(last);
    main.lay_out("layout.pullRight");
    main.focus_pane(first);
}

/// A thread of the list held over the lower half of another.
fn side(app: &mut App, dark: bool) {
    beside(app, dark, scenes::approval, None);
    let Some(main) = app.main_mut() else { return };
    main.carry_thread("t5");
    if let Some(pane) = place_of(main, "t3") {
        let side = Direction::Down;
        main.hold_over([1000.0, 560.0], Drop::Side { pane, side });
    }
}

fn tabs(main: &Main) -> Vec<String> {
    let tabs = main.tab_pane().map(|pane| &pane.tabs);
    { tabs.into_iter().flatten() }
        .map(|tab| tab.id.clone())
        .collect()
}

fn place_of(main: &Main, thread: &str) -> Option<String> {
    let pane = main.pane_ref(main.pane_of(thread)?)?;
    Some(pane.place().to_owned())
}
