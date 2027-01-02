//! A card in the pane without the keyboard: it answers for the thread of its own pane, and what is
//! typed into it goes nowhere else.

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, PaneId, Server};
use talia_native_client::Action;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::forks::side_faults::{hear, item, side_scene};
use crate::mcp_sign_in::press;
use crate::window::main_of;
use crate::{scene, settle, stands};

/// The path of what ends like this in a pane. Parts without a name are left out of the ending.
fn path_in(runtime: &Runtime<App>, pane: PaneId, holds: &str, end: &str) -> String {
    let place = main_of(runtime).pane_ref(pane).expect("a pane").place();
    let inside = format!("pane:{place}/");
    let found = runtime.elements().into_iter().find(|element| {
        let path = &element.path;
        path.contains(&inside) && path.contains(holds) && path.ends_with(end)
    });
    found
        .unwrap_or_else(|| panic!("nothing {holds} {end} in the pane"))
        .path
}

fn sent(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    let Server::Scripted(actions) = &main_of(runtime).server else {
        panic!("a scripted server");
    };
    let calls = actions.iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
        _ => None,
    });
    calls.collect()
}

#[test]
fn a_card_beside_answers_for_its_own_thread() {
    let mut runtime = scene("beside-cards");
    let left = main_of(&runtime).pane();
    let right = main_of(&runtime).pane_of("t3").expect("the right pane");
    assert_ne!(left, right);

    // Typed in the pane that did not have the keyboard: the press gives it.
    let field = path_in(&runtime, right, "/secret/fields/field-0/", "/input");
    runtime.click(&field);
    settle(&mut runtime);
    for letter in "hush-9".chars() {
        runtime.key(Key::Text(letter.to_string()).into());
    }
    settle(&mut runtime);
    let save = path_in(&runtime, right, "/secret/", "save");
    runtime.click(&save);
    settle(&mut runtime);
    assert_eq!(
        sent(&runtime, "secrets.answerRequest"),
        [json!({"threadId": "t3", "turnItemId": "secret-beside",
            "answer": {"type": "save", "secret": "hush-9"}})]
    );
    let main = main_of(&runtime);
    assert_eq!(main.pane(), right);
    assert_eq!(&*main.draft.text, "");
    let other = main.pane_ref(left).expect("the left pane");
    assert!(other.secrets.form("secret-beside").is_none(), "left pane");
    assert_eq!(&*other.draft.text, "");

    // One card at a time stands over the field: on to the one that asks for a link.
    let next = path_in(&runtime, right, "pill:", "/ask-after");
    runtime.click(&next);
    settle(&mut runtime);
    // Its dialog is drawn for the pane with the keyboard, so opening it takes that.
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .focus_pane(left);
    settle(&mut runtime);
    let review = path_in(&runtime, right, "/link", "review");
    runtime.click(&review);
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!((main.pane(), main.thread_id()), (right, Some("t3")));
    assert!(main.link_cards.dialog().is_some());
    // And it goes when the keyboard does.
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .focus_pane(left);
    settle(&mut runtime);
    let main = main_of(&runtime);
    let right = main.pane_ref(right).expect("the right pane");
    assert!(right.link_cards.dialog().is_none());
}

