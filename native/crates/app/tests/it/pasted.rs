//! A key pasted into the message field waits beside it, is saved on the server and leaves only its
//! reference in the message. Every key here is made up.

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Main, PaneId};
use talia_native::{SIZE, host_with};
use talia_native_client::{Action, Event, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::forks::side_faults::{ASIDE, asked, hear, side_scene, waits};
use crate::server::{now, until};
use crate::window::{actions, main_of, toasted};
use crate::{FRAME, enter, scene, settle};

const STORE: &str = "secrets.storePasted";

/// Put together here, so that nothing in the sources looks like a key.
pub(crate) fn invented() -> String {
    format!("ghp_{}", "aQZ7".repeat(9))
}

fn file(number: u8) -> String {
    format!("/srv/secrets/files/{}", number.to_string().repeat(32))
}

fn main_mut(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.main_mut().expect("the main screen")
}

/// The thread of a scene, on a server that saves keys, with the keyboard in the field.
fn saving(name: &str) -> Runtime<App> {
    let mut runtime = scene(name);
    main_mut(&mut runtime).set_config(&json!({"pastedSecretFiles": true}));
    settle(&mut runtime);
    runtime
}

fn command(runtime: &mut Runtime<App>, letter: char) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command(letter),
        mods,
    });
    settle(runtime);
}

/// A paste of these words into the field that has the keyboard.
pub(crate) fn paste(runtime: &mut Runtime<App>, words: &str) {
    let board = rune::clipboard::memory();
    board.set_text(words);
    runtime.use_clipboard(&board);
    runtime.update(|_, tx| tx.request_paste());
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn type_in(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Everything the screen shows or says.
fn all_said(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

/// What the field shows.
fn written(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.to_string()
}

/// What the message says: a saved key shows as a chip in the field.
fn message(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

/// The calls that save a key: the number and what each carries.
fn stores(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == STORE => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    calls.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    main_mut(runtime).heard(Event::Answered { number, answer });
    settle(runtime);
}

fn saved(runtime: &mut Runtime<App>, number: u8) {
    let (call, _) = stores(runtime).pop().expect("a key being saved");
    answer(runtime, call, Ok(json!({ "file": file(number) })));
}

fn sent(runtime: &Runtime<App>) -> usize {
    let sends = actions(runtime).iter();
    sends
        .filter(|action| matches!(action, Action::Send { .. }))
        .count()
}

#[test]
fn a_pasted_key_is_never_in_the_field() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    type_in(&mut runtime, "Use ");
    paste(&mut runtime, &invented());

    assert_eq!(written(&runtime), "Use ");
    assert!(!all_said(&runtime).contains("aQZ7aQZ7"));
    assert!(runtime.find("pasted-keys").is_some());
    // What is undone is what was typed.
    command(&mut runtime, 'z');
    assert!(!written(&runtime).contains("aQZ7"));
}

#[test]
fn what_is_not_a_key_is_pasted_as_ever() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    paste(&mut runtime, "the tide tables");
    assert_eq!(written(&runtime), "the tide tables");
    assert!(runtime.find("pasted-keys").is_none());
}

#[test]
fn a_server_that_saves_no_keys_is_pasted_to_as_ever() {
    let mut runtime = scene("tools");
    main_mut(&mut runtime).set_config(&json!({}));
    settle(&mut runtime);
    click(&mut runtime, "message");
    paste(&mut runtime, &invented());
    assert_eq!(written(&runtime), invented());
}

/// A paste this long would become a file of the message.
#[test]
fn a_key_in_a_long_paste_is_caught_before_the_text_is_made_a_file() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    let long = "the tide table\n".repeat(3000);
    paste(&mut runtime, &format!("{long}{}\n", invented()));
    assert!(runtime.find("pasted-keys").is_some());
    assert_eq!(written(&runtime), long);
    assert!(main_of(&runtime).files().is_empty());
}

#[test]
fn a_message_does_not_leave_while_a_key_waits() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    type_in(&mut runtime, "Deploy it");
    paste(&mut runtime, &invented());
    let before = sent(&runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime), before);
    assert_eq!(written(&runtime), "Deploy it");

    click(&mut runtime, "key-1");
    click(&mut runtime, "remove");
    click(&mut runtime, "message");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(sent(&runtime), before + 1);
}

