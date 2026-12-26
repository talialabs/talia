//! Where "Cite" and "Ask in side chat" stand over a selection, and when (the web app's
//! `selectionActions.ts`): at the pointer only after a drag, else clear of it.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::scenes;

use crate::escape::run_a_turn;
use crate::window::{main_of, stops_of};
use crate::{FRAME, scene, scene_in, settle};

const FIRST: &str = "The fog signal waits for two readings below the limit before it starts.";

/// The box of the text that begins with `words`: left, top, width, height.
fn text(runtime: &Runtime<App>, words: &str) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| {
        let said = one.text.as_deref().unwrap_or_default();
        said.starts_with(words) && one.path.contains("text:")
    });
    one.unwrap_or_else(|| panic!("no {words}")).rect
}

fn bar(runtime: &Runtime<App>) -> Option<[f32; 4]> {
    let mut all = runtime.elements().into_iter();
    let bar = all.find(|one| !one.exiting && one.key.as_deref() == Some("cite-toolbar"));
    bar.map(|one| one.rect)
}

fn covers(bar: [f32; 4], [x, y]: [f32; 2]) -> bool {
    (bar[0]..=bar[0] + bar[2]).contains(&x) && (bar[1]..=bar[1] + bar[3]).contains(&y)
}

fn frames(runtime: &mut Runtime<App>, count: usize) {
    for _ in 0..count {
        runtime.frame(FRAME);
    }
}

fn click(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    frames(runtime, 2);
    runtime.pointer_up(x, y);
    frames(runtime, 3);
}

fn double_click(runtime: &mut Runtime<App>, at: [f32; 2]) {
    click(runtime, at);
    click(runtime, at);
}

fn drag(runtime: &mut Runtime<App>, from: [f32; 2], to: [f32; 2]) {
    runtime.pointer_move(from[0], from[1]);
    runtime.pointer_down(from[0], from[1]);
    for step in 1..=8 {
        let part = f32::from(u8::try_from(step).expect("small")) / 8.0;
        let between = |a: f32, b: f32| a + (b - a) * part;
        runtime.pointer_move(between(from[0], to[0]), between(from[1], to[1]));
        frames(runtime, 1);
        assert_eq!(bar(runtime), None, "not while the pointer is down");
    }
    runtime.pointer_up(to[0], to[1]);
    frames(runtime, 3);
}

fn selected(runtime: &Runtime<App>) -> String {
    runtime.selected_text().unwrap_or_default()
}

fn cited(runtime: &Runtime<App>) -> bool {
    runtime.find("citation").is_some() || !main_of(runtime).draft_words().is_empty()
}

/// The user could not select a paragraph: "Cite" came up under the pointer.
#[test]
fn a_third_click_selects_the_paragraph_and_cites_nothing() {
    let first = text(&scene("cite"), FIRST);
    let mut words = std::collections::BTreeSet::new();
    // Along the whole line: at the end of a word it came up under the pointer.
    for step in 0..40_u8 {
        let mut runtime = scene("cite");
        let at = [first[0] + 6.0 + 11.0 * f32::from(step), first[1] + 10.0];
        double_click(&mut runtime, at);
        let word = selected(&runtime).trim().to_owned();
        assert!(FIRST.contains(&word), "{word:?}");
        // Between two words.
        if word.is_empty() {
            continue;
        }
        words.insert(word);
        let shown = bar(&runtime).expect("the bar is there after a double click");
        assert!(!covers(shown, at), "{shown:?} is under the pointer {at:?}");
        click(&mut runtime, at);
        assert_eq!(selected(&runtime).trim(), FIRST);
        assert!(!cited(&runtime));
        assert!(!covers(bar(&runtime).expect("the bar"), at));
    }
    assert!(words.len() > 8, "{words:?}");
}

#[test]
fn a_second_word_of_the_line_is_double_clicked_as_the_first() {
    let mut runtime = scene("cite");
    let first = text(&runtime, FIRST);
    let mut words = Vec::new();
    for x in [6.0, 60.0, 130.0, 200.0, 260.0] {
        double_click(&mut runtime, [first[0] + x, first[1] + 10.0]);
        words.push(selected(&runtime));
        assert!(!cited(&runtime), "{words:?}");
        // Longer than a double click takes, so that the next is one of its own.
        frames(&mut runtime, 40);
    }
    let apart: std::collections::BTreeSet<_> = words.iter().collect();
    assert_eq!(apart.len(), words.len(), "{words:?}");
}

