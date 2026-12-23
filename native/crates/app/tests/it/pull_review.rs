//! What is done with a pull request from the list: quick actions and the menu of forges.

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::notices::Kind;
use talia_native::issues_scenes;
use talia_native_client::{NOT_REACHED, Refusal};

use crate::pulls::{asked, press, row};
use crate::window::main_of;
use crate::{scene, settle};

fn answered(runtime: &mut Runtime<App>, method: &str, value: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, value);
    settle(runtime);
}

fn speed(runtime: &mut Runtime<App>, held: bool) {
    runtime.state.main_mut().expect("main").set_pull_speed(held);
    settle(runtime);
}

fn button(action: &str, number: u64) -> String {
    format!("pull-quick:{action}:github.com:Harbour/Lighthouse#{number}")
}

fn told(runtime: &Runtime<App>) -> Vec<(Kind, String, Option<String>)> {
    main_of(runtime).notices_said()
}

/// A detail that may be merged.
fn detail(stack_actions: bool) -> Value {
    json!({
        "state": "open", "isDraft": false, "mergeability": "mergeable", "headSha": "4f1c2ab",
        "capabilities": {"actions": ["merge"], "mergeMethods": ["merge", "squash"],
            "stackActions": stack_actions},
        "viewerPermissions": {"actions": ["merge"]},
        "mergeCapabilities": {"merge": true, "squash": true},
    })
}

#[test]
fn shift_shows_what_a_row_can_do_and_one_press_does_it_once() {
    let mut runtime = scene("pulls-quick");
    assert!(runtime.find(&button("close", 44)).is_some());
    assert!(runtime.find(&button("merge", 44)).is_some());
    // A draft is offered to be made ready, not merged.
    assert!(runtime.find(&button("ready", 40)).is_some());
    assert!(runtime.find(&button("merge", 40)).is_none());
    speed(&mut runtime, false);
    assert!(runtime.find(&button("close", 44)).is_none());

    speed(&mut runtime, true);
    press(&mut runtime, &button("close", 44));
    // The row's own press did not open it.
    assert!(main_of(&runtime).pulls.chosen().is_none());
    press(&mut runtime, &button("close", 44));
    let sent = asked(&runtime, "pullRequests.runAction");
    assert_eq!(
        sent,
        [
            json!({"projectId": "p1", "host": "github.com", "repository": "Harbour/Lighthouse",
            "number": 44, "action": "close"})
        ]
    );
    // What runs stays shown when Shift is let go.
    speed(&mut runtime, false);
    assert!(runtime.find(&button("close", 44)).is_some());
    let lists = asked(&runtime, "pullRequests.invalidate").len();
    answered(&mut runtime, "pullRequests.runAction", Ok(Value::Null));
    assert!(runtime.find(&button("close", 44)).is_none());
    assert_eq!(
        told(&runtime)
            .last()
            .map(|(kind, title, _)| (*kind, title.as_str())),
        Some((Kind::Success, "Pull request closed"))
    );
    assert_eq!(asked(&runtime, "pullRequests.invalidate").len(), lists + 1);
}

#[test]
fn a_quick_merge_reads_it_first_and_names_the_head_it_read() {
    let mut runtime = scene("pulls-quick");
    press(&mut runtime, &button("merge", 44));
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    answered(&mut runtime, "pullRequests.detail", Ok(detail(true)));
    answered(&mut runtime, "pullRequests.stack", Ok(Value::Null));
    let sent = asked(&runtime, "pullRequests.runAction");
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["action"], "merge");
    assert_eq!(sent[0]["mergeMethod"], "merge");
    assert_eq!(sent[0]["expectedHeadSha"], "4f1c2ab");
    answered(
        &mut runtime,
        "pullRequests.runAction",
        Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke.".to_owned(),
        }),
    );
    let last = told(&runtime).pop().expect("a notice");
    assert_eq!(last.1, "No answer came; it may have been done");
}

#[test]
fn a_stack_is_not_merged_from_its_row() {
    let mut runtime = scene("pulls-quick");
    press(&mut runtime, &button("merge", 44));
    answered(&mut runtime, "pullRequests.detail", Ok(detail(true)));
    answered(
        &mut runtime,
        "pullRequests.stack",
        Ok(json!({"entries": []})),
    );
    assert!(asked(&runtime, "pullRequests.runAction").is_empty());
    let last = told(&runtime).pop().expect("a notice");
    assert_eq!(last.1, "Could not merge this pull request");
    assert_eq!(
        last.2.as_deref(),
        Some("#44: Open this pull request to merge its stack.")
    );
    // The row offers it again.
    assert!(runtime.find(&button("merge", 44)).is_some());
}

#[test]
fn the_list_is_narrowed_to_one_forge_and_the_others_stay_offered() {
    let mut runtime = scene("pulls-forges");
    assert!(runtime.find("pull-host-off:git.example.invalid").is_some());
    press(&mut runtime, "pull-host:github.com");
    let list = asked(&runtime, "pullRequests.list");
    assert_eq!(list.last().expect("a list")["host"], "github.com");
    assert!(runtime.find(&row(44)).is_some());
    press(&mut runtime, "pull-host");
    assert!(runtime.find("pull-host-off:git.example.invalid").is_some());
    press(&mut runtime, "pull-host:all");
    let list = asked(&runtime, "pullRequests.list");
    assert_eq!(list.last().expect("a list").get("host"), None);
}
