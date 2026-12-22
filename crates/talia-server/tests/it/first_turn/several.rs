//! Several delegated tasks at once, and tasks that do not simply answer: each result
//! reaches the thread that asked, once.

use super::delegated::{records, runs_of};
use super::restarts::{all_done, is_over, nothing_comes_twice, steps, stored_until, tasks, wakes};
use super::*;

/// What the parent's agent said, in order. The stream may show it later.
fn answers_of(stored: &Stored) -> Vec<String> {
    let mut items = records(stored, &["turn-item.updated"]);
    items.retain(|item| item["threadId"] == THREAD && item["type"] == "assistant_message");
    let texts = items.iter().filter_map(|item| item["text"].as_str());
    texts.map(str::to_owned).collect()
}

/// The tasks each message with results names.
fn told(stored: &Stored) -> Vec<Value> {
    let mut told: Vec<Value> = Vec::new();
    for wake in wakes(stored) {
        let ids = wake["delegatedCompletion"]["taskIds"].as_array();
        told.extend(ids.expect("tasks").iter().cloned());
    }
    told
}

/// Every task was told of once.
fn each_once(stored: &Stored, trouble: &str) {
    let mut told: Vec<String> = told(stored).iter().map(Value::to_string).collect();
    let tasks = tasks(stored);
    let mut tasks: Vec<String> = tasks.iter().map(|task| task["id"].to_string()).collect();
    told.sort();
    tasks.sort();
    assert_eq!(told, tasks, "{trouble}");
}

/// The stored task that was given this text. Only its first event has the text.
fn task_of(stored: &Stored, prompt: &str) -> Value {
    let given =
        |(kind, task): &&(String, Value)| kind == "subagent.updated" && task["prompt"] == prompt;
    let (_, given) = { stored.events.iter().find(given) }.expect(prompt);
    let mut tasks = tasks(stored).into_iter();
    tasks.find(|task| task["id"] == given["id"]).expect(prompt)
}

#[tokio::test]
async fn five_children_end_in_any_order() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    path.send(
        "first",
        "hand out until 1; until 2; until 3; until 4; until 5",
    )
    .await;
    let ended =
        |stored: &Stored| tasks(stored).len() == 5 && runs_of(stored, THREAD).iter().all(is_over);
    stored_until(&mut path, &mut watch, "end of the parent's turn", ended).await;

    let open = |file: &str| std::fs::write(home.project().join(file), "").expect("a file");
    open("3");
    let third = |stored: &Stored| task_of(stored, "until 3")["status"] == "completed";
    stored_until(&mut path, &mut watch, "third result", third).await;
    // Two at the same moment, while the parent answers to the third.
    open("1");
    open("5");
    let two = |stored: &Stored| {
        ["until 1", "until 5"]
            .iter()
            .all(|task| task_of(stored, task)["status"] == "completed")
    };
    stored_until(&mut path, &mut watch, "two results", two).await;
    // The user writes while the last two end.
    path.send_as("between", "How far are you?", "queue_after_active")
        .await;
    open("4");
    open("2");
    let stored = stored_until(&mut path, &mut watch, "all results", all_done).await;
    let trouble = path.trouble();
    each_once(&stored, &trouble);
    let answers = answers_of(&stored).join("\n");
    for file in 1..=5 {
        let result = format!("There is {file}.");
        assert_eq!(
            answers.matches(&result).count(),
            1,
            "{result}: {answers}\n{trouble}"
        );
    }
    assert_eq!(answers.matches("How far are you?").count(), 1, "{answers}");
    drop(path);
    server.stop().await;
    nothing_comes_twice(&home, &stored).await;
}

#[tokio::test]
async fn a_user_steers_the_parent_while_its_child_works() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    path.send("first", "hand over until 1").await;
    let works = |stored: &Stored| {
        let items = records(stored, &["turn-item.updated"]);
        items
            .iter()
            .any(|item| item["type"] == "command_execution" && item["status"] == "running")
    };
    stored_until(&mut path, &mut watch, "parent's command", works).await;
    path.dispatch(json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": "command-steer", "threadId": THREAD, "messageId": "message-steer",
        "text": "Do something else", "attachments": [],
        "dispatchMode": {"type": "start_immediately"}, "deliveryIntent": "auto",
    }))
    .await;
    let steered = |stored: &Stored| runs_of(stored, THREAD).iter().all(is_over);
    stored_until(&mut path, &mut watch, "end of the steered turn", steered).await;
    std::fs::write(home.project().join("1"), "").expect("a file");
    let stored = stored_until(&mut path, &mut watch, "result", all_done).await;
    each_once(&stored, &path.trouble());
    let answers = answers_of(&stored);
    assert_eq!(answers[0], "You said: Do something else", "{answers:?}");
    assert!(answers[1].contains("There is 1."), "{answers:?}");
    assert_eq!(answers.len(), 2, "{answers:?}");
    drop(path);
    server.stop().await;
    nothing_comes_twice(&home, &stored).await;
}

