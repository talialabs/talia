//! The two settings of the page Chat for a screen reader: what is read out of a turn, and the
//! window's title.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use rune::{Env, Key, KeyEvent, LiveRegion, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::notices::Notice;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::alerts::Facts;
use talia_native_client::preferences;
use talia_native_client::shell::ThreadState;
use talia_native_client::thread::{Item, Kind, RunStatus, RunTimes, Status, Tool, ToolKind};
use talia_native_client::time::Millis;
use talia_native_client::wire::Thread;

use crate::{FRAME, settle};

thread_local! {
    static NOW: Cell<Millis> = const { Cell::new(scenes::NOW) };
}

fn clock() -> Millis {
    NOW.get()
}

/// A folder of this device that no other test writes in.
fn folder() -> PathBuf {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let name = format!("talia-native-reader-{}-{number}", std::process::id());
    std::env::temp_dir().join(name)
}

fn window(folder: &Path, name: &str) -> Runtime<App> {
    NOW.set(scenes::NOW);
    let host = host_with(Store::new(folder.to_owned()), clock);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == name)
        .expect("a scene");
    fill(&mut runtime.state);
    let store = Store::new(folder.to_owned());
    runtime.update(move |app, _| {
        app.main_mut().expect("a window").load_preferences(store);
    });
    pass(&mut runtime, 0);
    runtime
}

/// Time goes by, and the window looks at its clock as when woken.
fn pass(runtime: &mut Runtime<App>, millis: Millis) {
    NOW.set(NOW.get() + millis);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    settle(runtime);
}

fn choose(runtime: &mut Runtime<App>, key: &str, value: Value) {
    let setting = preferences::setting(key).expect("a setting");
    runtime.update(move |app, _| app.set_setting(setting, value));
    pass(runtime, 0);
}

fn heard(runtime: &mut Runtime<App>) -> Vec<String> {
    let said = runtime.take_announcements();
    said.into_iter().map(|(words, _)| words).collect()
}

fn item(id: &str, kind: Kind, status: Status) -> Arc<Item> {
    Arc::new(Item {
        id: id.to_owned(),
        run: Some("r9".to_owned()),
        status,
        ending: None,
        started: None,
        completed: None,
        kind,
        message: None,
    })
}

fn answer(id: &str, text: &str, streaming: bool) -> Arc<Item> {
    let kind = Kind::Assistant {
        text: text.to_owned(),
        streaming,
    };
    let status = if streaming {
        Status::Running
    } else {
        Status::Done
    };
    item(id, kind, status)
}

fn command(id: &str, command: &str) -> Arc<Item> {
    let tool = Tool {
        kind: ToolKind::Command,
        title: "Ran command".to_owned(),
        subject: command.to_owned(),
        output: String::new(),
        lines: None,
        exit_code: None,
        args: Vec::new(),
        omitted: false,
        description: String::new(),
        declined: false,
        pictures: 0,
        viewed: None,
        changes: Vec::new(),
        found: Vec::new(),
        own: None,
        other: None,
    };
    item(id, Kind::Tool(tool), Status::Running)
}

/// The turn `r9` of a thread, as its conversation and the list have it.
fn turn(runtime: &mut Runtime<App>, id: &str, items: &[Arc<Item>], running: bool) {
    let status = if running { "running" } else { "completed" };
    let facts = json!({"id": id, "status": status, "latestRunId": "r9",
        "activityRunStatus": running.then_some("running")});
    let facts: Thread = serde_json::from_value(facts).expect("a thread");
    let items: Arc<[Arc<Item>]> = items.into();
    let id = id.to_owned();
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = (shell.threads.iter_mut())
            .find(|row| row.id == id)
            .expect("the thread");
        let row = Arc::make_mut(row);
        row.facts = Facts::of(&facts);
        row.state = if running {
            ThreadState::Working
        } else {
            ThreadState::Idle
        };
        let thread = match view.thread.as_mut().filter(|one| one.id == id) {
            Some(thread) => Arc::make_mut(thread),
            None => {
                let mut beside = (*view.beside).clone();
                let one = beside.get_mut(&id).expect("a thread beside");
                let thread = Arc::make_mut(&mut one.thread);
                thread.items = items.clone();
                thread.runs = runs(running);
                view.beside = beside.into();
                main.show_at_once(view);
                return;
            }
        };
        thread.items = items.clone();
        thread.runs = runs(running);
        main.show_at_once(view);
    });
    pass(runtime, 0);
}

