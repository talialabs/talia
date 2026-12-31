//! "Done": the agent says what only the user can do for a command that it left
//! running, and a message of the app says that they did it (`doneTaskIds`).

use super::agent_tools::call;
use super::delegated::{records, runs_of};
use super::restarts::{all_done, continuations, nothing_comes_twice, steps, stored_until};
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

    drop(path);
    a_restart_tells_the_agent_once(&home, server).await;
}

/// A restart does the same where the user has not said that it is done.
#[tokio::test]
async fn a_restart_ends_what_waits_for_the_user() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let first = path.send("first", "leave it running").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    mark(&mut path, &mut watch, "mark").await;
    drop(path);
    a_restart_tells_the_agent_once(&home, server).await;
}

/// The command ends with the server. The agent waited for it, so the next server tells it so, as
/// upstream's does: one turn, which ends, and nothing waits for the user after it.
async fn a_restart_tells_the_agent_once(home: &Home, server: Server) {
    let log = server.log.clone();
    server.stop().await;
    let stored = Stored::read(home);
    let left = ["effect provider-runtime.continue pending None"];
    assert_eq!(stored.problems(&log.text()), left, "{}", log.text());
    let runs = runs_of(&stored, THREAD);
    let cut = &runs.last().expect("a run")["id"];

    let server = Server::start(home).await;
    let mut path = steps(home, &server).await;
    let mut watch = Watch::open(home, &mut path.client).await;
    let told = |stored: &Stored| !continuations(stored, THREAD).is_empty() && all_done(stored);
    let stored = stored_until(&mut path, &mut watch, "turn about the restart", told).await;
    let trouble = path.trouble();
    let runs = continuations(&stored, THREAD);
    assert_eq!(runs.len(), 1, "{trouble}");
    assert_eq!(runs[0]["status"], "completed", "{trouble}");
    assert_eq!(&runs[0]["restartContinuationOfRunId"], cut, "{trouble}");
    let items = records(&stored, &["turn-item.updated"]);
    let answers = items.iter().filter(|item| {
        let text = item["text"].as_str().unwrap_or_default();
        item["type"] == "assistant_message"
            && text.starts_with("You said: Note: the talia server restarted")
    });
    assert_eq!(answers.count(), 1, "{trouble}");
    assert!(!is_for_the_user(task(home).as_ref()), "{trouble}");
    drop(path);
    server.stop().await;

    // One more restart says nothing of it again, and the thread takes the next message.
    nothing_comes_twice(home, &stored).await;
    assert!(!is_for_the_user(task(home).as_ref()));
}
