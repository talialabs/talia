//! An agent starts threads and groups them: `claude` calls `create_threads`,
//! `t3_thread_launch` and `t3_thread_group` on the server's own `/mcp`.

use serde_json::{Value, json};

use super::agent_tools::call;
use super::delegated::records;
use super::restarts::{all_done, is_over, stored_until};
use super::worktree::make_repository;
use super::{Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

/// The group of each thread the sidebar's list shows.
fn groups(listed: &Value) -> Vec<(String, Value)> {
    let threads = listed["threads"].as_array().expect("threads").iter();
    threads
        .map(|row| {
            let id = row["threadId"].as_str().expect("an id");
            (id.to_owned(), row["group"].clone())
        })
        .collect()
}

#[tokio::test]
async fn an_agent_creates_threads_and_groups_them() {
    let home = Home::new();
    use_fake_claude(&home);
    // Labs → Thread groups.
    let path = home.state_dir().join("settings.json");
    let text = std::fs::read_to_string(&path).expect("the settings");
    let mut settings: Value = talia_json::parse(&text).expect("JSON");
    settings["threadGroupsEnabled"] = json!(true);
    std::fs::write(&path, talia_json::stringify(&settings)).expect("the settings");
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    make_repository(&home);
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let input = json!({"threads": [
        {"prompt": "Count the files", "title": "Counting"},
        {"title": "Later"},
    ]});
    let made = call(&mut path, &mut watch, "one", "create_threads", input).await;
    let threads = made["threads"].as_array().expect("threads");
    let id = |index: usize| threads[index]["threadId"].as_str().expect("an id");
    let (counting, later) = (id(0).to_owned(), id(1).to_owned());
    assert_eq!(threads[0]["title"], "Counting", "{made}");
    assert!(threads[0]["runId"].is_string(), "{made}");
    assert_eq!(threads[1]["status"], "idle", "{made}");
    assert_eq!(threads[1]["providerInstanceId"], "claudeAgent", "{made}");

    let input = json!({"title": "Launched", "message": "Read the notes"});
    let launched = call(&mut path, &mut watch, "two", "t3_thread_launch", input).await;
    let launched = launched["threadId"].as_str().expect("an id").to_owned();

    // The caller and everything it started are in one group, named after it.
    let listed = call(&mut path, &mut watch, "three", "t3_thread_list", json!({})).await;
    let grouped = groups(&listed);
    assert_eq!(grouped.len(), 4, "{listed}");
    let group = grouped[0].1.clone();
    assert_eq!(group["name"], "A thread", "{listed}");
    assert!(grouped.iter().all(|(_, it)| *it == group), "{listed}");

    let input = json!({"threadId": counting, "action": "group",
        "group": {"id": group["id"], "name": "Renamed"}});
    let renamed = call(&mut path, &mut watch, "four", "t3_thread_group", input).await;
    assert!(renamed["sequence"].is_u64(), "{renamed}");
    let input = json!({"threadId": later, "action": "ungroup"});
    call(&mut path, &mut watch, "five", "t3_thread_group", input).await;
    let listed = call(&mut path, &mut watch, "six", "t3_thread_list", json!({})).await;
    let grouped = groups(&listed);
    let of = |thread: &str| {
        let found = grouped.iter().find(|(id, _)| id == thread);
        found.expect("listed").1.clone()
    };
    assert_eq!(of(&counting)["name"], "Renamed", "{listed}");
    assert_eq!(of(&later), Value::Null, "{listed}");
    assert_eq!(of(&launched), group, "{listed}");
    assert_eq!(of(THREAD), group, "{listed}");

    // Both threads that were given words end their turns.
    let ended = |stored: &Stored| {
        let runs = records(stored, &["run.created", "run.updated"]);
        let of = |thread: &str| {
            let mut runs = runs.iter();
            runs.any(|run| run["threadId"] == thread && is_over(run))
        };
        of(&counting) && of(&launched)
    };
    let stored = stored_until(&mut path, &mut watch, "turns of the new threads", ended).await;
    let cards = records(&stored, &["turn-item.updated"]);
    let cards = cards.iter().filter(|item| item["type"] == "thread_created");
    assert_eq!(cards.count(), 2, "one card for each created thread");

    let log = server.log.clone();
    drop(watch);
    drop(path);
    server.stop().await;
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

#[tokio::test]
async fn an_agent_is_told_when_a_thread_it_launched_ends() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    make_repository(&home);
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let input = json!({"title": "Launched", "message": "Read the notes",
        "notifyOnCompletion": true});
    let launched = call(&mut path, &mut watch, "one", "t3_thread_launch", input).await;
    let id = launched["threadId"].as_str().expect("an id");
    let link = launched["link"].as_str().expect("a link");

    // Upstream's words, sent to the caller as a system notice.
    let told = format!(
        "The thread you launched, {link}, ended: completed. Read it with t3_thread_read threadId {id}."
    );
    let notice = |stored: &Stored| {
        let messages = records(stored, &["message.updated"]);
        messages
            .into_iter()
            .find(|message| message["threadId"] == THREAD && message["text"] == told.as_str())
    };
    let arrived = |stored: &Stored| notice(stored).is_some() && all_done(stored);
    let stored = stored_until(&mut path, &mut watch, "notice", arrived).await;
    let notification = notice(&stored).expect("a notice")["notification"].clone();
    assert_eq!(
        notification,
        json!({
            "source": {"kind": "system", "launchedThreadId": id},
            "outcome": "completed",
            "summary": "Launched thread completed",
        })
    );

    let log = server.log.clone();
    drop(watch);
    drop(path);
    server.stop().await;
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}
