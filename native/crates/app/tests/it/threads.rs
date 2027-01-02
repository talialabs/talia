//! Starting threads and what is done with one in the list.

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use rune::{ElementInfo, Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::threads::Stage;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::send::Outgoing;
use talia_native_client::shell::{Access, Section, ThreadRow, ThreadState};
use talia_native_client::thread::Kind;
use talia_native_client::threads::snooze;
use talia_native_client::time::millis;
use talia_native_client::{Action, Call, Event, NOT_REACHED, Refusal, Session, Store};
use talia_native_testing::{Home, PROJECT, Server};

use crate::keyboard::primary;
use crate::one_list::shift;
use crate::server::{now, until};
use crate::starts::press_beside;
use crate::window::{actions, main_of, toast, toasted};
use crate::{FRAME, enter, scene, settle};

/// The newest request of a kind, and its number.
pub(crate) fn asked(runtime: &Runtime<App>, method: &str) -> Option<(u64, Call)> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
}

pub(crate) fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let (number, _) = asked(runtime, method).expect(method);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn opened(runtime: &Runtime<App>) -> Option<Option<String>> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Open(thread) => Some(thread.clone()),
            _ => None,
        })
}

/// Presses the new-thread button, types a message and presses Return.
fn write_and_send(runtime: &mut Runtime<App>, words: &str) -> String {
    runtime.click("new-thread");
    crate::take_the_current(runtime);
    settle(runtime);
    let id = main_of(runtime)
        .thread_id()
        .expect("a new thread")
        .to_owned();
    // Nothing is streamed for a thread the server has not got.
    assert_eq!(opened(runtime), Some(None));
    // The message field has the keyboard already.
    enter(runtime, words);
    settle(runtime);
    id
}

#[test]
fn a_new_thread_starts_with_the_message_that_was_typed() {
    let mut runtime = scene("tools");
    let id = write_and_send(&mut runtime, "Light the lamp");
    let (_, launch) = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_eq!(launch.payload["threadId"], id.as_str());
    assert_eq!(launch.payload["projectId"], "p1");
    assert_eq!(launch.payload["initialMessage"]["text"], "Light the lamp");
    assert_eq!(launch.payload["workspaceStrategy"], json!({"type": "root"}));
    assert_eq!(launch.payload["runtimeMode"], "full-access");
    // Its page is the thread's from the press on.
    assert!(runtime.find("draft-heading").is_none());
    assert!(main_of(&runtime).draft_page().is_none());
    assert!(main_of(&runtime).draft.text.is_empty());

    answer(&mut runtime, "orchestration.launchThread", Ok(json!({})));
    assert_eq!(opened(&runtime), Some(Some(id)));
}

#[test]
fn a_launch_that_is_refused_gives_the_message_back() {
    let mut runtime = scene("tools");
    write_and_send(&mut runtime, "Light the lamp");
    let refusal = Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    };
    answer(&mut runtime, "orchestration.launchThread", Err(refusal));
    let main = main_of(&runtime);
    assert_eq!(&*main.draft.text, "Light the lamp");
    assert_eq!(
        main.notice.as_deref(),
        Some("Not sent. The server is full.")
    );
    let draft = main.new_draft().expect("still a new thread");
    assert_eq!(draft.stage, Stage::Writing);
}

/// The server now starts new threads with this access.
fn access_of_new_threads(runtime: &mut Runtime<App>, access: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&json!({"settings": {"defaultRuntimeMode": access}}));
    settle(runtime);
}

/// The access was made less while the server had the launch.
#[test]
fn a_launch_that_is_refused_goes_again_with_the_access_of_now() {
    let mut runtime = scene("tools");
    write_and_send(&mut runtime, "Light the lamp");
    access_of_new_threads(&mut runtime, "approval-required");
    let refusal = Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    };
    answer(&mut runtime, "orchestration.launchThread", Err(refusal));
    let before = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_eq!(before.1.payload["runtimeMode"], "full-access");
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let again = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_ne!(again.0, before.0);
    assert_eq!(again.1.payload["runtimeMode"], "approval-required");
}

/// The settings come before the list that says that the launch was not taken.
#[test]
fn a_launch_of_before_a_restart_comes_back_with_the_access_of_now() {
    let home = tempfile::tempdir().expect("a folder");
    let store = Store::new(home.path().join("app"));
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", true);
    let id = write_and_send(&mut runtime, "Light the lamp");
    let main = runtime.state.main_mut().expect("the main screen");
    main.flush_unsent();
    drop(runtime);

    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.keep_unsent_of(&store, "server", true);
    let mut list = main.view.clone();
    Arc::make_mut(&mut list.shell).copied = true;
    main.show_at_once(list.clone());
    main.open_thread(&id);
    let draft = main.new_draft().expect("the new thread");
    assert!(matches!(draft.stage, Stage::Asked(_)));
    access_of_new_threads(&mut runtime, "approval-required");
    Arc::make_mut(&mut list.shell).copied = false;
    let main = runtime.state.main_mut().expect("the main screen");
    main.show_at_once(list);
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.new_draft().expect("it").stage, Stage::Writing);
    assert_eq!(&*main.draft.text, "Light the lamp");
    assert_eq!(main.access(), Some("approval-required"));
}

/// The news of a new thread is not said of the thread that is open when it comes.
#[test]
fn a_refused_launch_is_said_of_its_own_thread() {
    let mut runtime = scene("tools");
    let id = write_and_send(&mut runtime, "Light the lamp");
    let other = "t2";
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(other);
    assert_eq!(main.thread_id(), Some(other));
    settle(&mut runtime);
    let refusal = Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    };
    answer(&mut runtime, "orchestration.launchThread", Err(refusal));
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.notice, None);
    let said = main.notices_said();
    let (_, title, why) = said.last().expect("a notice");
    assert_eq!(title, "Could not start thread");
    assert_eq!(why.as_deref(), Some("The server is full."));
    main.open_thread(&id);
    let refused = "Not sent. The server is full.";
    assert_eq!(main.notice.as_deref(), Some(refused));
    assert_eq!(&*main.draft.text, "Light the lamp");
}

/// What the client publishes after a reconnect.
fn connected(runtime: &mut Runtime<App>, listed: Option<&str>) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    view.connection = Connection::Connected { failures: 0 };
    if let Some(id) = listed {
        let mut shell = (*view.shell).clone();
        let row = ThreadRow::sample(id, "Light the lamp", "Lighthouse", ThreadState::Working, 0);
        shell.threads.insert(0, Arc::new(row));
        view.shell = Arc::new(shell);
    }
    main.show_at_once(view);
    settle(runtime);
}

fn launches(runtime: &Runtime<App>) -> usize {
    let all = actions(runtime).iter();
    all.filter(|action| {
        matches!(action, Action::Call { call, .. } if call.method == "orchestration.launchThread")
    })
    .count()
}

#[test]
fn a_launch_without_an_answer_gives_the_message_back_and_is_not_sent_again() {
    // The client asks again for a minute, with the same ids. After that, and without a
    // connection, the words are the field's again.
    for (refusal, said) in [
        (
            lost(),
            "It is not known whether the thread was started. The connection broke. \
             Look at the list before you send it again.",
        ),
        (offline(), "Not sent. Not connected."),
    ] {
        let mut runtime = scene("tools");
        write_and_send(&mut runtime, "Light the lamp");
        let (_, call) = asked(&runtime, "orchestration.launchThread").expect("a launch");
        let once_more = Call::change("orchestration.launchThread", call.payload.clone());
        assert_eq!(call, once_more.repeatable());
        answer(&mut runtime, "orchestration.launchThread", Err(refusal));
        assert_eq!(&*main_of(&runtime).draft.text, "Light the lamp");
        assert_eq!(main_of(&runtime).notice.as_deref(), Some(said));
        connected(&mut runtime, None);
        assert_eq!(launches(&runtime), 1);
    }
}

#[test]
fn a_thread_that_turns_up_later_takes_its_words_out_of_the_field() {
    for (added, left) in [("", ""), (" and the stove", "Light the lamp and the stove")] {
        let mut runtime = scene("tools");
        let id = write_and_send(&mut runtime, "Light the lamp");
        answer(&mut runtime, "orchestration.launchThread", Err(lost()));
        for letter in added.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        settle(&mut runtime);
        connected(&mut runtime, Some(&id));
        assert_eq!(&*main_of(&runtime).draft.text, left);
        assert_eq!(opened(&runtime), Some(Some(id)));
        assert!(main_of(&runtime).new_draft().is_none());
        assert_eq!(launches(&runtime), 1);
    }
}

#[test]
fn a_launch_whose_answer_was_lost_is_done_when_the_list_has_it() {
    let mut runtime = scene("tools");
    let id = write_and_send(&mut runtime, "Light the lamp");
    connected(&mut runtime, Some(&id));
    answer(&mut runtime, "orchestration.launchThread", Err(lost()));
    assert_eq!(opened(&runtime), Some(Some(id)));
    assert!(main_of(&runtime).new_draft().is_none());
    assert_eq!(main_of(&runtime).notice, None);
    assert_eq!(launches(&runtime), 1);
}

