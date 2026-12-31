//! The server stops while agents work. The next one goes on with their turns, and
//! every result of a delegated task reaches the thread that asked, once.

use super::agent_tools::call;
use super::delegated::{records, runs_of};
use super::resumes::another;
use super::*;

/// How the first server ends.
#[derive(Clone, Copy)]
enum End {
    Killed,
    Stopped,
}

async fn end(server: Server, how: End) {
    match how {
        End::Killed => server.kill().await,
        End::Stopped => server.stop().await,
    }
}

pub(super) async fn steps<'a>(home: &'a Home, server: &'a Server) -> Steps<'a> {
    Steps {
        client: Client::connect(server).await,
        home,
        server,
    }
}

/// Waits until what is stored satisfies `done`. Not every step is shown on the
/// watched thread: that an effect succeeded is marked after its last event, and
/// nobody is told. So this looks again also while the thread shows nothing.
pub(super) async fn stored_until(
    path: &mut Steps<'_>,
    watch: &mut Watch<'_>,
    what: &str,
    done: impl Fn(&Stored) -> bool,
) -> Stored {
    let mut quiet_since = tokio::time::Instant::now();
    loop {
        let seen = watch.items.len();
        let stored = Stored::read(path.home);
        if done(&stored) {
            return stored;
        }
        assert!(
            quiet_since.elapsed() < LONGEST_WAIT,
            "no {what}:\n{}",
            path.trouble()
        );
        let more = |items: &[Value]| items.len() > seen;
        let shown = watch.until(&mut path.client, what, more);
        let look_again = Duration::from_millis(50);
        if tokio::time::timeout(look_again, shown).await.is_ok() {
            quiet_since = tokio::time::Instant::now();
        }
    }
}

fn runs_a_command(thread: &str) -> impl Fn(&Stored) -> bool {
    move |stored| {
        let items = records(stored, &["turn-item.updated"]);
        items.iter().any(|item| {
            item["threadId"] == thread
                && item["type"] == "command_execution"
                && item["status"] == "running"
        })
    }
}

pub(super) fn is_over(run: &Value) -> bool {
    let status = run["status"].as_str().unwrap_or_default();
    ["completed", "failed", "interrupted", "cancelled"].contains(&status)
}

/// The runs of a thread that go on with one that was cut off.
pub(super) fn continuations(stored: &Stored, thread: &str) -> Vec<Value> {
    let mut runs = runs_of(stored, thread);
    runs.retain(|run| run["restartContinuationOfRunId"].is_string());
    runs
}

pub(super) fn tasks(stored: &Stored) -> Vec<Value> {
    records(stored, &["subagent.updated"])
}

/// The messages that brought results to the parent.
pub(super) fn wakes(stored: &Stored) -> Vec<Value> {
    let mut messages = records(stored, &["message.updated"]);
    messages.retain(|message| {
        let text = message["text"].as_str().unwrap_or_default();
        message["threadId"] == THREAD
            && message["role"] == "user"
            && text.contains("Delegated task")
    });
    messages
}

/// Every run is over, every result was read, and nothing is left to do.
pub(super) fn all_done(stored: &Stored) -> bool {
    let runs = records(stored, &["run.created", "run.updated"]);
    let read = |task: &Value| {
        let state = &task["completionDelivery"]["state"];
        state == "delivered" || state == "acknowledged"
    };
    let mut effects = stored.effects.iter();
    runs.iter().all(is_over)
        && tasks(stored).iter().all(read)
        && effects.all(|(_, status, _)| status != "pending" && status != "running")
}

/// Nothing is left to do but what waits in a queue that is held.
fn only_held_runs_wait(stored: &Stored) -> bool {
    let runs = records(stored, &["run.created", "run.updated"]);
    let (over, waiting): (Vec<Value>, Vec<Value>) = runs.into_iter().partition(is_over);
    let mut effects = stored.effects.iter();
    !over.is_empty()
        && !waiting.is_empty()
        && { waiting.iter() }.all(|run| run["status"] == "queued" && run["queueHeld"] == true)
        && effects.all(|(_, status, _)| status != "pending" && status != "running")
}

/// Waits until every result was read. A wake whose turn had not begun when the server
/// ended is held like all that is queued, as upstream does it, and nothing but the
/// next turn that completes frees it. So the user writes then.
async fn all_read(path: &mut Steps<'_>, watch: &mut Watch<'_>) -> Stored {
    let done = |stored: &Stored| all_done(stored) || only_held_runs_wait(stored);
    let stored = stored_until(path, watch, "read result", done).await;
    if all_done(&stored) {
        return stored;
    }
    eprintln!("the wake is held");
    path.send("go-on", "Go on").await;
    stored_until(path, watch, "result that was held", all_done).await
}

