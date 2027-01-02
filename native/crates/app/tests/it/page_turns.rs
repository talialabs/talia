//! Another page stands at once in its pane, whichever way led to it. Every step here is a real
//! press or key: what comes without one lands at once by itself.

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::scenes;
use talia_native_client::Store;
use talia_native_client::tabs::{Content, Tab};

use crate::beside::panel_to_tabs;
use crate::keyboard::primary;
use crate::palette::chord;
use crate::panes::{both, main_mut};
use crate::two_servers::keyboard_to;
use crate::window::main_of;
use crate::{FRAME, enter_text, scene, settle, take_the_current};

/// What is still leaving in the panes and in what stands beside or over them.
fn half(runtime: &Runtime<App>) -> Vec<String> {
    let parts = ["main-column", "details-column", "settings", "usage"];
    { runtime.elements().into_iter() }
        .filter(|one| one.exiting && one.path.split('/').any(|part| parts.contains(&part)))
        .map(|one| one.path)
        .collect()
}

/// This part of the conversation goes on fading under what is not there yet.
fn fades(runtime: &mut Runtime<App>, part: &str, way: &str) {
    runtime.frame(FRAME);
    let going = half(runtime);
    assert!(
        going.iter().any(|path| path.contains(part)),
        "{way}: {going:?}"
    );
    settle(runtime);
}

fn has_keyboard(runtime: &Runtime<App>) -> String {
    let mut all = runtime.elements().into_iter();
    let held = all.find(|one| one.focused && !one.exiting);
    held.map_or_else(String::new, |one| one.path)
}

/// The key of a tab in the pane with the keyboard.
fn tab(runtime: &Runtime<App>, index: usize) -> String {
    let pane = main_of(runtime).tab_pane().expect("a pane");
    format!("thread-tab:{}", pane.tabs[index].id)
}

/// The key of the tab with this surface.
fn tab_of(runtime: &Runtime<App>, surface: &Surface) -> String {
    let tabs = &main_of(runtime).tab_pane().expect("a pane").tabs;
    let is_it = |tab: &Tab| matches!(&tab.content, Content::Surface { surface: id, .. } if *id == surface.id());
    let index = tabs.iter().position(is_it);
    tab(runtime, index.expect("its tab"))
}

fn seen(runtime: &Runtime<App>, end: &str) -> f32 {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| !one.exiting && one.path.ends_with(end));
    found.unwrap_or_else(|| panic!("no {end}")).opacity
}

/// The first picture after a press is the last one of `end`.
fn stands(runtime: &mut Runtime<App>, end: &str, way: &str) {
    runtime.frame(FRAME);
    assert_eq!(half(runtime), Vec::<String>::new(), "{way}");
    let first = seen(runtime, end);
    settle(runtime);
    let last = seen(runtime, end);
    assert!((first - last).abs() < 0.001, "{way}: {first} of {last}");
}

/// The digits go from a question while another page has the keyboard. Its words keep their lines.
#[test]
fn a_question_keeps_its_height_under_another_page() {
    let mut runtime = crate::scene_in("question", (400.0, 860.0), || scenes::NOW);
    let high = |runtime: &Runtime<App>| {
        let all = runtime.elements().into_iter();
        let mut cards = all.filter(|one| !one.exiting && one.path.ends_with("/question"));
        cards.next().expect("the question").rect
    };
    // With the list open its pane is 140 points wide.
    runtime.click("show-sidebar");
    settle(&mut runtime);
    let before = high(&runtime);
    assert!(before[2] < 200.0, "{before:?}");
    runtime.click("open-settings");
    settle(&mut runtime);
    assert_eq!(high(&runtime), before, "under the settings");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(high(&runtime), before, "after them");
}

/// A new thread is open, and t1 has its conversation in memory.
fn on_a_new_thread(shown: &str) -> Runtime<App> {
    let mut runtime = scene(shown);
    runtime.click("new-thread");
    take_the_current(&mut runtime);
    assert!(main_of(&runtime).new_draft().is_some());
    runtime
}

#[test]
fn a_thread_in_memory_stands_at_once() {
    for shown in ["light", "dark"] {
        let mut runtime = on_a_new_thread(shown);
        runtime.click("t1/card");
        stands(&mut runtime, "/rows", "the list");
        assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    }
}

