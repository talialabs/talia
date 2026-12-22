//! A thread without a project: its own folder, and that folder made a project.

use serde_json::{Value, json};
use talia_contracts_rpc::{
    OrchestrationLaunchThreadRpc, ProjectsCreateFromThreadRpc, ProjectsCreateNewRpc,
    ProjectsEnsureScratchRpc, SubscribeServerConfigRpc,
};

use super::{Steps, Stored, THREAD, Watch, launch_input, processes_in, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

#[tokio::test]
async fn a_thread_without_a_project_becomes_one() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let scratch = path
        .client
        .call::<ProjectsEnsureScratchRpc>(json!({}))
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    // The web app offers both once the config names their folders.
    let (_, config) = path
        .client
        .open::<SubscribeServerConfigRpc>(json!({}))
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let config = serde_json::to_value(&config).expect("JSON")[0]["config"].take();
    let base = home.base_dir();
    for (key, folder) in [
        ("scratchWorkspaceRoot", "scratch"),
        ("newProjectsRoot", "projects"),
    ] {
        assert_eq!(config[key], json!(base.join(folder).display().to_string()));
    }
    // A worktree cannot be had there: the thread gets a folder all the same.
    let mut input = launch_input("hello", "Hello there", json!({"type": "worktree"}));
    input["projectId"] = json!(scratch.project_id);
    let launched = path
        .client
        .call::<OrchestrationLaunchThreadRpc>(input)
        .await;
    assert!(
        launched.is_some(),
        "{}\n{}",
        path.client.report,
        path.trouble()
    );
    let hello = path.run_of("hello");
    let mut watch = Watch::open(&home, &mut path.client).await;
    let end = watch.ended(&mut path.client, &hello).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let made = path
        .client
        .call::<ProjectsCreateFromThreadRpc>(json!({"threadId": THREAD}))
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let new = path
        .client
        .call::<ProjectsCreateNewRpc>(json!({"name": "Second one"}))
        .await
        .unwrap_or_else(|| panic!("{}\n{}", path.client.report, path.trouble()));
    let projects = home.base_dir().join("projects/second-one");
    assert_eq!(new.workspace_root.as_str(), projects.display().to_string());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let stored = Stored::read(&home);
    assert_eq!(
        stored.problems(&log.text()),
        Vec::<String>::new(),
        "{}",
        log.text()
    );
    let of = |kind: &str| -> Vec<&Value> {
        let events = stored.events.iter().filter(|(found, _)| found == kind);
        events.map(|(_, payload)| payload).collect()
    };
    let folder = of("thread.created")[0]["worktreePath"]
        .as_str()
        .expect("a folder of its own")
        .to_owned();
    let within = home.base_dir().join("scratch").display().to_string();
    assert!(folder.starts_with(&within), "{folder}");
    assert!(folder.ends_with("-hello-there-irstturn"), "{folder}");
    let adopted = *of("thread.metadata-updated")
        .last()
        .expect("the thread moved");
    assert_eq!(adopted["projectId"], json!(made.project_id));
    assert_eq!(adopted["worktreePath"], Value::Null);
}