#[test]
fn a_saved_key_leaves_its_reference_in_the_message() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    type_in(&mut runtime, "Use ");
    paste(
        &mut runtime,
        &format!("{}\nexport DEPLOY_TOKEN={}\n", invented(), invented()),
    );
    click(&mut runtime, "secure");
    let asked = stores(&runtime);
    assert_eq!(asked.len(), 1, "one after another");
    assert_eq!(asked[0].1, json!({"threadId": "t1", "value": invented()}));
    saved(&mut runtime, 1);
    saved(&mut runtime, 2);

    let written = message(&runtime);
    assert!(!written.contains("aQZ7"), "{written}");
    let second = format!("DEPLOY_TOKEN (saved in `{}`", file(2));
    assert!(written.starts_with("Use ") && written.contains(&second));
    assert!(written.contains(&file(1)), "{written}");
    assert!(runtime.find("pasted-keys").is_none());
}

#[test]
fn a_key_that_was_not_saved_waits_on() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    paste(&mut runtime, &invented());
    click(&mut runtime, "secure");
    let (number, _) = stores(&runtime).pop().expect("a call");
    // A refusal may hold the value: none of it is shown.
    let refusal = Refusal {
        tag: String::new(),
        text: format!("Cannot keep {}", invented()),
    };
    answer(&mut runtime, number, Err(refusal));
    let (title, text) = toasted(&runtime).expect("a notice");
    assert_eq!(title, "Could not secure all keys. Try again.");
    assert!(!text.contains("aQZ7"));
    assert!(!all_said(&runtime).contains("aQZ7aQZ7"));
    assert_eq!(written(&runtime), "");
    assert!(runtime.find("pasted-keys").is_some());
}

#[test]
fn a_key_is_saved_into_the_thread_it_was_pasted_in() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    paste(&mut runtime, &invented());
    click(&mut runtime, "secure");
    main_mut(&mut runtime).open_thread("t2");
    settle(&mut runtime);
    saved(&mut runtime, 1);
    assert_eq!(written(&runtime), "");
    main_mut(&mut runtime).open_thread("t1");
    settle(&mut runtime);
    assert!(message(&runtime).contains(&file(1)));
}

#[test]
fn a_key_goes_into_the_message_as_it_is_after_a_yes() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    type_in(&mut runtime, "Try");
    paste(&mut runtime, &invented());
    click(&mut runtime, "key-1");
    click(&mut runtime, "plain");
    assert_eq!(written(&runtime), "Try");
    click(&mut runtime, "cancel");
    assert_eq!(written(&runtime), "Try");
    click(&mut runtime, "plain");
    click(&mut runtime, "paste");
    assert_eq!(written(&runtime), format!("Try {}", invented()));
    assert!(runtime.find("pasted-keys").is_none());
    assert_eq!(stores(&runtime), []);
}

fn path_in(runtime: &Runtime<App>, pane: PaneId, path: &str) -> Option<String> {
    let place = main_of(runtime).pane_ref(pane)?.place();
    let (inside, end) = (format!("pane:{place}/"), format!("/{path}"));
    let named = |full: &str| -> String {
        let parts = full.split('/').filter(|part| !part.starts_with('#'));
        parts.collect::<Vec<_>>().join("/")
    };
    let elements = runtime.elements();
    let is_it = |found: &&str| found.contains(&inside) && named(found).ends_with(&end);
    { elements.iter().map(|one| &*one.path) }
        .find(is_it)
        .map(str::to_owned)
}

fn press(runtime: &mut Runtime<App>, pane: PaneId, path: &str) {
    let path = path_in(runtime, pane, path).unwrap_or_else(|| panic!("there is no {path}"));
    click(runtime, &path);
}