/// With the keyboard on another control, and with a question that is open.
#[test]
fn a_thread_stands_at_once_and_has_the_keyboard() {
    for shown in ["light", "question"] {
        let mut runtime = on_a_new_thread(shown);
        runtime.key(KeyEvent::from(Key::Tab));
        settle(&mut runtime);
        let held = has_keyboard(&runtime);
        assert!(!held.contains("/message/"), "{shown}: {held:?}");
        runtime.click("t1/card");
        stands(&mut runtime, "/rows", shown);
        assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
        if shown == "light" {
            let held = has_keyboard(&runtime);
            assert!(held.contains("/message/"), "{held:?}");
        }
    }
}

/// What a thread asks stands in the pill with its words, and is no empty box first.
#[test]
fn what_a_thread_asks_stands_at_once_with_it() {
    for shown in ["approval", "approval-dark", "question"] {
        let mut runtime = on_a_new_thread(shown);
        runtime.click("t1/card");
        lands(&mut runtime, shown);
        let all = places(&runtime);
        let asks = |one: &&Part| one.0.contains("/pill:") && one.0.contains("/pill-more/");
        assert!(all.iter().any(|one| asks(&one)), "{shown}");
    }
}

/// In the first frame of a narrow window the sidebar still stands beside the thread. The pill is made
/// for the room it has in each frame, and does not grow out of that of the one before.
#[test]
fn the_pill_of_a_narrow_window_is_whole_from_the_second_frame_on() {
    for shown in ["handoff-card", "approval"] {
        let folder = crate::scene_folder();
        let host = crate::host_with(Store::new(folder), || scenes::NOW);
        let mut runtime = host.headless_runtime((400.0, 860.0), Env::new(false, 1.0));
        let scene = scenes::ALL.iter().find(|(name, _)| *name == shown);
        let (_, fill) = scene.expect("a scene");
        fill(&mut runtime.state);
        let pill = main_of(&runtime).pill_key();
        let mut rects = Vec::new();
        for _ in 0..20 {
            runtime.update(|_, _| ());
            runtime.frame(FRAME);
            let all = runtime.elements().into_iter();
            let mut found = all.filter(|one| one.key.as_deref() == Some(pill.as_str()));
            rects.push(found.next().map(|one| one.rect[2..].to_vec()));
        }
        let last = rects.last().expect("a frame");
        assert!(last.is_some(), "{shown}");
        assert!(
            rects[1..].iter().all(|one| one == last),
            "{shown}: {rects:?}"
        );
    }
}

/// Send is in the place of Stop with the first letter, and Stop in that of Send without one.
#[test]
fn send_and_stop_never_lie_over_each_other() {
    let mut runtime = scene("queue");
    runtime.click("message");
    settle(&mut runtime);
    let there = |runtime: &Runtime<App>| {
        { runtime.elements().into_iter() }
            .filter(|one| matches!(one.key.as_deref(), Some("send" | "stop")))
            .map(|one| (one.key.unwrap_or_default(), one.opacity))
            .collect::<Vec<_>>()
    };
    assert_eq!(there(&runtime), [("stop".to_owned(), 1.0)]);
    for (key, name) in [(Key::Text("a".into()), "send"), (Key::Backspace, "stop")] {
        runtime.key(KeyEvent::from(key));
        runtime.frame(FRAME);
        assert_eq!(there(&runtime), [(name.to_owned(), 1.0)]);
        settle(&mut runtime);
    }
}

/// The side panel changes with its thread, in the same press.
#[test]
fn a_thread_stands_at_once_beside_a_panel_that_changes_too() {
    let mut runtime = scene("tabs-and-panel");
    let main = main_mut(&mut runtime);
    main.open_row("t3");
    main.open_project_file("src/lamp.rs", None, true);
    main.open_row("t3");
    settle(&mut runtime);
    let panes = main_of(&runtime).panes().len();
    assert_eq!(panes, 2);
    runtime.click("t1/card");
    runtime.frame(FRAME);
    let main = main_of(&runtime);
    assert_eq!((main.thread_id(), main.panes().len()), (Some("t1"), panes));
    let pane = main.pane_of("t1").and_then(|pane| main.pane_ref(pane));
    let place = format!("pane:{}", pane.expect("its pane").place());
    let going = half(&runtime);
    let here = |path: &&String| path.split('/').any(|part| part == place);
    assert_eq!(going.iter().find(here), None);
}

