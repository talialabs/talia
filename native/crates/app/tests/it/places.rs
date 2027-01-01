//! Terminals, projects, files and the menus of the message field.

use std::cell::Cell;
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::places::clones::Phase;
use talia_native_client::send::Outgoing;
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, PATIENCE, Server};

use crate::threads::{choose, right_click, row_of, wait_out_a_double_click};
use crate::window::{actions, main_of, toast, toasted};
use crate::{scene, settle};

thread_local! {
    /// How long after the scene's noon it is. Each test runs on a thread of its own.
    static LATER: Cell<i64> = const { Cell::new(0) };
}

/// Time goes by: a question has stood long enough to be answered.
fn wait() {
    LATER.set(LATER.get() + 600);
}

/// [`scene`] with a clock that [`wait`] moves.
fn timed_scene(name: &str) -> Runtime<App> {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW + LATER.get());
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == name)
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

fn type_in(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// The requests of `method`, oldest first.
pub(crate) fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

/// The server answers the newest search with `paths`; a path that ends in `/` is a folder.
fn found(runtime: &mut Runtime<App>, paths: &[&str]) {
    let number = asked(runtime, "projects.searchEntries")
        .last()
        .expect("a search")
        .0;
    let entries = paths.iter().map(|path| {
        let kind = if path.ends_with('/') {
            "directory"
        } else {
            "file"
        };
        json!({"path": path.trim_end_matches('/'), "kind": kind})
    });
    let answer = Ok(json!({"entries": entries.collect::<Vec<_>>()}));
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

fn writing(runtime: &mut Runtime<App>, text: &str) {
    runtime.click("message");
    type_in(runtime, text);
}

fn draft(runtime: &Runtime<App>) -> &str {
    &main_of(runtime).draft.text
}

#[test]
fn an_at_sign_searches_the_folder_and_return_writes_the_chosen_file() {
    let mut runtime = scene("tools");
    // Words no thread has: threads are offered above the files, and match on their branch too.
    writing(&mut runtime, "Look at @src/sig");
    let (_, first) = asked(&runtime, "projects.searchEntries")[0].clone();
    assert_eq!(first["cwd"], "/work/lighthouse");
    // One search at a time: the words typed meanwhile are asked for when this one is answered.
    assert_eq!(asked(&runtime, "projects.searchEntries").len(), 1);
    assert!(runtime.find("suggestions-empty").is_some());
    found(&mut runtime, &["src/other.rs"]);
    found(&mut runtime, &["src/signal.rs", "src/signal/"]);
    let searches = asked(&runtime, "projects.searchEntries");
    assert_eq!(searches.last().expect("a search").1["query"], "src/sig");
    assert!(runtime.find("suggestion:path:src/signal.rs").is_some());
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert_eq!(
        main_of(&runtime).draft_words(),
        "Look at [signal](src/signal) "
    );
    assert!(runtime.find("suggestions").is_none());
}

#[test]
fn a_press_on_a_row_writes_it_and_the_field_keeps_the_keyboard() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "@sig");
    found(&mut runtime, &[]);
    found(&mut runtime, &["src/signal.rs"]);
    runtime.click("suggestion:path:src/signal.rs");
    settle(&mut runtime);
    type_in(&mut runtime, "too");
    assert_eq!(
        main_of(&runtime).draft_words(),
        "[signal.rs](src/signal.rs) too"
    );
}

#[test]
fn another_thread_is_added_from_the_at_list_the_rows_menu_and_by_a_drag() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "After @Lamp");
    runtime.click("suggestion:thread:t4");
    settle(&mut runtime);
    let words = main_of(&runtime).draft_words();
    let chip = "After [Lamp schedule for the winter](t3-context://v1/thread/thread_t4) ";
    assert_eq!(words, chip);

    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Add to message");
    assert!(runtime.find("thread-menu-menu").is_none());
    let words = main_of(&runtime).draft_words();
    assert!(words.contains("/thread/thread_t3)"), "{words}");

    let [x, y, w, h] = row_of(&runtime, "t5");
    let into = runtime.elements();
    let into = into
        .iter()
        .find(|one| one.key.as_deref() == Some("composer"));
    let [left, top, wide, high] = into.expect("the message field").rect;
    let to = (left + wide / 2.0, top + high / 2.0);
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x + w / 2.0 + 20.0, y + h / 2.0);
    runtime.frame(crate::FRAME);
    runtime.pointer_move(to.0, to.1);
    settle(&mut runtime);
    runtime.pointer_up(to.0, to.1);
    settle(&mut runtime);
    // The drag opens nothing.
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    let words = main_of(&runtime).draft_words();
    assert!(words.contains("/thread/thread_t5)"), "{words}");

    runtime.update(|app, tx| app.main_mut().expect("the main screen").send(tx));
    settle(&mut runtime);
    let sent = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Send { message, .. } => Some(message.clone()),
            _ => None,
        });
    let records = sent.expect("a message").context.expect("a context")["records"].clone();
    let threads: Vec<&str> = (records.as_array().expect("records").iter())
        .filter_map(|record| record["threadId"].as_str())
        .collect();
    assert_eq!(threads, ["t4", "t3", "t5"]);
}

/// The row of `thread` carried to a point and let go there; whether the list made room for it.
fn carry(runtime: &mut Runtime<App>, thread: &str, to: (f32, f32)) -> bool {
    let [x, y, w, h] = row_of(runtime, thread);
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x + w / 2.0 + 20.0, y + h / 2.0);
    runtime.frame(crate::FRAME);
    runtime.pointer_move(to.0, to.1);
    settle(runtime);
    let place = runtime.state.makes_room();
    runtime.pointer_up(to.0, to.1);
    settle(runtime);
    place
}