#[test]
fn a_key_pasted_in_the_second_pane_is_caught_there() {
    let mut runtime = saving("beside-streaming");
    let main = main_of(&runtime);
    let pane = |thread| main.pane_of(thread).expect("a pane");
    let (left, right) = (pane("t1"), pane("t3"));
    assert_eq!(main.pane(), left);
    press(&mut runtime, right, "message");
    paste(&mut runtime, &invented());

    let words = |runtime: &Runtime<App>, pane: PaneId| {
        let words = main_of(runtime).with_pane(pane, Main::draft_words);
        words.expect("a pane")
    };
    assert_eq!(
        (words(&runtime, left), words(&runtime, right)),
        Default::default()
    );
    assert!(path_in(&runtime, right, "secure").is_some());
    assert_eq!(path_in(&runtime, left, "secure"), None);

    // The keyboard goes back to the first, and the key is secured from the second all the same.
    press(&mut runtime, left, "message");
    press(&mut runtime, right, "secure");
    assert_eq!(stores(&runtime)[0].1["threadId"], "t3");
    saved(&mut runtime, 1);
    assert_eq!(words(&runtime, left), "");
    assert!(words(&runtime, right).contains(&file(1)));
    assert_eq!(path_in(&runtime, right, "secure"), None);
}

#[test]
fn a_secret_is_typed_into_a_window_of_its_own() {
    let mut runtime = saving("tools");
    let pane = main_of(&runtime).pane();
    click(&mut runtime, &format!("attach-{pane:?}-trigger"));
    click(&mut runtime, "attach-secret");
    type_in(&mut runtime, &invented());
    assert!(!all_said(&runtime).contains("aQZ7aQZ7"));
    click(&mut runtime, "secret-add");
    assert_eq!(stores(&runtime)[0].1["value"], invented());
    assert!(runtime.find("add-secret").is_none());
    saved(&mut runtime, 1);
    let message = message(&runtime);
    assert!(message.starts_with("GITHUB_TOKEN (saved in `"), "{message}");
}

#[test]
fn a_press_beside_the_window_of_a_secret_closes_it_only_while_it_is_empty() {
    let mut runtime = saving("tools");
    let pane = main_of(&runtime).pane();
    for (typed, stays) in [("", false), ("h", true)] {
        click(&mut runtime, &format!("attach-{pane:?}-trigger"));
        click(&mut runtime, "attach-secret");
        type_in(&mut runtime, typed);
        crate::starts::press_beside(&mut runtime);
        assert_eq!(runtime.find("add-secret").is_some(), stays, "{typed:?}");
    }
}

#[test]
fn slash_secret_opens_the_window_and_leaves_no_word_behind() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    type_in(&mut runtime, "/secret");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(runtime.find("add-secret").is_some());
    assert_eq!(written(&runtime), "");
}

fn enter_key(runtime: &mut Runtime<App>) {
    runtime.key(KeyEvent::from(Key::Enter));
    settle(runtime);
}

/// What was sent to be said, to the thread or an answer to a question.
fn gone(runtime: &Runtime<App>) -> Vec<String> {
    let gone = actions(runtime).iter().filter_map(|action| match action {
        Action::Send { message, .. } => Some(message.text.clone()),
        Action::Answer { answers, .. } => Some(format!("{answers:?}")),
        _ => None,
    });
    gone.collect()
}

/// A side chat beside its thread, on a server that saves keys, with the keyboard in its field.
fn beside() -> (Runtime<App>, String) {
    let mut runtime = side_scene("tools");
    main_mut(&mut runtime).set_config(&json!({"pastedSecretFiles": true}));
    settle(&mut runtime);
    let field = format!("side-field-{ASIDE}");
    click(&mut runtime, &field);
    (runtime, field)
}

fn side_words(runtime: &Runtime<App>) -> String {
    let chat = main_of(runtime).side_chat(ASIDE).expect("a side chat");
    chat.field.text.to_string()
}

