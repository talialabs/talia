//! A message that was sent, on the screen before the server answers. The server here answers only
//! when the test says so.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::conversation::Loaded;
use talia_native::app::{self, App, Main};
use talia_native::viewer_scenes::serve;
use talia_native_client::alerts::Facts;
use talia_native_client::connection;
use talia_native_client::devices::component;
use talia_native_client::forks::Origins;
use talia_native_client::send::{Outgoing, Picture};
use talia_native_client::thread::{
    Item, Joins, Kind, Queued, RunStatus, RunTimes, Status, Steer, ThreadView,
};
use talia_native_client::timeline::Row;
use talia_native_client::turns::resume::Usage;
use talia_native_client::{Action, Event, Refusal};

use crate::attached_words::told;
use crate::forks::side_faults::{self, ASIDE, item, side_scene};
use crate::send_flow::run_begins;
use crate::window::{actions, main_of, stops_of, toast, toasted};
use crate::{beside, enter, goes_on, later, scene, scene_timed, settle};

fn command(key: Key) -> KeyEvent {
    let mut event = KeyEvent::from(key);
    event.mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::NONE
    };
    event
}

/// "Follow-up behavior", whether the key that does the other is pressed, and whether the message is
/// queued then.
pub(crate) const WAYS: [(&str, bool, bool); 4] = [
    ("steer", false, false),
    ("steer", true, true),
    ("queue", false, true),
    ("queue", true, false),
];

/// Return, or the key that sends the `other` way.
pub(crate) fn return_key(other: bool) -> KeyEvent {
    if other {
        command(Key::Enter)
    } else {
        KeyEvent::from(Key::Enter)
    }
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("message");
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Writes `words` and presses Return.
fn send(runtime: &mut Runtime<App>, words: &str) -> Outgoing {
    write(runtime, words);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
    let sent = sent(runtime).pop().expect("a send");
    assert_eq!(sent.1.text, words);
    sent.1
}

fn sent(runtime: &Runtime<App>) -> Vec<(String, Outgoing)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { thread, message } => Some((thread.clone(), message.clone())),
        _ => None,
    });
    sent.collect()
}

fn hear(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(|app, _| app.main_mut().expect("paired").heard(event));
    settle(runtime);
}

fn not_sent(runtime: &mut Runtime<App>, thread: &str, message: Outgoing, maybe_arrived: bool) {
    hear(
        runtime,
        Event::NotSent {
            thread: thread.to_owned(),
            message,
            reason: "The connection broke.".to_owned(),
            maybe_arrived,
        },
    );
}

fn accepted(runtime: &mut Runtime<App>, thread: &str, message: &Outgoing, sequence: i64) {
    hear(
        runtime,
        Event::Sent {
            thread: thread.to_owned(),
            message: message.clone(),
            sequence,
        },
    );
}

/// The user's messages of the conversation that have a message id: each row's own id and words.
fn said(main: &Main) -> Vec<(String, String)> {
    let said = main.rows.iter().filter_map(|entry| match &entry.row {
        Row::Item(item) => match &item.kind {
            Kind::User { text, .. } if item.message.is_some() => {
                Some((item.id.clone(), text.clone()))
            }
            _ => None,
        },
        _ => None,
    });
    said.collect()
}

fn words(runtime: &Runtime<App>) -> Vec<String> {
    said(main_of(runtime))
        .into_iter()
        .map(|one| one.1)
        .collect()
}

fn ours(runtime: &Runtime<App>, id: &str) -> Option<Arc<Item>> {
    let rows = main_of(runtime).rows.iter();
    let mut items = rows.filter_map(|entry| match &entry.row {
        Row::Item(item) if item.message.as_deref() == Some(id) => Some(Arc::clone(item)),
        _ => None,
    });
    items.next()
}

/// The server says something else about the thread it shows.
fn server_says(runtime: &mut Runtime<App>, say: impl FnOnce(&mut ThreadView)) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        say(&mut thread);
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The server's own row of a message, under an id of its own.
pub(crate) fn row_of(view: &mut ThreadView, id: &str, message: &Outgoing) {
    let kind = Kind::User {
        steer: None,
        text: message.text.clone(),
        attachments: Vec::new(),
        context: Value::Null,
        retried: false,
        author: Default::default(),
        fresh: false,
        script: None,
        switch: None,
    };
    let mut items = view.items.to_vec();
    items.push(Arc::new(Item {
        id: id.to_owned(),
        run: None,
        status: Status::Done,
        ending: None,
        started: None,
        completed: None,
        kind,
        message: Some(message.id.clone()),
    }));
    view.items = items.into();
}

fn pair(id: &str, words: &str) -> (String, String) {
    (id.to_owned(), words.to_owned())
}

/// Our own row of it has the name that the server gives it.
fn mine(message: &Outgoing, words: &str) -> (String, String) {
    pair(&row_id(message), words)
}

fn row_id(message: &Outgoing) -> String {
    format!("turn-item:message:{}", component(&message.id))
}

/// The messages on their way have been so for half a second.
fn takes_long(runtime: &mut Runtime<App>) {
    for _ in 0..2 {
        runtime.update(|app, tx| {
            app::poll(app, 0.0, tx);
        });
        later(0.5);
    }
    settle(runtime);
}

fn open(runtime: &mut Runtime<App>, thread: &str) {
    runtime.update(|app, _| app.main_mut().expect("paired").open_thread(thread));
    settle(runtime);
}

fn png() -> Picture {
    Picture::new("pasted.png", b"\x89PNG\r\n\x1a\n".to_vec()).expect("a picture")
}

/// The element under a key, with its place and name.
fn keyed(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    (runtime.elements().into_iter())
        .find(|one| one.key.as_deref() == Some(key) && !one.exiting)
        .expect("an element under the key")
}

#[test]
fn a_sent_message_stands_at_once_and_the_servers_row_takes_its_place() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    assert!(!message.id.is_empty());
    assert_eq!(said(main_of(&runtime)), [mine(&message, "Light the lamp")]);
    // The server has it, and has not yet told of it: it stays.
    accepted(&mut runtime, "t1", &message, 7);
    assert_eq!(said(main_of(&runtime)), [mine(&message, "Light the lamp")]);
    server_says(&mut runtime, |view| row_of(view, "theirs", &message));
    assert_eq!(said(main_of(&runtime)), [pair("theirs", "Light the lamp")]);
}

#[test]
fn a_message_on_its_way_has_three_dots_and_stays_where_it_is_as_they_go() {
    let mut runtime = scene_timed("tools", goes_on);
    let message = send(&mut runtime, "Light the lamp");
    assert!(runtime.find("pending").is_none());
    takes_long(&mut runtime);
    let bubble = |runtime: &Runtime<App>| {
        let bubbles = (runtime.elements().into_iter())
            .filter(|one| one.key.as_deref() == Some("bubble") && !one.exiting);
        bubbles
            .map(|one| one.rect)
            .max_by(|a, b| a[1].total_cmp(&b[1]))
            .expect("a bubble")
    };
    let dots = keyed(&runtime, "pending");
    assert_eq!(dots.label.as_deref(), Some("Sending message"));
    let was = bubble(&runtime);
    server_says(&mut runtime, |view| row_of(view, "theirs", &message));
    assert!(runtime.find("pending").is_none());
    let is = bubble(&runtime);
    assert_eq!([is[0], is[2], is[3]], [was[0], was[2], was[3]]);
}