#[test]
fn a_dragged_row_moves_over_the_list_and_is_added_over_the_message_field() {
    let mut runtime = scene("tools");
    let into = runtime.elements();
    let into = into
        .iter()
        .find(|one| one.key.as_deref() == Some("composer"));
    let [left, top, wide, high] = into.expect("the message field").rect;
    let field = (left + wide / 2.0, top + high / 2.0);
    let at = |runtime: &Runtime<App>, thread| row_of(runtime, thread)[1];
    let was = (at(&runtime, "t3"), at(&runtime, "t5"));

    assert!(!carry(&mut runtime, "t5", field), "room off the list");
    assert!(
        main_of(&runtime)
            .draft_words()
            .contains("/thread/thread_t5)")
    );
    assert_eq!((at(&runtime, "t3"), at(&runtime, "t5")), was);

    // A settled thread cannot be arranged, and is added all the same.
    runtime.click("Settled");
    settle(&mut runtime);
    assert!(!carry(&mut runtime, "t6", field));
    assert!(
        main_of(&runtime)
            .draft_words()
            .contains("/thread/thread_t6)")
    );

    let words = main_of(&runtime).draft_words();
    let [x, y, w, _] = row_of(&runtime, "t3");
    assert!(carry(&mut runtime, "t5", (x + w / 2.0, y + 8.0)), "no room");
    assert!(at(&runtime, "t5") < at(&runtime, "t3"));
    assert_eq!(main_of(&runtime).draft_words(), words);
}

#[test]
fn a_row_let_go_in_the_empty_space_below_the_list_goes_under_the_last_one() {
    // Without group headings, and with them.
    for (name, thread, last) in [("tools", "t3", "t5"), ("thread-groups", "t1", "t4")] {
        let mut runtime = scene(name);
        let [x, y, w, h] = row_of(&runtime, last);
        assert!(row_of(&runtime, thread)[1] < y, "{name}: it is above");
        let to = y + h + 16.0;
        let elements = runtime.elements();
        let mut shelves = elements.iter();
        let shelves = shelves.find(|one| one.key.as_deref() == Some("shelves"));
        let foot = shelves.expect("the shelves").rect[1];
        assert!(to < foot, "{name}: no empty space at {to}, above {foot}");

        let room = carry(&mut runtime, thread, (x + w / 2.0, to));
        assert!(room, "{name}: no room");
        let (moved, last) = (row_of(&runtime, thread), row_of(&runtime, last));
        assert!(moved[1] > last[1], "{name}: it went back");
    }
}

#[test]
fn escape_closes_the_list_until_another_one_is_begun() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "/");
    assert!(runtime.find("suggestion:command:review").is_some());
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("suggestions").is_none());
    type_in(&mut runtime, "rev");
    assert!(runtime.find("suggestions").is_none());
    for _ in 0..4 {
        press(&mut runtime, Key::Backspace);
    }
    type_in(&mut runtime, "/");
    assert!(runtime.find("suggestions").is_some());
}

#[test]
fn a_slash_writes_a_command_and_the_next_return_sends_it() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "/rev");
    press(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "/review ");
    type_in(&mut runtime, "12");
    press(&mut runtime, Key::Enter);
    let sent = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Send { message, .. } => Some(message.text.clone()),
            _ => None,
        });
    assert_eq!(sent.as_deref(), Some("/review 12"));
}

#[test]
fn slash_model_opens_the_model_list_instead() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "/model");
    press(&mut runtime, Key::Enter);
    assert_eq!(draft(&runtime), "");
    assert_eq!(
        main_of(&runtime).menu(),
        Some(talia_native::field::Menu::Model)
    );
}

#[test]
fn a_dollar_sign_lists_the_skills_and_the_folder_is_scanned_once() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "Use $tide");
    let scans = asked(&runtime, "server.refreshProviders");
    assert_eq!(scans.len(), 1);
    assert_eq!(scans[0].1["cwd"], "/work/lighthouse");
    assert_eq!(scans[0].1["workspaceSnapshotsOnDemand"], true);
    press(&mut runtime, Key::Tab);
    assert_eq!(main_of(&runtime).draft_words(), "Use $tide-tables ");
}