#[test]
fn a_new_threads_message_stays_while_another_thread_is_open() {
    let mut runtime = scene("tools");
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    settle(&mut runtime);
    let id = main_of(&runtime)
        .thread_id()
        .expect("a new thread")
        .to_owned();
    runtime.click("message");
    for letter in "Half".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.update(|app, _| app.main_mut().expect("the main screen").open_thread("t2"));
    settle(&mut runtime);
    assert!(main_of(&runtime).draft.text.is_empty());
    // The key brings the same one back.
    let mut new = KeyEvent::from(Key::Text("n".into()));
    new.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    runtime.update(|app, _| app.main_mut().expect("the main screen").open_thread(&id));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(id.as_str()));
    assert_eq!(&*main_of(&runtime).draft.text, "Half");
    // "New thread" takes only an empty one (`useHandleNewThread`); the written one is listed.
    runtime.key(new);
    crate::take_the_current(&mut runtime);
    assert_ne!(main_of(&runtime).thread_id(), Some(id.as_str()));
    assert!(main_of(&runtime).draft.text.is_empty());
    let listed = main_of(&runtime).listed_drafts();
    let listed: Vec<(&str, &str)> = { listed.iter() }
        .map(|draft| (draft.id.as_str(), draft.preview.as_str()))
        .collect();
    assert_eq!(listed, [(id.as_str(), "Half")]);
}

#[test]
fn a_new_worktree_starts_from_the_default_branch() {
    let mut runtime = scene("new-thread");
    runtime.click("message");
    enter(&mut runtime, "Go");
    settle(&mut runtime);
    // The project's own worktree commands are read first; it has none.
    let (number, _) = asked(&runtime, "workspace.layoutCommands").expect("the read");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            let answer = Ok(json!({"commands": []}));
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(&mut runtime);
    let (_, launch) = asked(&runtime, "orchestration.launchThread").expect("a launch");
    assert_eq!(
        launch.payload["workspaceStrategy"],
        json!({"type": "worktree", "baseRef": "main", "startFromOrigin": true})
    );
}

/// The app, signed in to a real server that has the home's project.
pub(crate) fn on_a_real_server(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
) -> (Runtime<App>, Server, Session) {
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(home, 0).await;
        let session = server.pair().await;
        server.create_project(home, &session).await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the project", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.view.shell.projects.is_empty())
    });
    (runtime, server, session)
}

#[test]
fn a_thread_is_started_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server, _) = on_a_real_server(&tokio, &home);

    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    until(&mut runtime, "what to run it with", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.selection().is_some_and(|one| !one.model.is_empty()))
    });
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer in the new thread", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.notice, None);
        main.thread().is_some_and(|thread| {
            thread.items.iter().any(|item| {
                matches!(&item.kind, Kind::Assistant { text, .. } if text == "You said: Is the lamp on?")
            })
        })
    });
    until(&mut runtime, "the thread in the list", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.new_draft().is_none() && main.thread_row().is_some_and(|row| !row.title.is_empty())
    });
    // The server hears that the answer was seen, so no "Done" stays.
    until(&mut runtime, "the visit", |runtime| {
        // By the server's own list: the one that is shown does not wait for it.
        let main = runtime.state.main();
        let row = main.and_then(|main| main.server_shell().thread(main.thread_id()?));
        row.is_some_and(|row| {
            let done = row.marks.completed.as_ref();
            done.is_some() && row.marks.visited.as_ref() >= done
        })
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

pub(crate) fn git(folder: &Path, args: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["-c", "user.name=t", "-c", "user.email=t@t.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status()
        .expect("git runs");
    assert!(done.success(), "git {args:?}");
}

/// A new thread in a new worktree of a project whose setup script is `command`, up to the sent
/// message.
fn in_a_new_worktree(
    tokio: &tokio::runtime::Runtime,
    home: &Home,
    command: &str,
) -> (Runtime<App>, Server) {
    let project = home.path().join("project");
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let (mut runtime, server, session) = on_a_real_server(tokio, home);
    let scripts = json!({
        "type": "project.update", "commandId": "command-scripts",
        "projectId": PROJECT,
        "scripts": [{
            "id": "setup", "name": "Install", "command": command, "icon": "configure",
            "runOnWorktreeCreate": true, "async": false,
        }],
    });
    tokio.block_on(talia_native_testing::call(
        &session,
        "projects.mutate",
        &scripts,
    ));
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    until(&mut runtime, "the branches", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let branches = main.new_draft().is_some_and(|draft| draft.base().is_some());
            branches && main.selection().is_some_and(|one| !one.model.is_empty())
        })
    });
    runtime.click("env-mode");
    settle(&mut runtime);
    runtime.click("mode:New worktree");
    settle(&mut runtime);
    enter(&mut runtime, "Is the lamp on?");
    (runtime, server)
}

/// What the lines of the setup card say.
fn card(runtime: &Runtime<App>) -> Vec<String> {
    let card = runtime.state.main().and_then(Main::setup_card);
    let lines = card.map(|(setup, watch)| setup.lines(watch.open.contains("summary")));
    lines.into_iter().flatten().map(|line| line.words).collect()
}

fn answered(runtime: &Runtime<App>) -> bool {
    let thread = runtime.state.main().and_then(Main::thread);
    thread.is_some_and(|thread| {
        thread.items.iter().any(|item| {
            matches!(&item.kind, Kind::Assistant { text, .. } if text == "You said: Is the lamp on?")
        })
    })
}

#[test]
fn a_thread_is_started_in_a_new_worktree_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // The script waits until the test has seen the card.
    let gate = home.path().join("gate");
    let made = Command::new("mkfifo").arg(&gate).status();
    assert!(made.expect("mkfifo runs").success());
    let command = format!("cat '{}'", gate.display());
    let (mut runtime, server) = in_a_new_worktree(&tokio, &home, &command);

    until(&mut runtime, "the running script", |runtime| {
        card(runtime).iter().any(|line| line == "Running Install")
    });
    settle(&mut runtime);
    assert!(runtime.find("setup").is_some(), "the card is drawn");
    assert!(runtime.find("setup-cancel").is_some());
    assert!(!answered(&runtime));
    std::fs::write(&gate, "lit\n").expect("the script reads");

    until(&mut runtime, "an answer in the worktree", answered);
    until(&mut runtime, "the card gone", |runtime| {
        card(runtime).is_empty()
    });
    let main = runtime.state.main().expect("the main screen");
    let row = main.thread_row().expect("the thread");
    assert!(row.worktree, "{}", row.cwd);
    assert_ne!(row.cwd, row.root);
    assert_eq!(main.notice, None);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_setup_is_cancelled_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Nobody writes into it: only the cancelling ends the script.
    let gate = home.path().join("gate");
    let made = Command::new("mkfifo").arg(&gate).status();
    assert!(made.expect("mkfifo runs").success());
    let command = format!("cat '{}'", gate.display());
    let (mut runtime, server) = in_a_new_worktree(&tokio, &home, &command);
    until(&mut runtime, "the running script", |runtime| {
        card(runtime).iter().any(|line| line == "Running Install")
    });
    settle(&mut runtime);
    runtime.click("setup-cancel");
    until(&mut runtime, "the stopped script", |runtime| {
        card(runtime)
            .iter()
            .any(|line| line == "Stopped running Install")
    });
    settle(&mut runtime);
    assert!(runtime.find("setup-cancel").is_none());
    assert!(!answered(&runtime));
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.notice, None);
    let said = format!("{:?}", runtime.elements());
    assert!(!said.contains("Unknown request tag"), "{said}");
    // The worktree goes with it: the project's own folder is the only one. The
    // server removes it after it has said that the script stopped.
    let project = home.path().join("project");
    until(&mut runtime, "the worktree gone", |_| {
        let listed = Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(&project)
            .output()
            .expect("git runs");
        String::from_utf8_lossy(&listed.stdout)
            .matches("worktree ")
            .count()
            == 1
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_setup_that_fails_is_said_with_its_reason_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server) =
        in_a_new_worktree(&tokio, &home, "echo the buoys are missing; exit 3");

    until(&mut runtime, "the failed script", |runtime| {
        card(runtime).iter().any(|line| line == "Failed Install")
    });
    settle(&mut runtime);
    let line = runtime.elements().iter().find_map(|element| {
        let path = &element.path;
        path.ends_with("setup:setup-script/work")
            .then(|| path.clone())
    });
    runtime.click(&line.expect("the script's line"));
    settle(&mut runtime);
    let (setup, _) = runtime
        .state
        .main()
        .and_then(Main::setup_card)
        .expect("the card");
    let lines = setup.lines(false);
    let body = lines.iter().find(|line| line.id == "setup-script");
    let body = body
        .and_then(|line| line.body.clone())
        .expect("what it said");
    assert!(body.contains("the buoys are missing"), "{body}");
    assert!(runtime.find("output").is_some(), "the output is shown");
    assert!(!answered(&runtime));
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The visits that were told, as (thread, opened).
fn visits(runtime: &Runtime<App>) -> Vec<(String, bool)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] == "thread.visit" => Some(&call.payload),
        _ => None,
    });
    calls
        .map(|payload| {
            let thread = payload["threadId"].as_str().unwrap_or_default();
            (thread.to_owned(), payload["opened"] == true)
        })
        .collect()
}

