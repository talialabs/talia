//! The cases of `upstream/prepared.mjs`: `prepared-run.release`,
//! `prepared-run.fail` and `prepared-run.retry` must plan what upstream's
//! orchestrator plans.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, ServerOptions, Want};
use talia_kernel::testing::{FakeSink, UpsertOverlay};
use talia_kernel::{
    Cause, CommandTable, Decide, DispatchError, Env, KeyedLocks, Overlay, Plan, ProjectFolders,
    Reads,
};
use talia_launch::{PreparedRuns, Services};
use talia_model::*;
use talia_prims::ManualClock;

use crate::world::{Ids, Replay, TestReads, lock, parse, records};

struct Folder;

#[async_trait]
impl ProjectFolders for Folder {
    async fn workspace_root(&self, _project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(Some("/workspace".to_owned()))
    }
}

async fn decide(case: &Value) -> Result<Plan, DispatchError> {
    let reads = Arc::new(TestReads::default());
    for (id, thread) in case["before"]["threads"].as_object().unwrap() {
        lock(&reads.0).insert(ThreadId::new(id.clone()).unwrap(), records(thread));
    }
    // The ids upstream drew for the events, in order.
    let ids = Ids::default();
    for event in case["plan"]["events"].as_array().into_iter().flatten() {
        let id = event["id"].as_str().unwrap().trim_start_matches("event:");
        lock(&ids.0).push_back(id.to_owned());
    }
    let now: Timestamp = parse(&case["now"]);
    let env = Env {
        clock: Arc::new(ManualClock::at(now.epoch_millis())),
        uuids: Arc::new(ids),
    };
    let options = ServerOptions {
        host: None,
        port: 0,
        base_dir: PathBuf::from("/base"),
        state_dir: PathBuf::from("/state"),
        cwd: PathBuf::from("/server"),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    let services = Services {
        dispatcher: Need::ready(Arc::new(Replay::new())),
        sink: Need::ready(Arc::new(FakeSink::default())),
        reads: Need::ready(reads.clone()),
        env: Need::ready(Arc::new(env.clone())),
        options: Need::ready(Arc::new(options)),
        projects: Want::ready(Arc::new(Folder)),
        settings: Want::absent(),
        policy: Want::absent(),
        scopes: Want::absent(),
        worktrees: Want::absent(),
        names: Want::absent(),
    };
    let command = Command::from(parse::<ClientCommand>(&case["command"]));
    let reads: Arc<dyn Reads> = reads;
    let overlay: Arc<dyn Overlay> = Arc::new(UpsertOverlay);
    let others = CommandTable::default();
    let thread = KeyedLocks::default()
        .thread(command.thread_id().clone())
        .await;
    let mut cx = Decide::new(&thread, &env, &reads, &overlay, &others);
    PreparedRuns::handler(services)
        .decide(&mut cx, &command)
        .await?;
    Ok(cx.plan)
}

async fn check(name: &str, text: &str) {
    let case: Value = serde_json::from_str(text).unwrap();
    let outcome = decide(&case).await;
    let expected = &case["result"]["error"];
    let plan = match outcome {
        Ok(plan) => plan,
        Err(error) => {
            assert!(
                matches!(error, DispatchError::Dispatch { .. }),
                "{name}: {error:?}"
            );
            assert_eq!(expected["message"], error.to_string(), "{name}");
            let source = std::error::Error::source(&error).map(ToString::to_string);
            assert_eq!(expected["cause"], json!(source), "{name}");
            return;
        }
    };
    assert!(
        expected.is_null(),
        "{name}: upstream failed with {expected}"
    );
    let events: Vec<Value> = plan.events.iter().map(|event| json!(event)).collect();
    assert_eq!(json!(events), case["plan"]["events"], "{name}");
    let effects: Vec<Value> = plan
        .effects
        .iter()
        .map(|effect| {
            json!({
                "id": effect.id,
                "commandId": effect.command_id,
                "threadId": effect.thread_id,
                "request": effect.request,
            })
        })
        .collect();
    assert_eq!(json!(effects), case["plan"]["effects"], "{name}");
}

macro_rules! cases {
    ($($test:ident => $file:literal),* $(,)?) => {
        $(
            #[tokio::test]
            async fn $test() {
                check($file, include_str!(concat!("../prepared/", $file, ".json"))).await;
            }
        )*
    };
}

cases! {
    release => "release",
    release_in_a_worktree => "release-in-worktree",
    release_twice => "release-twice",
    fail => "fail",
    fail_after_release => "fail-after-release",
    retry => "retry",
    retry_releases_what_it_held => "retry-held",
    retry_after_a_stop => "retry-stopped",
    no_retry_after_a_stop_in_the_project => "retry-stopped-in-root",
    no_retry_while_it_waits => "retry-waiting",
    no_retry_beside_another_run => "retry-another-active",
}
