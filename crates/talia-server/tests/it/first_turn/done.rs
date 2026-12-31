//! "Done": the agent says what only the user can do for a command that it left
//! running, and a message of the app says that they did it (`doneTaskIds`).

use super::agent_tools::call;
use super::restarts::{all_done, steps, stored_until};
use super::*;

/// The command that the agent left running, as every client reads it.
fn task(home: &Home) -> Option<Value> {
    let database = home.state_dir().join("statev2.sqlite");
    let database = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY);
    let database = database.expect("the database");
    let mut threads = database
        .prepare("SELECT payload_json FROM orchestration_v2_projection_provider_threads")
        .expect("the conversations");
    let threads = { threads.query_map([], |row| row.get::<_, String>(0)) }.expect("them");
    let threads = threads.map(|text| talia_json::parse(&text.expect("a text")).expect("JSON"));
    let mut tasks = threads.flat_map(|thread: Value| {
        let tasks = thread["pendingBackgroundTasks"].as_array();
        tasks.cloned().unwrap_or_default()
    });
    tasks.find(|task| task["taskId"] == "bk1")
}

fn is_for_the_user(task: Option<&Value>) -> bool {
    task.is_some_and(|task| task["needsUserAction"] == true)
}

/// The agent marks the command. Gives since when it is marked.
async fn mark(path: &mut Steps<'_>, watch: &mut Watch<'_>, name: &str) -> Value {
    let input = json!({"taskIds": ["bk1"], "needsUserAction": true, "action": "Approve the move"});
    let marked = call(path, watch, name, "t3_background_wait", input).await;
    assert_eq!(marked["matched"], json!(["bk1"]), "{marked}");
    stored_until(path, watch, "end of the turn", all_done).await;
    let task = task(path.home).expect("the command");
    assert_eq!(task["userAction"]["action"], "Approve the move", "{task}");
    assert!(is_for_the_user(Some(&task)), "{task}");
    task["needsUserActionAt"].clone()
}

async fn say_done(path: &mut Steps<'_>, watch: &mut Watch<'_>, name: &str) {
    let message = json!({"text": "Done: Approve the move", "attachments": [],
        "doneTaskIds": ["bk1"]});
    let run = path.send_message(name, message, "start_immediately").await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    watch.captured(&mut path.client, &run).await;
    stored_until(path, watch, "end of the turn", all_done).await;
    // The agent waits for it as before, but no longer for the user.
    let task = task(path.home).unwrap_or_else(|| panic!("no command:\n{}", path.trouble()));
    assert_eq!(task["awaited"], true, "{task}");
    assert!(!is_for_the_user(Some(&task)), "{task}\n{}", path.trouble());
    assert_eq!(task.get("userAction"), None, "{task}");
}

#[tokio::test]
async fn what_the_user_has_done_is_not_asked_again() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let first = path.send("first", "leave it running").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let before = mark(&mut path, &mut watch, "mark").await;
    say_done(&mut path, &mut watch, "done").await;

    // The agent looked, and it is not done: that is another wait.
    let again = mark(&mut path, &mut watch, "again").await;
    assert_ne!(again, before);
    say_done(&mut path, &mut watch, "done-again").await;

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    assert!(!is_for_the_user(task(&home).as_ref()));
    let last = path.send("last", "Hello").await;
    let end = watch.ended(&mut path.client, &last).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    stored_until(&mut path, &mut watch, "end of the turn", all_done).await;
    assert!(!is_for_the_user(task(&home).as_ref()));
    drop(path);
    server.stop().await;
}