#[test]
fn the_servers_row_may_come_before_its_answer() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    server_says(&mut runtime, |view| row_of(view, "theirs", &message));
    assert_eq!(said(main_of(&runtime)), [pair("theirs", "Light the lamp")]);
    accepted(&mut runtime, "t1", &message, 7);
    assert_eq!(said(main_of(&runtime)), [pair("theirs", "Light the lamp")]);
}

#[test]
fn a_message_the_server_never_lists_goes_once_it_was_read_that_far() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    accepted(&mut runtime, "t1", &message, 7);
    server_says(&mut runtime, |view| {
        Arc::make_mut(&mut view.rewind).sequence = 7;
    });
    assert_eq!(words(&runtime), Vec::<String>::new());
}

/// The server has read it, and while the turn before stores its checkpoint it lists it neither as
/// a row nor in the queue.
#[test]
fn a_message_whose_turn_is_about_to_start_stays() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    accepted(&mut runtime, "t1", &message, 7);
    let id = message.id.clone();
    server_says(&mut runtime, |view| {
        let facts = Arc::make_mut(&mut view.rewind);
        facts.sequence = 7;
        facts.starting_messages = vec![id];
    });
    assert_eq!(said(main_of(&runtime)), [mine(&message, "Light the lamp")]);
    server_says(&mut runtime, |view| {
        Arc::make_mut(&mut view.rewind).starting_messages.clear();
        row_of(view, "theirs", &message);
    });
    assert_eq!(said(main_of(&runtime)), [pair("theirs", "Light the lamp")]);
}

/// One that was to wait and whose turn starts at once waits for nobody.
#[test]
fn a_queued_message_whose_turn_is_about_to_start_stands_in_the_conversation() {
    let mut runtime = scene("streaming");
    write(&mut runtime, "Later");
    runtime.key(command(Key::Enter));
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("a send").1;
    accepted(&mut runtime, "t1", &message, 7);
    assert!(ours(&runtime, &message.id).is_none());
    let id = message.id.clone();
    server_says(&mut runtime, |view| {
        view.queued = Arc::default();
        let facts = Arc::make_mut(&mut view.rewind);
        facts.sequence = 7;
        facts.starting_messages = vec![id];
    });
    assert!(ours(&runtime, &message.id).is_some());
    assert!(runtime.find("queue-rows").is_none());
}

#[test]
fn a_refused_message_goes_and_the_field_has_its_words_pictures_and_files_again() {
    let mut runtime = scene("tools");
    runtime.state.clipboard = || Some(png());
    runtime.click("message");
    runtime.key(command(Key::Text("v".into())));
    settle(&mut runtime);
    write(&mut runtime, "See @src/lamp.rs ");
    runtime.click("send");
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("a send").1;
    let row = ours(&runtime, &message.id).expect("its row");
    let Kind::User {
        text, attachments, ..
    } = &row.kind
    else {
        panic!("not a message");
    };
    assert_eq!(*text, message.text);
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0]["type"], "image");
    assert!(main_of(&runtime).pictures().is_empty());

    not_sent(&mut runtime, "t1", message.clone(), false);
    assert!(ours(&runtime, &message.id).is_none());
    let main = main_of(&runtime);
    assert_eq!(main.draft_words(), message.text);
    assert_eq!(main.pictures().len(), 1);
    // Nothing is sent by itself.
    assert_eq!(sent(&runtime).len(), 1);
}

#[test]
fn a_connection_cut_while_sending_sends_nothing_twice() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    not_sent(&mut runtime, "t1", message.clone(), true);
    assert!(ours(&runtime, &message.id).is_none());
    assert_eq!(main_of(&runtime).draft_words(), "Light the lamp");
    // The connection is back and the server did get it: one row, and nothing went again.
    server_says(&mut runtime, |view| row_of(view, "theirs", &message));
    assert_eq!(said(main_of(&runtime)), [pair("theirs", "Light the lamp")]);
    assert_eq!(sent(&runtime).len(), 1);
}

/// What the field holds: its words and how many pictures.
fn field(runtime: &Runtime<App>) -> (String, usize) {
    let main = main_of(runtime);
    (main.draft_words(), main.pictures().len())
}

/// Types at the caret, which stands where the words that came back end.
fn add(runtime: &mut Runtime<App>, words: &str) {
    runtime.update(|app, _| app.main_mut().expect("paired").draft.insert(words));
    settle(runtime);
}

fn listed(runtime: &mut Runtime<App>, id: &str, message: &Outgoing) {
    server_says(runtime, |view| row_of(view, id, message));
}

#[test]
fn a_message_that_was_sent_after_all_leaves_the_field() {
    let mut runtime = scene("tools");
    runtime.click("message");
    paste(&mut runtime);
    let message = send(&mut runtime, "Light the lamp");
    not_sent(&mut runtime, "t1", message.clone(), true);
    assert_eq!(field(&runtime), ("Light the lamp".to_owned(), 1));
    assert!(main_of(&runtime).notice.is_some());
    listed(&mut runtime, "theirs", &message);
    assert_eq!(field(&runtime), (String::new(), 0));
    assert_eq!(main_of(&runtime).notice, None);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime).len(), 1);
}

#[test]
fn a_row_that_came_before_the_failure_leaves_the_field_empty() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    listed(&mut runtime, "theirs", &message);
    not_sent(&mut runtime, "t1", message, true);
    assert_eq!(field(&runtime), (String::new(), 0));
    assert_eq!(main_of(&runtime).notice, None);
}

#[test]
fn words_changed_since_they_came_back_stay() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    not_sent(&mut runtime, "t1", message.clone(), true);
    add(&mut runtime, " now");
    listed(&mut runtime, "theirs", &message);
    assert_eq!(field(&runtime).0, "Light the lamp now");
    // The warning is about these words still.
    assert!(main_of(&runtime).notice.is_some());
}

#[test]
fn a_picture_taken_off_what_came_back_keeps_the_words() {
    let mut runtime = scene("tools");
    runtime.click("message");
    paste(&mut runtime);
    let message = send(&mut runtime, "Light the lamp");
    not_sent(&mut runtime, "t1", message.clone(), true);
    runtime.update(|app, _| app.main_mut().expect("paired").detach("t1", 0));
    settle(&mut runtime);
    listed(&mut runtime, "theirs", &message);
    assert_eq!(field(&runtime), ("Light the lamp".to_owned(), 0));
}

#[test]
fn a_picture_added_since_stays_when_the_message_leaves() {
    let mut runtime = scene("tools");
    runtime.click("message");
    paste(&mut runtime);
    let message = send(&mut runtime, "Light the lamp");
    not_sent(&mut runtime, "t1", message.clone(), true);
    paste(&mut runtime);
    let (words, pictures) = field(&runtime);
    assert_eq!(
        (&*told(&words), pictures),
        ("Light the lamp <pasted.png> ", 2)
    );
    listed(&mut runtime, "theirs", &message);
    let (words, pictures) = field(&runtime);
    assert_eq!((&*told(&words), pictures), ("<pasted.png> ", 1));
}