#[test]
fn the_server_hears_of_the_thread_that_is_looked_at() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in &mut shell.threads {
            Arc::make_mut(row).marks.updated = "2026-12-22T10:00:00.000Z".into();
        }
        main.view.shell = Arc::new(shell);
        // Not while the window is another's.
        main.set_viewing(false);
        main.visit(1_000);
        main.set_viewing(true);
        main.visit(2_000);
        main.visit(3_000);
        main.open_thread("t2");
        main.visit(4_000);
    });
    let told = visits(&runtime);
    assert_eq!(told, [("t1".to_owned(), true), ("t2".to_owned(), true)]);
}

#[test]
fn an_opened_thread_can_be_written_to_at_once() {
    let mut runtime = scene("tools");
    let card = runtime.elements().iter().find_map(|element| {
        let path = &element.path;
        path.ends_with("t3/card").then(|| path.clone())
    });
    runtime.click(&card.expect("another thread's card"));
    settle(&mut runtime);
    enter(&mut runtime, "And the buoys?");
    settle(&mut runtime);
    let sent = actions(&runtime).iter().find_map(|action| match action {
        Action::Send { thread, message } => Some((thread.as_str(), message.text.as_str())),
        _ => None,
    });
    assert_eq!(sent, Some(("t3", "And the buoys?")));
}

/// The row of a thread in the sidebar.
pub(crate) fn row_of(runtime: &Runtime<App>, thread: &str) -> [f32; 4] {
    let card = format!("{thread}/card");
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(&card));
    found.expect("the thread's row").rect
}

pub(crate) fn right_click(runtime: &mut Runtime<App>, thread: &str) {
    let [x, y, w, h] = row_of(runtime, thread);
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
}

/// Presses the entry of the open menu that says `words`.
fn entries(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    let entries = elements.filter(|one| one.role == "menuitem");
    entries
        .filter_map(|one| Some(one.accessible_name?.to_string()))
        .collect()
}

pub(crate) fn choose(runtime: &mut Runtime<App>, words: &str) {
    let found = runtime.elements().iter().find_map(|one| {
        let entry = one.role == "menuitem" && one.accessible_name.as_deref() == Some(words);
        entry.then(|| one.path.clone())
    });
    runtime.click(&found.unwrap_or_else(|| panic!("no entry {words} in {:?}", entries(runtime))));
    settle(runtime);
}

/// The commands that were sent, without their ids.
fn commands(runtime: &Runtime<App>) -> Vec<Value> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] != "thread.visit" => {
            let mut payload = call.payload.clone();
            payload.as_object_mut()?.remove("commandId");
            payload["type"].is_string().then_some(payload)
        }
        _ => None,
    });
    calls.collect()
}

#[test]
fn the_menu_of_a_row_settles_and_renames_it() {
    let mut runtime = scene("tools");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Settle");
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.settle", "threadId": "t3"})]
    );
    let refusal = Refusal {
        tag: String::new(),
        text: "It is busy.".into(),
    };
    answer(&mut runtime, "orchestration.dispatchCommand", Err(refusal));
    assert_eq!(
        toasted(&runtime),
        toast("Failed to settle thread", "It is busy.")
    );

    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Rename…");
    // The old title is selected, so typing replaces it.
    enter(&mut runtime, "Winter lamps");
    settle(&mut runtime);
    assert_eq!(
        commands(&runtime).last(),
        Some(&json!({"type": "thread.metadata.update", "threadId": "t3", "title": "Winter lamps"}))
    );
    assert!(runtime.find("rename").is_none());

    // Escape keeps the old title.
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Rename…");
    runtime.key(KeyEvent::from(Key::Text("x".into())));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("rename").is_none());
    assert_eq!(commands(&runtime).len(), 2);

    // Leaving the field keeps what was written.
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Rename…");
    runtime.key(KeyEvent::from(Key::Text("Oil".into())));
    runtime.key(KeyEvent::from(Key::Tab));
    settle(&mut runtime);
    assert_eq!(
        commands(&runtime).last(),
        Some(&json!({"type": "thread.metadata.update", "threadId": "t3", "title": "Oil"}))
    );
    assert!(runtime.find("rename").is_none());
}

/// The row of the open thread.
fn row(runtime: &Runtime<App>) -> Option<&ThreadRow> {
    runtime.state.main().and_then(Main::thread_row)
}

/// Changes `t3`'s row as the list of the server would.
fn t3_is(runtime: &mut Runtime<App>, change: impl Fn(ThreadRow) -> ThreadRow + 'static) {
    row_is(runtime, "t3", change);
}

/// Changes a row as the list of the server would.
fn row_is(
    runtime: &mut Runtime<App>,
    thread: &'static str,
    change: impl Fn(ThreadRow) -> ThreadRow + 'static,
) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in shell.threads.iter_mut().filter(|row| row.id == thread) {
            *row = Arc::new(change((**row).clone()));
        }
        main.view.shell = Arc::new(shell);
    });
    runtime.frame(FRAME);
    settle(runtime);
}

#[test]
fn a_thread_is_snoozed_from_its_menu_and_woken_from_its_shelf() {
    let mut runtime = scene("tools");
    let chosen = main_of(&runtime).thread_id().map(str::to_owned);
    assert_eq!(chosen.as_deref(), Some("t1"));
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Snooze");
    choose(&mut runtime, "In 1 hour");
    let sent = commands(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], "thread.snooze");
    assert_eq!(sent[0]["threadId"], "t1");
    let until = sent[0]["snoozedUntil"].as_str().expect("a time");
    assert_eq!(millis(until), Some(scenes::NOW + 3_600_000));
    // Its row is told of before the answer: no shelf lists it while it leaves.
    row_is(&mut runtime, "t1", |row| {
        row.snoozed(scenes::NOW + 3 * 3_600_000)
    });
    assert!(runtime.find("t1/card").is_none(), "listed while it leaves");
    let refusal = Refusal {
        tag: String::new(),
        text: "It is busy.".into(),
    };
    answer(&mut runtime, "orchestration.dispatchCommand", Err(refusal));
    settle(&mut runtime);
    assert!(runtime.find("t1/card").is_some(), "it stays after all");
    assert_eq!(
        toasted(&runtime),
        toast("Failed to snooze thread", "It is busy.")
    );

    // On its shelf, which shows the row of the thread on the screen, it says how long it sleeps.
    row_is(&mut runtime, "t1", |row| {
        row.snoozed(scenes::NOW + 3 * 3_600_000)
    });
    assert!(runtime.find("Snoozed").is_some(), "the shelf's heading");
    assert!(said(&runtime, "3h"));
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Wake");
    assert_eq!(
        commands(&runtime).last(),
        Some(&json!({"type": "thread.unsnooze", "threadId": "t1", "reason": "user"}))
    );

    // Its time comes, of which the server says nothing.
    let mut runtime = scene("tools");
    row_is(&mut runtime, "t1", |mut row| {
        row.state = ThreadState::Idle;
        // Later than the snooze's end: what is told as seen.
        row.marks.updated = "2099-01-01T00:00:00.000Z".into();
        row.snoozed(scenes::NOW)
    });
    assert!(runtime.find("Snoozed").is_none());
    assert_eq!(row(&runtime).map(|row| row.state), Some(ThreadState::Woke));
    assert!(said(&runtime, "Woke"));

    // The clock of its row says so too, and puts the word away.
    press_on_row(&mut runtime, "t1", "Woke from snooze");
    choose(&mut runtime, "Dismiss Woke notification");
    let visit = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.payload["type"] == "thread.visit" => {
                Some(call.payload.clone())
            }
            _ => None,
        });
    let visit = visit.expect("the thread is told as seen");
    assert_eq!(visit["threadId"], "t1");
    assert_eq!(visit["visitedAt"], "2099-01-01T00:00:00.000Z");
}

/// Presses the button of `thread`'s row that is called `words`.
fn press_on_row(runtime: &mut Runtime<App>, thread: &str, words: &str) {
    let card = format!("{thread}/card");
    let found = runtime.elements().iter().find_map(|one| {
        let named = one.accessible_name.as_deref() == Some(words);
        (named && one.path.contains(&card)).then(|| one.path.clone())
    });
    runtime.click(&found.unwrap_or_else(|| panic!("no {words} on {thread}")));
    settle(runtime);
}

/// The server refuses the newest command: the row is where it was.
fn refuse(runtime: &mut Runtime<App>) {
    let refusal = Refusal {
        tag: String::new(),
        text: "It is busy.".into(),
    };
    answer(runtime, "orchestration.dispatchCommand", Err(refusal));
}

