//! Groups of threads: their entries in a row's menu and the window about a group.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::{Action, Event, Refusal};

use crate::threads::{asked, choose, right_click};
use crate::window::{actions, toast, toasted};
use crate::{enter, scene, settle};

/// The commands that were sent, without their ids.
fn sent(runtime: &Runtime<App>) -> Vec<Value> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.payload["type"] == "thread.group.set" => {
            let mut payload = call.payload.clone();
            payload.as_object_mut()?.remove("commandId");
            Some(payload)
        }
        _ => None,
    });
    calls.collect()
}

fn answer(runtime: &mut Runtime<App>, answer: Result<Value, Refusal>) {
    let (number, _) = asked(runtime, "orchestration.dispatchCommand").expect("a command");
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered { number, answer });
    });
    settle(runtime);
}

fn entries(runtime: &Runtime<App>) -> Vec<String> {
    (runtime.elements().iter())
        .filter(|one| one.role == "menuitem")
        .filter_map(|one| one.accessible_name.clone())
        .collect()
}

fn dialog_open(runtime: &Runtime<App>) -> bool {
    runtime.find("thread-group-dialog").is_some()
}

fn refusal() -> Result<Value, Refusal> {
    Err(Refusal {
        tag: String::new(),
        text: "It is away.".into(),
    })
}

#[test]
fn a_server_with_groups_off_offers_none() {
    let mut runtime = scene("tools");
    right_click(&mut runtime, "t1");
    let offered = entries(&runtime);
    assert!(
        offered.iter().any(|entry| entry == "Rename…"),
        "{offered:?}"
    );
    assert!(
        !offered
            .iter()
            .any(|entry| entry.contains("group") || entry == "Organize"),
        "{offered:?}"
    );
}

#[test]
fn a_thread_is_put_into_a_new_group_from_its_menu() {
    let mut runtime = scene("thread-groups");
    right_click(&mut runtime, "t1");
    choose(&mut runtime, "Add to group…");
    assert!(dialog_open(&runtime));
    enter(&mut runtime, "Fog");
    settle(&mut runtime);
    let commands = sent(&runtime);
    assert_eq!(commands.len(), 1, "{commands:?}");
    assert_eq!(commands[0]["threadId"], "t1");
    assert_eq!(commands[0]["group"]["name"], "Fog");
    assert_eq!(commands[0]["expectedGroup"], Value::Null);

    // It stays for another try until the server has taken it.
    answer(&mut runtime, refusal());
    assert!(dialog_open(&runtime));
    assert_eq!(
        toasted(&runtime),
        toast("Some threads could not be updated", "It is away.")
    );
    runtime.click("thread-group-confirm");
    settle(&mut runtime);
    assert_eq!(sent(&runtime).len(), 2);
    answer(&mut runtime, Ok(Value::Null));
    assert!(!dialog_open(&runtime));
}

#[test]
fn a_thread_joins_a_group_there_is_and_leaves_it() {
    let mut runtime = scene("thread-group-add");
    // The name as it is typed is that group's, so it is that one and not another of its name.
    enter(&mut runtime, "harbour");
    settle(&mut runtime);
    assert_eq!(
        sent(&runtime),
        [json!({"type": "thread.group.set", "threadId": "t1",
                "group": {"id": "g-harbour", "name": "Harbour"}, "expectedGroup": null})]
    );
    answer(&mut runtime, Ok(Value::Null));
    assert!(!dialog_open(&runtime));

    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Organize");
    choose(&mut runtime, "Remove from group");
    assert_eq!(
        sent(&runtime).last(),
        Some(
            &json!({"type": "thread.group.set", "threadId": "t3", "group": null,
                     "expectedGroup": {"id": "g-lamps", "name": "Lamps"}})
        )
    );
}

#[test]
fn a_group_is_renamed_for_every_thread_in_it() {
    let mut runtime = scene("thread-group-edit");
    // The old name is there to be written over.
    for _ in 0.."Lamps".len() {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    enter(&mut runtime, "Wicks");
    settle(&mut runtime);
    let commands = sent(&runtime);
    let threads: Vec<&Value> = commands.iter().map(|one| &one["threadId"]).collect();
    assert_eq!(threads, ["t2", "t3"]);
    for command in &commands {
        assert_eq!(command["group"], json!({"id": "g-lamps", "name": "Wicks"}));
        assert_eq!(command["expectedGroup"]["name"], "Lamps");
    }
}
