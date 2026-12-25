//! Settings › Layout: each choice is made, seen in the panes, and is there at the next start.

use rune::{Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use std::path::Path;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native_client::Store;
use talia_native_client::layout_prefs::{
    NewTabPosition, OpensOn, SidePanePlacement, TerminalPlacement,
};
use talia_native_client::layout_template::{Drop, PaneKind, Path as PanePath, Template};
use talia_native_client::tabs::Direction;
use talia_native_testing::Home;

use crate::window::main_of;
use crate::{scene, settle};

/// A scene that keeps the choices of this device in `folder`: opened twice, it is a restart.
fn kept(folder: &Path) -> Runtime<App> {
    let mut runtime = scene("tools");
    let store = Store::in_home(folder);
    runtime.update(|app, _| app.main_mut().expect("main").load_preferences(store));
    settle(&mut runtime);
    runtime
}

/// ⌘ on a Mac and Ctrl elsewhere, with a letter; `alt` as well.
fn command(runtime: &mut Runtime<App>, letter: char, alt: bool) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        alt,
        ..Mods::default()
    };
    let key = Key::Command(letter);
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn page(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.main_mut().expect("main").open_settings(Page::Layout));
    settle(runtime);
}

fn close(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(runtime);
}

/// Chooses on the page, by the row and the place of the choice in its list.
fn choose(runtime: &mut Runtime<App>, row: &str, at: usize) {
    page(runtime);
    click(runtime, &format!("set-{row}-trigger"));
    click(runtime, &format!("set-{row}-option-{at}"));
    close(runtime);
}

/// The columns of the window, each with the heights of its panes.
fn columns(runtime: &Runtime<App>) -> Vec<Vec<f32>> {
    let columns = main_of(runtime).pane_columns().into_iter();
    columns
        .map(|column| column.panes.iter().map(|pane| pane.1).collect())
        .collect()
}

/// What each pane shows instead of a conversation.
fn shown(runtime: &Runtime<App>) -> Vec<Option<Surface>> {
    let main = main_of(runtime);
    let panes = main.panes().into_iter();
    panes
        .filter_map(|pane| {
            main.with_pane(pane, |main| main.held().map(|held| held.surface.clone()))
        })
        .collect()
}

fn terminals(runtime: &Runtime<App>) -> Vec<bool> {
    let terminal = |one: &Option<Surface>| matches!(one, Some(Surface::Terminal(_)));
    shown(runtime).iter().map(terminal).collect()
}

fn close_to(got: f32, expected: f64) -> bool {
    (f64::from(got) - expected).abs() < 0.001
}

#[test]
fn the_terminal_opens_where_the_page_says_and_still_does_after_a_restart() {
    let home = Home::new();
    let folder = home.path().join("home");
    let mut runtime = kept(&folder);
    // As the web app draws it first: below the chat, 36 of the column.
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [false, true]);
    assert!(
        close_to(columns(&runtime)[0][1], 0.36),
        "{:?}",
        columns(&runtime)
    );
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [false]);

    choose(&mut runtime, "layout-terminal-placement", 1);
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [true], "a tab in the chat's pane");
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [false], "and behind the chat again");

    drop(runtime);
    let mut runtime = kept(&folder);
    let prefs = main_of(&runtime).layout_prefs();
    assert_eq!(prefs.terminal_placement, TerminalPlacement::NewTab);
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [true]);
    command(&mut runtime, 'j', false);

    choose(&mut runtime, "layout-terminal-placement", 2);
    command(&mut runtime, 'j', false);
    assert_eq!(columns(&runtime).len(), 2, "a column of its own");
    assert_eq!(terminals(&runtime), [false, true]);
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [false]);

    // The arrow leads back.
    page(&mut runtime);
    click(&mut runtime, "reset-layout-terminal-placement");
    close(&mut runtime);
    command(&mut runtime, 'j', false);
    assert_eq!(columns(&runtime).len(), 1);
    assert_eq!(terminals(&runtime), [false, true]);
}

#[test]
fn the_side_pane_opens_where_the_page_says() {
    let home = Home::new();
    let folder = home.path().join("home");
    let mut runtime = kept(&folder);
    command(&mut runtime, 'b', true);
    assert_eq!(columns(&runtime).len(), 2, "beside the chat");
    command(&mut runtime, 'b', true);
    assert_eq!(columns(&runtime).len(), 1);

    choose(&mut runtime, "layout-side-pane-placement", 1);
    command(&mut runtime, 'b', true);
    assert_eq!(columns(&runtime).len(), 1, "a tab, not a column");
    assert!(runtime.find("open:t").is_some(), "it is in front");
    command(&mut runtime, 'b', true);
    assert!(runtime.find("open:t").is_none(), "and away again");

    drop(runtime);
    let mut runtime = kept(&folder);
    let prefs = main_of(&runtime).layout_prefs();
    assert_eq!(prefs.side_pane_placement, SidePanePlacement::NewTab);
    command(&mut runtime, 'b', true);
    assert_eq!(columns(&runtime).len(), 1);
    assert!(runtime.find("open:t").is_some());
}