#[test]
fn the_buttons_of_a_row_do_what_its_menu_does() {
    let mut runtime = scene("tools");
    // No command here is answered, so a shut shelf would not list the row that is on its way.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        (main.snoozed_open, main.settled_open) = (Some(true), Some(true));
    });
    press_on_row(&mut runtime, "t1", "Settle thread");
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.settle", "threadId": "t1"})]
    );
    // What is refused leaves the row with the buttons it had.
    refuse(&mut runtime);
    press_on_row(&mut runtime, "t1", "Snooze thread");
    choose(&mut runtime, "In 1 hour");
    let sent = commands(&runtime);
    assert_eq!(sent.last().expect("a command")["type"], "thread.snooze");
    refuse(&mut runtime);

    row_is(&mut runtime, "t1", ThreadRow::settled);
    press_on_row(&mut runtime, "t1", "Un-settle thread");
    assert_eq!(
        commands(&runtime).last(),
        Some(&json!({"type": "thread.unsettle", "threadId": "t1", "reason": "user"}))
    );
    row_is(&mut runtime, "t1", |row| {
        row.snoozed(scenes::NOW + 3_600_000)
    });
    press_on_row(&mut runtime, "t1", "Wake thread now");
    assert_eq!(
        commands(&runtime).last(),
        Some(&json!({"type": "thread.unsnooze", "threadId": "t1", "reason": "user"}))
    );
}

#[test]
fn the_menu_key_opens_the_menu_of_the_row_that_has_the_keyboard() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| app.main_mut().expect("the main screen").snoozed_open = Some(true));
    row_is(&mut runtime, "t1", |row| {
        row.snoozed(scenes::NOW + 3_600_000)
    });
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with("t1/card"));
    let card = found.expect("the row").path.clone();
    runtime.update(move |_, tx| tx.focus(card.clone(), true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::ContextMenu));
    settle(&mut runtime);
    choose(&mut runtime, "Rename…");
    assert!(runtime.find("rename").is_some());
}

#[test]
fn what_of_a_thread_is_copied_is_chosen_from_its_menu() {
    let mut runtime = scene("tools");
    let copy = |runtime: &mut Runtime<App>, words: &str| {
        right_click(runtime, "t3");
        if words != "Copy link" {
            choose(runtime, "Copy other");
        }
        choose(runtime, words);
        runtime.take_copy_request().map(|write| write.to_string())
    };
    assert_eq!(copy(&mut runtime, "Thread ID").as_deref(), Some("t3"));
    assert_eq!(
        copy(&mut runtime, "Branch").as_deref(),
        Some("feat/fog-signal")
    );
    t3_is(&mut runtime, |mut row| {
        row.cwd = "/work/lamp".into();
        row
    });
    assert_eq!(copy(&mut runtime, "Path").as_deref(), Some("/work/lamp"));
    // No server, no address to make a link of.
    right_click(&mut runtime, "t3");
    assert!(!said(&runtime, "Copy link"));
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.origin = "http://127.0.0.1:3773".into();
        main.quotes.environment = "env-1".into();
    });
    settle(&mut runtime);
    assert_eq!(
        copy(&mut runtime, "Copy link").as_deref(),
        Some("http://127.0.0.1:3773/threads/env-1/t3")
    );
}

#[test]
fn a_time_of_ones_own_is_typed_in_the_dialog() {
    let mut runtime = scene("tools");
    let open = |runtime: &mut Runtime<App>| {
        right_click(runtime, "t1");
        choose(runtime, "Snooze");
        choose(runtime, "Custom…");
    };
    open(&mut runtime);
    assert!(said(
        &runtime,
        "Choose when snoozed threads return to your inbox."
    ));
    assert!(said(&runtime, "Returns "), "when two hours are over");
    // The keyboard is on the first question, whose arrows only go.
    let at = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.find(|one| one.focused).and_then(|one| one.key)
    };
    assert_eq!(at(&runtime).as_deref(), Some("snooze-by-length"));
    runtime.key(KeyEvent::from(Key::Right));
    settle(&mut runtime);
    assert_eq!(at(&runtime).as_deref(), Some("snooze-by-date"));
    assert!(runtime.find("snooze-length").is_some());
    runtime.click("snooze-by-date");
    settle(&mut runtime);
    assert!(runtime.find("snooze-moment").is_some());
    runtime.click("snooze-by-length");
    settle(&mut runtime);
    runtime.click("snooze-confirm");
    settle(&mut runtime);
    let sent = commands(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], "thread.snooze");
    let until = sent[0]["snoozedUntil"].as_str().expect("a time");
    assert_eq!(millis(until), Some(scenes::NOW + 2 * 3_600_000));
    assert!(runtime.find("snooze-dialog").is_none());

    refuse(&mut runtime);
    open(&mut runtime);
    runtime.click("snooze-hours");
    runtime.key(KeyEvent::from(Key::End));
    runtime.key(KeyEvent::from(Key::Backspace));
    settle(&mut runtime);
    assert!(said(&runtime, "Set a duration longer than zero."));
    runtime.click("snooze-confirm");
    settle(&mut runtime);
    assert!(said(&runtime, "Enter a positive duration."));
    assert_eq!(commands(&runtime).len(), 1);
    runtime.click("snooze-cancel");
    settle(&mut runtime);
    assert!(runtime.find("snooze-dialog").is_none());
    assert_eq!(commands(&runtime).len(), 1);
}

#[test]
fn the_dialog_of_a_time_keeps_what_was_entered_and_its_cross_gives_the_message_field_the_keyboard()
{
    let mut runtime = scene("tools");
    let open = |runtime: &mut Runtime<App>| {
        right_click(runtime, "t1");
        choose(runtime, "Snooze");
        choose(runtime, "Custom…");
        assert!(runtime.find("snooze-dialog").is_some());
    };
    let writes = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.focused && one.path.split('/').any(|part| part == "message"))
    };
    // A press beside it closes it while it says what it said when it opened.
    open(&mut runtime);
    press_beside(&mut runtime);
    assert!(runtime.find("snooze-dialog").is_none());
    open(&mut runtime);
    runtime.click("snooze-days-more");
    settle(&mut runtime);
    press_beside(&mut runtime);
    assert!(runtime.find("snooze-dialog").is_some(), "what was entered");
    runtime.click("snooze-days-less");
    settle(&mut runtime);
    press_beside(&mut runtime);
    assert!(runtime.find("snooze-dialog").is_none(), "it is as before");

    for leaves in ["snooze-close", "snooze-cancel"] {
        // Something else had the keyboard.
        runtime.click("message");
        runtime.key(KeyEvent::from(Key::Tab));
        settle(&mut runtime);
        assert!(!writes(&runtime));
        open(&mut runtime);
        runtime.click(leaves);
        settle(&mut runtime);
        assert!(runtime.find("snooze-dialog").is_none());
        assert!(writes(&runtime), "after {leaves}");
    }
    assert!(commands(&runtime).is_empty());
}

#[test]
fn the_dialog_of_a_time_steps_a_length_picks_a_day_and_closes_by_its_cross() {
    let mut runtime = scene("tools");
    let open = |runtime: &mut Runtime<App>| {
        right_click(runtime, "t1");
        choose(runtime, "Snooze");
        choose(runtime, "Custom…");
    };
    let until = |runtime: &Runtime<App>, at: usize| {
        let sent = commands(runtime);
        assert_eq!(sent.len(), at + 1);
        millis(sent[at]["snoozedUntil"].as_str().expect("a time"))
    };
    let hour = 3_600_000;

    // Two hours when it opens; a button each way, and Up and Down in a field.
    open(&mut runtime);
    // A step that cannot be made is off.
    let off = |runtime: &Runtime<App>, step: &str| {
        let key = format!("snooze-{step}");
        let step = { runtime.elements().into_iter() }.find(|one| one.key == Some(key.clone()));
        step.expect("a step's button").disabled
    };
    assert!(off(&runtime, "days-less") && off(&runtime, "minutes-less"));
    assert!(!off(&runtime, "hours-less") && !off(&runtime, "minutes-more"));
    for step in ["days-more", "hours-less"] {
        runtime.click(&format!("snooze-{step}"));
        settle(&mut runtime);
    }
    // One that goes off under a press leaves the keyboard in its field.
    runtime.click("snooze-minutes");
    runtime.key(KeyEvent::from(Key::Up));
    settle(&mut runtime);
    runtime.click("snooze-minutes-less");
    settle(&mut runtime);
    assert!(off(&runtime, "minutes-less"));
    for key in [Key::Up, Key::Up, Key::Down] {
        runtime.key(KeyEvent::from(key));
        settle(&mut runtime);
    }
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let length = 25 * hour + 60_000;
    assert_eq!(until(&runtime, 0), Some(scenes::NOW + length));

    // The cross closes it and sends nothing.
    refuse(&mut runtime);
    open(&mut runtime);
    runtime.click("snooze-close");
    settle(&mut runtime);
    assert!(runtime.find("snooze-dialog").is_none());
    assert_eq!(commands(&runtime).len(), 1);

    // The day is picked in a calendar; the time is an hour from now.
    open(&mut runtime);
    let by_date = runtime.elements().iter().find_map(|one| {
        let entry = one.accessible_name.as_deref() == Some("Date and time");
        entry.then(|| one.path.clone())
    });
    let by_date = by_date.expect("the other way");
    runtime.click(&by_date);
    settle(&mut runtime);
    let (year, month, day) = snooze::today(scenes::NOW).expect("a day");
    assert!(said(&runtime, &snooze::day_words((year, month, day))));
    runtime.click("snooze-date");
    settle(&mut runtime);
    let later = (year, month, day + 2);
    runtime.click(&format!(
        "snooze-calendar-day-{year:04}-{month:02}-{:02}",
        later.2
    ));
    settle(&mut runtime);
    assert!(runtime.find("snooze-calendar-grid").is_none());
    assert!(said(&runtime, &snooze::day_words(later)));
    runtime.click("snooze-confirm");
    settle(&mut runtime);
    assert_eq!(until(&runtime, 1), Some(scenes::NOW + 49 * hour));
    assert!(runtime.find("snooze-dialog").is_none());

    // Enter in the time field sends too, with a digit that was just typed.
    refuse(&mut runtime);
    open(&mut runtime);
    runtime.click(&by_date);
    settle(&mut runtime);
    runtime.click("snooze-time-minute");
    for key in [Key::Text("3".into()), Key::Enter] {
        runtime.key(KeyEvent::from(key));
        settle(&mut runtime);
    }
    assert_eq!(until(&runtime, 2).map(|at| at % hour), Some(3 * 60_000));
    assert!(runtime.find("snooze-dialog").is_none());
}

