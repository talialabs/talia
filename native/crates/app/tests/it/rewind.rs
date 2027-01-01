//! Editing an earlier message and going back to it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Pairing, Phase, Screen};
use talia_native::{SIZE, host_with, rewind_scenes, scenes};
use talia_native_client::attached::File;
use talia_native_client::connection::State as Connection;
use talia_native_client::events::Author;
use talia_native_client::rewind::{self, Failure};
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{Item, Kind, Queued, ThreadView};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Session, Store};
use talia_native_testing::{Home, PROJECT, Server, call};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

const AGAIN: &str = "Start it with the first reading.";

fn draft(runtime: &Runtime<App>) -> &str {
    &runtime.state.main().expect("main").draft.text
}

fn notice(runtime: &Runtime<App>) -> Option<&str> {
    runtime.state.main().expect("main").notice.as_deref()
}

/// The calls of one method so far: their numbers and what they sent.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn rollbacks(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let mut calls = calls(runtime, "orchestration.dispatchCommand");
    calls.retain(|(_, payload)| payload["type"] == "checkpoint.rollback");
    calls
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

/// The server's next word about the open thread.
fn show(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ThreadView) + Send + 'static) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        change(&mut thread);
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

/// As the server leaves the made-up thread after going back to the first turn.
fn rewound(thread: &mut ThreadView) {
    let mut facts = (*thread.rewind).clone();
    "rolled_back".clone_into(&mut facts.runs[1].status);
    facts.agents[0].last_run_ordinal = Some(1);
    thread.rewind = Arc::new(facts);
    let items: Vec<_> = thread.items.iter().take(2).cloned().collect();
    thread.items = items.into();
}

/// Presses the button of the second message, and "keep changes". Between the two so much time goes
/// by (`frame(1.0)`, here and below) that the second is no part of a double click.
fn rewind_second(runtime: &mut Runtime<App>) -> (u64, Value) {
    runtime.click("again/sent/buttons/edit-from-here");
    settle(runtime);
    runtime.frame(1.0);
    runtime.click("rewind-keep");
    settle(runtime);
    rollbacks(runtime).last().expect("a command").clone()
}

/// Whether the button is there and takes no press.
fn off(runtime: &Runtime<App>, key: &str) -> bool {
    let (x, y) = runtime.find(key).expect("the button");
    let leaf = key.rsplit('/').next();
    let mut elements = runtime.elements().into_iter();
    let element = elements.find(|element| {
        let [left, top, wide, high] = element.rect;
        element.key.as_deref() == leaf
            && (left..left + wide).contains(&x)
            && (top..top + high).contains(&y)
    });
    element.expect("the button").disabled
}

#[test]
fn a_sent_message_has_the_button_only_where_the_thread_can_go_back() {
    let mut runtime = scene("rewind");
    for key in [
        "ask/sent/buttons/edit-from-here",
        "again/sent/buttons/edit-from-here",
    ] {
        assert!(runtime.find(key).is_some(), "{key}");
    }
    assert!(runtime.find("again/sent/buttons/copy-message").is_some());
    assert!(!off(&runtime, "again/sent/buttons/edit-from-here"));

    // A provider that cannot rewind has no button at all.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let config = json!({"providers": [
            {"instanceId": "claudeAgent", "supportsConversationRollback": false}]});
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert!(runtime.find("again/sent/buttons/edit-from-here").is_none());
    assert!(runtime.find("again/sent/buttons/copy-message").is_some());
}

#[test]
fn cancel_and_escape_throw_nothing_away() {
    let mut runtime = scene("rewind");
    for escape in [false, true] {
        runtime.click("again/sent/buttons/edit-from-here");
        settle(&mut runtime);
        assert!(runtime.find("rewind-confirm").is_some());
        if escape {
            runtime.key(KeyEvent::from(Key::Escape));
        } else {
            // Cancel has the keyboard.
            runtime.key(KeyEvent::from(Key::Enter));
        }
        settle(&mut runtime);
        assert!(runtime.find("rewind-confirm").is_none(), "{escape}");
    }
    assert_eq!(rollbacks(&runtime), []);
    assert_eq!(draft(&runtime), "");
}

#[test]
fn the_files_go_back_only_in_a_worktree() {
    let mut runtime = scene("rewind");
    runtime.update(|app, _| rewind_scenes::shown(app, false, false));
    settle(&mut runtime);
    runtime.click("again/sent/buttons/edit-from-here");
    settle(&mut runtime);
    runtime.frame(1.0);
    runtime.click("rewind-files");
    settle(&mut runtime);
    assert_eq!(rollbacks(&runtime), []);
    assert!(runtime.find("rewind-confirm").is_some());

    runtime.update(|app, _| rewind_scenes::shown(app, false, true));
    settle(&mut runtime);
    runtime.click("again/sent/buttons/edit-from-here");
    settle(&mut runtime);
    runtime.frame(1.0);
    runtime.click("rewind-files");
    settle(&mut runtime);
    let (_, sent) = rollbacks(&runtime).pop().expect("a command");
    assert_eq!(sent["restoreFiles"], true);
}

