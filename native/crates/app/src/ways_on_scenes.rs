//! What went wrong in a thread, each with its way on: a server that needs a sign-in, a page that
//! could not be fetched, a subagent that has ended and a provider's raw error (`scenes.rs`).

use serde_json::json;
use talia_native_client::thread::{RunStatus, ThreadFold};

use crate::app::App;
use crate::scenes::{show, thread_of};

pub(crate) fn wrong(app: &mut App, dark: bool) {
    let error = concat!(
        "API Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",",
        "\"message\":\"The lamp room is overloaded.\"},\"request_id\":\"req_made_up\"}"
    );
    let at = |minute: u32| format!("2026-07-27T09:{minute:02}:00.000Z");
    let turn = json!([
        {"id": "ask", "ordinal": 1, "type": "user_message", "status": "completed",
            "inputIntent": "turn_start", "text": "What do the tide tables say of tonight?"},
        {"id": "signs", "ordinal": 2, "type": "system_notice", "status": "completed",
            "level": "warning", "message": "The MCP server tides needs a sign-in.",
            "threadId": "t1", "providerThreadId": "provider-1", "updatedAt": at(2),
            "mcpSignIn": {"server": "tides"}},
        {"id": "page", "ordinal": 3, "type": "web_search", "status": "failed",
            "patterns": ["https://tides.example/tonight"],
            "results": [{"url": "https://tides.example/tonight",
                "snippet": "Request failed with status code 503"}]},
        {"id": "ended", "ordinal": 4, "type": "notification", "status": "completed",
            "startedAt": at(9), "completedAt": at(9), "outcome": "completed",
            "summary": "Subagent \"Read the tide log\" finished",
            "source": {"kind": "subagent", "childThreadId": "thread:subagent:t9"}},
        {"id": "error", "ordinal": 5, "type": "error", "status": "failed",
            "message": error, "failure": {"class": "provider_error", "message": error}},
    ]);
    let mut turn = turn;
    let items = turn.as_array_mut().into_iter().flatten().map(|item| {
        item["runId"] = "r1".into();
        item["nodeId"] = "node".into();
        json!({"position": 0, "visibility": "local", "item": item.clone()})
    });
    let rows: Vec<_> = items.collect();
    let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
        "runs": [{"id": "r1", "ordinal": 1, "status": "failed", "rootNodeId": "node"}],
        "subagents": [{"id": "s1", "status": "completed", "childThreadId": "thread:subagent:t9",
            "threadId": "t1", "runId": "r1", "origin": "provider_native", "driver": "claudeAgent",
            "providerInstanceId": "claudeAgent", "model": "claude-sonnet-5-5",
            "title": "Read the tide log",
            "result": "High water is at 22:14.\n\nThe log has no gaps since Monday.",
            "startedAt": at(5), "completedAt": at(8)}],
        "turnItems": turn, "visibleTurnItems": rows}});
    let mut fold = ThreadFold::new("t1");
    let read = serde_json::from_value(snapshot).ok();
    let read = read.is_some_and(|snapshot| fold.apply(snapshot).is_ok());
    debug_assert!(read, "the made-up turn is one the client reads");
    let items = fold.view().items.to_vec();
    show(app, dark, thread_of(items, &[("r1", RunStatus::Failed)]));
    // The settings of a server that knows which notices are put away.
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["settings"]["dismissedMcpSignIns"] = json!([]);
        main.set_config(&config);
    }
}
