//! Editing an earlier message and going back to it.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with, rewind_scenes, scenes};
use talia_native_client::attached::File;
use talia_native_client::rewind::{self, Failure};
use talia_native_client::thread::{Item, Kind, ThreadView};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal, Store};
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

/// Presses the button of the second message, and "keep changes".
fn rewind_second(runtime: &mut Runtime<App>) -> (u64, Value) {
    runtime.click("again/actions/edit-from-here");
    settle(runtime);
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
    for key in ["ask/actions/edit-from-here", "again/actions/edit-from-here"] {
        assert!(runtime.find(key).is_some(), "{key}");
    }
    assert!(runtime.find("again/actions/copy-message").is_some());
    assert!(!off(&runtime, "again/actions/edit-from-here"));

    // A provider that cannot rewind has no button at all.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let config = json!({"providers": [
            {"instanceId": "claudeAgent", "supportsConversationRollback": false}]});
        main.set_config(&config);
    });
    settle(&mut runtime);
    assert!(runtime.find("again/actions/edit-from-here").is_none());
    assert!(runtime.find("again/actions/copy-message").is_some());
}

#[test]
fn cancel_and_escape_throw_nothing_away() {
    let mut runtime = scene("rewind");
    for escape in [false, true] {
        runtime.click("again/actions/edit-from-here");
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
    runtime.click("again/actions/edit-from-here");
    settle(&mut runtime);
    runtime.click("rewind-files");
    settle(&mut runtime);
    assert_eq!(rollbacks(&runtime), []);
    assert!(runtime.find("rewind-confirm").is_some());

    runtime.update(|app, _| rewind_scenes::shown(app, false, true));
    settle(&mut runtime);
    runtime.click("again/actions/edit-from-here");
    settle(&mut runtime);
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
    assert!(off(&runtime, "ask/actions/edit-from-here"));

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
        tag: "OrchestrationV2DispatchError".into(),
        text: "File restore requires an isolated worktree.".into(),
    };
    answer(&mut runtime, number, Err(refusal));
    assert_eq!(
        notice(&runtime),
        Some("File restore requires an isolated worktree.")
    );
    assert_eq!(draft(&runtime), "");
    assert!(!off(&runtime, "again/actions/edit-from-here"));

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
fn without_an_answer_the_message_is_still_kept() {
    let mut runtime = scene("rewind");
    let (number, _) = rewind_second(&mut runtime);
    let gone = Refusal {
        tag: NOT_REACHED.into(),
        text: "The connection broke.".into(),
    };
    answer(&mut runtime, number, Err(gone));
    assert_eq!(notice(&runtime), Some("The connection broke."));
    // It had been done after all.
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), AGAIN);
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
    assert!(!off(&runtime, "again/actions/edit-from-here"));
    show(&mut runtime, rewound);
    assert_eq!(draft(&runtime), AGAIN);
}

#[test]
fn a_thread_that_runs_or_has_changed_is_not_rewound() {
    let mut runtime = scene("rewind");
    runtime.click("again/actions/edit-from-here");
    settle(&mut runtime);
    // A turn starts while the question is open.
    show(&mut runtime, |thread| {
        let mut runs: Vec<_> = thread.runs.to_vec();
        runs[1].status = talia_native_client::thread::RunStatus::Running;
        thread.runs = runs.into();
    });
    runtime.click("rewind-keep");
    settle(&mut runtime);
    assert_eq!(rollbacks(&runtime), []);
    assert_eq!(
        notice(&runtime),
        Some("Interrupt the current turn before reverting checkpoints.")
    );
    assert!(off(&runtime, "again/actions/edit-from-here"));

    // The message no longer goes back to where it did.
    let mut runtime = scene("rewind");
    runtime.click("again/actions/edit-from-here");
    settle(&mut runtime);
    show(&mut runtime, |thread| {
        let mut facts = (*thread.rewind).clone();
        facts.targets.insert("again".into(), 0);
        thread.rewind = Arc::new(facts);
    });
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
            text: AGAIN.into(),
            attachments,
            context,
            retried: false,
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

fn arrives(runtime: &mut Runtime<App>, bytes: Result<&'static [u8], ()>) {
    let fetch = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Fetch { number, .. } => Some(*number),
        _ => None,
    });
    let number = fetch.expect("a fetch");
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
        runtime.click("again/actions/edit-from-here");
        settle(runtime);
        runtime.click("rewind-keep");
        settle(runtime);
    };
    let urls = |runtime: &Runtime<App>| {
        let mut calls = calls(runtime, "assets.createUrl");
        // The row asks for its own picture too.
        calls.retain(|(_, payload)| payload["resource"].get("fileName").is_some());
        calls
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
        Ok(json!({"relativeUrl": "/assets/a1"})),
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
        Ok(json!({"relativeUrl": "/assets/a1"})),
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
    let terminal = json!({"records": [{"kind": "terminal", "contextId": "c"}]});
    let odd = vec![stored("voice", "v", "memo", "audio/ogg")];
    for (attachments, context, why) in [
        (Vec::new(), terminal, rewind::LOST_CONTEXT),
        (odd, Value::Null, rewind::UNKNOWN_ATTACHMENT),
    ] {
        let mut runtime = scene("rewind");
        carrying(&mut runtime, attachments, context);
        runtime.click("again/actions/edit-from-here");
        settle(&mut runtime);
        runtime.click("rewind-keep");
        settle(&mut runtime);
        assert_eq!(rollbacks(&runtime), []);
        assert_eq!(notice(&runtime), Some(why));
    }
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
        over && said(runtime).contains(&line)
            && runtime
                .find(&format!(
                    "{}/actions/edit-from-here",
                    message(runtime, &line)
                ))
                .is_some()
    });
}

/// Presses "Edit from here" under the message, then `answer`, and waits for the thread.
fn go_back(runtime: &mut Runtime<App>, line: &str, button: &str) {
    let item = message(runtime, line);
    runtime.click(&format!("{item}/actions/edit-from-here"));
    runtime.frame(FRAME);
    until(runtime, "the question", |runtime| {
        runtime.find(button).is_some()
    });
    runtime.click(button);
    let line = line.to_owned();
    until(runtime, "the rewind", |runtime| {
        !said(runtime).contains(&line) && draft(runtime).contains(&line)
    });
}

#[test]
fn a_real_thread_goes_back_with_and_without_its_files() {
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