#[test]
fn the_repositories_of_a_task_folder_go_back_where_its_own_snapshot_is_missing() {
    let mut runtime = scene("rewind");
    runtime.update(|app, _| rewind_scenes::shown(app, false, true));
    settle(&mut runtime);
    show(&mut runtime, |thread| {
        let mut facts = (*thread.rewind).clone();
        for mark in &mut facts.marks {
            "missing".clone_into(&mut mark.status);
        }
        let mut lib = facts.marks[1].clone();
        "lib-1".clone_into(&mut lib.id);
        "lib".clone_into(&mut lib.scope);
        "ready".clone_into(&mut lib.status);
        facts.scopes.push(rewind::Scope {
            id: "lib".to_owned(),
            repository_path: Some("lib".to_owned()),
            cwd: "/tasks/t1/lib".to_owned(),
            ..rewind::Scope::default()
        });
        facts.marks.push(lib);
        thread.rewind = Arc::new(facts);
    });
    runtime.click("again/sent/buttons/edit-from-here");
    settle(&mut runtime);
    // Not before the task folder has said what it is.
    assert!(off(&runtime, "rewind-files"));
    let (number, asked) = calls(&runtime, "workspace.taskFolder")
        .pop()
        .expect("asked");
    assert!(asked["worktreePath"].is_string(), "{asked}");
    let folder = json!({"taskFolder": {"root": "/tasks/t1", "projectIsWorktree": false}});
    answer(&mut runtime, number, Ok(folder));
    let words = runtime.elements().into_iter();
    let words = words
        .filter_map(|one| one.text.or(one.label))
        .collect::<Vec<_>>();
    assert!(
        words.iter().any(|one| one == rewind::RESTORE_REPOSITORIES),
        "{words:?}"
    );
    runtime.frame(1.0);
    runtime.click("rewind-files");
    settle(&mut runtime);
    let (_, sent) = rollbacks(&runtime).pop().expect("a command");
    assert_eq!(sent["restoreFiles"], true);
}

#[test]
fn the_message_comes_back_only_when_the_thread_has_gone_back() {
    let mut runtime = scene("rewind");
    let (number, sent) = rewind_second(&mut runtime);
    assert_eq!(sent["threadId"], "t1");
    assert_eq!(sent["scopeId"], "scope");
    assert_eq!(sent["checkpointId"], "checkpoint-1");
    assert_eq!(sent["restoreFiles"], false);
    assert_eq!(draft(&runtime), "", "not before the server has done it");

    // Nothing is sent into the thread meanwhile, and what is typed stays.
    runtime.click("message");
    enter(&mut runtime, "meanwhile");
    settle(&mut runtime);
    assert!(
        !actions(&runtime)
            .iter()
            .any(|a| matches!(a, Action::Send { .. }))
    );
    assert_eq!(draft(&runtime), "meanwhile");
    assert!(off(&runtime, "ask/sent/buttons/edit-from-here"));

    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    assert_eq!(draft(&runtime), "meanwhile");
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), format!("meanwhile\n\n{AGAIN}"));
    assert_eq!(notice(&runtime), None);
    assert!(runtime.find("again").is_none());
    assert!(!runtime.state.main().expect("main").rewinding());
}

#[test]
fn a_failure_is_shown_and_the_field_stays_as_it_is() {
    // The server refuses the command.
    let mut runtime = scene("rewind");
    let (number, _) = rewind_second(&mut runtime);
    let refusal = Refusal {
        tag: "OrchestrationV2DispatchCommandError".into(),
        text: "File restore requires an isolated worktree.".into(),
    };
    answer(&mut runtime, number, Err(refusal));
    assert_eq!(
        notice(&runtime),
        Some("File restore requires an isolated worktree.")
    );
    assert_eq!(draft(&runtime), "");
    assert!(!off(&runtime, "again/sent/buttons/edit-from-here"));

    // The server takes it and gives up later.
    let (number, sent) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    let request = sent["commandId"].as_str().expect("an id").to_owned();
    show(&mut runtime, move |thread| {
        let mut facts = (*thread.rewind).clone();
        facts.thread.rollback_failure = Some(Failure {
            request_id: request,
            message: "The thread could not be rolled back.".into(),
        });
        thread.rewind = Arc::new(facts);
    });
    assert_eq!(
        notice(&runtime),
        Some("The thread could not be rolled back.")
    );
    assert_eq!(draft(&runtime), "");
    assert!(!runtime.state.main().expect("main").rewinding());
}

#[test]
fn a_connection_that_breaks_before_the_answer_loses_nothing() {
    let mut runtime = scene("rewind");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.draft.replace_text("meanwhile");
    });
    settle(&mut runtime);
    let (number, _) = rewind_second(&mut runtime);
    assert!(off(&runtime, "again/sent/buttons/edit-from-here"));
    let sentence = "The connection broke before the server answered.";
    let gone = Refusal {
        tag: NOT_REACHED.into(),
        text: sentence.into(),
    };
    answer(&mut runtime, number, Err(gone));
    // It says so, the field is as it was, and nothing is sent again by itself.
    assert_eq!(notice(&runtime), Some(sentence));
    assert_eq!(draft(&runtime), "meanwhile");
    assert_eq!(rollbacks(&runtime).len(), 1);
    assert!(!runtime.state.main().expect("main").rewinding());

    // The thread stands as before, and the person presses again.
    assert!(!off(&runtime, "again/sent/buttons/edit-from-here"));
    let (number, _) = rewind_second(&mut runtime);
    assert_eq!(rollbacks(&runtime).len(), 2);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), format!("meanwhile\n\n{AGAIN}"), "once");
}

