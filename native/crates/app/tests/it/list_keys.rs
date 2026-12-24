//! The list of threads without a mouse: Tab goes from the search field over the buttons beside it to
//! each card and then to that card's own buttons, and Return and Space press what has the keyboard.

use rune::{Key, PhysicalKeyCode, Runtime};
use talia_native::app::App;
use talia_native_client::Action;

use crate::held_keys::{has_the_keyboard, stroke, tab_to};
use crate::threads::right_click;
use crate::window::{actions, main_of};
use crate::{scene, settle, take_the_current};

const PRESSES: [PhysicalKeyCode; 2] = [PhysicalKeyCode::Enter, PhysicalKeyCode::Space];

fn focused(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements();
    let one = elements.iter().find(|element| element.focused);
    one.map(|one| one.path.clone()).unwrap_or_default()
}

/// Every stop of Tab after `from`, by its path, until the round is over.
fn stops(runtime: &mut Runtime<App>, from: &str) -> Vec<String> {
    tab_to(runtime, from);
    let first = focused(runtime);
    let mut passed = Vec::new();
    for _ in 0..200 {
        stroke(runtime, PhysicalKeyCode::Tab, false);
        let now = focused(runtime);
        if now == first {
            return passed;
        }
        passed.push(now);
    }
    panic!("Tab goes no round: {passed:?}");
}

/// Goes to the card of this thread.
fn to_card(runtime: &mut Runtime<App>, thread: &str) {
    let card = format!("{thread}/card");
    for _ in 0..200 {
        stroke(runtime, PhysicalKeyCode::Tab, false);
        if focused(runtime).ends_with(&card) {
            return;
        }
    }
    panic!("Tab never reaches the card of {thread}");
}

#[test]
fn tab_reaches_the_buttons_and_each_card_before_its_own_buttons() {
    let mut runtime = scene("tools");
    let stops = stops(&mut runtime, "hide-sidebar");
    let at = |end: &str| {
        let found = stops.iter().position(|stop| stop.ends_with(end));
        found.unwrap_or_else(|| panic!("no {end} in {stops:#?}"))
    };
    assert!(at("/new-thread") < at("t1/card"), "{stops:#?}");
    // The one thing that must not be: a button that settles where a person expects the thread.
    let cards: Vec<&String> = { stops.iter() }
        .filter(|stop| stop.ends_with("/card"))
        .collect();
    assert_eq!(cards.len(), 4, "{stops:#?}");
    for card in cards {
        let of = at(card);
        assert!(!stops[of - 1].starts_with(card), "{stops:#?}");
        let next = &stops[of + 1];
        assert!(next.starts_with(card), "{next} after {card}");
    }
    let settle = stops.iter().filter(|stop| stop.ends_with("/row-settle"));
    assert_eq!(settle.count(), 4);
}

#[test]
fn return_and_space_open_the_card_and_nothing_else() {
    for code in PRESSES {
        let mut runtime = scene("tools");
        let was = main_of(&runtime).thread_id().map(str::to_owned);
        assert_ne!(was.as_deref(), Some("t4"));
        let before = actions(&runtime).len();
        to_card(&mut runtime, "t4");
        assert_eq!(main_of(&runtime).thread_id().map(str::to_owned), was);
        stroke(&mut runtime, code, false);
        assert_eq!(main_of(&runtime).thread_id(), Some("t4"), "{code:?}");
        let sent = actions(&runtime);
        let settled = |one: &Action| format!("{one:?}").contains("thread.settle");
        assert!(!sent[before..].iter().any(settled), "{code:?}");
    }
}

