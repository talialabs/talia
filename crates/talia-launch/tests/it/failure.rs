//! A preparation that cannot go on ends the run, and keeps trying until that is
//! written.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, ServerOptions, Want};
use talia_kernel::{Cause, ProjectFolders, testing};
use talia_launch::{Launcher, Services};
use talia_model::ProjectId;
use tokio::time::Instant;

use crate::world::{Replay, lock, parse};

/// The project goes away after the launch has seen it, or cannot be asked
/// about, with the words of `error`.
#[derive(Default)]
struct Vanishing {
    seen: AtomicBool,
    error: Option<&'static str>,
}

#[async_trait]
impl ProjectFolders for Vanishing {
    async fn workspace_root(&self, _project_id: &ProjectId) -> Result<Option<String>, Cause> {
        let seen = self.seen.swap(true, Ordering::Relaxed);
        match self.error {
            Some(error) if seen => Err(talia_kernel::cause(error)),
            _ => Ok((!seen).then(|| "/workspace".to_owned())),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_failed_preparation_fails_the_run_once_storage_allows() {
    let elapsed = fail_a_preparation(
        Vanishing::default(),
        "Workspace preparation failed during resolve project: Project no longer exists.",
    );
    // One second, then two.
    assert_eq!(elapsed.await, Duration::from_secs(3));
}

/// What the run keeps is shown in every client, so no credential of the error
/// is in it (`makeProviderFailure`).
#[tokio::test(start_paused = true)]
async fn the_run_of_a_failed_preparation_keeps_no_credentials() {
    let projects = Vanishing {
        error: Some("fetch https://me:hunter2@example.com/a.git?key=1 refused, api_key=abc123"),
        ..Vanishing::default()
    };
    fail_a_preparation(
        projects,
        "Workspace preparation failed during resolve project: fetch \
         https://example.com/a.git refused, api_key=[REDACTED]",
    )
    .await;
}

/// Launches into `projects`, with a disk that is full for the first two tries,
/// and checks that the run fails with `message`. How long that took.
async fn fail_a_preparation(projects: Vanishing, message: &str) -> Duration {
    let recorded: Value = serde_json::from_str(include_str!("../launch.json")).unwrap();
    let step = &recorded[0]["steps"][1];
    // A named branch, so that no git process races the paused clock.
    let mut launch = step["launch"].clone();
    launch["workspaceStrategy"]["branch"] = json!("main");
    let mut claim = step["dispatches"][0].clone();
    claim["command"]["branch"] = json!("main");
    claim["command"]["initialMessage"]["workspaceStrategy"]["branch"] = json!("main");
    let fail = json!({
        "type": "prepared-run.fail",
        "commandId": "command:1:fail",
        "threadId": "thread:web",
        "runId": "run:thread:thread%3Aweb:ordinal:1",
        "failure": {
            "class": "validation_error",
            "message": message,
            "code": null,
            "retryable": false,
        },
    });
    let full = json!({ "command": fail, "error": { "tag": "DiskFull" } });
    let mut written = claim.clone();
    written["command"] = fail;

    let replay = Arc::new(Replay::new());
    *lock(&replay.recorded) = [claim, full.clone(), full, written].into_iter().collect();
    replay.open.send_replace(true);
    let launcher = Launcher::new(Services {
        dispatcher: Need::ready(replay.clone()),
        sink: Need::ready(Arc::new(replay.sink.clone())),
        reads: Need::ready(replay.reads.clone()),
        env: Need::ready(Arc::new(testing::env())),
        options: Need::ready(Arc::new(ServerOptions {
            host: None,
            port: 0,
            base_dir: "/base".into(),
            state_dir: "/state".into(),
            cwd: "/server".into(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        })),
        projects: Want::ready(Arc::new(projects)),
        settings: Want::absent(),
        policy: Want::absent(),
        scopes: Want::absent(),
        worktrees: Want::absent(),
        names: Want::absent(),
    });

    let started = Instant::now();
    launcher.launch(parse(&launch)).await.unwrap();
    launcher.settled().await;
    assert_eq!(*lock(&replay.failures), Vec::<String>::new());
    assert_eq!(lock(&replay.recorded).len(), 0);
    started.elapsed()
}