#[test]
fn what_was_done_before_the_connection_broke_still_gives_the_message_back() {
    let mut runtime = scene("rewind");
    let (number, _) = rewind_second(&mut runtime);
    let gone = Refusal {
        tag: NOT_REACHED.into(),
        text: "The connection broke before the server answered.".into(),
    };
    answer(&mut runtime, number, Err(gone));
    // It had been done after all.
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), AGAIN);
    assert_eq!(notice(&runtime), None, "and nothing is left to complain of");
}

#[test]
fn a_rewind_that_takes_too_long_says_so_and_loses_nothing() {
    let mut runtime = scene("rewind");
    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let due = main.rewind_clock(scenes::NOW).expect("a deadline");
        assert_eq!(due, scenes::NOW + rewind::PATIENCE_MS);
        assert_eq!(main.rewind_clock(due - 1), Some(due));
        assert_eq!(main.rewind_clock(due), None);
    });
    settle(&mut runtime);
    assert_eq!(notice(&runtime), Some(rewind::TIMED_OUT));
    assert!(!off(&runtime, "again/sent/buttons/edit-from-here"));
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), AGAIN);
}

#[test]
fn a_thread_that_runs_or_has_changed_is_not_rewound() {
    let mut runtime = scene("rewind");
    runtime.click("again/sent/buttons/edit-from-here");
    settle(&mut runtime);
    // A turn starts while the question is open.
    show(&mut runtime, |thread| {
        let mut runs: Vec<_> = thread.runs.to_vec();
        runs[1].status = talia_native_client::thread::RunStatus::Running;
        thread.runs = runs.into();
    });
    runtime.frame(1.0);
    runtime.click("rewind-keep");
    settle(&mut runtime);
    assert_eq!(rollbacks(&runtime), []);
    assert_eq!(
        notice(&runtime),
        Some("Interrupt the current turn before reverting checkpoints.")
    );
    assert!(off(&runtime, "again/sent/buttons/edit-from-here"));

    // The message no longer goes back to where it did.
    let mut runtime = scene("rewind");
    runtime.click("again/sent/buttons/edit-from-here");
    settle(&mut runtime);
    show(&mut runtime, |thread| {
        let mut facts = (*thread.rewind).clone();
        facts.targets.insert("again".into(), 0);
        thread.rewind = Arc::new(facts);
    });
    runtime.frame(1.0);
    runtime.click("rewind-keep");
    settle(&mut runtime);
    assert_eq!(rollbacks(&runtime), []);
    assert_eq!(notice(&runtime), Some(rewind::CHANGED));
}

/// The second message with these attachments and this context.
fn carrying(runtime: &mut Runtime<App>, attachments: Vec<Value>, context: Value) {
    show(runtime, move |thread| {
        let mut items: Vec<_> = thread.items.to_vec();
        let mut item: Item = (*items[2]).clone();
        item.kind = Kind::User {
            steer: None,
            text: AGAIN.into(),
            attachments,
            context,
            retried: false,
            author: Author::You,
            fresh: false,
            script: None,
            switch: None,
        };
        items[2] = Arc::new(item);
        thread.items = items.into();
    });
}

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

fn stored(kind: &str, id: &str, name: &str, mime: &str) -> Value {
    json!({"type": kind, "id": id, "name": name, "mimeType": mime, "sizeBytes": 33})
}

/// The addresses that a rewind asked for. The row asks for its own pictures, without a name.
fn urls(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let mut calls = calls(runtime, "assets.createUrl");
    calls.retain(|(_, payload)| payload["resource"].get("fileName").is_some());
    calls
}

fn fetches(runtime: &Runtime<App>) -> Vec<u64> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Fetch { number, .. } => Some(*number),
            _ => None,
        })
        .collect()
}

fn arrives(runtime: &mut Runtime<App>, bytes: Result<&'static [u8], ()>) {
    let number = fetches(runtime).pop().expect("a fetch");
    arrives_at(runtime, number, bytes);
}

fn arrives_at(runtime: &mut Runtime<App>, number: u64, bytes: Result<&'static [u8], ()>) {
    runtime.update(move |app, _| {
        let file = bytes
            .map(|bytes| File {
                bytes: bytes.into(),
                decoded: None,
            })
            .map_err(|()| Refusal {
                tag: String::new(),
                text: "Not there.".into(),
            });
        app.main_mut()
            .expect("main")
            .heard(Event::Fetched { number, file });
    });
    settle(runtime);
}

