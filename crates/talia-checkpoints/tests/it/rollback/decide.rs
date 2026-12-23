//! Both commands on every answer of `decide.mjs`: the same events and effects,
//! or the same refusal.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_checkpoints::{RollbackCommands, RollbackServices};
use talia_contracts::stored;
use talia_kernel::testing::UpsertOverlay;
use talia_kernel::{
    Cause, CommandHandler, CommandTable, Decide, DispatchError, Env, ImportedWork, KeyedLocks,
    Overlay, Plan, ProjectFolders, Reads,
};
use talia_model::*;
use talia_prims::ManualClock;

use super::world::{Drawn, Threads, answer, names, parse, services};
use crate::imported::All;

fn plan_json(plan: &Plan) -> Value {
    assert!(plan.cancel_effects.is_none());
    let effects = plan.effects.iter().map(|effect| {
        json!({
            "id": effect.id,
            "commandId": effect.command_id,
            "threadId": effect.thread_id,
            "request": effect.request,
        })
    });
    json!({
        "events": stored::to_value(&plan.events).unwrap(),
        "effects": effects.collect::<Vec<_>>(),
    })
}

/// An error as `upstream-decide` describes one.
fn error_json(error: &DispatchError) -> Value {
    let (tag, cause) = match error {
        DispatchError::Dispatch { cause, .. } => ("OrchestratorDispatchError", cause),
        DispatchError::Adapter { cause, .. } => ("OrchestratorProviderAdapterError", cause),
        DispatchError::Rejected { cause, .. } => ("OrchestratorCommandRejectedError", cause),
        other => panic!("{other:?}"),
    };
    let mut out = json!({ "tag": tag, "message": error.to_string() });
    if let Some(cause) = cause {
        out["cause"] = json!(cause.to_string());
    }
    out
}

async fn decide(answer: &Value, imported: Want<dyn ImportedWork>) -> Result<Plan, DispatchError> {
    decide_with(answer, imported, None).await
}

async fn decide_with(
    answer: &Value,
    imported: Want<dyn ImportedWork>,
    projects: Option<Want<dyn ProjectFolders>>,
) -> Result<Plan, DispatchError> {
    let sent = answer["command"].clone();
    let command = match serde_json::from_value::<ClientCommand>(sent.clone()) {
        Ok(command) => Command::from(command),
        // The failure is the server's own command.
        Err(_) => Command::from(parse::<InternalCommand>(&sent)),
    };
    let now: Timestamp = parse(&answer["now"]);
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(Drawn::by(&answer["plan"]["events"])),
    };
    let reads: Arc<dyn Reads> = Arc::new(Threads::of(answer));
    let overlay: Arc<dyn Overlay> = Arc::new(UpsertOverlay);
    let commands = CommandTable::default();
    let locks = KeyedLocks::default();
    let lock = locks.thread(command.thread_id().clone()).await;
    let mut cx = Decide::new(&lock, &env, &reads, &overlay, &commands);
    let mut services = RollbackServices {
        imported,
        ..services(answer, "/workspace", None, None)
    };
    if let Some(projects) = projects {
        services.projects = projects;
    }
    let handler = RollbackCommands::new(services);
    handler.decide(&mut cx, &command).await?;
    Ok(cx.plan)
}

/// What the case came to, and what upstream came to.
async fn both(name: &str) -> (Value, Value) {
    let answer = answer("decide", name, "/workspace");
    let mut upstream = answer["result"].clone();
    let nothing = json!({ "events": [], "effects": [] });
    let theirs = if upstream.get("ok").is_some() {
        answer["plan"].clone()
    } else if upstream["error"]["cause"] == "Command produced no domain events." {
        // Upstream's store refuses a command that changes nothing; here that is
        // the engine's to refuse.
        nothing
    } else {
        let error = upstream["error"].as_object_mut().unwrap();
        error.remove("fields");
        // A cause that is an error of its own reads as its message.
        if let Some(message) = error["cause"].get("message").cloned() {
            error.insert("cause".to_owned(), message);
        }
        upstream["error"].take()
    };
    let ours = match decide(&answer, Want::absent()).await {
        Ok(plan) => plan_json(&plan),
        Err(error) => error_json(&error),
    };
    (ours, theirs)
}

#[tokio::test]
async fn as_upstream_decides() {
    let names = names("decide");
    assert!(names.len() > 60, "{names:?}");
    let mut wrong = Vec::new();
    for name in names {
        // Names the case when a fake panics.
        println!("{name}");
        let (ours, theirs) = both(&name).await;
        if ours != theirs {
            wrong.push(format!("{name}\n  ours:   {ours}\n  theirs: {theirs}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A project of which only the deleted row is left.
struct Deleted(&'static str);

#[async_trait]
impl ProjectFolders for Deleted {
    async fn workspace_root(&self, _: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(None)
    }

    async fn workspace_root_also_deleted(&self, _: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some(self.0.to_owned()))
    }
}

/// A thread without a worktree in the folder of a deleted project: the answer is
/// that of its folder, as for a project that is there.
#[tokio::test]
async fn a_thread_left_in_a_deleted_project_counts_by_its_folder() {
    // The other thread has no worktree, the restored one is in `/workspace/tree`.
    let answer = answer("decide", "folder-of-the-project", "/workspace");
    let with = async |root| {
        let projects = Want::ready(Arc::new(Deleted(root)) as _);
        decide_with(&answer, Want::absent(), Some(projects)).await
    };
    with("/elsewhere").await.unwrap();
    let (_, refused) = both("folder-of-the-project").await;
    let overlapping = with("/workspace").await.unwrap_err();
    assert_eq!(error_json(&overlapping), refused);
}

/// Without any row of the project nobody knows where the thread works.
#[tokio::test]
async fn a_thread_of_no_project_refuses_the_restore() {
    let (ours, theirs) = both("folder-project-unknown").await;
    assert_eq!(ours, theirs);
    assert!(ours["message"].is_string(), "{ours}");
}

/// Such a worktree is shared whether or not a thread of this server is there.
#[tokio::test]
async fn files_are_not_restored_where_the_server_imported_from_can_work() {
    let all = || Want::ready(Arc::new(All) as _);
    let with_files = answer("decide", "restores-files", "/workspace");
    let refused = decide(&with_files, all()).await.unwrap_err();
    // Told as a thread of the same server in the folder is.
    let (_, shared) = both("folder-same").await;
    assert_eq!(error_json(&refused), shared);
    let without = answer("decide", "keeps-files", "/workspace");
    decide(&without, all()).await.unwrap();
}
