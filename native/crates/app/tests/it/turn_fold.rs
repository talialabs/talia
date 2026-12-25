//! "Fold each turn's work": a finished turn is one line, which opens.

use talia_native::app::App;
use talia_native::app::pill::About;

use crate::window::main_of;
use crate::{scene_with, settle};
use rune::Runtime;
use talia_native::{SIZE, scenes};
use talia_native_client::thread::Kind;

fn turns(folder: &std::path::Path) -> Runtime<App> {
    // Tall enough for all of it, so the first turn's line can be pressed without scrolling.
    let tall = (SIZE.0, 2_000.0);
    scene_with(folder.to_path_buf(), "turn-fold", tall, || scenes::NOW)
}

fn rows(runtime: &Runtime<App>) -> Vec<String> {
    { main_of(runtime).rows.iter() }
        .map(|entry| entry.row.key().to_owned())
        .collect()
}

#[test]
fn a_finished_turn_is_one_line_that_opens_and_a_failed_one_starts_open() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = turns(home.path());
    let shut = rows(&runtime);
    for key in ["turn-fold:r1", "turn-fold:r2", "turn-fold:r3"] {
        assert!(shut.iter().any(|row| row == key), "{shut:?}");
    }
    assert!(
        !shut.iter().any(|row| row == "look" || row == "draw"),
        "{shut:?}"
    );
    // The one that failed tells why without being opened, and the running one is not folded.
    assert!(!shut.iter().any(|row| row == "turn-fold:r4"), "{shut:?}");
    for words in ["Stopped by you.", "The provider closed the connection."] {
        let shown = format!("{:?}", runtime.elements());
        assert!(shown.contains(words), "no {words}");
    }
    let elements = runtime.elements();
    let paths: Vec<String> = elements.iter().map(|one| one.path.to_string()).collect();
    let fold = { paths.iter() }
        .find(|path| path.contains("turn-fold:r1") && path.ends_with("/fold"))
        .unwrap_or_else(|| panic!("no line of the first turn in {paths:#?}"))
        .clone();
    runtime.click(&fold);
    settle(&mut runtime);
    let opened = rows(&runtime);
    assert!(
        opened
            .iter()
            .any(|row| row == "group:look" || row == "look"),
        "{opened:?}"
    );
    runtime.click(&fold);
    settle(&mut runtime);
    assert_eq!(rows(&runtime), shut);
}

#[test]
fn a_running_turns_work_stands_under_its_line_which_opens_it() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = turns(home.path());
    let shut = rows(&runtime);
    let at = |rows: &[String], key: &str| rows.iter().position(|row| row == key);
    // Only the end of the work shows, under the line, and none of it is grouped.
    assert!(at(&shut, "working") < at(&shut, "dates"), "{shut:?}");
    assert!(
        at(&shut, "dates").is_some() && at(&shut, "tides").is_none(),
        "{shut:?}"
    );
    let elements = runtime.elements();
    let line = { elements.iter() }
        .map(|one| one.path.to_string())
        .find(|path| path.ends_with("/history"))
        .expect("the running turn's line");
    runtime.click(&line);
    settle(&mut runtime);
    let open = rows(&runtime);
    assert!(at(&open, "working") < at(&open, "tides"), "{open:?}");
    runtime.click(&line);
    settle(&mut runtime);
    assert_eq!(rows(&runtime), shut);
}

/// While the thread stands at a limit the strip says it, and the turn's line only how it ended.
#[test]
fn a_turn_a_limit_ended_says_so_once() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_with(home.path().to_path_buf(), "limited", SIZE, || scenes::NOW);
    let shown = |runtime: &Runtime<App>| -> Vec<String> {
        (runtime.elements().iter())
            .filter(|one| !one.exiting)
            .flat_map(|one| [one.label.as_deref(), one.text.as_deref()])
            .flatten()
            .map(str::to_owned)
            .collect()
    };
    for (one, labs) in [(false, false), (true, false), (false, true)] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("main");
            main.keep_preference("oneFoldPerTurn", one.into());
            main.keep_preference("turnWorkFoldEnabled", labs.into());
        });
        settle(&mut runtime);
        let shown = shown(&runtime).join("\n");
        assert!(runtime.find("limit-line").is_some());
        // Without work to fold there is a line only in Labs.
        assert_eq!(shown.contains("Limited at"), labs, "{shown}");
        assert!(!shown.contains("rate limit reached"), "{shown}");
        assert!(!shown.contains("This turn is paused"), "{shown}");
    }
}

fn keep(runtime: &mut Runtime<App>, key: &str, value: bool) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference(key, value.into());
    });
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> usize {
    let elements = runtime.elements();
    { elements.iter() }
        .filter(|one| {
            one.text
                .as_deref()
                .is_some_and(|text| text.starts_with(words))
        })
        .count()
}

