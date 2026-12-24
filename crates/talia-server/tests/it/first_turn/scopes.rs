//! Agents in scopes, with the whole server. The systemd is two scripts.

use talia_agent_scope::scripted::{Scripted, Unit};
use talia_contracts_rpc::{OrchestrationForceStopThreadRpc as ForceStop, TerminalOpenRpc};

use super::delegated::said;
use super::*;
use crate::server::{command_with_scopes, spawn_with_scopes};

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
    let (server, systemd) = spawn_with_scopes(&home).await;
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
    let (server, systemd) = spawn_with_scopes(&home).await;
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

/// The agent is killed before its turn is ended in the records, as upstream
/// does it, so its end can be stored first. Then the turn has failed. Here that
/// is made sure of; usually Force stop is the faster one.
#[tokio::test]
async fn a_killed_agent_may_say_that_it_failed_before_it_is_stopped() {
    let home = Home::new();
    use_fake_claude(&home);
    let (server, systemd) = spawn_with_scopes(&home).await;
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
    let running = unit("active", "success");
    systemd.unit(&scope, &running).expect("the unit");
    let is_agent = |line: &&String| line.contains("fake-claude") && line.contains("stream-json");
    let agents = processes_in(home.path());
    let agent = agents.iter().find(is_agent).expect("the agent");
    let agent = agent.split(' ').next().expect("its id");
    // systemctl answers once the failure's row and, in a write of its own after
    // it, the end of the run are stored: until then Force stop can still end it.
    let stored = home.path().join("stored");
    let gone = systemd.dir().join("units").join(&scope);
    systemd
        .on_kill(&format!(
            "kill -9 {agent}\n: >'{}'\nwhile [ ! -e '{}' ]; do :; done\n",
            gone.display(),
            stored.display()
        ))
        .expect("the script");
    let database = home.state_dir().join("statev2.sqlite");
    let waiting = tokio::spawn(async move {
        let is_stored = || {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
            let database = Connection::open_with_flags(&database, flags).ok()?;
            let query = "SELECT \
                 EXISTS (SELECT 1 FROM orchestration_events \
                     WHERE event_type = 'turn-item.updated' AND payload_json LIKE '%\"failure\":{%') \
                 AND EXISTS (SELECT 1 FROM orchestration_events \
                     WHERE event_type = 'run.updated' \
                     AND json_extract(payload_json, '$.status') = 'failed')";
            let both: bool = database.query_row(query, [], |row| row.get(0)).ok()?;
            both.then_some(())
        };
        while is_stored().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        std::fs::write(stored, "").expect("a file");
    });

    let stopped = json!({"threadId": THREAD, "runId": run});
    let stopped = path.client.call::<ForceStop>(stopped).await;
    assert_eq!(json!(stopped.expect("an answer"))["outcome"], "killed");
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    waiting.abort();
    // The thread goes on.
    let after = path.send("after", "Are you there?").await;
    let end = watch.ended(&mut path.client, &after).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}

/// Its terminals are in scopes too, of the slice that no start clears.
#[tokio::test]
async fn a_terminal_outlives_a_force_stop() {
    let home = Home::new();
    use_fake_claude(&home);
    let (server, systemd) = spawn_with_scopes(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let terminal = json!({
        "threadId": THREAD, "terminalId": "term-1",
        "cwd": home.project().display().to_string(),
        "env": {"T3CODE_TERMINAL_SHELL": "/bin/sh"},
    });
    let open = path.client.call::<TerminalOpenRpc>(terminal).await;
    let shell = open.expect("a terminal").pid.expect("a process");
    // The answer comes when the process is there, before it has asked for a scope.
    let is_terminal = |word: &String| word.starts_with("--unit=talia-terminal-");
    let asked = async {
        loop {
            let mut calls = systemd.calls().expect("the calls").into_iter();
            if let Some(call) = calls.find(|call| call.iter().any(is_terminal)) {
                break call;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let scope = tokio::time::timeout(Duration::from_secs(20), asked).await;
    let scope = scope.expect("a scope for the terminal");
    let slice = format!("--slice={}", talia_agent_scope::names::AGENTS_SLICE);
    assert!(scope.contains(&slice), "{scope:?}");

    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.send("first", "Please stop listening").await;
    let deaf = |items: &[Value]| said(items) == ["Not listening."];
    watch.until(&mut path.client, "the text", deaf).await;
    let scope = scope_of_claude(&systemd);
    let running = unit("active", "success");
    systemd.unit(&scope, &running).expect("the unit");
    let stop = json!({"threadId": THREAD, "runId": run});
    let stopped = path.client.call::<ForceStop>(stop).await;
    assert_eq!(json!(stopped.expect("an answer"))["outcome"], "killed");
    let kill = ["systemctl", "--user", "kill", "--signal=SIGKILL", &scope];
    assert_eq!(ends(&systemd), [kill.map(str::to_owned)]);
    assert!(Path::new(&format!("/proc/{shell}")).exists());
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}

/// A command that does its work without a server starts no agent: it asks
/// systemd for nothing, and stops nothing that a killed server left.
#[tokio::test]
async fn a_command_without_a_server_leaves_systemd_alone() {
    let home = Home::new();
    // Its environment is the server's, with `TALIA_AGENT_SCOPES=1` and the
    // scripted systemd.
    let (server, systemd) = command_with_scopes(&home);
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_talia"));
    command.env_clear().kill_on_drop(true);
    for (name, value) in server.as_std().get_envs() {
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    command.args(["project", "add"]).arg(home.project());
    command.arg("--base-dir").arg(home.base_dir());
    let done = tokio::time::timeout(PATIENCE, command.output()).await;
    let done = done.expect("it ends in time").expect("talia runs");
    let said = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{said}");
    assert_eq!(
        systemd.calls().expect("the calls"),
        Vec::<Vec<String>>::new()
    );
    assert!(!home.state_dir().join("agent-scopes").exists());
}
