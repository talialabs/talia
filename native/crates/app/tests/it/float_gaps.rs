//! The empty places of a floating thing take the press: nothing underneath has it.

use std::sync::Arc;

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native_client::thread::Kind;

use crate::window::main_of;
use crate::{FRAME, scene, settle};

fn press_at(runtime: &mut Runtime<App>, x: f32, y: f32) {
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    // What listens for the selection hears of it a frame later.
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

fn drawn(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    crate::dictation::drawn(runtime, key).unwrap_or_else(|| panic!("no {key}"))
}

/// "Cite" over a selection of the whole answer of the scene, on a server that has side chats.
fn toolbar(long: bool) -> Runtime<App> {
    let mut runtime = scene("cite");
    runtime.update(move |app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["sideChats"] = json!(true);
        main.set_config(&config);
        if long {
            let mut view = main.view.clone();
            let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
            let mut items = thread.items.to_vec();
            let answer = items.iter_mut().find(|item| item.id == "source");
            Arc::make_mut(answer.expect("the answer")).kind = Kind::Assistant {
                text: "The lamp turns slowly. ".repeat(400),
                streaming: false,
            };
            thread.items = items.into();
            view.thread = Some(Arc::new(thread));
            main.show(view, tx);
        }
    });
    settle(&mut runtime);
    runtime.update(|_, tx| tx.select_all_text("text:source"));
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    let cited = main_of(&runtime).citable().expect("a selection");
    assert_eq!(cited.too_long(), long);
    runtime
}

#[test]
fn a_press_between_cite_and_the_side_chat_keeps_the_selection() {
    let mut runtime = toolbar(false);
    let [x, y, width, height] = drawn(&runtime, "cite");
    let side = drawn(&runtime, "ask-side");
    assert!(side[0] > x + width + 2.0, "a gap: {side:?}");
    press_at(&mut runtime, x + width + 2.0, y + height / 2.0);
    assert!(main_of(&runtime).citable().is_some(), "the selection went");
    assert!(runtime.find("cite").is_some(), "the buttons went");
}

#[test]
fn a_press_on_a_selection_too_long_to_cite_keeps_it() {
    for key in ["cite", "ask-side"] {
        let mut runtime = toolbar(true);
        let [x, y, width, height] = drawn(&runtime, key);
        press_at(&mut runtime, x + width / 2.0, y + height / 2.0);
        assert!(
            main_of(&runtime).citable().is_some(),
            "{key}: the selection went"
        );
    }
}

/// A recording of one thread, seen as the pill from another, over two tabs.
fn pill() -> Runtime<App> {
    let (mut runtime, _mic) = crate::dictation::ready();
    let threads = main_of(&runtime).view.shell.threads.iter();
    let threads: Vec<_> = threads.map(|one| one.id.clone()).collect();
    for thread in &threads {
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_in_tab(thread);
        settle(&mut runtime);
    }
    let (_, second) = crate::dictation::two_threads(&runtime);
    crate::dictation::click(&mut runtime, "dictate");
    crate::dictation::open(&mut runtime, &second);
    runtime.frame(FRAME);
    runtime
}

fn open_thread(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).thread_id().map(str::to_owned)
}

#[test]
fn a_press_on_the_edge_of_the_dictation_pill_opens_no_tab_under_it() {
    let mut runtime = pill();
    let [x, y, width, height] = drawn(&runtime, "pill");
    let open = open_thread(&runtime);
    for across in [x + 1.0, x + width - 1.0] {
        press_at(&mut runtime, across, y + height / 2.0);
        assert_eq!(open_thread(&runtime), open, "a press at {across}");
    }
}

#[test]
fn a_press_on_the_resting_microphone_of_the_pill_opens_no_tab_under_it() {
    let mut runtime = pill();
    // Finished, and the words still to come: the microphone takes no press.
    crate::dictation::click(&mut runtime, "dictation-away");
    let [x, y, width, height] = drawn(&runtime, "dictation-away");
    let open = open_thread(&runtime);
    press_at(&mut runtime, x + width / 2.0, y + height / 2.0);
    assert_eq!(open_thread(&runtime), open);
}

