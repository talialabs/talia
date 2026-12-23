//! An agent schedules work, links pull requests and answers its child: `claude`
//! calls each tool on the server's own `/mcp`, and the server does what it says.

use serde_json::{Value, json};

use super::delegated::{records, said};
use super::restarts::{all_done, stored_until, tasks};
use super::worktree::make_repository;
use super::{Steps, Stored, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

/// Has the agent call a tool in a turn of its own, and returns what it read.
pub(super) async fn call(
    path: &mut Steps<'_>,
    watch: &mut Watch<'_>,
    name: &str,
    tool: &str,
    arguments: Value,
) -> Value {
    let prompt = format!("call {tool} {}", talia_json::stringify(&arguments));
    let run = path.send(name, &prompt).await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let start = format!("{tool} returned: ");
    let answers = said(&watch.items);
    let answer = answers.iter().rev().find_map(|it| it.strip_prefix(&start));
    let answer = answer.unwrap_or_else(|| panic!("no answer to {name}: {answers:?}"));
    serde_json::from_str(answer).unwrap_or_else(|_| panic!("{name} failed: {answer}"))
}

#[tokio::test]
async fn an_agent_schedules_work_and_links_pull_requests() {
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

    let task = json!({
        "prompt": "Count the files", "bindToCurrentThread": false,
        "schedule": {"type": "interval", "everyMs": 3_600_000},
    });
    let made = call(&mut path, &mut watch, "one", "schedule_task", task).await;
    assert_eq!(made["title"], "Count the files");
    assert_eq!(made["boundThreadId"], Value::Null);
    let id = made["scheduledTaskId"].clone();

    let listed = call(
        &mut path,
        &mut watch,
        "two",
        "list_scheduled_tasks",
        json!({}),
    )
    .await;
    assert_eq!(listed["tasks"][0]["scheduledTaskId"], id, "{listed}");

    let input = json!({"taskId": id});
    let ran = call(
        &mut path,
        &mut watch,
        "three",
        "run_scheduled_task_now",
        input,
    )
    .await;
    let started = ran["threadId"].as_str().expect("a thread");
    assert!(ran["link"].as_str().is_some_and(|it| it.contains(started)));

    let input = json!({"scheduledTaskId": id});
    let gone = call(
        &mut path,
        &mut watch,
        "four",
        "delete_scheduled_task",
        input,
    )
    .await;
    assert_eq!(gone["deleted"], true);

    let url = |number: u32| format!("https://github.com/acme/app/pull/{number}");
    let input = json!({"url": url(1)});
    let linked = call(&mut path, &mut watch, "five", "link_pull_request", input).await;
    assert_eq!(linked["alreadyLinked"], false);
    let input = json!({"urls": [url(2), url(3)]});
    let linked = call(&mut path, &mut watch, "six", "link_pull_requests", input).await;
    assert_eq!(linked["linkedCount"], 2);
    let tool = "list_thread_pull_requests";
    let listed = call(&mut path, &mut watch, "seven", tool, json!({})).await;
    assert_eq!(listed["pullRequests"].as_array().map(Vec::len), Some(3));
    let input = json!({"url": url(1)});
    let unlinked = call(&mut path, &mut watch, "eight", "unlink_pull_request", input).await;
    assert_eq!(unlinked["wasLinked"], true);
    // Nobody has asked the host of them, so none has a state to unlink by.
    let input = json!({"states": ["merged"]});
    let unlinked = call(&mut path, &mut watch, "nine", "unlink_pull_requests", input).await;
    assert_eq!(unlinked["remaining"], 2, "{unlinked}");

    let log = server.log.clone();
    drop(watch);
    drop(path);
    server.stop().await;
    let mut problems = Stored::read(&home).problems(&log.text());
    // The linked ones are read at once, and nobody is signed in to GitHub here.
    problems.retain(|line| {
        !(line.contains("pull request sync skipped") && line.contains("No GitHub credential"))
    });
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

#[tokio::test]
async fn an_agent_answers_the_question_of_its_child() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    path.send("first", "delegate wonder Which color?").await;

    // The server tells the parent's agent what to call, and with what.
    let question = |stored: &Stored| {
        let messages = records(stored, &["message.updated"]);
        messages.iter().find_map(|message| {
            let text = message["text"].as_str()?;
            let (_, rest) = text.split_once("t3_pending_request action read, threadId ")?;
            let (thread, rest) = rest.split_once(", and requestId ")?;
            let (request, _) = rest.split_once(". Answer it")?;
            Some((thread.to_owned(), request.to_owned()))
        })
    };
    let told = |stored: &Stored| question(stored).is_some();
    let stored = stored_until(&mut path, &mut watch, "parent that was told", told).await;
    let (child, request) = question(&stored).expect("a question");
    assert_eq!(tasks(&stored)[0]["childThreadId"], child.as_str());

    let tool = "t3_pending_request";
    let input = json!({"action": "list", "threadId": child});
    let listed = call(&mut path, &mut watch, "two", tool, input).await;
    assert_eq!(listed, json!({"requestIds": [request]}));
    let input = json!({"action": "read", "threadId": child, "requestId": request});
    let read = call(&mut path, &mut watch, "three", tool, input).await;
    let id = read["questions"][0]["id"].as_str().expect("a question");
    let answers = json!({id: "Red"});
    let input = json!({"action": "respond", "threadId": child, "requestId": request,
        "answers": answers});
    let answered = call(&mut path, &mut watch, "four", tool, input).await;
    assert!(answered["sequence"].is_u64(), "{answered}");

    // The child goes on with the answer, and its result reaches the parent.
    let stored = stored_until(&mut path, &mut watch, "result", all_done).await;
    let result = &tasks(&stored)[0]["result"];
    assert!(
        result.as_str().is_some_and(|it| it.contains("Red")),
        "{result}"
    );

    let log = server.log.clone();
    drop(watch);
    drop(path);
    server.stop().await;
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}
