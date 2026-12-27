//! The buttons of the window's corner for the terminals and the side panel, pressed in every order.
//! A press changes what its button stands for and nothing else, the button looks on exactly when
//! that is in sight, and a second press gives back what was there. What is opened gets the
//! keyboard; what goes away gives it back to where it was, or leaves it where it is.

use rune::{Env, Key, Runtime};
use serde_json::json;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native::{host_with, scenes};
use talia_native_client::Store;
use talia_native_client::tabs::{Content, Where};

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

const STARTS: [&str; 9] = [
    "nothing",
    "empty",
    "diff",
    "diff, keyboard there",
    "terminal in panel",
    "terminal in panel, keyboard there",
    "terminal below",
    "terminal below, keyboard there",
    "both",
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
    if start == "empty" || start.starts_with("terminal in panel") {
        click(&mut runtime, "panel-toggle");
    }
    if start.starts_with("terminal in panel") {
        click(&mut runtime, "open:t");
    }
    if start.starts_with("diff") || start == "both" {
        open(&mut runtime, Surface::Diff);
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

/// [`WALK`], from each start.
fn walk(wide: f32, placement: &str, fill: bool, by_key: bool, starts: &[&str]) {
    let usual = placement == "new-column";
    for start in starts {
        let mut runtime = opened(wide, placement, start);
        if fill {
            if runtime.find("panel-fill").is_none() {
                continue;
            }
            click(&mut runtime, "panel-fill");
        }
        let mut seen = vec![sight(&runtime)];
        check(&[], &seen[0], "", usual);
        for (at, which) in WALK.chars().enumerate() {
            press(&mut runtime, which, by_key);
            let now = sight(&runtime);
            let presses = &WALK[..=at];
            let last = seen.last().expect("one before");
            println!("{wide} {placement} [{start}] {presses}: {last:?} -> {now:?}");
            check(&seen, &now, presses, usual);
            seen.push(now);
        }
    }
}

macro_rules! walks {
    ($($name:ident: $wide:literal $placement:literal $fill:literal $keys:literal $starts:expr;)*) => {$(
        #[test]
        fn $name() {
            walk($wide, $placement, $fill, $keys, $starts);
        }
    )*};
}

walks! {
    wide_below_buttons_0: 1360.0 "attached-below" false false &STARTS[0..=0];
    wide_below_buttons_1: 1360.0 "attached-below" false false &STARTS[1..=1];
    wide_below_buttons_2: 1360.0 "attached-below" false false &STARTS[2..=2];
    wide_below_buttons_3: 1360.0 "attached-below" false false &STARTS[3..=3];
    wide_below_buttons_4: 1360.0 "attached-below" false false &STARTS[4..=4];
    wide_below_buttons_5: 1360.0 "attached-below" false false &STARTS[5..=5];
    wide_below_buttons_6: 1360.0 "attached-below" false false &STARTS[6..=6];
    wide_below_buttons_7: 1360.0 "attached-below" false false &STARTS[7..=7];
    wide_below_buttons_8: 1360.0 "attached-below" false false &STARTS[8..=8];
    wide_below_keys_0: 1360.0 "attached-below" false true &STARTS[0..=0];
    wide_below_keys_1: 1360.0 "attached-below" false true &STARTS[1..=1];
    wide_below_keys_2: 1360.0 "attached-below" false true &STARTS[2..=2];
    wide_below_keys_3: 1360.0 "attached-below" false true &STARTS[3..=3];
    wide_below_keys_4: 1360.0 "attached-below" false true &STARTS[4..=4];
    wide_below_keys_5: 1360.0 "attached-below" false true &STARTS[5..=5];
    wide_below_keys_6: 1360.0 "attached-below" false true &STARTS[6..=6];
    wide_below_keys_7: 1360.0 "attached-below" false true &STARTS[7..=7];
    wide_below_keys_8: 1360.0 "attached-below" false true &STARTS[8..=8];
    wide_tab_buttons_0: 1360.0 "new-tab" false false &STARTS[0..=0];
    wide_tab_buttons_1: 1360.0 "new-tab" false false &STARTS[1..=1];
    wide_tab_buttons_2: 1360.0 "new-tab" false false &STARTS[2..=2];
    wide_tab_buttons_3: 1360.0 "new-tab" false false &STARTS[3..=3];
    wide_tab_buttons_4: 1360.0 "new-tab" false false &STARTS[4..=4];
    wide_tab_buttons_5: 1360.0 "new-tab" false false &STARTS[5..=5];
    wide_tab_buttons_6: 1360.0 "new-tab" false false &STARTS[6..=6];
    wide_tab_buttons_7: 1360.0 "new-tab" false false &STARTS[7..=7];
    wide_tab_buttons_8: 1360.0 "new-tab" false false &STARTS[8..=8];
    wide_tab_keys_0: 1360.0 "new-tab" false true &STARTS[0..=0];
    wide_tab_keys_1: 1360.0 "new-tab" false true &STARTS[1..=1];
    wide_tab_keys_2: 1360.0 "new-tab" false true &STARTS[2..=2];
    wide_tab_keys_3: 1360.0 "new-tab" false true &STARTS[3..=3];
    wide_tab_keys_4: 1360.0 "new-tab" false true &STARTS[4..=4];
    wide_tab_keys_5: 1360.0 "new-tab" false true &STARTS[5..=5];
    wide_tab_keys_6: 1360.0 "new-tab" false true &STARTS[6..=6];
    wide_tab_keys_7: 1360.0 "new-tab" false true &STARTS[7..=7];
    wide_tab_keys_8: 1360.0 "new-tab" false true &STARTS[8..=8];
    wide_column_buttons_0: 1360.0 "new-column" false false &STARTS[0..=0];
    wide_column_buttons_1: 1360.0 "new-column" false false &STARTS[1..=1];
    wide_column_buttons_2: 1360.0 "new-column" false false &STARTS[2..=2];
    wide_column_buttons_3: 1360.0 "new-column" false false &STARTS[3..=3];
    wide_column_buttons_4: 1360.0 "new-column" false false &STARTS[4..=4];
    wide_column_buttons_5: 1360.0 "new-column" false false &STARTS[5..=5];
    wide_column_buttons_6: 1360.0 "new-column" false false &STARTS[6..=6];
    wide_column_buttons_7: 1360.0 "new-column" false false &STARTS[7..=7];
    wide_column_buttons_8: 1360.0 "new-column" false false &STARTS[8..=8];
    wide_column_keys_0: 1360.0 "new-column" false true &STARTS[0..=0];
    wide_column_keys_1: 1360.0 "new-column" false true &STARTS[1..=1];
    wide_column_keys_2: 1360.0 "new-column" false true &STARTS[2..=2];
    wide_column_keys_3: 1360.0 "new-column" false true &STARTS[3..=3];
    wide_column_keys_4: 1360.0 "new-column" false true &STARTS[4..=4];
    wide_column_keys_5: 1360.0 "new-column" false true &STARTS[5..=5];
    wide_column_keys_6: 1360.0 "new-column" false true &STARTS[6..=6];
    wide_column_keys_7: 1360.0 "new-column" false true &STARTS[7..=7];
    wide_column_keys_8: 1360.0 "new-column" false true &STARTS[8..=8];
    middle_below_buttons_0: 900.0 "attached-below" false false &STARTS[0..=0];
    middle_below_buttons_1: 900.0 "attached-below" false false &STARTS[1..=1];
    middle_below_buttons_2: 900.0 "attached-below" false false &STARTS[2..=2];
    middle_below_buttons_3: 900.0 "attached-below" false false &STARTS[3..=3];
    middle_below_buttons_4: 900.0 "attached-below" false false &STARTS[4..=4];
    middle_below_buttons_5: 900.0 "attached-below" false false &STARTS[5..=5];
    middle_below_buttons_6: 900.0 "attached-below" false false &STARTS[6..=6];
    middle_below_buttons_7: 900.0 "attached-below" false false &STARTS[7..=7];
    middle_below_buttons_8: 900.0 "attached-below" false false &STARTS[8..=8];
    middle_below_keys_0: 900.0 "attached-below" false true &STARTS[0..=0];
    middle_below_keys_1: 900.0 "attached-below" false true &STARTS[1..=1];
    middle_below_keys_2: 900.0 "attached-below" false true &STARTS[2..=2];
    middle_below_keys_3: 900.0 "attached-below" false true &STARTS[3..=3];
    middle_below_keys_4: 900.0 "attached-below" false true &STARTS[4..=4];
    middle_below_keys_5: 900.0 "attached-below" false true &STARTS[5..=5];
    middle_below_keys_6: 900.0 "attached-below" false true &STARTS[6..=6];
    middle_below_keys_7: 900.0 "attached-below" false true &STARTS[7..=7];
    middle_below_keys_8: 900.0 "attached-below" false true &STARTS[8..=8];
    narrow_below_buttons_0: 700.0 "attached-below" false false &STARTS[0..=0];
    narrow_below_buttons_1: 700.0 "attached-below" false false &STARTS[1..=1];
    narrow_below_buttons_2: 700.0 "attached-below" false false &STARTS[2..=2];
    narrow_below_buttons_3: 700.0 "attached-below" false false &STARTS[3..=3];
    narrow_below_buttons_4: 700.0 "attached-below" false false &STARTS[4..=4];
    narrow_below_buttons_5: 700.0 "attached-below" false false &STARTS[5..=5];
    narrow_below_buttons_6: 700.0 "attached-below" false false &STARTS[6..=6];
    narrow_below_buttons_7: 700.0 "attached-below" false false &STARTS[7..=7];
    narrow_below_buttons_8: 700.0 "attached-below" false false &STARTS[8..=8];
    narrow_below_keys_0: 700.0 "attached-below" false true &STARTS[0..=0];
    narrow_below_keys_1: 700.0 "attached-below" false true &STARTS[1..=1];
    narrow_below_keys_2: 700.0 "attached-below" false true &STARTS[2..=2];
    narrow_below_keys_3: 700.0 "attached-below" false true &STARTS[3..=3];
    narrow_below_keys_4: 700.0 "attached-below" false true &STARTS[4..=4];
    narrow_below_keys_5: 700.0 "attached-below" false true &STARTS[5..=5];
    narrow_below_keys_6: 700.0 "attached-below" false true &STARTS[6..=6];
    narrow_below_keys_7: 700.0 "attached-below" false true &STARTS[7..=7];
    narrow_below_keys_8: 700.0 "attached-below" false true &STARTS[8..=8];
    narrow_tab_buttons_0: 700.0 "new-tab" false false &STARTS[0..=0];
    narrow_tab_buttons_1: 700.0 "new-tab" false false &STARTS[1..=1];
    narrow_tab_buttons_2: 700.0 "new-tab" false false &STARTS[2..=2];
    narrow_tab_buttons_3: 700.0 "new-tab" false false &STARTS[3..=3];
    narrow_tab_buttons_4: 700.0 "new-tab" false false &STARTS[4..=4];
    narrow_tab_buttons_5: 700.0 "new-tab" false false &STARTS[5..=5];
    narrow_tab_buttons_6: 700.0 "new-tab" false false &STARTS[6..=6];
    narrow_tab_buttons_7: 700.0 "new-tab" false false &STARTS[7..=7];
    narrow_tab_buttons_8: 700.0 "new-tab" false false &STARTS[8..=8];
    narrow_tab_keys_0: 700.0 "new-tab" false true &STARTS[0..=0];
    narrow_tab_keys_1: 700.0 "new-tab" false true &STARTS[1..=1];
    narrow_tab_keys_2: 700.0 "new-tab" false true &STARTS[2..=2];
    narrow_tab_keys_3: 700.0 "new-tab" false true &STARTS[3..=3];
    narrow_tab_keys_4: 700.0 "new-tab" false true &STARTS[4..=4];
    narrow_tab_keys_5: 700.0 "new-tab" false true &STARTS[5..=5];
    narrow_tab_keys_6: 700.0 "new-tab" false true &STARTS[6..=6];
    narrow_tab_keys_7: 700.0 "new-tab" false true &STARTS[7..=7];
    narrow_tab_keys_8: 700.0 "new-tab" false true &STARTS[8..=8];
    narrow_column_buttons_0: 700.0 "new-column" false false &STARTS[0..=0];
    narrow_column_buttons_1: 700.0 "new-column" false false &STARTS[1..=1];
    narrow_column_buttons_2: 700.0 "new-column" false false &STARTS[2..=2];
    narrow_column_buttons_3: 700.0 "new-column" false false &STARTS[3..=3];
    narrow_column_buttons_4: 700.0 "new-column" false false &STARTS[4..=4];
    narrow_column_buttons_5: 700.0 "new-column" false false &STARTS[5..=5];
    narrow_column_buttons_6: 700.0 "new-column" false false &STARTS[6..=6];
    narrow_column_buttons_7: 700.0 "new-column" false false &STARTS[7..=7];
    narrow_column_buttons_8: 700.0 "new-column" false false &STARTS[8..=8];
    narrow_column_keys_0: 700.0 "new-column" false true &STARTS[0..=0];
    narrow_column_keys_1: 700.0 "new-column" false true &STARTS[1..=1];
    narrow_column_keys_2: 700.0 "new-column" false true &STARTS[2..=2];
    narrow_column_keys_3: 700.0 "new-column" false true &STARTS[3..=3];
    narrow_column_keys_4: 700.0 "new-column" false true &STARTS[4..=4];
    narrow_column_keys_5: 700.0 "new-column" false true &STARTS[5..=5];
    narrow_column_keys_6: 700.0 "new-column" false true &STARTS[6..=6];
    narrow_column_keys_7: 700.0 "new-column" false true &STARTS[7..=7];
    narrow_column_keys_8: 700.0 "new-column" false true &STARTS[8..=8];
    filled_below_buttons_0: 1360.0 "attached-below" true false &STARTS[0..=0];
    filled_below_buttons_1: 1360.0 "attached-below" true false &STARTS[1..=1];
    filled_below_buttons_2: 1360.0 "attached-below" true false &STARTS[2..=2];
    filled_below_buttons_3: 1360.0 "attached-below" true false &STARTS[3..=3];
    filled_below_buttons_4: 1360.0 "attached-below" true false &STARTS[4..=4];
    filled_below_buttons_5: 1360.0 "attached-below" true false &STARTS[5..=5];
    filled_below_buttons_6: 1360.0 "attached-below" true false &STARTS[6..=6];
    filled_below_buttons_7: 1360.0 "attached-below" true false &STARTS[7..=7];
    filled_below_buttons_8: 1360.0 "attached-below" true false &STARTS[8..=8];
    filled_below_keys_0: 1360.0 "attached-below" true true &STARTS[0..=0];
    filled_below_keys_1: 1360.0 "attached-below" true true &STARTS[1..=1];
    filled_below_keys_2: 1360.0 "attached-below" true true &STARTS[2..=2];
    filled_below_keys_3: 1360.0 "attached-below" true true &STARTS[3..=3];
    filled_below_keys_4: 1360.0 "attached-below" true true &STARTS[4..=4];
    filled_below_keys_5: 1360.0 "attached-below" true true &STARTS[5..=5];
    filled_below_keys_6: 1360.0 "attached-below" true true &STARTS[6..=6];
    filled_below_keys_7: 1360.0 "attached-below" true true &STARTS[7..=7];
    filled_below_keys_8: 1360.0 "attached-below" true true &STARTS[8..=8];
    filled_tab_buttons_0: 1360.0 "new-tab" true false &STARTS[0..=0];
    filled_tab_buttons_1: 1360.0 "new-tab" true false &STARTS[1..=1];
    filled_tab_buttons_2: 1360.0 "new-tab" true false &STARTS[2..=2];
    filled_tab_buttons_3: 1360.0 "new-tab" true false &STARTS[3..=3];
    filled_tab_buttons_4: 1360.0 "new-tab" true false &STARTS[4..=4];
    filled_tab_buttons_5: 1360.0 "new-tab" true false &STARTS[5..=5];
    filled_tab_buttons_6: 1360.0 "new-tab" true false &STARTS[6..=6];
    filled_tab_buttons_7: 1360.0 "new-tab" true false &STARTS[7..=7];
    filled_tab_buttons_8: 1360.0 "new-tab" true false &STARTS[8..=8];
    filled_tab_keys_0: 1360.0 "new-tab" true true &STARTS[0..=0];
    filled_tab_keys_1: 1360.0 "new-tab" true true &STARTS[1..=1];
    filled_tab_keys_2: 1360.0 "new-tab" true true &STARTS[2..=2];
    filled_tab_keys_3: 1360.0 "new-tab" true true &STARTS[3..=3];
    filled_tab_keys_4: 1360.0 "new-tab" true true &STARTS[4..=4];
    filled_tab_keys_5: 1360.0 "new-tab" true true &STARTS[5..=5];
    filled_tab_keys_6: 1360.0 "new-tab" true true &STARTS[6..=6];
    filled_tab_keys_7: 1360.0 "new-tab" true true &STARTS[7..=7];
    filled_tab_keys_8: 1360.0 "new-tab" true true &STARTS[8..=8];
    filled_column_buttons_0: 1360.0 "new-column" true false &STARTS[0..=0];
    filled_column_buttons_1: 1360.0 "new-column" true false &STARTS[1..=1];
    filled_column_buttons_2: 1360.0 "new-column" true false &STARTS[2..=2];
    filled_column_buttons_3: 1360.0 "new-column" true false &STARTS[3..=3];
    filled_column_buttons_4: 1360.0 "new-column" true false &STARTS[4..=4];
    filled_column_buttons_5: 1360.0 "new-column" true false &STARTS[5..=5];
    filled_column_buttons_6: 1360.0 "new-column" true false &STARTS[6..=6];
    filled_column_buttons_7: 1360.0 "new-column" true false &STARTS[7..=7];
    filled_column_buttons_8: 1360.0 "new-column" true false &STARTS[8..=8];
    filled_column_keys_0: 1360.0 "new-column" true true &STARTS[0..=0];
    filled_column_keys_1: 1360.0 "new-column" true true &STARTS[1..=1];
    filled_column_keys_2: 1360.0 "new-column" true true &STARTS[2..=2];
    filled_column_keys_3: 1360.0 "new-column" true true &STARTS[3..=3];
    filled_column_keys_4: 1360.0 "new-column" true true &STARTS[4..=4];
    filled_column_keys_5: 1360.0 "new-column" true true &STARTS[5..=5];
    filled_column_keys_6: 1360.0 "new-column" true true &STARTS[6..=6];
    filled_column_keys_7: 1360.0 "new-column" true true &STARTS[7..=7];
    filled_column_keys_8: 1360.0 "new-column" true true &STARTS[8..=8];
    middle_filled_buttons_0: 900.0 "attached-below" true false &STARTS[0..=0];
    middle_filled_buttons_1: 900.0 "attached-below" true false &STARTS[1..=1];
    middle_filled_buttons_2: 900.0 "attached-below" true false &STARTS[2..=2];
    middle_filled_buttons_3: 900.0 "attached-below" true false &STARTS[3..=3];
    middle_filled_buttons_4: 900.0 "attached-below" true false &STARTS[4..=4];
    middle_filled_buttons_5: 900.0 "attached-below" true false &STARTS[5..=5];
    middle_filled_buttons_6: 900.0 "attached-below" true false &STARTS[6..=6];
    middle_filled_buttons_7: 900.0 "attached-below" true false &STARTS[7..=7];
    middle_filled_buttons_8: 900.0 "attached-below" true false &STARTS[8..=8];
    middle_filled_keys_0: 900.0 "attached-below" true true &STARTS[0..=0];
    middle_filled_keys_1: 900.0 "attached-below" true true &STARTS[1..=1];
    middle_filled_keys_2: 900.0 "attached-below" true true &STARTS[2..=2];
    middle_filled_keys_3: 900.0 "attached-below" true true &STARTS[3..=3];
    middle_filled_keys_4: 900.0 "attached-below" true true &STARTS[4..=4];
    middle_filled_keys_5: 900.0 "attached-below" true true &STARTS[5..=5];
    middle_filled_keys_6: 900.0 "attached-below" true true &STARTS[6..=6];
    middle_filled_keys_7: 900.0 "attached-below" true true &STARTS[7..=7];
    middle_filled_keys_8: 900.0 "attached-below" true true &STARTS[8..=8];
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
    let mut runtime = opened(
        1360.0,
        "attached-below",
        "terminal in panel, keyboard there",
    );
    assert_eq!(terminals(&runtime), [Where::Panel]);
    click(&mut runtime, "terminal-toggle");
    assert_eq!(terminals(&runtime), [Where::Below, Where::Panel]);
    assert!(sight(&runtime).terminal_on);
    click(&mut runtime, "terminal-toggle");
    click(&mut runtime, "terminal-toggle");
    assert_eq!(terminals(&runtime), [Where::Below, Where::Panel]);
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
    let layout = main_of(&runtime).layout().expect("tabs");
    let mut all = layout
        .tabs()
        .filter(|tab| name(&tab.content).starts_with("terminal:"));
    let first = all
        .find(|tab| tab.id != second)
        .expect("another")
        .id
        .clone();
    runtime.update(|app, _| app.main_mut().expect("main").show_tab(&first));
    settle(&mut runtime);
    for _ in 0..2 {
        click(&mut runtime, "terminal-toggle");
    }
    assert_eq!(tab(&runtime), first);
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