/// Draws as a screen would until `done`. The server needs real time for its part.
fn until(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let start = Instant::now();
    while !done(runtime) {
        assert!(start.elapsed() < PATIENCE, "{what} did not happen");
        runtime.frame(crate::FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_real_server_finds_the_file_that_is_named() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let folder = home.path().join("project/src");
        std::fs::create_dir_all(&folder).expect("a folder");
        std::fs::write(folder.join("lamp.rs"), "").expect("a file");
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(crate::FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    writing(&mut runtime, "@lamp");
    // The row an older search found stands while the newer one is under way, and Return leaves it.
    until(&mut runtime, "the found file", |runtime| {
        let list = runtime.state.main().and_then(|main| main.suggestions());
        list.is_some_and(|list| !list.loading)
            && runtime.find("suggestion:path:src/lamp.rs").is_some()
    });
    press(&mut runtime, Key::Enter);
    assert_eq!(main_of(&runtime).draft_words(), "[lamp.rs](src/lamp.rs) ");
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The server answers the newest request of `method`.
fn answer(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let number = asked(runtime, method).last().expect("a request").0;
    reply(runtime, number, Ok(value));
}

pub(crate) fn reply(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(runtime);
}

/// The newest file on its way: its number and the path it goes to.
fn upload(runtime: &Runtime<App>) -> (u64, String) {
    let sent = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Upload { number, path, .. } => Some((*number, path.clone())),
            _ => None,
        });
    sent.expect("an upload")
}

#[test]
fn a_file_is_sent_to_the_server_first_and_the_message_names_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let notes = folder.path().join("notes.txt");
    std::fs::write(&notes, "the lamp").expect("a file");
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.attach_files(std::slice::from_ref(&notes));
        }
    });
    settle(&mut runtime);
    let (_, ask) = asked(&runtime, "attachments.createUploadUrl")[0].clone();
    assert_eq!(ask["name"], "notes.txt");
    assert_eq!(ask["sizeBytes"], 8);
    // Nothing goes while the file is under way; it goes by itself once it is up.
    runtime.click("message");
    press(&mut runtime, Key::Enter);
    assert!(
        !actions(&runtime)
            .iter()
            .any(|action| matches!(action, Action::Send { .. }))
    );
    let address = json!({"attachmentId": "a1", "relativeUrl": "/api/attachments/upload/t.s"});
    answer(&mut runtime, "attachments.createUploadUrl", address);
    let (number, path) = upload(&runtime);
    assert_eq!(path, "/api/attachments/upload/t.s");
    reply(&mut runtime, number, Ok(Value::Null));
    let sent = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Send { message, .. } => Some(message.clone()),
            _ => None,
        });
    let sent = sent.expect("a message");
    assert_eq!(sent.files.len(), 1);
    assert_eq!(sent.files[0].named().expect("stored")["id"], "a1");
    assert!(main_of(&runtime).files().is_empty());
}

#[test]
fn a_file_the_server_refuses_can_be_sent_again_or_taken_away() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.attach_file("log.csv", b"a,b".to_vec());
        }
    });
    settle(&mut runtime);
    let number = asked(&runtime, "attachments.createUploadUrl")[0].0;
    let refusal = Refusal {
        tag: String::new(),
        text: "No room.".into(),
    };
    reply(&mut runtime, number, Err(refusal));
    let tag = main_of(&runtime).files()[0].tag;
    assert!(!main_of(&runtime).files_ready());
    runtime.click(&format!("retry-file-{tag}"));
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "attachments.createUploadUrl").len(), 2);
    // Under way again it is a chip in the words, and goes with it.
    assert!(runtime.find(&format!("remove-file-{tag}")).is_none());
    runtime.click("message");
    press(&mut runtime, Key::Backspace);
    press(&mut runtime, Key::Backspace);
    assert!(main_of(&runtime).files().is_empty());
    assert_eq!(&*main_of(&runtime).draft.text, "");
}

/// A window whose clock the test turns, with a file that the server has as `a1`.
fn attached() -> Runtime<App> {
    let mut runtime = timed_scene("tools");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.attach_file("log.csv", b"a,b".to_vec());
        }
    });
    settle(&mut runtime);
    stored(&mut runtime, "a1");
    runtime
}

/// The server takes the file it was last asked about.
fn stored(runtime: &mut Runtime<App>, id: &str) {
    let address = json!({"attachmentId": id, "relativeUrl": "/api/attachments/upload/t.s"});
    answer(runtime, "attachments.createUploadUrl", address);
    let (number, _) = upload(runtime);
    reply(runtime, number, Ok(Value::Null));
}

fn messages(runtime: &Runtime<App>) -> Vec<(String, Outgoing)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { thread, message } => Some((thread.clone(), message.clone())),
        _ => None,
    });
    sent.collect()
}

#[test]
fn a_file_the_server_has_thrown_away_is_sent_up_again_before_the_message() {
    let mut runtime = attached();
    // A day later, as when a draft stood overnight.
    LATER.set(24 * 60 * 60 * 1000);
    settle(&mut runtime);
    runtime.click("message");
    press(&mut runtime, Key::Enter);
    assert!(messages(&runtime).is_empty());
    assert_eq!(asked(&runtime, "attachments.createUploadUrl").len(), 2);
    stored(&mut runtime, "a2");
    let sent = messages(&runtime);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1.files[0].named().expect("stored")["id"], "a2");
}

#[test]
fn a_file_the_server_says_it_does_not_have_can_be_tried_again() {
    let mut runtime = attached();
    runtime.click("message");
    press(&mut runtime, Key::Enter);
    let (thread, message) = messages(&runtime).pop().expect("a message");
    let reason = "Attachment 'log.csv' cannot be sent: attachment not found (removed or expired).";
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.heard(Event::NotSent {
                thread,
                message,
                reason: reason.to_owned(),
                maybe_arrived: false,
            });
        }
    });
    settle(&mut runtime);
    let tag = main_of(&runtime).files()[0].tag;
    assert!(!main_of(&runtime).files_ready());
    runtime.click(&format!("retry-file-{tag}"));
    settle(&mut runtime);
    stored(&mut runtime, "a2");
    assert!(main_of(&runtime).files_ready());
}

