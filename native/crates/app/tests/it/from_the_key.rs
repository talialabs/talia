//! A message is sent, and the thread is at work from that key on: the pill says so, and its time
//! counts from there to the end of the turn, whatever the server's clock says. What needs the turn
//! itself, which is Stop, waits for it.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::pill::About;
use talia_native_client::connection::State as Connection;
use talia_native_client::devices::component;
use talia_native_client::send::Outgoing;
use talia_native_client::shell::{Section, ThreadState};
use talia_native_client::thread::{Kind, Queued, RunStatus, RunTimes, Steer};
use talia_native_client::timeline::Row;
use talia_native_client::{Action, Event, Refusal};

use crate::forks::side_faults::{ASIDE, item, open_aside};
use crate::on_its_way::row_of;
use crate::send_flow::{
    LAUNCH, MADE, Start, WORDS, answer, aside_says, asked, has_keyboard, hear, keyed, list_has_it,
    newest, refuse, run_begins, server_says, setup_is, setup_runs, thread_is_read, time_goes_on,
    turn_runs, turn_runs_since, type_in, works,
};
use crate::threads::wait_out_a_double_click;
use crate::turns::reached;
use crate::window::{actions, main_of};
use crate::{FRAME, SIZE, goes_on, later, scene_in, settle};

/// The pill has come by then, and its words can be read.
const COMES: usize = 20;

fn frame(runtime: &mut Runtime<App>) {
    time_goes_on(runtime);
    runtime.frame(FRAME);
}

/// Since when the pill says that the thread is at work; none where it does not.
fn works_since(runtime: &Runtime<App>) -> Option<i64> {
    let face = main_of(runtime).pill_face(goes_on())?;
    let works = face.about == About::Work && !face.rests;
    works.then(|| face.since.expect("its time"))
}

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    !keyed(&runtime.elements(), key).is_empty()
}

/// How often a stop was asked for.
fn stops(runtime: &Runtime<App>) -> usize {
    let is_stop = |action: &&Action| matches!(action, Action::Call { call, .. } if call.payload["type"] == "thread.stop");
    actions(runtime).iter().filter(is_stop).count()
}

/// Sends the words in the open thread of a scene. The frame that is drawn is that of the key.
fn sent_in(scene: &str) -> (Runtime<App>, Outgoing) {
    let mut runtime = scene_in(scene, SIZE, goes_on);
    send(&mut runtime);
    let message = newest(&runtime);
    (runtime, message)
}

fn send(runtime: &mut Runtime<App>) {
    runtime.click("message");
    type_in(runtime, WORDS);
    settle(runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    runtime.frame(FRAME);
}

/// It works in each of so many frames, and its time never goes back nor ahead of the frames.
fn counts_on(runtime: &mut Runtime<App>, frames: usize, since: i64, what: &str) {
    for at in 0..frames {
        frame(runtime);
        assert_eq!(works_since(runtime), Some(since), "{what}, frame {at}");
    }
}

fn connected(runtime: &mut Runtime<App>, is: bool) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        view.connection = if is {
            Connection::Connected { failures: 0 }
        } else {
            Connection::Waiting {
                failures: 1,
                reason: "The server did not answer".into(),
            }
        };
        main.show_at_once(view);
    });
}

fn not_sent(runtime: &mut Runtime<App>, message: Outgoing, maybe_arrived: bool) {
    let event = Event::NotSent {
        thread: main_of(runtime).thread_id().expect("a thread").to_owned(),
        message,
        reason: "The connection broke.".to_owned(),
        maybe_arrived,
    };
    hear(runtime, event);
}

fn refusal() -> Refusal {
    Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    }
}

/// The server's clock can be another one: by it the time would jump when it tells of the turn.
#[test]
fn the_time_counts_from_the_key_whatever_the_servers_clock_says() {
    for skew in [-90_000, -700, 0, 700, 90_000] {
        let (mut runtime, message) = sent_in("tools");
        let since = works_since(&runtime).expect("at work from the key on");
        let passed = goes_on() - since;
        assert!((0..100).contains(&passed), "{skew}: {passed} ms at the key");
        counts_on(&mut runtime, 12, since, "before the server has it");
        assert!(!has(&runtime, "stop"), "nothing to stop yet");
        turn_runs_since(&mut runtime, &message, goes_on() + skew);
        counts_on(&mut runtime, 40, since, &format!("{skew}"));
        assert!(main_of(&runtime).is_running() && has(&runtime, "stop"));
    }
}

