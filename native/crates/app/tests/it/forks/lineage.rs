//! The card's "Lineage": relatives, merging a fork back, disconnecting the agent's session.

use serde_json::json;
use talia_native_client::Refusal;

use super::{answered, asked};
use crate::window::{actions, main_of};
use crate::{scene, settle};

fn refusal() -> Refusal {
    Refusal {
        tag: "OrchestrationDispatchCommandError".into(),
        text: "Thread t1 was deleted.".into(),
    }
}

#[test]
fn a_thread_lists_its_relatives_and_each_is_a_way_there() {
    let mut runtime = scene("lineage");
    let parent = runtime.find("relative-t2").expect("the parent");
    let fork = runtime.find("relative-t4").expect("the fork");
    assert!(parent.1 < fork.1, "the parent comes first");
    runtime.click("lineage-heading");
    settle(&mut runtime);
    assert!(runtime.find("relative-t2").is_none());
    runtime.click("lineage-heading");
    settle(&mut runtime);
    runtime.click("relative-t4");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
}

#[test]
fn a_fork_is_merged_back_and_a_failure_is_said() {
    let mut runtime = scene("lineage");
    runtime.click("merge-back");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(payload["type"], "thread.merge_back");
    assert_eq!(payload["sourceThreadId"], "t1");
    assert_eq!(payload["targetThreadId"], "t2");
    assert_eq!(
        payload["sourcePoint"],
        json!({"type": "run", "runId": "r1"})
    );
    // Under way, a second press asks nothing.
    let sent = actions(&runtime).len();
    runtime.click("merge-back");
    settle(&mut runtime);
    assert_eq!(actions(&runtime).len(), sent);

    answered(&mut runtime, number, Err(refusal()));
    assert_eq!(
        main_of(&runtime).notice.as_deref(),
        Some("Could not merge back")
    );
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    runtime.click("merge-back");
    settle(&mut runtime);
    let (number, _) = asked(&runtime);
    answered(&mut runtime, number, Ok(json!({"sequence": 2})));
    assert_eq!(main_of(&runtime).thread_id(), Some("t2"));
}

#[test]
fn every_session_is_disconnected_in_turn() {
    let mut runtime = scene("lineage");
    runtime.click("lineage-actions");
    settle(&mut runtime);
    runtime.click("disconnect-session");
    settle(&mut runtime);
    let (first, payload) = asked(&runtime);
    assert_eq!(payload["type"], "provider-session.detach");
    assert_eq!(payload["providerSessionId"], "s0");
    assert_eq!(payload["reason"], "client-requested");
    answered(&mut runtime, first, Ok(json!({"sequence": 2})));
    let (second, payload) = asked(&runtime);
    assert_eq!(payload["providerSessionId"], "s1");
    answered(&mut runtime, second, Err(refusal()));
    assert_eq!(
        main_of(&runtime).notice.as_deref(),
        Some("Could not disconnect agent session")
    );
}

#[test]
fn a_relative_the_list_does_not_have_is_asked_for() {
    for gone in [false, true] {
        let mut runtime = scene("lineage-unlisted");
        let (number, payload) = asked(&runtime);
        assert_eq!(payload, json!({"threadIds": ["put-away"]}));
        let titles = if gone {
            json!({})
        } else {
            json!({"put-away": "An archived thread"})
        };
        answered(&mut runtime, number, Ok(titles));
        assert_eq!(runtime.find("relative-put-away").is_none(), gone);
    }
}
