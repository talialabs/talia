//! What only the user can do, in the pill, and the "Done" that says they did it.

use std::sync::Arc;

use rune::{ElementInfo, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::background::{RunState, Task};
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{Item, Kind, RunStatus, RunTimes, Status, ThreadView};
use talia_native_client::{Action, Event};

use crate::double_press::{middle, places, press};
use crate::window::{actions, main_of};
use crate::{FRAME, enter_text, scene, scene_in, settle, still};

const MOVE: &str = "Approve the move to the new address";

fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("paired").heard(event));
    settle(runtime);
}

fn sent(runtime: &Runtime<App>) -> Vec<Outgoing> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { thread, message } => {
            assert_eq!(thread, "t1");
            Some(message.clone())
        }
        _ => None,
    });
    sent.collect()
}

/// What the closed pill asks for, if anything.
fn asks(runtime: &Runtime<App>) -> Option<String> {
    main_of(runtime).background_lines().0?.detail
}

/// The server says something else of the thread and what it left running. While a turn runs the
/// thread's row has no list of that: it is with the thread itself.
fn server_says(runtime: &mut Runtime<App>, say: impl FnOnce(&mut ThreadView, &mut Vec<Task>)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        let shell = Arc::make_mut(&mut view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == "t1");
        let row = Arc::make_mut(row.expect("its row"));
        let mut tasks = match &row.background {
            Some(tasks) => tasks.to_vec(),
            None => thread.work.agents[0].1.clone(),
        };
        say(&mut thread, &mut tasks);
        let running = |run: &RunTimes| run.status == RunStatus::Running;
        row.background = (!thread.runs.iter().any(running)).then(|| tasks.clone().into());
        let work = Arc::make_mut(&mut thread.work);
        work.agents = vec![("agent".to_owned(), tasks)];
        work.active_agent = None;
        let runs = thread.runs.iter().zip(1..).map(|(run, ordinal)| RunState {
            id: run.id.clone(),
            ordinal,
            status: if running(run) { "running" } else { "completed" }.to_owned(),
        });
        work.runs = runs.collect();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The message in a turn of its own.
fn turn(thread: &mut ThreadView, message: &Outgoing, status: RunStatus) {
    let mut runs = thread.runs.to_vec();
    runs.retain(|run| run.id != "r2");
    let run = RunTimes {
        id: "r2".into(),
        status,
        ..runs.last().expect("a turn").clone()
    };
    runs.push(run);
    thread.runs = runs.into();
    let mut items = thread.items.to_vec();
    items.retain(|item| item.message.as_deref() != Some(&*message.id));
    let asked = { items.iter() }.find(|item| matches!(item.kind, Kind::User { .. }));
    items.push(Arc::new(Item {
        id: "done".into(),
        run: Some("r2".into()),
        status: Status::Done,
        message: Some(message.id.clone()),
        ..Item::clone(asked.expect("a message"))
    }));
    thread.items = items.into();
}

fn press_done(runtime: &mut Runtime<App>) -> Outgoing {
    let before = sent(runtime).len();
    // What is new to do stands open already.
    if runtime.find("action-done").is_none() {
        runtime.click("pill-line");
        settle(runtime);
    }
    rest(runtime);
    runtime.click("action-done");
    settle(runtime);
    let mut all = sent(runtime);
    assert_eq!(all.len(), before + 1);
    all.pop().expect("a message")
}

/// Until the pill answers a press: what came under a hand is not pressed.
fn rest(runtime: &mut Runtime<App>) {
    for _ in 0..60 {
        runtime.frame(FRAME);
    }
}

fn shown(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    let all = runtime.elements().into_iter();
    all.filter(|one| !one.exiting)
        .find(|one| one.key.as_deref() == Some(key))
}

fn read(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter_map(|one| one.text)
        .collect()
}

fn accepted(runtime: &mut Runtime<App>, message: &Outgoing) {
    let event = Event::Sent {
        thread: "t1".to_owned(),
        message: message.clone(),
        sequence: 7,
    };
    hear(runtime, event);
}

/// The closed pill counts what runs beside it, and the opened one lists exactly those, next to the
/// command that waits.
#[test]
fn the_count_is_that_of_the_list() {
    for (name, count) in [("action", 0), ("action-beside", 2)] {
        let mut runtime = scene(name);
        let said = format!("+{count} running");
        let line = shown(&runtime, "pill-line").and_then(|line| line.accessible_name);
        assert_eq!(line.expect("a pill").contains("running"), count > 0);
        assert_eq!(read(&runtime).contains(&said), count > 0);
        runtime.click("pill-line");
        settle(&mut runtime);
        let entries = runtime.elements().into_iter();
        let entries = entries
            .filter_map(|one| one.key)
            .filter(|key| key.starts_with("entry:"));
        assert_eq!(entries.count(), count + 1);
        let waits = read(&runtime)
            .into_iter()
            .filter(|words| words == "Waiting for you");
        assert_eq!(waits.count(), 1);
    }
}

#[test]
fn done_is_a_message_and_the_mark_goes_at_once() {
    let mut runtime = scene("action-beside");
    assert_eq!(asks(&runtime).as_deref(), Some(MOVE));
    runtime.click("message");
    enter_text(&mut runtime, "And then");
    settle(&mut runtime);
    let message = press_done(&mut runtime);
    assert_eq!(message.text, format!("Done: {MOVE}"));
    assert_eq!(message.done, ["move"]);
    assert!(!message.queue);
    assert_eq!(asks(&runtime), None);
    // It runs on, as the agent's.
    let (_, own) = main_of(&runtime).background_lines();
    assert_eq!(own.expect("a line").tasks.len(), 3);
    assert!(read(&runtime).contains(&message.text));
    // What is being written has nothing to do with it.
    assert_eq!(main_of(&runtime).draft.text, "And then");

    // The server takes the mark down. The agent has looked, and sets it again.
    accepted(&mut runtime, &message);
    server_says(&mut runtime, |_, tasks| tasks[0].needs_user = false);
    assert_eq!(asks(&runtime), None);
    server_says(&mut runtime, |_, tasks| {
        tasks[0].needs_user = true;
        tasks[0].needs_user_at = Some("2026-12-21T12:01:00Z".to_owned());
    });
    assert_eq!(asks(&runtime).as_deref(), Some(MOVE));
}

/// As every message that is sent: it does not run in from below.
#[test]
fn done_stands_in_its_place_in_the_first_frame() {
    let mut runtime = scene_in("action", (1_000.0, 560.0), crate::goes_on);
    if runtime.find("action-done").is_none() {
        runtime.click("pill-line");
        settle(&mut runtime);
    }
    rest(&mut runtime);
    runtime.click("action-done");
    let message = sent(&runtime).pop().expect("a message");
    let stands = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let words = all.find(|one| one.text.as_deref() == Some(message.text.as_str()));
        let words = words.expect("its words");
        (words.rect[1], words.opacity * words.layer_opacity)
    };
    let (top, seen) = stands(&runtime);
    assert!(seen > 0.99, "at {seen}");
    settle(&mut runtime);
    let (rests, _) = stands(&runtime);
    assert!((top - rests).abs() < 0.75, "from {top} to {rests}");
}

