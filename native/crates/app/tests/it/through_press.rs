//! What floats over a button that acts keeps the presses on its empty places: `hit` alone lets
//! them through to what is underneath.

use rune::{ElementInfo, Runtime};
use serde_json::{Value, json};
use talia_native::app::notices::Notice;
use talia_native::app::{App, Screen, Server};
use talia_native_client::browser::stream::Seen;
use talia_native_client::{Action, Event};

use crate::{FRAME, scene, settle};

/// What would be another if a press had done something underneath: what was asked of a server,
/// and what is on the screen.
fn state(runtime: &Runtime<App>) -> (Vec<String>, Vec<String>) {
    let actions = match &runtime.state.screen {
        Screen::Main(main) => match &main.server {
            Server::Scripted(actions) => actions.as_slice(),
            _ => &[],
        },
        Screen::Pairing(_) => &[],
    };
    let asked = (actions.iter())
        .filter_map(|action| match action {
            // The pointer on its way over the page is told too.
            Action::Tell { message, .. } if message.contains("\"move\"") => None,
            other => Some(format!("{other:?}")),
        })
        .collect();
    let seen = (runtime.elements().into_iter())
        .map(|element| format!("{} {:?}", element.path, element.label))
        .collect();
    (asked, seen)
}

fn element(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

fn rest(runtime: &mut Runtime<App>) {
    for _ in 0..60 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

/// The pointer is put down at a place, taken `along` and let go: nothing else is asked, and
/// nothing else is on the screen.
pub(crate) fn does_nothing(runtime: &mut Runtime<App>, x: f32, y: f32, along: f32, what: &str) {
    runtime.pointer_move(x, y);
    rest(runtime);
    let before = state(runtime);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    settle(runtime);
    if along != 0.0 {
        runtime.pointer_move(x + along, y + along);
        runtime.frame(FRAME);
    }
    runtime.pointer_up(x + along, y + along);
    rest(runtime);
    let after = state(runtime);
    let gone: Vec<_> = before
        .1
        .iter()
        .filter(|one| !after.1.contains(one))
        .collect();
    let came: Vec<_> = after
        .1
        .iter()
        .filter(|one| !before.1.contains(one))
        .collect();
    assert_eq!(before.0, after.0, "{what} at {x},{y}: asked of the server");
    assert!(
        gone.is_empty() && came.is_empty(),
        "{what} at {x},{y}: went {gone:?}, came {came:?}"
    );
}

const PRESSED: [&str; 6] = ["button", "textbox", "option", "checkbox", "switch", "link"];

/// A place of the floating thing where it has nothing of its own to press, over a button of
/// what is underneath.
pub(crate) fn over_a_button(runtime: &Runtime<App>, key: &str) -> Option<(f32, f32, String)> {
    let all: Vec<ElementInfo> = runtime.elements().into_iter().collect();
    let floating = all.iter().find(|one| one.key.as_deref() == Some(key))?;
    let inside = format!("{}/", floating.path);
    let pressed = |one: &ElementInfo| PRESSED.contains(&one.role);
    let holds =
        |[x, y, w, h]: [f32; 4], px: f32, py: f32| px >= x && px < x + w && py >= y && py < y + h;
    let [left, top, wide, high] = floating.rect;
    let own: Vec<[f32; 4]> = (all.iter())
        .filter(|one| one.path.starts_with(&inside) && pressed(one))
        .map(|one| one.rect)
        .collect();
    for under in all.iter().filter(|one| {
        pressed(one) && !one.path.starts_with(&inside) && !one.path.contains("/notices")
    }) {
        let mut y = top + 3.0;
        while y < top + high - 2.0 {
            let mut x = left + 3.0;
            while x < left + wide - 2.0 {
                if holds(under.rect, x, y) && !own.iter().any(|rect| holds(*rect, x, y)) {
                    return Some((x, y, under.path.clone()));
                }
                x += 4.0;
            }
            y += 4.0;
        }
    }
    None
}

fn pressables(runtime: &Runtime<App>) -> String {
    (runtime.elements().into_iter())
        .filter(|one| PRESSED.contains(&one.role) || one.key.as_deref() == Some("thread-find"))
        .map(|one| format!("\n{:?} {}", one.rect, one.path))
        .collect()
}

/// Where the keys are.
fn keys_at(runtime: &Runtime<App>) -> Option<String> {
    (runtime.elements().into_iter())
        .find(|one| one.focused)
        .map(|one| one.path)
}

fn field_of(runtime: &Runtime<App>, key: &str) -> String {
    let inside = format!("/{key}/");
    (runtime.elements().into_iter())
        .find(|one| one.role == "textbox" && one.path.contains(&inside))
        .map(|one| one.path)
        .expect("its field")
}

/// The left edge of a card, half way down: its padding.
fn edge(runtime: &Runtime<App>, key: &str) -> (f32, f32) {
    let [x, y, _, high] = element(runtime, key).rect;
    (x + 3.0, y + high / 2.0)
}

fn said(runtime: &mut Runtime<App>, message: Value) {
    let watched = match &runtime.state.main().expect("the main screen").server {
        Server::Scripted(actions) => actions.iter().rev().find_map(|action| match action {
            Action::Watch { number, .. } => Some(*number),
            _ => None,
        }),
        _ => None,
    };
    let number = watched.expect("a watched tab");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let seen = Seen::Said(message);
        main.heard(Event::Seen { number, seen });
    });
    rest(runtime);
}

