//! A thread of a linked machine read through the shown server, with made-up answers for each
//! state.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::{Action, Event, News, Refusal};

use crate::window::actions;
use crate::{FRAME, scene, settle};

const ROW: &str = "subagent-open:remote:env-tide:tide-thread";

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| {
        one.accessible_name.is_some_and(|name| name.contains(words))
            || one.text.as_deref().is_some_and(|text| text.contains(words))
    })
}

/// The path of the element that is called so.
fn named(runtime: &Runtime<App>, label: &str) -> String {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.label.as_deref() == Some(label));
    found.expect(label).path.clone()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn follows(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "peerLinks.subscribeThread" => {
            Some((*number, follow.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn heard(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(event);
    });
    settle(runtime);
}

fn streamed(runtime: &mut Runtime<App>, number: u64, news: News) {
    heard(runtime, Event::Streamed { number, news });
}

fn item(id: &str, kind: &str, ordinal: i64, more: Value) -> Value {
    let mut item = json!({"id": id, "type": kind, "runId": "far-run", "ordinal": ordinal,
        "status": "completed"});
    if let (Some(item), Value::Object(more)) = (item.as_object_mut(), more) {
        item.extend(more);
    }
    item
}

fn listed(item: &Value) -> Value {
    json!({"position": 0, "visibility": "local", "sourceThreadId": "tide-thread",
        "sourceItemId": item["id"], "item": item})
}

/// The id `first-words` is also an item of the thread of this window.
fn snapshot() -> Value {
    let items = [
        item(
            "first-words",
            "assistant_message",
            2,
            json!({"text": "High water is at four."}),
        ),
        item(
            "far-command",
            "command_execution",
            3,
            json!({"input": "cat tables/december.txt"}),
        ),
    ];
    let visible: Vec<Value> = items.iter().map(listed).collect();
    json!({"kind": "snapshot", "snapshotSequence": 7,
    "historyCursor": "before", "hasMoreHistory": true,
    "projection": {
        "thread": {"id": "tide-thread", "title": "Tides of December"},
        "runs": [{"id": "far-run", "status": "running"}],
        "turnItems": items, "visibleTurnItems": visible,
    }})
}

/// The panel's row of the task on the machine this app is not paired with, pressed.
fn opened() -> (Runtime<App>, u64) {
    let mut runtime = scene("subagent-panel-linked");
    press(&mut runtime, ROW);
    let follows = follows(&runtime);
    let (number, payload) = follows.last().expect("a stream").clone();
    assert_eq!(payload["environmentId"], "env-tide");
    assert_eq!(payload["threadId"], "tide-thread");
    assert_eq!(payload["acceptTextDeltas"], true);
    (runtime, number)
}

#[test]
fn a_press_on_the_row_reads_the_thread_and_offers_nothing_to_write_in() {
    let (mut runtime, number) = opened();
    assert!(says(&runtime, "Reading from Tide…"));
    assert!(says(&runtime, "Read-only"));
    assert!(says(&runtime, "on Tide"));
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    assert!(says(&runtime, "Tides of December"));
    assert!(says(&runtime, "High water is at four."));
    assert!(says(&runtime, "Working"));
    for label in ["Subagent message", "Side chat message"] {
        let elements = runtime.elements();
        assert!(
            !elements
                .iter()
                .any(|one| one.label.as_deref() == Some(label))
        );
    }
    // Back to the panel: the stream is let go, what was read stays.
    let path = named(&runtime, "Back to subagents");
    press(&mut runtime, &path);
    let gone = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unfollow { number: one } if *one == number));
    assert!(gone);
    press(&mut runtime, ROW);
    assert!(says(&runtime, "High water is at four."));
}

/// A command that another machine's agent wrote is never one press away from this server's shell.
#[test]
fn a_shell_block_of_the_other_machine_is_not_offered_to_be_run() {
    let (mut runtime, number) = opened();
    let words = "```sh\necho far-machine\n```\n";
    let block = item("far-block", "assistant_message", 4, json!({"text": words}));
    let mut snapshot = snapshot();
    let projection = &mut snapshot["projection"];
    for (list, one) in [
        ("turnItems", block.clone()),
        ("visibleTurnItems", listed(&block)),
    ] {
        let list = projection[list].as_array_mut().expect("a list");
        list.push(one);
    }
    streamed(&mut runtime, number, News::Values(vec![snapshot]));
    assert!(says(&runtime, "Copy code"), "the block is drawn");
    assert!(!says(&runtime, "Run in terminal"));
}

#[test]
fn earlier_turns_and_whole_items_are_asked_over_the_link() {
    let (mut runtime, number) = opened();
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    let asked = calls(&runtime, "peerLinks.threadHistoryPage");
    let asked = match asked.first() {
        Some(asked) => asked.clone(),
        None => {
            let path = named(&runtime, "Load earlier turns");
            press(&mut runtime, &path);
            let asked = calls(&runtime, "peerLinks.threadHistoryPage");
            asked.first().expect("a page").clone()
        }
    };
    assert_eq!(asked.1["cursor"], "before");
    assert_eq!(asked.1["environmentId"], "env-tide");
    let older = item(
        "far-older",
        "assistant_message",
        1,
        json!({"text": "I opened the table."}),
    );
    let page = json!({"items": [listed(&older)], "nextCursor": null, "hasMoreHistory": false,
        "snapshotSequence": 7});
    heard(
        &mut runtime,
        Event::Answered {
            number: asked.0,
            answer: Ok(page),
        },
    );
    assert!(says(&runtime, "I opened the table."));

    let command = named_beginning(&runtime, "Ran command");
    press(&mut runtime, &command);
    let asked = calls(&runtime, "peerLinks.threadItem");
    // The id the thread's own machine has, without what this window puts before it.
    assert_eq!(asked[0].1["itemId"], "far-command");
    assert_eq!(asked[0].1["threadId"], "tide-thread");
    assert!(calls(&runtime, "orchestration.getTurnItem").is_empty());
}

fn named_beginning(runtime: &Runtime<App>, beginning: &str) -> String {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| {
        let text = one.text.as_deref();
        text.is_some_and(|text| text.starts_with(beginning) || text.contains("december"))
    });
    found.expect(beginning).path.clone()
}

#[test]
fn what_cannot_be_read_is_said_as_the_web_app_says_it() {
    let (mut runtime, number) = opened();
    let refused = |reason: &str| Refusal {
        tag: "PeerLinkThreadReadError".to_owned(),
        text: json!({"reason": reason, "label": "Tide", "message": "Tide did not answer."})
            .to_string(),
    };
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    streamed(
        &mut runtime,
        number,
        News::Ended(Some(refused("unreachable"))),
    );
    assert!(says(&runtime, "Tide is not answering"));
    assert!(says(&runtime, "Showing what was read before."));
    assert!(says(&runtime, "High water is at four."));
    let before = follows(&runtime).len();
    let path = named(&runtime, "Try again");
    press(&mut runtime, &path);
    runtime.frame(FRAME);
    let again = follows(&runtime);
    assert_eq!(again.len(), before + 1);

    let (number, _) = again[again.len() - 1].clone();
    streamed(
        &mut runtime,
        number,
        News::Ended(Some(refused("unknown_link"))),
    );
    assert!(says(&runtime, "is no longer linked to Tide"));
    let elements = runtime.elements();
    let again = elements
        .iter()
        .any(|one| one.label.as_deref() == Some("Try again"));
    assert!(!again, "a link that is gone does not come back by asking");
}