#[test]
fn a_real_server_takes_a_file_and_the_message_carries_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(crate::FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.attach_file("log.csv", b"a,b\n1,2\n".to_vec());
        }
    });
    until(&mut runtime, "the upload", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.files_ready() && !main.files().is_empty())
    });
    writing(&mut runtime, "Read it");
    press(&mut runtime, Key::Enter);
    // The server's message has the file.
    until(&mut runtime, "the message with its file", |runtime| {
        let thread = runtime.state.main().and_then(|main| main.thread());
        thread.is_some_and(|thread| {
            thread.items.iter().any(|item| {
                matches!(&item.kind, Kind::User { attachments, .. }
                    if attachments.iter().any(|one| one["name"] == "log.csv"))
            })
        })
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The dialog that adds a project, opened on the step that `source` leads to.
fn adding(source: &str) -> Runtime<App> {
    let mut runtime = scene("field");
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("scope-option-add");
    settle(&mut runtime);
    runtime.click(source);
    settle(&mut runtime);
    runtime
}

/// What the dialog's field holds.
fn typed(runtime: &Runtime<App>) -> Option<&str> {
    let adding = main_of(runtime).places.adding.as_ref()?;
    Some(&adding.input.text)
}

fn folders(runtime: &mut Runtime<App>, base: &str, names: &[&str]) {
    let entries = names
        .iter()
        .map(|name| json!({"name": name, "fullPath": format!("{base}{name}")}));
    let entries = entries.collect::<Vec<_>>();
    answer(
        runtime,
        "filesystem.browse",
        json!({"parentPath": base, "entries": entries}),
    );
}

/// Return with the key that means "take what is written", whatever row is marked.
fn submit(runtime: &mut Runtime<App>) {
    let mut event = KeyEvent::from(Key::Enter);
    event.mods.cmd = true;
    runtime.key(event);
    settle(runtime);
}

#[test]
fn a_folder_is_browsed_and_added_as_a_project() {
    let mut runtime = adding("source-folder");
    let listed = asked(&runtime, "filesystem.browse");
    assert_eq!(
        listed.last().expect("a list").1,
        json!({"partialPath": "~/"})
    );
    folders(&mut runtime, "~/", &["notes", "work"]);
    // No row has the keys until one is moved to: Return takes what is written.
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert_eq!(typed(&runtime), Some("~/work/"));
    // The field kept the keyboard through the folder it went into.
    type_in(&mut runtime, "lamp");
    folders(&mut runtime, "~/work/", &["shade"]);
    press(&mut runtime, Key::Enter);
    let (_, payload) = asked(&runtime, "projects.mutate").pop().expect("a command");
    assert_eq!(payload["type"], "project.create");
    assert_eq!(payload["workspaceRoot"], "~/work/lamp");
    assert_eq!(payload["title"], "lamp");
    assert_eq!(payload["createWorkspaceRootIfMissing"], true);

    let refused = Refusal {
        tag: String::new(),
        text: "That folder is a file.".to_owned(),
    };
    let number = asked(&runtime, "projects.mutate").pop().expect("one").0;
    reply(&mut runtime, number, Err(refused));
    assert!(runtime.find("add-error").is_some());

    submit(&mut runtime);
    answer(&mut runtime, "projects.mutate", json!({}));
    assert!(runtime.find("add-input").is_none());
    assert_eq!(typed(&runtime), None);
}

/// `findProjectByPath` on `resolvedAddProjectPath`: the folder as the server has it, not as it is
/// typed with `~`, so one that is a project already is opened and not added again.
#[test]
fn a_folder_that_is_a_project_already_is_opened_however_it_is_typed() {
    // Gone into, where the listing is of the folder itself, and typed by its name.
    for typed in ["orchard/", "orchard"] {
        let mut runtime = adding("source-folder");
        let project = main_of(&runtime).view.shell.projects[0].clone();
        let entry = json!({"name": "orchard", "fullPath": &project.workspace_root});
        let listed = json!({"parentPath": "/home/keeper", "entries": [entry]});
        answer(&mut runtime, "filesystem.browse", listed);
        type_in(&mut runtime, typed);
        if typed.ends_with('/') {
            let inside = json!({"parentPath": &project.workspace_root, "entries": []});
            answer(&mut runtime, "filesystem.browse", inside);
        }
        submit(&mut runtime);
        assert!(asked(&runtime, "projects.mutate").is_empty(), "{typed}");
        assert!(runtime.find("add-input").is_none(), "{typed}");
        let row = main_of(&runtime).thread_row().expect("its thread");
        assert_eq!(row.project_id, project.id, "{typed}");
    }
}

/// One that is not a project yet is added by the same full path.
#[test]
fn a_listed_folder_is_added_by_its_full_path() {
    let mut runtime = adding("source-folder");
    let entry = json!({"name": "meadow", "fullPath": "/home/keeper/meadow"});
    let listed = json!({"parentPath": "/home/keeper", "entries": [entry]});
    answer(&mut runtime, "filesystem.browse", listed);
    type_in(&mut runtime, "meadow");
    submit(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate").pop().expect("a command");
    assert_eq!(payload["workspaceRoot"], "/home/keeper/meadow");
    assert_eq!(payload["title"], "meadow");
}

#[test]
fn a_repository_is_cloned_to_a_folder_of_its_name() {
    let mut runtime = adding("source-url");
    type_in(&mut runtime, "https://example.com/team/lantern.git");
    press(&mut runtime, Key::Enter);
    assert_eq!(typed(&runtime), Some("~/lantern"));
    folders(&mut runtime, "~/", &[]);
    press(&mut runtime, Key::Enter);
    let (_, payload) = asked(&runtime, "projectClone.start")
        .pop()
        .expect("a clone");
    assert_eq!(payload["remoteUrl"], "https://example.com/team/lantern.git");
    assert_eq!(payload["destinationPath"], "~/lantern");
    assert_eq!(payload["title"], "lantern");
}

#[test]
fn escape_steps_back_out_of_adding_a_project() {
    let mut runtime = adding("source-url");
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("source-folder").is_some());
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert!(runtime.find("add-input").is_some());
    press(&mut runtime, Key::Escape);
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("add-input").is_none());
    assert_eq!(typed(&runtime), None);
}

/// The title of the project of what is open.
fn open_project(runtime: &Runtime<App>) -> Option<&str> {
    let main = runtime.state.main()?;
    main.thread_row().map(|row| row.project.as_str())
}

/// How long a real press waits, as a person reading the question would.
const READ: Duration = Duration::from_millis(600);

#[test]
fn a_real_server_adds_a_folder_and_a_clone_as_projects() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // The server's own home folder, which `~/` is.
    let theirs = home.path().join("home");
    std::fs::create_dir_all(theirs.join("lantern")).expect("a folder");
    let repository = home.path().join("beacon");
    for arguments in [
        &["init", "--quiet"][..],
        &[
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@b",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "one",
        ],
    ] {
        std::fs::create_dir_all(&repository).expect("a folder");
        let done = std::process::Command::new("git")
            .args(arguments)
            .current_dir(&repository)
            .status()
            .expect("git");
        assert!(done.success());
    }
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&theirs);
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(TALL, Env::new(false, 1.0));
    runtime.frame(crate::FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("scope-option-add");
    settle(&mut runtime);
    runtime.click("source-folder");
    until(&mut runtime, "the listing", |runtime| {
        let adding = main_of(runtime).places.adding.as_ref();
        adding.is_some_and(|adding| adding.folders().iter().any(|one| one.name == "lantern"))
    });
    type_in(&mut runtime, "lant");
    press(&mut runtime, Key::Down);
    press(&mut runtime, Key::Enter);
    assert_eq!(typed(&runtime), Some("~/lantern/"));
    submit(&mut runtime);
    until(&mut runtime, "the new project's thread", |runtime| {
        open_project(runtime) == Some("lantern")
    });

    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("scope-option-add");
    settle(&mut runtime);
    runtime.click("source-url");
    settle(&mut runtime);
    type_in(&mut runtime, repository.to_str().expect("a path"));
    press(&mut runtime, Key::Enter);
    type_in(&mut runtime, "-copy");
    press(&mut runtime, Key::Enter);
    until(&mut runtime, "the clone's thread", |runtime| {
        let adding = main_of(runtime).places.adding.as_ref();
        if let Some(error) = adding.and_then(|adding| adding.error.as_ref()) {
            panic!("{error}");
        }
        open_project(runtime) == Some("beacon-copy")
    });
    // The project is there as soon as the clone has begun, and nothing on the screen says when it
    // is done.
    until(&mut runtime, "the clone", |_| {
        let head = std::process::Command::new("git")
            .args(["rev-parse", "--quiet", "--verify", "HEAD"])
            .current_dir(theirs.join("beacon-copy"))
            .output();
        head.is_ok_and(|head| head.status.success())
    });
    until(&mut runtime, "the banner to go", |runtime| {
        main_of(runtime).open_clone().is_none()
    });

    // It gets another name, then goes, with its threads. Its folder stays.
    let project = |runtime: &Runtime<App>, title: &str| {
        let projects = &main_of(runtime).view.shell.projects;
        let found = projects.iter().find(|one| one.title == title);
        found.map(|one| one.id.clone())
    };
    let id = project(&runtime, "beacon-copy").expect("the clone");
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click(&format!("manage:{id}"));
    settle(&mut runtime);
    runtime.click("project-name");
    settle(&mut runtime);
    type_in(&mut runtime, " light");
    press(&mut runtime, Key::Enter);
    until(&mut runtime, "the new name", |runtime| {
        project(runtime, "beacon-copy light").is_some()
    });
    runtime.click("remove-project");
    settle(&mut runtime);
    std::thread::sleep(READ);
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    until(&mut runtime, "the removal", |runtime| {
        let main = main_of(runtime);
        project(runtime, "beacon-copy light").is_none() && main.places.editing.is_none()
    });
    assert!(theirs.join("beacon-copy/.git").is_dir());

    // One with a thread of its own, which the question counted.
    let id = project(&runtime, "Lighthouse").expect("the first");
    runtime.click("close-settings");
    settle(&mut runtime);
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click(&format!("manage:{id}"));
    settle(&mut runtime);
    runtime.click("remove-project");
    settle(&mut runtime);
    std::thread::sleep(READ);
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    until(
        &mut runtime,
        "the removal of a project with a thread",
        |runtime| {
            let main = main_of(runtime);
            project(runtime, "Lighthouse").is_none() && main.view.shell.thread("one").is_none()
        },
    );
    assert!(home.path().join("project").is_dir());
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The titles of what was said in notices.
fn said(runtime: &Runtime<App>) -> Vec<String> {
    let said = main_of(runtime).notices_said().into_iter();
    said.map(|(_, title, _)| title.to_string()).collect()
}

/// Tall enough for the whole of a project's page.
const TALL: (f32, f32) = (1360.0, 2000.0);

/// [`timed_scene`]'s field, with a server that has said what it is set to, and room for a
/// project's page.
fn tall_field() -> Runtime<App> {
    let folder = crate::scene_folder();
    let host = host_with(Store::new(folder), || scenes::NOW + LATER.get());
    let mut runtime = host.headless_runtime(TALL, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "field")
        .expect("a scene");
    fill(&mut runtime.state);
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.set_config(&json!({"settings": {}}));
        }
    });
    settle(&mut runtime);
    runtime
}