fn asked(runtime: &Runtime<App>) -> Vec<String> {
    state(runtime).0
}

/// A press on the bare page is heard by it: what `does_nothing` looks at would see one.
fn the_page_hears(runtime: &mut Runtime<App>) {
    rest(runtime);
    let before = asked(runtime).len();
    let [x, y, _, _] = element(runtime, "browser-page").rect;
    runtime.pointer_move(x + 30.0, y + 30.0);
    runtime.frame(FRAME);
    runtime.pointer_down(x + 30.0, y + 30.0);
    runtime.frame(FRAME);
    runtime.pointer_up(x + 30.0, y + 30.0);
    rest(runtime);
    assert!(asked(runtime).len() > before, "the page hears a press");
}

#[test]
fn a_message_keeps_a_press_from_the_button_under_it() {
    let mut runtime = scene("browser");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.notify(Notice::error("Failed to rename thread").text("No answer."));
    });
    rest(&mut runtime);
    let (x, y, under) = over_a_button(&runtime, "notice-1").expect("a button under the message");
    does_nothing(&mut runtime, x, y, 0.0, &format!("a message over {under}"));
    // Its own button still closes it.
    runtime.click("notice-1/close");
    rest(&mut runtime);
    assert!(runtime.find("notice-1").is_none());
}

#[test]
fn the_list_of_a_page_keeps_its_presses_and_still_scrolls() {
    let mut runtime = scene("browser");
    the_page_hears(&mut runtime);
    let options: Vec<Value> = (0..20)
        .map(|number| json!({"label": format!("choice {number}"), "disabled": false}))
        .collect();
    said(
        &mut runtime,
        json!({"type": "selectMenu", "id": "list", "options": options, "selectedIndex": 0,
            "x": 40, "y": 60, "width": 200, "height": 30}),
    );
    let (x, y) = edge(&runtime, "browser-options");
    let [_, at, _, _] = element(&runtime, "browser-options").rect;
    does_nothing(&mut runtime, x, at + 2.0, 0.0, "the list's border");
    does_nothing(&mut runtime, x, y, 30.0, "the list's edge, dragged");
    let [_, first, _, _] = element(&runtime, "browser-option:0").rect;
    runtime.wheel(x + 20.0, y, -80.0);
    rest(&mut runtime);
    let scrolled = (runtime.elements().into_iter())
        .find(|one| one.key.as_deref() == Some("browser-option:0"))
        .map(|one| one.rect[1]);
    assert_ne!(scrolled, Some(first), "the wheel scrolls the list");
    let before = asked(&runtime).len();
    runtime.click("browser-option:5");
    rest(&mut runtime);
    let sent = asked(&runtime).split_off(before).join("\n");
    assert!(sent.contains("selectMenu"), "{sent}");
}

#[test]
fn a_page_s_question_keeps_presses_from_the_page_and_its_field_takes_text() {
    let mut runtime = scene("browser");
    the_page_hears(&mut runtime);
    said(
        &mut runtime,
        json!({"type": "control", "controller": "you", "canOperate": true,
            "dialog": {"type": "prompt", "message": "A name?", "defaultValue": ""}}),
    );
    let [x, y, _, _] = element(&runtime, "browser-dialog-backdrop").rect;
    does_nothing(
        &mut runtime,
        x + 5.0,
        y + 5.0,
        0.0,
        "beside the page's question",
    );
    let (x, y) = edge(&runtime, "browser-dialog");
    does_nothing(&mut runtime, x, y, 40.0, "the page's question, dragged");
    runtime.click("browser-dialog-answer");
    crate::enter_text(&mut runtime, "tide");
    let before = asked(&runtime).len();
    runtime.click("browser-dialog:Accept");
    rest(&mut runtime);
    let sent = asked(&runtime).split_off(before).join("\n");
    assert!(sent.contains("tide"), "{sent}");
}