#[test]
fn attachments_are_in_hand_before_anything_is_thrown_away() {
    let pictures = || vec![stored("image", "a1", "shot.png", "image/png")];
    let ask = |runtime: &mut Runtime<App>| {
        runtime.click("again/sent/buttons/edit-from-here");
        settle(runtime);
        runtime.frame(1.0);
        runtime.click("rewind-keep");
        settle(runtime);
    };

    // The picture cannot be got: the thread stays.
    let mut runtime = scene("rewind");
    carrying(&mut runtime, pictures(), Value::Null);
    ask(&mut runtime);
    let (number, payload) = urls(&runtime).pop().expect("asked");
    assert_eq!(payload["resource"]["attachmentId"], "a1");
    assert_eq!(rollbacks(&runtime), []);
    answer(
        &mut runtime,
        number,
        Ok(json!({"relativeUrl": "/api/assets/t/a1.png"})),
    );
    arrives(&mut runtime, Err(()));
    assert_eq!(rollbacks(&runtime), []);
    assert_eq!(
        notice(&runtime),
        Some("Could not restore attachment: shot.png")
    );
    assert!(!runtime.state.main().expect("main").rewinding());

    // It can: then the command goes, and the picture is back in the field afterwards.
    ask(&mut runtime);
    let (number, _) = urls(&runtime).pop().expect("asked");
    answer(
        &mut runtime,
        number,
        Ok(json!({"relativeUrl": "/api/assets/t/a1.png"})),
    );
    assert_eq!(rollbacks(&runtime), []);
    arrives(&mut runtime, Ok(PNG));
    let (number, _) = rollbacks(&runtime).pop().expect("a command");
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    show(&mut runtime, rewound);
    let main = runtime.state.main().expect("main");
    assert_eq!(main.pictures().len(), 1);
    assert_eq!(main.pictures()[0].name, "shot.png");
    assert_eq!(main.draft.text, AGAIN);
}

#[test]
fn what_cannot_be_put_back_refuses() {
    let element = json!({"records": [{"kind": "element", "contextId": "c"}]});
    let odd = vec![stored("voice", "v", "memo", "audio/ogg")];
    for (attachments, context, why) in [
        (Vec::new(), element, rewind::LOST_CONTEXT),
        (odd, Value::Null, rewind::UNKNOWN_ATTACHMENT),
    ] {
        let mut runtime = scene("rewind");
        carrying(&mut runtime, attachments, context);
        runtime.click("again/sent/buttons/edit-from-here");
        settle(&mut runtime);
        runtime.frame(1.0);
        runtime.click("rewind-keep");
        settle(&mut runtime);
        assert_eq!(rollbacks(&runtime), []);
        assert_eq!(notice(&runtime), Some(why));
    }
}

#[test]
fn lines_of_a_terminal_and_of_a_diff_come_back_as_chips_and_are_sent_again() {
    const WORDS: &str = "Why does [Zsh line 3](t3-context://v1/terminal/terminal_1) come from \
        [signal.rs L2](t3-context://v1/review-comment/review-comment_r1)";
    let line = json!({"version": 1, "contextId": "terminal_1", "kind": "terminal",
        "label": "Zsh line 3", "terminalId": "term-1", "terminalLabel": "Zsh",
        "lineStart": 3, "lineEnd": 3, "text": "exit 1"});
    let comment = json!({"version": 1, "contextId": "review-comment_r1",
        "kind": "review-comment", "label": "signal.rs L2", "sectionId": "branch",
        "sectionTitle": "Branch changes", "filePath": "src/signal.rs", "startIndex": 1,
        "endIndex": 1, "rangeLabel": "+2", "text": "Why 900?",
        "diff": "@@ -0,0 +2,1 @@\n+900", "fenceLanguage": "diff"});
    let context = json!({"version": 1, "records": [line, comment]});
    let sent = context.clone();
    let mut runtime = scene("rewind");
    show(&mut runtime, move |thread| {
        let mut items: Vec<_> = thread.items.to_vec();
        let mut item: Item = (*items[2]).clone();
        item.kind = Kind::User {
            steer: None,
            text: WORDS.into(),
            attachments: Vec::new(),
            context: sent,
            retried: false,
            author: Author::You,
            fresh: false,
            script: None,
            switch: None,
        };
        items[2] = Arc::new(item);
        thread.items = items.into();
    });
    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    show(&mut runtime, rewound);
    assert_eq!(notice(&runtime), None);
    assert_eq!(
        draft(&runtime),
        "Why does Zsh line 3 come from signal.rs L2"
    );
    assert_eq!(main_of(&runtime).draft.pills().count(), 2);

    // Not a click: a chip can stand in the middle of the field, and a click on it shows it.
    runtime.focus_by_role("textbox", "Message");
    enter(&mut runtime, "");
    settle(&mut runtime);
    let message = { actions(&runtime).iter().rev() }.find_map(|one| match one {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    });
    let message = message.expect("a message");
    assert_eq!(message.text, WORDS);
    let records = &message.context.expect("context")["records"];
    // The comment first, then the terminal's lines, each as it was.
    assert_eq!(
        records,
        &json!([context["records"][1], context["records"][0]])
    );
}

