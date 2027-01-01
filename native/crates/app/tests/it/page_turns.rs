//! Another page stands at once in its pane, whichever way led to it. Every step here is a real
//! press or key: what comes without one lands at once by itself.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native::scenes;

use crate::keyboard::primary;
use crate::palette::chord;
use crate::panes::main_mut;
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
    let (talk, file) = (tab(&runtime, 0), tab(&runtime, 2));
    runtime.click(&file);
    fades(&mut runtime, "composer", "the first time");
    runtime.click(&talk);
    stands(&mut runtime, "/rows", "the conversation");
    runtime.click(&file);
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

/// Where everything in the panes and beside them stands, and how much of it is seen.
fn places(runtime: &Runtime<App>) -> Vec<(String, [f32; 4], f32)> {
    let parts = ["main-column", "details-column"];
    { runtime.elements().into_iter() }
        .filter(|one| !one.exiting && one.path.split('/').any(|part| parts.contains(&part)))
        .map(|one| (one.path, one.rect, one.opacity))
        .collect()
}

/// The first picture after it is the last one: nothing slides, and nothing fades in or out.
fn lands(runtime: &mut Runtime<App>, way: &str) {
    runtime.frame(FRAME);
    assert_eq!(half(runtime), Vec::<String>::new(), "{way}");
    let first = places(runtime);
    settle(runtime);
    let last = places(runtime);
    assert_eq!(first.len(), last.len(), "{way}");
    for (one, other) in first.iter().zip(&last) {
        let apart = one.1.iter().zip(other.1).map(|(a, b)| (a - b).abs());
        let same = one.0 == other.0 && (one.2 - other.2).abs() < 0.001;
        assert!(
            same && apart.fold(0.0, f32::max) < 0.5,
            "{way}: {one:?} {other:?}"
        );
    }
}

/// By a key, by a button and by what an answer leads to, in a wide window and in a narrow one.
#[test]
fn a_side_panel_opens_and_closes_at_once() {
    let press = |runtime: &mut Runtime<App>, letter| {
        let (key, mods) = (Key::Command(letter), primary());
        runtime.key(KeyEvent { key, mods });
    };
    for (shown, size) in [
        ("light", (1440.0, 900.0)),
        ("dark", (1100.0, 800.0)),
        ("light", (400.0, 800.0)),
    ] {
        let mut runtime = crate::scene_in(shown, size, || scenes::NOW);
        let before = places(&runtime);
        for letter in ['d', 'j'] {
            let panes = main_of(&runtime).panes().len();
            press(&mut runtime, letter);
            assert_eq!(main_of(&runtime).panes().len(), panes + 1, "{letter}");
            lands(&mut runtime, &format!("{letter} opens in {size:?}"));
            press(&mut runtime, letter);
            assert_eq!(main_of(&runtime).panes().len(), panes, "{letter}");
            lands(&mut runtime, &format!("{letter} closes in {size:?}"));
        }
        let after = places(&runtime);
        assert_eq!(before.len(), after.len(), "{shown} in {size:?}");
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