#[test]
fn a_page_s_sign_in_keeps_presses_from_the_page() {
    let mut runtime = scene("browser-sign-in");
    rest(&mut runtime);
    let [x, y, _, _] = element(&runtime, "browser-sign-in-backdrop").rect;
    does_nothing(&mut runtime, x + 5.0, y + 5.0, 0.0, "beside the sign-in");
    let (x, y) = edge(&runtime, "browser-sign-in");
    does_nothing(&mut runtime, x, y, 40.0, "the sign-in, dragged");
}

#[test]
fn the_cards_for_files_keep_presses_from_the_page() {
    let mut runtime = scene("browser-files");
    rest(&mut runtime);
    for key in ["browser-files", "browser-download:d1"] {
        let (x, y) = edge(&runtime, key);
        does_nothing(&mut runtime, x, y, 0.0, key);
        does_nothing(&mut runtime, x, y, 40.0, key);
    }
    for id in ["d5", "d6", "d7", "d8"] {
        said(
            &mut runtime,
            json!({"type": "download", "id": id, "fileName": id, "sizeBytes": 1}),
        );
    }
    let (x, y) = edge(&runtime, "browser-downloads:more");
    does_nothing(&mut runtime, x, y, 0.0, "the word of more downloads");
}

#[test]
fn the_find_bar_keeps_a_press_from_the_button_under_it() {
    let mut runtime = scene("thread-find");
    rest(&mut runtime);
    let [left, top, wide, high] = element(&runtime, "thread-find").rect;
    // The keys are in the bar's field, as after Ctrl or ⌘ with F.
    let field = field_of(&runtime, "thread-find");
    runtime.click(&field);
    rest(&mut runtime);
    // The transcript is rolled until one of its buttons is under the bar.
    for _ in 0..80 {
        if over_a_button(&runtime, "thread-find").is_some() {
            break;
        }
        runtime.wheel(left + wide / 2.0, top + high + 200.0, 12.0);
        rest(&mut runtime);
    }
    let Some((x, y, under)) = over_a_button(&runtime, "thread-find") else {
        panic!("nothing under the bar: {}", pressables(&runtime));
    };
    let before = keys_at(&runtime);
    does_nothing(
        &mut runtime,
        x,
        y,
        0.0,
        &format!("the find bar over {under}"),
    );
    assert_eq!(keys_at(&runtime), before, "the find bar over {under}");
}

/// The one question here that was safe already: nothing behind it is pressed.
#[test]
fn the_question_before_a_delete_keeps_every_press() {
    let mut runtime = scene("delete-thread");
    rest(&mut runtime);
    let (x, y) = edge(&runtime, "delete-thread");
    does_nothing(&mut runtime, x, y, 0.0, "the question");
    let card = element(&runtime, "delete-thread").rect;
    let beside = (runtime.elements().into_iter())
        .find(|one| {
            let [x, _, w, h] = one.rect;
            one.role == "button" && x + w < card[0] && h > 0.0
        })
        .expect("a button beside the question");
    let [x, y, w, h] = beside.rect;
    let what = format!("beside the question, over {}", beside.path);
    does_nothing(&mut runtime, x + w / 2.0, y + h / 2.0, 0.0, &what);
    assert!(runtime.find("delete-thread").is_some(), "it still asks");
}

#[test]
fn a_question_that_stands_aside_keeps_presses_and_takes_no_keys() {
    let mut runtime = scene("tools");
    runtime.click("message");
    crate::enter_text(&mut runtime, "be");
    runtime.update(|app, _| talia_native::scenes::ssh_aside(app));
    rest(&mut runtime);
    let Some((x, y, under)) = over_a_button(&runtime, "ssh-question") else {
        panic!("nothing under the question: {}", pressables(&runtime));
    };
    does_nothing(
        &mut runtime,
        x,
        y,
        0.0,
        &format!("the question over {under}"),
    );
    // The keys stayed where they were, and its own field takes them once it is pressed.
    crate::enter_text(&mut runtime, "ta");
    let draft = crate::window::main_of(&runtime).draft.text.to_string();
    assert!(draft.ends_with("beta"), "{draft}, pressed over {under}");
    let field = field_of(&runtime, "ssh-question");
    runtime.click(&field);
    crate::enter_text(&mut runtime, "tide");
    let asked = runtime.state.ssh.asked();
    let typed = asked.map(|(one, _)| one.answer.text.to_string());
    assert_eq!(typed.as_deref(), Some("tide"));
}