/// The pill stands from the key to the turn that runs: its words once and whole, in each frame.
fn stays_whole(mut runtime: Runtime<App>, comes: usize) {
    let message = newest(&runtime);
    for at in 0..60 {
        if at == 30 {
            turn_runs(&mut runtime, &message);
        }
        frame(&mut runtime);
        if at < comes {
            continue;
        }
        let all = runtime.elements();
        let key = main_of(&runtime).pill_key();
        let [pill] = keyed(&all, &key)[..] else {
            panic!("frame {at}: {} pills", keyed(&all, &key).len());
        };
        let face = main_of(&runtime).pill_face(goes_on()).expect("its words");
        let within = format!("{}/", pill.path);
        let mut words = all.iter().filter(|one| {
            one.path.starts_with(&within)
                && one.text.as_deref() == Some(&*face.words)
                && !one.exiting
        });
        let seen = { words.next() }.map(|one| one.opacity * one.layer_opacity);
        assert!(seen.is_some_and(|seen| seen > 0.99), "frame {at}: {seen:?}");
        assert!(words.next().is_none(), "frame {at}: its words twice");
    }
}

#[test]
fn the_pill_stays_when_the_server_tells_of_the_turn() {
    stays_whole(sent_in("tools").0, COMES);
}

#[test]
fn the_pill_is_there_at_once_where_motion_is_reduced() {
    let mut runtime = scene_in("tools", SIZE, goes_on);
    runtime.set_system_reduced_motion(true);
    settle(&mut runtime);
    send(&mut runtime);
    stays_whole(runtime, 0);
}

/// The conversation tells of the run before the list does. What is sent in between goes into that
/// turn and begins none, and the time stays that of the first key.
#[test]
fn a_second_message_before_the_list_has_the_run_changes_no_time() {
    let (mut runtime, first) = sent_in("tools");
    let since = works_since(&runtime).expect("at work");
    counts_on(&mut runtime, 6, since, "the first");
    let began = goes_on() - 90_000;
    server_says(&mut runtime, |thread, _| run_begins(thread, &first, began));
    counts_on(&mut runtime, 6, since, "the run");
    send(&mut runtime);
    let second = newest(&runtime);
    assert_ne!(first.id, second.id);
    counts_on(&mut runtime, 6, since, "the second");
    server_says(&mut runtime, |_, row| works(row, began));
    counts_on(&mut runtime, 6, since, "the list");
    server_says(&mut runtime, |thread, _| run_begins(thread, &second, began));
    counts_on(&mut runtime, 20, since, "both went into it");
}

/// The run can come before the row of its message, which the server names as about to start.
#[test]
fn a_run_that_comes_before_its_message_counts_from_the_key() {
    let (mut runtime, message) = sent_in("tools");
    let since = works_since(&runtime).expect("at work");
    reached(&mut runtime, "pill-turn");
    let began = goes_on() + 90_000;
    server_says(&mut runtime, |thread, row| {
        let items = Arc::clone(&thread.items);
        run_begins(thread, &message, began);
        thread.items = items;
        Arc::make_mut(&mut thread.rewind).starting_messages = vec![message.id.clone()];
        works(row, began);
    });
    counts_on(&mut runtime, 10, since, "the run");
    assert!(has(&runtime, "stop"));
    assert!(main_of(&runtime).pill_is_open(About::Work));
    server_says(&mut runtime, |thread, _| {
        Arc::make_mut(&mut thread.rewind).starting_messages.clear();
        let id = format!("turn-item:message:{}", component(&message.id));
        row_of(thread, &id, &message);
        let run = thread.runs.last().map(|run| run.id.clone());
        let mut items = thread.items.to_vec();
        Arc::make_mut(items.last_mut().expect("its row")).run = run;
        thread.items = items.into();
    });
    counts_on(&mut runtime, 20, since, "its message");
    assert!(main_of(&runtime).pill_is_open(About::Work));
}

/// Opened before the run is there, the pill has the turn itself and nothing of the one before.
#[test]
fn the_open_pill_has_nothing_of_the_turn_before() {
    let mut runtime = scene_in("pill-changed", SIZE, goes_on);
    // The scene's list still says that the turn runs.
    server_says(&mut runtime, |_, row| {
        row.state = ThreadState::Idle;
        row.section = Section::Active;
        row.since = None;
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).changed_now().is_some(), "the turn before");
    send(&mut runtime);
    let message = newest(&runtime);
    let since = works_since(&runtime).expect("at work");
    reached(&mut runtime, "pill-turn");
    assert!(!has(&runtime, "pill-files"));
    assert!(main_of(&runtime).changed_now().is_none());
    turn_runs(&mut runtime, &message);
    counts_on(&mut runtime, 20, since, "it runs");
    assert!(main_of(&runtime).pill_is_open(About::Work));
    assert!(!has(&runtime, "pill-files"));
}