#[test]
fn words_typed_while_it_was_on_its_way_stay_when_it_leaves() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    write(&mut runtime, "And the stove");
    not_sent(&mut runtime, "t1", message.clone(), true);
    assert_eq!(field(&runtime).0, "Light the lamp\n\nAnd the stove");
    listed(&mut runtime, "theirs", &message);
    assert_eq!(field(&runtime).0, "And the stove");
}

#[test]
fn two_that_came_back_leave_one_at_a_time() {
    let mut runtime = scene("tools");
    let first = send(&mut runtime, "One");
    let second = send(&mut runtime, "Two");
    not_sent(&mut runtime, "t1", first.clone(), true);
    not_sent(&mut runtime, "t1", second.clone(), true);
    assert_eq!(field(&runtime).0, "Two\n\nOne");
    listed(&mut runtime, "theirs-1", &first);
    assert_eq!(field(&runtime).0, "Two");
    // The other may still have arrived or not.
    assert!(main_of(&runtime).notice.is_some());
    listed(&mut runtime, "theirs-2", &second);
    assert_eq!(field(&runtime).0, "");
    assert_eq!(main_of(&runtime).notice, None);
}

#[test]
fn a_message_of_a_thread_that_was_not_open_leaves_its_field_when_it_is_read() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    open(&mut runtime, "t2");
    not_sent(&mut runtime, "t1", message.clone(), true);
    open(&mut runtime, "t1");
    assert_eq!(field(&runtime).0, "Light the lamp");
    listed(&mut runtime, "theirs", &message);
    assert_eq!(field(&runtime).0, "");
    assert_eq!(main_of(&runtime).notice, None);
}

#[test]
fn a_message_that_turns_out_to_be_in_the_queue_leaves_the_field() {
    let mut runtime = scene("streaming");
    write(&mut runtime, "Later");
    runtime.key(command(Key::Enter));
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("a send").1;
    not_sent(&mut runtime, "t1", message.clone(), true);
    assert_eq!(field(&runtime).0, "Later");
    server_says(&mut runtime, |view| {
        view.queued = vec![talia_native_client::thread::Queued {
            run: "theirs".to_owned(),
            message: message.id.clone(),
            text: message.text.clone(),
            attachments: Vec::new(),
            editable: true,
            held: false,
            joins: None,
        }]
        .into();
    });
    assert_eq!(field(&runtime).0, "");
}

/// The reason typed for an approval comes back too, and nothing tells later whether it arrived.
#[test]
fn what_was_in_doubt_already_stays_so_when_a_message_leaves_the_field() {
    let mut runtime = scene("tools");
    runtime.click("message");
    paste(&mut runtime);
    let message = send(&mut runtime, "Light the lamp");
    hear(
        &mut runtime,
        Event::NotAnswered {
            thread: "t1".to_owned(),
            request: "r1".to_owned(),
            feedback: Some("Not that one".to_owned()),
            reason: "The connection broke.".to_owned(),
            maybe_arrived: true,
        },
    );
    not_sent(&mut runtime, "t1", message.clone(), true);
    listed(&mut runtime, "theirs", &message);
    assert_eq!(field(&runtime), ("Not that one".to_owned(), 0));
    let line = main_of(&runtime).notice.clone().expect("still in doubt");
    assert!(line.starts_with("It is not known whether"), "{line}");
}

#[test]
fn a_send_that_waited_with_what_leaves_the_field_is_said_to_be_off() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    not_sent(&mut runtime, "t1", message.clone(), true);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.attach_file("notes.txt", b"the lamp".to_vec());
    });
    settle(&mut runtime);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("held-send").is_some());
    listed(&mut runtime, "theirs", &message);
    assert!(runtime.find("held-send").is_none());
    let why = "The thread shows the message that came back, so it left the field.";
    assert_eq!(toasted(&runtime), toast("Message not sent", why));
    assert_eq!(sent(&runtime).len(), 1);
}

#[test]
fn a_side_message_that_was_sent_after_all_leaves_its_field() {
    let mut runtime = side_scene("tools");
    runtime.click(&format!("side-field-{ASIDE}"));
    enter(&mut runtime, "on its way");
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("a send").1;
    not_sent(&mut runtime, ASIDE, message.clone(), true);
    let kept = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
        chat.field.text.clone()
    };
    assert_eq!(kept(&runtime), "on its way");
    assert!(beside::notice(&runtime).is_some());
    let more = json!({"messageId": message.id, "text": "on its way", "attachments": [],
        "status": "completed"});
    side_faults::hear(
        &mut runtime,
        &[item("theirs", "user_message", more)],
        &json!([]),
    );
    assert_eq!(kept(&runtime), "");
    assert_eq!(beside::notice(&runtime), None);
}

#[test]
fn a_send_that_waits_for_its_file_has_no_row_until_it_goes() {
    let mut runtime = scene("tools");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.attach_file("notes.txt", b"the lamp".to_vec());
    });
    settle(&mut runtime);
    let number = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "attachments.createUploadUrl" => {
                Some(*number)
            }
            _ => None,
        });
    let address = json!({"attachmentId": "a1", "relativeUrl": "/api/attachments/upload/t.s"});
    hear(
        &mut runtime,
        Event::Answered {
            number: number.expect("asked where to send it"),
            answer: Ok::<_, Refusal>(address),
        },
    );
    let upload = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Upload { number, .. } => Some(*number),
            _ => None,
        });
    write(&mut runtime, "Light the lamp");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("held-send").is_some());
    assert_eq!(words(&runtime), Vec::<String>::new());
    hear(
        &mut runtime,
        Event::Answered {
            number: upload.expect("an upload"),
            answer: Ok(Value::Null),
        },
    );
    let all = sent(&runtime);
    assert_eq!(all.len(), 1);
    let shown: Vec<String> = words(&runtime).iter().map(|one| told(one)).collect();
    assert_eq!(shown, ["<notes.txt> Light the lamp"]);
}

#[test]
fn a_message_stays_with_its_thread_while_another_is_open() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    open(&mut runtime, "t2");
    assert!(ours(&runtime, &message.id).is_none());
    open(&mut runtime, "t1");
    assert!(ours(&runtime, &message.id).is_some());
}