/// The places of `under` that the composer's menu covers with no row of its own.
fn empty_places(runtime: &Runtime<App>, under: &str) -> Vec<(f32, f32)> {
    let [x, y, width, height] = drawn(runtime, "suggestions");
    let [a, b, c, d] = drawn(runtime, under);
    let rows: Vec<_> = runtime
        .elements()
        .into_iter()
        .filter(|one| {
            one.key
                .as_deref()
                .is_some_and(|k| k.starts_with("suggestion:"))
        })
        .map(|one| one.rect)
        .collect();
    let (left, right) = (x.max(a) + 1.0, (x + width).min(a + c) - 1.0);
    let (top, bottom) = (y.max(b) + 1.0, (y + height).min(b + d) - 1.0);
    let mut places = Vec::new();
    for across in [left, (left + right) / 2.0, right] {
        for down in [top, (top + bottom) / 2.0, bottom] {
            let in_a_row = rows
                .iter()
                .any(|[x, y, w, h]| across >= *x && across <= x + w && down >= *y && down <= y + h);
            if left < right && top < bottom && !in_a_row {
                places.push((across, down));
            }
        }
    }
    places
}

#[test]
fn a_press_on_the_composers_menu_allows_nothing_underneath() {
    let (mut tried, mut through) = (0, Vec::new());
    // A narrow or low window puts the pending approval's buttons under the menu.
    let sizes = [
        (800.0, 480.0),
        (800.0, 520.0),
        (800.0, 600.0),
        (700.0, 520.0),
    ];
    for (width, height) in sizes {
        for sign in ["@", "/"] {
            for button in ["approve", "decline"] {
                let mut runtime = scene("approval");
                runtime.set_viewport((width, height), 1.0);
                settle(&mut runtime);
                runtime.click("message");
                runtime.key(rune::KeyEvent::from(rune::Key::Text(sign.to_owned())));
                settle(&mut runtime);
                if runtime.find(button).is_none() || runtime.find("suggestions").is_none() {
                    eprintln!("float_gaps {width}x{height} {sign}: no {button} or no menu");
                    continue;
                }
                let places = empty_places(&runtime, button);
                eprintln!(
                    "float_gaps {width}x{height} {sign}: menu {:?}, {button} {:?}, {} places",
                    drawn(&runtime, "suggestions"),
                    drawn(&runtime, button),
                    places.len()
                );
                for (x, y) in places {
                    if runtime.find("suggestions").is_none() {
                        break;
                    }
                    tried += 1;
                    let asked = crate::window::actions(&runtime).len();
                    press_at(&mut runtime, x, y);
                    let done = &crate::window::actions(&runtime)[asked..];
                    if !done.is_empty() {
                        eprintln!("float_gaps THROUGH {sign} {button} at {x},{y}: {done:?}");
                        through.push((width, height, sign, button, x, y));
                        break;
                    }
                }
            }
        }
    }
    assert!(tried > 0, "the menu lies over neither button");
    assert!(through.is_empty(), "{through:?}");
}

/// The pull request's short header is pinned over the page: what has scrolled under it.
#[test]
fn a_press_on_the_short_header_of_a_pull_request_deletes_no_branch() {
    use crate::pull_branch::{pass, read, sent, timed};
    use talia_native::pull_branch_scenes::behind;
    let mut runtime = timed("pull-branch");
    let mut merged = behind();
    merged["state"] = "merged".into();
    for who in ["capabilities", "viewerPermissions"] {
        merged[who]["actions"] = serde_json::json!(["revert", "delete-branch"]);
    }
    merged["capabilities"]["deleteBranch"] = true.into();
    runtime.state.main_mut().expect("main").refresh_pull();
    read(&mut runtime, merged);
    runtime.set_viewport((1200.0, 420.0), 1.0);
    settle(&mut runtime);
    let place = |runtime: &Runtime<App>, key: &str| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.key.as_deref() == Some(key));
        one.map(|one| one.rect)
    };
    // Scrolled until the button stands where the short header does.
    for _ in 0..6 {
        let at = place(&runtime, "pull-do:delete-branch").expect("the button");
        let off =
            16.0 + place(&runtime, "pull-framed").expect("the page")[1] - (at[1] + at[3] / 2.0);
        runtime.wheel(at[0] + at[2] / 2.0, 300.0, off);
        settle(&mut runtime);
    }
    let button = place(&runtime, "pull-do:delete-branch").expect("the button");
    let header = place(&runtime, "pull-short").expect("the short header");
    let (x, y) = (button[0] + button[2] / 2.0, button[1] + button[3] / 2.0);
    eprintln!("float_gaps pull: header {header:?}, button {button:?}");
    assert!(
        y > header[1] && y < header[1] + header[3],
        "the button is under the header"
    );
    press_at(&mut runtime, x, y);
    pass(&mut runtime, 800);
    press_at(&mut runtime, x, y);
    eprintln!("float_gaps pull: sent {:?}", sent(&runtime));
    assert!(sent(&runtime).is_empty());
}