#[test]
fn the_side_pane_opens_on_the_chosen_tab() {
    let home = Home::new();
    let folder = home.path().join("home");
    let mut runtime = kept(&folder);
    choose(&mut runtime, "layout-side-pane-opens-on", 2);
    command(&mut runtime, 'b', true);
    assert_eq!(shown(&runtime), [None, Some(Surface::Files)]);
    drop(runtime);
    let runtime = kept(&folder);
    let prefs = main_of(&runtime).layout_prefs();
    assert_eq!(prefs.side_pane_opens_on, OpensOn::Files);
}

#[test]
fn a_new_tab_goes_where_the_page_says() {
    let home = Home::new();
    let folder = home.path().join("home");
    let mut runtime = kept(&folder);
    choose(&mut runtime, "layout-new-tab-position", 1);
    let titles = |runtime: &Runtime<App>| {
        let pane = main_of(runtime).tab_pane().expect("a pane");
        pane.tabs
            .iter()
            .map(|tab| tab.id.clone())
            .collect::<Vec<_>>()
    };
    command(&mut runtime, 't', false);
    command(&mut runtime, 't', false);
    let before = titles(&runtime);
    // From the first tab, a new one still goes to the end.
    let first = before[0].clone();
    runtime.update(|app, _| app.main_mut().expect("main").show_tab(&first));
    settle(&mut runtime);
    command(&mut runtime, 't', false);
    let after = titles(&runtime);
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(after[..before.len()], before[..]);
    drop(runtime);
    let runtime = kept(&folder);
    let prefs = main_of(&runtime).layout_prefs();
    assert_eq!(prefs.new_tab_position, NewTabPosition::End);
}

#[test]
fn a_drawn_size_is_the_size_and_forgets_what_was_dragged() {
    let home = Home::new();
    let folder = home.path().join("home");
    let mut runtime = kept(&folder);
    let half = Template::default().with_share(PanePath { column: 0, pane: 1 }, 0.5);
    let drawn = half.clone();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.change_layout(|prefs| prefs.template = drawn);
    });
    settle(&mut runtime);
    command(&mut runtime, 'j', false);
    assert!(
        close_to(columns(&runtime)[0][1], 0.5),
        "{:?}",
        columns(&runtime)
    );
    command(&mut runtime, 'j', false);
    drop(runtime);
    let mut runtime = kept(&folder);
    assert_eq!(main_of(&runtime).layout_prefs().template, half);
    command(&mut runtime, 'j', false);
    assert!(
        close_to(columns(&runtime)[0][1], 0.5),
        "{:?}",
        columns(&runtime)
    );
}

/// The panes as they are drawn: by column, each with its kind.
fn drawn(runtime: &Runtime<App>) -> Vec<Vec<PaneKind>> {
    let template = main_of(runtime).layout_prefs().template;
    let columns = template.columns.iter();
    columns
        .map(|column| column.panes.iter().map(|pane| pane.kind).collect())
        .collect()
}

#[test]
fn the_picture_of_the_panes_is_edited_taken_back_and_kept() {
    use PaneKind::{Chat, Diff, Files, Terminal};
    let home = Home::new();
    let folder = home.path();
    let mut runtime = kept(folder);
    page(&mut runtime);
    assert_eq!(drawn(&runtime), [vec![Chat, Terminal]]);

    // A chip pressed adds its pane on the right.
    click(&mut runtime, "layout-chip-diff");
    assert_eq!(drawn(&runtime), [vec![Chat, Terminal], vec![Diff]]);
    // A pane is chosen and made another kind, then split.
    click(&mut runtime, "layout-pane-1-0");
    click(&mut runtime, "layout-kind-files");
    assert_eq!(drawn(&runtime), [vec![Chat, Terminal], vec![Files]]);
    click(&mut runtime, "layout-split-down");
    assert_eq!(drawn(&runtime), [vec![Chat, Terminal], vec![Files, Files]]);

    // The line between two panes moves with the arrow keys.
    let first = size_of(PanePath { column: 0, pane: 0 });
    let before = first(&runtime);
    runtime.update(|app, _| app.main_mut().expect("main").nudge_divider(0, -0.05));
    settle(&mut runtime);
    assert!(first(&runtime) < before);
    click(&mut runtime, "layout-undo");
    assert!((first(&runtime) - before).abs() < 0.001);

    // It is there at the next start.
    drop(runtime);
    let mut runtime = kept(folder);
    assert_eq!(drawn(&runtime), [vec![Chat, Terminal], vec![Files, Files]]);
    page(&mut runtime);
    click(&mut runtime, "layout-pane-1-1");
    click(&mut runtime, "layout-remove");
    assert_eq!(drawn(&runtime), [vec![Chat, Terminal], vec![Files]]);
    click(&mut runtime, "layout-reset");
    assert_eq!(drawn(&runtime), [vec![Chat, Terminal]]);
    assert_eq!(
        main_of(&runtime).layout_prefs().template,
        Template::default()
    );
}

