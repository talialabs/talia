//! What the server holds once the list of many threads was read ten times. A
//! measurement, not a check: `.github/workflows/macos.yml` runs it, because
//! what gives the memory back on Linux (`talia-memory`, two pools of glibc) does
//! not exist there.

use std::process::Command;

use serde_json::{Value, json};
use talia_contracts_rpc::{
    OrchestrationDispatchCommandRpc, OrchestrationSubscribeShellRpc, ProjectsMutateRpc,
};

use crate::client::Client;
use crate::server::{Home, Server};

const PROJECTS: usize = 60;
const THREADS: usize = 3_000;
const READS: usize = 10;

/// What a command prints, or nothing when it cannot run.
fn output(program: &str, arguments: &[&str]) -> String {
    Command::new(program)
        .args(arguments)
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

/// What the process holds: what `ps` counts and, on macOS, the footprint that
/// Activity Monitor shows, which leaves out what was freed and can be taken.
fn held(pid: u32) -> String {
    let pid = pid.to_string();
    let resident = output("ps", &["-o", "rss=", "-p", &pid]);
    let resident = resident.trim().parse::<u64>().unwrap_or(0) / 1024;
    let mut held = format!("{resident} MB resident");
    if cfg!(target_os = "macos") {
        for line in output("vmmap", &["-summary", &pid]).lines() {
            if line.starts_with("Physical footprint") {
                held.push_str(", ");
                held.push_str(&line.split_whitespace().collect::<Vec<_>>().join(" "));
            }
        }
    }
    held
}

async fn create(home: &Home, client: &mut Client) {
    for number in 0..PROJECTS {
        let folder = home.path().join(format!("project-{number}"));
        std::fs::create_dir(&folder).expect("a folder");
        let made = client
            .call::<ProjectsMutateRpc>(json!({
                "type": "project.create", "commandId": format!("command-project-{number}"),
                "projectId": format!("project-{number}"), "title": format!("Project {number}"),
                "workspaceRoot": folder.display().to_string(),
            }))
            .await;
        assert!(made.is_some(), "{}", client.report);
    }
    for number in 0..THREADS {
        let made = client
            .call::<OrchestrationDispatchCommandRpc>(json!({
                "type": "thread.create", "createdBy": "user", "creationSource": "web",
                "commandId": format!("command-thread-{number}"),
                "threadId": format!("thread-{number}"),
                "projectId": format!("project-{}", number % PROJECTS),
                "title": format!("A thread about the made-up matter number {number}"),
                "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
                "runtimeMode": "full-access", "interactionMode": "default",
                "branch": null, "worktreePath": null,
            }))
            .await;
        assert!(made.is_some(), "{}", client.report);
    }
}

/// Reads the list as a browser that opens the app does, and counts its threads.
async fn read_list(server: &Server) -> usize {
    let mut client = Client::connect(server).await;
    let (_, items) = client
        .open::<OrchestrationSubscribeShellRpc>(json!({
            "compactShell": true,
            "compactIds": true,
            "acceptShellDeltas": true,
            "requestCompletionMarker": true,
        }))
        .await
        .unwrap_or_else(|| panic!("no list: {}", client.report));
    let first = serde_json::to_value(&items[0]).expect("an item");
    let threads = first.pointer("/snapshot/threads").and_then(Value::as_array);
    threads.map_or(0, Vec::len)
}

#[tokio::test]
#[ignore = "a measurement, run on its own"]
async fn memory_after_the_list_was_read_ten_times() {
    let home = Home::new();
    let mut server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    create(&home, &mut client).await;
    drop(client);
    server.signal(rustix::process::Signal::TERM);
    server.exit_code().await;

    let server = Server::start(&home).await;
    eprintln!("started: {}", held(server.pid()));
    for read in 1..=READS {
        assert_eq!(read_list(&server).await, THREADS);
        if read == 1 || read == 5 || read == READS {
            eprintln!(
                "after the list was read {read} times: {}",
                held(server.pid())
            );
        }
    }
}
