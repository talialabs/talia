//! Another page stands at once in its pane, whichever way led to it. Every step here is a real
//! press or key: what comes without one lands at once by itself.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;

use crate::palette::chord;
use crate::window::main_of;
use crate::{FRAME, enter_text, scene, settle, take_the_current};

/// What is still leaving, or not yet wholly there, in the panes and beside them.
fn half(runtime: &Runtime<App>) -> Vec<String> {
    let parts = ["main-column", "details-column", "settings"];
    { runtime.elements().into_iter() }
        .filter(|one| parts.iter().any(|part| one.path.contains(part)))
        .filter(|one| one.exiting)
        .map(|one| one.path)
        .collect()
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
    runtime.frame(FRAME);
    let going = half(&runtime);
    assert!(going.iter().any(|path| path.contains("rows")), "{going:?}");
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
