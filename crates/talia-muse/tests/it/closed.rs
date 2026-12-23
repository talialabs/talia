//! A session that is closed while a new Muse takes the place of one that
//! failed.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{DriverFactory as _, Env};
use talia_model::*;
use talia_muse::{Host, MuseFactory};
use talia_prims::ManualClock;
use talia_provider::{AdapterEvent, EnsureThread, OpenSession, RuntimePolicy};

/// The first runs until it is killed; the next greets once there is a file `go`.
const MUSE: &str = r#"#!/bin/sh
dir=${0%/*}
echo $$ >>"$dir/started"
[ "$(wc -l <"$dir/started")" -eq 1 ] || while [ ! -e "$dir/go" ]; do sleep 0.02; done
while IFS= read -r line; do
  case "$line" in *'"id":'*) ;; *) continue ;; esac
  id=${line#*'"id":'}
  printf '{"jsonrpc":"2.0","id":%s,"result":{"schema":{"version":1,"fingerprint":"f"}}}\n' "${id%%[,\}]*}"
done
"#;

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

/// False once the process is dead, reaped or not.
fn runs(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'))
    })
}

fn started(root: &Path) -> Vec<String> {
    let started = std::fs::read_to_string(root.join("started")).unwrap_or_default();
    started.lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn a_closed_session_keeps_no_new_muse() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let program = root.join("muse");
    std::fs::write(&program, MUSE).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let factory = MuseFactory::new(Host {
        env: Env {
            clock: Arc::new(ManualClock::default()),
            uuids: Arc::new(CountingUuids::default()),
        },
        process_env: std::env::vars_os().collect(),
        home: root.clone(),
        cwd: root.clone(),
        attachments_dir: root.join("attachments"),
        mcp: Arc::default(),
        rate_limits: None,
        snapshots: None,
        continuations: Arc::default(),
        scopes: Default::default(),
    });
    let config = json!({ "enabled": true, "config": { "binaryPath": program } });
    let adapter = factory.adapter(&read(json!("muse")), &config).unwrap();
    let selection: ModelSelection = read(json!({ "instanceId": "muse", "model": "default" }));
    let policy = RuntimePolicy {
        runtime_mode: read(json!("full-access")),
        interaction_mode: ProviderInteractionMode::Default,
        cwd: Some(root.display().to_string()),
        approval_policy: None,
        sandbox_policy: None,
        max_runtime_mode: None,
        workspace: None,
        environment: Default::default(),
    };
    let opened = adapter.open_session(OpenSession {
        thread_id: read(json!("thread-1")),
        provider_session_id: read(json!("session-1")),
        model_selection: selection.clone(),
        runtime_policy: policy.clone(),
        allow_prompt_suggestions: false,
        background_compaction: false,
        resume_from: None,
        initial_native_thread_id: None,
        item_identity_v2: true,
    });
    let mut opened = opened.await.unwrap();
    let patience = Duration::from_secs(30);
    let first = started(&root).remove(0);
    let killed = std::process::Command::new("kill")
        .args(["-9", &first])
        .status();
    assert!(killed.unwrap().success());
    let failed = async {
        while let Some(event) = opened.events.recv().await {
            if let AdapterEvent::SessionUpdated(session) = event.unwrap()
                && json!(session)["status"] == "error"
            {
                break;
            }
        }
    };
    tokio::time::timeout(patience, failed)
        .await
        .expect("the first Muse is gone");

    let runtime = Arc::clone(&opened.runtime);
    let ensuring = tokio::spawn(async move {
        let ensured = runtime.ensure_thread(EnsureThread {
            thread_id: read(json!("thread-1")),
            title: None,
            model_selection: selection,
            runtime_policy: policy,
            provider_session_id: Some(read(json!("session-1"))),
            existing: None,
            force_new: false,
        });
        ensured.await.map_err(|error| format!("{error:?}"))
    });
    let deadline = Instant::now() + patience;
    while started(&root).len() < 2 {
        assert!(Instant::now() < deadline, "a second Muse is started");
        tokio::task::yield_now().await;
    }
    let closing = opened.runtime.close();
    tokio::time::timeout(patience, closing)
        .await
        .expect("the session closes");
    std::fs::write(root.join("go"), "").unwrap();
    let refused = tokio::time::timeout(patience, ensuring).await;
    let refused = refused.expect("the new Muse ends").unwrap().unwrap_err();
    assert!(refused.contains("reopen the session"), "{refused}");
    // The session is still held here, so its end is what ended them.
    for pid in started(&root) {
        while runs(&pid) {
            assert!(Instant::now() < deadline, "{pid} runs on");
            tokio::task::yield_now().await;
        }
    }
    drop(opened);
}