#[test]
fn a_picture_sent_from_here_has_its_room_when_its_thread_is_opened_again() {
    let mut runtime = scene("tools");
    let picture = rune::image::encode_png_rgba8(100, 60, &[90; 100 * 60 * 4]).expect("a PNG");
    runtime.update(|app, _| {
        let picture = Picture::new("own.png", picture).expect("a picture");
        app.main_mut().expect("paired").attach(picture);
    });
    write(&mut runtime, "Look");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("a send").1;
    // It is read from what was attached.
    runtime.update(|app, _| serve(app.main_mut().expect("paired")));
    server_says(&mut runtime, |view| {
        row_of(view, "theirs", &message);
        let mut items = view.items.to_vec();
        let last = Arc::make_mut(items.last_mut().expect("the message"));
        if let Kind::User { attachments, .. } = &mut last.kind {
            *attachments = vec![json!({"type": "image", "id": "theirs-0", "name": "own.png",
                "mimeType": "image/png", "sizeBytes": 400})];
        }
        view.items = items.into();
    });
    let high = |runtime: &Runtime<App>, label: &str| {
        let elements = runtime.elements();
        let found = { elements.iter() }.find(|one| one.label.as_deref() == Some(label));
        found.unwrap_or_else(|| panic!("no {label}")).rect[3]
    };
    assert!((high(&runtime, "Preview own.png") - 60.0).abs() < 1.0);
    let there = main_of(&runtime).view.clone();
    open(&mut runtime, "t2");
    server_says(&mut runtime, |view| {
        view.id = "t2".to_owned();
        view.items = Vec::new().into();
    });
    open(&mut runtime, "t1");
    runtime.update(|app, _| app.main_mut().expect("paired").show_at_once(there));
    settle(&mut runtime);
    let pictures = main_of(&runtime).sent_pictures();
    assert!(!matches!(pictures.get("theirs-0"), Some(Loaded::Ready(_))));
    assert!((high(&runtime, "own.png") - 60.0).abs() < 1.0);
}

#[test]
fn an_answer_that_comes_while_another_thread_is_open_is_heard() {
    let mut runtime = scene("tools");
    let message = send(&mut runtime, "Light the lamp");
    open(&mut runtime, "t2");
    not_sent(&mut runtime, "t1", message.clone(), false);
    open(&mut runtime, "t1");
    assert!(ours(&runtime, &message.id).is_none());
    assert_eq!(main_of(&runtime).draft_words(), "Light the lamp");
}

#[test]
fn a_second_message_stands_behind_the_first() {
    let mut runtime = scene("tools");
    let first = send(&mut runtime, "One");
    let second = send(&mut runtime, "Two");
    assert_ne!(first.id, second.id);
    assert_eq!(words(&runtime), ["One", "Two"]);
    accepted(&mut runtime, "t1", &first, 7);
    server_says(&mut runtime, |view| row_of(view, "theirs", &first));
    assert_eq!(
        said(main_of(&runtime)),
        [pair("theirs", "One"), mine(&second, "Two")]
    );
}

#[test]
fn a_steer_stands_in_the_conversation_with_dots_that_say_it_is_on_its_way() {
    let mut runtime = scene_timed("streaming", goes_on);
    let message = send(&mut runtime, "Now");
    assert!(runtime.find("pending").is_none());
    takes_long(&mut runtime);
    assert!(!message.queue);
    let row = ours(&runtime, &message.id).expect("its row");
    assert_eq!(row.status, Status::Running);
    assert!(matches!(
        row.kind,
        Kind::User {
            steer: Some(Steer::Sent),
            ..
        }
    ));
    let dots = keyed(&runtime, "pending");
    assert_eq!(dots.label.as_deref(), Some("Sending message"));
    // It comes after the work that runs.
    let last = main_of(&runtime).rows.last().expect("rows");
    assert_eq!(last.row.key(), row_id(&message));
    // Only what the server has can wait for the agent.
    server_says(&mut runtime, |view| {
        row_of(view, "theirs", &message);
        let mut items = view.items.to_vec();
        let item = Arc::make_mut(items.last_mut().expect("its row"));
        item.status = Status::Running;
        if let Kind::User { steer, .. } = &mut item.kind {
            *steer = Some(Steer::Sent);
        }
        view.items = items.into();
    });
    let dots = keyed(&runtime, "pending");
    assert_eq!(dots.label.as_deref(), Some("Waiting to be read"));
}

#[test]
fn a_queued_message_waits_in_the_queue_and_not_in_the_conversation() {
    let mut runtime = scene("streaming");
    write(&mut runtime, "Later");
    runtime.key(command(Key::Enter));
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("a send").1;
    assert!(message.queue);
    assert!(ours(&runtime, &message.id).is_none());
    let label = |runtime: &Runtime<App>, wanted: &str| {
        runtime
            .elements()
            .iter()
            .any(|one| one.label.as_deref() == Some(wanted))
    };
    assert!(label(&runtime, "Queued message 1 of 1, sending"));
    server_says(&mut runtime, |view| {
        view.queued = vec![talia_native_client::thread::Queued {
            run: "theirs".to_owned(),
            message: message.id.clone(),
            text: message.text.clone(),
            attachments: Vec::new(),
            editable: true,
            held: false,
            joins: None,
        }]
        .into();
    });
    assert!(!label(&runtime, "Queued message 1 of 1, sending"));
    assert!(label(&runtime, "Queued message 1 of 1, not sent"));
}

/// The turn of the first has not begun: the second goes by its key and the setting all the same,
/// and the button says so.
#[test]
fn a_second_message_goes_as_it_was_sent_before_the_first_has_its_turn() {
    for (setting, other, queued) in WAYS {
        let case = format!("{setting}, the other key: {other}");
        let mut runtime = scene("tools");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("paired");
            main.keep_preference("followUpBehavior", json!(setting));
        });
        let first = send(&mut runtime, "One");
        assert!(!first.queue, "{case}");
        write(&mut runtime, "Two");
        let by_default = match setting {
            "queue" => "Queue message",
            _ => "Steer message",
        };
        let button = keyed(&runtime, "send");
        assert_eq!(button.label.as_deref(), Some(by_default), "{case}");
        runtime.key(return_key(other));
        settle(&mut runtime);
        let second = sent(&runtime).pop().expect("a send").1;
        assert_eq!(second.text, "Two", "{case}");
        assert_eq!(second.queue, queued, "{case}");
        // The server is told that it goes into that turn, though the list does not say one runs.
        assert!(second.follows && !first.follows, "{case}");
        assert_eq!(ours(&runtime, &second.id).is_none(), queued, "{case}");
        assert_eq!(runtime.find("queue-rows").is_some(), queued, "{case}");
    }
}

/// The conversation and the list are two streams. A turn that only the conversation has is ahead of
/// what is sent, but not one of which the list has told the end.
#[test]
fn a_turn_that_the_list_has_not_heard_of_is_ahead() {
    for is_over in [false, true] {
        let mut runtime = scene("tools");
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("paired");
            main.keep_preference("followUpBehavior", json!("queue"));
            let mut view = main.view.clone();
            let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
            let mut runs = thread.runs.to_vec();
            let before = runs.last().expect("an earlier turn").id.clone();
            runs.push(RunTimes {
                id: "theirs".into(),
                status: RunStatus::Running,
                started: Some(goes_on()),
                completed: None,
                stop_asked: false,
                limited: false,
                retry_preparation: false,
                ended: false,
            });
            thread.runs = runs.into();
            view.thread = Some(Arc::new(thread));
            let latest = if is_over { "theirs" } else { before.as_str() };
            let said = json!({"id": "t1", "status": "completed", "latestRunId": latest});
            let said = serde_json::from_value(said).expect("a thread");
            let mut rows = Arc::make_mut(&mut view.shell).threads.iter_mut();
            let row = rows.find(|row| row.id == "t1").expect("its row");
            Arc::make_mut(row).facts = Facts::of(&said);
            main.show_at_once(view);
        });
        settle(&mut runtime);
        let message = send(&mut runtime, "Two");
        assert_eq!(message.follows, !is_over);
        assert_eq!(runtime.find("queue-rows").is_some(), !is_over);
    }
}

