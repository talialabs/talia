//! The buttons of the window's corner for the terminals and the side panel, pressed in every order.
//! A press changes what its button stands for and nothing else, the button looks on exactly when
//! that is in sight, and a second press gives back what was there. What is opened gets the
//! keyboard; what goes away gives it back to where it was, or leaves it where it is.

use std::sync::Arc;

use rune::{Env, Key, Runtime};
use serde_json::json;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native::{host_with, scenes};
use talia_native_client::Store;
use talia_native_client::shell::ShellFold;
use talia_native_client::tabs::{Content, Where};
use talia_native_client::wire::ShellItem;

use crate::window::main_of;
use crate::{beside, settle};

/// What one sees: of each drawn pane where it stands, its tabs, and the one in front.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sight {
    panes: Vec<(Where, Vec<String>, String)>,
    /// The key of what has the keyboard.
    keyboard: String,
    terminal_on: bool,
    panel_on: bool,
}

fn name(content: &Content) -> String {
    match content {
        Content::Chat(_) => "chat".to_owned(),
        Content::Surface { surface, .. } => surface.clone(),
        content if content.is_launcher() => "empty".to_owned(),
        _ => "page".to_owned(),
    }
}

fn is_on(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    let mut there = elements.iter().filter(|one| !one.exiting);
    let button = there.find(|one| one.key.as_deref() == Some(key));
    button.and_then(|one| one.expanded).expect(key)
}

fn sight(runtime: &Runtime<App>) -> Sight {
    let main = main_of(runtime);
    let layout = main.layout().expect("tabs");
    let of = |main: &Main| {
        let pane = main.tab_pane()?;
        let shown = pane.shown()?;
        let tabs = pane.tabs.iter().map(|tab| name(&tab.content)).collect();
        Some((layout.stands(&shown.id)?, tabs, name(&shown.content)))
    };
    let columns = main.pane_columns();
    let panes = columns.iter().flat_map(|column| &column.panes);
    let panes = panes.filter_map(|(pane, _)| main.with_pane(*pane, of).flatten());
    let elements = runtime.elements();
    let focused = elements.iter().find(|one| one.focused);
    Sight {
        panes: panes.collect(),
        keyboard: focused.map_or_else(String::new, |one| one.key.clone().unwrap_or_default()),
        terminal_on: is_on(runtime, "terminal-toggle"),
        panel_on: is_on(runtime, "panel-toggle"),
    }
}

impl Sight {
    fn shows(&self, of: impl Fn(Where, &str) -> bool) -> bool {
        self.panes.iter().any(|(at, _, front)| of(*at, front))
    }

    fn panel(&self) -> bool {
        self.shows(|at, _| at == Where::Panel)
    }

    /// `usual`: the terminals belong to the side panel.
    fn terminal(&self, usual: bool) -> bool {
        self.shows(|at, front| front.starts_with("terminal:") && (usual || at != Where::Panel))
    }
}

const STARTS: [&str; 11] = [
    "nothing",
    "empty",
    "diff",
    "diff, keyboard there",
    "terminal in panel",
    "terminal in panel, keyboard there",
    "terminal below",
    "terminal below, keyboard there",
    "both",
    "put away, its tab in front, keyboard there",
    "diff over the chat, terminal in panel, keyboard there",
];

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn opened(wide: f32, placement: &str, start: &str) -> Runtime<App> {
    let host = host_with(Store::new(crate::scene_folder()), || scenes::NOW);
    let mut runtime = host.headless_runtime((wide, 860.0), Env::new(false, 1.0));
    let mut all = scenes::ALL.iter();
    let (_, fill) = all.find(|(one, _)| *one == "tools").expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    main.keep_preference("layout", json!({"terminalPlacement": placement}));
    settle(&mut runtime);
    let open = |runtime: &mut Runtime<App>, surface: Surface| {
        runtime.update(|app, _| app.main_mut().expect("main").open_surface(surface));
        settle(runtime);
    };
    if start.starts_with("diff") || start == "both" {
        open(&mut runtime, Surface::Diff);
    }
    if start.starts_with("diff over the chat") {
        runtime.update(|app, _| beside::panel_to_tabs(app.main_mut().expect("main")));
        settle(&mut runtime);
    }
    if start == "empty" || start.contains("terminal in panel") {
        click(&mut runtime, "panel-toggle");
    }
    if start.contains("terminal in panel") {
        click(&mut runtime, "open:t");
    }
    if start.starts_with("put away") {
        click(&mut runtime, "terminal-toggle");
        click(&mut runtime, "terminal-toggle");
        let tab = {
            let layout = main_of(&runtime).layout().expect("tabs");
            let mut all = layout.tabs();
            let tab = all.find(|tab| name(&tab.content).starts_with("terminal:"));
            tab.expect("its tab").id.clone()
        };
        runtime.update(|app, _| app.main_mut().expect("main").show_tab(&tab));
        settle(&mut runtime);
    }
    if start.starts_with("terminal below") || start == "both" {
        runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
        settle(&mut runtime);
    }
    // In a narrow window the pane that was opened is the only one that is drawn.
    if !start.ends_with("there") && runtime.find("message").is_some() {
        click(&mut runtime, "message");
    }
    runtime
}

