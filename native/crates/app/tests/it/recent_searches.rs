//! "Recent searches" under the sidebar's search field, and "Clear search history".

use std::path::PathBuf;

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::SIZE;
use talia_native::app::App;
use talia_native::scenes::NOW;
use talia_native_client::Store;

use crate::beside::command;
use crate::window::main_of;
use crate::{scene_folder, scene_with, settle};

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// A window on a folder whose searches the test reads and writes.
fn window() -> (Runtime<App>, Store, PathBuf) {
    let folder = scene_folder();
    let store = Store::new(folder.clone());
    let runtime = scene_with(folder.clone(), "tools", SIZE, || NOW);
    (runtime, store, folder)
}

fn keep(store: &Store, words: &[&str]) {
    let words: Vec<String> = words.iter().map(|one| (*one).to_owned()).collect();
    store
        .change_search_history(|_| words)
        .expect("a folder to write in");
}

/// The words the list offers, from the top.
fn offered(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| {
            one.key
                .as_deref()
                .is_some_and(|key| key.starts_with("recent:"))
        })
        .filter_map(|one| one.accessible_name)
        .collect()
}

/// The words of the line that is lit.
fn lit(runtime: &Runtime<App>) -> Option<String> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| {
            one.key
                .as_deref()
                .is_some_and(|key| key.starts_with("recent:"))
        })
        .find(|one| one.fill.a > 0.0)
        .and_then(|one| one.accessible_name)
}

fn focused(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements().into_iter();
    let mut on = elements.filter(|one| one.focused);
    on.find_map(|one| one.key).unwrap_or_default()
}

fn words(runtime: &Runtime<App>) -> &str {
    &main_of(runtime).search.text
}

/// The empty field has the keyboard: what is typed now goes into it.
fn in_field(runtime: &mut Runtime<App>) -> bool {
    typed(runtime, "q");
    let there = words(runtime) == "q";
    press(runtime, Key::Backspace);
    there
}

#[test]
fn a_search_that_led_somewhere_is_kept() {
    let (mut runtime, store, _) = window();
    click(&mut runtime, "search");
    assert!(runtime.find("recent-searches").is_none());
    typed(&mut runtime, "lamp");
    // Typing alone keeps nothing.
    assert!(store.search_history().is_empty());

    // Escape clears, keeps, and shows what was kept.
    press(&mut runtime, Key::Escape);
    assert_eq!(store.search_history(), ["lamp"]);
    assert_eq!(offered(&runtime), ["lamp"]);
    assert!(runtime.find("Settled").is_none());
    // It lies in the sidebar and holds no command back.
    assert!(!main_of(&runtime).is_listed_over());

    // Return on words that found nothing.
    typed(&mut runtime, "zebra");
    assert!(runtime.find("recent-searches").is_none());
    press(&mut runtime, Key::Enter);
    assert_eq!(store.search_history(), ["zebra", "lamp"]);
    press(&mut runtime, Key::Escape);
    assert_eq!(offered(&runtime), ["zebra", "lamp"]);

    // A result opened with the arrows and Return.
    typed(&mut runtime, "  lamp ");
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
    assert_eq!(store.search_history(), ["lamp", "zebra"]);
}

#[test]
fn a_press_on_a_result_and_on_the_cross_keep_the_words_too() {
    let (mut runtime, store, _) = window();
    click(&mut runtime, "search");
    typed(&mut runtime, "lamp");
    click(&mut runtime, "found:t4");
    assert_eq!(store.search_history(), ["lamp"]);

    click(&mut runtime, "search");
    press(&mut runtime, Key::Escape);
    typed(&mut runtime, "fog");
    let cross = runtime
        .elements()
        .into_iter()
        .find(|one| one.accessible_name.as_deref() == Some("Clear thread search"))
        .and_then(|one| one.key)
        .expect("the cross");
    click(&mut runtime, &cross);
    assert_eq!(words(&runtime), "");
    assert_eq!(store.search_history(), ["fog", "lamp"]);
    assert_eq!(offered(&runtime), ["fog", "lamp"]);
    assert!(in_field(&mut runtime));
}