/// While a turn runs it goes into it or behind it, as the setting has it for every message.
#[test]
fn during_a_turn_it_goes_as_any_message() {
    for (setting, queued) in [("steer", false), ("queue", true)] {
        let mut runtime = scene("action");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("paired");
            main.keep_preference("followUpBehavior", json!(setting));
        });
        let earlier = Outgoing {
            id: "earlier".to_owned(),
            ..Outgoing::default()
        };
        server_says(&mut runtime, |thread, _| {
            turn(thread, &earlier, RunStatus::Running);
        });
        assert!(main_of(&runtime).is_running());
        let message = press_done(&mut runtime);
        assert_eq!(message.queue, queued, "{setting}");
        assert_eq!(asks(&runtime), None, "{setting}");
        // It stays away while the turn goes on, and with an agent that sets it again it is back.
        accepted(&mut runtime, &message);
        server_says(&mut runtime, |_, _| {});
        assert_eq!(asks(&runtime), None, "{setting}");
        server_says(&mut runtime, |_, tasks| {
            tasks[0].needs_user_at = Some("2026-12-21T12:01:00Z".to_owned());
        });
        assert_eq!(asks(&runtime).as_deref(), Some(MOVE), "{setting}");
    }
}

/// The mark is set again before the list without it was seen: another time is another wait.
#[test]
fn a_mark_set_anew_is_shown() {
    let mut runtime = scene("action");
    let message = press_done(&mut runtime);
    accepted(&mut runtime, &message);
    server_says(&mut runtime, |_, tasks| {
        tasks[0].needs_user_at = Some("2026-12-21T12:01:00Z".to_owned());
    });
    assert_eq!(asks(&runtime).as_deref(), Some(MOVE));
}