#[test]
fn a_thread_left_meanwhile_has_its_message_on_the_way_back() {
    let mut runtime = scene("rewind");
    let (number, _) = rewind_second(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("t2"));
    settle(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    runtime.update(|app, _| app.main_mut().expect("main").open_thread("t1"));
    settle(&mut runtime);
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), AGAIN);
}

/// Lets so much time pass that the app gives up on what was asked.
fn too_long(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let due = main.rewind_clock(scenes::NOW).expect("a deadline");
        main.rewind_clock(due);
    });
    settle(runtime);
}

fn open(runtime: &mut Runtime<App>, thread: &'static str) {
    runtime.update(move |app, _| app.main_mut().expect("main").open_thread(thread));
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

#[test]
fn a_try_that_was_given_up_still_gives_its_message_back() {
    // The second try is refused, and the first succeeds after all.
    let mut runtime = scene("rewind");
    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    too_long(&mut runtime);
    let (number, _) = rewind_second(&mut runtime);
    assert_eq!(rollbacks(&runtime).len(), 2);
    let busy = Refusal {
        tag: "OrchestrationV2DispatchCommandError".into(),
        text: "A rollback is under way.".into(),
    };
    answer(&mut runtime, number, Err(busy));
    assert_eq!(draft(&runtime), "");
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), AGAIN);

    // The first succeeds while the second still gets the picture.
    let mut runtime = scene("rewind");
    let picture = vec![stored("image", "a1", "shot.png", "image/png")];
    carrying(&mut runtime, picture, Value::Null);
    let ask = |runtime: &mut Runtime<App>| {
        press(runtime, "again/sent/buttons/edit-from-here");
        runtime.frame(1.0);
        press(runtime, "rewind-keep");
    };
    ask(&mut runtime);
    let (number, _) = urls(&runtime).pop().expect("asked");
    answer(
        &mut runtime,
        number,
        Ok(json!({"relativeUrl": "/api/assets/t/1.png"})),
    );
    arrives(&mut runtime, Ok(PNG));
    let (number, _) = rollbacks(&runtime).pop().expect("a command");
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    too_long(&mut runtime);
    assert_eq!(notice(&runtime), Some(rewind::TIMED_OUT));
    ask(&mut runtime);
    show(&mut runtime, rewound);
    let main = runtime.state.main().expect("main");
    assert_eq!(main.draft.text, AGAIN);
    assert_eq!(main.pictures().len(), 1, "once");
    assert_eq!(notice(&runtime), None, "it did not take too long after all");
    assert_eq!(rollbacks(&runtime).len(), 1);
}

#[test]
fn a_second_try_for_an_earlier_message_brings_each_back_once() {
    let mut runtime = scene("rewind");
    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    too_long(&mut runtime);
    press(&mut runtime, "ask/sent/buttons/edit-from-here");
    runtime.frame(1.0);
    press(&mut runtime, "rewind-keep");
    let (number, _) = rollbacks(&runtime).pop().expect("a command");
    answer(&mut runtime, number, Ok(json!({"sequence": 2})));
    show(&mut runtime, |thread| {
        let mut facts = (*thread.rewind).clone();
        for run in &mut facts.runs {
            "rolled_back".clone_into(&mut run.status);
        }
        facts.agents[0].last_run_ordinal = None;
        thread.rewind = Arc::new(facts);
        thread.items = Vec::new().into();
    });
    let first = "Why does the fog signal start a minute late?";
    assert_eq!(draft(&runtime), format!("{first}\n\n{AGAIN}"));
}

#[test]
fn what_arrives_for_a_try_that_failed_is_not_the_next_ones() {
    let mut runtime = scene("rewind");
    let pictures = vec![
        stored("image", "a1", "one.png", "image/png"),
        stored("image", "a2", "two.png", "image/png"),
    ];
    carrying(&mut runtime, pictures, Value::Null);
    // Asks, gives both addresses, and tells which fetch is for which.
    let ask = |runtime: &mut Runtime<App>| {
        let before = fetches(runtime).len();
        press(runtime, "again/sent/buttons/edit-from-here");
        runtime.frame(1.0);
        press(runtime, "rewind-keep");
        let asked = urls(runtime);
        for (at, (number, _)) in asked[asked.len() - 2..].iter().enumerate() {
            let address = json!({"relativeUrl": format!("/api/assets/t/{at}.png")});
            answer(runtime, *number, Ok(address));
        }
        fetches(runtime).split_off(before)
    };
    let first = ask(&mut runtime);
    arrives_at(&mut runtime, first[0], Err(()));
    assert!(!runtime.state.main().expect("main").rewinding());

    let second = ask(&mut runtime);
    arrives_at(&mut runtime, first[1], Ok(PNG));
    arrives_at(&mut runtime, second[0], Ok(PNG));
    assert_eq!(rollbacks(&runtime), [], "its second picture is not here");
    arrives_at(&mut runtime, second[1], Ok(PNG));
    assert_eq!(rollbacks(&runtime).len(), 1);
}

fn last_sent(runtime: &Runtime<App>) -> Outgoing {
    let message = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    });
    message.expect("sent")
}

