//! Tabs and split panes: several threads, terminals, diffs and pages at once, kept over a restart: made-up data for its pictures.

use std::collections::HashMap;
use std::sync::Arc;

use rune::PointerPress;
use talia_native_client::Beside;
use talia_native_client::layout_prefs::SidePanePlacement;
use talia_native_client::tabs::{Direction, Where};

use crate::app::App;
use crate::app::pages::Page;
use crate::events_scenes;
use crate::issues_scenes;
use crate::link_scenes;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("tabs", |app| tabs(app, false)),
    ("tabs-dark", |app| tabs(app, true)),
    ("many-tabs", |app| many(app, false)),
    ("many-tabs-dark", |app| many(app, true)),
    ("new-tab", |app| new_tab(app, false)),
    ("new-tab-dark", |app| new_tab(app, true)),
    ("tabs-and-panel", |app| both(app, false)),
    ("tabs-and-panel-dark", |app| both(app, true)),
    ("panel-new-tab", |app| {
        both(app, false);
        if let Some(main) = app.main_mut() {
            main.focus_side_tab();
            main.add_tab();
        }
    }),
    ("beside-approval", |app| {
        beside(app, false, scenes::approval, None);
    }),
    ("beside-new-tab", |app| {
        beside(app, false, scenes::streaming, None);
        let Some(main) = app.main_mut() else { return };
        main.new_pane(Direction::Down);
    }),
    ("beside-question", |app| {
        beside(app, false, scenes::question, None);
    }),
    ("beside-warnings", |app| {
        beside(
            app,
            false,
            events_scenes::running,
            Some(events_scenes::running),
        );
    }),
    ("beside-streaming", |app| {
        beside(app, false, scenes::streaming, None);
    }),
    ("beside-streaming-dark", |app| {
        beside(app, true, scenes::streaming, None);
    }),
    ("beside-cards", |app| {
        beside(app, false, link_scenes::beside, None);
    }),
    ("beside-two", |app| {
        beside(app, false, scenes::approval, Some(scenes::streaming));
    }),
    ("beside-issues", |app| issues(app, false)),
    ("beside-issues-dark", |app| issues(app, true)),
    ("tab-menu", |app| {
        tabs(app, false);
        let now = app.now;
        let Some(main) = app.main_mut() else { return };
        let shown = main.tab_pane().and_then(|pane| pane.active.clone());
        if let Some(shown) = shown {
            main.open_tab_menu(&shown, PointerPress { x: 320.0, y: 30.0 }, now);
        }
    }),
    ("tab-menu-file", |app| file_menu(app, false)),
    ("tab-menu-file-dark", |app| file_menu(app, true)),
];

/// The menu of a file's tab, the file only looked at, beside its thread.
fn file_menu(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let now = app.now;
    let Some(main) = app.main_mut() else { return };
    main.open_project_file("src/wick.rs", None, false);
    main.open_project_file("src/lamp.rs", None, true);
    let shown = main.tab_pane().and_then(|pane| pane.active.clone());
    if let Some(shown) = shown {
        main.open_tab_menu(&shown, PointerPress { x: 960.0, y: 30.0 }, now);
    }
}

/// A thread with the diff and a file among its tabs, and its conversation in front.
fn tabs(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_row("t1");
    main.open_diff();
    main.open_project_file("src/lamp.rs", None, true);
    let panel = main.layout().and_then(|layout| layout.panel());
    let tabs = panel.map(|panel| panel.tabs.iter().map(|tab| tab.id.clone()).collect());
    let tabs: Vec<String> = tabs.unwrap_or_default();
    main.move_windows(&tabs, Where::Tabs);
    main.open_row("t1");
}

/// The same with another file in the side panel: both at once.
fn both(app: &mut App, dark: bool) {
    tabs(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_project_file("src/wick.rs", None, true);
}

/// A thread with ten files among its tabs beside another, the last one shown.
fn many(app: &mut App, dark: bool) {
    beside(app, dark, scenes::streaming, None);
    let Some(main) = app.main_mut() else { return };
    let left = main.pane();
    if let Some(other) = main.panes().into_iter().find(|pane| *pane != left) {
        main.focus_pane(other);
    }
    main.change_layout(|prefs| prefs.side_pane_placement = SidePanePlacement::NewTab);
    for number in 1..=9 {
        main.open_project_file(&format!("src/harbour/lamp_{number}.rs"), None, false);
    }
}

pub(crate) type Other = fn(&mut App, bool);

/// Thread t1, which has the keyboard, right of it t3 with what one scene shows, and below that t4
/// with what another does.
pub(crate) fn beside(app: &mut App, dark: bool, right: Other, below: Option<Other>) {
    let mut shown = HashMap::new();
    for (id, scene) in [("t3", Some(right)), ("t4", below)] {
        let Some(scene) = scene else { continue };
        scene(app, dark);
        let thread = app.main().and_then(|main| main.view.thread.clone());
        let Some(mut thread) = thread else { return };
        Arc::make_mut(&mut thread).id = id.to_owned();
        let one = Beside {
            thread,
            changes: None,
            no_repository: false,
            details: Arc::default(),
        };
        shown.insert(id.to_owned(), one);
    }
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_row("t1");
    let left = main.pane();
    main.open_beside("t3", Direction::Right);
    if below.is_some() {
        main.open_beside("t4", Direction::Down);
    }
    main.focus_pane(left);
    let mut view = main.view.clone();
    view.beside = Arc::new(shown);
    main.show_at_once(view);
}

/// The issues left, and right of them a thread that has the keyboard.
fn issues(app: &mut App, dark: bool) {
    beside(app, dark, scenes::streaming, None);
    let Some(main) = app.main_mut() else { return };
    main.open_page(Page::Issues);
    let rows = issues_scenes::listing(vec![issues_scenes::detail()]);
    issues_scenes::answer(main, "issues.list", Ok(rows));
    let page = main.pane();
    if let Some(other) = main.panes().into_iter().find(|pane| *pane != page) {
        main.focus_pane(other);
    }
}

fn new_tab(app: &mut App, dark: bool) {
    tabs(app, dark);
    if let Some(main) = app.main_mut() {
        main.new_tab();
    }
}
