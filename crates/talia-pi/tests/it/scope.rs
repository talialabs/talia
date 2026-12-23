//! Pi in a scope of its own. The systemd is two scripts.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use talia_agent_scope::AgentScopes;
use talia_agent_scope::scripted::{Scripted, Unit};
use talia_kernel::{DriverFactory as _, Env};
use talia_model::ProviderInteractionMode;
use talia_pi::{Host, PiFactory};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_provider::{OpenSession, RuntimePolicy};

const PI: &str = r#"#!/bin/sh
while IFS= read -r line; do
  type=${line#*'"type":"'}
  id=${line#*'"id":"'}
  printf '{"type":"response","command":"%s","id":"%s","success":true,"data":{}}\n' "${type%%'"'*}" "${id%%'"'*}"
done
"#;

fn read<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn pi_runs_in_a_scope_that_ends_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("systemd")).unwrap();
    let systemd = Scripted::new(&root.join("systemd")).unwrap();
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock.clone(), uuids.clone());
    let scopes = AgentScopes::on(move || host.clone());
    let factory = PiFactory::new(Host {
        env: Env { clock, uuids },
        process_env: systemd.env(),
        home: root.clone(),
        cwd: root.clone(),
        state_dir: root.join("state"),
        attachments_dir: root.join("attachments"),
        mcp: Arc::default(),
        settings: None,
        continuations: Arc::default(),
        scopes: scopes.clone(),
    });
    let program = systemd.program("pi", PI).unwrap();
    let config = json!({ "enabled": true, "config": { "binaryPath": program } });
    let adapter = factory.adapter(&read(json!("pi")), &config).unwrap();
    let opened = adapter.open_session(OpenSession {
        thread_id: read(json!("thread-1")),
        provider_session_id: read(json!("session-1")),
        model_selection: read(json!({ "instanceId": "pi", "model": "default" })),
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

    // Opening does not wait for Pi, so the script may not have run yet.
    let unit = async {
        loop {
            let calls = systemd.calls().unwrap();
            let mut words = calls.iter().flatten();
            // The check before it has a scope of another name.
            let unit = words.find(|it| it.starts_with("--unit=talia-pi-"));
            match unit {
                Some(unit) => break unit["--unit=".len()..].to_owned(),
                None => tokio::time::sleep(Duration::from_millis(2)).await,
            }
        }
    };
    let unit = tokio::time::timeout(Duration::from_secs(20), unit);
    let unit = unit.await.expect("Pi in a scope");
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
