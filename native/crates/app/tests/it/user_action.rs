//! What only the user can do, in the pill, and the "Done" that says they did it.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::background::action::Action as Asks;
use talia_native_client::background::{RunState, Task};
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::requests::Reply;
use talia_native_client::send::{Outgoing, Picture};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::{Item, Kind, RunStatus, RunTimes, Status, ThreadView};
use talia_native_client::{Action, Event, Store, View};

use crate::double_press::{middle, places, press};
use crate::panes::{both, main_mut, path_in, press as press_in};
use crate::requests::ANSWER;
use crate::window::{actions, main_of, toasted};
use crate::{FRAME, enter_text, scene, scene_in, settle, still};

pub(crate) const MOVE: &str = "Approve the move to the new address";

/// What runs in the open thread waits for the user, as in the scene "action-open".
pub(crate) fn needs(runtime: &mut Runtime<App>) {
    let from = scene("action-open");
    let tasks = { main_of(&from).view.shell.threads.iter() }
        .find(|row| row.id == "t1")
        .and_then(|row| row.background.clone());
    still::forget();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let open = main.thread_id().expect("a thread").to_owned();
        let shell = Arc::make_mut(&mut view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == open);
        Arc::make_mut(row.expect("its row")).background = tasks;
        main.show_at_once(view);
    });
    settle(runtime);
    assert_eq!(asked(runtime).as_deref(), Some(MOVE));
    rest(runtime);
}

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
    server_said(runtime, say);
    settle(runtime);
}

/// The same before the window has come to rest.
fn server_said(runtime: &mut Runtime<App>, say: impl FnOnce(&mut ThreadView, &mut Vec<Task>)) {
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
}

/// What waits in the scene `from`, an approval or a question, comes into the open thread.
fn comes(runtime: &mut Runtime<App>, from: &str) {
    still::forget();
    let other = scene(from);
    let waits = |item: &&Arc<Item>| match &item.kind {
        Kind::Approval(asked) => asked.waiting.pending,
        Kind::Question(asked) => asked.waiting.pending,
        _ => false,
    };
    let thread = main_of(&other).thread().expect("a thread");
    let item = Arc::clone(thread.items.iter().find(waits).expect("what waits"));
    still::forget();
    server_says(runtime, |thread, _| {
        let mut items = thread.items.to_vec();
        items.push(item);
        thread.items = items.into();
    });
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
        let entries = |runtime: &Runtime<App>| {
            let entries = runtime.elements().into_iter().filter(|one| !one.exiting);
            let keys = entries.filter_map(|one| one.key);
            keys.filter(|key| key.starts_with("entry:")).count()
        };
        // It steps back behind what the user has to do.
        assert_eq!(entries(&runtime), 0);
        assert!(shown(&runtime, "action-work-stop").is_none());
        let folded = format!("Running in the background ({})", count + 1);
        assert!(read(&runtime).contains(&folded));
        rest(&mut runtime);
        runtime.click("action-work-fold");
        settle(&mut runtime);
        assert_eq!(entries(&runtime), count + 1);
        assert!(shown(&runtime, "action-work-stop").is_some());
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

/// So it does right after a message whose turn has not begun.
#[test]
fn after_a_message_it_goes_into_the_turn_of_that() {
    let mut runtime = scene("action");
    runtime.click("message");
    enter_text(&mut runtime, "Look at the door");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime).len(), 1);
    let message = press_done(&mut runtime);
    assert!(message.follows && !message.queue);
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