#[test]
fn a_key_pasted_in_a_side_chat_is_never_sent_with_it() {
    let (mut runtime, field) = beside();
    type_in(&mut runtime, "Use ");
    paste(&mut runtime, &invented());
    assert_eq!(side_words(&runtime), "Use ");
    assert_eq!(written(&runtime), "");
    assert!(!all_said(&runtime).contains("aQZ7aQZ7"));
    enter_key(&mut runtime);
    click(&mut runtime, "side-send");
    assert_eq!(gone(&runtime), Vec::<String>::new());

    click(&mut runtime, "secure");
    assert_eq!(stores(&runtime)[0].1["threadId"], ASIDE);
    saved(&mut runtime, 1);
    assert_eq!(written(&runtime), "");
    click(&mut runtime, &field);
    enter_key(&mut runtime);
    let gone = gone(&runtime);
    assert_eq!(gone.len(), 1);
    assert!(gone[0].contains(&file(1)), "{}", gone[0]);
    assert!(!gone[0].contains("aQZ7"), "{}", gone[0]);
}

#[test]
fn an_answer_in_a_side_chat_waits_for_its_key() {
    let (mut runtime, field) = beside();
    hear(
        &mut runtime,
        &[asked(&[("colour", ["Red", "Blue"])])],
        &waits(),
    );
    click(&mut runtime, &field);
    type_in(&mut runtime, "this one ");
    paste(&mut runtime, &invented());
    enter_key(&mut runtime);
    click(&mut runtime, "side-answer");
    main_mut(&mut runtime).side_advance(ASIDE);
    settle(&mut runtime);
    assert_eq!(gone(&runtime), Vec::<String>::new());
}

#[test]
fn an_answer_does_not_go_without_its_key() {
    let mut runtime = saving("question");
    let answer = |runtime: &Runtime<App>| main_of(runtime).answer_field.text.to_string();
    let index = |runtime: &Runtime<App>| main_of(runtime).ask().expect("a question").index;
    click(&mut runtime, "pill-answer");
    type_in(&mut runtime, "use this ");
    paste(&mut runtime, &invented());
    crate::stands(&mut runtime);
    click(&mut runtime, "answer");
    main_mut(&mut runtime).advance();
    settle(&mut runtime);
    assert_eq!(gone(&runtime), Vec::<String>::new());
    assert_eq!(answer(&runtime), "use this ");
    assert_eq!(written(&runtime), "");
    assert_eq!(index(&runtime), 0);
    // Once it is saved, the answer goes with its reference.
    click(&mut runtime, "secure");
    saved(&mut runtime, 1);
    assert!(answer(&runtime).contains(&file(1)), "{}", answer(&runtime));
    main_mut(&mut runtime).advance();
    settle(&mut runtime);
    assert_eq!(index(&runtime), 1);
}

/// Neither the words about something the user has to do nor its "Done" go while a key waits there.
#[test]
fn words_about_what_is_to_be_done_do_not_go_without_their_key() {
    let mut runtime = saving("action-open");
    crate::stands(&mut runtime);
    click(&mut runtime, "pill-answer");
    type_in(&mut runtime, "use this ");
    paste(&mut runtime, &invented());
    assert!(!all_said(&runtime).contains("aQZ7aQZ7"));
    crate::stands(&mut runtime);
    enter_key(&mut runtime);
    click(&mut runtime, "answer");
    click(&mut runtime, "action-done");
    assert_eq!(gone(&runtime), Vec::<String>::new());
    let words = main_of(&runtime).answer_field.text.to_string();
    assert_eq!((words.as_str(), &*written(&runtime)), ("use this ", ""));
    // Once it is saved, they go with its reference.
    click(&mut runtime, "secure");
    saved(&mut runtime, 1);
    crate::stands(&mut runtime);
    click(&mut runtime, "answer");
    let gone = gone(&runtime);
    assert_eq!(gone.len(), 1);
    assert!(gone[0].starts_with("About: ") && gone[0].contains(&file(1)));
    assert!(!gone[0].contains("aQZ7"), "{}", gone[0]);
}

