//! "Resume thread": what the button beside the empty field and Return in it send.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::Continuation;
use talia_native_client::{Action, Event, Refusal};

use crate::window::{actions, main_of};
use crate::{enter, scene, settle};

/// The commands sent for the thread, in order.
fn commands(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "orchestration.dispatchCommand" => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn types(runtime: &Runtime<App>) -> Vec<String> {
    let commands = commands(runtime).into_iter();
    let of = |(_, sent): (u64, Value)| sent["type"].as_str().unwrap_or_default().to_owned();
    commands.map(of).collect()
}

/// Answers the last command.
fn answer(runtime: &mut Runtime<App>, answer: Result<Value, &str>) {
    let (number, _) = commands(runtime).pop().expect("a command");
    let answer = answer.map_err(|text| Refusal {
        tag: String::new(),
        text: text.into(),
    });
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn row(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ThreadRow) + 'static) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        let row = shell.threads.iter_mut().find(|row| row.id == "t1");
        change(Arc::make_mut(row.expect("the thread")));
    });
    settle(runtime);
}

fn label(runtime: &Runtime<App>, key: &str) -> String {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
    found.and_then(|one| one.label.clone()).unwrap_or_default()
}

#[test]
fn a_stopped_run_is_resumed_once_with_the_words_the_web_sends() {
    let mut runtime = scene("resume");
    assert!(runtime.find("send").is_none());
    assert_eq!(label(&runtime, "resume"), "Resume thread");
    press(&mut runtime, "resume");
    // Under way: a second press does nothing.
    press(&mut runtime, "resume");
    let sent = commands(&runtime);
    let [(_, message)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(message["type"], "message.dispatch");
    assert_eq!(message["threadId"], "t1");
    assert_eq!(message["manualContinuationOfRunId"], "r1");
    assert_eq!(message["text"], "Continue where you left off.");
    assert_eq!(message["attachments"], json!([]));
    assert_eq!(
        message["dispatchMode"],
        json!({"type": "start_immediately"})
    );
    assert!(message["modelSelection"]["model"].is_string(), "{message}");
    assert!(message.get("deliveryIntent").is_none());
    assert_eq!(label(&runtime, "resume"), "Submitting message");

    // Taken, but the thread does not show it yet: still no second press.
    answer(&mut runtime, Ok(json!({"sequence": 3})));
    press(&mut runtime, "resume");
    assert_eq!(commands(&runtime).len(), 1);
}

#[test]
fn the_settings_go_first_and_the_held_queue_last_each_after_the_one_before() {
    let mut runtime = scene("resume-held");
    row(&mut runtime, |row| {
        row.branch = Some("fix/fog-horn".into());
        row.worktree = false;
        row.plan_mode = true;
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.choose_access("approval-required");
    });
    settle(&mut runtime);
    press(&mut runtime, "resume");
    let expected = [
        "thread.metadata.update",
        "thread.runtime-mode.set",
        "thread.interaction-mode.set",
        "message.dispatch",
        "queue.resume",
    ];
    for sent in 1..=expected.len() {
        assert_eq!(types(&runtime), expected[..sent]);
        answer(&mut runtime, Ok(json!({"sequence": sent})));
    }
    assert_eq!(types(&runtime), expected);
}

#[test]
fn a_held_queue_without_a_stopped_run_is_only_let_go() {
    let mut runtime = scene("resume-held");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        let view = Arc::make_mut(main.view.thread.as_mut().expect("the thread"));
        view.continuation = Some(Continuation {
            run: None,
            held: true,
        });
    });
    settle(&mut runtime);
    // Nothing of the next turn's settings is saved: no turn is started here.
    row(&mut runtime, |row| row.plan_mode = true);
    press(&mut runtime, "resume");
    assert_eq!(types(&runtime), ["queue.resume"]);
}

#[test]
fn after_a_restart_of_the_server_one_press_lets_all_that_waits_go_once() {
    for waiting in [1, 2] {
        let mut runtime = scene("resume-held");
        // The cut turn went on by itself and is over: only the queue is left.
        let change = move |runtime: &mut Runtime<App>, continuation, waiting| {
            runtime.update(move |app, _| {
                let main = app.main_mut().expect("the screen");
                let view = Arc::make_mut(main.view.thread.as_mut().expect("the thread"));
                view.continuation = continuation;
                view.queued = view.queued.iter().take(waiting).cloned().collect();
            });
            settle(runtime);
        };
        let held = Some(Continuation {
            run: None,
            held: true,
        });
        change(&mut runtime, held, waiting);
        assert_eq!(label(&runtime, "resume"), "Resume thread");
        press(&mut runtime, "resume");
        // Neither a second press nor Return sends it again, before and after the answer.
        press(&mut runtime, "resume");
        answer(&mut runtime, Ok(json!({"sequence": 3})));
        press(&mut runtime, "resume");
        runtime.click("message");
        enter(&mut runtime, "");
        settle(&mut runtime);
        assert_eq!(types(&runtime), ["queue.resume"], "{waiting} waiting");
        assert_eq!(commands(&runtime)[0].1["threadId"], "t1");
        // The server let them go: there is nothing to resume.
        change(&mut runtime, None, 0);
        assert!(runtime.find("resume").is_none());
    }
}

#[test]
fn a_refusal_ends_it_and_is_said_on_the_thread_that_was_left_meanwhile() {
    let mut runtime = scene("resume-held");
    press(&mut runtime, "resume");
    runtime.update(|app, _| app.main_mut().expect("the screen").open_thread("t2"));
    settle(&mut runtime);
    answer(&mut runtime, Err("The run cannot be continued."));
    // The queue stays held.
    assert_eq!(types(&runtime), ["message.dispatch"]);
    let words = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let shown = elements.iter().filter(|one| !one.exiting);
        let shown = shown.flat_map(|one| [one.label.clone(), one.text.clone()]);
        shown.flatten().collect::<Vec<_>>().join("\n")
    };
    // Not on the thread that is open now.
    let notice = main_of(&runtime).notice.clone();
    assert_ne!(notice.as_deref(), Some("The run cannot be continued."));
    runtime.update(|app, _| app.main_mut().expect("the screen").open_thread("t1"));
    settle(&mut runtime);
    let shown = words(&runtime);
    assert!(shown.contains("The run cannot be continued."), "{shown}");
}

#[test]
fn return_in_the_empty_field_resumes_and_with_words_sends_them() {
    let mut runtime = scene("resume");
    runtime.click("message");
    enter(&mut runtime, "");
    settle(&mut runtime);
    assert_eq!(types(&runtime), ["message.dispatch"]);
    assert_eq!(
        commands(&runtime)[0].1["manualContinuationOfRunId"],
        "r1",
        "resumed, not sent"
    );
    enter(&mut runtime, "");
    settle(&mut runtime);
    assert_eq!(commands(&runtime).len(), 1);

    let mut runtime = scene("resume");
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("Go on".into())));
    settle(&mut runtime);
    assert!(runtime.find("resume").is_none());
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(commands(&runtime).is_empty());
    let last = actions(&runtime).last();
    assert!(matches!(last, Some(Action::Send { .. })), "{last:?}");
}

#[test]
fn a_session_that_may_not_change_threads_cannot_resume() {
    let mut runtime = scene("resume");
    crate::starts::session(&mut runtime, "orchestration:read");
    runtime.click("message");
    press(&mut runtime, "resume");
    enter(&mut runtime, "");
    settle(&mut runtime);
    assert!(commands(&runtime).is_empty());
    assert!(
        !actions(&runtime)
            .iter()
            .any(|one| matches!(one, Action::Send { .. }))
    );
}
