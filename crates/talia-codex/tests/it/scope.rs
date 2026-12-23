//! An app-server in a scope of its own. The systemd is two scripts.

use std::sync::{Arc, Mutex};

use serde_json::json;
use talia_agent_scope::AgentScopes;
use talia_agent_scope::scripted::{Scripted, Unit};
use talia_prims::{SystemClock, SystemRandom, Uuids};

use crate::codex::{factory_with, session};

#[tokio::test]
async fn an_app_server_runs_in_a_scope_that_survives_a_killed_tool() {
    let home = tempfile::tempdir().unwrap();
    let systemd = Scripted::new(home.path()).unwrap();
    let codex = systemd.program("codex", "#!/bin/sh\n").unwrap();
    let clock = Arc::new(SystemClock::new());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = systemd.host(clock, uuids);
    let scopes = AgentScopes::on(move || host.clone());
    let commands = Arc::new(Mutex::new(Vec::new()));
    let (factory, mut codexes) = factory_with(home.path(), 1, |host| {
        host.scopes = scopes.clone();
        host.process_env = systemd.env();
        let (spawn, started) = (Arc::clone(&host.spawn), Arc::clone(&commands));

        host.spawn = Arc::new(move |command| {
            started.lock().unwrap().push(command.clone());
            spawn(command)
        });
    });
    let session = session(&factory, "codex", &json!({}), &mut codexes[0]).await;
    let command = commands.lock().unwrap().remove(0);
    assert_eq!(command.program, "/bin/sh");
    let has = |word: &str| command.args.iter().any(|it| it == word);
    assert!(has("--property=OOMPolicy=continue") && has("--collect"));
    let at = command.args.iter().position(|it| it == "--").unwrap();
    assert_eq!(command.args[at + 1], codex.display().to_string());
    assert_eq!(command.args[at + 2], "app-server");

    // It is several threads', so a force stop of one does not end it.
    let unit = command
        .args
        .iter()
        .find_map(|it| it.strip_prefix("--unit="));
    let unit = unit.unwrap();
    assert!(unit.starts_with("talia-codex-"), "{unit}");
    systemd.unit(unit, &Unit::default()).unwrap();
    assert!(!scopes.kill("thread").await);
    session.close().await;
    scopes.close().await;
}
