//! Threads of another server as context: named with `@`, or dragged onto the message field. Two
//! made-up servers: the message's, shown, and "Far", which this app is connected to.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::{SIZE, scenes};
use talia_native_client::attached::{File, Source};
use talia_native_client::{Action, Event};

use crate::mcp_sign_in::{heard, on_screen, sent};
use crate::{scene_in, settle};

const NAMES: &str = "peerLinks.names";

/// Both servers show the same made-up threads. `links` says whether the message's server offers
/// links to other machines.
fn two_machines(links: bool) -> Runtime<App> {
    // Tall enough that both servers' rows are in the list.
    let mut runtime = scene_in("tools", (SIZE.0, SIZE.1 * 2.0), || scenes::NOW);
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "tools")
            .expect("the scene");
        fill(app);
        let main = app.main_mut().expect("the message's server");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["peerLinks"] = json!(links);
        main.set_config(&config);
    });
    settle(&mut runtime);
    runtime
}

fn linked(runtime: &mut Runtime<App>, machines: Value) {
    heard(runtime, NAMES, Ok(json!({ "links": machines })));
}

fn far_linked() -> Value {
    json!([{"environmentId": "env-far", "label": "Far"}])
}

/// Drags the row of `thread` of "Far" onto the message field.
fn drop_far(runtime: &mut Runtime<App>, thread: &str) {
    let card = format!("{thread}/card");
    let elements = runtime.elements();
    let rows: Vec<(String, [f32; 4])> = { elements.iter() }
        .filter(|one| one.path.ends_with(&card))
        .map(|one| (one.path.to_string(), one.rect))
        .collect();
    let [x, y, w, h] = { rows.iter() }
        .find(|(path, _)| path.contains("env-far"))
        .unwrap_or_else(|| panic!("the row of the other server among {rows:?}"))
        .1;
    let into = elements
        .iter()
        .find(|one| one.key.as_deref() == Some("composer"));
    let [left, top, wide, high] = into.expect("the message field").rect;
    let to = (left + wide / 2.0, top + high / 2.0);
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x + w / 2.0 + 20.0, y + h / 2.0);
    runtime.frame(crate::FRAME);
    runtime.pointer_move(to.0, to.1);
    settle(runtime);
    runtime.pointer_up(to.0, to.1);
    settle(runtime);
}

/// What "Far" was asked to give, by its number and path.
fn asked_of_far(runtime: &mut Runtime<App>) -> Vec<(u64, String)> {
    let far = runtime.state.scripted_aside("env-far").expect("Far");
    let Server::Scripted(actions) = &far.server else {
        panic!("a scripted server");
    };
    let fetches = actions.iter().filter_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::Own(path),
            ..
        } if path.ends_with("/transcript") => Some((*number, path.clone())),
        _ => None,
    });
    fetches.collect()
}

fn far_gives(runtime: &mut Runtime<App>, number: u64, thread: &str) {
    let answer = json!({"threadId": thread, "title": "Tide tables?", "items": [],
        "updatedAt": "2026-03-04T05:06:07.089Z"});
    runtime.update(move |app, _| {
        let far = app.scripted_aside("env-far").expect("Far");
        let file = Ok(File {
            bytes: answer.to_string().into_bytes().into(),
            decoded: None,
        });
        far.heard(Event::Fetched { number, file });
    });
    settle(runtime);
}