fn runs(running: bool) -> Arc<[RunTimes]> {
    let status = if running {
        RunStatus::Running
    } else {
        RunStatus::Completed
    };
    Arc::from([RunTimes {
        id: "r9".to_owned(),
        status,
        started: None,
        completed: None,
        stop_asked: false,
        limited: false,
        retry_preparation: false,
        ended: false,
    }])
}

fn open_thread(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("a window");
    main.thread_id().expect("a thread").to_owned()
}

#[test]
fn messages_and_steps_are_read_once_each_as_far_as_the_setting_says() {
    let folder = folder();
    let mut runtime = window(&folder, "tools");
    let open = open_thread(&runtime);
    let look = item("u", user(), Status::Done);
    let writing = answer("a", "I look into", true);
    let written = answer("a", "I look into **it** now.", false);
    let first = command("s1", "cargo test");

    // Status only, as it is at the start: nothing of the messages.
    turn(&mut runtime, &open, std::slice::from_ref(&look), true);
    turn(
        &mut runtime,
        &open,
        &[look.clone(), written.clone(), first.clone()],
        true,
    );
    assert!(
        !heard(&mut runtime)
            .iter()
            .any(|said| said.starts_with("talia:"))
    );
    turn(&mut runtime, &open, &[look.clone(), written.clone()], false);
    heard(&mut runtime);

    // Raised mid-turn: what was there is not read again.
    choose(&mut runtime, "screenReaderAnnouncements", json!("messages"));
    turn(&mut runtime, &open, std::slice::from_ref(&look), true);
    heard(&mut runtime);
    turn(&mut runtime, &open, &[look.clone(), writing.clone()], true);
    assert_eq!(heard(&mut runtime), Vec::<String>::new());
    let done = [look.clone(), written.clone(), first.clone()];
    turn(&mut runtime, &open, &done, true);
    assert_eq!(heard(&mut runtime), ["talia: I look into it now."]);
    turn(&mut runtime, &open, &done, true);
    assert_eq!(heard(&mut runtime), Vec::<String>::new(), "once");

    // Everything adds the steps, after the reader had time for the message.
    choose(
        &mut runtime,
        "screenReaderAnnouncements",
        json!("everything"),
    );
    assert_eq!(heard(&mut runtime), Vec::<String>::new(), "no replay");
    pass(&mut runtime, 15_000);
    let second = command("s2", "cargo doc");
    let next = [look.clone(), written.clone(), first.clone(), second.clone()];
    turn(&mut runtime, &open, &next, true);
    assert_eq!(heard(&mut runtime), ["Running cargo doc"]);
    let third = command("s3", "cargo fmt");
    let next = [look.clone(), written.clone(), first, second, third];
    turn(&mut runtime, &open, &next, true);
    assert_eq!(heard(&mut runtime), Vec::<String>::new(), "it waits");
    pass(&mut runtime, 2_000);
    assert_eq!(heard(&mut runtime), ["Running cargo fmt"]);

    // Looking away and back says nothing of what was there.
    let main = runtime.state.main_mut().expect("a window");
    main.open_settings(Page::Chat);
    pass(&mut runtime, 0);
    runtime.state.main_mut().expect("a window").close_settings();
    pass(&mut runtime, 0);
    assert_eq!(heard(&mut runtime), Vec::<String>::new());
}