/// Its first time there may be nothing in it yet, and again after it was closed. Rune draws the way
/// back to the conversation twice, as it does a new thread by its key and one provider: these are
/// red where the page is noted while drawing.
#[test]
fn a_tab_that_was_shown_stands_at_once_until_it_is_closed() {
    let mut runtime = scene("tabs");
    let main = main_mut(&mut runtime);
    main.open_surface(Surface::Subagents);
    panel_to_tabs(main);
    main.open_row("t1");
    settle(&mut runtime);
    let (talk, agents) = (tab(&runtime, 0), tab_of(&runtime, &Surface::Subagents));
    runtime.click(&agents);
    fades(&mut runtime, "composer", "the first time");
    runtime.click(&talk);
    stands(&mut runtime, "/rows", "the conversation");
    runtime.click(&agents);
    runtime.frame(FRAME);
    assert_eq!(half(&runtime), Vec::<String>::new(), "again");
    settle(&mut runtime);
    let press = |runtime: &mut Runtime<App>, letter, shift| {
        let mods = Mods { shift, ..primary() };
        let key = Key::Command(letter);
        runtime.key(KeyEvent { key, mods });
    };
    press(&mut runtime, 'w', false);
    settle(&mut runtime);
    runtime.click(&tab(&runtime, 0));
    settle(&mut runtime);
    press(&mut runtime, 't', true);
    fades(&mut runtime, "composer", "after it was closed");
    assert!(main_of(&runtime).held().is_some(), "it is back");
}

/// They say "Loading..." themselves until their server has answered.
#[test]
fn the_changes_and_a_file_stand_at_once_the_first_time_too() {
    for surface in [Surface::Diff, Surface::File("src/lamp.rs".into())] {
        let mut runtime = scene("tabs");
        let tab = tab_of(&runtime, &surface);
        runtime.click(&tab);
        runtime.frame(FRAME);
        let held = main_of(&runtime).held().map(|held| held.surface.clone());
        assert_eq!(held.as_ref(), Some(&surface));
        assert_eq!(half(&runtime), Vec::<String>::new(), "{surface:?}");
    }
}

/// Where everything in the panes and beside them stands, and how much of it is seen. Three things
/// come later, each in its own place: the marks beside a long conversation and the button over tabs that
/// do not all fit, which have to know how it was laid out, and a terminal's cursor. What has no size is
/// not seen: the details that went leave their place so for one picture (`PageTurns::details`). Nor
/// is a row above or under the part of a conversation in sight: the list draws those ahead.
fn places(runtime: &Runtime<App>) -> Vec<Part> {
    let parts = ["main-column", "details-column"];
    let later = ["/overview", "/tabs-before", "/tabs-after", "/cursor"];
    let all = runtime.elements();
    let lists: Vec<_> = { all.iter().filter(|one| one.path.ends_with("/timeline")) }
        .map(|one| (format!("{}/rows/", one.path), one.rect))
        .collect();
    let in_sight = |path: &str, [_, top, _, height]: [f32; 4]| {
        let list = lists.iter().find(|(rows, _)| path.starts_with(rows));
        list.is_none_or(|(_, seen)| top + height > seen[1] && top < seen[1] + seen[3])
    };
    { all.into_iter() }
        .filter(|one| !one.exiting && one.path.split('/').any(|part| parts.contains(&part)))
        .filter(|one| !later.iter().any(|part| one.path.contains(part)))
        .filter(|one| one.rect[2] > 0.0 && one.rect[3] > 0.0)
        .filter(|one| in_sight(&one.path, one.rect))
        .map(|one| (one.path, one.rect, one.opacity))
        .collect()
}

/// Its path, its place and how much of it is seen.
type Part = (String, [f32; 4], f32);

fn same_parts(first: &[Part], last: &[Part], way: &str) {
    let paths = |all: &[Part]| all.iter().map(|one| one.0.clone()).collect::<Vec<_>>();
    let (was, is) = (paths(first), paths(last));
    let gone: Vec<_> = was.iter().filter(|path| !is.contains(path)).collect();
    let new: Vec<_> = is.iter().filter(|path| !was.contains(path)).collect();
    assert!(gone.is_empty() && new.is_empty(), "{way}: {gone:?} {new:?}");
    assert_eq!(was.len(), is.len(), "{way}");
}

/// Words that say something loads stand in their place at once and are seen a moment later
/// (`talia_native_parts::wait`).
const WAIT: [&str; 5] = [
    "/diff-loading",
    "/files-loading",
    "/file-loading",
    "/attachment-loading",
    "/side-loading",
];

