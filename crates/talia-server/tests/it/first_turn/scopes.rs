//! Agents in scopes, with the whole server. The systemd is two scripts.

use talia_agent_scope::scripted::{Scripted, Unit};
use talia_contracts_rpc::OrchestrationForceStopThreadRpc as ForceStop;

use super::delegated::said;
use super::*;
use crate::server::command_with_scopes;

/// The scope of the newest `claude` with a session; titles are written by one
/// that has none.
fn scope_of_claude(systemd: &Scripted) -> String {
    let calls = systemd.calls().expect("the calls");
    let mut launches = calls.iter().rev().filter(|call| call[0] == "systemd-run");
    launches
        .find_map(|call| {
            let mut words = call.iter();
            words.find_map(|word| Some(word.strip_prefix("--unit=")?.to_owned()))
        })
        .filter(|unit| unit.starts_with("talia-claude-"))
        .expect("claude runs in a scope")
}

fn ends(systemd: &Scripted) -> Vec<Vec<String>> {
    let mut calls = systemd.calls().expect("the calls");
    calls.retain(|call| ["kill", "stop"].contains(&&*call[2]));
    calls
}

/// A control group that is not on this machine.
fn unit(active_state: &str, result: &str) -> Unit {
    Unit {
        active_state: active_state.to_owned(),
        result: result.to_owned(),
        ..Unit::default()
    }
}

#[tokio::test]
async fn an_agent_killed_for_its_memory_says_so() {
    let home = Home::new();
    use_fake_claude(&home);
    let (command, systemd) = command_with_scopes(&home);
    let server = Server::spawn(command).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.send("first", "Take all the memory").await;
    let eats = |items: &[Value]| said(items) == ["Eating."];
    watch.until(&mut path.client, "the text", eats).await;
    let scope = scope_of_claude(&systemd);
    let failed = unit("failed", "oom-kill");
    systemd.unit(&scope, &failed).expect("the unit");
    std::fs::write(home.project().join("killed"), "").expect("a file");
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    let stored = Stored::read(&home);
    let failures: Vec<_> = stored
        .events
        .iter()
        .filter(|(kind, _)| kind == "turn-item.updated")
        .map(|(_, payload)| &payload["failure"])
        .filter(|failure| failure.is_object())
        .collect();
    assert!(!failures.is_empty(), "{}", path.trouble());
    for failure in failures {
        assert_eq!(failure["message"], "Killed: out of memory.");
        assert_eq!(failure["code"], "oom_kill");
    }

    // The next one is not to blame for it.
    let after = path.send("after", "Are you there?").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    assert_ne!(scope_of_claude(&systemd), scope);
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}

#[tokio::test]
async fn a_force_stop_kills_the_scope() {
    let home = Home::new();
    use_fake_claude(&home);
    let (command, systemd) = command_with_scopes(&home);
    let server = Server::spawn(command).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.send("first", "Please stop listening").await;
    let deaf = |items: &[Value]| said(items) == ["Not listening."];
    watch.until(&mut path.client, "the text", deaf).await;
    let scope = scope_of_claude(&systemd);
    systemd
        .unit(&scope, &unit("active", "success"))
        .expect("the unit");
    assert_eq!(ends(&systemd), Vec::<Vec<String>>::new());

    let stopped = json!({"threadId": THREAD, "runId": run});
    let stopped = path.client.call::<ForceStop>(stopped).await;
    let stopped = json!(stopped.expect("an answer"));
    assert_eq!(
        stopped,
        json!({"outcome": "killed", "sharedWithThreadIds": []})
    );
    let kill = ["systemctl", "--user", "kill", "--signal=SIGKILL", &scope];
    assert_eq!(ends(&systemd), [kill.map(str::to_owned)]);
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "interrupted", "{}", path.trouble());
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}