/// Another access goes to the server before the message: a second one would be there first.
#[test]
fn a_second_message_waits_while_the_first_still_sets_the_access() {
    let mut runtime = scene("tools");
    let access = match main_of(&runtime).access() {
        Some("full-access") => "approval-required",
        _ => "full-access",
    };
    runtime.update(|app, _| app.main_mut().expect("paired").choose_access(access));
    let first = send(&mut runtime, "One");
    assert_eq!(first.access, Some(access));
    write(&mut runtime, "Two");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime).len(), 1);
    assert!(runtime.find("held-send").is_some());
    accepted(&mut runtime, "t1", &first, 7);
    assert_eq!(sent(&runtime).len(), 2);
    assert_eq!(sent(&runtime).pop().expect("a send").1.text, "Two");
}

/// So it does behind one that ends the plan mode, and behind a compaction.
#[test]
fn a_second_message_waits_behind_what_goes_before_the_first() {
    for compacts in [false, true] {
        let mut runtime = scene(if compacts { "compact" } else { "tools" });
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("paired");
            let mut view = main.view.clone();
            if compacts {
                let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
                // All but the compaction that runs.
                let over = { thread.runs.iter() }.filter(|run| run.id != "r4");
                thread.runs = over.cloned().collect::<Vec<_>>().into();
                let over = { thread.items.iter() }.filter(|item| item.run.as_deref() != Some("r4"));
                thread.items = over.cloned().collect::<Vec<_>>().into();
                thread.resume.usage = Some(Usage {
                    used: 250_000,
                    since: 0,
                    ttl: None,
                });
                view.thread = Some(Arc::new(thread));
            }
            for row in &mut Arc::make_mut(&mut view.shell).threads {
                let row = Arc::make_mut(row);
                row.plan_mode = !compacts;
                row.turn_over = true;
            }
            main.show_at_once(view);
            app::poll(app, 0.0, tx);
        });
        settle(&mut runtime);
        let first = send(&mut runtime, "One");
        let thread = sent(&runtime).pop().expect("a send").0;
        assert_eq!(
            (first.compact_first, first.leave_plan),
            (compacts, !compacts)
        );
        write(&mut runtime, "Two");
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        assert_eq!(sent(&runtime).len(), 1, "compacts: {compacts}");
        assert!(runtime.find("held-send").is_some(), "compacts: {compacts}");
        accepted(&mut runtime, &thread, &first, 7);
        assert_eq!(sent(&runtime).len(), 2, "compacts: {compacts}");
        assert_eq!(sent(&runtime).pop().expect("a send").1.text, "Two");
    }
}

/// Two messages sent one right after the other. The turn of the first runs by now, and the server
/// has the second in the queue until the agent is at it.
fn sent_early(runtime: &mut Runtime<App>) -> Outgoing {
    let first = send(runtime, "One");
    let second = send(runtime, "Two");
    assert!(second.follows && !second.queue);
    server_says(runtime, |view| {
        run_begins(view, &first, goes_on());
        view.queued = vec![kept(&second, Some(Joins::Later))].into();
    });
    accepted(runtime, "t1", &second, 7);
    assert_eq!(stands_in(runtime, &second), (true, false));
    second
}

/// The server's entry of `message` in the queue.
fn kept(message: &Outgoing, joins: Option<Joins>) -> Queued {
    Queued {
        run: format!("run-{}", message.id),
        message: message.id.clone(),
        text: message.text.clone(),
        attachments: Vec::new(),
        editable: true,
        held: false,
        joins,
    }
}

/// Whether the conversation has the message, and whether the queue is shown.
fn stands_in(runtime: &Runtime<App>, message: &Outgoing) -> (bool, bool) {
    (
        ours(runtime, &message.id).is_some(),
        runtime.find("queue-rows").is_some(),
    )
}

/// So many seconds pass, and the window hears what there is to hear.
fn passes(runtime: &mut Runtime<App>, seconds: f64) {
    for wait in [0.0, seconds] {
        later(wait);
        runtime.update(|app, tx| {
            app::poll(app, 0.0, tx);
        });
    }
    settle(runtime);
}

/// Where the message does not go into the turn after all it waits in the queue, as the server has
/// it, and can be changed and taken back there.
#[test]
fn a_message_that_does_not_go_into_its_turn_is_in_the_queue() {
    for held in [true, false] {
        let mut runtime = scene_timed("tools", goes_on);
        let second = sent_early(&mut runtime);
        // However long the agent takes to begin.
        passes(&mut runtime, 30.0);
        assert_eq!(stands_in(&runtime, &second), (true, false));
        // The user held it, or the turn is over.
        server_says(&mut runtime, |view| {
            let mut one = kept(&second, None);
            one.held = held;
            view.queued = vec![one].into();
        });
        assert_eq!(stands_in(&runtime, &second), (false, true), "held: {held}");
    }
}

#[test]
fn a_message_that_its_turn_does_not_take_is_in_the_queue() {
    let mut runtime = scene_timed("tools", goes_on);
    let second = sent_early(&mut runtime);
    server_says(&mut runtime, |view| {
        view.queued = vec![kept(&second, Some(Joins::Now))].into();
    });
    passes(&mut runtime, 1.4);
    assert_eq!(stands_in(&runtime, &second), (true, false));
    passes(&mut runtime, 0.2);
    assert_eq!(stands_in(&runtime, &second), (false, true));
    // It does not come back while the server says the same, and does once the turn has it.
    server_says(&mut runtime, |view| {
        view.queued = vec![kept(&second, Some(Joins::Now))].into();
    });
    assert_eq!(stands_in(&runtime, &second), (false, true));
    server_says(&mut runtime, |view| {
        view.queued = Vec::new().into();
        run_begins(view, &second, goes_on());
    });
    assert_eq!(stands_in(&runtime, &second), (true, false));
}

/// On another computer it was taken out of the queue: no row of it comes.
#[test]
fn a_message_that_was_taken_back_elsewhere_goes() {
    let mut runtime = scene_timed("tools", goes_on);
    let second = sent_early(&mut runtime);
    server_says(&mut runtime, |view| {
        view.queued = Vec::new().into();
        Arc::make_mut(&mut view.rewind).sequence = 9;
    });
    passes(&mut runtime, 1.4);
    assert_eq!(stands_in(&runtime, &second), (true, false));
    passes(&mut runtime, 0.2);
    assert_eq!(stands_in(&runtime, &second), (false, false));
}

/// What was sent from elsewhere is not in this conversation yet: the queue has it, and only it.
#[test]
fn a_message_from_elsewhere_waits_in_the_queue_for_its_turn() {
    let mut runtime = scene_timed("tools", goes_on);
    let second = sent_early(&mut runtime);
    let theirs = Outgoing {
        id: "theirs".to_owned(),
        text: "Three".to_owned(),
        ..Outgoing::default()
    };
    server_says(&mut runtime, |view| {
        let both = [&second, &theirs].map(|one| kept(one, Some(Joins::Later)));
        view.queued = Vec::from(both).into();
    });
    assert_eq!(stands_in(&runtime, &second), (true, true));
    assert!(ours(&runtime, "theirs").is_none());
    let all = runtime.elements();
    let one = |one: &ElementInfo| one.label.as_deref() == Some("Queued message 1 of 1, not sent");
    assert!(all.iter().any(one));
}

