//! A thread's linked pull requests: the panel, the card's other rows, and linking and unlinking.

use std::process::Command;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::client::Event;
use talia_native_client::thread_pulls;
use talia_native_client::{Action, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, beside, enter, scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| one.accessible_name.as_deref() == Some(words))
}

/// The commands sent to the server, with their numbers.
fn commands(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.dispatchCommand" => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

const FIRST: &str = "linked-pull:github.com/harbour/lighthouse#51";
const TIDES: &str = "linked-pull:github.com/harbour/lighthouse#47";

#[test]
fn the_panel_lists_stacks_and_unlinks_from_a_rows_menu() {
    let mut runtime = scene("linked-pulls");
    assert!(runtime.find(FIRST).is_some() && runtime.find(TIDES).is_some());
    assert!(says(&runtime, "#51: Read the fog horn's clock, open"));
    assert!(says(
        &runtime,
        "#39: Say which buoy stopped answering, merged"
    ));
    assert!(says(
        &runtime,
        "Stack of 2: merging a layer lands the ones below it."
    ));
    assert!(says(&runtime, "harbour/lighthouse") || runtime.find("linked-pulls-head").is_some());
    press(
        &mut runtime,
        "pull-menu:github.com/harbour/lighthouse#47-trigger",
    );
    assert!(says(&runtime, "Unlink from thread"));
    press(&mut runtime, "pull-unlink");
    let sent = commands(&runtime);
    let (number, command) = sent.last().expect("a command");
    assert_eq!(command["type"], "thread.pull-request.unlink");
    assert_eq!(command["threadId"], "t1");
    assert_eq!(command["host"], "github.com");
    assert_eq!(command["repository"], "harbour/lighthouse");
    assert_eq!(command["number"], 47);
    let why = Refusal {
        tag: "OrchestrationV2DispatchCommandError".into(),
        text: "Thread t1 is deleted.".into(),
    };
    answer(&mut runtime, *number, Err(why));
    assert_eq!(
        beside::notice(&runtime).as_deref(),
        Some("Could not unlink #47: Thread t1 is deleted.")
    );
}

#[test]
fn a_number_is_linked_as_one_of_the_projects_pull_requests() {
    let mut runtime = scene("link-pull");
    assert!(says(&runtime, "github.com/harbour/lighthouse #63"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let sent = commands(&runtime);
    let (number, command) = sent.last().expect("a command").clone();
    let mut wanted = json!({
        "type": "thread.pull-request.link", "threadId": "t1", "source": "manual",
        "host": "github.com", "repository": "harbour/lighthouse", "number": 63,
        "url": "https://github.com/harbour/lighthouse/pull/63",
    });
    wanted["commandId"] = command["commandId"].clone();
    assert_eq!(command, wanted);
    // Once is enough.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(commands(&runtime).len(), sent.len());
    let why = Refusal {
        tag: "OrchestrationV2DispatchCommandError".into(),
        text: "No.".into(),
    };
    answer(&mut runtime, number, Err(why));
    assert!(runtime.find("link-pull-dialog").is_some() && says(&runtime, "No."));
    press(&mut runtime, "link-pull-submit");
    let (number, _) = commands(&runtime).last().expect("asked again").clone();
    answer(&mut runtime, number, Ok(json!({"sequence": 1})));
    assert!(runtime.find("link-pull-dialog").is_none());
}

#[test]
fn what_names_nothing_is_said_and_not_sent() {
    let mut runtime = scene("linked-pulls");
    press(&mut runtime, "link-pull");
    typed(&mut runtime, "the horn");
    assert!(says(&runtime, "Use a pull request URL, 123, or #123."));
    let before = commands(&runtime).len();
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(commands(&runtime).len(), before);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("link-pull-dialog").is_none());
}

#[test]
fn the_card_shows_the_others_on_asking() {
    let mut runtime = scene("linked-pulls");
    beside::toggle(&mut runtime);
    let row = "card-pull:github.com/harbour/lighthouse#47";
    assert!(runtime.find(row).is_none() && says(&runtime, "Show 3 more pull requests"));
    press(&mut runtime, "card-pulls-more");
    assert!(runtime.find(row).is_some());
    press(&mut runtime, "card-pulls-more");
    assert!(runtime.find(row).is_none());
}

/// The open thread's linked numbers, as the server's list says them.
fn linked(runtime: &Runtime<App>) -> Vec<u64> {
    let main = runtime.state.main();
    let links = main.map(|main| main.linked_pulls()).unwrap_or_default();
    // An unlinked one stays as a dismissed link.
    let mut numbers: Vec<u64> = thread_pulls::visible(&links)
        .map(|link| link.number)
        .collect();
    numbers.sort_unstable();
    numbers
}

#[test]
fn a_real_server_keeps_what_is_linked_and_forgets_what_is_unlinked() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // The project is a checkout of a repository, which a bare number is then one of.
    let project = home.path().join("project");
    std::fs::create_dir_all(&project).expect("the project's folder");
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .arg("-C")
            .arg(&project)
            .args(arguments)
            .env("HOME", home.path())
            .status();
        assert!(done.expect("git runs").success(), "git {arguments:?}");
    };
    git(&["init", "-q"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/harbour/lighthouse.git",
    ]);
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
    until(&mut runtime, "the thread open", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.links_pulls())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_link_dialog();
        if let Some(dialog) = main.link_dialog_mut() {
            dialog.reference.replace_text("#12".to_owned());
        }
    });
    until(&mut runtime, "the project's repository", |runtime| {
        says(runtime, "github.com/harbour/lighthouse #12")
    });
    runtime.click("link-pull-submit");
    until(&mut runtime, "the link", |runtime| linked(runtime) == [12]);
    until(&mut runtime, "the dialog closed", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.link_dialog().is_none())
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let links = main.linked_pulls();
        let which = talia_native::app::thread_pulls::Which::of(&links[0]);
        main.unlink_pull(&which);
    });
    until(&mut runtime, "the link gone", |runtime| {
        linked(runtime).is_empty()
    });
    assert_eq!(main_of(&runtime).notice, None);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_row_of_the_list_dragged_to_the_field_puts_its_chip_there() {
    let mut runtime = scene("linked-pulls");
    let (x, y) = runtime.find(TIDES).expect("the row");
    let (to_x, to_y) = runtime.find("message").expect("the message field");
    runtime.pointer_down(x, y);
    runtime.pointer_move(x - 20.0, y);
    runtime.pointer_move(to_x, to_y);
    settle(&mut runtime);
    assert!(runtime.find("takes-path").is_some());
    runtime.pointer_up(to_x, to_y);
    settle(&mut runtime);
    // The panel keeps the keyboard: the field is that of the conversation beside it.
    let panel = main_of(&runtime);
    let words = panel.with_pane(panel.talk_pane(), talia_native::app::Main::draft_words);
    let words = words.expect("the conversation");
    assert!(words.starts_with("[#47]("), "{words}");
    // What the chip points at goes with the message.
    let panel = main_of(&runtime);
    assert_eq!(panel.context_records(&words).len(), 1, "{words}");
    // Apart from the chip of a question about it, which carries what was asked.
    assert!(words.contains("pr-reference"), "{words}");
    assert!(runtime.find("takes-path").is_none());
}