/// Off a Mac the key of the side panel is the shell's while a terminal has the keyboard.
fn press(runtime: &mut Runtime<App>, which: char, by_key: bool) {
    let shell = !cfg!(target_os = "macos") && sight(runtime).keyboard.starts_with("screen:");
    match (which, by_key) {
        ('T', true) => beside::command(runtime, Key::Command('j'), false),
        ('P', true) if !shell => beside::toggle(runtime),
        ('T', _) => click(runtime, "terminal-toggle"),
        _ => click(runtime, "panel-toggle"),
    }
}

/// Every order of four presses is in it.
const WALK: &str = "TTTTPTTPPTPTPPPPTTT";

/// Checks the last press by the states before it. `usual`: the terminals belong to the side panel.
fn check(before: &[Sight], now: &Sight, presses: &str, usual: bool) {
    assert_eq!(now.terminal_on, now.terminal(usual), "the terminal button");
    assert_eq!(now.panel_on, now.panel(), "the button of the side panel");
    let Some((last, which)) = before.last().zip(presses.chars().last()) else {
        return;
    };
    // One pane at a time, or one that fills the window: what is behind it comes or goes with it.
    let alone = now.panes.len() == 1 || last.panes.len() == 1;
    let (was, is) = (
        (last.terminal_on, last.panel_on),
        (now.terminal_on, now.panel_on),
    );
    let (turned, other) = if which == 'T' {
        (was.0 != is.0, was.1 == is.1)
    } else {
        (was.1 != is.1, was.0 == is.0)
    };
    assert!(turned, "the button does what it stands for");
    assert!(other || alone || usual, "and nothing else");
    let went = if which == 'T' { was.0 } else { was.1 };
    if went && last.keyboard == "input" {
        assert_eq!(now.keyboard, "input", "the words go on in the message");
    }
    let Some(first) = before.iter().rev().nth(1) else {
        return;
    };
    if !presses.ends_with("TT") && !presses.ends_with("PP") {
        return;
    }
    let fronts = |sight: &Sight| -> Vec<(Where, String)> {
        let panes = sight.panes.iter();
        panes.map(|(at, _, front)| (*at, front.clone())).collect()
    };
    // A terminal of the side panel takes the place of the empty tab there.
    let empty = first.shows(|at, front| at == Where::Panel && front == "empty");
    if !(usual && which == 'T' && empty) {
        assert_eq!(
            fronts(first),
            fronts(now),
            "a second press gives back what was there"
        );
        if went && !first.keyboard.is_empty() {
            assert_eq!(first.keyboard, now.keyboard, "the keyboard too");
        }
    }
}

/// [`WALK`], by the buttons or by their keys.
fn walk(wide: f32, placement: &str, fill: bool, by_key: bool, start: &str) {
    let usual = placement == "new-column";
    let mut runtime = opened(wide, placement, start);
    if fill {
        if runtime.find("panel-fill").is_none() {
            return;
        }
        click(&mut runtime, "panel-fill");
    }
    let mut seen = vec![sight(&runtime)];
    check(&[], &seen[0], "", usual);
    for (at, which) in WALK.char_indices() {
        press(&mut runtime, which, by_key);
        let now = sight(&runtime);
        let presses = &WALK[..=at];
        let last = seen.last().expect("one before");
        println!("{wide} {placement} {fill} {by_key} [{start}] {presses}: {last:?} -> {now:?}");
        check(&seen, &now, presses, usual);
        seen.push(now);
    }
}

/// From each of [`STARTS`]; all that break are named.
fn walk_all(wide: f32, placement: &str, fill: bool) {
    let mut broken = Vec::new();
    for start in STARTS {
        for by_key in [false, true] {
            // The keys do what the buttons do: these two have each pane, and the keyboard in one.
            if by_key && !["terminal in panel, keyboard there", "both"].contains(&start) {
                continue;
            }
            let done = std::panic::catch_unwind(|| walk(wide, placement, fill, by_key, start));
            if done.is_err() {
                broken.push((start, by_key));
            }
        }
    }
    assert!(broken.is_empty(), "{broken:?}");
}

