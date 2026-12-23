//! The card's "Lineage": relatives, merging a fork back, disconnecting the agent's session.

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::app::right::Surface;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Action, NOT_REACHED, Refusal};

use super::{answered, asked};
use crate::window::{actions, main_of, toast, toasted};
use crate::{scene, settle};

fn refusal() -> Refusal {
    Refusal {
        tag: "OrchestrationV2DispatchCommandError".into(),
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
    assert_eq!(toasted(&runtime), toast("Could not merge back", ""));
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
    let said = toast("Could not disconnect agent session", "");
    assert_eq!(toasted(&runtime), said);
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

#[test]
fn a_thread_lists_its_subagents_and_stops_one_of_them() {
    let mut runtime = scene("subagent-card");
    let row = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements().into_iter();
        { all }.find(|one| one.key.as_deref() == Some(key))
    };
    let previous = row(&runtime, "lineage-previous").expect("the earlier ones");
    assert_eq!(previous.label.as_deref(), Some("4 previous agents"));
    // The one of a linked machine counts too. Those at work are there; the earlier ones, and one that a subagent started, are not.
    for (thread, shown) in [
        ("oil", true),
        ("wick", true),
        ("lamp", false),
        ("tank", false),
    ] {
        let key = format!("agent-open:thread:{thread}-thread");
        assert_eq!(runtime.find(&key).is_some(), shown, "{thread}");
    }

    runtime.click("agent-stop:thread:oil-thread");
    settle(&mut runtime);
    let (number, payload) = asked(&runtime);
    assert_eq!(payload["type"], "subagent.stop");
    assert_eq!(payload["threadId"], "t1");
    assert_eq!(payload["runId"], "r1");
    assert_eq!(payload["subagentId"], "oil");
    // The server runs it in a thread of its own, which is stopped too.
    let stopped = |one: &Action| matches!(one, Action::Stop { thread } if thread == "oil-thread");
    assert!(actions(&runtime).iter().any(stopped));
    // Until the server has answered, no other is stopped.
    let other = "agent-stop:thread:wick-thread";
    assert!(row(&runtime, other).expect("its Stop").disabled);
    answered(&mut runtime, number, Ok(json!({"sequence": 3})));
    assert!(!row(&runtime, other).expect("its Stop").disabled);

    runtime.click("lineage-previous");
    settle(&mut runtime);
    for thread in ["lamp", "glass", "log"] {
        let key = format!("agent-open:thread:{thread}-thread");
        assert!(runtime.find(&key).is_some(), "{thread}");
    }
    runtime.click("agent-open:thread:wick-thread");
    settle(&mut runtime);
    let beside = Surface::Side("wick-thread".into());
    assert_eq!(main_of(&runtime).surface(), Some(&beside));
}

#[test]
fn a_title_that_could_not_be_read_without_a_connection_is_read_on_the_next() {
    let mut runtime = scene("lineage-unlisted");
    let reads = |runtime: &Runtime<App>| {
        let calls = actions(runtime).iter();
        let titles = calls.filter(|action| {
            matches!(action, Action::Call { call, .. }
                if call.method == "orchestration.getThreadTitles")
        });
        titles.count()
    };
    let (number, _) = asked(&runtime);
    let unread = Refusal {
        tag: NOT_REACHED.into(),
        text: "Not connected.".into(),
    };
    answered(&mut runtime, number, Err(unread));
    let show = |runtime: &mut Runtime<App>, connection: Connection| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.connection = connection;
            main.show_at_once(view);
        });
        settle(runtime);
    };
    show(
        &mut runtime,
        Connection::Waiting {
            failures: 1,
            reason: "It did not answer".into(),
        },
    );
    assert_eq!(reads(&runtime), 1);
    show(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(reads(&runtime), 2);
}

#[test]
fn relatives_on_linked_machines_are_listed_and_each_opens_where_it_can() {
    let mut runtime = scene("lineage-remote");
    let label = |runtime: &Runtime<App>, key: &str| {
        let elements = runtime.elements();
        let one = elements.iter().find(|one| one.key.as_deref() == Some(key));
        one.expect(key).label.clone().expect("a label")
    };
    let parent = label(&runtime, "lineage-parent");
    assert_eq!(parent, "Plan the survey on Reef");
    // The paired machine's title for the thread it runs is the row's.
    let paired = "agent-open:remote:env-reef:reef-thread";
    assert!(label(&runtime, paired).starts_with("Sound the reef"));
    let other = "agent-open:remote:env-tide:tide-thread";
    let found = runtime.find("lineage-parent").expect("the parent");
    assert!(found.1 < runtime.find(paired).expect("a child").1);

    runtime.click("lineage-parent");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("reef-plan"));

    // One on a machine that is not paired is read in a tab beside the thread.
    let mut runtime = scene("lineage-remote");
    runtime.click("lineage-previous");
    settle(&mut runtime);
    runtime.click(other);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert!(matches!(
        main_of(&runtime).surface(),
        Some(Surface::Linked { .. })
    ));
}

#[test]
fn a_parent_on_a_machine_that_is_not_paired_is_named_and_not_opened() {
    let mut runtime = scene("lineage-remote-away");
    runtime.click("lineage-parent");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    assert_eq!(main_of(&runtime).notice, None);
}