/// The thread records of the message as it was sent.
fn sent_threads(runtime: &mut Runtime<App>) -> Vec<(String, String)> {
    runtime.update(|app, tx| app.main_mut().expect("the screen").send(tx));
    settle(runtime);
    let main = runtime.state.main().expect("the screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let message = actions.iter().rev().find_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    });
    let records = message.expect("a message").context.expect("a context")["records"].clone();
    let said = |record: &Value, name: &str| record[name].as_str().unwrap_or_default().to_owned();
    let records = records.as_array().expect("records");
    let threads = records.iter().filter(|record| record["kind"] == "thread");
    threads
        .map(|record| (said(record, "environmentId"), said(record, "threadId")))
        .collect()
}

#[test]
fn a_thread_of_a_linked_machine_is_offered_under_its_name_and_goes_with_it() {
    let mut runtime = two_machines(true);
    runtime.click("message");
    for letter in "After @Lamp".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(runtime.find("suggestion:thread:env-far:t4").is_none());
    linked(&mut runtime, far_linked());
    assert!(on_screen(&runtime, "Far"));
    runtime.click("suggestion:thread:env-far:t4");
    settle(&mut runtime);
    let words = runtime.state.main().expect("the screen").draft_words();
    assert!(words.contains("/thread/thread_t4)"), "{words}");
    assert_eq!(
        sent_threads(&mut runtime),
        [("env-far".into(), "t4".into())]
    );
}

#[test]
fn a_dropped_thread_of_a_linked_machine_goes_as_a_chip() {
    let mut runtime = two_machines(true);
    drop_far(&mut runtime, "t5");
    assert_eq!(sent(&runtime, NAMES).len(), 1);
    linked(&mut runtime, far_linked());
    assert_eq!(asked_of_far(&mut runtime), []);
    let words = runtime.state.main().expect("the screen").draft_words();
    assert!(words.contains("/thread/thread_t5)"), "{words}");
    assert_eq!(
        sent_threads(&mut runtime),
        [("env-far".into(), "t5".into())]
    );
}

#[test]
fn a_dropped_thread_of_a_machine_without_a_link_is_fetched_and_goes_as_a_file() {
    let mut runtime = two_machines(false);
    drop_far(&mut runtime, "t5");
    assert!(on_screen(&runtime, "Loading thread context…"));
    let asked = asked_of_far(&mut runtime);
    let [(number, path)] = asked.as_slice() else {
        panic!("one request: {asked:?}");
    };
    assert_eq!(path, "/api/orchestration/threads/t5/transcript");
    far_gives(&mut runtime, *number, "t5");
    assert!(!on_screen(&runtime, "Loading thread context…"));
    let main = runtime.state.main().expect("the screen");
    let names: Vec<&str> = main.files().iter().map(|file| file.name.as_str()).collect();
    assert_eq!(names.len(), 1, "{names:?}");
    let name = names[0];
    assert!(name.starts_with("Tide tables_-"), "{name}");
    assert!(name.ends_with(".jsonl"), "{name}");
}

/// The number of the newest request that `which` picks.
fn asked_last(runtime: &Runtime<App>, which: impl Fn(&Action) -> Option<u64>) -> u64 {
    let main = runtime.state.main().expect("the screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions.iter().rev().find_map(which).expect("a request")
}

fn answered(runtime: &mut Runtime<App>, number: u64, answer: Value) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    });
    settle(runtime);
}

#[test]
fn a_message_sent_while_a_dropped_thread_is_read_goes_with_it() {
    let messages = |runtime: &Runtime<App>| -> Vec<usize> {
        let main = runtime.state.main().expect("the screen");
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let sent = actions.iter().filter_map(|action| match action {
            Action::Send { message, .. } => Some(message.files.len()),
            _ => None,
        });
        sent.collect()
    };
    let mut runtime = two_machines(false);
    drop_far(&mut runtime, "t5");
    runtime.click("message");
    for letter in "here".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("held-send").is_some());
    assert!(messages(&runtime).is_empty());

    let number = asked_of_far(&mut runtime)[0].0;
    far_gives(&mut runtime, number, "t5");
    // The file has to go up to the message's server first.
    assert!(runtime.find("held-send").is_some());
    assert!(messages(&runtime).is_empty());
    let ask = asked_last(&runtime, |action| match action {
        Action::Call { number, call } if call.method == "attachments.createUploadUrl" => {
            Some(*number)
        }
        _ => None,
    });
    let address = json!({"attachmentId": "a1", "relativeUrl": "/api/attachments/upload/t.s"});
    answered(&mut runtime, ask, address);
    let upload = asked_last(&runtime, |action| match action {
        Action::Upload { number, .. } => Some(*number),
        _ => None,
    });
    answered(&mut runtime, upload, Value::Null);
    assert_eq!(messages(&runtime), [1]);
    assert!(runtime.find("held-send").is_none());
}

/// The thread that was left open on a server out of sight has no field to see: its row says that
/// words wait in it, as after a start of the app. That of the thread on the screen does not.
#[test]
fn words_in_the_thread_left_open_on_another_server_have_a_pencil() {
    let mut runtime = two_machines(false);
    let pencils = |runtime: &Runtime<App>| -> Vec<String> {
        { runtime.elements().into_iter() }
            .filter(|one| one.path.ends_with("/unsent"))
            .map(|one| one.path.to_string())
            .collect()
    };
    let before = pencils(&runtime);
    let mut open = String::new();
    runtime.update(|app, _| {
        let shown = app.main_mut().expect("the message's server");
        shown.draft.replace_text("Seen in the field");
        let far = app.scripted_aside("env-far").expect("Far");
        far.draft.replace_text("Ask about the fog signal");
        open = far.thread_id().expect("an open thread").to_owned();
    });
    settle(&mut runtime);
    let mut new = pencils(&runtime);
    new.retain(|path| !before.contains(path));
    assert!(!new.is_empty(), "no pencil");
    let is_far = |path: &String| path.contains("env-far") && path.contains(&open);
    assert!(new.iter().all(is_far), "{new:?}");
}