/// In a low window and in a narrow one what is pressed and written stands still and in full while
/// the words scroll; where there is room nothing scrolls.
#[test]
fn what_is_pressed_and_written_stays_in_sight() {
    let whole = |runtime: &Runtime<App>, key: &str| {
        let one = shown(runtime, key).unwrap_or_else(|| panic!("no {key}"));
        assert_eq!(one.rect, one.visible, "{key}");
        one.rect
    };
    for (name, size) in [
        ("action-open", (1000.0, 1000.0)),
        ("action-open", (400.0, 860.0)),
        ("action-two-open", (700.0, 480.0)),
        ("action-open", (700.0, 420.0)),
        ("action-plain-open", (400.0, 420.0)),
    ] {
        still::forget();
        let mut runtime = scene_in(name, size, || scenes::NOW);
        let keys = ["action-done", ANSWER, "answer"];
        let before = keys.map(|key| whole(&runtime, key));
        // Nor are the names of the buttons cut.
        for button in ["/action-done/", "/action-link/"] {
            let names = runtime.elements().into_iter().filter(|one| {
                one.path.contains(button) && one.text.as_ref().is_some_and(|text| !text.is_empty())
            });
            let cut: Vec<bool> = names.map(|one| one.text_cut).collect();
            assert!(!cut.contains(&true), "{name} {size:?}: {button}");
            let is_there = button == "/action-done/" || name != "action-plain-open";
            assert_eq!(!cut.is_empty(), is_there, "{name} {size:?}: {button}");
        }
        let words = shown(&runtime, "pill-more").expect("the words");
        if size.1 > 800.0 {
            // All of it but what lies under the border.
            let hidden = words.rect[3] - words.visible[3];
            assert!(hidden <= 2.0, "{name} {size:?}: {hidden}");
            // The group of the words lies under the pill's border with its empty rim. What is read
            // in it is whole.
            let need = main_of(&runtime).to_do_in_pill().expect("a need").1.key;
            let inside = format!("/action:{need}/");
            let read = runtime.elements().into_iter().filter(|one| {
                let has_words = one.text.as_ref().is_some_and(|text| !text.is_empty());
                !one.exiting && has_words && one.path.contains(&inside)
            });
            let read: Vec<ElementInfo> = read.collect();
            assert!(read.iter().any(|one| one.text.as_deref() == Some(MOVE)));
            for one in read {
                let mut sides = one.rect.iter().zip(one.visible);
                let seen = sides.all(|(side, seen)| (side - seen).abs() < 0.01);
                assert!(seen, "{name} {size:?}: {one:?}");
            }
        }
        runtime.update(|_, tx| tx.scroll_to_instant("pill-more", 0.0, 60.0));
        settle(&mut runtime);
        assert_eq!(keys.map(|key| whole(&runtime, key)), before, "{name}");
    }
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    rest(runtime);
    runtime.click(ANSWER);
    settle(runtime);
    enter_text(runtime, words);
    assert_eq!(field(runtime), words);
}

fn field(runtime: &Runtime<App>) -> String {
    main_of(runtime).answer_field.text.to_string()
}

fn press_send(runtime: &mut Runtime<App>) -> Vec<Outgoing> {
    let before = sent(runtime).len();
    rest(runtime);
    runtime.click("answer");
    settle(runtime);
    sent(runtime).split_off(before)
}

fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

/// The sentence in the pill.
fn asked(runtime: &Runtime<App>) -> Option<String> {
    let need = main_of(runtime).to_do_in_pill();
    need.map(|(_, need)| need.words)
}

/// Words about it say which thing they are about, and are no "Done": it waits on, and the card says
/// that they went.
#[test]
fn words_go_to_the_agent_and_it_waits_on() {
    for by_key in [false, true] {
        let mut runtime = scene("action-open");
        write(&mut runtime, "There is no such button");
        let message = if by_key {
            rest(&mut runtime);
            runtime.key(KeyEvent::from(Key::Enter));
            settle(&mut runtime);
            sent(&runtime).pop().expect("a message")
        } else {
            press_send(&mut runtime).pop().expect("a message")
        };
        let words = format!("About: {MOVE}\n\nThere is no such button");
        assert_eq!(message.text, words);
        assert!(message.done.is_empty());
        assert!(!message.queue);
        assert_eq!(asks(&runtime).as_deref(), Some(MOVE));
        assert_eq!(field(&runtime), "");
        let said = |runtime: &Runtime<App>, what: &str| {
            let said = format!("{what}: \u{201c}There is no such button\u{201d}");
            read(runtime).contains(&said)
        };
        assert!(said(&runtime, "Sending"));
        accepted(&mut runtime, &message);
        assert!(said(&runtime, "Sent to the agent"));
        // Nothing is there to be sent twice, and it can still be done.
        assert!(press_send(&mut runtime).is_empty());
        assert_eq!(press_done(&mut runtime).text, format!("Done: {MOVE}"));
        assert_eq!(asks(&runtime), None);
    }
}