#[test]
fn return_and_space_press_a_cards_own_buttons() {
    for code in PRESSES {
        let mut runtime = scene("tools");
        let was = main_of(&runtime).thread_id().map(str::to_owned);
        to_card(&mut runtime, "t4");
        tab_to(&mut runtime, "row-snooze");
        assert!(focused(&runtime).contains("t4/card"));
        stroke(&mut runtime, code, false);
        assert!(main_of(&runtime).row_menu().is_some(), "{code:?}");
        runtime.key(Key::Escape.into());
        settle(&mut runtime);
        assert!(main_of(&runtime).row_menu().is_none());

        let before = actions(&runtime).len();
        to_card(&mut runtime, "t4");
        tab_to(&mut runtime, "row-settle");
        stroke(&mut runtime, code, false);
        let sent = actions(&runtime);
        let settled = |one: &Action| {
            let said = format!("{one:?}");
            said.contains("thread.settle") && said.contains("t4")
        };
        assert!(sent[before..].iter().any(settled), "{code:?}");
        // The press was the button's alone: the thread was not opened by it.
        assert_eq!(main_of(&runtime).thread_id().map(str::to_owned), was);
    }
}

#[test]
fn the_sidebar_is_hidden_and_shown_from_the_keyboard() {
    let mut runtime = scene("tools");
    for (press, then) in [
        ("hide-sidebar", "show-sidebar"),
        ("show-sidebar", "hide-sidebar"),
    ] {
        if !has_the_keyboard(&runtime, press) {
            tab_to(&mut runtime, press);
        }
        stroke(&mut runtime, PhysicalKeyCode::Enter, false);
        assert_eq!(main_of(&runtime).sidebar_hidden, press == "hide-sidebar");
        assert!(has_the_keyboard(&runtime, then), "after {press}");
    }
}

#[test]
fn a_new_thread_is_begun_from_the_keyboard() {
    let mut runtime = scene("tools");
    tab_to(&mut runtime, "new-thread");
    stroke(&mut runtime, PhysicalKeyCode::Enter, false);
    // There are several projects: which one is asked first, and Return takes the one in use.
    assert!(runtime.find("palette").is_some());
    take_the_current(&mut runtime);
    assert!(main_of(&runtime).new_draft().is_some());
}

/// Keys with ⌘ or Ctrl as a tooltip or a menu says them.
fn said(shift: bool, key: &str) -> String {
    match (cfg!(target_os = "macos"), shift) {
        (true, true) => format!("⇧⌘{key}"),
        (true, false) => format!("⌘{key}"),
        (false, true) => format!("Ctrl+Shift+{key}"),
        (false, false) => format!("Ctrl+{key}"),
    }
}

#[test]
fn the_buttons_at_the_top_say_what_they_are_and_their_keys() {
    let mut runtime = scene("tools");
    let help = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let one = elements.iter().find(|one| one.key.as_deref() == Some(key));
        let one = one.unwrap_or_else(|| panic!("no {key}"));
        one.help.as_deref().map(str::to_owned)
    };
    let sidebar = format!("Toggle main sidebar ({})", said(false, "B"));
    for (key, words) in [
        ("hide-sidebar", sidebar.clone()),
        ("back", format!("Back ({})", said(false, "["))),
        ("forward", format!("Forward ({})", said(false, "]"))),
        ("project-list", "Projects".to_owned()),
        ("new-thread", format!("New thread ({})", said(true, "O"))),
    ] {
        assert_eq!(help(&runtime, key), Some(words));
    }
    runtime.click("hide-sidebar");
    settle(&mut runtime);
    assert_eq!(help(&runtime, "show-sidebar"), Some(sidebar));
}

#[test]
fn the_menu_of_the_open_thread_alone_says_the_keys() {
    let mut runtime = scene("tools");
    let open = main_of(&runtime).thread_id().map(str::to_owned);
    let open = open.expect("an open thread");
    let other = if open == "t4" { "t1" } else { "t4" };
    let keys = |runtime: &Runtime<App>| {
        let texts = runtime.elements().into_iter().filter_map(|one| one.text);
        let mut keys: Vec<String> = texts
            .map(|text| text.to_string())
            .filter(|text| [said(true, "P"), said(true, "S")].contains(text))
            .collect();
        keys.dedup();
        keys
    };
    right_click(&mut runtime, &open);
    assert_eq!(keys(&runtime), [said(true, "P"), said(true, "S")]);
    runtime.key(Key::Escape.into());
    settle(&mut runtime);
    right_click(&mut runtime, other);
    assert!(main_of(&runtime).row_menu().is_some());
    assert!(keys(&runtime).is_empty());
}