/// Answered on another device, the key waits with the message, where the words go too.
#[test]
fn a_key_of_an_answer_that_is_not_asked_for_waits_with_the_message() {
    let mut runtime = saving("question");
    click(&mut runtime, "pill-answer");
    type_in(&mut runtime, "use this ");
    paste(&mut runtime, &invented());
    crate::requests::change(&mut runtime, "limit", crate::requests::resolve);
    assert_eq!(written(&runtime).trim(), "use this");
    assert!(runtime.find("secure").is_some());
    click(&mut runtime, "message");
    enter_key(&mut runtime);
    assert_eq!(gone(&runtime), Vec::<String>::new());
}

#[test]
fn what_was_typed_into_add_a_secret_goes_with_its_thread() {
    let mut runtime = saving("tools");
    let pane = main_of(&runtime).pane();
    click(&mut runtime, &format!("attach-{pane:?}-trigger"));
    click(&mut runtime, "attach-secret");
    type_in(&mut runtime, &invented());
    main_mut(&mut runtime).open_thread("t2");
    settle(&mut runtime);
    main_mut(&mut runtime).open_thread("t1");
    settle(&mut runtime);
    assert!(runtime.find("add-secret").is_none());
}

#[test]
fn a_shown_key_is_hidden_once_its_thread_was_left() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    paste(&mut runtime, &invented());
    click(&mut runtime, "key-1");
    click(&mut runtime, "show");
    assert!(all_said(&runtime).contains("aQZ7aQZ7"));
    main_mut(&mut runtime).open_thread("t2");
    settle(&mut runtime);
    main_mut(&mut runtime).open_thread("t1");
    settle(&mut runtime);
    assert!(!all_said(&runtime).contains("aQZ7aQZ7"));
    assert!(runtime.find("card-1").is_none());
}

#[test]
fn a_prompt_is_not_put_aside_without_its_key() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    type_in(&mut runtime, "Deploy with this");
    paste(&mut runtime, &invented());
    command(&mut runtime, 's');
    let (title, _) = toasted(&runtime).expect("a notice");
    assert_eq!(title, "Secure or remove pending keys before stashing.");
    assert_eq!(written(&runtime), "Deploy with this");
}

/// The reference goes in as an edit: the caret stays with its words, and undo still works.
#[test]
fn a_saved_key_moves_neither_the_caret_nor_what_can_be_undone() {
    let mut runtime = saving("tools");
    click(&mut runtime, "message");
    type_in(&mut runtime, "abcd");
    paste(&mut runtime, &invented());
    click(&mut runtime, "secure");
    main_mut(&mut runtime).draft.set_caret(2);
    saved(&mut runtime, 1);
    assert_eq!(main_of(&runtime).draft.range(), (2, 2));
    assert!(message(&runtime).starts_with("abcd GITHUB_TOKEN (saved in `"));
    click(&mut runtime, "message");
    for _ in 0..8 {
        command(&mut runtime, 'z');
    }
    assert_eq!(written(&runtime), "");
}

/// The server's own answer is what the message gets.
#[test]
fn a_pasted_key_is_saved_by_the_server() {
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
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    runtime.click("message");
    paste(&mut runtime, &invented());
    until(&mut runtime, "the key waiting", |runtime| {
        runtime.find("secure").is_some()
    });
    runtime.click("secure");
    until(&mut runtime, "the reference", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.draft_words().contains("(saved in `"))
    });
    let words = runtime.state.main().expect("main").draft_words();
    assert!(!words.contains("aQZ7"), "{words}");
    let path = words.split('`').nth(1).expect("a path");
    let kept = std::fs::read_to_string(path).expect("the file");
    assert_eq!(kept, invented());
    drop(runtime);
    tokio.block_on(server.kill());
}