macro_rules! walks {
    ($($name:ident: $wide:literal $placement:literal $fill:literal;)*) => {$(
        #[test]
        fn $name() {
            walk_all($wide, $placement, $fill);
        }
    )*};
}

walks! {
    below_in_a_wide_window: 1360.0 "attached-below" false;
    below_in_a_smaller_window: 900.0 "attached-below" false;
    below_in_a_window_for_one_pane: 700.0 "attached-below" false;
    below_behind_a_pane_that_fills_the_window: 1360.0 "attached-below" true;
    in_a_tab_in_a_wide_window: 1360.0 "new-tab" false;
    in_a_tab_in_a_window_for_one_pane: 700.0 "new-tab" false;
    in_a_tab_behind_a_pane_that_fills_the_window: 1360.0 "new-tab" true;
    in_the_side_panel_in_a_wide_window: 1360.0 "new-column" false;
    in_the_side_panel_in_a_window_for_one_pane: 700.0 "new-column" false;
    in_the_side_panel_that_fills_the_window: 1360.0 "new-column" true;
}
/// The terminals of the open thread, by where they stand.
fn terminals(runtime: &Runtime<App>) -> Vec<Where> {
    let layout = main_of(runtime).layout().expect("tabs");
    let tabs = layout
        .tabs()
        .filter(|tab| name(&tab.content).starts_with("terminal:"));
    tabs.filter_map(|tab| layout.stands(&tab.id)).collect()
}

/// Beside a terminal of the side panel with the keyboard each press opened one more shell there.
#[test]
fn the_button_opens_one_terminal_below_and_none_in_the_side_panel() {
    for start in [
        "terminal in panel, keyboard there",
        "diff over the chat, terminal in panel, keyboard there",
    ] {
        let mut runtime = opened(1360.0, "attached-below", start);
        assert_eq!(terminals(&runtime), [Where::Panel], "{start}");
        click(&mut runtime, "terminal-toggle");
        assert_eq!(terminals(&runtime), [Where::Below, Where::Panel], "{start}");
        assert!(sight(&runtime).terminal_on);
        click(&mut runtime, "terminal-toggle");
        click(&mut runtime, "terminal-toggle");
        assert_eq!(terminals(&runtime), [Where::Below, Where::Panel], "{start}");
    }
}

/// One that was put away is a tab: in front there it is put away by the button too, and comes below
/// the conversation from behind it once the person has been elsewhere.
#[test]
fn the_button_puts_away_a_terminal_that_is_in_front_as_a_tab() {
    let start = "put away, its tab in front, keyboard there";
    let mut runtime = opened(1360.0, "attached-below", start);
    assert!(sight(&runtime).terminal_on);
    click(&mut runtime, "terminal-toggle");
    assert!(!sight(&runtime).terminal_on);
    runtime.update(|app, _| app.main_mut().expect("main").open_surface(Surface::Diff));
    settle(&mut runtime);
    click(&mut runtime, "terminal-toggle");
    assert_eq!(terminals(&runtime), [Where::Below]);

    // A new one brings it along below, also right after that press.
    let mut runtime = opened(1360.0, "attached-below", start);
    click(&mut runtime, "terminal-toggle");
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    assert_eq!(terminals(&runtime), [Where::Below, Where::Below]);
}

/// Of several terminals the one that was in front is in front again.
#[test]
fn the_terminal_that_was_in_front_comes_back_in_front() {
    let mut runtime = opened(1360.0, "attached-below", "terminal below");
    runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
    settle(&mut runtime);
    let tab = |runtime: &Runtime<App>| {
        let layout = main_of(runtime).layout().expect("tabs");
        let mut shown = layout.visible();
        let front = shown.find(|tab| name(&tab.content).starts_with("terminal:"));
        front.expect("a terminal").id.clone()
    };
    let second = tab(&runtime);
    let first = {
        let layout = main_of(&runtime).layout().expect("tabs");
        let mut all = layout
            .tabs()
            .filter(|tab| name(&tab.content).starts_with("terminal:"));
        let other = all.find(|tab| tab.id != second);
        other.expect("another").id.clone()
    };
    runtime.update(|app, _| app.main_mut().expect("main").show_tab(&first));
    settle(&mut runtime);
    for _ in 0..2 {
        click(&mut runtime, "terminal-toggle");
    }
    assert_eq!(tab(&runtime), first);
}