/// The first picture after it is the last one: nothing slides, and nothing fades in or out but the
/// words that [`WAIT`].
fn lands(runtime: &mut Runtime<App>, way: &str) {
    runtime.frame(FRAME);
    assert_eq!(half(runtime), Vec::<String>::new(), "{way}");
    let first = places(runtime);
    settle(runtime);
    let last = places(runtime);
    same_parts(&first, &last, way);
    for (one, other) in first.iter().zip(&last) {
        let apart = one.1.iter().zip(other.1).map(|(a, b)| (a - b).abs());
        let waits = WAIT.iter().any(|key| one.0.contains(key));
        let same = one.0 == other.0 && (waits || (one.2 - other.2).abs() < 0.001);
        assert!(
            same && apart.fold(0.0, f32::max) < 0.5,
            "{way}: {one:?} {other:?}"
        );
    }
}

/// The details lie under the usage as under the settings: the conversation does not get their room
/// meanwhile, and does not slide back beside them.
#[test]
fn what_the_usage_covered_stands_at_once_when_it_closes() {
    for (shown, size) in [
        ("light", (1440.0, 900.0)),
        ("dark", (1100.0, 800.0)),
        ("light", (400.0, 800.0)),
    ] {
        let mut runtime = crate::scene_in(shown, size, || scenes::NOW);
        let before = places(&runtime);
        for cross in [true, false] {
            let way = format!("{shown} {size:?} {cross}");
            let open = |app: &mut App, tx: &mut rune::Tx| {
                let main = app.main_mut().expect("the main screen");
                assert!(main.run_command("usage.open", 0, tx));
            };
            runtime.update(open);
            settle(&mut runtime);
            assert!(main_of(&runtime).covers_panes(), "{way}");
            // Its key does nothing that nobody sees.
            assert!(!main_mut(&mut runtime).toggle_card(), "{way}");
            if cross {
                runtime.click("close-usage");
            } else {
                runtime.key(KeyEvent::from(Key::Escape));
            }
            lands(&mut runtime, &way);
            assert!(!main_of(&runtime).covers_panes(), "{way}");
            same_parts(&before, &places(&runtime), &way);
        }
    }
}

/// By a key, by a button and by what an answer leads to, in a wide window and in a narrow one.
#[test]
fn a_side_panel_opens_and_closes_at_once() {
    let press = |runtime: &mut Runtime<App>, letter| {
        let (key, mods) = (Key::Command(letter), primary());
        runtime.key(KeyEvent { key, mods });
    };
    // In the narrow window it takes the place of the conversation.
    let beside = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let holds = |pane| main.with_pane(pane, |main| main.held().is_some()) == Some(true);
        main.panes().into_iter().filter(|pane| holds(*pane)).count()
    };
    for (shown, size) in [
        ("light", (1440.0, 900.0)),
        ("dark", (1100.0, 800.0)),
        ("light", (400.0, 800.0)),
    ] {
        let mut runtime = crate::scene_in(shown, size, || scenes::NOW);
        let before = places(&runtime);
        for letter in ['d', 'j'] {
            for (way, there) in [("opens", 1), ("closes", 0)] {
                press(&mut runtime, letter);
                lands(&mut runtime, &format!("{letter} {way} in {size:?}"));
                assert_eq!(beside(&runtime), there, "{letter} {way} in {size:?}");
            }
            // All is as it was before. A terminal that was put away stays a tab behind the
            // conversation.
            if letter == 'd' {
                same_parts(&before, &places(&runtime), &format!("{shown} in {size:?}"));
            }
        }
    }
    let mut runtime = crate::scene_in("light", (1440.0, 900.0), || scenes::NOW);
    for key in ["panel-toggle", "terminal-toggle"] {
        for way in ["opens", "closes"] {
            runtime.click(key);
            lands(&mut runtime, &format!("{key} {way}"));
        }
    }
    // Without the focus that the keys and the buttons move.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_surface(Surface::File("src/signal.rs".into()));
    });
    lands(&mut runtime, "a file");
}

/// The keys of `layout.moveRight` and of what else is under the same ones.
fn lays_out(runtime: &mut Runtime<App>, key: Key, arrow: bool) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        alt: true,
        ctrl: arrow || !mac,
        shift: arrow && !mac,
        ..primary()
    };
    runtime.key(KeyEvent { key, mods });
}