/// The agent answers by asking for it another way: what was said is not said of that.
#[test]
fn what_was_said_goes_with_what_it_was_said_of() {
    let mut runtime = scene("action-told");
    assert!(shown(&runtime, "action-said").is_some());
    server_says(&mut runtime, |_, tasks| {
        tasks[0].needs_user_at = Some("2026-12-21T12:01:00Z".to_owned());
    });
    assert!(shown(&runtime, "action-said").is_none());
    assert!(shown(&runtime, "action-done").is_some());
}

#[test]
fn done_takes_the_words_along() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "It took two tries");
    let message = press_done(&mut runtime);
    assert_eq!(message.text, format!("Done: {MOVE}\n\nIt took two tries"));
    assert_eq!(message.done, ["move"]);
    assert_eq!((asks(&runtime), draft(&runtime).as_str()), (None, ""));

    let failed = Event::NotSent {
        thread: "t1".to_owned(),
        message,
        reason: "The connection broke.".to_owned(),
        maybe_arrived: false,
    };
    hear(&mut runtime, failed);
    assert_eq!(asks(&runtime).as_deref(), Some(MOVE));
    assert_eq!(field(&runtime), "It took two tries");
    assert_eq!(draft(&runtime), "");
}

/// Words that did not arrive stand in their field again, before what was written since, and the
/// card says why.
#[test]
fn words_that_do_not_arrive_come_back() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "First");
    let message = press_send(&mut runtime).pop().expect("a message");
    write(&mut runtime, "Second");
    let failed = Event::NotSent {
        thread: "t1".to_owned(),
        message,
        reason: "The connection broke.".to_owned(),
        maybe_arrived: false,
    };
    hear(&mut runtime, failed);
    assert_eq!(field(&runtime), "First\n\nSecond");
    assert!(shown(&runtime, "action-said").is_none());
    assert!(read(&runtime).contains(&"Not sent. The connection broke.".to_owned()));
    assert_eq!(draft(&runtime), "");
    let again = press_send(&mut runtime).pop().expect("a message");
    assert!(again.text.ends_with("\n\nFirst\n\nSecond"));
    assert!(shown(&runtime, "action-error").is_none());
}

/// The same work asks for something else while one writes: the words and the caret stay, a Return
/// that was on its way sends nothing, and what is sent then names the new thing.
#[test]
fn another_thing_for_the_same_work_keeps_the_words() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "Not");
    server_said(&mut runtime, |_, tasks| {
        tasks[0].needs_user_at = Some("2026-12-21T12:01:00Z".to_owned());
        tasks[0].action = Some(Asks {
            words: "Ask Rook to approve it".to_owned(),
            ..Asks::default()
        });
    });
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    assert_eq!(asked(&runtime).as_deref(), Some("Ask Rook to approve it"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(sent(&runtime).is_empty());
    enter_text(&mut runtime, " today");
    assert_eq!(field(&runtime), "Not today");
    let message = press_send(&mut runtime).pop().expect("a message");
    assert_eq!(message.text, "About: Ask Rook to approve it\n\nNot today");
}

/// What nobody has to do any more leaves its words with the message.
#[test]
fn the_words_about_a_thing_that_is_gone_are_with_the_message() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "Half a sentence");
    server_says(&mut runtime, |_, tasks| tasks[0].needs_user = false);
    assert_eq!(asked(&runtime), None);
    assert_eq!(field(&runtime), "");
    assert_eq!(draft(&runtime), "Half a sentence");
    assert!(sent(&runtime).is_empty());
}

