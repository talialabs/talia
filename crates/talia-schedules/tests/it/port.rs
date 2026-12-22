//! The tasks through the port of the agent tools.

use serde_json::json;
use talia_kernel::ScheduledTaskTools;

use crate::support::Bench;

#[tokio::test]
async fn an_agent_saves_runs_and_deletes_a_task() {
    let bench = Bench::new("UTC", 1_777_622_400_000).await;
    let tools: &dyn ScheduledTaskTools = &bench.schedules;
    let task = json!({
        "commandId": "agent", "title": "Agent's", "prompt": "Look.", "enabled": true,
        "schedule": {"type": "interval", "everyMs": 3_600_000}, "projectId": "project-a",
        "workspaceStrategy": {"type": "root"},
        "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
        "runtimeMode": "full-access", "interactionMode": "default",
        "createdBy": "agent", "creationSource": "mcp",
    });
    let saved = tools.save_task(task).await.expect("a saved task");
    assert_eq!(saved["id"], "scheduled-task:agent");
    assert_eq!(saved["createdBy"], "agent");
    assert_eq!(tools.list_tasks().await.expect("the tasks"), [saved]);

    let ran = tools
        .run_task_now("scheduled-task:agent")
        .await
        .expect("a run");
    assert_eq!(ran.task["lastRunStatus"], "succeeded");
    assert_eq!(ran.thread_id.expect("a thread").as_str(), "thread-new");
    assert!(!ran.dispatch_failed);

    tools
        .delete_task("scheduled-task:agent")
        .await
        .expect("deleted");
    assert_eq!(
        tools
            .run_task_now("scheduled-task:agent")
            .await
            .expect_err("gone"),
        "Schedule task not found."
    );
}
