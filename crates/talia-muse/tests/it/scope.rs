//! Muse in a scope of its own. The systemd is two scripts.

use std::sync::Arc;

use serde_json::json;
use talia_agent_scope::AgentScopes;
use talia_agent_scope::scripted::{Scripted, Unit};
use talia_kernel::{DriverFactory as _, Env};
use talia_model::ProviderInteractionMode;
use talia_muse::{Host, MuseFactory};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_provider::{OpenSession, RuntimePolicy};

/// Greets, and says yes to all else.
const MUSE: &str = r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"id":'*)
      id=${line#*'"id":'}
      printf '{"jsonrpc":"2.0","id":%s,"result":{"schema":{"version":1,"fingerprint":"f"}}}\n' "${id%%[,\}]*}" ;;
  esac
done
"#;

fn read<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn muse_runs_in_a_scope_that_ends_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("systemd")).unwrap();
    let systemd = Scripted::new(&root.join("systemd")).unwrap();
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock.clone(), uuids.clone());
    let scopes = AgentScopes::on(move || host.clone());
    let factory = MuseFactory::new(Host {
        env: Env { clock, uuids },
        process_env: systemd.env(),
        home: root.clone(),
        cwd: root.clone(),
        attachments_dir: root.join("attachments"),
        mcp: Arc::default(),
        rate_limits: None,
        snapshots: None,
        continuations: Arc::default(),
        scopes: scopes.clone(),
    });
    let program = systemd.program("muse", MUSE).unwrap();
    let config = json!({ "enabled": true, "config": { "binaryPath": program } });
    let adapter = factory.adapter(&read(json!("muse")), &config).unwrap();
    let opened = adapter.open_session(OpenSession {
        thread_id: read(json!("thread-1")),
        provider_session_id: read(json!("session-1")),
        model_selection: read(json!({ "instanceId": "muse", "model": "default" })),
        runtime_policy: RuntimePolicy {
            runtime_mode: read(json!("full-access")),
            interaction_mode: ProviderInteractionMode::Default,
            cwd: Some(root.display().to_string()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        },
        allow_prompt_suggestions: false,
        background_compaction: false,
        resume_from: None,
        initial_native_thread_id: None,
        item_identity_v2: true,
    });
    let opened = opened.await.unwrap();

    let calls = systemd.calls().unwrap();
    let mut units = calls
        .iter()
        .flatten()
        .filter_map(|it| it.strip_prefix("--unit="))
        .filter(|unit| unit.starts_with("talia-muse-"));
    let unit = units.next().unwrap().to_owned();
    let left = Unit {
        populated: Some(1),
        oom_kills: Some(0),
        ..Unit::default()
    };
    systemd.unit(&unit, &left).unwrap();
    let stop = ["systemctl", "--user", "stop", "--no-block", &unit].map(str::to_owned);
    assert!(!systemd.calls().unwrap().contains(&stop.to_vec()));
    // It is the thread's own, so a force stop may end it.
    assert!(scopes.kill("thread-1").await);
    opened.runtime.close().await;
    scopes.close().await;
    assert!(systemd.calls().unwrap().contains(&stop.to_vec()));
}