/// One of two is shown at a time, each with its own words.
#[test]
fn each_of_two_things_has_its_own_words() {
    let mut runtime = scene("action-two-open");
    assert!(read(&runtime).contains(&"1 of 2".to_owned()));
    let first = asked(&runtime).expect("a need");
    write(&mut runtime, "About the first");
    rest(&mut runtime);
    runtime.click("ask-after");
    settle(&mut runtime);
    let second = asked(&runtime).expect("a need");
    assert_ne!(first, second);
    assert_eq!(field(&runtime), "");
    assert!(press_send(&mut runtime).is_empty());
    runtime.click("ask-before");
    settle(&mut runtime);
    assert_eq!(field(&runtime), "About the first");
    let message = press_send(&mut runtime).pop().expect("a message");
    assert_eq!(message.text, format!("About: {first}\n\nAbout the first"));
    // The first is still in front, and says what became of the words.
    assert_eq!(asked(&runtime), Some(first));
}

/// A question goes before what is to be done, unless one writes about that.
#[test]
fn a_question_goes_first() {
    let mut runtime = scene("action-open");
    comes(&mut runtime, "question");
    assert_eq!(asked(&runtime), None);
    assert!(main_of(&runtime).asks().is_some());
    assert!(read(&runtime).contains(&"1 of 2".to_owned()));

    still::forget();
    let mut runtime = scene("action-open");
    write(&mut runtime, "There is");
    comes(&mut runtime, "question");
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    assert_eq!(field(&runtime), "There is");
    assert!(read(&runtime).contains(&"2 of 2".to_owned()));
}

/// Gone to by an arrow, it stays in front of what waited then. What comes later goes first here
/// too, unless one writes.
#[test]
fn one_gone_to_makes_way_for_what_comes_later() {
    for writes in [false, true] {
        still::forget();
        let mut runtime = scene("action-open");
        comes(&mut runtime, "question");
        rest(&mut runtime);
        runtime.click("ask-after");
        settle(&mut runtime);
        server_says(&mut runtime, |_, _| {});
        assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
        if writes {
            write(&mut runtime, "There is");
        }
        comes(&mut runtime, "approval");
        assert_eq!(asked(&runtime).is_some(), writes);
        assert_eq!(shown(&runtime, "approve").is_some(), !writes);
        assert_eq!(draft(&runtime), "");
    }
}

/// Closed for later, it keeps nothing an agent asks out of the pill: not with words in its field,
/// nor where an arrow led to it, nor what waited behind it. The words wait with it.
#[test]
fn a_closed_one_makes_way_for_what_an_agent_asks() {
    for (asks, button) in [("approval", "approve"), ("question", "choice:0")] {
        for (by_hand, behind) in [(false, false), (false, true), (true, false), (true, true)] {
            let case = format!("{asks}, by hand: {by_hand}, behind: {behind}");
            still::forget();
            let mut runtime = scene(if by_hand {
                "action-two-open"
            } else {
                "action-open"
            });
            if by_hand {
                // The arrow leads past it. One that comes later would go first at once.
                if behind {
                    comes(&mut runtime, asks);
                }
                rest(&mut runtime);
                runtime.click("ask-after");
                settle(&mut runtime);
            } else {
                write(&mut runtime, "There is");
                if behind {
                    comes(&mut runtime, asks);
                }
            }
            assert!(asked(&runtime).is_some(), "{case}");
            rest(&mut runtime);
            runtime.click("pill-line");
            settle(&mut runtime);
            if !behind {
                assert!(shown(&runtime, "action-done").is_none(), "{case}");
                comes(&mut runtime, asks);
            }
            assert_eq!(asked(&runtime), None, "{case}");
            assert!(shown(&runtime, button).is_some(), "{case}");
            assert_eq!(draft(&runtime), "", "{case}");
            if by_hand {
                continue;
            }
            rest(&mut runtime);
            runtime.click("ask-after");
            settle(&mut runtime);
            assert_eq!(asked(&runtime).as_deref(), Some(MOVE), "{case}");
            assert_eq!(field(&runtime), "There is", "{case}");
        }
    }
}