#[test]
fn a_message_on_its_way_holds_a_rewind_back() {
    let mut runtime = scene("rewind");
    // The question is open when the message goes.
    press(&mut runtime, "again/sent/buttons/edit-from-here");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("main");
        main.draft.replace_text("And the lamp?");
        main.send(tx);
    });
    settle(&mut runtime);
    runtime.frame(1.0);
    press(&mut runtime, "rewind-keep");
    assert_eq!(rollbacks(&runtime), []);
    assert!(off(&runtime, "again/sent/buttons/edit-from-here"));

    // Taken by the server, and not yet in the thread.
    let message = last_sent(&runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        main.heard(Event::Sent {
            thread: "t1".into(),
            message,
            sequence: 50,
        });
    });
    settle(&mut runtime);
    assert!(off(&runtime, "again/sent/buttons/edit-from-here"));
    show(&mut runtime, |thread| {
        let mut facts = (*thread.rewind).clone();
        facts.sequence = 50;
        thread.rewind = Arc::new(facts);
    });
    assert!(!off(&runtime, "again/sent/buttons/edit-from-here"));

    // One that did not arrive holds nothing back.
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("main");
        main.draft.replace_text("And the horn?");
        main.send(tx);
    });
    settle(&mut runtime);
    assert!(off(&runtime, "again/sent/buttons/edit-from-here"));
    let message = last_sent(&runtime);
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("main");
        main.heard(Event::NotSent {
            thread: "t1".into(),
            message,
            reason: "Not connected.".into(),
            maybe_arrived: false,
        });
    });
    settle(&mut runtime);
    assert!(!off(&runtime, "again/sent/buttons/edit-from-here"));

    // Nor is a run that is only about to start passed over.
    show(&mut runtime, |thread| {
        let mut facts = (*thread.rewind).clone();
        facts.starting = true;
        thread.rewind = Arc::new(facts);
    });
    assert!(off(&runtime, "again/sent/buttons/edit-from-here"));
}

#[test]
fn leaving_a_thread_drops_the_question_and_a_late_success_takes_back_the_complaint() {
    let mut runtime = scene("rewind");
    press(&mut runtime, "again/sent/buttons/edit-from-here");
    open(&mut runtime, "t2");
    open(&mut runtime, "t1");
    assert!(runtime.find("rewind-confirm").is_none());

    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    open(&mut runtime, "t2");
    too_long(&mut runtime);
    open(&mut runtime, "t1");
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), AGAIN);
    assert_eq!(notice(&runtime), None);
}

fn git(folder: &Path, home: &Path, arguments: &[&str]) {
    let done = Command::new("git")
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(arguments)
        .current_dir(folder)
        .output()
        .expect("git runs");
    assert!(done.status.success(), "{arguments:?}: {done:?}");
}