/// The dots say that the message is on its way. The server has this one.
#[test]
fn a_message_that_waits_for_its_turn_has_no_dots_once_the_server_has_it() {
    let mut runtime = scene_timed("tools", goes_on);
    let first = send(&mut runtime, "One");
    let second = send(&mut runtime, "Two");
    takes_long(&mut runtime);
    assert!(runtime.find("pending").is_some());
    server_says(&mut runtime, |view| {
        run_begins(view, &first, goes_on());
        view.queued = vec![kept(&second, Some(Joins::Later))].into();
    });
    assert!(runtime.find("pending").is_some());
    accepted(&mut runtime, "t1", &second, 7);
    takes_long(&mut runtime);
    assert!(runtime.find("pending").is_none());
    assert_eq!(stands_in(&runtime, &second), (true, false));
}

/// The server would refuse a message for a turn that is not ready where the agent takes none:
/// whichever key is pressed it waits for the end, and the button says so.
#[test]
fn a_second_message_waits_for_the_end_where_the_agent_takes_none() {
    for other in [false, true] {
        let mut runtime = scene("tools");
        let row = main_of(&runtime).view.shell.thread("t1").expect("its row");
        let instance = row.selection.instance_id.clone();
        server_says(&mut runtime, |view| {
            view.origins = Arc::new(Origins {
                takes_none: Some(instance),
                ..Origins::default()
            });
        });
        let first = send(&mut runtime, "One");
        assert!(!first.queue && !first.follows);
        write(&mut runtime, "Two");
        let button = keyed(&runtime, "send");
        assert_eq!(button.label.as_deref(), Some("Queue message"));
        runtime.key(return_key(other));
        settle(&mut runtime);
        let second = sent(&runtime).pop().expect("a send").1;
        assert_eq!(second.text, "Two");
        assert!(second.queue && !second.follows, "the other key: {other}");
        assert_eq!(stands_in(&runtime, &second), (false, true));
    }
}

/// How one sees that the turn is being stopped: by the Stop that was pressed here, or by the
/// server's word of one from elsewhere.
fn stop_turn(runtime: &mut Runtime<App>, here: bool) {
    if here {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("paired");
            main.stop(goes_on());
        });
        return settle(runtime);
    }
    server_says(runtime, |view| {
        let mut runs = view.runs.to_vec();
        runs.last_mut().expect("a turn").stop_asked = true;
        view.runs = runs.into();
    });
}

/// The run still counts as running until its agent has stopped, and the server refuses whatever is
/// meant for it then. So all that is sent waits for the end, however it is sent.
#[test]
fn a_message_sent_while_the_turn_stops_waits_for_the_end() {
    for here in [true, false] {
        for (setting, other, _) in WAYS {
            for button in [false, true] {
                let case = format!("here {here}, {setting}, other {other}, button {button}");
                let mut runtime = scene("streaming");
                runtime.update(|app, _| {
                    let main = app.main_mut().expect("paired");
                    main.keep_preference("followUpBehavior", json!(setting));
                });
                stop_turn(&mut runtime, here);
                write(&mut runtime, "Is it still on?");
                let send = keyed(&runtime, "send");
                assert_eq!(send.label.as_deref(), Some("Queue message"), "{case}");
                if button {
                    runtime.click("send");
                } else {
                    runtime.key(return_key(other));
                }
                settle(&mut runtime);
                let message = sent(&runtime).pop().expect(&case).1;
                assert_eq!(message.text, "Is it still on?", "{case}");
                assert!(message.queue && !message.follows, "{case}");
                assert_eq!(stands_in(&runtime, &message), (false, true), "{case}");
                assert_eq!(main_of(&runtime).draft_words(), "", "{case}");
            }
        }
    }
}

/// The turn that "Retry" began is stopped before the list has heard of it.
#[test]
fn a_message_sent_while_the_turn_of_a_retry_stops_waits_for_the_end() {
    let mut runtime = scene("run-failed");
    later(1.0);
    settle(&mut runtime);
    runtime.click("retry");
    settle(&mut runtime);
    server_says(&mut runtime, |view| {
        let mut runs = view.runs.to_vec();
        let mut run = runs.last().expect("the failed one").clone();
        run.id = "again".into();
        run.status = RunStatus::Running;
        run.completed = None;
        run.stop_asked = true;
        runs.push(run);
        view.runs = runs.into();
    });
    let message = send(&mut runtime, "Is it still on?");
    assert!(message.queue && !message.follows);
}

/// A message that waits for the pictures of the one before it goes behind a turn that was stopped
/// elsewhere.
#[test]
fn a_message_that_waited_goes_behind_a_turn_that_was_stopped_meanwhile() {
    let mut runtime = scene("streaming");
    let first = two_messages(&mut runtime);
    assert!(!first.queue);
    stop_turn(&mut runtime, false);
    accepted(&mut runtime, "t1", &first, 7);
    let second = sent(&runtime).pop().expect("a send").1;
    assert_eq!(second.text, "And then that");
    assert!(second.queue && !second.follows);
}

/// Who presses Stop wants the work to end: what was sent before and waits here starts nothing after
/// it, and its words stay in the field.
#[test]
fn a_message_that_waited_stays_in_the_field_after_a_stop() {
    for is_open in [true, false] {
        let mut runtime = scene("streaming");
        let first = two_messages(&mut runtime);
        stop_turn(&mut runtime, true);
        assert!(runtime.find("held-send").is_none());
        if !is_open {
            open(&mut runtime, "t2");
        }
        accepted(&mut runtime, "t1", &first, 7);
        assert_eq!(sent(&runtime).len(), 1, "open: {is_open}");
        if !is_open {
            open(&mut runtime, "t1");
        }
        assert_eq!(main_of(&runtime).draft_words(), "And then that");
    }
}

/// The server's word of how the turn that runs last stands.
fn turn_is(runtime: &mut Runtime<App>, status: RunStatus) {
    server_says(runtime, |view| {
        let mut runs = view.runs.to_vec();
        let run = runs.last_mut().expect("a turn");
        run.status = status;
        run.retry_preparation = status == RunStatus::Interrupted;
        view.runs = runs.into();
    });
}

/// "Retry" of the preparation of a workspace begins the same run again, which nobody stopped.
#[test]
fn a_run_that_is_prepared_again_after_a_stop_takes_messages() {
    for here in [true, false] {
        let mut runtime = scene("streaming");
        stop_turn(&mut runtime, true);
        write(&mut runtime, "Is it still on?");
        let label = |runtime: &Runtime<App>| keyed(runtime, "send").label;
        assert_eq!(label(&runtime).as_deref(), Some("Queue message"));
        turn_is(&mut runtime, RunStatus::Interrupted);
        if here {
            let run = main_of(&runtime).thread().expect("a thread").runs.last();
            let run = run.expect("a turn").id.clone();
            runtime.update(|app, _| app.main_mut().expect("paired").prepare_again(&run));
        }
        turn_is(&mut runtime, RunStatus::Running);
        assert_eq!(label(&runtime).as_deref(), Some("Steer message"));
        runtime.key(return_key(false));
        settle(&mut runtime);
        let message = sent(&runtime).pop().expect("a send").1;
        assert!(!message.queue, "here: {here}");
    }
}