/// Before the turn is there, the key that stops does nothing and the field keeps the keyboard.
#[test]
fn what_stops_a_turn_waits_for_it() {
    let (mut runtime, message) = sent_in("tools");
    let since = works_since(&runtime).expect("at work");
    let period = KeyEvent {
        key: Key::Command('.'),
        mods: Mods {
            cmd: true,
            ..Mods::NONE
        },
    };
    for key in [KeyEvent::from(Key::Escape), period] {
        runtime.key(key);
        frame(&mut runtime);
        assert_eq!(stops(&runtime), 0);
        assert!(has_keyboard(&runtime.elements(), "message"));
        assert_eq!(works_since(&runtime), Some(since));
        assert_eq!(main_of(&runtime).draft_words(), "");
    }
    turn_runs(&mut runtime, &message);
    frame(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    frame(&mut runtime);
    assert_eq!(stops(&runtime), 1);
}

#[test]
fn a_message_that_is_not_taken_ends_it() {
    for maybe_arrived in [false, true] {
        let (mut runtime, message) = sent_in("tools");
        assert!(works_since(&runtime).is_some());
        not_sent(&mut runtime, message, maybe_arrived);
        for at in 0..20 {
            assert_eq!(works_since(&runtime), None, "{maybe_arrived}, frame {at}");
            frame(&mut runtime);
        }
        assert_eq!(main_of(&runtime).draft_words(), WORDS);
    }
}

/// The turn is then that of the message after it, which is still on its way.
#[test]
fn the_next_message_goes_on_where_the_first_is_not_taken() {
    let (mut runtime, first) = sent_in("tools");
    let since = works_since(&runtime).expect("at work");
    counts_on(&mut runtime, 6, since, "the first");
    send(&mut runtime);
    let second = newest(&runtime);
    assert_ne!(first.id, second.id);
    counts_on(&mut runtime, 6, since, "both");
    not_sent(&mut runtime, first, false);
    let later = works_since(&runtime).expect("the second");
    assert!(later >= since);
    turn_runs(&mut runtime, &second);
    counts_on(&mut runtime, 6, later, "the second runs");
}

/// What goes into a turn that runs begins none: its time is the server's, as it was.
#[test]
fn a_message_into_a_turn_that_runs_changes_no_time() {
    for queues in [false, true] {
        let mut runtime = scene_in("streaming", SIZE, goes_on);
        runtime.update(|app, _| {
            let way = if queues { "queue" } else { "steer" };
            let main = app.main_mut().expect("paired");
            main.keep_preference("followUpBehavior", json!(way));
        });
        settle(&mut runtime);
        let since = works_since(&runtime).expect("the turn that runs");
        send(&mut runtime);
        let message = newest(&runtime);
        assert_eq!(message.queue, queues);
        counts_on(&mut runtime, 10, since, "on its way");
        if queues {
            server_says(&mut runtime, |thread, _| {
                let waits = Queued {
                    run: "next".to_owned(),
                    message: message.id.clone(),
                    text: message.text.clone(),
                    attachments: Vec::new(),
                    editable: true,
                    held: false,
                    joins: None,
                };
                thread.queued = vec![waits].into();
            });
        } else {
            turn_runs(&mut runtime, &message);
        }
        counts_on(&mut runtime, 10, since, "the server has it");
    }
}

/// Somebody else began a turn meanwhile, on the phone or in another window, and the message went
/// into that one: its time is the time of that turn.
#[test]
fn a_message_that_went_into_the_turn_of_another_takes_its_time() {
    let (mut runtime, message) = sent_in("tools");
    assert!(works_since(&runtime).is_some());
    frame(&mut runtime);
    let began = goes_on() - 30_000;
    server_says(&mut runtime, |thread, _| {
        let id = format!("turn-item:message:{}", component(&message.id));
        row_of(thread, &id, &message);
        let mut runs = thread.runs.to_vec();
        runs.push(RunTimes {
            id: "theirs".into(),
            status: RunStatus::Running,
            started: Some(began),
            completed: None,
            stop_asked: false,
            limited: false,
            retry_preparation: false,
            ended: false,
        });
        thread.runs = runs.into();
        let mut items = thread.items.to_vec();
        let mut item = (**items.last().expect("its row")).clone();
        item.run = Some("theirs".into());
        if let Kind::User { steer, .. } = &mut item.kind {
            *steer = Some(Steer::Sent);
        }
        *items.last_mut().expect("its row") = item.into();
        thread.items = items.into();
    });
    counts_on(&mut runtime, 10, began, "theirs");
}

/// Without a connection nobody knows whether it works: for the moment in which that is not spoken
/// of the pill stays and its time stands, and then it goes. With one again it counts from the key.
#[test]
fn it_counts_on_after_a_line_that_broke() {
    let (mut runtime, message) = sent_in("tools");
    let since = works_since(&runtime).expect("at work");
    counts_on(&mut runtime, 4, since, "before");
    connected(&mut runtime, false);
    let told = |runtime: &Runtime<App>| main_of(runtime).counted_at(goes_on());
    frame(&mut runtime);
    let stood = told(&runtime);
    for at in 0..10 {
        frame(&mut runtime);
        assert_eq!(works_since(&runtime), Some(since), "frame {at}");
        assert_eq!(told(&runtime), stood, "frame {at}");
    }
    later(2.0);
    for _ in 0..10 {
        frame(&mut runtime);
        assert_eq!(works_since(&runtime), None);
    }
    connected(&mut runtime, true);
    counts_on(&mut runtime, 4, since, "back");
    assert_eq!(told(&runtime), goes_on());
    turn_runs(&mut runtime, &message);
    counts_on(&mut runtime, 10, since, "runs");
}

/// "Retry" begins a turn as a message does, and the error of the one before gives way to it.
#[test]
fn a_retry_counts_from_the_press() {
    for taken in [true, false] {
        let mut runtime = scene_in("run-failed", SIZE, goes_on);
        wait_out_a_double_click(&mut runtime);
        assert_eq!(works_since(&runtime), None);
        runtime.click("retry");
        let since = works_since(&runtime).expect("at work from the press on");
        counts_on(&mut runtime, 10, since, "on its way");
        assert!(!has(&runtime, "stop"));
        let (number, _) = sent_again(&runtime);
        let answer = if taken {
            Ok(json!({"sequence": 1_000}))
        } else {
            Err(refusal())
        };
        hear(&mut runtime, Event::Answered { number, answer });
        if taken {
            counts_on(&mut runtime, 10, since, "the server has it");
        } else {
            frame(&mut runtime);
            assert_eq!(works_since(&runtime), None);
        }
    }
}

/// The call that sends the message of a failed run again, and the message.
fn sent_again(runtime: &Runtime<App>) -> (u64, Outgoing) {
    let mut calls = actions(runtime).iter().rev();
    let call = calls.find_map(|action| match action {
        Action::Call { number, call } if call.payload["type"] == "message.dispatch" => {
            Some((*number, call.payload["messageId"].as_str()?.to_owned()))
        }
        _ => None,
    });
    let (number, id) = call.expect("the message");
    let message = Outgoing {
        id,
        text: WORDS.to_owned(),
        ..Outgoing::default()
    };
    (number, message)
}

/// An error that no row says stands in the pill with its Retry. It goes at the press, and is there
/// again where the server refuses the message, where the next turn fails too, and where the
/// conversation cannot be read.
#[test]
fn a_failed_run_has_its_retry_again_when_the_next_fails() {
    let mut runtime = scene_in("run-failed", SIZE, goes_on);
    server_says(&mut runtime, |thread, _| {
        let rows = thread.items.iter().filter(|item| item.id != "error");
        thread.items = rows.cloned().collect();
    });
    wait_out_a_double_click(&mut runtime);
    assert!(has(&runtime, "failed-run"));
    runtime.click("retry");
    let since = works_since(&runtime).expect("at work from the press on");
    counts_on(&mut runtime, 20, since, "on its way");
    assert!(!has(&runtime, "failed-run"));

    let (number, _) = sent_again(&runtime);
    let answer = Err(refusal());
    hear(&mut runtime, Event::Answered { number, answer });
    wait_out_a_double_click(&mut runtime);
    assert_eq!(works_since(&runtime), None);
    assert!(has(&runtime, "failed-run"), "refused");

    runtime.click("retry");
    let since = works_since(&runtime).expect("at work again");
    let (number, message) = sent_again(&runtime);
    let answer = Ok(json!({"sequence": 1_000}));
    hear(&mut runtime, Event::Answered { number, answer });
    turn_runs(&mut runtime, &message);
    counts_on(&mut runtime, 20, since, "it runs");
    server_says(&mut runtime, |thread, row| {
        let mut runs = thread.runs.to_vec();
        let run = runs.last_mut().expect("its run");
        run.status = RunStatus::Failed;
        run.completed = Some(goes_on());
        thread.runs = runs.into();
        row.state = ThreadState::Failed;
    });
    wait_out_a_double_click(&mut runtime);
    assert_eq!(works_since(&runtime), None);
    assert!(has(&runtime, "failed-run") && has(&runtime, "retry"));

    runtime.click("retry");
    assert!(works_since(&runtime).is_some());
    server_says(&mut runtime, |thread, _| {
        thread.items = Arc::default();
        thread.loaded = false;
        thread.problem = Some("The thread cannot be read.".into());
    });
    wait_out_a_double_click(&mut runtime);
    assert_eq!(works_since(&runtime), None);
    assert!(has(&runtime, "failed-run"), "it is said here");
}

/// The new turn was cancelled before it began, or is gone with its message: nothing more comes of
/// that Retry, and it can be pressed again.
#[test]
fn a_failed_run_has_its_retry_again_when_no_turn_comes() {
    for is_gone in [true, false] {
        let mut runtime = scene_in("run-failed", SIZE, goes_on);
        wait_out_a_double_click(&mut runtime);
        runtime.click("retry");
        let (first, message) = sent_again(&runtime);
        let answer = Ok(json!({"sequence": 1_000}));
        hear(
            &mut runtime,
            Event::Answered {
                number: first,
                answer,
            },
        );
        assert!(main_of(&runtime).turn_is_ahead());
        server_says(&mut runtime, |thread, _| {
            Arc::make_mut(&mut thread.rewind).sequence = 1_000;
            if is_gone {
                return;
            }
            run_begins(thread, &message, goes_on());
            let mut runs = thread.runs.to_vec();
            let run = runs.last_mut().expect("its run");
            run.status = RunStatus::Held;
            run.started = None;
            run.completed = Some(goes_on());
            thread.runs = runs.into();
        });
        wait_out_a_double_click(&mut runtime);
        assert!(!main_of(&runtime).turn_is_ahead(), "gone: {is_gone}");
        runtime.click("retry");
        assert_ne!(sent_again(&runtime).0, first, "gone: {is_gone}");
    }
}

/// The time that the line in the side chat counts from.
fn aside_since(runtime: &Runtime<App>) -> Option<i64> {
    let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
    let mut works = chat.rows.iter().filter_map(|row| match row {
        Row::Working { since, .. } => Some(since.expect("its time")),
        _ => None,
    });
    let since = works.next();
    assert_eq!(works.next(), None, "one line");
    since
}

/// A side chat has no pill: there the line under the message says it.
#[test]
fn a_side_chat_counts_from_the_key() {
    for taken in [true, false] {
        let mut runtime = scene_in("tools", SIZE, goes_on);
        open_aside(&mut runtime);
        aside_says(&mut runtime, 100, &[], &json!([]));
        settle(&mut runtime);
        let field = format!("side-field-{ASIDE}");
        runtime.click(&field);
        type_in(&mut runtime, WORDS);
        settle(&mut runtime);
        runtime.key(KeyEvent::from(Key::Enter));
        runtime.frame(FRAME);
        let message = newest(&runtime);
        let since = aside_since(&runtime).expect("at work from the key on");
        for _ in 0..10 {
            frame(&mut runtime);
            assert_eq!(aside_since(&runtime), Some(since));
            assert!(!main_of(&runtime).side_running(ASIDE));
            assert!(!has(&runtime, "side-stop"));
            assert_eq!(works_since(&runtime), None, "the thread beside it rests");
        }
        if !taken {
            let event = Event::NotSent {
                thread: ASIDE.to_owned(),
                message,
                reason: "The server is full.".to_owned(),
                maybe_arrived: false,
            };
            hear(&mut runtime, event);
            frame(&mut runtime);
            assert_eq!(aside_since(&runtime), None);
            continue;
        }
        let id = format!("turn-item:message:{}", component(&message.id));
        let more = json!({"messageId": message.id, "createdBy": "user",
            "inputIntent": "turn_start", "text": WORDS, "attachments": [],
            "status": "completed"});
        // By another clock.
        let began = "2026-12-21T11:58:00.000Z";
        let runs = json!([{"id": "run", "status": "running", "startedAt": began}]);
        aside_says(&mut runtime, 101, &[item(&id, "user_message", more)], &runs);
        for _ in 0..10 {
            frame(&mut runtime);
            assert_eq!(aside_since(&runtime), Some(since));
        }
        assert!(main_of(&runtime).side_running(ASIDE));
        assert!(has(&runtime, "side-stop"));
    }
}

/// Somebody else began a turn in the side chat meanwhile: one line says it, and it can be stopped.
#[test]
fn a_side_chat_that_works_for_another_has_one_line_and_its_stop() {
    let mut runtime = scene_in("tools", SIZE, goes_on);
    open_aside(&mut runtime);
    aside_says(&mut runtime, 100, &[], &json!([]));
    settle(&mut runtime);
    runtime.click(&format!("side-field-{ASIDE}"));
    type_in(&mut runtime, WORDS);
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    runtime.frame(FRAME);
    assert!(aside_since(&runtime).is_some());
    let more = json!({"messageId": "theirs", "createdBy": "user", "inputIntent": "turn_start",
        "text": "Count the gulls", "attachments": [], "status": "completed", "runId": "run"});
    let runs = json!([{"id": "run", "status": "running", "startedAt": "2026-12-21T11:58:00.000Z"}]);
    let theirs = item("theirs", "user_message", more);
    aside_says(&mut runtime, 101, &[theirs], &runs);
    for at in 0..20 {
        frame(&mut runtime);
        assert!(aside_since(&runtime).is_some(), "frame {at}");
        assert!(main_of(&runtime).side_running(ASIDE), "frame {at}");
        assert!(has(&runtime, "side-stop"), "frame {at}");
    }
}

/// From the key to the turn of a new thread, through all that the server says of it.
#[test]
fn a_new_thread_counts_from_the_key() {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    let since = works_since(&runtime).expect("at work from the key on");
    counts_on(&mut runtime, 10, since, "on its way");
    assert!(!has(&runtime, "stop"));
    let message = launched(&runtime);
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    counts_on(&mut runtime, 6, since, "the server has it");
    list_has_it(&mut runtime, None);
    counts_on(&mut runtime, 6, since, "the list has it");
    // The server prepares it, which can be stopped.
    assert!(has(&runtime, "stop"));
    thread_is_read(&mut runtime, &message);
    counts_on(&mut runtime, 6, since, "it is read");
    assert!(has(&runtime, "stop"));
    turn_runs_since(&mut runtime, &message, goes_on() - 5_000);
    counts_on(&mut runtime, 20, since, "it runs");
    assert!(has(&runtime, "stop"));
}

/// The message that the thread is started with.
fn launched(runtime: &Runtime<App>) -> Outgoing {
    let (_, launch) = asked(runtime, LAUNCH).expect("a launch");
    let id: &Value = &launch.payload["initialMessage"]["messageId"];
    Outgoing {
        id: id.as_str().expect("its id").to_owned(),
        text: WORDS.to_owned(),
        ..Outgoing::default()
    }
}

/// The worktree is made first, and the turn waits for it: it is the same time.
#[test]
fn a_new_thread_counts_from_the_key_while_its_worktree_is_made() {
    let start = Start {
        worktree: true,
        ..Start::default()
    };
    let mut runtime = start.written();
    start.send(&mut runtime);
    let since = works_since(&runtime).expect("at work from the key on");
    let message = launched(&runtime);
    counts_on(&mut runtime, 10, since, "on its way");
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    list_has_it(&mut runtime, None);
    thread_is_read(&mut runtime, &message);
    setup_runs(&mut runtime);
    counts_on(&mut runtime, 20, since, "the worktree is made");
    setup_is(&mut runtime, "done");
    counts_on(&mut runtime, 6, since, "it is there");
    turn_runs_since(&mut runtime, &message, goes_on() - 5_000);
    counts_on(&mut runtime, 20, since, "it runs");
    assert!(has(&runtime, "stop"));
}

#[test]
fn a_new_thread_that_is_refused_does_not_work() {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    assert!(works_since(&runtime).is_some());
    frame(&mut runtime);
    refuse(&mut runtime);
    for at in 0..20 {
        assert_eq!(works_since(&runtime), None, "frame {at}");
        frame(&mut runtime);
    }
}