/// The same panes in another order, or as wide as another key makes them.
#[test]
fn panes_change_their_places_and_sizes_at_once() {
    let mut runtime = scene("beside-streaming");
    let order = |runtime: &Runtime<App>| {
        let columns = main_of(runtime).pane_columns();
        columns
            .iter()
            .map(|column| (column.panes[0].0, column.width))
            .collect::<Vec<_>>()
    };
    let (left, right) = both(&runtime);
    let before = order(&runtime);
    assert_eq!((before[0].0, before[1].0), (left, right));
    lays_out(&mut runtime, Key::Right, true);
    lands(&mut runtime, "moved right");
    let moved = order(&runtime);
    assert_eq!((moved[0].0, moved[1].0), (right, left));
    lays_out(&mut runtime, Key::Left, true);
    lands(&mut runtime, "moved left");
    assert_eq!(order(&runtime)[0].0, left);
    for _ in 0..3 {
        let was = order(&runtime)[0].1;
        lays_out(&mut runtime, Key::Command('r'), false);
        lands(&mut runtime, "another width");
        let is = order(&runtime)[0].1;
        assert!((was - is).abs() > 0.01, "{was} {is}");
    }
}

/// A second conversation beside the first, and a side panel beside the thread of a linked machine.
#[test]
fn a_pane_comes_and_goes_at_once_beside_another_conversation() {
    let mut runtime = scene("beside-streaming");
    let close = KeyEvent {
        key: Key::Command('w'),
        mods: primary(),
    };
    runtime.key(close);
    lands(&mut runtime, "a conversation closes");
    assert_eq!(main_of(&runtime).panes().len(), 1);

    for server in ["env-desk", "env-tower"] {
        let mut runtime = scene("two-servers-turns");
        if runtime.state.machines.current.as_deref() != Some(server) {
            keyboard_to(&mut runtime, server);
        }
        for way in ["opens", "closes"] {
            runtime.click("panel-toggle");
            lands(&mut runtime, &format!("{server}: {way}"));
        }
    }
}

/// The sidebar and the column with a thread's details, which have no pane, in a window with room for
/// both.
#[test]
fn the_sidebar_and_the_details_come_and_go_at_once() {
    let mut runtime = crate::scene_in("light", (1440.0, 900.0), || scenes::NOW);
    let there = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| !one.exiting && one.key.as_deref() == Some(key))
    };
    assert!(there(&runtime, "details-column"));
    for there_after in [false, true] {
        runtime.click("details-toggle");
        lands(&mut runtime, &format!("details {there_after}"));
        assert_eq!(there(&runtime, "details-column"), there_after);
    }
    // By its key: under the pointer that pressed the button a tab would show its cross.
    for hidden in [true, false] {
        let (key, mods) = (Key::Command('b'), primary());
        runtime.key(KeyEvent { key, mods });
        lands(&mut runtime, &format!("sidebar hidden {hidden}"));
        assert_eq!(main_of(&runtime).sidebar_hidden, hidden);
    }
}

/// Under the palette, which goes in its own way.
#[test]
fn a_thread_picked_in_the_palette_stands_under_it() {
    let mut runtime = on_a_new_thread("light");
    chord(&mut runtime);
    enter_text(&mut runtime, "fog signal");
    runtime.key(KeyEvent::from(Key::Enter));
    stands(&mut runtime, "/rows", "the palette");
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
}

/// Else its pane would be blank until the server has sent it.
#[test]
fn a_thread_that_still_loads_has_the_old_page_going_under_it() {
    let mut runtime = scene("light");
    runtime.click("t4/card");
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert!(main_of(&runtime).thread().is_none());
    fades(&mut runtime, "rows", "t4");
}

/// The changes fill the window, and nothing of them stays with the thread that comes.
#[test]
fn a_thread_that_still_loads_has_what_filled_the_window_going_under_it() {
    let mut runtime = crate::scene_in("light", (400.0, 800.0), || scenes::NOW);
    let key = Key::Command('d');
    let mods = primary();
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    assert!(main_of(&runtime).held().is_some());
    runtime.click("show-sidebar");
    settle(&mut runtime);
    runtime.click("t4/card");
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert!(main_of(&runtime).thread().is_none());
    fades(&mut runtime, "main-column", "t4");
}