#[test]
fn the_arrows_light_a_line_and_return_searches_for_it_again() {
    let (mut runtime, store, _) = window();
    // Another window searched since this one opened.
    keep(&store, &["lamp", "zebra"]);
    click(&mut runtime, "search");
    assert_eq!(offered(&runtime), ["lamp", "zebra"]);
    assert_eq!(lit(&runtime), None);
    // With none lit, Return does nothing.
    press(&mut runtime, Key::Enter);
    assert_eq!(words(&runtime), "");

    press(&mut runtime, Key::Up);
    assert_eq!(lit(&runtime).as_deref(), Some("zebra"));
    press(&mut runtime, Key::Down);
    assert_eq!(lit(&runtime).as_deref(), Some("lamp"));
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert_eq!(words(&runtime), "zebra");
    assert!(runtime.find("recent-searches").is_none());

    // Escape clears the search, a second one leaves the field.
    press(&mut runtime, Key::Escape);
    assert_eq!(offered(&runtime), ["zebra", "lamp"]);
    assert_eq!(lit(&runtime), None);
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("recent-searches").is_none());
    assert!(runtime.find("thread-list").is_some());

    // A press on a line.
    click(&mut runtime, "search");
    click(&mut runtime, "recent:1");
    assert_eq!(words(&runtime), "lamp");
    typed(&mut runtime, "s");
    assert_eq!(words(&runtime), "lamps");
}

