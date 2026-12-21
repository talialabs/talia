//! Compares derived ids with the output of upstream's own code
//! (`tests/upstream/derive.mjs`).

use serde_json::Value;
use talia_model::*;

fn id<T: TryFrom<String, Error: std::fmt::Debug>>(text: &str) -> T {
    T::try_from(text.to_owned()).expect("an id")
}

#[test]
fn derived_ids_match_upstream() {
    let expected: Value = serde_json::from_str(include_str!("../derive.json")).expect("json");
    let command = id::<CommandId>("command:a b/ü");
    let thread = id::<ThreadId>("thread:1:é");
    let run = derive::run(&thread, 3);
    let driver = id::<ProviderDriverKind>("claudeAgent");
    let instance = id::<ProviderInstanceId>("claude-2");
    let attempt = derive::run_attempt(&run, 2);
    let request = id::<RuntimeRequestId>("q:1");
    let item = "toolu_1:x";
    let actual = [
        (
            "providerSession",
            derive::provider_session(&instance).to_string(),
        ),
        (
            "delegatedTaskNode",
            derive::delegated_task_node(&command).to_string(),
        ),
        (
            "delegatedTaskThread",
            derive::delegated_task_thread(&command).to_string(),
        ),
        (
            "delegatedTaskMessage",
            derive::delegated_task_message(&command).to_string(),
        ),
        (
            "delegatedTaskTurnItem",
            derive::delegated_task_turn_item(&command).to_string(),
        ),
        (
            "createdThreadTurnItem",
            derive::created_thread_turn_item(&command).to_string(),
        ),
        (
            "threadFromProviderThread",
            derive::thread_from_provider_thread(&driver, Some(&instance), "n:1").to_string(),
        ),
        (
            "threadWithoutInstance",
            derive::thread_from_provider_thread(&driver, None, "n:1").to_string(),
        ),
        (
            "subagentThread",
            derive::subagent_thread(&driver, Some(&instance), "n:1", |_| false).to_string(),
        ),
        ("run", run.to_string()),
        ("runAttempt", attempt.to_string()),
        ("rootNode", derive::root_node(&run).to_string()),
        (
            "rootNodeAttempt",
            derive::root_node_attempt(&run, 2).to_string(),
        ),
        (
            "userTurnItem",
            derive::user_turn_item(&id::<MessageId>("m:1")).to_string(),
        ),
        (
            "runSignalTurnItem",
            derive::run_signal_turn_item(&run, "interrupt-request").to_string(),
        ),
        (
            "pendingProviderThread",
            derive::pending_provider_thread(&driver, &attempt).to_string(),
        ),
        (
            "providerThread",
            derive::provider_thread(&driver, Some(&instance), "n:1").to_string(),
        ),
        (
            "reimportedProviderThread",
            derive::reimported_provider_thread(&id::<ProviderThreadId>("p:1"), &thread).to_string(),
        ),
        (
            "providerTurn",
            derive::provider_turn(&driver, "t:1").to_string(),
        ),
        (
            "nodeFromProviderItem",
            derive::node_from_provider_item(&driver, item).to_string(),
        ),
        (
            "messageFromProviderItem",
            derive::message_from_provider_item(&driver, item).to_string(),
        ),
        (
            "turnItemFromProviderItem",
            derive::turn_item_from_provider_item(&driver, item).to_string(),
        ),
        ("approvalNode", derive::approval_node(&request).to_string()),
        (
            "approvalTurnItem",
            derive::approval_turn_item(&request).to_string(),
        ),
    ];
    assert_eq!(actual.len(), expected.as_object().map_or(0, |o| o.len()));
    for (name, value) in actual {
        assert_eq!(expected[name], value, "{name}");
    }
}