#[test]
fn a_steered_turn_has_one_line_and_with_the_setting_off_one_for_each_message() {
    let home = tempfile::tempdir().expect("a folder");
    let tall = (SIZE.0, 2_000.0);
    let mut runtime = scene_with(home.path().to_path_buf(), "one-fold", tall, || scenes::NOW);
    // A short word before one that was sent in folds with the work; an answer stays.
    let one = ["ask", "blue", "turn-fold:r1", "coloured", "legend", "done"];
    assert_eq!(rows(&runtime), one);
    assert_eq!(
        (says(&runtime, "Worked for"), says(&runtime, "Continued")),
        (1, 0)
    );
    runtime.click("turn-fold:r1/fold");
    settle(&mut runtime);
    let open = rows(&runtime);
    let at = |key: &str| open.iter().position(|row| row == key);
    assert!(
        at("turn-fold:r1") < at("plan") && at("plan") < at("done"),
        "{open:?}"
    );
    assert!(at("turn-fold:r1") < at("coloured"), "{open:?}");
    runtime.click("turn-fold:r1/fold");
    settle(&mut runtime);
    assert_eq!(rows(&runtime), one);

    keep(&mut runtime, "oneFoldPerTurn", false);
    assert_eq!(
        (says(&runtime, "Worked for"), says(&runtime, "Continued")),
        (1, 2)
    );
}

/// The running turn's rows are the same with one line for each finished turn and without.
#[test]
fn only_finished_turns_change_with_the_setting() {
    let home = tempfile::tempdir().expect("a folder");
    let tall = (SIZE.0, 2_000.0);
    let scene = "one-fold-endings";
    let mut runtime = scene_with(home.path().to_path_buf(), scene, tall, || scenes::NOW);
    let running = |runtime: &Runtime<App>| {
        let rows = &main_of(runtime).rows;
        let from = rows.iter().position(|entry| entry.row.key() == "ask-4");
        let rows = rows[from.expect("its message")..].iter();
        rows.map(|entry| entry.row.clone()).collect::<Vec<_>>()
    };
    let on = running(&runtime);
    assert!(on.len() > 3);
    // Those before it have their line, in the web app's words: one that failed only worked.
    for (words, times) in [
        ("Worked for", 2),
        ("You stopped after", 1),
        ("Stopped at", 0),
        ("Failed after", 0),
    ] {
        assert_eq!(says(&runtime, words), times, "{words}");
    }
    // The error keeps its row. That the user stopped a turn is only on its closed line.
    let has = |runtime: &Runtime<App>, key: &str| rows(runtime).iter().any(|row| row == key);
    assert!(has(&runtime, "broke") && !has(&runtime, "send"));
    assert!(!has(&runtime, "stop"));
    runtime.click("turn-fold:r2/fold");
    settle(&mut runtime);
    assert!(has(&runtime, "stop") && has(&runtime, "draw"));
    keep(&mut runtime, "oneFoldPerTurn", false);
    assert_eq!(running(&runtime), on);
    assert_eq!(says(&runtime, "Stopped at"), 0);
    keep(&mut runtime, "turnWorkFoldEnabled", true);
    assert_ne!(running(&runtime), on);
}

/// An answer between two steers is there without opening anything; work is opened to.
#[test]
fn a_message_of_a_steered_turn_is_gone_to_where_it_stands() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_with(home.path().to_path_buf(), "one-fold", SIZE, || scenes::NOW);
    let main = runtime.state.main_mut().expect("main");
    let mut view = main.view.clone();
    let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
    let mut items = thread.items.to_vec();
    for item in &mut items {
        let id = item.id.clone();
        std::sync::Arc::make_mut(item).message = Some(format!("message-{id}"));
    }
    thread.items = items.into();
    let id = thread.id.clone();
    view.thread = Some(std::sync::Arc::new(thread));
    main.show_at_once(view);
    settle(&mut runtime);
    let shut = rows(&runtime);
    for (item, opens) in [("coloured", false), ("plan", true)] {
        let main = runtime.state.main_mut().expect("main");
        main.open_at(&id, Some(format!("message-{item}")));
        settle(&mut runtime);
        assert_eq!(main_of(&runtime).found_row(), Some(item));
        let now = rows(&runtime);
        assert!(now.iter().any(|row| row == item), "{now:?}");
        assert_eq!(now != shut, opens, "{item}");
    }
}

/// The chip at the end of the running turn's line: its path and name.
fn chip(runtime: &Runtime<App>) -> (String, String) {
    let elements = runtime.elements();
    let chip = { elements.iter() }
        .find(|one| !one.exiting && one.path.to_string().ends_with("/trouble"))
        .expect("a chip on the line");
    let name = chip.label.clone().unwrap_or_default();
    (chip.path.to_string(), name)
}