#[test]
fn a_done_that_does_not_arrive_brings_the_mark_back() {
    for (maybe_arrived, says) in [
        (
            false,
            "\u{201c}Done\u{201d} was not sent. The connection broke.",
        ),
        (
            true,
            "It is not known whether \u{201c}Done\u{201d} was sent. The connection broke.",
        ),
    ] {
        let mut runtime = scene("action");
        let message = press_done(&mut runtime);
        let failed = Event::NotSent {
            thread: "t1".to_owned(),
            message: message.clone(),
            reason: "The connection broke.".to_owned(),
            maybe_arrived,
        };
        hear(&mut runtime, failed);
        assert_eq!(asks(&runtime).as_deref(), Some(MOVE));
        let main = main_of(&runtime);
        assert!(
            main.notice
                .as_deref()
                .is_some_and(|said| said.starts_with(says))
        );
        // Its words are not the user's to send again.
        assert_eq!(main.draft.text, "");
        assert!(!read(&runtime).contains(&message.text));
        // The button is there for another try.
        assert_eq!(press_done(&mut runtime).done, ["move"]);
        assert_eq!(asks(&runtime), None);
    }
}

/// A server that knows nothing of `doneTaskIds` leaves the mark to the agent.
#[test]
fn with_another_server_the_mark_is_back_if_the_agent_leaves_it() {
    let mut runtime = scene("action");
    let message = press_done(&mut runtime);
    accepted(&mut runtime, &message);
    server_says(&mut runtime, |thread, _| {
        turn(thread, &message, RunStatus::Running)
    });
    assert_eq!(asks(&runtime), None);
    server_says(&mut runtime, |thread, _| {
        turn(thread, &message, RunStatus::Completed)
    });
    assert_eq!(asks(&runtime).as_deref(), Some(MOVE));
}

/// Each thing has its own "Done", and one says nothing of the other.
#[test]
fn of_two_things_one_is_done() {
    let mut runtime = scene("action-two");
    runtime.click("pill-line");
    settle(&mut runtime);
    rest(&mut runtime);
    let button = |runtime: &Runtime<App>| middle(places(runtime, "action-done")[0]);
    let at = button(&runtime);
    press(&mut runtime, at);
    // The button of the other comes to where this one was: the second press of a double click is
    // not for it, wherever it is by then.
    let at = button(&runtime);
    press(&mut runtime, at);
    settle(&mut runtime);
    let sent = sent(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].done.len(), 1);
    let left = asks(&runtime).expect("the other");
    assert!(!left.contains('\u{b7}'), "{left}");
    assert!(!sent[0].text.ends_with(&left));
}

/// In a low window the buttons of the only thing to do stand still while the rest scrolls. Where
/// there is room, or are several, they stand with what they are for.
#[test]
fn the_buttons_stay_in_sight() {
    let foot = |runtime: &Runtime<App>| {
        let key = format!("{}-foot", main_of(runtime).pill_key());
        shown(runtime, &key).is_some()
    };
    let open = |name: &str, size: (f32, f32)| {
        still::forget();
        scene_in(name, size, || scenes::NOW)
    };
    assert!(!foot(&open("action-open", (1000.0, 1000.0))));
    assert!(!foot(&open("action-two-open", (700.0, 480.0))));
    let mut runtime = open("action-open", (700.0, 420.0));
    assert!(foot(&runtime));
    let places = |runtime: &Runtime<App>| {
        ["action-done", "action-link"].map(|key| {
            let one = shown(runtime, key).expect("a button");
            assert_eq!(one.rect, one.visible, "{key}");
            one.rect
        })
    };
    let before = places(&runtime);
    let words = shown(&runtime, "action:move").expect("the words").rect;
    runtime.update(|_, tx| tx.scroll_to_instant("pill-more", 0.0, 60.0));
    settle(&mut runtime);
    assert_eq!(places(&runtime), before);
    let after = shown(&runtime, "action:move").expect("the words").rect;
    assert!(after[1] < words[1], "{after:?}");
}
