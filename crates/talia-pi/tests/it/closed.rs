//! A session that is closed while a new Pi takes the place of one that failed.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talia_kernel::{DriverFactory as _, Env};
use talia_model::*;
use talia_pi::{Host, PiFactory};
use talia_prims::uuid::Uuids;
use talia_prims::{ManualClock, SystemRandom};
use talia_provider::{EnsureThread, OpenSession, RuntimePolicy};

use crate::process::dies;

/// On a session file it says nothing and does not go when it is asked to.
const PI: &str = r#"#!/bin/sh
dir=${0%/*}
echo $$ >>"$dir/started"
case " $* " in
*" --session "*)
  trap 'echo >>"$dir/asked"' TERM
  exec >&-
  while :; do sleep 0.05; done ;;
esac
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  printf '{"type":"response","command":"get_state","id":"%s","success":true,"data":{}}\n' "$id"
done
"#;

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn a_closed_session_keeps_no_new_pi() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let program = root.join("pi");
    fs::write(&program, PI).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let clock = ManualClock::default();
    let factory = PiFactory::new(Host {
        env: Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), Arc::new(clock.clone()))),
        },
        process_env: [("PATH".into(), "/usr/bin:/bin".into())].into(),
        home: root.clone(),
        cwd: root.clone(),
        state_dir: root.join("state"),
        attachments_dir: root.join("attachments"),
        mcp: Arc::default(),
        settings: None,
        continuations: Arc::default(),
        scopes: Default::default(),
    });
    let config = json!({ "enabled": true, "config": { "binaryPath": program } });
    let adapter = factory.adapter(&read(json!("pi")), &config).unwrap();
    let selection: ModelSelection = read(json!({ "instanceId": "pi", "model": "default" }));
    let policy = RuntimePolicy {
        runtime_mode: read(json!("full-access")),
        interaction_mode: ProviderInteractionMode::Default,
        cwd: Some(root.to_str().unwrap().to_owned()),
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
        initial_native_thread_id: Some(root.join("lost.jsonl").display().to_string()),
        item_identity_v2: true,
    });
    let opened = opened.await.unwrap();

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
    let deadline = Instant::now() + Duration::from_secs(30);
    // The request waits, and what read the first Pi waits for its exit code.
    while clock.sleepers() < 2 {
        assert!(Instant::now() < deadline, "the first Pi says no more");
        tokio::task::yield_now().await;
    }
    clock.advance(Duration::from_millis(250)).await;
    // The first Pi is asked to go, and stays.
    while !root.join("asked").exists() {
        assert!(Instant::now() < deadline, "the first Pi is replaced");
        tokio::task::yield_now().await;
    }
    let runtime = Arc::clone(&opened.runtime);
    let closing = tokio::spawn(async move { runtime.close().await });
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    // Only now it is killed, and the next one started.
    while !(ensuring.is_finished() && closing.is_finished()) {
        assert!(Instant::now() < deadline, "both end");
        clock.advance(Duration::from_millis(10)).await;
        tokio::task::yield_now().await;
    }
    closing.await.unwrap();
    let refused = ensuring.await.unwrap().unwrap_err();
    assert!(refused.contains("The Pi session has ended"), "{refused}");
    // The session is still held here, so its end is what ended them.
    for pid in fs::read_to_string(root.join("started")).unwrap().lines() {
        assert!(dies(pid.parse().unwrap()), "{pid} runs on");
    }
    drop(opened);
}