/// One press on the arrow goes to one that was closed, also past one that is new.
#[test]
fn an_arrow_goes_to_a_closed_one_at_once() {
    let mut runtime = scene("action-open");
    runtime.click("pill-line");
    settle(&mut runtime);
    server_says(&mut runtime, |_, tasks| {
        tasks[1].needs_user = true;
        tasks[1].needs_user_at = Some("2026-12-21T12:01:00Z".to_owned());
    });
    let new = asked(&runtime).expect("the new one");
    assert_ne!(new, MOVE);
    assert!(shown(&runtime, "action-done").is_some());
    rest(&mut runtime);
    runtime.click("ask-after");
    settle(&mut runtime);
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    assert!(shown(&runtime, "action-done").is_some());
}

/// The second command waits for the same as the first.
fn both_wait(tasks: &mut [Task]) {
    tasks[1].needs_user = true;
    tasks[1].needs_user_at = Some("2026-12-21T12:01:00Z".to_owned());
    tasks[1].action = tasks[0].action.clone();
}

/// Two commands wait for the same, and the first of them ends: what is written, and that something
/// was sent, stay with what the other one waits for.
#[test]
fn the_words_stay_while_one_of_the_commands_waits() {
    let mut runtime = scene("action-open");
    server_says(&mut runtime, |_, tasks| both_wait(tasks));
    assert!(!read(&runtime).contains(&"1 of 2".to_owned()));
    write(&mut runtime, "First");
    let message = press_send(&mut runtime).pop().expect("a message");
    accepted(&mut runtime, &message);
    write(&mut runtime, "Second");
    server_says(&mut runtime, |_, tasks| {
        tasks.remove(0);
    });
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    assert_eq!(field(&runtime), "Second");
    assert_eq!(draft(&runtime), "");
    assert!(shown(&runtime, "action-said").is_some());
    let message = press_send(&mut runtime).pop().expect("a message");
    assert_eq!(message.text, format!("About: {MOVE}\n\nSecond"));
    assert_eq!(press_done(&mut runtime).done.len(), 1);
}

fn row(view: &mut View) -> &mut ThreadRow {
    let threads = &mut Arc::make_mut(&mut view.shell).threads;
    let row = threads.iter_mut().find(|row| row.id == "t1");
    Arc::make_mut(row.expect("its row"))
}

/// What of a view is not there yet.
type Before<'a> = &'a dyn Fn(&mut View);