/// The page of the scene's first project.
fn project_page() -> Runtime<App> {
    let mut runtime = tall_field();
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("manage:p1");
    settle(&mut runtime);
    runtime
}

#[test]
fn a_project_is_set_up_from_the_sidebars_menu() {
    let runtime = project_page();
    assert!(runtime.find("scope-content").is_none());
    assert!(runtime.find("project-name").is_some());
    assert!(runtime.find("project-dialog").is_none());
}

#[test]
fn a_refused_rename_of_a_project_can_be_tried_again() {
    let mut runtime = project_page();
    runtime.click("project-name");
    settle(&mut runtime);
    press(&mut runtime, Key::End);
    type_in(&mut runtime, " tower");
    press(&mut runtime, Key::Enter);
    let (number, _) = asked(&runtime, "projects.mutate").pop().expect("a command");
    let refused = Refusal {
        tag: String::new(),
        text: "The server is busy.".to_owned(),
    };
    reply(&mut runtime, number, Err(refused));
    assert_eq!(
        toasted(&runtime),
        toast("Failed to rename project", "The server is busy.")
    );
    press(&mut runtime, Key::Enter);
    let sent = asked(&runtime, "projects.mutate");
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].1["title"], "Lighthouse tower");
}

#[test]
fn a_project_is_removed_only_once_the_question_is_answered() {
    let mut runtime = project_page();
    runtime.click("remove-project");
    settle(&mut runtime);
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("project-question").is_none());
    runtime.click("remove-project");
    settle(&mut runtime);
    runtime.click("keep-project");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "projects.mutate"), []);

    runtime.click("remove-project");
    settle(&mut runtime);
    // Too soon to have been read.
    runtime.click("confirm-remove");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "projects.mutate"), []);
    wait();
    // A quick second press at that place removes nothing either.
    crate::double_press::wait(&mut runtime, 0.3);
    runtime.click("confirm-remove");
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "projects.mutate"), []);
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime, "projects.mutate").pop().expect("a command");
    assert_eq!(payload["type"], "project.delete");
    assert_eq!(payload["projectId"], "p1");
    assert_eq!(payload["force"], true);
    assert_eq!(payload["snapshotSequence"], 40);
    assert_eq!(payload["expectedThreadIds"], json!(["t1", "t4", "t5"]));

    let refused = Refusal {
        tag: String::new(),
        text: "The project has new threads.".to_owned(),
    };
    reply(&mut runtime, number, Err(refused));
    assert!(runtime.find("project-dialog").is_none());
    let why = "Failed to remove \"Lighthouse\": The project has new threads.";
    assert!(
        said(&runtime).iter().any(|one| one == why),
        "{:?}",
        said(&runtime)
    );

    runtime.click("remove-project");
    settle(&mut runtime);
    wait();
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    settle(&mut runtime);
    // It cannot be called back once it is sent.
    press(&mut runtime, Key::Escape);
    assert!(runtime.find("keep-project").is_none());
    assert!(runtime.find("project-question").is_some());
    let number = asked(&runtime, "projects.mutate")
        .pop()
        .expect("a command")
        .0;
    let silent = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The server did not answer.".to_owned(),
    };
    reply(&mut runtime, number, Err(silent));
    let why = "No answer; the project may have been removed";
    assert!(
        said(&runtime).iter().any(|one| one == why),
        "{:?}",
        said(&runtime)
    );

    runtime.click("remove-project");
    settle(&mut runtime);
    wait();
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    settle(&mut runtime);
    answer(&mut runtime, "projects.mutate", json!({}));
    assert!(runtime.find("project-dialog").is_none());
    // The open thread went with its project: one of another is open.
    assert_eq!(open_project(&runtime), Some("Harbour map"));
}