/// The changes fill a wide window, and stay beside the thread that comes with those of that one.
#[test]
fn a_thread_that_still_loads_beside_its_own_panel_has_the_old_one_going_under_it() {
    let mut runtime = crate::scene_in("light", (1440.0, 900.0), || scenes::NOW);
    let changes = KeyEvent {
        key: Key::Command('d'),
        mods: primary(),
    };
    // Where the pane with the changes stands.
    let place = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let holds = |main: &talia_native::app::Main| main.held().map(|_| main.place().to_owned());
        let mut all = main.panes().into_iter();
        all.find_map(|pane| main.with_pane(pane, holds).flatten())
    };
    for thread in ["t4", "t1"] {
        runtime.click(&format!("{thread}/card"));
        settle(&mut runtime);
        runtime.key(changes.clone());
        settle(&mut runtime);
        assert!(place(&runtime).is_some(), "{thread}");
    }
    runtime.click("panel-fill");
    settle(&mut runtime);
    assert!(main_of(&runtime).is_filled());
    let before = place(&runtime).expect("the changes");
    runtime.click("t4/card");
    let main = main_of(&runtime);
    assert_eq!(main.thread_id(), Some("t4"));
    assert!(main.thread().is_none() && !main.is_filled());
    assert_eq!(place(&runtime).as_ref(), Some(&before), "the same pane");
    fades(&mut runtime, &format!("pane:{before}"), "t4");
}

/// Who chose a time sees the changes come where they take the place of all there is.
#[test]
fn with_a_time_what_fills_the_window_does_not_stand_at_once() {
    let mut runtime = crate::scene_in("light", (400.0, 800.0), || scenes::NOW);
    runtime
        .state
        .set_look("panelAnimationDurationMs", json!(150));
    settle(&mut runtime);
    let (key, mods) = (Key::Command('d'), primary());
    runtime.key(KeyEvent { key, mods });
    fades(&mut runtime, "main-column", "the changes");
    assert!(main_of(&runtime).held().is_some());
}

#[test]
fn the_settings_come_and_go_at_once() {
    let mut runtime = scene("light");
    runtime.click("open-settings");
    stands(&mut runtime, "/settings", "opened");
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.frame(FRAME);
    assert_eq!(half(&runtime), Vec::<String>::new());
    assert!(runtime.find("settings").is_none());
}

#[test]
fn a_page_of_the_settings_takes_the_place_of_another_at_once() {
    // Wide enough for the list of the pages beside the page.
    let mut runtime = crate::scene_in("settings-providers", (1720.0, 900.0), || scenes::NOW);
    for page in ["nav-threads", "nav-general", "nav-providers"] {
        runtime.click(page);
        stands(&mut runtime, "/settings", page);
    }
    // One provider stands in the place of the list of them.
    let mut runtime = crate::scene_in("providers-second", (1360.0, 1600.0), || scenes::NOW);
    for page in ["settings-back", "provider-claude_work"] {
        runtime.click(page);
        stands(&mut runtime, "/settings", page);
    }
}

/// Neither goes at once, as nothing is there yet, nor shows the conversation from before.
#[test]
fn the_settings_fade_over_a_thread_that_still_loads() {
    let mut runtime = scene("light");
    runtime.click("open-settings");
    settle(&mut runtime);
    runtime.click("t4/card");
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert!(main_of(&runtime).settings_page().is_none());
    runtime.frame(FRAME);
    let going = half(&runtime);
    let of = |name: &str| {
        let mut parts = going.iter().flat_map(|path| path.split('/'));
        parts.any(|part| part == name)
    };
    assert!(of("settings"), "{going:?}");
    assert!(!of("main-column"), "{going:?}");
}

/// The place of the settings is as large as the window, and there without them too.
#[test]
fn a_press_reaches_what_was_under_the_settings_as_soon_as_they_close() {
    let mut runtime = scene("light");
    let [x, y, wide, high] = {
        let all = runtime.elements();
        let there = all.iter().find(|one| one.path.ends_with("/model"));
        there.expect("a button").rect
    };
    let (x, y) = (x + wide / 2.0, y + high / 2.0);
    let on_top = |runtime: &Runtime<App>| {
        let hit = runtime.element_at(x, y);
        hit.map(|hit| hit.path().to_owned()).unwrap_or_default()
    };
    assert!(!on_top(&runtime).contains("/covers"));
    let menu = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| !one.exiting && ["menu", "listbox", "dialog"].contains(&one.role))
    };
    for loads in [false, true] {
        runtime.click("open-settings");
        settle(&mut runtime);
        assert!(on_top(&runtime).contains("/settings"));
        if loads {
            // They fade over it, and take nothing any more.
            runtime.click("t4/card");
        } else {
            runtime.key(KeyEvent::from(Key::Escape));
        }
        runtime.frame(FRAME);
        let on_it = on_top(&runtime);
        assert!(!on_it.contains("/covers"), "{loads}: {on_it}");
        assert!(!menu(&runtime));
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(&mut runtime);
        assert!(menu(&runtime), "{loads}: the press opens its list");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
    }
}