/// The share of a pane in its column.
fn size_of(path: PanePath) -> impl Fn(&Runtime<App>) -> f64 {
    move |runtime| {
        let template = main_of(runtime).layout_prefs().template;
        template.pane(path).expect("the pane").size
    }
}

/// Where the element of this key is drawn.
fn rect(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(key));
    found.map(|one| one.rect)
}

/// A point of an element, by its share of the width and the height.
fn point(runtime: &Runtime<App>, key: &str, across: f32, down: f32) -> [f32; 2] {
    let [x, y, w, h] = rect(runtime, key).unwrap_or_else(|| panic!("no {key}"));
    [x + w * across, y + h * down]
}

/// Pressed and moved as a hand does it, the button still held.
fn hold(runtime: &mut Runtime<App>, from: [f32; 2], to: [f32; 2]) {
    runtime.pointer_move(from[0], from[1]);
    runtime.pointer_down(from[0], from[1]);
    settle(runtime);
    let middle = [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0];
    for [x, y] in [middle, to] {
        runtime.pointer_move(x, y);
        settle(runtime);
    }
}

fn let_go(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn escape(runtime: &mut Runtime<App>) {
    for pressed in [true, false] {
        runtime.physical_input(PhysicalInput::Key {
            key: PhysicalKeyCode::Escape,
            mods: Mods::default(),
            pressed,
            repeat: false,
            text: None,
            consumed_mods: Mods::default(),
        });
    }
    settle(runtime);
}

#[test]
fn a_line_of_the_picture_is_dragged_and_a_chip_let_go_in_a_pane() {
    let home = Home::new();
    let folder = home.path();
    let mut runtime = kept(folder);
    page(&mut runtime);
    let first = size_of(PanePath { column: 0, pane: 0 });
    let before = first(&runtime);

    // The line between chat and terminal, taken and moved up.
    let from = point(&runtime, "layout-divider-0", 0.5, 0.5);
    let to = [from[0], from[1] - 50.0];
    hold(&mut runtime, from, to);
    assert!(rect(&runtime, "layout-readout").is_some());
    assert!((first(&runtime) - before).abs() < 0.001, "kept when let go");
    let_go(&mut runtime, to);
    let after = first(&runtime);
    assert!(after < before - 0.1, "{before} {after}");
    assert!(rect(&runtime, "layout-readout").is_none());

    // A chip let go at the left side of the terminal splits it.
    let dragged = main_of(&runtime).layout_prefs().template;
    let from = point(&runtime, "layout-chip-files", 0.5, 0.5);
    let to = point(&runtime, "layout-pane-0-1", 0.2, 0.5);
    hold(&mut runtime, from, to);
    let said = rect(&runtime, "layout-drop");
    assert!(said.is_some(), "where it would go is shown");
    let_go(&mut runtime, to);
    let at = Drop::Split(PanePath { column: 0, pane: 1 }, Direction::Left);
    let expected = dragged.dropped(at, PaneKind::Files);
    assert_eq!(main_of(&runtime).layout_prefs().template, expected);

    drop(runtime);
    let runtime = kept(folder);
    assert_eq!(main_of(&runtime).layout_prefs().template, expected);
}

#[test]
fn escape_gives_up_a_drag_of_the_picture() {
    let home = Home::new();
    let mut runtime = kept(home.path());
    page(&mut runtime);

    let from = point(&runtime, "layout-divider-0", 0.5, 0.5);
    let to = [from[0], from[1] - 50.0];
    hold(&mut runtime, from, to);
    assert!(rect(&runtime, "layout-readout").is_some());
    escape(&mut runtime);
    assert!(rect(&runtime, "layout-readout").is_none());
    let_go(&mut runtime, to);
    assert_eq!(
        main_of(&runtime).layout_prefs().template,
        Template::default()
    );

    let from = point(&runtime, "layout-chip-files", 0.5, 0.5);
    let to = point(&runtime, "layout-pane-0-1", 0.2, 0.5);
    hold(&mut runtime, from, to);
    assert!(rect(&runtime, "layout-drop").is_some());
    escape(&mut runtime);
    assert!(rect(&runtime, "layout-drop").is_none());
    let_go(&mut runtime, to);
    assert_eq!(
        main_of(&runtime).layout_prefs().template,
        Template::default()
    );
    assert!(
        rect(&runtime, "layout-pane-0-1").is_some(),
        "the page stays"
    );
}

#[test]
fn the_terminals_of_a_hidden_side_panel_come_up_at_once() {
    let home = Home::new();
    let mut runtime = kept(&home.path().join("home"));
    choose(&mut runtime, "layout-terminal-placement", 2);
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [false, true]);
    click(&mut runtime, "panel-toggle");
    assert_eq!(terminals(&runtime), [false]);
    command(&mut runtime, 'j', false);
    assert_eq!(terminals(&runtime), [false, true]);
}