/// The server refuses the newest Stop of `thread`.
fn stop_is_refused(runtime: &mut Runtime<App>, thread: &str) {
    let number = stops_of(runtime, thread).pop().expect("a Stop");
    let answer = Err(Refusal {
        tag: String::new(),
        text: "The server is restarting.".to_owned(),
    });
    hear(runtime, Event::Answered { number, answer });
}

#[test]
fn a_message_goes_into_the_turn_again_after_a_refused_stop() {
    let mut runtime = scene("streaming");
    stop_turn(&mut runtime, true);
    stop_is_refused(&mut runtime, "t1");
    assert!(!send(&mut runtime, "Is it still on?").queue);
}

/// A side chat goes by the Stop that is pressed in it, before the server has a word of it.
#[test]
fn a_side_chats_message_waits_after_its_own_stop() {
    for refused in [false, true] {
        let mut runtime = side_scene("tools");
        side_faults::hear(&mut runtime, &[], &json!([]));
        runtime.update(|app, _| app.main_mut().expect("paired").stop_side(ASIDE));
        settle(&mut runtime);
        if refused {
            stop_is_refused(&mut runtime, ASIDE);
        }
        runtime.click(&format!("side-field-{ASIDE}"));
        enter(&mut runtime, "Is it still on?");
        settle(&mut runtime);
        let (thread, message) = sent(&runtime).pop().expect("a send");
        assert_eq!(thread, ASIDE);
        assert_eq!(message.queue, !refused);
    }
}

#[test]
fn a_side_chats_message_waits_while_its_turn_stops() {
    let mut runtime = side_scene("tools");
    for stops in [false, true] {
        let stop = item("stop", "run_interrupt_request", json!({}));
        let items = if stops { vec![stop] } else { Vec::new() };
        side_faults::hear(&mut runtime, &items, &json!([]));
        runtime.click(&format!("side-field-{ASIDE}"));
        enter(&mut runtime, "Is it still on?");
        settle(&mut runtime);
        let (thread, message) = sent(&runtime).pop().expect("a send");
        assert_eq!(thread, ASIDE);
        assert_eq!(message.queue, stops);
        assert!(!message.follows || !stops);
        accepted(&mut runtime, ASIDE, &message, 7);
    }
}

/// "Send now" means the turn that runs: there is none to go into, and none to start yet.
#[test]
fn a_queued_message_is_not_sent_into_a_turn_that_stops() {
    let mut runtime = scene("field");
    settle(&mut runtime);
    assert!(!keyed(&runtime, "send-queued").disabled);
    stop_turn(&mut runtime, false);
    assert!(keyed(&runtime, "send-queued").disabled);
    let before = actions(&runtime).len();
    runtime.update(|app, _| app.main_mut().expect("paired").send_queued(None, "r2"));
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), before);
}

/// A command has a turn of its own, and a compaction is skipped: neither goes into the turn.
#[test]
fn a_queued_message_that_needs_no_running_turn_can_be_sent_while_it_stops() {
    for compacts in [false, true] {
        let mut runtime = scene("field");
        server_says(&mut runtime, |view| {
            if !compacts {
                let mut one = view.queued[0].clone();
                one.text = "/review the signal".to_owned();
                view.queued = vec![one].into();
                return;
            }
            let mut items = view.items.to_vec();
            for item in &mut items {
                if let Kind::User { text, .. } = &mut Arc::make_mut(item).kind {
                    *text = "/compact".to_owned();
                }
            }
            view.items = items.into();
        });
        stop_turn(&mut runtime, false);
        let button = keyed(&runtime, "send-queued");
        assert!(!button.disabled, "compacts: {compacts}");
        runtime.update(|app, _| app.main_mut().expect("paired").send_queued(None, "r2"));
        settle(&mut runtime);
        let into =
            |one: &Action| matches!(one, Action::Queued { run, into: Some(_), .. } if run == "r2");
        assert!(actions(&runtime).iter().any(into), "compacts: {compacts}");
    }
}

#[test]
fn a_refused_queued_message_leaves_the_queue() {
    let mut runtime = scene("streaming");
    write(&mut runtime, "Later");
    runtime.key(command(Key::Enter));
    settle(&mut runtime);
    let message = sent(&runtime).pop().expect("a send").1;
    assert!(runtime.find("queue-rows").is_some());
    not_sent(&mut runtime, "t1", message, false);
    assert!(runtime.find("queue-rows").is_none());
    assert_eq!(main_of(&runtime).draft_words(), "Later");
}

/// Pastes a picture into the field that has the keyboard.
fn paste(runtime: &mut Runtime<App>) {
    runtime.state.clipboard = || Some(png());
    runtime.key(command(Key::Text("v".into())));
    settle(runtime);
}

/// A message with a picture, which takes a while to get to the server, and words typed after it.
fn two_messages(runtime: &mut Runtime<App>) -> Outgoing {
    runtime.click("message");
    paste(runtime);
    let first = send(runtime, "Look at this");
    assert_eq!(first.pictures.len(), 1);
    write(runtime, "And then that");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
    first
}

#[test]
fn a_second_message_waits_while_the_first_still_sends_its_pictures() {
    let mut runtime = scene("tools");
    let first = two_messages(&mut runtime);
    assert_eq!(sent(&runtime).len(), 1);
    assert!(runtime.find("held-send").is_some());
    assert_eq!(main_of(&runtime).draft_words(), "And then that");
    accepted(&mut runtime, "t1", &first, 7);
    let second = sent(&runtime).pop().expect("a send").1;
    assert_eq!(sent(&runtime).len(), 2);
    assert_eq!(second.text, "And then that");
    assert!(second.pictures.is_empty());
    assert!(runtime.find("held-send").is_none());
    assert_eq!(words(&runtime), ["Look at this", "And then that"]);
}

/// The row can come before the answer: the server has the first then.
#[test]
fn a_second_message_goes_once_the_first_has_its_row() {
    let mut runtime = scene("tools");
    let first = two_messages(&mut runtime);
    server_says(&mut runtime, |view| row_of(view, "theirs", &first));
    assert_eq!(sent(&runtime).len(), 2);
}

#[test]
fn a_second_message_does_not_go_by_itself_when_the_first_is_refused() {
    let mut runtime = scene("tools");
    let first = two_messages(&mut runtime);
    not_sent(&mut runtime, "t1", first, false);
    assert_eq!(sent(&runtime).len(), 1);
    assert!(runtime.find("held-send").is_none());
    let main = main_of(&runtime);
    assert_eq!(main.draft_words(), "Look at this\n\nAnd then that");
    assert_eq!(main.pictures().len(), 1);
}

#[test]
fn a_second_message_that_waited_goes_to_its_thread_while_another_is_open() {
    let mut runtime = scene("tools");
    let first = two_messages(&mut runtime);
    open(&mut runtime, "t2");
    assert_eq!(sent(&runtime).len(), 1);
    accepted(&mut runtime, "t1", &first, 7);
    let (thread, second) = sent(&runtime).pop().expect("a send");
    assert_eq!(
        (thread.as_str(), second.text.as_str()),
        ("t1", "And then that")
    );
    // The list does not say yet that the turn of the first runs.
    assert!(second.follows && !second.queue);
}