/// A second account of the same agent, which the server has as a provider of its own.
fn second_account(home: &Home) {
    let path = home.path().join("base/userdata/settings.json");
    let written = std::fs::read_to_string(&path).expect("the settings");
    let mut settings: Value = serde_json::from_str(&written).expect("json");
    let mut work = settings["providerInstances"]["claudeAgent"].clone();
    work["displayName"] = "Work".into();
    settings["providerInstances"]["claude_work"] = work;
    std::fs::write(&path, settings.to_string()).expect("the settings");
}

#[test]
fn a_real_server_hands_a_thread_over_to_another_providers_model() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    second_account(&home);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(crate::FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "the models of both", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            main.thread().is_some() && main.catalog().provider("claude_work").is_some()
        })
    });
    // A first turn, so that there is something to hand over.
    writing(&mut runtime, "hello");
    press(&mut runtime, Key::Enter);
    let answers = |runtime: &Runtime<App>| {
        let thread = runtime.state.main().and_then(|main| main.thread());
        thread.map_or(0, |thread| {
            let items = thread.items.iter();
            items
                .filter(|item| {
                    matches!(
                        item.kind,
                        Kind::Assistant {
                            streaming: false,
                            ..
                        }
                    )
                })
                .count()
        })
    };
    let at_rest = |runtime: &Runtime<App>| {
        let main = runtime.state.main();
        main.is_some_and(|main| !main.is_running())
    };
    until(&mut runtime, "the first answer", |runtime| {
        answers(runtime) == 1 && at_rest(runtime)
    });

    runtime.click("model");
    until(&mut runtime, "the other account", |runtime| {
        runtime.find("models-tab:claude_work").is_some()
    });
    runtime.click("models-tab:claude_work");
    until(&mut runtime, "the other account's models", |runtime| {
        runtime
            .find("model:claude_work:claude-sonnet-5-5")
            .is_some()
    });
    runtime.click("model:claude_work:claude-sonnet-5-5");
    settle(&mut runtime);
    writing(&mut runtime, "again");
    press(&mut runtime, Key::Enter);
    until(&mut runtime, "the answer of the other account", |runtime| {
        let main = runtime.state.main();
        if let Some(notice) = main.and_then(|main| main.notice.as_ref()) {
            panic!("{notice}");
        }
        if let Some(said) = main.and_then(|main| main.notices_said().into_iter().next()) {
            panic!("{said:?}");
        }
        let handed = main.and_then(|main| main.thread_row());
        answers(runtime) == 2
            && handed.is_some_and(|row| row.selection.instance_id == "claude_work")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_model_of_another_provider_goes_with_the_next_message_in_a_mode_it_takes() {
    let mut runtime = scene("models");
    runtime.update(|app, _| {
        let Some(main) = app.main_mut() else {
            return;
        };
        let mut catalog = (*main.view.catalog).clone();
        for provider in &mut catalog.providers {
            if provider.instance == "codex" {
                provider.modes = vec!["approval-required"];
            }
        }
        main.view.catalog = catalog.into();
    });
    settle(&mut runtime);
    runtime.click("models-tab:codex");
    settle(&mut runtime);
    runtime.click("model:codex:claude-sonnet-5-5");
    settle(&mut runtime);
    // The thread has full access, which this provider does not take.
    assert_eq!(main_of(&runtime).access(), Some("approval-required"));
    writing(&mut runtime, "Go on");
    press(&mut runtime, Key::Enter);
    let Some(Action::Send { message, .. }) = actions(&runtime).last() else {
        panic!("{:?}", actions(&runtime).last());
    };
    assert_eq!(message.access, Some("approval-required"));
    let model = message.model.as_ref().expect("a model");
    assert_eq!(model["instanceId"], "codex");
    assert_eq!(model["model"], "claude-sonnet-5-5");
}

#[test]
fn a_double_click_on_remove_does_not_answer_the_question() {
    let mut runtime = tall_field();
    // A project without a listed thread, whose question is the shortest.
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            let mut shell = (*main.view.shell).clone();
            shell.threads.retain(|row| row.project_id != "p2");
            main.view.shell = shell.into();
        }
    });
    settle(&mut runtime);
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("manage:p2");
    settle(&mut runtime);
    let (x, y) = runtime.find("remove-project").expect("the button");
    for press in 0..2 {
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(&mut runtime);
        assert!(runtime.find("project-question").is_some(), "press {press}");
    }
    assert_eq!(asked(&runtime, "projects.mutate"), []);
    // Nor later: what answers is somewhere else.
    wait();
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(asked(&runtime, "projects.mutate"), []);
    assert!(runtime.find("project-question").is_some());
}