/// Another start of the server finds nothing left to do.
pub(super) async fn nothing_comes_twice(home: &Home, before: &Stored) {
    let server = Server::start(home).await;
    let mut path = steps(home, &server).await;
    let mut watch = Watch::open(home, &mut path.client).await;
    let hello = path.send("hello", "Hello").await;
    let end = watch.ended(&mut path.client, &hello).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let trouble = path.trouble();
    drop(path);
    server.stop().await;
    let after = Stored::read(home);
    let runs = |stored: &Stored| records(stored, &["run.created", "run.updated"]).len();
    assert_eq!(runs(&after), runs(before) + 1, "{trouble}");
    assert_eq!(wakes(&after).len(), wakes(before).len(), "{trouble}");
}

async fn a_turn_goes_on(how: End) {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let first = path.send("first", "Now wait").await;
    let running = runs_a_command(THREAD);
    stored_until(&mut path, &mut watch, "running command", running).await;
    drop(path);
    end(server, how).await;

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let went_on = |stored: &Stored| {
        let runs = continuations(stored, THREAD);
        !runs.is_empty() && runs.iter().all(is_over)
    };
    let stored = stored_until(&mut path, &mut watch, "turn that goes on", went_on).await;
    let trouble = path.trouble();
    let runs = continuations(&stored, THREAD);
    assert_eq!(runs.len(), 1, "{trouble}");
    assert_eq!(runs[0]["status"], "completed", "{trouble}");
    assert_eq!(runs[0]["restartContinuationOfRunId"], first.as_str());
    let items = records(&stored, &["turn-item.updated"]);
    let answers = items
        .iter()
        .filter(|item| item["type"] == "assistant_message");
    let answers: Vec<&str> = answers.filter_map(|item| item["text"].as_str()).collect();
    let [answer] = answers[..] else {
        panic!("{answers:?}");
    };
    assert!(
        answer.starts_with("You said: Continue where you left off."),
        "{answer}"
    );
    let run = runs[0]["id"].as_str().expect("an id");
    watch.captured(&mut path.client, run).await;
    drop(path);
    server.stop().await;
    nothing_comes_twice(&home, &stored).await;
}

#[tokio::test]
async fn a_turn_goes_on_after_a_kill() {
    a_turn_goes_on(End::Killed).await;
}

#[tokio::test]
async fn a_turn_goes_on_after_a_stop() {
    a_turn_goes_on(End::Stopped).await;
}

/// An agent waits for a turn of another thread that the last server cut, and
/// hears of the one that went on with it.
async fn a_wait_follows_the_turn(how: End) {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    another(&mut path, "held", "Now wait").await;
    let mut watch = Watch::open_thread(&home, &mut path.client, "held").await;
    let running = runs_a_command("held");
    let stored = stored_until(&mut path, &mut watch, "running command", running).await;
    let cut = runs_of(&stored, "held")[0]["id"].clone();
    drop(path);
    end(server, how).await;

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let input = json!({"threadId": "held", "runId": cut, "timeoutMs": 45_000});
    let waited = call(&mut path, &mut watch, "first", "t3_thread_wait", input).await;
    let runs = continuations(&Stored::read(&home), "held");
    let trouble = path.trouble();
    assert_eq!(runs.len(), 1, "{trouble}");
    assert_eq!(runs[0]["restartContinuationOfRunId"], cut);
    assert_eq!(waited["status"], "completed", "{waited}: {trouble}");
    assert_eq!(waited["runId"], runs[0]["id"], "{waited}: {trouble}");
    drop(path);
    server.stop().await;
}

#[tokio::test]
async fn a_wait_follows_a_turn_over_a_kill() {
    a_wait_follows_the_turn(End::Killed).await;
}

#[tokio::test]
async fn a_wait_follows_a_turn_over_a_stop() {
    a_wait_follows_the_turn(End::Stopped).await;
}

/// What the first server did when it ends.
#[derive(Clone, Copy)]
enum At {
    /// The parent's turn is over, the child works.
    ChildWorks,
    /// Both work.
    BothWork,
    /// The child has just ended.
    ChildEnded,
    /// The message with the result is stored, and its turn has hardly begun.
    WakeSent,
    /// The child has ended, and the parent works.
    ChildEndedParentWorks,
}

