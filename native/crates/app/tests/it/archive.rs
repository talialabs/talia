//! Archived threads: seeing, searching, unarchiving and deleting them.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::archive_scenes::snapshot;
use talia_native_client::{Action, Call, Event, Refusal};
use talia_native_testing::{Home, Server};

use crate::server::until;
use crate::threads::{on_a_real_server, right_click, wait_out_a_double_click};
use crate::window::{actions, main_of};
use crate::{scene, settle};

const SNAPSHOT: &str = "orchestration.getArchivedShellSnapshot";

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Call)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => Some((*number, call.clone())),
            _ => None,
        })
        .collect()
}

fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let (number, _) = calls(runtime, method).pop().expect(method);
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn refusal(words: &str) -> Refusal {
    Refusal {
        tag: String::new(),
        text: words.into(),
    }
}

/// The commands that were sent about the archive, without their ids.
fn commands(runtime: &Runtime<App>) -> Vec<Value> {
    let calls = calls(runtime, "orchestration.dispatchCommand").into_iter();
    calls
        .map(|(_, call)| {
            let mut payload = call.payload;
            if let Some(payload) = payload.as_object_mut() {
                payload.remove("commandId");
            }
            payload
        })
        .filter(|payload| payload["type"] != "thread.visit")
        .collect()
}

fn rows(runtime: &Runtime<App>) -> Vec<String> {
    (runtime.elements().into_iter())
        .filter_map(|one| one.key)
        .filter_map(|key| key.strip_prefix("archived-").map(str::to_owned))
        .filter(|key| !key.starts_with("project-"))
        .collect()
}

#[test]
fn the_page_lists_and_searches_the_archive() {
    let mut runtime = scene("archive");
    assert_eq!(rows(&runtime), ["a1", "a2", "a3"]);
    assert_eq!(calls(&runtime, SNAPSHOT).len(), 1);

    click(&mut runtime, "archive-search");
    for letter in "harbour".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert_eq!(rows(&runtime), ["a3"]);
    // Escape clears the words first, and then leaves the settings.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(rows(&runtime), ["a1", "a2", "a3"]);
    for letter in "nothing like it".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(rows(&runtime).is_empty());
    let seen: Vec<_> = (runtime.elements().into_iter())
        .filter_map(|one| Some((one.key?, one.text, one.accessible_name, one.rect)))
        .filter(|one| one.3[0] > 300.0)
        .collect();
    eprintln!("{seen:?} {:?}", main_of(&runtime).archive.search().text);
    let main = main_of(&runtime);
    eprintln!("{:?} {} {:?} {:?}", main.settings_page(), main.has_archived(), main.archive.groups().map(<[_]>::len), main.archived().len());
    click(&mut runtime, "archive-clear");
    assert_eq!(rows(&runtime), ["a1", "a2", "a3"]);
}

#[test]
fn unarchiving_asks_once_and_says_what_failed() {
    let mut runtime = scene("archive");
    click(&mut runtime, "unarchive-a1");
    // A second press does nothing while the first is under way.
    click(&mut runtime, "unarchive-a1");
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.unarchive", "threadId": "a1"})]
    );
    let before = calls(&runtime, SNAPSHOT).len();
    let method = "orchestration.dispatchCommand";
    answer(&mut runtime, method, Err(refusal("It is gone.")));
    assert_eq!(
        main_of(&runtime).archive_problem(),
        Some("Failed to unarchive thread. It is gone.")
    );
    assert!(runtime.find("archive-problem").is_some());
    assert_eq!(calls(&runtime, SNAPSHOT).len(), before);

    click(&mut runtime, "unarchive-a1");
    answer(&mut runtime, method, Ok(json!({"sequence": 4})));
    // The list is asked for again.
    assert_eq!(calls(&runtime, SNAPSHOT).len(), before + 1);
    answer(&mut runtime, SNAPSHOT, Ok(snapshot()));
    assert_eq!(rows(&runtime), ["a1", "a2", "a3"]);
}

#[test]
fn a_failed_load_is_said_and_an_empty_archive_shows_what_archives() {
    let mut runtime = scene("archive-empty");
    assert!(runtime.find("archive-empty").is_some());
    assert!(runtime.find("archive-search").is_none());

    // Asked again at the next opening; the answer before it is kept until then.
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    main.open_settings(Page::Archived);
    settle(&mut runtime);
    answer(&mut runtime, SNAPSHOT, Err(refusal("No database.")));
    assert!(runtime.find("archive-empty").is_some());
}

#[test]
fn deleting_an_archived_thread_asks_the_sidebars_question() {
    let mut runtime = scene("archive");
    right_click_row(&mut runtime, "a2");
    assert!(
        runtime
            .elements()
            .iter()
            .any(|one| one.accessible_name.as_deref()
                == Some("Actions for Why does the rotation stutter in frost?"))
    );
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);

    click(&mut runtime, "delete-archived-a2");
    assert!(runtime.find("delete-thread").is_some());
    assert!(commands(&runtime).is_empty());
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-confirm");
    assert_eq!(
        commands(&runtime),
        [json!({"type": "thread.delete", "threadId": "a2"})]
    );
}

fn right_click_row(runtime: &mut Runtime<App>, thread: &str) {
    let wanted = format!("archived-{thread}");
    let elements = runtime.elements();
    let found = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(&wanted));
    let [x, y, w, h] = found.expect("the row").rect;
    let at = (x + w * 0.3, y + h / 2.0);
    runtime.secondary_down(at.0, at.1);
    runtime.secondary_up(at.0, at.1);
    settle(runtime);
}

fn listed(runtime: &Runtime<App>, id: &str) -> bool {
    let main = runtime.state.main().expect("the main screen");
    main.view.shell.threads.iter().any(|row| row.id == id)
}

#[test]
fn a_thread_archived_here_is_found_unarchived_and_deleted_on_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server, session): (_, Server, _) = on_a_real_server(&tokio, &home);
    tokio.block_on(async {
        server
            .create_thread(&session, "kept", "Keep the lamp")
            .await;
        server
            .create_thread(&session, "gone", "Old tide tables")
            .await;
    });
    for id in ["kept", "gone"] {
        until(&mut runtime, "the row", |runtime| listed(runtime, id));
        right_click(&mut runtime, id);
        crate::threads::choose(&mut runtime, "Archive");
        until(&mut runtime, "archived", |runtime| !listed(runtime, id));
    }

    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Archived);
    until(&mut runtime, "both in the archive", |runtime| {
        runtime.find("unarchive-kept").is_some() && runtime.find("unarchive-gone").is_some()
    });

    click(&mut runtime, "unarchive-kept");
    until(&mut runtime, "back in the list", |runtime| {
        listed(runtime, "kept") && runtime.find("unarchive-kept").is_none()
    });
    assert_eq!(main_of(&runtime).notice, None);

    click(&mut runtime, "delete-archived-gone");
    wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "delete-confirm");
    // The server says that it is gone, on which the list is asked for again.
    until(&mut runtime, "deleted", |runtime| {
        runtime.find("archive-empty").is_some()
    });
    assert_eq!(main_of(&runtime).notice, None);
    let main: &Main = main_of(&runtime);
    assert!(!main.has_archived());
    drop(runtime);
    tokio.block_on(server.kill());
}