#[test]
fn a_row_dragged_to_a_side_chats_field_puts_its_chip_in_that_one() {
    let mut runtime = scene("linked-pulls");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["sideChats"] = json!(true);
        main.set_config(&config);
    });
    runtime.click("message");
    crate::enter(&mut runtime, "/side one");
    settle(&mut runtime);
    let (number, payload) = crate::forks::asked(&runtime);
    crate::forks::answered(&mut runtime, number, Ok(json!({"sequence": 1})));
    let child = payload["targetThreadId"]
        .as_str()
        .expect("an id")
        .to_owned();
    crate::forks::side_command::list(&mut runtime, &child);
    // The side chat stands where the list did: it goes below the conversation, so that both are
    // seen.
    let talk = crate::drag::tab(&runtime, "t1").0.frame;
    let below = crate::drag::within(talk, 0.5, 1.0 - 14.0 / (talk.bottom - talk.top));
    let chat_tab = crate::drag::on_tab(&runtime, &format!("side:{child}"));
    crate::drag::drag(&mut runtime, chat_tab, below);
    assert_eq!(
        crate::drag::order(&runtime),
        format!("t1* / side:{child}*! | pull-requests*")
    );
    // While a question waits, the field takes the answer: the chip is for the message.
    let question = crate::forks::side_faults::asked(&[("colour", ["Red", "Blue"])]);
    let waits = crate::forks::side_faults::waits();
    crate::forks::side_faults::hear_of(&mut runtime, &child, &[question], &waits);
    let from = runtime.find(TIDES).expect("the row");
    let to = runtime
        .find(&format!("side-field-{child}"))
        .expect("its field");
    crate::drag::drag(&mut runtime, [from.0, from.1], [to.0, to.1]);
    let chat = main_of(&runtime).side_chat(&child).expect("the side chat");
    assert_eq!(chat.field.text.to_string(), "");
    crate::forks::side_faults::hear_of(&mut runtime, &child, &[], &json!([]));
    let main = main_of(&runtime);
    let chat = main.side_chat(&child).expect("the side chat");
    let words = chat.field.text.to_string();
    assert!(words.starts_with("#47"), "{words}");
    assert_eq!(chat.field.pills().count(), 1);
    assert_eq!(
        main.with_pane(main.talk_pane(), talia_native::app::Main::draft_words)
            .as_deref(),
        Some("")
    );
}