async fn a_result_arrives_once(at: At, how: End) {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let text = match at {
        At::ChildWorks => "delegate Now wait",
        At::BothWork => "hand over Now wait",
        At::ChildEnded | At::WakeSent => "delegate Count the files",
        At::ChildEndedParentWorks => "hand over Count the files",
    };
    path.send("first", text).await;
    let asked = |stored: &Stored| {
        tasks(stored)
            .iter()
            .any(|task| task["childThreadId"].is_string())
    };
    let stored = stored_until(&mut path, &mut watch, "delegated task", asked).await;
    let child = tasks(&stored)[0]["childThreadId"].clone();
    let child = child.as_str().expect("a child");
    match at {
        At::ChildWorks => {
            let ended = |stored: &Stored| runs_of(stored, THREAD).iter().all(is_over);
            stored_until(&mut path, &mut watch, "end of the parent's turn", ended).await;
        }
        At::BothWork => {
            let running = runs_a_command(THREAD);
            stored_until(&mut path, &mut watch, "parent's command", running).await;
        }
        At::ChildEnded | At::WakeSent | At::ChildEndedParentWorks => {}
    }
    let mut of_child = Watch::open_thread(&home, &mut path.client, child).await;
    match at {
        At::ChildWorks | At::BothWork => {
            let running = runs_a_command(child);
            stored_until(&mut path, &mut of_child, "child's command", running).await;
        }
        At::WakeSent => {
            // The capture after the parent's turn is what the wake waits for.
            let sent = |stored: &Stored| {
                let captured = records(stored, &["checkpoint.captured"]);
                let of_turn =
                    |point: &Value| point["threadId"] == THREAD && point["runId"].is_string();
                !wakes(stored).is_empty() && captured.iter().any(of_turn)
            };
            stored_until(&mut path, &mut watch, "message with the result", sent).await;
        }
        At::ChildEnded | At::ChildEndedParentWorks => {
            let ended = |stored: &Stored| runs_of(stored, child).iter().all(is_over);
            stored_until(&mut path, &mut of_child, "end of the child", ended).await;
        }
    }
    drop(path);
    end(server, how).await;

    let server = Server::start(&home).await;
    let mut path = steps(&home, &server).await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let stored = all_read(&mut path, &mut watch).await;
    let trouble = path.trouble();
    // A turn that was cut off before its end counts as not read, and the result is
    // sent again.
    let mut wakes = wakes(&stored);
    let runs = runs_of(&stored, THREAD);
    let cut_off = |id: &Value| {
        let run = runs.iter().find(|run| run["id"] == *id);
        run.is_some_and(|run| run["status"] == "cancelled")
    };
    if wakes.len() > 1 {
        wakes.retain(|wake| !cut_off(&wake["runId"]));
    }
    assert_eq!(wakes.len(), 1, "{wakes:#?}\n{trouble}");
    let text = wakes[0]["text"].as_str().expect("a text");
    assert!(text.contains("[completed]"), "{text}");
    let works = matches!(at, At::ChildWorks | At::BothWork);
    assert_eq!(
        continuations(&stored, child).len(),
        usize::from(works),
        "{trouble}"
    );
    let result = match works {
        true => "Continue where you left off.",
        false => "Count the files",
    };
    assert!(text.contains(result), "{text}");
    assert_eq!(tasks(&stored).len(), 1, "{trouble}");
    drop(path);
    server.stop().await;
    nothing_comes_twice(&home, &stored).await;
}

macro_rules! results {
    ($($test:ident: $at:ident, $end:ident;)*) => {$(
        #[tokio::test]
        async fn $test() {
            a_result_arrives_once(At::$at, End::$end).await;
        }
    )*};
}

results! {
    a_child_goes_on_after_a_kill: ChildWorks, Killed;
    a_child_goes_on_after_a_stop: ChildWorks, Stopped;
    parent_and_child_go_on_after_a_kill: BothWork, Killed;
    parent_and_child_go_on_after_a_stop: BothWork, Stopped;
    a_result_survives_a_kill: ChildEnded, Killed;
    a_result_survives_a_stop: ChildEnded, Stopped;
    a_wake_survives_a_kill: WakeSent, Killed;
    a_wake_survives_a_stop: WakeSent, Stopped;
    a_busy_parent_gets_the_result_after_a_kill: ChildEndedParentWorks, Killed;
    a_busy_parent_gets_the_result_after_a_stop: ChildEndedParentWorks, Stopped;
}