fn connection_is(runtime: &mut Runtime<App>, state: connection::State) {
    runtime.update(move |app, _| app.main_mut().expect("paired").view.connection = state);
    settle(runtime);
}

/// The connection is lost and comes back, with the first message still on its way.
fn reconnect(runtime: &mut Runtime<App>) {
    let connected = main_of(runtime).view.connection.clone();
    let waiting = connection::State::Waiting {
        failures: 1,
        reason: "The connection broke.".into(),
    };
    connection_is(runtime, waiting);
    connection_is(runtime, connected);
}

#[test]
fn a_second_message_that_waits_is_kept_while_the_connection_is_lost() {
    let mut runtime = scene("tools");
    let first = two_messages(&mut runtime);
    open(&mut runtime, "t2");
    reconnect(&mut runtime);
    assert_eq!(sent(&runtime).len(), 1);
    accepted(&mut runtime, "t1", &first, 7);
    assert_eq!(sent(&runtime).len(), 2);
    let (thread, second) = sent(&runtime).pop().expect("a send");
    assert_eq!(
        (thread.as_str(), second.text.as_str()),
        ("t1", "And then that")
    );
}

#[test]
fn a_first_message_refused_after_a_reconnect_leaves_both_texts_in_the_field() {
    let mut runtime = scene("tools");
    let first = two_messages(&mut runtime);
    reconnect(&mut runtime);
    not_sent(&mut runtime, "t1", first, true);
    assert_eq!(sent(&runtime).len(), 1);
    assert!(runtime.find("held-send").is_none());
    assert_eq!(
        main_of(&runtime).draft_words(),
        "Look at this\n\nAnd then that"
    );
}

/// The answer to the launch is lost and the list has the thread: the server has the message, and
/// its row goes once the thread is read.
#[test]
fn a_new_threads_row_goes_though_the_answer_to_its_start_was_lost() {
    let mut runtime = scene("tools");
    let id = start_thread(&mut runtime, "Light the lamp");
    let (number, _) = launch(&runtime);
    let started = id.clone();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let mut row = (**shell.thread("t1").expect("a row")).clone();
        row.id = started;
        shell.threads.push(Arc::new(row));
        main.show_at_once(view);
    });
    let answer = Err(Refusal {
        tag: talia_native_client::NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    });
    hear(&mut runtime, Event::Answered { number, answer });
    server_says(&mut runtime, |view| {
        view.id = id;
        view.items = Arc::default();
        view.loaded = true;
    });
    assert_eq!(words(&runtime), Vec::<String>::new());
}

/// A side chat's field has no send that waits: its words stay in it.
#[test]
fn a_side_chats_second_message_stays_in_its_field_until_the_first_is_there() {
    let mut runtime = side_scene("tools");
    let field = format!("side-field-{ASIDE}");
    runtime.click(&field);
    paste(&mut runtime);
    enter(&mut runtime, "Look at this");
    settle(&mut runtime);
    let first = sent(&runtime).pop().expect("a send").1;
    assert_eq!(first.pictures.len(), 1);
    enter(&mut runtime, "And then that");
    settle(&mut runtime);
    assert_eq!(sent(&runtime).len(), 1);
    let kept = |runtime: &Runtime<App>| {
        let chat = main_of(runtime).side_chat(ASIDE).expect("the side chat");
        chat.field.text.clone()
    };
    assert_eq!(kept(&runtime), "And then that");
    let why = "The message before it is still on its way.";
    assert_eq!(toasted(&runtime), toast("Not sent", why));
    accepted(&mut runtime, ASIDE, &first, 7);
    assert_eq!(sent(&runtime).len(), 1);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime).len(), 2);
    assert_eq!(kept(&runtime), "");
    // It goes into the turn that the first begins.
    let second = sent(&runtime).pop().expect("a send").1;
    assert!(second.follows && !first.follows);
}

/// The new-thread button, a message and Return.
fn start_thread(runtime: &mut Runtime<App>, words: &str) -> String {
    runtime.click("new-thread");
    crate::take_the_current(runtime);
    settle(runtime);
    let id = main_of(runtime).thread_id().expect("a new thread");
    let id = id.to_owned();
    enter(runtime, words);
    settle(runtime);
    id
}

fn launch(runtime: &Runtime<App>) -> (u64, Value) {
    let launch = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "orchestration.launchThread" => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        });
    launch.expect("a launch")
}

#[test]
fn a_new_threads_first_message_stays_while_the_thread_is_started() {
    let mut runtime = scene("tools");
    start_thread(&mut runtime, "Light the lamp");
    let (number, payload) = launch(&runtime);
    let id = payload["initialMessage"]["messageId"]
        .as_str()
        .expect("its id")
        .to_owned();
    let row = format!("turn-item:message:{}", component(&id));
    assert_eq!(said(main_of(&runtime)), [pair(&row, "Light the lamp")]);
    assert!(runtime.find(&row).is_some());
    assert!(runtime.find("draft-heading").is_none());
    let answer = Ok(json!({"sequence": 9}));
    hear(&mut runtime, Event::Answered { number, answer });
    // The thread is there and nothing of it was read yet: the message does not blink away, and is
    // the same row.
    assert_eq!(said(main_of(&runtime)), [pair(&row, "Light the lamp")]);
}

#[test]
fn a_new_thread_that_is_refused_keeps_no_row() {
    let mut runtime = scene("tools");
    start_thread(&mut runtime, "Light the lamp");
    let (number, _) = launch(&runtime);
    let answer = Err(Refusal {
        tag: String::new(),
        text: "The server is full.".into(),
    });
    hear(&mut runtime, Event::Answered { number, answer });
    assert_eq!(words(&runtime), Vec::<String>::new());
    assert_eq!(main_of(&runtime).draft_words(), "Light the lamp");
}

/// Two machines with their panes side by side, and the same ids on both.
#[test]
fn a_message_is_shown_only_on_the_server_it_was_sent_to() {
    let mut runtime = scene("spread-beside");
    let pane = {
        let tower = runtime.state.screen_of_mut("env-tower").expect("tower");
        tower.keyboard_pane()
    };
    runtime.update(move |app, tx| app.keyboard_in(pane, tx));
    settle(&mut runtime);
    runtime.update(|app, _| {
        app.screen_of_mut("env-desk")
            .expect("desk")
            .open_thread("t1");
        app.screen_of_mut("env-tower")
            .expect("tower")
            .open_thread("t1");
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let tower = app.screen_of_mut("env-tower").expect("tower");
        tower.draft.insert("Light the lamp");
    });
    runtime.update(|app, tx| {
        app.screen_of_mut("env-tower")
            .expect("tower")
            .send_as(tx, false);
    });
    settle(&mut runtime);
    let tower = runtime.state.screen_of_mut("env-tower").expect("tower");
    assert_eq!(said(tower).len(), 1);
    let desk = runtime.state.screen_of_mut("env-desk").expect("desk");
    assert_eq!(said(desk), Vec::<(String, String)>::new());
}