/// Above all that is selected, at the message's own left edge.
/// By hand on 2026-12-24: the letters went nowhere (row 388). The web app writes them into the
/// message and lets the selection go.
#[test]
fn what_is_typed_over_a_selection_goes_into_the_message() {
    for clicks in [2, 3] {
        let mut runtime = scene("cite");
        let first = text(&runtime, FIRST);
        for _ in 0..clicks {
            click(&mut runtime, [first[0] + 60.0, first[1] + 10.0]);
        }
        assert!(!selected(&runtime).is_empty() && bar(&runtime).is_some());
        for letter in ["n", "o", "t", "e"] {
            runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
            frames(&mut runtime, 1);
        }
        settle(&mut runtime);
        assert_eq!(main_of(&runtime).draft_words(), "note", "{clicks} clicks");
        assert_eq!(selected(&runtime), "", "{clicks} clicks");
        assert_eq!(bar(&runtime), None, "{clicks} clicks");
    }
}

#[test]
fn after_a_double_click_the_bar_stands_above_the_selection() {
    let mut runtime = scene("cite");
    let last = text(&runtime, "I can make it start");
    double_click(&mut runtime, [last[0] + 100.0, last[1] + 10.0]);
    let shown = bar(&runtime).expect("the bar");
    assert!((shown[0] - last[0]).abs() < 1.0, "{shown:?} {last:?}");
    let gap = last[1] - (shown[1] + shown[3]);
    assert!((0.0..12.0).contains(&gap), "{gap}: {shown:?} {last:?}");
}

#[test]
fn after_a_drag_the_bar_is_where_the_pointer_let_go() {
    let mut runtime = scene("cite");
    let first = text(&runtime, FIRST);
    let to = [first[0] + 180.0, first[1] + 10.0];
    drag(&mut runtime, [first[0] + 2.0, first[1] + 10.0], to);
    let shown = bar(&runtime).expect("the bar");
    assert!((shown[0] - (to[0] - 16.0)).abs() < 1.0, "{shown:?} {to:?}");
    assert!((shown[1] - (to[1] - 14.0)).abs() < 1.0, "{shown:?} {to:?}");
    // It is as before for whoever wants to cite: the pointer is on the button.
    click(&mut runtime, to);
    settle(&mut runtime);
    assert!(cited(&runtime));
}

/// The second button would be under the pointer: the bar drops below it.
#[test]
fn after_a_drag_to_the_right_edge_the_bar_is_below_the_pointer() {
    let mut runtime = scene_in("cite", (620.0, 700.0), || scenes::NOW);
    let first = text(&runtime, "The fog signal");
    let to = [612.0, first[1] + 10.0];
    drag(&mut runtime, [first[0] + 2.0, first[1] + 10.0], to);
    let shown = bar(&runtime).expect("the bar");
    assert!(!covers(shown, to), "{shown:?} {to:?}");
    assert!((shown[1] - (to[1] + 6.0)).abs() < 1.0, "{shown:?} {to:?}");
    // Its real width is what it was placed with.
    let edge = shown[0] + shown[2];
    assert!((599.0..=612.5).contains(&edge), "{edge}");
}

/// The line at the top of the conversation has no room above it.
#[test]
fn the_bar_of_a_word_in_the_first_line_in_sight_is_below_it() {
    let mut runtime = scene_in("cite", (900.0, 360.0), || scenes::NOW);
    let mut line = text(&runtime, FIRST);
    let top = { runtime.elements().into_iter() }
        .find(|one| one.key.as_deref() == Some("timeline"))
        .expect("the conversation")
        .rect[1];
    // Scrolls until the line is the first in sight.
    runtime.wheel(line[0] + 20.0, top + 60.0, top + 2.0 - line[1]);
    settle(&mut runtime);
    line = text(&runtime, FIRST);
    assert!((-1.0..20.0).contains(&(line[1] - top)), "{line:?} {top}");
    let at = [line[0] + 60.0, line[1] + 10.0];
    double_click(&mut runtime, at);
    let shown = bar(&runtime).expect("the bar");
    assert!(shown[1] > at[1] && !covers(shown, at), "{shown:?} {line:?}");
}