#[test]
fn the_menu_of_a_row_works_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server, _) = on_a_real_server(&tokio, &home);
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    until(&mut runtime, "what to run it with", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.selection().is_some_and(|one| !one.model.is_empty()))
    });
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "a finished turn that was seen", |runtime| {
        row(runtime).is_some_and(|row| {
            row.can_mark_unread && row.marks.visited.as_ref() >= row.marks.completed.as_ref()
        })
    });
    let id = row(&runtime).expect("the thread").id.clone();

    right_click(&mut runtime, &id);
    choose(&mut runtime, "Mark unread");
    until(&mut runtime, "Done again", |runtime| {
        row(runtime).is_some_and(|row| row.state == ThreadState::Completed)
    });

    right_click(&mut runtime, &id);
    choose(&mut runtime, "Pin");
    // After its first turn the server writes a title by itself, which can take longer than the turn.
    until(&mut runtime, "a pinned row with its title", |runtime| {
        row(runtime).is_some_and(|row| row.pinned && !row.retitling)
    });

    // The window knows the server's address, and the server says that it writes titles.
    right_click(&mut runtime, &id);
    let entries: Vec<_> = { runtime.elements().into_iter() }
        .filter(|one| one.role == "menuitem")
        .filter_map(|one| one.accessible_name)
        .collect();
    assert!(
        said(&runtime, "Regenerate title"),
        "{entries:?} {:?}",
        row(&runtime)
    );
    choose(&mut runtime, "Copy link");
    let link = runtime.take_copy_request().map(|write| write.to_string());
    let link = link.expect("a link");
    assert!(link.starts_with("http://127.0.0.1:"), "{link}");
    assert!(link.contains("/threads/"), "{link}");

    right_click(&mut runtime, &id);
    choose(&mut runtime, "Rename…");
    enter(&mut runtime, "Winter lamps");
    until(&mut runtime, "the new title", |runtime| {
        row(runtime).is_some_and(|row| row.title == "Winter lamps")
    });

    // Snoozing the open thread leaves it; its shelf is shut then.
    right_click(&mut runtime, &id);
    choose(&mut runtime, "Snooze");
    choose(&mut runtime, "In 1 hour");
    until(&mut runtime, "a new thread instead", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.new_draft().is_some()) && runtime.find("Snoozed").is_some()
    });
    runtime.click("Snoozed");
    settle(&mut runtime);
    right_click(&mut runtime, &id);
    choose(&mut runtime, "Wake");
    until(&mut runtime, "the thread back", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let row = main.view.shell.thread(&id);
            row.is_some_and(|row| row.section == Section::Active)
        })
    });

    right_click(&mut runtime, &id);
    choose(&mut runtime, "Archive");
    until(&mut runtime, "the thread gone", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.view.shell.threads.iter().any(|row| row.id == id))
    });
    assert_eq!(main_of(&runtime).notice, None);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Where in the window's tree the element of that name is.
fn place_of(runtime: &Runtime<App>, name: &str) -> String {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| {
        one.path.rsplit('/').next() == Some(name) || one.accessible_name.as_deref() == Some(name)
    });
    found
        .unwrap_or_else(|| panic!("no {name}"))
        .path
        .to_string()
}

/// The server's news: the thread's turn begins or ends, and what stands beside it comes or goes.
fn news(runtime: &mut Runtime<App>, section: Section) {
    t3_is(runtime, move |mut row| {
        row.section = section;
        // Has an entry of its own in the menu.
        row.can_mark_unread = !row.can_mark_unread;
        row
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.hide_details(!main.details_hidden());
    });
    settle(runtime);
}

#[test]
fn an_open_menu_and_its_question_stay_while_the_row_moves() {
    let mut runtime = scene("tools");
    right_click(&mut runtime, "t3");
    let menu = place_of(&runtime, "Delete…");
    news(&mut runtime, Section::Working);
    assert_eq!(place_of(&runtime, "Delete…"), menu);
    choose(&mut runtime, "Delete…");
    wait_out_a_double_click(&mut runtime);
    // Drawn anew, the question would not take an answer for half a second.
    let question = place_of(&runtime, "delete-confirm");
    news(&mut runtime, Section::Active);
    assert_eq!(place_of(&runtime, "delete-confirm"), question);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert_eq!(commands(&runtime).len(), 1);
}

/// Presses at a point of the window.
fn press_at(runtime: &mut Runtime<App>, x: f32, y: f32) {
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

/// Lets the time of a double click pass, after which a question takes an answer.
pub(crate) fn wait_out_a_double_click(runtime: &mut Runtime<App>) {
    for _ in 0..8 {
        runtime.frame(0.1);
    }
    settle(runtime);
}

/// Presses a button of the question, once it takes a press.
pub(crate) fn say_to(runtime: &mut Runtime<App>, button: &str) {
    wait_out_a_double_click(runtime);
    runtime.click(button);
    settle(runtime);
}

pub(crate) fn ask_delete(runtime: &mut Runtime<App>, thread: &str) {
    right_click(runtime, thread);
    choose(runtime, "Delete…");
    wait_out_a_double_click(runtime);
}

/// The first press comes before the question takes an answer, the second right after: by then the
/// question would take it, but it is the same place and the same hand.
#[test]
fn a_quick_second_press_deletes_no_thread() {
    let mut runtime = scene("tools");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete…");
    for _ in 0..2 {
        crate::double_press::wait(&mut runtime, 0.35);
        runtime.click("delete-confirm");
        settle(&mut runtime);
    }
    assert!(commands(&runtime).is_empty());
    say_to(&mut runtime, "delete-confirm");
    assert_eq!(commands(&runtime).len(), 1);
}

#[test]
fn a_thread_goes_at_once_when_no_question_is_wanted() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.keep_preference("confirmThreadDelete", false.into());
    });
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete…");
    assert!(runtime.find("delete-thread").is_none());
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.delete", "threadId": "t3"})]
    );
}

#[test]
fn nothing_is_deleted_before_the_button_that_says_so() {
    let mut runtime = scene("tools");
    // The second press of a double click does not answer the question it opened.
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete…");
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert!(runtime.find("delete-thread").is_some());
    assert!(commands(&runtime).is_empty());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);

    ask_delete(&mut runtime, "t3");
    assert!(runtime.find("delete-thread").is_some());
    // Return presses what has the keyboard, which is Cancel.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("delete-thread").is_none());
    assert!(commands(&runtime).is_empty());

    ask_delete(&mut runtime, "t3");
    press_at(&mut runtime, 5.0, 5.0);
    assert!(runtime.find("delete-thread").is_some(), "a press beside it");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("delete-thread").is_none());
    assert!(commands(&runtime).is_empty());

    ask_delete(&mut runtime, "t3");
    say_to(&mut runtime, "delete-confirm");
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.delete", "threadId": "t3"})]
    );
    let refusal = Refusal {
        tag: String::new(),
        text: "It is busy.".into(),
    };
    answer(&mut runtime, "orchestration.dispatchCommand", Err(refusal));
    assert_eq!(
        toasted(&runtime),
        toast("Failed to delete thread", "It is busy.")
    );
}

/// `t3` works in a worktree of its own, of a project in `root`.
fn in_a_worktree(runtime: &mut Runtime<App>, root: &str) {
    let root = root.to_owned();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        for row in shell.threads.iter_mut().filter(|row| row.id == "t3") {
            let row = Arc::make_mut(row);
            row.worktree = true;
            row.cwd = "/trees/lamp".into();
            row.root = root.clone();
        }
        main.view.shell = Arc::new(shell);
    });
    settle(runtime);
}