fn user() -> Kind {
    Kind::User {
        steer: None,
        text: "Look into it".to_owned(),
        attachments: Vec::new(),
        context: Value::Null,
        retried: false,
        author: talia_native_client::events::Author::You,
        fresh: false,
        script: None,
        switch: None,
    }
}

#[test]
fn the_two_settings_are_on_the_page_chat_and_are_there_after_a_restart() {
    let folder = folder();
    let mut runtime = window(&folder, "tools");
    let open = open_thread(&runtime);
    let row = runtime
        .state
        .main()
        .expect("a window")
        .view
        .shell
        .thread(&open);
    let row = row.expect("its row");
    let (project, title) = (row.project.clone(), row.title.clone());
    assert_eq!(
        runtime.window_title(),
        Some(format!("{project} / {title}").as_str())
    );
    let main = runtime.state.main_mut().expect("a window");
    main.open_settings(Page::Chat);
    pass(&mut runtime, 0);
    let words: Vec<String> = { runtime.elements().into_iter() }
        .filter_map(|element| element.label)
        .collect();
    for label in ["Screen reader announcements", "Screen reader window title"] {
        assert!(words.iter().any(|one| one == label), "{label}: {words:?}");
    }
    runtime.state.main_mut().expect("a window").close_settings();
    choose(&mut runtime, "screenReaderWindowTitle", json!(true));
    choose(
        &mut runtime,
        "screenReaderAnnouncements",
        json!("everything"),
    );
    assert_eq!(
        runtime.window_title(),
        Some(format!("{title} - {project}").as_str())
    );
    turn(
        &mut runtime,
        &open,
        &[item("u", user(), Status::Done)],
        true,
    );
    let working = format!("Working: {title} - {project}");
    assert_eq!(runtime.window_title(), Some(working.as_str()));
    drop(runtime);

    let mut runtime = window(&folder, "tools");
    let main = runtime.state.main().expect("a window");
    assert_eq!(
        main.device().value("screenReaderAnnouncements"),
        json!("everything")
    );
    assert_eq!(
        runtime.window_title(),
        Some(format!("{title} - {project}").as_str())
    );
    choose(&mut runtime, "screenReaderWindowTitle", json!(false));
    assert_eq!(
        runtime.window_title(),
        Some(format!("{project} / {title}").as_str())
    );
}

#[test]
fn each_thread_beside_is_read_once_and_a_change_of_pane_replays_nothing() {
    let folder = folder();
    let mut runtime = window(&folder, "beside-streaming");
    choose(&mut runtime, "screenReaderAnnouncements", json!("messages"));
    let step = command("s", "make");
    let turns = |runtime: &mut Runtime<App>, id: &str, items: &[Arc<Item>]| {
        turn(runtime, id, items, true);
    };
    for id in ["t1", "t3"] {
        turns(&mut runtime, id, &[item("u", user(), Status::Done)]);
    }
    heard(&mut runtime);
    for (id, words) in [("t1", "Left side."), ("t3", "Right side.")] {
        let items = [
            item("u", user(), Status::Done),
            answer("a", words, false),
            step.clone(),
        ];
        turns(&mut runtime, id, &items);
        assert_eq!(heard(&mut runtime), [format!("talia: {words}")]);
    }
    let main = runtime.state.main().expect("a window");
    let other = main.panes().into_iter().nth(1).expect("a second pane");
    runtime.update(move |app, _| app.main_mut().expect("a window").focus_pane(other));
    pass(&mut runtime, 0);
    assert_eq!(heard(&mut runtime), Vec::<String>::new());
}