#[test]
fn a_removal_that_is_not_answered_can_be_put_out_of_the_way() {
    let mut runtime = project_page();
    runtime.click("remove-project");
    settle(&mut runtime);
    wait();
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    settle(&mut runtime);
    runtime.click("hide-project");
    settle(&mut runtime);
    assert!(runtime.find("project-dialog").is_none());
    let number = asked(&runtime, "projects.mutate")
        .pop()
        .expect("a command")
        .0;
    let refused = Refusal {
        tag: "ProjectMutationError".to_owned(),
        text: "There are new threads.".to_owned(),
    };
    reply(&mut runtime, number, Err(refused));
    let said = toasted(&runtime);
    assert!(said.is_some_and(|(title, _)| title.ends_with("There are new threads.")));
}

#[test]
fn a_removal_without_a_connection_says_that_nothing_was_done() {
    let mut runtime = project_page();
    runtime.click("remove-project");
    settle(&mut runtime);
    wait();
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    settle(&mut runtime);
    let number = asked(&runtime, "projects.mutate")
        .pop()
        .expect("a command")
        .0;
    let offline = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: NOT_CONNECTED.to_owned(),
    };
    reply(&mut runtime, number, Err(offline));
    let why = "Not connected; the project was not removed";
    assert!(
        said(&runtime).iter().any(|one| one == why),
        "{:?}",
        said(&runtime)
    );
}

#[test]
fn a_project_that_is_being_cloned_says_so_and_takes_no_message() {
    let mut runtime = timed_scene("clone");
    assert!(runtime.find("clone-banner").is_some());
    runtime.click("message");
    type_in(&mut runtime, "Light the lamp");
    press(&mut runtime, Key::Enter);
    assert_eq!(main_of(&runtime).draft.text, "Light the lamp");
    let before = actions(&runtime).len();
    runtime.click("send");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), before);

    crate::stands(&mut runtime);
    runtime.click("cancel-clone");
    settle(&mut runtime);
    let project = main_of(&runtime)
        .thread_row()
        .expect("open")
        .project_id
        .clone();
    let (number, payload) = asked(&runtime, "projectClone.cancel")
        .pop()
        .expect("a call");
    assert_eq!(payload, json!({ "projectId": project }));
    let refused = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "No clone runs.".to_owned(),
    };
    reply(&mut runtime, number, Err(refused));
    let said = toasted(&runtime);
    assert_eq!(said, toast("Failed to cancel clone", "No clone runs."));

    // Done: the banner goes and the message can be sent.
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.cloned(&[json!([])]);
        }
    });
    settle(&mut runtime);
    assert!(runtime.find("clone-banner").is_none());
    runtime.click("message");
    press(&mut runtime, Key::Enter);
    // The thread makes a worktree: the project's commands are read before that.
    let (number, _) = asked(&runtime, "workspace.layoutCommands")
        .pop()
        .expect("the read");
    reply(&mut runtime, number, Ok(json!({ "commands": [] })));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).draft.text, "");
}

