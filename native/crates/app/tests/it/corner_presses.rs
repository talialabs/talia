//! The buttons of the window's corner for the terminals and the side panel, pressed in every order.
//! A press changes what its button stands for and nothing else, the button looks on exactly when
//! that is in sight, and a second press gives back what was there, the keyboard included.

use std::collections::BTreeMap;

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

const STARTS: [&str; 8] = [
    "nothing",
    "empty",
    "diff",
    "diff, keyboard there",
    "terminal in panel",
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
    match start {
        "empty" => click(&mut runtime, "panel-toggle"),
        "terminal in panel" => {
            click(&mut runtime, "panel-toggle");
            click(&mut runtime, "open:t");
        }
        _ => {}
    }
    if start.starts_with("diff") || start == "both" {
        open(&mut runtime, Surface::Diff);
    }
    if start.starts_with("terminal below") || start == "both" {
        runtime.update(|app, _| app.main_mut().expect("main").new_terminal());
        settle(&mut runtime);
    }
    let stays = start.ends_with("there") || start == "nothing";
    if !stays && runtime.find("message").is_some() && wide >= 768.0 {
        click(&mut runtime, "message");
    }
    if start == "nothing" {
        click(&mut runtime, "message");
    }
    runtime
}

fn press(runtime: &mut Runtime<App>, which: char, by_key: bool) {
    match (which, by_key) {
        ('T', true) => beside::command(runtime, Key::Command('j'), false),
        (_, true) => beside::toggle(runtime),
        ('T', false) => click(runtime, "terminal-toggle"),
        (_, false) => click(runtime, "panel-toggle"),
    }
}

/// Every order of four presses is in it.
const WALK: &str = "TTTTPTTPPTPTPPPPTTT";

/// What is wrong with the last press, by the states before it.
fn wrong(before: &[Sight], now: &Sight, presses: &str, usual: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    if now.terminal_on != now.terminal(usual) {
        let seen = now.terminal(usual);
        wrong.push(format!(
            "terminal button {} but in sight {seen}",
            now.terminal_on
        ));
    }
    if !usual && !now.terminal_on && now.terminal(true) {
        wrong.push("(2) terminal button off, a terminal in the panel".to_owned());
    }
    if now.panel_on != now.panel() {
        wrong.push(format!(
            "panel button {} but in sight {}",
            now.panel_on,
            now.panel()
        ));
    }
    let Some((last, which)) = before.last().zip(presses.chars().last()) else {
        return wrong;
    };
    let alone = now.panes.len() == 1 || last.panes.len() == 1;
    if which == 'T' {
        if last.terminal_on == now.terminal_on {
            wrong.push(format!("T left the terminal {}", now.terminal_on));
        }
        if last.panel() != now.panel() && !usual {
            wrong.push(format!("T made the panel {} alone={alone}", now.panel()));
        }
    } else {
        if last.panel_on == now.panel_on {
            wrong.push(format!("P left the panel {}", now.panel_on));
        }
        if last.terminal(usual) != now.terminal(usual) && !usual {
            let is = now.terminal(usual);
            wrong.push(format!("P made the terminal {is} alone={alone}"));
        }
    }
    let twice = presses.ends_with("TT") || presses.ends_with("PP");
    if twice && let Some(was) = before.iter().rev().nth(1) {
        let fronts = |sight: &Sight| -> Vec<(Where, String)> {
            let panes = sight.panes.iter();
            panes.map(|(at, _, front)| (*at, front.clone())).collect()
        };
        if fronts(was) != fronts(now) {
            wrong.push(format!("twice: {:?} -> {:?}", fronts(was), fronts(now)));
        } else if was.panes != now.panes {
            wrong.push("(3) twice: other tabs behind".to_owned());
        }
        if was.keyboard != now.keyboard {
            let short = |key: &str| key.chars().take(16).collect::<String>();
            let (was, now) = (short(&was.keyboard), short(&now.keyboard));
            wrong.push(format!("twice: keyboard {was} -> {now}"));
        }
    }
    wrong
}

/// [`WALK`], from each start, with the buttons and with the keys. By what was wrong: after which
/// presses first, and how often.
fn explore(
    wide: f32,
    placement: &str,
    fill: bool,
    starts: &[&str],
) -> BTreeMap<String, (String, usize)> {
    let usual = placement == "new-column";
    let mut found: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for start in starts {
        for by_key in [false, true] {
            let mut runtime = opened(wide, placement, start);
            if fill {
                if runtime.find("panel-fill").is_none() {
                    break;
                }
                click(&mut runtime, "panel-fill");
            }
            let mut seen = vec![sight(&runtime)];
            let way = if by_key { "keys" } else { "buttons" };
            let mut add = |presses: &str, wrong: Vec<String>| {
                for one in wrong {
                    let one = found.entry(format!("[{start}] {way}: {one}"));
                    let one = one.or_insert_with(|| (presses.to_owned(), 0));
                    one.1 += 1;
                }
            };
            add("", wrong(&[], &seen[0], "", usual));
            for (at, which) in WALK.chars().enumerate() {
                press(&mut runtime, which, by_key);
                let now = sight(&runtime);
                let presses = &WALK[..=at];
                add(presses, wrong(&seen, &now, presses, usual));
                seen.push(now);
            }
        }
    }
    found
}

macro_rules! explored {
    ($($name:ident $wide:literal $placement:literal $fill:literal $starts:expr;)*) => {$(
        #[test]
        fn $name() {
            let found = explore($wide, $placement, $fill, $starts);
            let lines = found.iter();
            let lines = lines.map(|(what, (when, times))| format!("{what} | {times}x, first {when}"));
            let lines: Vec<String> = lines.collect();
            assert!(found.is_empty(), "\n{}", lines.join("\n"));
        }
    )*};
}

explored! {
    wide_below_1 1360.0 "attached-below" false &STARTS[..4];
    wide_below_2 1360.0 "attached-below" false &STARTS[4..];
    wide_tab_1 1360.0 "new-tab" false &STARTS[..4];
    wide_tab_2 1360.0 "new-tab" false &STARTS[4..];
    wide_column_1 1360.0 "new-column" false &STARTS[..4];
    wide_column_2 1360.0 "new-column" false &STARTS[4..];
    middle_below_1 900.0 "attached-below" false &STARTS[..4];
    middle_below_2 900.0 "attached-below" false &STARTS[4..];
    narrow_below_1 700.0 "attached-below" false &STARTS[..4];
    narrow_below_2 700.0 "attached-below" false &STARTS[4..];
    narrow_tab_1 700.0 "new-tab" false &STARTS[..4];
    narrow_tab_2 700.0 "new-tab" false &STARTS[4..];
    narrow_column_1 700.0 "new-column" false &STARTS[..4];
    narrow_column_2 700.0 "new-column" false &STARTS[4..];
    filled_below_1 1360.0 "attached-below" true &STARTS[..4];
    filled_below_2 1360.0 "attached-below" true &STARTS[4..];
    filled_tab_1 1360.0 "new-tab" true &STARTS[..4];
    filled_tab_2 1360.0 "new-tab" true &STARTS[4..];
    filled_column_1 1360.0 "new-column" true &STARTS[..4];
    filled_column_2 1360.0 "new-column" true &STARTS[4..];
}