/// Delegates one task on a thread in this mode and returns what is stored once it
/// has a result. `help` answers what its agent asks.
async fn one_task(task: &str, mode: &str, answer: Option<Value>) -> (Stored, Vec<String>, String) {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    path.dispatch(json!({
        "type": "thread.runtime-mode.set", "commandId": "command-mode",
        "threadId": THREAD, "runtimeMode": mode,
    }))
    .await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    path.send("first", &format!("delegate {task}")).await;
    if let Some(answer) = answer {
        let asked = |stored: &Stored| !tasks(stored).is_empty();
        let stored = stored_until(&mut path, &mut watch, "task", asked).await;
        let child = tasks(&stored)[0]["childThreadId"].clone();
        let child = child.as_str().expect("a child");
        let mut of_child = Watch::open_thread(&home, &mut path.client, child).await;
        let open = |stored: &Stored| {
            let mut requests = records(stored, &["runtime-request.updated"]);
            requests.retain(|request| request["status"] == "pending");
            requests.pop()
        };
        let is_asked = |stored: &Stored| open(stored).is_some();
        let stored = stored_until(&mut path, &mut of_child, "question", is_asked).await;
        let request = open(&stored).expect("a request");
        if request["kind"] == "user_input" {
            // The parent's agent may know the answer, so it is told.
            let told = |stored: &Stored| {
                let runs = runs_of(stored, THREAD);
                runs.len() == 2 && runs.iter().all(is_over)
            };
            stored_until(&mut path, &mut watch, "parent that was told", told).await;
        }
        let mut command = json!({
            "type": "runtime-request.respond", "commandId": "command-answer",
            "threadId": child, "requestId": request["id"],
            "createdBy": "user", "creationSource": "web",
        });
        for (key, value) in answer.as_object().into_iter().flatten() {
            command[key] = value.clone();
        }
        path.dispatch(command).await;
    }
    let stored = stored_until(&mut path, &mut watch, "result", all_done).await;
    let trouble = path.trouble();
    let answers = answers_of(&stored);
    drop(path);
    server.stop().await;
    nothing_comes_twice(&home, &stored).await;
    (stored, answers, trouble)
}

#[tokio::test]
async fn a_child_asks_a_question() {
    let answer = json!({"answers": {"Which color?": "Red"}});
    let (stored, answers, trouble) =
        one_task("wonder Which color?", "full-access", Some(answer)).await;
    let [_, _, result] = &answers[..] else {
        panic!("{answers:#?}\n{trouble}");
    };
    let messages = records(&stored, &["message.updated"]);
    let questions = messages
        .iter()
        .filter(|message| message["notification"]["source"]["kind"] == "delegated_task");
    let questions: Vec<&str> = questions
        .filter_map(|message| message["text"].as_str())
        .collect();
    let [question] = questions[..] else {
        panic!("{questions:#?}\n{trouble}");
    };
    assert!(question.contains("is blocked on a question"), "{question}");
    assert!(
        result.contains("[completed]") && result.contains("Red"),
        "{result}"
    );
    assert_eq!(told_of_result(&stored), 1, "{trouble}");
}

#[tokio::test]
async fn a_child_needs_a_permission() {
    let answer = json!({"decision": "accept"});
    let (stored, answers, trouble) =
        one_task("need a permission", "approval-required", Some(answer)).await;
    let [_, result] = &answers[..] else {
        panic!("{answers:#?}\n{trouble}");
    };
    assert!(result.contains("I was allowed to."), "{result}");
    assert_eq!(told_of_result(&stored), 1, "{trouble}");
}

/// The messages that brought a result, not a question.
fn told_of_result(stored: &Stored) -> usize {
    let wakes = wakes(stored);
    let results = wakes
        .iter()
        .filter(|wake| wake["delegatedCompletion"].is_object());
    results.count()
}

#[tokio::test]
async fn a_child_fails() {
    let (stored, answers, trouble) = one_task("break down", "full-access", None).await;
    assert_eq!(answers.len(), 2, "{answers:#?}\n{trouble}");
    assert!(answers[1].contains("[failed]"), "{answers:?}");
    assert!(answers[1].contains("It broke down."), "{answers:?}");
    each_once(&stored, &trouble);
}

#[tokio::test]
async fn a_child_has_nothing_left_of_its_account() {
    let (stored, answers, trouble) = one_task("run out", "full-access", None).await;
    assert_eq!(answers.len(), 2, "{answers:#?}\n{trouble}");
    assert!(answers[1].contains("[failed]"), "{answers:?}");
    assert!(answers[1].contains("limit"), "{answers:?}");
    let items = records(&stored, &["turn-item.updated"]);
    let mut failures = items.iter().map(|item| &item["failure"]["class"]);
    assert!(failures.any(|class| class == "usage_limit"), "{trouble}");
    each_once(&stored, &trouble);
}

#[tokio::test]
async fn a_child_has_a_child() {
    let (stored, answers, trouble) =
        one_task("delegate Count the files", "full-access", None).await;
    assert_eq!(tasks(&stored).len(), 2, "{trouble}");
    // The first result is of the turn in which the child read that of its own.
    assert_eq!(answers.len(), 2, "{answers:#?}\n{trouble}");
    assert!(answers[1].contains("You said: ") && answers[1].contains("Count the files"));
    let task = task_of(&stored, "delegate Count the files");
    assert_eq!(told(&stored), [task["id"].clone()], "{trouble}");
}