/// After a restart the thread can be there before the server has said what waits in it: until then
/// the words are not taken for those of something that is gone.
#[test]
fn the_words_are_there_again_after_a_restart() {
    let no_list = |view: &mut View| {
        let shell = Arc::make_mut(&mut view.shell);
        shell.loaded = false;
        shell.threads.clear();
    };
    let old_copy = |view: &mut View| {
        row(view).background = Some(Vec::new().into());
        Arc::make_mut(&mut view.shell).copied = true;
    };
    // While a turn runs, only the agents' own lists say it, and not all of them is shown.
    let turn_runs = |view: &mut View| {
        let tasks = row(view).background.take().expect("tasks");
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        let work = Arc::make_mut(&mut thread.work);
        work.agents = vec![("agent".to_owned(), tasks.to_vec())];
        work.active_agent = Some("another".to_owned());
        view.thread = Some(Arc::new(thread));
    };
    let cases: [(&str, Before<'_>); 3] = [
        ("no list", &no_list),
        ("an old copy", &old_copy),
        ("a turn runs", &turn_runs),
    ];
    for (name, before) in cases {
        for waits in [true, false] {
            let home = tempfile::tempdir().expect("a folder");
            let store = Store::new(home.path().join("app"));
            still::forget();
            let mut runtime = scene("action-open");
            main_mut(&mut runtime).keep_unsent_of(&store, "server", true);
            write(&mut runtime, "There is");
            main_mut(&mut runtime).flush_unsent();
            drop(runtime);

            still::forget();
            let mut runtime = scene("action-open");
            let mut told = main_of(&runtime).view.clone();
            let mut early = told.clone();
            before(&mut early);
            main_mut(&mut runtime).show_at_once(early.clone());
            settle(&mut runtime);
            main_mut(&mut runtime).keep_unsent_of(&store, "server", true);
            main_mut(&mut runtime).show_at_once(early);
            settle(&mut runtime);
            assert_eq!(draft(&runtime), "", "{name}");

            if !waits {
                row(&mut told).background = Some(Vec::new().into());
            }
            main_mut(&mut runtime).show_at_once(told);
            settle(&mut runtime);
            let (thing, card, message) = match waits {
                true => (Some(MOVE), "There is", ""),
                false => (None, "", "There is"),
            };
            assert_eq!(asked(&runtime).as_deref(), thing, "{name}");
            assert_eq!(field(&runtime), card, "{name}");
            assert_eq!(draft(&runtime), message, "{name}");
        }
    }
}

/// The first of two commands that wait for the same ends, the app is closed, and only then the words
/// are read again: they are for what the other one waits for.
#[test]
fn the_words_find_the_other_command_after_a_restart() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    still::forget();
    let mut runtime = scene("action-open");
    server_says(&mut runtime, |_, tasks| both_wait(tasks));
    main_mut(&mut runtime).keep_unsent_of(&store, "server", true);
    write(&mut runtime, "There is");
    server_says(&mut runtime, |_, tasks| {
        tasks.remove(0);
    });
    let told = main_of(&runtime).view.clone();
    main_mut(&mut runtime).flush_unsent();
    drop(runtime);

    still::forget();
    let mut runtime = scene("action-open");
    let mut early = told.clone();
    let shell = Arc::make_mut(&mut early.shell);
    shell.loaded = false;
    shell.threads.clear();
    main_mut(&mut runtime).show_at_once(early.clone());
    settle(&mut runtime);
    main_mut(&mut runtime).keep_unsent_of(&store, "server", true);
    main_mut(&mut runtime).show_at_once(early);
    settle(&mut runtime);
    main_mut(&mut runtime).show_at_once(told);
    settle(&mut runtime);
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    assert_eq!(field(&runtime), "There is");
    assert_eq!(draft(&runtime), "");
}

/// Without a connection it stands as a question does, and the words are not lost.
#[test]
fn it_stays_without_a_connection() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "There is");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        view.connection = Connection::Connecting { failures: 2 };
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    assert_eq!(field(&runtime), "There is");
    assert!(shown(&runtime, "action-done").is_some());
}

/// Escape leaves the field and keeps the words; closed, the pill keeps them too.
#[test]
fn the_words_outlast_a_closed_pill() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "Later");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(field(&runtime), "Later");
    assert!(shown(&runtime, "action-done").is_some());
    for open in [false, true] {
        runtime.click("pill-line");
        settle(&mut runtime);
        assert_eq!(shown(&runtime, "action-done").is_some(), open);
    }
    assert_eq!(field(&runtime), "Later");
    assert!(sent(&runtime).is_empty());
}

/// Another thread and back: the words are with what they were for.
#[test]
fn the_words_outlast_another_thread() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "Later");
    let open = |runtime: &mut Runtime<App>, id: &str| {
        runtime.update(|app, _| app.main_mut().expect("paired").open_thread(id));
        settle(runtime);
    };
    open(&mut runtime, "t2");
    assert_eq!(asked(&runtime), None);
    assert_eq!((field(&runtime), draft(&runtime)), Default::default());
    open(&mut runtime, "t1");
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    assert_eq!(field(&runtime), "Later");
}

/// A message would decline an approval that waits: the field takes words, and nothing goes.
#[test]
fn nothing_goes_past_an_approval() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "There is");
    comes(&mut runtime, "approval");
    // Return says why, as the button does.
    rest(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let (said, _) = toasted(&runtime).expect("a notice");
    assert_eq!(said, "Answer the approval first.");
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    assert!(press_send(&mut runtime).is_empty());
    runtime.click("action-done");
    settle(&mut runtime);
    assert!(sent(&runtime).is_empty());
    assert_eq!(field(&runtime), "There is");
}