#[test]
fn a_running_turns_line_says_what_waits_and_goes_there_without_answering_it() {
    let home = tempfile::tempdir().expect("a folder");
    let low = (SIZE.0, 420.0);
    let mut runtime = scene_with(home.path().to_path_buf(), "fold-approval", low, || {
        scenes::NOW
    });
    // Its line is at the end. Wheeled up to that of the turn, the window is too low to show both.
    let at = rows(&runtime).iter().position(|row| row == "publish");
    let at = at.expect("the approval's row");
    let seen = |runtime: &Runtime<App>| main_of(runtime).navigate.seen.clone();
    // Closed, the pill leaves the conversation its place.
    runtime.update(|app, _| app.main_mut().expect("main").turn_pill(About::Approval));
    settle(&mut runtime);
    for _ in 0..20 {
        if !seen(&runtime).contains(&at) {
            break;
        }
        runtime.wheel(600.0, 180.0, 40.0);
        settle(&mut runtime);
    }
    let before = seen(&runtime);
    assert!(!before.contains(&at), "{at} in {before:?}");
    let (path, name) = chip(&runtime);
    assert_eq!(name, "Approve git push. Scroll to approval");
    // `click` would first take the conversation back to its end, where the card is.
    let (x, y) = runtime.find(&path).expect("the chip");
    crate::double_press::press(&mut runtime, [x, y]);
    settle(&mut runtime);
    let waits = main_of(&runtime).thread().is_some_and(|thread| {
        { thread.items.iter() }
            .any(|item| matches!(&item.kind, Kind::Approval(approval) if approval.waiting.pending))
    });
    assert!(waits, "the chip answered the request");
    let after = seen(&runtime);
    assert!(after.contains(&at), "{at}: {before:?} -> {after:?}");
}

#[test]
fn the_chip_of_a_question_opens_it_and_gives_the_field_the_keyboard() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_with(home.path().to_path_buf(), "fold-question", SIZE, || {
        scenes::NOW
    });
    runtime.update(|app, tx| {
        app.main_mut().expect("main").turn_pill(About::Asked);
        tx.blur();
    });
    settle(&mut runtime);
    assert!(!main_of(&runtime).pill_is_open(About::Asked));
    let (path, name) = chip(&runtime);
    assert!(name.ends_with(". Answer over the message field"), "{name}");
    runtime.click(&path);
    settle(&mut runtime);
    assert!(main_of(&runtime).pill_is_open(About::Asked));
    let elements = runtime.elements();
    let focused = elements
        .iter()
        .find(|one| one.focused)
        .expect("the keyboard");
    assert_eq!(focused.role, "textbox", "{}", focused.path);
}

#[test]
fn the_line_says_that_the_setup_failed() {
    let home = tempfile::tempdir().expect("a folder");
    let runtime = scene_with(home.path().to_path_buf(), "fold-setup", SIZE, || {
        scenes::NOW
    });
    assert_eq!(says(&runtime, "Setup failed"), 1);
    chip(&runtime);
}

#[test]
fn a_long_unfolded_group_scrolls_by_itself_and_a_step_tells_its_time_on_the_pointers_arrival() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = scene_with(home.path().to_path_buf(), "long-group", SIZE, || {
        scenes::NOW
    });
    let elements = runtime.elements();
    let room = { elements.iter() }
        .find(|one| one.role == "region" && one.label.as_deref() == Some("Tool calls"))
        .expect("the room of the steps");
    let high = room.rect[3];
    assert!((200.0..=288.0).contains(&high), "{high} points high");
    // The time of each step stands ready, and shows only under the pointer.
    let time = talia_native_client::time::clock(scenes::NOW - 80_000, scenes::NOW);
    let shows = |runtime: &Runtime<App>| -> Vec<(String, bool)> {
        (runtime.elements().iter())
            .filter(|one| one.path.contains("/step-") && one.text.as_deref() == Some(&*time))
            .map(|one| (one.path.clone(), one.opacity > 0.5))
            .collect()
    };
    let rest = shows(&runtime);
    assert!(
        !rest.is_empty() && rest.iter().all(|(_, seen)| !seen),
        "{rest:?}"
    );
    let (top, bottom) = (room.rect[1], room.rect[1] + high);
    let step = { elements.iter() }
        .filter(|one| one.path.contains("/step-") && one.path.ends_with("/work"))
        .find(|one| one.rect[1] >= top && one.rect[1] + one.rect[3] <= bottom)
        .expect("a step in sight");
    let [x, y, w, h] = step.rect;
    runtime.pointer_move(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    let seen = shows(&runtime);
    assert_eq!(seen.iter().filter(|(_, seen)| *seen).count(), 1, "{seen:?}");
}