#[test]
fn a_clone_that_failed_is_tried_again_or_its_project_removed() {
    let mut runtime = timed_scene("clone-failed");
    let project = main_of(&runtime)
        .thread_row()
        .expect("open")
        .project_id
        .clone();
    crate::stands(&mut runtime);
    runtime.click("retry-clone");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projectClone.retry").pop().expect("a call");
    assert_eq!(payload, json!({ "projectId": project }));

    // Through the question there is for any project.
    crate::stands(&mut runtime);
    runtime.click("remove-clone");
    settle(&mut runtime);
    assert!(runtime.find("project-question").is_some());
    wait();
    wait_out_a_double_click(&mut runtime);
    runtime.click("confirm-remove");
    settle(&mut runtime);
    let (_, payload) = asked(&runtime, "projects.mutate").pop().expect("a command");
    assert_eq!(payload["projectId"], project.as_str());
}

#[test]
fn a_real_server_says_why_a_clone_failed() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let theirs = home.path().join("home");
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&theirs);
    let host = host_with(store, talia_native::clock);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(crate::FRAME);
    runtime.click("link");
    crate::enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    // A repository that is not there.
    runtime.click("project-list");
    settle(&mut runtime);
    runtime.click("scope-option-add");
    settle(&mut runtime);
    runtime.click("source-url");
    settle(&mut runtime);
    let nowhere = home.path().join("nowhere");
    type_in(&mut runtime, nowhere.to_str().expect("a path"));
    press(&mut runtime, Key::Enter);
    press(&mut runtime, Key::Enter);
    let failed = |runtime: &Runtime<App>| {
        let clone = main_of(runtime).open_clone();
        clone.is_some_and(|clone| clone.phase == Phase::Failed && clone.error.is_some())
    };
    until(&mut runtime, "the failure", failed);
    settle(&mut runtime);
    assert!(runtime.find("clone-banner").is_some());

    // It can be tried again once the repository is there.
    for arguments in [
        &["init", "--quiet"][..],
        &[
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@b",
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "one",
        ],
    ] {
        std::fs::create_dir_all(&nowhere).expect("a folder");
        let done = std::process::Command::new("git")
            .args(arguments)
            .current_dir(&nowhere)
            .status()
            .expect("git");
        assert!(done.success());
    }
    crate::stands(&mut runtime);
    runtime.click("retry-clone");
    until(&mut runtime, "the second try", |runtime| {
        main_of(runtime).open_clone().is_none() && runtime.find("clone-banner").is_none()
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn the_folder_to_add_is_sent_with_the_keys_of_this_machine() {
    let mut runtime = adding("source-folder");
    folders(&mut runtime, "~/", &["notes", "work"]);
    press(&mut runtime, Key::Down);
    let keys = if cfg!(target_os = "macos") {
        "Command Enter"
    } else {
        "Ctrl Enter"
    };
    let elements = runtime.elements();
    assert!(
        elements
            .iter()
            .any(|one| one.label.as_deref() == Some(keys))
    );
}

/// The list of one thread is not made again from the words of another.
#[test]
fn an_answer_after_another_thread_was_opened_opens_no_list_there() {
    let mut runtime = scene("tools");
    let here = main_of(&runtime).thread_id().expect("a thread").to_owned();
    let go = |runtime: &mut Runtime<App>, thread: &str| {
        runtime.update(|app, _| app.main_mut().expect("main").open_thread(thread));
        settle(runtime);
    };
    // The end of `@` is inside this letter.
    go(&mut runtime, "t4");
    writing(&mut runtime, "é");
    go(&mut runtime, &here);
    writing(&mut runtime, "@");
    let number = asked(&runtime, "projects.searchEntries")
        .last()
        .expect("a search")
        .0;
    go(&mut runtime, "t4");
    assert_eq!(draft(&runtime), "é");
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            let answer = Ok(json!({"entries": [{"path": "src/a.rs", "kind": "file"}]}));
            main.heard(Event::Answered { number, answer });
        }
    });
    settle(&mut runtime);
    assert!(runtime.find("suggestions").is_none());
}

/// Whether the row is inside what the list shows of itself.
fn in_sight(runtime: &Runtime<App>, row: &str) -> bool {
    let elements = runtime.elements();
    let of = |wanted: &dyn Fn(&str) -> bool| {
        let mut found = elements.iter();
        found.find(|one| one.key.as_deref().is_some_and(wanted))
    };
    let list = of(&|key| key.starts_with("suggestions-list")).expect("the list");
    let row = of(&|key| key == row).expect("the row");
    let ([_, top, _, high], [_, y, _, h]) = (list.rect, row.rect);
    y >= top - 0.5 && y + h <= top + high + 0.5
}

#[test]
fn the_arrows_keep_the_chosen_row_in_sight() {
    let mut runtime = scene("tools");
    writing(&mut runtime, "@zz");
    let paths: Vec<String> = (0..20).map(|at| format!("zz/{at}.rs")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    found(&mut runtime, &paths);
    found(&mut runtime, &paths);
    let row = |at: usize| format!("suggestion:path:zz/{at}.rs");
    assert!(in_sight(&runtime, &row(0)) && !in_sight(&runtime, &row(19)));
    press(&mut runtime, Key::Up);
    assert!(in_sight(&runtime, &row(19)));
    for at in 0..20 {
        press(&mut runtime, Key::Down);
        assert!(in_sight(&runtime, &row(at)), "row {at}");
    }
    // Other words begin at the top.
    type_in(&mut runtime, "/");
    found(&mut runtime, &paths);
    assert!(in_sight(&runtime, &row(0)));
}