/// What the terminals were opened from fills the window: they have the keyboard, not the message
/// that comes into sight with them.
#[test]
fn a_terminal_beside_a_pane_that_filled_the_window_has_the_keyboard() {
    let mut runtime = opened(1360.0, "attached-below", "empty");
    click(&mut runtime, "panel-fill");
    assert!(runtime.find("message").is_none());
    click(&mut runtime, "terminal-toggle");
    assert!(runtime.find("message").is_some());
    let now = sight(&runtime);
    assert!(now.keyboard.starts_with("screen:"), "{now:?}");
}

/// Once the person has gone somewhere else, the way back is not that of an earlier press.
#[test]
fn the_keyboard_does_not_go_back_to_where_the_person_has_left() {
    let mut runtime = opened(1360.0, "attached-below", "diff, keyboard there");
    click(&mut runtime, "terminal-toggle");
    let screen = sight(&runtime).keyboard;
    click(&mut runtime, "message");
    click(&mut runtime, &screen);
    assert_eq!(sight(&runtime).keyboard, screen);
    click(&mut runtime, "terminal-toggle");
    assert_eq!(sight(&runtime).keyboard, "input");
}

/// Both panes come and go in the time that is chosen for the panels.
#[test]
fn both_buttons_move_their_pane_in_the_chosen_time() {
    let place = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let field = elements
            .iter()
            .find(|one| one.key.as_deref() == Some("message"));
        field.expect("the message field").rect
    };
    let apart = |one: [f32; 4], other: [f32; 4]| {
        let each = one
            .iter()
            .zip(other)
            .map(|(one, other)| (one - other).abs());
        each.fold(0.0, f32::max)
    };
    for key in ["terminal-toggle", "panel-toggle"] {
        for (time, at_once) in [(0, true), (400, false)] {
            let mut runtime = opened(1360.0, "attached-below", "nothing");
            runtime
                .state
                .set_look("panelAnimationDurationMs", json!(time));
            settle(&mut runtime);
            for way in ["opens", "closes"] {
                runtime.click(key);
                runtime.update(|_, _| ());
                runtime.frame(crate::FRAME);
                let first = place(&runtime);
                settle(&mut runtime);
                let off = apart(first, place(&runtime));
                assert_eq!(off < 0.5, at_once, "{key} {way} in {time}: {off}");
            }
        }
    }
}

/// Of two threads beside each other the buttons mean the one that is worked in, also while it is
/// its empty side panel that has the keyboard.
#[test]
fn beside_two_threads_the_buttons_are_of_the_one_that_is_worked_in() {
    let mut runtime = crate::scene("beside-streaming");
    let main = main_of(&runtime);
    let of = |main: &Main| main.thread_id().map(str::to_owned);
    let panes = main.panes().into_iter();
    let threads: Vec<String> = panes
        .filter_map(|pane| main.with_pane(pane, of).flatten())
        .collect();
    assert_eq!(threads.len(), 2, "{threads:?}");
    for thread in &threads {
        runtime.update(|app, _| app.main_mut().expect("main").open_thread(thread));
        settle(&mut runtime);
        assert!(!is_on(&runtime, "terminal-toggle"), "the other's");
        assert!(!is_on(&runtime, "panel-toggle"), "the other's");
        click(&mut runtime, "panel-toggle");
        click(&mut runtime, "terminal-toggle");
        assert!(is_on(&runtime, "terminal-toggle"));
        assert!(is_on(&runtime, "panel-toggle"));
        assert_eq!(main_of(&runtime).thread_id(), Some(thread.as_str()));
    }
    assert_eq!(terminals(&runtime), [Where::Below, Where::Below]);
}

/// Of a thread whose folder is not known the button for the terminals is off. That it says so
/// only with the pointer over it is not enough: it is read aloud.
#[test]
fn why_there_is_no_terminal_is_read_aloud_at_its_button() {
    let mut runtime = crate::scene("tools");
    let said = |runtime: &mut Runtime<App>| {
        let nodes = runtime.accessibility_tree().nodes;
        let mut all = nodes.iter().map(|(_, node)| node);
        let found = all.find(|node| node.label() == Some("Toggle terminal drawer"));
        let said = found.expect("the button").description().unwrap_or_default();
        said.to_owned()
    };
    assert!(!said(&mut runtime).contains("unavailable"));
    let at = "2026-03-01T10:00:00Z";
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": ""}],
        "threads": [{
            "id": "t1", "projectId": "p1", "title": "Fog signal starts too late",
            "status": "completed",
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "interactionMode": "default",
            "createdAt": at, "updatedAt": at,
        }],
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value::<ShellItem>(item).expect("a snapshot"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        view.shell = Arc::new(fold.view());
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(said(&mut runtime), "Terminal drawer is unavailable");
}