#[test]
fn tab_reaches_the_lines_and_the_button_that_forgets_them() {
    let (mut runtime, store, folder) = window();
    keep(&store, &["lamp", "zebra"]);
    click(&mut runtime, "search");
    let tab_to = |runtime: &mut Runtime<App>, start: &str| {
        let mut passed = Vec::new();
        for _ in 0..12 {
            if focused(runtime).starts_with(start) {
                return;
            }
            press(runtime, Key::Tab);
            passed.push(focused(runtime));
        }
        panic!("Tab does not reach {start}: {passed:?}");
    };
    tab_to(&mut runtime, "recent:0");
    // Return on a line is a press on it.
    press(&mut runtime, Key::Enter);
    assert_eq!(words(&runtime), "lamp");
    press(&mut runtime, Key::Escape);
    tab_to(&mut runtime, "recent:0");
    press(&mut runtime, Key::Down);
    assert_eq!(focused(&runtime), "recent:1");
    assert_eq!(offered(&runtime), ["lamp", "zebra"]);
    // Back into the field and the list is still there.
    runtime.key(KeyEvent {
        key: Key::Tab,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    settle(&mut runtime);
    assert_eq!(offered(&runtime), ["lamp", "zebra"]);

    // The button under the lines is the next stop of Tab, and one more step of the arrows.
    tab_to(&mut runtime, "recent:");
    press(&mut runtime, Key::Tab);
    assert_eq!(focused(&runtime), "clear-searches");
    press(&mut runtime, Key::Up);
    assert_eq!(focused(&runtime), "recent:1");
    tab_to(&mut runtime, "recent:");
    for _ in 0..3 {
        if focused(&runtime) != "clear-searches" {
            press(&mut runtime, Key::Down);
        }
    }
    assert_eq!(focused(&runtime), "clear-searches");
    press(&mut runtime, Key::Enter);
    assert!(store.search_history().is_empty());
    assert!(!folder.join("thread-search-history.json").exists());
    assert!(runtime.find("recent-searches").is_none());
    assert!(runtime.find("thread-list").is_some());
    assert!(in_field(&mut runtime));
    assert!(runtime.find("recent-searches").is_none());
}

#[test]
fn what_is_elsewhere_has_the_keyboard_and_the_threads_stand_in_the_list() {
    let (mut runtime, store, _) = window();
    keep(&store, &["lamp"]);
    click(&mut runtime, "search");
    assert_eq!(offered(&runtime), ["lamp"]);
    click(&mut runtime, "composer");
    assert!(runtime.find("recent-searches").is_none());

    // The sidebar is put away with the field in it, and comes back: nothing of the list is left
    // without the keyboard.
    click(&mut runtime, "search");
    command(&mut runtime, Key::Command('b'), false);
    settle(&mut runtime);
    assert!(main_of(&runtime).sidebar_hidden);
    command(&mut runtime, Key::Command('b'), false);
    settle(&mut runtime);
    let shown = runtime.find("recent-searches").is_some();
    assert_eq!(
        shown,
        focused(&runtime) == "search" || focused(&runtime) == "input"
    );
}

#[test]
fn return_on_the_cross_is_a_press_on_it() {
    let (mut runtime, store, _) = window();
    click(&mut runtime, "search");
    typed(&mut runtime, "lamp");
    press(&mut runtime, Key::Tab);
    assert_eq!(focused(&runtime), "clear-search");
    press(&mut runtime, Key::Enter);
    assert_eq!(words(&runtime), "");
    assert_eq!(store.search_history(), ["lamp"]);
    assert_eq!(offered(&runtime), ["lamp"]);
    assert!(in_field(&mut runtime));

    // Escape while the cross has the keyboard leaves it in the field, not nowhere.
    typed(&mut runtime, "fog");
    press(&mut runtime, Key::Tab);
    assert_eq!(focused(&runtime), "clear-search");
    press(&mut runtime, Key::Escape);
    assert_eq!(offered(&runtime), ["fog", "lamp"]);
    assert!(in_field(&mut runtime));
}

/// Every line, the list and the button that forgets them lie whole inside the sidebar, none cut by
/// its box or by the list's, with the words on their own line.
fn all_of_it_is_in_the_sidebar(runtime: &Runtime<App>, lines: usize) {
    let all = runtime.elements();
    let found = |end: &str| {
        let one = all
            .iter()
            .find(|one| !one.exiting && one.path.ends_with(end));
        one.unwrap_or_else(|| panic!("no {end}"))
    };
    let holds = |[x, y, w, h]: [f32; 4], [a, b, c, d]: [f32; 4]| {
        a >= x - 0.5 && b >= y - 0.5 && a + c <= x + w + 0.5 && b + d <= y + h + 0.5
    };
    let sidebar = found("/sidebar").rect;
    let list = found("/thread-list").rect;
    assert!(holds(sidebar, list), "{list:?} leaves {sidebar:?}");
    let mut parts: Vec<String> = (0..lines).map(|at| format!("/recent:{at}")).collect();
    parts.push("/clear-searches".to_owned());
    for end in &parts {
        let part = found(end);
        assert!(part.rect[2] > 0.0 && part.rect[3] > 0.0, "{end}");
        assert!(
            holds(list, part.rect),
            "{end} {:?} leaves {list:?}",
            part.rect
        );
        let inside = format!("{}/", part.path);
        for one in all.iter().filter(|one| one.path.starts_with(&inside)) {
            assert!(
                holds(part.rect, one.rect),
                "{} {:?} leaves {:?}",
                one.path,
                one.rect,
                part.rect
            );
        }
    }
    assert!(holds(list, found("/recent-searches").rect));
}

/// Ten searches, one of them far longer than the sidebar is wide.
fn ten_lines(size: (f32, f32), interface: Option<u8>) -> Runtime<App> {
    let folder = scene_folder();
    let store = Store::new(folder.clone());
    let long = "the fog signal starts with the first reading below and goes on until noon";
    let mut words = vec![long];
    words.extend(["b", "c", "d", "e", "f", "g", "h", "i", "j"]);
    keep(&store, &words);
    let mut runtime = scene_with(folder, "tools", size, || NOW);
    if let Some(interface) = interface {
        runtime
            .state
            .set_look("fontSizeInterface", serde_json::json!(interface));
        settle(&mut runtime);
    }
    click(&mut runtime, "search");
    assert_eq!(offered(&runtime).len(), 10);
    runtime
}

#[test]
fn the_recent_searches_are_whole_in_a_narrow_window() {
    all_of_it_is_in_the_sidebar(&ten_lines((512.0, 700.0), None), 10);
}

#[test]
fn the_recent_searches_are_whole_with_large_interface_text() {
    let runtime = ten_lines((640.0, 800.0), Some(20));
    assert!((runtime.zoom() - 1.25).abs() < 1e-3);
    all_of_it_is_in_the_sidebar(&runtime, 10);
}
