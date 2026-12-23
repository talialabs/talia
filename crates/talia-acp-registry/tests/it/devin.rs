//! Devin asks nobody before it runs a command, so it is not started for a
//! thread that wants to be asked.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_acp::testing::{Agent, Reply, Session, open_input, soon, stored_thread, usual};
use talia_acp_registry::agents::Shared;
use talia_acp_registry::flavor::Registry;
use talia_acp_registry::settings::Instance;
use talia_app::Want;
use talia_model::RuntimeMode;
use talia_prims::ManualClock;
use talia_provider::{AdapterError, ResumeThread, failure};

const OTHERS: [&str; 3] = ["approval-required", "auto-accept-edits", "auto"];

/// A program of that name, which the scripted agent answers for.
fn program(folder: &Path, name: &str) -> String {
    let path = folder.join(name);
    std::fs::write(&path, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path.display().to_string()
}

fn flavor(config: Value) -> Registry {
    let home = std::env::temp_dir();
    let instance = Instance::read(&json!({ "config": config }), &Default::default(), &home);
    Registry {
        id: "mine".to_owned().try_into().unwrap(),
        instance: Arc::new(instance.unwrap()),
        cache: Arc::default(),
        snapshots: Want::absent(),
        agents: Shared::absent(),
        clock: Arc::new(ManualClock::default()),
        hermes: Default::default(),
    }
}

/// What a person reads of it.
fn said(error: &AdapterError) -> String {
    failure::known_message(error).unwrap_or_default()
}

fn is_told(error: &AdapterError) {
    let said = said(error);
    assert!(said.contains("works only with Full access"), "{said}");
}

#[tokio::test]
async fn devin_is_started_only_for_full_access() {
    let folder = tempfile::tempdir().unwrap();
    let devin = program(folder.path(), "devin");
    let link = folder.path().join("helper");
    std::os::unix::fs::symlink(&devin, &link).unwrap();
    let configs = [
        json!({"source": "registry", "agentId": "devin"}),
        json!({"source": "local", "commandPath": devin, "commandArgs": ["acp"]}),
        json!({"source": "local", "commandPath": "/bin/sh", "commandArgs": ["-c", "exec devin acp"]}),
        json!({"source": "local", "commandPath": link}),
    ];
    for config in &configs {
        for mode in OTHERS {
            // Also of a session that is reopened.
            for native in [None, Some("native-1")] {
                let agent = Agent::new(usual());
                let opened =
                    Session::open(&agent, flavor(config.clone()), open_input(mode, native));
                is_told(&opened.await.err().expect("it is refused"));
                assert_eq!(agent.processes(), 0, "{config} {mode}");
            }
        }
        // Full access that something else holds back.
        for (at, sentence) in ["does not allow", "Switch this thread", "Switch this thread"]
            .iter()
            .enumerate()
        {
            let mut input = open_input("full-access", None);
            let policy = &mut input.runtime_policy;
            match at {
                0 => policy.max_runtime_mode = Some(RuntimeMode::Auto),
                1 => policy.approval_policy = Some(json!("on-request")),
                _ => policy.sandbox_policy = Some(json!({"type": "readOnly"})),
            }
            let agent = Agent::new(usual());
            let refused = Session::open(&agent, flavor(config.clone()), input).await;
            let said = said(&refused.err().expect("it is refused"));
            assert!(said.contains(sentence), "{said}");
            assert_eq!(agent.processes(), 0);
        }
    }
    for config in &configs[1..] {
        let agent = Agent::new(usual());
        let mut session = Session::open(
            &agent,
            flavor(config.clone()),
            open_input("full-access", None),
        )
        .await
        .unwrap();
        let turn = session.next_turn("go");
        session.start(turn).await;
        assert_eq!(agent.processes(), 1);
    }
}

#[tokio::test]
async fn devin_behind_another_name_is_stopped_once_it_has_greeted() {
    let agent = Agent::new(|method, params| match method {
        "initialize" => Reply::Result(json!({
            "protocolVersion": 1,
            "agentInfo": {"name": "devin-cli", "version": "1"},
        })),
        _ => usual()(method, params),
    });
    let config = json!({"source": "local", "commandPath": "/bin/sh"});
    let opened = Session::open(
        &agent,
        flavor(config.clone()),
        open_input("approval-required", None),
    );
    is_told(&opened.await.err().expect("it is refused"));
    assert!(agent.is_killed(0));
    assert_eq!(agent.count("session/new"), 0);
    let opened = Session::open(&agent, flavor(config), open_input("full-access", None));
    opened.await.unwrap();
}

#[tokio::test]
async fn a_thread_that_is_no_longer_at_full_access_gets_no_turn_of_devin() {
    let folder = tempfile::tempdir().unwrap();
    let config = json!({"source": "local", "commandPath": program(folder.path(), "devin")});
    let supervised = open_input("approval-required", None).runtime_policy;
    let agent = Agent::new(usual());
    let input = open_input("full-access", None);
    let mut session = Session::open(&agent, flavor(config), input).await.unwrap();

    let mut turn = session.next_turn("go");
    turn.runtime_policy = supervised.clone();
    let refused = soon("the turn", session.runtime.start_turn(turn)).await;
    is_told(&refused.unwrap_err());
    // Nor does it go on running.
    assert!(agent.is_killed(0));

    // And it is not started anew for the next one, or to reopen the thread.
    let mut turn = session.next_turn("go");
    turn.runtime_policy = supervised.clone();
    let refused = soon("the turn", session.runtime.start_turn(turn)).await;
    is_told(&refused.unwrap_err());
    let resumed = session.runtime.resume_thread(ResumeThread {
        provider_thread: stored_thread("native-1"),
        thread_id: None,
        model_selection: None,
        runtime_policy: Some(supervised),
        imported_native_session: false,
        restart_continuation_run: None,
    });
    is_told(&soon("the thread", resumed).await.unwrap_err());
    assert_eq!(agent.processes(), 1);
    assert_eq!(agent.count("session/prompt"), 0);

    // Until it has full access again.
    let turn = session.next_turn("go");
    session.start(turn).await;
    assert_eq!(agent.processes(), 2);
}