/// The middle of a button of the question.
fn middle(runtime: &Runtime<App>, button: &str) -> (f32, f32) {
    let found = runtime.elements().iter().find_map(|one| {
        let it = one.key.as_deref() == Some(button);
        it.then_some(one.rect)
    });
    let [x, y, w, h] = found.expect(button);
    (x + w / 2.0, y + h / 2.0)
}

fn said(runtime: &Runtime<App>, words: &str) -> bool {
    let said = |one: &ElementInfo| one.text.as_deref().is_some_and(|text| text.contains(words));
    runtime.elements().iter().any(said)
}

fn family_answer(runtime: &mut Runtime<App>, along: &[&str]) {
    let members = along
        .iter()
        .map(|id| json!({"id": id, "lineage": {"parentThreadId": "t3", "sideChat": true}}));
    let members: Vec<Value> = members.collect();
    let family = json!({"threads": members});
    answer(runtime, "orchestration.getThreadFamily", Ok(family));
}

/// A scene in which `t3` works in a worktree of its own, and its deletion is confirmed; the
/// server answers that `users` use the folder.
fn deleting_in_a_worktree(users: &[&str]) -> Runtime<App> {
    let mut runtime = scene("tools");
    in_a_worktree(&mut runtime, "/code/lighthouse");
    ask_delete(&mut runtime, "t3");
    say_to(&mut runtime, "delete-confirm");
    family_answer(&mut runtime, &["aside"]);
    // Who uses the folder is asked before anything is removed.
    assert!(commands(&runtime).is_empty());
    let users = json!({"threadIds": users});
    answer(
        &mut runtime,
        "orchestration.getWorktreeThreadIds",
        Ok(users),
    );
    runtime
}

#[test]
fn a_worktree_is_removed_only_if_asked_and_still_nobody_elses() {
    // Another thread uses it: nothing is asked about it.
    let runtime = deleting_in_a_worktree(&["t3", "t9"]);
    assert!(runtime.find("delete-worktree").is_none());
    assert_eq!(commands(&runtime).len(), 1);
    assert!(asked(&runtime, "vcs.removeWorktree").is_none());

    // Escape keeps the folder; the thread goes, as was said.
    let mut runtime = deleting_in_a_worktree(&["t3"]);
    assert!(runtime.find("delete-worktree").is_some());
    assert!(commands(&runtime).is_empty());
    press_at(&mut runtime, 5.0, 5.0);
    assert!(
        runtime.find("delete-worktree").is_some(),
        "a press beside it"
    );
    wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(commands(&runtime).len(), 1);
    answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
    assert!(asked(&runtime, "vcs.removeWorktree").is_none());

    // Nor does the second press of a double click on "Delete thread" answer this one.
    let mut runtime = deleting_in_a_worktree(&["t3"]);
    runtime.click("delete-confirm");
    settle(&mut runtime);
    assert!(runtime.find("delete-worktree").is_some());
    assert!(commands(&runtime).is_empty());

    // Return, too: "Keep worktree" has the keyboard.
    wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
    assert!(asked(&runtime, "vcs.removeWorktree").is_none());

    // Somebody joined it while the question was open.
    let mut runtime = deleting_in_a_worktree(&["t3"]);
    say_to(&mut runtime, "delete-confirm");
    answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
    let users = json!({"threadIds": ["t9"]});
    answer(
        &mut runtime,
        "orchestration.getWorktreeThreadIds",
        Ok(users),
    );
    assert!(asked(&runtime, "vcs.removeWorktree").is_none());

    let mut runtime = deleting_in_a_worktree(&["t3"]);
    say_to(&mut runtime, "delete-confirm");
    answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
    let users = json!({"threadIds": []});
    answer(
        &mut runtime,
        "orchestration.getWorktreeThreadIds",
        Ok(users),
    );
    let (_, removal) = asked(&runtime, "vcs.removeWorktree").expect("a removal");
    assert_eq!(
        removal.payload,
        json!({"cwd": "/code/lighthouse", "path": "/trees/lamp", "force": false})
    );
    let refusal = Refusal {
        tag: String::new(),
        text: "It is locked.".into(),
    };
    answer(&mut runtime, "vcs.removeWorktree", Err(refusal));
    let why = "Could not remove lamp. It is locked.";
    assert_eq!(toasted(&runtime), toast("Failed to delete worktree", why));
}

/// Deletes a thread of the real server that works in a new worktree, and says whether the folder
/// is to go with it.
fn delete_with_its_worktree(remove: bool) {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server) = in_a_new_worktree(&tokio, &home, "true");
    until(&mut runtime, "an answer in the worktree", answered);
    until(&mut runtime, "the thread in the list", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        // The list hears later than the thread that the turn is over, and then the row moves.
        let rests = |row: &ThreadRow| row.worktree && row.section == Section::Active;
        main.new_draft().is_none() && row(runtime).is_some_and(rests)
    });
    settle(&mut runtime);
    let thread = row(&runtime).expect("the thread").clone();
    let folder = Path::new(&thread.cwd);
    assert!(folder.is_dir());

    ask_delete(&mut runtime, &thread.id);
    say_to(&mut runtime, "delete-confirm");
    until(&mut runtime, "the question about the worktree", |runtime| {
        runtime.find("delete-worktree").is_some()
    });
    say_to(
        &mut runtime,
        if remove {
            "delete-confirm"
        } else {
            "delete-cancel"
        },
    );
    until(&mut runtime, "the thread gone", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let listed = main.view.shell.threads.iter();
            listed.clone().all(|row| row.id != thread.id) && main.new_draft().is_some()
        })
    });
    if remove {
        until(&mut runtime, "the folder gone", |_| !folder.exists());
    }
    assert_eq!(folder.is_dir(), !remove);
    assert_eq!(main_of(&runtime).notice, None);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_deleted_thread_takes_its_worktree_along_on_the_real_server() {
    delete_with_its_worktree(true);
}

#[test]
fn a_deleted_threads_worktree_stays_when_said_on_the_real_server() {
    delete_with_its_worktree(false);
}

#[test]
fn two_clicks_at_one_point_delete_no_worktree() {
    let mut runtime = scene("tools");
    in_a_worktree(&mut runtime, "/code/lighthouse");
    ask_delete(&mut runtime, "t3");
    let first = middle(&runtime, "delete-confirm");
    press_at(&mut runtime, first.0, first.1);
    family_answer(&mut runtime, &[]);
    let users = json!({"threadIds": ["t3"]});
    answer(
        &mut runtime,
        "orchestration.getWorktreeThreadIds",
        Ok(users),
    );
    // The second click, where the first was and where the new button is.
    press_at(&mut runtime, first.0, first.1);
    let second = middle(&runtime, "delete-confirm");
    press_at(&mut runtime, second.0, second.1);
    assert!(runtime.find("delete-worktree").is_some());
    assert!(commands(&runtime).is_empty());
}

/// It comes when the server has answered twice, and by then the hand and the keyboard are busy with
/// something else.
#[test]
fn what_goes_on_when_the_worktree_question_comes_does_not_answer_it() {
    for button in ["delete-confirm", "delete-cancel"] {
        let mut runtime = deleting_in_a_worktree(&["t3"]);
        let (x, y) = middle(&runtime, button);
        for aside in [12.0, 8.0, 4.0, 0.0] {
            runtime.pointer_move(x - aside, y);
            runtime.frame(crate::FRAME);
        }
        crate::double_press::wait(&mut runtime, 0.1);
        press_at(&mut runtime, x, y);
        assert!(runtime.find("delete-worktree").is_some(), "{button}");
        assert!(commands(&runtime).is_empty(), "{button}");
        wait_out_a_double_click(&mut runtime);
        press_at(&mut runtime, x, y);
        assert_eq!(commands(&runtime).len(), 1, "{button}");
    }
    // A press that is not heard leaves the keyboard at "Keep worktree": what is typed on later does
    // not press "Delete worktree".
    let mut runtime = deleting_in_a_worktree(&["t3"]);
    let (x, y) = middle(&runtime, "delete-confirm");
    crate::double_press::wait(&mut runtime, 0.3);
    press_at(&mut runtime, x, y);
    assert!(commands(&runtime).is_empty(), "it is early");
    wait_out_a_double_click(&mut runtime);
    for key in ["o", "k", " "] {
        runtime.key(KeyEvent::from(Key::Text(key.into())));
        settle(&mut runtime);
    }
    answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
    assert!(asked(&runtime, "vcs.removeWorktree").is_none());
    for key in [Key::Text(" ".into()), Key::Enter, Key::Escape] {
        let mut runtime = deleting_in_a_worktree(&["t3"]);
        runtime.key(KeyEvent::from(key.clone()));
        settle(&mut runtime);
        assert!(runtime.find("delete-worktree").is_some(), "{key:?}");
        assert!(commands(&runtime).is_empty(), "{key:?}");
    }
}