/// A press of any button takes it away, and only a new selection brings it back.
#[test]
fn a_press_beside_the_bar_takes_it_away() {
    for secondary in [false, true] {
        let mut runtime = scene("cite");
        let first = text(&runtime, FIRST);
        double_click(&mut runtime, [first[0] + 60.0, first[1] + 10.0]);
        assert!(bar(&runtime).is_some());
        let beside = [first[0] + 300.0, first[1] + 10.0];
        frames(&mut runtime, 40);
        if secondary {
            runtime.secondary_down(beside[0], beside[1]);
            runtime.secondary_up(beside[0], beside[1]);
            frames(&mut runtime, 3);
        } else {
            runtime.pointer_move(beside[0], beside[1]);
            runtime.pointer_down(beside[0], beside[1]);
            frames(&mut runtime, 2);
        }
        assert_eq!(bar(&runtime), None, "secondary: {secondary}");
        settle(&mut runtime);
        assert_eq!(bar(&runtime), None);
    }
}

/// It goes while the conversation is scrolled and comes back at the selection, not at the pointer.
#[test]
fn the_bar_goes_while_scrolling_and_comes_back_beside_the_selection() {
    use std::sync::atomic::{AtomicI64, Ordering};
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_in("cite", (900.0, 360.0), || {
        scenes::NOW + PASSED.load(Ordering::Relaxed)
    });
    let last = text(&runtime, "I can make it start");
    let to = [last[0] + 120.0, last[1] + 10.0];
    drag(&mut runtime, [last[0] + 2.0, last[1] + 10.0], to);
    assert!(bar(&runtime).is_some());
    // Beside the bar: over it the wheel moves nothing, as in the web app.
    runtime.wheel(to[0] + 300.0, to[1], 20.0);
    frames(&mut runtime, 2);
    let moved = text(&runtime, "I can make it start")[1] - last[1];
    assert!(moved > 0.5, "{moved}");
    assert_eq!(bar(&runtime), None);
    settle(&mut runtime);
    PASSED.store(1_000, Ordering::Relaxed);
    frames(&mut runtime, 30);
    settle(&mut runtime);
    let last = text(&runtime, "I can make it start");
    let shown = bar(&runtime).expect("it is back");
    assert!((shown[0] - last[0]).abs() < 1.0, "{shown:?} {last:?}");
}

/// With the keyboard nowhere and in the message field, while a turn runs.
#[test]
fn escape_closes_the_bar_and_nothing_else() {
    for writing in [false, true] {
        let mut runtime = scene("cite");
        assert!(run_a_turn(&mut runtime));
        if writing {
            runtime.click("message");
            settle(&mut runtime);
        }
        let first = text(&runtime, FIRST);
        double_click(&mut runtime, [first[0] + 60.0, first[1] + 10.0]);
        assert!(bar(&runtime).is_some(), "writing: {writing}");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert_eq!(bar(&runtime), None, "writing: {writing}");
        assert_eq!(stops_of(&runtime, "t1").len(), 0, "the turn goes on");
        assert!(!cited(&runtime));
        // With nothing open Escape stops the turn, as before.
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert_eq!(stops_of(&runtime, "t1").len(), 1, "writing: {writing}");
    }
}

/// The menu of chosen words has "Select All", which takes the whole conversation.
#[test]
fn a_right_press_on_chosen_words_can_choose_all() {
    let mut runtime = scene("cite");
    let first = text(&runtime, FIRST);
    let at = [first[0] + 60.0, first[1] + 10.0];
    double_click(&mut runtime, at);
    let word = runtime.selected_text().expect("a word");
    runtime.secondary_down(at[0], at[1]);
    runtime.secondary_up(at[0], at[1]);
    frames(&mut runtime, 3);
    let menu = runtime.popup_menu().expect("a menu");
    assert!(menu.find("copy").is_some() && menu.find("select-all-text").is_some());
    runtime
        .resolve_popup(Some("select-all-text"))
        .expect("the entry");
    settle(&mut runtime);
    let all = runtime.selected_text().expect("everything");
    assert!(all.len() > word.len() && all.contains(&word), "{all}");
    assert!(all.contains("I can make it start"), "{all}");
}