/// Two panes each ask for a secret: the line of each leads to the field of its own pane.
#[test]
fn of_two_panes_that_ask_for_a_secret_each_gets_its_own_words() {
    let mut runtime = scene("beside-cards");
    let left = main_of(&runtime).pane();
    let right = main_of(&runtime).pane_of("t3").expect("the right pane");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut asked = (view.beside["t3"].thread.items.iter())
            .find(|item| item.id == "secret-beside")
            .map(|item| Item::clone(item))
            .expect("the card of the right");
        asked.id = "secret-left".to_owned();
        if let Kind::Secret(asked) = &mut asked.kind {
            asked.thread = "t1".to_owned();
        }
        let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
        let items = thread.items.iter().cloned();
        thread.items = items.chain([Arc::new(asked)]).collect();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(&mut runtime);

    // The keyboard is on the left when the line of the right is pressed.
    for (pane, words) in [(right, "for-right"), (left, "for-left")] {
        if pane == left {
            // Opened, the pill lies over the line.
            let pill = path_in(&runtime, pane, "", "/pill-line");
            runtime.click(&pill);
            settle(&mut runtime);
        }
        let line = path_in(&runtime, pane, "/card-waits", "card-waits");
        runtime.click(&line);
        settle(&mut runtime);
        let field = path_in(&runtime, pane, "/secret/fields/field-0/", "/input");
        runtime.click(&field);
        for letter in words.chars() {
            runtime.key(Key::Text(letter.to_string()).into());
        }
        settle(&mut runtime);
        let save = path_in(&runtime, pane, "/secret/", "save");
        runtime.click(&save);
        settle(&mut runtime);
    }
    assert_eq!(
        sent(&runtime, "secrets.answerRequest"),
        [
            json!({"threadId": "t3", "turnItemId": "secret-beside",
                "answer": {"type": "save", "secret": "for-right"}}),
            json!({"threadId": "t1", "turnItemId": "secret-left",
                "answer": {"type": "save", "secret": "for-left"}}),
        ]
    );
}

/// A card that waits can still be answered after a look at another server.
#[test]
fn every_card_that_waits_can_be_answered_after_another_server_was_shown() {
    let back = |name: &str| {
        let mut runtime = scene(name);
        runtime.update(talia_native::app::App::look_away_and_back);
        settle(&mut runtime);
        runtime
    };
    let mut runtime = back("secret");
    // What asks over the message field hears the pointer once it stands still.
    stands(&mut runtime);
    press(&mut runtime, "Decline");
    assert_eq!(sent(&runtime, "secrets.answerRequest").len(), 1);

    let mut runtime = back("handoff-card");
    press(&mut runtime, "Not now");
    assert_eq!(sent(&runtime, "threadHandoff.cancel").len(), 1);

    let mut runtime = back("link");
    press(&mut runtime, "Review link…");
    assert!(main_of(&runtime).link_cards.dialog().is_some());

    let mut runtime = back("mcp-sign-in");
    press(&mut runtime, "Sign in");
    assert!(main_of(&runtime).mcp.dialog().is_some());
}

/// A side chat's own agent asks: its cards are answered there, for its thread.
#[test]
fn a_card_of_a_side_chat_is_answered_in_the_side_chat() {
    let mut runtime = side_scene("tools");
    // Its server links to others: without that a move can be neither made nor declined.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"]["capabilities"]["peerLinks"] = json!(true);
        main.set_config(&config);
    });
    let mut items = [
        item(
            "token",
            "secret_request",
            json!({"secretStatus": "pending", "label": "A token", "reason": "To try it"}),
        ),
        item(
            "move",
            "handoff_request",
            json!({"handoffStatus": "pending"}),
        ),
        item(
            "reach",
            "link_request",
            json!({"linkStatus": "pending", "reason": "To deploy",
                "url": "https://studio.tail.example/pair"}),
        ),
        item(
            "notice",
            "system_notice",
            json!({"providerThreadId": "p", "message": "logs needs a sign-in",
                "mcpSignIn": {"server": "logs", "requested": true}}),
        ),
    ];
    for item in &mut items {
        item["threadId"] = json!("thread-aside");
    }
    hear(&mut runtime, &items, &json!([]));

    press(&mut runtime, "Decline");
    let answers = sent(&runtime, "secrets.answerRequest");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0]["threadId"], "thread-aside");
    assert_eq!(answers[0]["turnItemId"], "token");

    press(&mut runtime, "Not now");
    let answers = sent(&runtime, "threadHandoff.cancel");
    assert_eq!(
        answers,
        [json!({"threadId": "thread-aside", "turnItemId": "move"})]
    );

    press(&mut runtime, "Review link…");
    assert!(main_of(&runtime).link_cards.dialog().is_some());
    press(&mut runtime, "Cancel");

    press(&mut runtime, "Sign in");
    assert!(main_of(&runtime).mcp.dialog().is_some());
}
