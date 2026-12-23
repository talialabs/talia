//! Settings › Layout: each choice is made, seen in the panes, and is there at the next start.

use rune::{Key, KeyEvent, Mods, Runtime};
use std::path::Path;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::app::settings::Page;
use talia_native_client::Store;
use talia_native_client::layout_prefs::{
    NewTabPosition, OpensOn, SidePanePlacement, TerminalPlacement,
};
use talia_native_client::layout_template::{PaneKind, Path as PanePath, Template};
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
    assert!(shown(&runtime)[0].is_some(), "it is in front");
    command(&mut runtime, 'b', true);
    assert_eq!(shown(&runtime), [None], "and away again");

    drop(runtime);
    let mut runtime = kept(&folder);
    let prefs = main_of(&runtime).layout_prefs();
    assert_eq!(prefs.side_pane_placement, SidePanePlacement::NewTab);
    command(&mut runtime, 'b', true);
    assert_eq!(columns(&runtime).len(), 1);
    assert!(shown(&runtime)[0].is_some());
}

#[test]
fn the_side_pane_opens_on_the_chosen_tab() {
    let home = Home::new();
    let folder = home.path().join("home");
    let mut runtime = kept(&folder);
    // "Files", though the thread has changes, which "Last used" shows first.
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