#[test]
fn the_question_says_what_else_is_deleted() {
    let mut runtime = scene("tools");
    let unknown = "any side chats and subagent threads it has, archived ones too";
    ask_delete(&mut runtime, "t3");
    assert!(said(&runtime, unknown), "before the server has said");
    family_answer(&mut runtime, &["aside", "agent"]);
    assert!(said(
        &runtime,
        "its 2 side chats and subagent threads, and any archived ones"
    ));

    for (family, words) in [
        (Err(lost()), unknown),
        (
            Ok(json!({"threads": []})),
            "and any archived side chats and subagent threads it has",
        ),
    ] {
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        ask_delete(&mut runtime, "t3");
        answer(&mut runtime, "orchestration.getThreadFamily", family);
        assert!(said(&runtime, words), "{words}");
    }
}

fn lost() -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".into(),
    }
}

/// What the client answers a call with while there is no connection.
fn offline() -> Refusal {
    Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "Not connected.".into(),
    }
}

#[test]
fn side_chats_in_the_folder_are_nobody_else() {
    let runtime = deleting_in_a_worktree(&["t3", "aside"]);
    assert!(runtime.find("delete-worktree").is_some());
    assert!(said(&runtime, "The thread is deleted either way."));
    assert!(said(&runtime, "Keep worktree"));
}

#[test]
fn a_thread_without_a_projects_folder_is_not_asked_about_its_worktree() {
    let mut runtime = scene("tools");
    in_a_worktree(&mut runtime, "");
    ask_delete(&mut runtime, "t3");
    say_to(&mut runtime, "delete-confirm");
    assert!(runtime.find("delete-worktree").is_none());
    assert!(asked(&runtime, "orchestration.getWorktreeThreadIds").is_none());
    assert_eq!(commands(&runtime).len(), 1);
}

#[test]
fn what_was_not_done_or_may_not_have_been_is_said() {
    // While it is under way, the row says so and it cannot be asked for again.
    let mut runtime = scene("tools");
    ask_delete(&mut runtime, "t3");
    say_to(&mut runtime, "delete-confirm");
    assert!(said(&runtime, "Deleting…"));
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Delete…");
    assert!(runtime.find("delete-thread").is_none());
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    answer(&mut runtime, "orchestration.dispatchCommand", Err(lost()));
    let unknown = "It is not known whether the thread was deleted";
    assert_eq!(toasted(&runtime), toast(unknown, "The connection broke."));
    assert!(!said(&runtime, "Deleting…"));
    // A new connection sends nothing: to delete it, it is asked for again from the start.
    connected(&mut runtime, None);
    assert_eq!(commands(&runtime).len(), 1);

    // Without a connection nothing is sent, and that is known.
    ask_delete(&mut runtime, "t3");
    say_to(&mut runtime, "delete-confirm");
    answer(
        &mut runtime,
        "orchestration.dispatchCommand",
        Err(offline()),
    );
    assert_eq!(
        toasted(&runtime),
        toast("Failed to delete thread", "Not connected.")
    );

    // The folder was to go after the thread.
    for (refusal, title, why) in [
        (
            lost(),
            unknown,
            "The connection broke. The worktree lamp was kept.",
        ),
        (
            offline(),
            "Failed to delete thread",
            "Not connected. The worktree lamp was kept.",
        ),
    ] {
        let mut runtime = deleting_in_a_worktree(&["t3"]);
        say_to(&mut runtime, "delete-confirm");
        answer(&mut runtime, "orchestration.dispatchCommand", Err(refusal));
        assert!(asked(&runtime, "vcs.removeWorktree").is_none());
        assert_eq!(toasted(&runtime), toast(title, why));
    }

    // The thread left the list while the question was open: the server is still asked.
    ask_delete(&mut runtime, "t3");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut shell = (*main.view.shell).clone();
        shell.threads.retain(|row| row.id != "t3");
        main.view.shell = Arc::new(shell);
    });
    let sent = commands(&runtime).len();
    say_to(&mut runtime, "delete-confirm");
    assert_eq!(commands(&runtime).len(), sent + 1);

    // The second check fails, or finds somebody: the folder stays, and that is said.
    for (second, why) in [
        (
            Err(lost()),
            "it is not known who else uses it. The connection broke.",
        ),
        (Ok(json!({"threadIds": ["t9"]})), "another thread uses it."),
    ] {
        let mut runtime = deleting_in_a_worktree(&["t3"]);
        say_to(&mut runtime, "delete-confirm");
        answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
        answer(&mut runtime, "orchestration.getWorktreeThreadIds", second);
        assert!(asked(&runtime, "vcs.removeWorktree").is_none());
        let notice = format!("The worktree lamp was kept: {why}");
        assert_eq!(toasted(&runtime), toast(&notice, ""));
    }

    for (refusal, title, why) in [
        (
            lost(),
            "It is not known whether the worktree lamp was removed",
            "The connection broke.",
        ),
        (
            offline(),
            "Failed to delete worktree",
            "Could not remove lamp. Not connected.",
        ),
    ] {
        let mut runtime = deleting_in_a_worktree(&["t3"]);
        say_to(&mut runtime, "delete-confirm");
        answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
        let users = json!({"threadIds": []});
        answer(
            &mut runtime,
            "orchestration.getWorktreeThreadIds",
            Ok(users),
        );
        answer(&mut runtime, "vcs.removeWorktree", Err(refusal));
        assert_eq!(toasted(&runtime), toast(title, why));
    }
}

#[test]
fn a_side_chat_has_no_row_and_the_thread_above_leads_to_its_question_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server, session) = on_a_real_server(&tokio, &home);
    // Its side chat inherits this access, and so asks before it runs a command.
    tokio.block_on(server.create_thread_in(&session, "one", "First thread", "approval-required"));
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer", answered);
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });
    let id = "one".to_owned();
    let fork = json!({
        "type": "thread.fork", "commandId": "command-aside",
        "createdBy": "user", "creationSource": "web",
        "sourceThreadId": id, "targetThreadId": "thread-aside",
        "sourcePoint": {"type": "latest_stable"}, "sideChat": true, "title": "An aside",
    });
    tokio.block_on(talia_native_testing::call(
        &session,
        "orchestration.dispatchCommand",
        &fork,
    ));
    let aside = |runtime: &Runtime<App>| {
        let main = runtime.state.main()?;
        let mut rows = main.view.shell.threads.iter();
        rows.find(|row| row.id == "thread-aside")
            .map(|row| row.section)
    };
    until(&mut runtime, "the side chat at the client", |runtime| {
        aside(runtime).is_some()
    });
    settle(&mut runtime);
    assert_eq!(aside(&runtime), Some(Section::Unlisted));
    assert!(
        runtime.find("thread-aside/card").is_none(),
        "it has no row of its own"
    );
    assert!(
        runtime.find("side-thread-aside").is_some(),
        "the card lists it"
    );

    // It waits for an approval: the thread it was made from says so and leads to it.
    let message = json!({
        "type": "message.dispatch", "commandId": "command-ask",
        "createdBy": "user", "creationSource": "web",
        "threadId": "thread-aside", "messageId": "command-ask",
        "text": "need a permission", "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    });
    tokio.block_on(talia_native_testing::call(
        &session,
        "orchestration.dispatchCommand",
        &message,
    ));
    let marked = |runtime: &Runtime<App>| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.label.as_deref() == Some("First thread, pending approval"))
    };
    until(&mut runtime, "the thread above marked", |runtime| {
        marked(runtime)
    });
    settle(&mut runtime);
    assert_eq!(aside(&runtime), Some(Section::Unlisted));
    // The approval is a card of the thread above, which leads to the side chat it is from.
    until(&mut runtime, "the card", |runtime| {
        let mut elements = runtime.elements().into_iter();
        let card = elements.any(|one| one.label.as_deref() == Some("Approval from An aside"));
        card && runtime.find("open-child").is_some()
    });
    settle(&mut runtime);
    runtime.click("open-child");
    until(&mut runtime, "the side chat beside", |runtime| {
        runtime.find("side-field-thread-aside").is_some() && runtime.find("approve").is_some()
    });
    // It is asked there now, and not in the pill.
    settle(&mut runtime);
    runtime.click("approve");
    until(&mut runtime, "the answer to be heard", |runtime| {
        !marked(runtime)
    });
    settle(&mut runtime);
    // It opened beside its thread, as in the web app.
    assert_eq!(main_of(&runtime).thread_id(), Some(id.as_str()));
    assert!(runtime.find("side-field-thread-aside").is_some());
    assert!(runtime.find("thread-aside/card").is_none());
    let [x, y, w, h] = row_of(&runtime, &id);
    press_at(&mut runtime, x + w / 2.0, y + h / 2.0);

    ask_delete(&mut runtime, &id);
    until(&mut runtime, "the count of what goes along", |runtime| {
        said(runtime, "the one side chat or subagent thread it has")
    });
    say_to(&mut runtime, "delete-confirm");
    until(&mut runtime, "both gone", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let listed = main.view.shell.threads.iter();
            listed
                .clone()
                .all(|row| row.id != id && row.id != "thread-aside")
                && main.new_draft().is_some()
        })
    });
    assert_eq!(main_of(&runtime).notice, None);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_launch_that_is_refused_after_the_user_left_offers_its_draft() {
    let mut runtime = scene("tools");
    let draft = write_and_send(&mut runtime, "Light the lamp");
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .open_thread("t1");
    settle(&mut runtime);
    let refusal = Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    };
    answer(&mut runtime, "orchestration.launchThread", Err(refusal));
    let main = main_of(&runtime);
    assert_eq!(main.notice, None, "nothing under another thread's field");
    let said = main.notices_said();
    assert_eq!(said[0].1, "Could not start thread");
    assert_eq!(said[0].2.as_deref(), Some("The server is full."));
    runtime.click("notice-1/content/words/actions/action");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some(draft.as_str()));
    assert_eq!(&*main_of(&runtime).draft.text, "Light the lamp");
}