/// Nobody hears an answer to that approval any more, and its buttons are off: it holds nothing back.
#[test]
fn a_dead_approval_is_not_in_the_way() {
    let mut runtime = scene("action-open");
    write(&mut runtime, "There is");
    comes(&mut runtime, "approval");
    server_says(&mut runtime, |thread, _| {
        let dead = |item: &Arc<Item>| {
            let mut item = Item::clone(item);
            if let Kind::Approval(approval) = &mut item.kind {
                approval.waiting.reply = Reply::Lost;
            }
            Arc::new(item)
        };
        let items: Vec<_> = thread.items.iter().map(dead).collect();
        thread.items = items.into();
    });
    assert_eq!(asked(&runtime).as_deref(), Some(MOVE));
    let message = press_send(&mut runtime).pop().expect("a message");
    assert_eq!(message.text, format!("About: {MOVE}\n\nThere is"));
    assert_eq!(press_done(&mut runtime).done, ["move"]);
}

/// Where the user has closed it, news is seen over it, and it can be opened again from there.
#[test]
fn news_is_seen_over_a_closed_one() {
    let mut runtime = scene("action-open");
    runtime.click("pill-line");
    settle(&mut runtime);
    let main = main_mut(&mut runtime);
    let mut view = main.view.clone();
    view.connection = Connection::Blocked {
        reason: "Nobody answers.".into(),
        way_out: WayOut::None,
    };
    main.show_at_once(view);
    settle(&mut runtime);
    assert!(!main_of(&runtime).over_notices(scenes::NOW).is_empty());
    crate::turns::reached(&mut runtime, "pill-later");
    rest(&mut runtime);
    runtime.click("pill-later");
    settle(&mut runtime);
    assert!(shown(&runtime, "action-done").is_some());
}

/// A picture beside the words goes with them, and is gone from the card.
#[test]
fn a_file_goes_along() {
    let mut runtime = scene("action-open");
    let files = main_of(&runtime).answer_files().expect("a place");
    let picture = Picture::new("lamp.png", b"\x89PNG\r\n\x1a\n".to_vec()).expect("a picture");
    main_mut(&mut runtime).attach_to(&files, picture);
    settle(&mut runtime);
    let message = press_send(&mut runtime).pop().expect("a message");
    assert_eq!(message.text, format!("About: {MOVE}"));
    let names: Vec<_> = message.pictures.iter().map(|one| &*one.name).collect();
    assert_eq!(names, ["lamp.png"]);
    assert!(main_of(&runtime).pictures_for(&files).is_empty());
}

/// Two panes: the card and what is written on it are in the pane of its thread, also while the other
/// one has the keyboard, and go to that thread.
#[test]
fn in_a_second_pane_the_words_go_to_their_own_thread() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    needs(&mut runtime);
    assert!(path_in(&runtime, left, "action-done").is_some());
    assert!(path_in(&runtime, right, "action-done").is_none());
    write(&mut runtime, "There is");
    press_in(&mut runtime, right, "message");
    assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
    enter_text(&mut runtime, "Another thing");
    assert!(path_in(&runtime, left, "action-done").is_some());
    let words = |runtime: &Runtime<App>, pane| {
        let pane = main_of(runtime).pane_ref(pane).expect("a pane");
        (
            pane.answer_field.text.to_string(),
            pane.draft.text.to_string(),
        )
    };
    assert_eq!(words(&runtime, left), ("There is".into(), String::new()));
    assert_eq!(
        words(&runtime, right),
        (String::new(), "Another thing".into())
    );

    rest(&mut runtime);
    // A message of this conversation has the key of the button.
    press_in(&mut runtime, left, "own-answer/answer");
    let sent = sent(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text, format!("About: {MOVE}\n\nThere is"));
    assert_eq!(words(&runtime, left), Default::default());
    assert_eq!(
        words(&runtime, right),
        (String::new(), "Another thing".into())
    );
}
