//! What a session may do with the files its messages name.

use talia_provider::RuntimePolicy;

use super::*;

/// Whether a thread that asks reads the attachments without a question, on a
/// server that has `saved` these approvals.
async fn reads_freely(owned: bool, saved: Value) -> bool {
    let second = Second::on(Arc::default(), owned).await;
    second.server.world().saved = saved;
    let asks = RuntimePolicy {
        runtime_mode: serde_json::from_value(json!("approval-required")).unwrap(),
        ..policy()
    };
    let made = second.runtime.ensure_thread(EnsureThread {
        thread_id: serde_json::from_value(json!("asks")).unwrap(),
        title: None,
        model_selection: selection(),
        runtime_policy: asks,
        provider_session_id: None,
        existing: None,
        force_new: false,
    });
    let made = tokio::time::timeout(Duration::from_secs(20), made);
    made.await.expect("no thread was made").unwrap();
    let rules = second.server.world().rules.clone();
    let folder = format!("{}/*", second.home.path().display());
    let rules = rules.as_array().unwrap();
    let is = |action: &str, effect: &str| {
        rules.contains(&json!({"action": action, "resource": folder, "effect": effect}))
    };
    let free = is("external_directory", "allow");
    assert_eq!(free, is("edit", "ask"));
    free
}

#[tokio::test]
async fn the_attachments_are_read_without_a_question() {
    assert!(reads_freely(true, json!([])).await);
    let read = json!([{"id": "psv_1", "projectID": "p", "action": "read", "resource": "*"}]);
    assert!(reads_freely(true, read).await);
    // Somebody else's server may not share the folder.
    assert!(!reads_freely(false, json!([])).await);
}

/// They answer over the rules of the session, so that nothing would ask before
/// a file there is changed.
#[tokio::test]
async fn approvals_that_opencode_saved_leave_the_question() {
    for action in ["edit", "shell", "*"] {
        let saved = json!([{"id": "psv_1", "projectID": "p", "action": action, "resource": "*"}]);
        assert!(!reads_freely(true, saved).await, "{action}");
    }
    assert!(!reads_freely(true, json!("nonsense")).await);
}