#[test]
fn a_deletion_whose_reads_get_no_answer_sends_nothing_later() {
    let asked_once = |runtime: &Runtime<App>, method: &str| {
        let (_, call) = asked(runtime, method).expect(method);
        assert!(!call.asks_again(), "{method}");
    };
    // The side chats, and who uses the folder, are asked before the thread is deleted.
    let reads = [
        "orchestration.getThreadFamily",
        "orchestration.getWorktreeThreadIds",
    ];
    for unanswered in reads {
        let mut runtime = scene("tools");
        in_a_worktree(&mut runtime, "/code/lighthouse");
        ask_delete(&mut runtime, "t3");
        say_to(&mut runtime, "delete-confirm");
        asked_once(&runtime, reads[0]);
        if unanswered == reads[1] {
            family_answer(&mut runtime, &["aside"]);
            asked_once(&runtime, reads[1]);
        }
        answer(&mut runtime, unanswered, Err(lost()));
        assert!(commands(&runtime).is_empty(), "{unanswered}");
        assert!(!said(&runtime, "Deleting…"), "{unanswered}");
        assert_eq!(
            main_of(&runtime).notice.as_deref(),
            Some("The thread was not deleted. The connection broke.")
        );
    }
    // And once more before the folder goes.
    let mut runtime = deleting_in_a_worktree(&["t3"]);
    say_to(&mut runtime, "delete-confirm");
    answer(&mut runtime, "orchestration.dispatchCommand", Ok(json!({})));
    asked_once(&runtime, reads[1]);
}

fn sends(runtime: &Runtime<App>) -> Vec<(String, Outgoing)> {
    let all = actions(runtime).iter();
    all.filter_map(|action| match action {
        Action::Send { thread, message } => Some((thread.clone(), message.clone())),
        _ => None,
    })
    .collect()
}

/// The client gives the first message that was sent back.
fn not_sent(runtime: &mut Runtime<App>, reason: &str, maybe_arrived: bool) {
    let (thread, message) = sends(runtime).remove(0);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::NotSent {
        thread,
        message,
        reason: reason.into(),
        maybe_arrived,
    });
    settle(runtime);
}

fn say(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    enter(runtime, words);
    settle(runtime);
}

fn open(runtime: &mut Runtime<App>, thread: &str) {
    let thread = thread.to_owned();
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_thread(&thread)
    });
    settle(runtime);
}

#[test]
fn a_message_that_may_have_arrived_is_not_called_unsent() {
    for (reason, maybe_arrived, notice) in [
        (
            "The server did not confirm it in time.",
            true,
            "It is not known whether the message was sent. The server did not confirm it in time. \
             Look at the thread before you send it again.",
        ),
        ("Not connected.", false, "Not sent. Not connected."),
    ] {
        let mut runtime = scene("tools");
        let here = main_of(&runtime).thread_id().expect("a thread").to_owned();
        say(&mut runtime, "Once only");
        not_sent(&mut runtime, reason, maybe_arrived);
        assert_eq!(&*main_of(&runtime).draft.text, "Once only");
        assert_eq!(main_of(&runtime).notice.as_deref(), Some(notice));
        // It is said again where the words are, as long as they may be there twice.
        open(&mut runtime, "t2");
        assert_eq!(main_of(&runtime).notice, None);
        open(&mut runtime, &here);
        let again = maybe_arrived.then_some(notice);
        assert_eq!(main_of(&runtime).notice.as_deref(), again);
        runtime.click("message");
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!(sends(&runtime).len(), 2);
        open(&mut runtime, "t2");
        open(&mut runtime, &here);
        assert_eq!(main_of(&runtime).notice, None);
    }
}

#[test]
fn a_message_that_comes_back_keeps_the_access_that_was_chosen() {
    let mut runtime = scene("tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.choose_access("approval-required");
    settle(&mut runtime);
    say(&mut runtime, "Careful now");
    // One more while the first is on its way: it would be there before the access is set, so it waits
    // in the field, and is there with the first when that comes back.
    say(&mut runtime, "And slowly");
    assert_eq!(sends(&runtime).len(), 1);
    let chosen = |runtime: &Runtime<App>| -> Vec<_> {
        sends(runtime)
            .iter()
            .map(|(_, message)| message.access)
            .collect()
    };
    assert_eq!(chosen(&runtime), [Some("approval-required")]);
    not_sent(&mut runtime, "Not connected.", false);
    assert_eq!(sends(&runtime).len(), 1);
    assert_eq!(main_of(&runtime).access(), Some("approval-required"));
    assert_eq!(main_of(&runtime).draft_words(), "Careful now\n\nAnd slowly");
    // Sent again it goes once, with all of it.
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(chosen(&runtime), [Some("approval-required"); 2]);
    let (thread, message) = sends(&runtime).pop().expect("a send");
    assert_eq!(message.text, "Careful now\n\nAnd slowly");
    assert_eq!(main_of(&runtime).draft_words(), "");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Sent {
        thread,
        message,
        sequence: 7,
    });
    settle(&mut runtime);

    // Once the thread has it, it goes with no message.
    let main = runtime.state.main_mut().expect("the main screen");
    let here = main.thread_id().expect("a thread").to_owned();
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    for row in shell.threads.iter_mut().filter(|row| row.id == here) {
        Arc::make_mut(row).access = Access::Supervised;
    }
    view.shell = Arc::new(shell);
    main.show_at_once(view);
    settle(&mut runtime);
    say(&mut runtime, "Go on");
    assert_eq!(chosen(&runtime).len(), 3);
    assert_eq!(chosen(&runtime).last(), Some(&None));
    assert_eq!(main_of(&runtime).access(), Some("approval-required"));
}

#[test]
fn edited_words_of_a_second_launch_stay_when_the_first_one_started_the_thread() {
    let refused = || Refusal {
        tag: "OrchestrationV2ThreadLaunchError".into(),
        text: "Failed to launch thread".into(),
    };
    for (listed_first, second) in [(true, lost()), (true, refused()), (false, lost())] {
        let mut runtime = scene("tools");
        let id = write_and_send(&mut runtime, "Light the lamp");
        answer(&mut runtime, "orchestration.launchThread", Err(lost()));
        for letter in " and the stove".chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!(launches(&runtime), 2);
        if listed_first {
            connected(&mut runtime, Some(&id));
        }
        answer(&mut runtime, "orchestration.launchThread", Err(second));
        if !listed_first {
            connected(&mut runtime, Some(&id));
        }
        let main = main_of(&runtime);
        assert_eq!(&*main.draft.text, "Light the lamp and the stove");
        assert_eq!(
            main.notice.as_deref(),
            Some("The thread was started. Look at it before you send these words.")
        );
        assert!(main.new_draft().is_none());
    }
}

#[test]
fn words_sent_while_an_answer_to_an_approval_is_on_its_way_stay_in_the_field() {
    let mut runtime = scene("approval");
    crate::stands(&mut runtime);
    runtime.click("approve");
    settle(&mut runtime);
    let sent = actions(&runtime).len();
    say(&mut runtime, "Then clean the lens");
    let main = main_of(&runtime);
    assert_eq!(&*main.draft.text, "Then clean the lens");
    assert_eq!(
        main.notice.as_deref(),
        Some("The answer to the approval is still on its way.")
    );
    assert_eq!(actions(&runtime).len(), sent);
}

/// Rune fades what a press puts in and takes out, where nothing else is said.
#[test]
fn a_new_thread_stands_at_once() {
    for shown in ["light", "dark"] {
        for by_key in [true, false] {
            let mut runtime = scene(shown);
            // With Shift nothing asks which project.
            if by_key {
                let key = Key::Command('n');
                let mods = Mods {
                    shift: true,
                    ..primary()
                };
                runtime.key(KeyEvent { key, mods });
            } else {
                shift(&mut runtime, true);
                runtime.click("new-thread");
            }
            runtime.frame(FRAME);
            assert!(main_of(&runtime).new_draft().is_some());
            let half: Vec<String> = { runtime.elements().into_iter() }
                .filter(|one| one.path.contains("main-column") && one.exiting)
                .map(|one| one.path)
                .collect();
            assert!(half.is_empty(), "{shown}, {by_key}: {half:?}");
            let seen = |runtime: &Runtime<App>| {
                let field = runtime.elements().into_iter();
                let mut field = field.filter(|one| one.path.ends_with("/message"));
                field.next().expect("the message field").opacity
            };
            let at_first = seen(&runtime);
            settle(&mut runtime);
            assert!((at_first - seen(&runtime)).abs() < 0.001, "{at_first}");
        }
    }
}