fn said(runtime: &Runtime<App>) -> Vec<String> {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = thread.map(|thread| &thread.items[..]).unwrap_or_default();
    { items.iter() }
        .filter_map(|item| match &item.kind {
            Kind::User { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn message(runtime: &Runtime<App>, wanted: &str) -> String {
    let thread = runtime.state.main().and_then(|main| main.thread());
    let items = &thread.expect("a thread").items;
    let item = { items.iter() }
        .find(|item| matches!(&item.kind, Kind::User { text, .. } if text == wanted));
    item.expect("the message").id.clone()
}

/// Sends the line and waits for its turn to end, with the button under it.
fn turn(runtime: &mut Runtime<App>, line: &str) {
    runtime.click("message");
    enter(runtime, line);
    let line = line.to_owned();
    until(runtime, "the turn", |runtime| {
        let over = !runtime.state.main().is_some_and(|main| main.is_running());
        // The button takes a press again once the thread shows what the server took.
        over && said(runtime).contains(&line) && {
            let key = format!("{}/sent/buttons/edit-from-here", message(runtime, &line));
            runtime.find(&key).is_some() && !off(runtime, &key)
        }
    });
}

/// Presses "Edit from here" under the message, then `answer`, and waits for the thread.
fn go_back(runtime: &mut Runtime<App>, line: &str, button: &str) {
    let item = message(runtime, line);
    runtime.click(&format!("{item}/sent/buttons/edit-from-here"));
    runtime.frame(FRAME);
    until(runtime, "the question", |runtime| {
        runtime.find(button).is_some()
    });
    runtime.frame(1.0);
    runtime.click(button);
    let line = line.to_owned();
    until(runtime, "the rewind", |runtime| {
        !said(runtime).contains(&line) && draft(runtime).contains(&line)
    });
}

/// A thread in a worktree of its own, on a real server, open in the app.
struct Real {
    tokio: tokio::runtime::Runtime,
    home: Home,
    server: Server,
    runtime: Runtime<App>,
    tree: PathBuf,
}

impl Real {
    fn start() -> Self {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let home = Home::new();
        let user = home.path().join("home");
        let project = home.path().join("project");
        let tree = home.path().join("tree");
        git(&project, &user, &["init", "-q", "-b", "main"]);
        std::fs::write(project.join("readme"), "here\n").expect("a file");
        git(&project, &user, &["add", "."]);
        git(&project, &user, &["commit", "-qm", "start"]);
        let folder = tree.display().to_string();
        git(
            &project,
            &user,
            &["worktree", "add", "-q", "-b", "feature", &folder],
        );

        let (server, link) = tokio.block_on(async {
            let server = Server::start(&home, 0).await;
            let session = server.pair().await;
            server.create_project(&home, &session).await;
            let thread = json!({
                "type": "thread.create", "createdBy": "user", "creationSource": "web",
                "commandId": "command-one", "threadId": "one", "projectId": PROJECT,
                "title": "Lamp",
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
                "runtimeMode": "full-access", "interactionMode": "default",
                "branch": "feature", "worktreePath": tree.display().to_string(),
            });
            call(&session, "orchestration.dispatchCommand", &thread).await;
            let link = server.new_pairing_url(&session).await;
            (server, link)
        });
        let host = host_with(Store::in_home(&user), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime.click("link");
        enter(&mut runtime, &link);
        until(&mut runtime, "opening the thread", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.thread().is_some())
        });
        Self {
            tokio,
            home,
            server,
            runtime,
            tree,
        }
    }
}

#[test]
fn a_real_thread_goes_back_with_and_without_its_files() {
    let Real {
        tokio,
        home: _home,
        server,
        mut runtime,
        tree,
    } = Real::start();
    let (first, second) = ("write first.txt", "write second.txt");
    turn(&mut runtime, first);
    turn(&mut runtime, second);
    let there = |name: &str| tree.join(name).exists();
    assert!(there("first.txt") && there("second.txt"));

    go_back(&mut runtime, second, "rewind-files");
    assert_eq!(said(&runtime), [first]);
    assert_eq!(draft(&runtime), second);
    assert!(there("first.txt") && !there("second.txt"));
    assert_eq!(main_of(&runtime).notice, None);

    go_back(&mut runtime, first, "rewind-keep");
    assert_eq!(said(&runtime), [""; 0]);
    assert_eq!(draft(&runtime), format!("{second}\n\n{first}"));
    assert!(there("first.txt"), "the files were to stay");

    // The edited message is sent again.
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    let sent = format!("{second}\n\n{first}");
    until(&mut runtime, "the turn", |runtime| {
        said(runtime) == [sent.clone()] && !main_of(runtime).is_running()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_quote_in_the_message_comes_back_as_its_chip() {
    let link = "[Assistant quote](t3-citation://v1/environment/t1/message-source\
                ?text=two+readings&start=13&end=25&prefix=&suffix=)";
    let sent = format!("Why {link} below the limit?");
    let mut runtime = scene("rewind");
    let words = sent.clone();
    show(&mut runtime, move |thread| {
        let mut items: Vec<_> = thread.items.to_vec();
        let mut item: Item = (*items[2]).clone();
        item.kind = Kind::User {
            steer: None,
            text: words,
            attachments: Vec::new(),
            context: Value::Null,
            retried: false,
            author: Author::You,
            fresh: false,
            script: None,
            switch: None,
        };
        items[2] = Arc::new(item);
        thread.items = items.into();
    });
    // Words that are written already, with a quote of their own, stay in front.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.draft.replace_text("meanwhile");
    });
    settle(&mut runtime);
    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    show(&mut runtime, rewound);
    let main = runtime.state.main().expect("main");
    assert_eq!(main.draft_words(), format!("meanwhile\n\n{sent}"));
    assert!(
        !main.draft.text.contains("t3-citation"),
        "{}",
        main.draft.text
    );
    assert_eq!(main.draft.pills().count(), 1);

    // A second rewind joins to the words of the field, not to what its chips show.
    let before = main.draft_words();
    show(&mut runtime, |thread| *thread = rewind_scenes::thread());
    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    show(&mut runtime, rewound);
    let main = runtime.state.main().expect("main");
    assert_eq!(main.draft_words(), format!("{before}\n\n{AGAIN}"));
}

#[test]
fn a_message_that_comes_back_does_not_go_into_a_queued_one_being_edited() {
    let mut runtime = scene("rewind");
    // Held in the queue, as after Stop: no turn runs.
    show(&mut runtime, |thread| {
        thread.queued = vec![Queued {
            run: "r3".into(),
            message: String::new(),
            text: "And the lamp?".into(),
            attachments: Vec::new(),
            editable: true,
            held: false,
            joins: None,
        }]
        .into();
    });
    runtime.update(|app, _| app.main_mut().expect("main").edit_queued("r3"));
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "And the lamp?");
    let (number, _) = rewind_second(&mut runtime);
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), "And the lamp?");
    runtime.update(|app, _| app.main_mut().expect("main").cancel_queued_edit());
    settle(&mut runtime);
    assert_eq!(
        draft(&runtime),
        AGAIN,
        "it waited with the thread's own words"
    );
}

#[test]
fn a_rewind_cut_off_by_a_broken_connection_is_not_sent_again() {
    let Real {
        tokio,
        home,
        server,
        mut runtime,
        tree,
    } = Real::start();
    let (first, second) = ("write first.txt", "write second.txt");
    turn(&mut runtime, first);
    turn(&mut runtime, second);

    // The server hangs, the files are asked back, and the server goes without having read it.
    let item = message(&runtime, second);
    runtime.click(&format!("{item}/sent/buttons/edit-from-here"));
    runtime.frame(FRAME);
    until(&mut runtime, "the question", |runtime| {
        runtime.find("rewind-files").is_some()
    });
    server.freeze();
    runtime.frame(1.0);
    runtime.click("rewind-files");
    for _ in 0..20 {
        runtime.frame(FRAME);
    }
    let port = server.port();
    tokio.block_on(server.kill());
    let server = tokio.block_on(Server::start(&home, port));
    until(&mut runtime, "the server again", |runtime| {
        let main = main_of(runtime);
        matches!(main.view.connection, Connection::Connected { .. }) && !main.rewinding()
    });
    assert_eq!(
        main_of(&runtime).notice.as_deref(),
        Some("The connection broke before the server answered.")
    );

    // Another turn runs through: had the command been kept, it would have gone before it.
    let third = "write third.txt";
    turn(&mut runtime, third);
    assert_eq!(said(&runtime), [first, second, third]);
    assert!(tree.join("second.txt").exists() && tree.join("third.txt").exists());
    assert_eq!(draft(&runtime), "");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The same server is paired again while this screen is shown.
pub(crate) fn pair_the_same_again(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        app.machines.current = Some("lighthouse".into());
        app.add_machine();
        let mut pairing = Pairing::default();
        pairing.phase = Phase::Replace {
            was: "http://127.0.0.1:2".into(),
            session: Box::new(Session {
                origin: "http://127.0.0.1:1".into(),
                environment_id: "lighthouse".into(),
                label: "Lighthouse".into(),
                token: "token".into(),
            }),
            asked: 0,
        };
        app.screen = Screen::Pairing(Box::new(pairing));
        app.answer_replace(true);
    });
    settle(runtime);
}