#[test]
fn a_keybindings_file_that_cannot_be_read_is_warned_of_once() {
    let folder = folder();
    let mut runtime = window(&folder, "tools");
    let broken = |message: &str| {
        json!({"type": "keybindingsUpdated", "payload": {"keybindings": [],
            "issues": [{"kind": "keybindings.malformed-config", "message": message}]}})
    };
    let told = |runtime: &mut Runtime<App>, event: Value| {
        runtime.update(move |app, _| app.main_mut().expect("a window").configured(&event));
        pass(runtime, 0);
        // Also those that only peek out from under the newest.
        let said = runtime.state.main().expect("a window").notices_said();
        said.into_iter()
            .filter(|(_, title, _)| title == "Invalid keybindings configuration")
            .count()
    };
    told(
        &mut runtime,
        json!({"type": "snapshot", "config": {"keybindings": []}}),
    );
    assert_eq!(told(&mut runtime, broken("expected a list")), 1);
    assert_eq!(
        told(&mut runtime, broken("expected a list")),
        1,
        "not twice"
    );
    let fine = json!({"type": "keybindingsUpdated", "payload": {"keybindings": [], "issues": []}});
    told(&mut runtime, fine);
    assert_eq!(told(&mut runtime, broken("expected a list")), 2);
}

#[test]
fn a_server_that_was_frozen_says_so_once() {
    let folder = folder();
    let mut runtime = window(&folder, "tools");
    let connected = |runtime: &mut Runtime<App>, freeze: Option<&str>, version: &str| {
        let mut config = json!({"environment": {"label": "Workshop", "version": version}});
        if let Some(at) = freeze {
            config["lastEventLoopStall"] =
                json!({"detectedAt": at, "durationMs": 7000, "cpuCount": 8});
        }
        let event = json!({"type": "snapshot", "config": config});
        runtime.update(move |app, _| app.main_mut().expect("a window").configured(&event));
        pass(runtime, 0);
        let said = runtime.state.main().expect("a window").notices_said();
        said.into_iter()
            .filter(|(_, title, _)| title == "Workshop froze for 7s")
            .count()
    };
    assert_eq!(connected(&mut runtime, None, "1"), 0);
    let first = Some("2026-06-01T12:04:00.000Z");
    assert_eq!(connected(&mut runtime, first, "1"), 1);
    // The next connections within five minutes hear of the same one.
    assert_eq!(connected(&mut runtime, None, "1"), 1);
    assert_eq!(connected(&mut runtime, first, "2"), 1, "not twice");
    let second = Some("2026-06-01T12:08:00.000Z");
    assert_eq!(connected(&mut runtime, second, "2"), 2);
}

fn focused(runtime: &Runtime<App>) -> Option<String> {
    let mut path = None;
    let elements = runtime.elements().into_iter();
    for element in elements.filter(|element| element.focused) {
        path = Some(element.path);
    }
    path
}

#[test]
fn a_message_is_said_once_with_its_buttons_and_the_keyboard_goes_back_from_it() {
    let folder = folder();
    let mut runtime = window(&folder, "tools");
    heard(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a window");
        main.notify(Notice::success("Thread archived").action("Undo", |_| ()));
        main.notify(Notice::error("Failed to rename thread").text("No such thread"));
    });
    pass(&mut runtime, 0);
    let mut said = runtime.take_announcements();
    said.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        said,
        [
            (
                "Failed to rename thread. No such thread".to_owned(),
                LiveRegion::Assertive
            ),
            ("Thread archived. Undo".to_owned(), LiveRegion::Polite),
        ]
    );
    pass(&mut runtime, 0);
    assert_eq!(heard(&mut runtime), Vec::<String>::new(), "once");

    // To the messages with the keyboard and out again.
    runtime.key(KeyEvent::from(Key::Tab));
    pass(&mut runtime, 0);
    let before = focused(&runtime).expect("something has the keyboard");
    runtime.update(|app, tx| {
        app.main_mut().expect("a window").focus_notices(tx);
    });
    pass(&mut runtime, 0);
    let on = focused(&runtime).expect("a button of a message");
    assert!(
        on.contains("/notices/") || on.starts_with("notices/"),
        "{on}"
    );
    for _ in 0..2 {
        runtime.key(KeyEvent::from(Key::Escape));
        pass(&mut runtime, 0);
    }
    assert_eq!(focused(&runtime), Some(before));
}