/// The scene, with a place of its own for what is saved.
fn saving_scene(home: &Home) -> Runtime<App> {
    let host = host_with(Store::in_home(&home.path().join("home")), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    rewind_scenes::shown(&mut runtime.state, false, true);
    settle(&mut runtime);
    runtime
}

#[test]
fn pairing_the_same_server_again_takes_along_what_a_rewind_holds() {
    let home = Home::new();
    let mut runtime = saving_scene(&home);
    rewind_second(&mut runtime);
    pair_the_same_again(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut thread = rewind_scenes::thread();
        rewound(&mut thread);
        let mut view = main.view.clone();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(draft(&runtime), AGAIN);
    // It was done after all, so nothing is left to say.
    assert_eq!(notice(&runtime), None);

    // One whose answer had not come says so, while the thread is as it was.
    let mut runtime = saving_scene(&home);
    rewind_second(&mut runtime);
    pair_the_same_again(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        view.thread = Some(Arc::new(rewind_scenes::thread()));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert_eq!(notice(&runtime), Some(rewind::NO_ANSWER));
    assert!(!runtime.state.main().expect("main").rewinding());

    // One that still gets its attachments has thrown nothing away, and says that it stopped.
    let mut runtime = saving_scene(&home);
    let picture = vec![stored("image", "a1", "shot.png", "image/png")];
    carrying(&mut runtime, picture, Value::Null);
    press(&mut runtime, "again/sent/buttons/edit-from-here");
    runtime.frame(1.0);
    press(&mut runtime, "rewind-keep");
    pair_the_same_again(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        view.thread = Some(Arc::new(rewind_scenes::thread()));
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert!(!runtime.state.main().expect("main").rewinding());
    assert_eq!(notice(&runtime), Some(rewind::CHANGED));
}

#[test]
fn an_attachment_that_does_not_come_back_is_named() {
    let mut runtime = scene("rewind");
    press(&mut runtime, "ask/sent/buttons/edit-from-here");
    runtime.frame(1.0);
    press(&mut runtime, "rewind-keep");
    let (number, _) = rollbacks(&runtime).pop().expect("a command");
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    too_long(&mut runtime);
    // A second try, for the later message, still gets its picture when the first succeeds.
    let picture = vec![stored("image", "a1", "shot.png", "image/png")];
    carrying(&mut runtime, picture, Value::Null);
    press(&mut runtime, "again/sent/buttons/edit-from-here");
    runtime.frame(1.0);
    press(&mut runtime, "rewind-keep");
    show(&mut runtime, |thread| {
        let mut facts = (*thread.rewind).clone();
        for run in &mut facts.runs {
            "rolled_back".clone_into(&mut run.status);
        }
        facts.agents[0].last_run_ordinal = None;
        thread.rewind = Arc::new(facts);
        thread.items = Vec::new().into();
    });
    let first = "Why does the fog signal start a minute late?";
    assert_eq!(draft(&runtime), format!("{first}\n\n{AGAIN}"));
    assert_eq!(
        notice(&runtime),
        Some("Could not restore attachment: shot.png")
    );
}
