//! The event stream is lost and opened again: what was missed is read from the
//! history and the lists, and what cannot be saved ends (upstream's tests of
//! the same in `OpenCode2Adapter.test.ts`).

use super::beside::shell_job;
use super::left::tasks;
use super::*;

const LOST: &str = "The OpenCode event stream was lost and could not reconnect.";
const RECONNECTING: &str = "The OpenCode event stream was lost. Reconnecting.";

fn prompted(id: &str) -> Value {
    json!({"id": id, "type": "user", "time": {"created": 1}, "text": "one"})
}

fn answered(content: Value) -> Value {
    json!({
        "id": "msg_gap", "type": "assistant", "time": {"created": 2, "streamed": 2},
        "content": content, "finish": "stop",
    })
}

fn idle(outcome: &str) -> Value {
    json!({"id": "msg_idle", "type": "idle", "time": {"created": 3}, "outcome": outcome})
}

fn text(words: &str) -> Value {
    json!({"type": "text", "text": words})
}

fn call(id: &str, name: &str, state: Value) -> Value {
    json!({"type": "tool", "id": id, "name": name, "state": state})
}

/// Everything the assistant was shown to say, repeats too, after what
/// [`running`] has it say.
fn said(events: &[AdapterEvent]) -> Vec<String> {
    let items = rows(events).into_iter();
    let own = items.filter(|it| it["type"] == "assistant_message" && it["text"] != "first");
    own.map(|it| it["text"].as_str().unwrap().to_owned())
        .collect()
}

fn rows(events: &[AdapterEvent]) -> Vec<Value> {
    let item = |event: &AdapterEvent| match event {
        AdapterEvent::TurnItemUpdated { item, .. } => Some(serde_json::to_value(item).unwrap()),
        _ => None,
    };
    events.iter().filter_map(item).collect()
}

/// What the session was said to be doing.
fn phases(events: &[AdapterEvent]) -> Vec<Option<String>> {
    let phase = |event: &AdapterEvent| match event {
        AdapterEvent::SessionUpdated(session) => {
            let session = serde_json::to_value(session).unwrap();
            Some(session["startupPhase"].as_str().map(str::to_owned))
        }
        _ => None,
    };
    events.iter().filter_map(phase).collect()
}

fn failure(status: &TerminalStatus) -> &str {
    let TerminalStatus::Failed(failed) = status else {
        panic!("{status:?}");
    };
    &failed.failure.message
}

impl Second {
    fn lose(&self) {
        self.push("end-stream", json!({}));
    }

    fn reads(&self, of: &str) -> usize {
        let world = self.server.world();
        world.reads.iter().filter(|it| it.starts_with(of)).count()
    }

    async fn until_read(&self, of: &str, times: usize) {
        let reached = async {
            while self.reads(of) < times {
                tokio::task::yield_now().await;
            }
        };
        let reached = tokio::time::timeout(Duration::from_secs(20), reached);
        reached.await.expect("it was never read");
    }

    /// The prompt of the last turn, as OpenCode's history has it.
    fn asked(&self) -> Value {
        let calls = self.calls();
        let mut prompts = calls.iter().filter(|(call, _)| call.ends_with("/prompt"));
        let last = prompts.rfind(|(_, body)| body["delivery"] != "steer");
        prompted(last.unwrap().1["id"].as_str().unwrap())
    }

    /// The history of the turn: `after` its prompt, the newest first.
    fn went_on(&self, mut after: Vec<Value>) {
        after.push(self.asked());
        // What came before it is not its own.
        after.push(answered(json!([text("Long ago.")])));
        self.server.world().history = after;
    }

    /// Everything that is said until the server is heard again.
    async fn back(&mut self) -> Vec<AdapterEvent> {
        let mut seen = Vec::new();
        let mut lost = false;
        self.event(|event| {
            let phase = phases(std::slice::from_ref(&event));
            seen.push(event);
            lost |= phase == [Some("connecting".to_owned())];
            (lost && phase == [None]).then_some(())
        })
        .await;
        seen
    }

    /// Everything that is said until the turn ends.
    async fn rest(&mut self) -> (Vec<AdapterEvent>, TerminalStatus, Disposition) {
        let mut seen = Vec::new();
        let (status, disposition) = self
            .event(|event| {
                let end = match &event {
                    AdapterEvent::TurnTerminal {
                        status,
                        disposition,
                        ..
                    } => Some((status.clone(), *disposition)),
                    _ => None,
                };
                seen.push(event);
                end
            })
            .await;
        (seen, status, disposition)
    }

    /// The server answers the next `times` questions for what runs so.
    fn unavailable(&self, status: u16, times: usize) {
        self.server.world().active_fails = Some((status, times));
    }

    async fn over_for_good(&mut self) {
        let over = async { while self.events.recv().await.is_some() {} };
        let over = tokio::time::timeout(Duration::from_secs(20), over);
        over.await.expect("the session never ended");
    }
}

#[tokio::test]
async fn what_was_said_while_nobody_heard_is_shown_once() {
    let mut second = Second::open().await;
    running(&mut second).await;
    let shell = json!({
        "status": "completed", "input": {"command": "echo GAP"},
        "content": [text("GAP")], "metadata": {},
    });
    let content = json!([text("Sent while down."), call("call_gap", "shell", shell)]);
    second.went_on(vec![answered(content)]);
    second.server.world().active = vec![SESSION];
    second.lose();
    let mut seen = second.back().await;
    let after = json!({
        "sessionID": SESSION, "assistantMessageID": "msg_after", "ordinal": 0,
        "text": "Arrived after.",
    });
    second.push("session.text.ended", after);
    second.execution("session.execution.succeeded");
    let (more, status, _) = second.rest().await;
    seen.extend(more);
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    let mut words = said(&seen);
    words.dedup();
    assert_eq!(words, ["Sent while down.", "Arrived after."]);
    let phases = phases(&seen);
    assert_eq!(phases[..2], [Some("connecting".to_owned()), None]);
    let rows = rows(&seen);
    let shell = rows
        .iter()
        .rfind(|it| it["type"] == "command_execution")
        .unwrap();
    assert_eq!(shell["status"], "completed");
    assert_eq!(shell["output"], "GAP");
    assert_eq!(second.requests("/prompt"), 1);
}

#[tokio::test]
async fn a_block_goes_on_where_it_was() {
    let mut second = Second::open().await;
    second.start("one").await;
    second.execution("session.execution.started");
    let delta = |words: &str| {
        json!({
            "sessionID": SESSION, "assistantMessageID": "msg_gap", "ordinal": 0, "delta": words,
        })
    };
    second.push("session.text.delta", delta("Before"));
    let mut open = answered(json!([text("")]));
    open["time"] = json!({"created": 2});
    second.went_on(vec![open]);
    second.server.world().active = vec![SESSION];
    second.lose();
    let mut seen = second.back().await;
    second.push("session.text.delta", delta(" and after."));
    second.execution("session.execution.succeeded");
    seen.extend(second.rest().await.0);
    let whole = "Before and after.";
    assert_eq!(said(&seen), ["Before", "Before", whole, whole]);
}

#[tokio::test]
async fn a_turn_that_ended_meanwhile_ends_as_its_history_says() {
    for outcome in ["succeeded", "failed", "interrupted", ""] {
        let mut second = Second::open().await;
        second.start("one").await;
        second.execution("session.execution.started");
        let step = |more: Value| {
            let mut data = json!({"sessionID": SESSION, "assistantMessageID": "msg_before"});
            let data = data.as_object_mut().unwrap();
            data.extend(more.as_object().unwrap().clone());
            json!(data)
        };
        let model = json!({"id": "claude", "providerID": "anthropic"});
        second.push("session.step.started", step(json!({ "model": model })));
        let tokens = json!({
            "input": 100, "output": 10, "reasoning": 0, "cache": {"read": 0, "write": 0},
        });
        let ended = json!({"finish": "tool-calls", "cost": 0, "tokens": tokens});
        second.push("session.step.ended", step(ended));
        second.said("first").await;
        let mut after = vec![answered(json!([text("Sent while down.")]))];
        // A server that was started again wrote no end.
        if !outcome.is_empty() {
            after.insert(0, idle(outcome));
        }
        second.went_on(after);
        second.lose();
        let (seen, status, _) = second.rest().await;
        match outcome {
            "succeeded" => assert!(matches!(status, TerminalStatus::Completed { .. })),
            "failed" => assert_eq!(
                failure(&status),
                "OpenCode ended the turn with an error while T3 Code was reconnecting."
            ),
            _ => assert!(matches!(status, TerminalStatus::Interrupted { .. })),
        }
        assert_eq!(said(&seen).last().unwrap(), "Sent while down.");
        let turn = seen.iter().rev().find_map(|event| match event {
            AdapterEvent::TurnUpdated { turn, .. } => Some(serde_json::to_value(turn).unwrap()),
            _ => None,
        });
        let usage = &turn.unwrap()["turnTokenUsage"];
        assert_eq!(usage["usageStatus"], "partial");
        assert_eq!(usage["inputTokens"], 100);
        assert_eq!(usage["models"], Value::Null);
    }
}

#[tokio::test]
async fn a_turn_whose_session_is_gone_breaks_the_thread() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.server.world().forgotten = true;
    second.lose();
    let (_, status, disposition) = second.rest().await;
    assert!(matches!(status, TerminalStatus::Interrupted { .. }));
    assert_eq!(disposition, Disposition::Broken);
}

/// Without its prompt in it, the history says nothing of the turn.
#[tokio::test]
async fn an_older_end_is_not_the_turns() {
    let mut second = Second::open().await;
    running(&mut second).await;
    let long = (0..120).map(|_| answered(json!([text("Long ago.")])));
    second.server.world().history = std::iter::once(idle("succeeded")).chain(long).collect();
    second.server.world().active = vec![SESSION];
    second.lose();
    let seen = second.back().await;
    assert_eq!(said(&seen), Vec::<String>::new());
    // Page after page was looked through.
    assert_eq!(second.reads("/api/session/ses_1/message"), 3);
    second.execution("session.execution.succeeded");
    let (_, status, _) = second.rest().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_steer_that_was_read_meanwhile_is_told_so() {
    for read in [true, false] {
        let mut second = Second::open().await;
        let turn = running(&mut second).await;
        let steer = quick(&second, &turn);
        second.runtime.steer_turn(steer).await.unwrap();
        let inbox = format!("msg_t3_steer_{SESSION}:steer");
        let mut after = vec![idle("succeeded")];
        if read {
            after.push(answered(json!([text("Quickly.")])));
            after.push(prompted(&inbox));
        }
        second.went_on(after);
        second.lose();
        let mut seen = Vec::new();
        if !read {
            // OpenCode still has it, so the turn is not over.
            seen.extend(second.back().await);
            second.execution("session.execution.started");
            let read = json!({"sessionID": SESSION, "inboxID": inbox});
            second.push("session.inbox.delivered", read);
            second.execution("session.execution.succeeded");
        }
        let (more, status, _) = second.rest().await;
        seen.extend(more);
        assert!(
            matches!(status, TerminalStatus::Completed { .. }),
            "{read} {status:?}"
        );
        let told: Vec<SteerStatus> = { seen.iter() }
            .filter_map(|event| match event {
                AdapterEvent::SteerUpdated { status, .. } => Some(*status),
                _ => None,
            })
            .collect();
        assert_eq!(told, [SteerStatus::Pending, SteerStatus::Completed]);
    }
}

/// The history calls the launch of a shell done while the shell runs.
#[tokio::test]
async fn a_shell_goes_on_in_its_row_and_its_end_is_found() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("shell", json!({"shellID": "sh_1"}));
    second.until_beside(true).await;
    let launch = json!({
        "status": "completed", "input": {"command": "watch"},
        "content": [text("It runs.")], "metadata": {"shellID": "sh_1"},
    });
    second.went_on(vec![answered(json!([call("call_shell", "shell", launch)]))]);
    second.server.world().active = vec![SESSION];
    second.server.world().jobs = vec![shell_job("sh_1", "running")];
    second.has_shell("sh_1", "running", None, "watching\n");
    second.lose();
    let seen = second.back().await;
    let ends = rows(&seen).into_iter();
    let ends = ends.filter(|it| it["type"] == "command_execution" && it["status"] != "running");
    assert_eq!(ends.count(), 0);
    second.over().await;
    assert!(second.works_beside().await);

    // Between turns, too: its end goes into the next gap.
    second.server.world().active.clear();
    second.server.world().jobs.clear();
    second.has_shell("sh_1", "exited", Some(0), "watching\ndone\n");
    second.lose();
    let seen = second.back().await;
    let rows = rows(&seen);
    let last = rows.last().unwrap();
    assert_eq!(last["status"], "completed");
    assert_eq!(last["output"], "watching\ndone\n");
    second.until_beside(false).await;
}

#[tokio::test]
async fn a_script_that_is_over_no_longer_counts() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    second.launched("execute", json!({"jobID": "job_2"}));
    second.over().await;
    let runs = json!({"kind": "codemode", "id": "job_2", "sessionID": SESSION});
    let mut runs = runs;
    runs["status"] = "running".into();
    second.server.world().jobs = vec![runs];
    second.lose();
    let seen = second.back().await;
    let left = seen.into_iter().rev().find_map(tasks).unwrap();
    assert_eq!(left.as_array().unwrap().len(), 1);
    assert_eq!(left[0]["taskId"], "job_2");
    second.server.world().jobs.clear();
    second.lose();
    second.back().await;
    assert!(!second.works_beside().await);
}

#[tokio::test]
async fn an_image_whose_report_was_missed_is_shown_from_the_history_or_the_list() {
    for listed in [false, true] {
        let mut second = Second::open().await;
        running(&mut second).await;
        let path = second.home.path().join("made");
        let saved = second.home.path().join("made.png");
        std::fs::write(&saved, b"not really").unwrap();
        let metadata = json!({"jobID": "job_1", "path": path, "model": "painter"});
        second.launched("experimental_image_generate", metadata);
        second.over().await;
        second.until_beside(true).await;
        let source = "experimental_image_generate";
        if listed {
            second.server.world().jobs = vec![json!({
                "kind": "image", "id": "job_1", "sessionID": SESSION, "status": "error",
                "path": path, "model": "painter",
            })];
        } else {
            let metadata = json!({"source": source, "jobID": "job_1", "state": "completed"});
            let text = format!("Saved image: {} (10 bytes).", saved.display());
            let report = json!({
                "id": "inbox_1", "type": "synthetic", "text": text, "metadata": metadata,
            });
            second.server.world().history = vec![report];
        }
        second.lose();
        let seen = second.back().await;
        let rows = rows(&seen);
        let last = rows.last().unwrap();
        assert_eq!(last["type"], "dynamic_tool");
        if listed {
            assert_eq!(last["status"], "failed");
            let words = format!("Image generation error. Output path: {}", path.display());
            assert!(last["output"].to_string().contains(&words), "{last}");
        } else {
            assert_eq!(last["status"], "completed");
            assert!(last["output"].to_string().contains("bm90IHJlYWxseQ=="));
        }
        assert!(!second.works_beside().await);
    }
}

#[tokio::test]
async fn a_subagent_beside_the_turn_whose_end_was_missed_shows_no_result() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.delegated("call_a", "ses_a");
    second.delegated("call_b", "ses_b");
    second.over().await;
    second.until_beside(true).await;
    second.server.world().active = vec!["ses_b"];
    second.lose();
    let seen = second.back().await;
    let subagents: Vec<Value> = { rows(&seen).into_iter() }
        .filter(|it| it["type"] == "subagent")
        .collect();
    let of = |call: &str| {
        let mut rows = subagents.iter();
        rows.rfind(|it| it["nativeItemRef"]["nativeId"] == call)
    };
    let lost = of("call_a").unwrap();
    assert_eq!(lost["status"], "interrupted");
    assert_eq!(
        lost["result"],
        "T3 Code lost its connection to OpenCode while this subagent ran, so its result is not shown."
    );
    assert!(of("call_b").is_none_or(|it| it["status"] == "running"));
    assert!(second.works_beside().await);
}

#[tokio::test]
async fn what_a_wake_did_before_the_gap_starts_no_run() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    second.over().await;
    let ended = json!({"source": "codemode", "jobID": "job_1", "state": "completed"});
    second.reported("inbox_1", ended);
    second.execution("session.execution.started");
    let read = json!({"sessionID": SESSION, "inboxID": "inbox_1"});
    second.push("session.inbox.delivered", read);
    let offer = tokio::time::timeout(Duration::from_secs(20), second.offers.recv());
    let offer = offer.await.unwrap().unwrap();
    assert!((offer.current)());
    second.lose();
    second.back().await;
    assert!(!(offer.current)());
    assert!(!second.works_beside().await);
}

#[tokio::test]
async fn questions_are_shown_by_the_lists_and_withdrawn_by_them() {
    let mut second = Second::open().await;
    running(&mut second).await;
    let asks = |id: &str| {
        json!({
            "sessionID": SESSION, "id": id, "action": "shell", "resources": ["ls"], "save": [],
        })
    };
    second.push("permission.asked", asks("per_1"));
    second.push("permission.asked", asks("per_2"));
    let request = |event: &AdapterEvent| match event {
        AdapterEvent::RuntimeRequestUpdated { request, .. } => {
            let request = serde_json::to_value(request).unwrap();
            let id = request["nativeRequestRef"]["nativeId"].as_str().unwrap();
            let status = request["status"].as_str().unwrap();
            Some((id.to_owned(), status.to_owned()))
        }
        _ => None,
    };
    let mut waiting = 0;
    second
        .event(|event| {
            waiting += usize::from(request(&event).is_some());
            (waiting == 2).then_some(())
        })
        .await;
    second.went_on(Vec::new());
    {
        let mut world = second.server.world();
        world.active = vec![SESSION];
        world.permissions = vec![asks("per_2"), asks("per_3")];
        let field = json!({
            "key": "q0", "type": "string", "label": "Color", "required": true,
            "options": [{"value": "Red", "label": "Red"}],
        });
        world.forms =
            vec![json!({"id": "frm_1", "sessionID": SESSION, "title": "?", "fields": [field]})];
    }
    second.lose();
    let seen = second.back().await;
    let told: Vec<(String, String)> = seen.iter().filter_map(request).collect();
    let told: Vec<(&str, &str)> = { told.iter() }
        .map(|(id, status)| (id.as_str(), status.as_str()))
        .collect();
    let wanted = [
        ("per_3", "pending"),
        ("frm_1", "pending"),
        ("per_1", "cancelled"),
    ];
    assert_eq!(told, wanted);
}

#[tokio::test]
async fn a_confirmed_stop_ends_the_turn_and_the_late_history_adds_nothing() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    second.went_on(vec![answered(json!([text("Sent while down.")]))]);
    second.server.world().active = vec![SESSION];
    second.stall("/message");
    second.lose();
    second.reached_stall().await;
    second.stop(turn, false).await;
    let (mut seen, status, _) = second.rest().await;
    assert!(matches!(status, TerminalStatus::Interrupted { .. }));
    second.server.release.notify_one();
    second.until_read("/api/session/ses_1/form", 1).await;
    second.execution("session.execution.interrupted");
    second.server.world().active.clear();
    // Another turn shows what was said since.
    second.runs = 1;
    second.start("two").await;
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    let (more, status, _) = second.rest().await;
    seen.extend(more);
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    assert_eq!(said(&seen), Vec::<String>::new());
}

#[tokio::test]
async fn a_goal_that_is_still_worked_at_keeps_its_turn() {
    let mut second = Second::open().await;
    let goal = json!({"objective": "Write it", "status": "active", "rounds": 1, "reason": ""});
    second.server.world().goal = Some(goal.clone());
    running(&mut second).await;
    second.went_on(vec![idle("succeeded")]);
    second.lose();
    let seen = second.back().await;
    let ends = |it: &AdapterEvent| matches!(it, AdapterEvent::TurnTerminal { .. });
    assert!(!seen.iter().any(ends));
    second.execution("session.execution.started");
    second.said("round two").await;
    let mut met = goal;
    met["status"] = "complete".into();
    second.server.world().goal = Some(met.clone());
    let changed = json!({"sessionID": SESSION, "goal": met});
    second.push("rpc.opencode.goal.changed", changed);
    second.execution("session.execution.succeeded");
    let ended = second.ended().await;
    assert!(
        matches!(ended, TerminalStatus::Completed { .. }),
        "{ended:?}"
    );
}

/// Four pauses of two seconds between five attempts, and no more.
#[tokio::test]
async fn a_configured_server_is_given_up_after_five_attempts() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.unavailable(503, usize::MAX);
    second.lose();
    for attempt in 1..5 {
        second.until_read("/api/session/active", attempt).await;
        second.clock.advance(Duration::from_millis(1999)).await;
        assert_eq!(second.reads("/api/session/active"), attempt);
        second.clock.advance(Duration::from_millis(1)).await;
    }
    let (_, status, disposition) = second.rest().await;
    assert_eq!(failure(&status), LOST);
    assert_eq!(disposition, Disposition::Broken);
    // Whoever holds the session hears that it is over, and opens another.
    second.over_for_good().await;
    assert_eq!(second.reads("/api/session/active"), 5);
    // The first stream, and one an attempt.
    assert_eq!(second.reads("/api/event"), 6);
    let turn = start_turn(&second.thread, 2, "two");
    let refused = second.runtime.start_turn(turn).await.unwrap_err();
    assert!(format!("{refused:?}").contains(LOST), "{refused:?}");
    assert_eq!(second.requests("/prompt"), 1);
}

#[tokio::test]
async fn a_server_of_talias_own_is_asked_as_long_as_it_lives() {
    let mut second = Second::on(Arc::default(), true).await;
    running(&mut second).await;
    second.went_on(Vec::new());
    second.server.world().active = vec![SESSION];
    second.unavailable(503, 6);
    second.lose();
    // Twice as long each time, and never more than 30 seconds.
    for (asked, pause) in [2, 4, 8, 16, 30, 30].into_iter().enumerate() {
        second.until_read("/api/session/active", asked + 1).await;
        let pause = Duration::from_secs(pause);
        second.clock.advance(pause - Duration::from_millis(1)).await;
        assert_eq!(second.reads("/api/session/active"), asked + 1);
        second.clock.advance(Duration::from_millis(1)).await;
    }
    second.back().await;
    // It is the same stream all the time.
    assert_eq!(second.reads("/api/event"), 2);
    second.execution("session.execution.succeeded");
    let (_, status, _) = second.rest().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
}

#[tokio::test]
async fn a_server_of_talias_own_that_refuses_is_asked_once() {
    let mut second = Second::on(Arc::default(), true).await;
    running(&mut second).await;
    second.unavailable(401, usize::MAX);
    second.lose();
    let (_, status, _) = second.rest().await;
    assert_eq!(failure(&status), LOST);
    second.over_for_good().await;
    assert_eq!(second.reads("/api/session/active"), 1);
}

#[tokio::test]
async fn a_silent_stream_is_a_lost_one() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.went_on(Vec::new());
    second.server.world().active = vec![SESSION];
    second.clock.advance(Duration::from_secs(44)).await;
    assert_eq!(second.reads("/api/event"), 1);
    second.clock.advance(Duration::from_secs(1)).await;
    second.back().await;
    assert_eq!(second.reads("/api/event"), 2);
}

#[tokio::test]
async fn a_prompt_waits_for_the_server_and_is_sent_once() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    second.over().await;
    second.unavailable(503, 1);
    second.lose();
    second.until_read("/api/session/active", 1).await;
    let turn = start_turn(&second.thread, 2, "two");
    let runtime = Arc::clone(&second.runtime);
    let started = tokio::spawn(async move { runtime.start_turn(turn).await });
    second.clock.advance(Duration::from_millis(1999)).await;
    assert_eq!(second.requests("/prompt"), 1);
    second.clock.advance(Duration::from_millis(1)).await;
    let started = tokio::time::timeout(Duration::from_secs(20), started);
    started.await.unwrap().unwrap().unwrap();
    assert_eq!(second.requests("/prompt"), 2);
}

#[tokio::test]
async fn a_prompt_that_waited_too_long_is_not_sent() {
    let second = Second::on(Arc::default(), true).await;
    second.stall("/api/event");
    second.lose();
    // The new stream is asked for again and again, and never opens.
    second.reached_stall().await;
    let turn = start_turn(&second.thread, 1, "one");
    let runtime = Arc::clone(&second.runtime);
    let started = tokio::spawn(async move { runtime.start_turn(turn).await });
    let waits = second.clock.sleepers();
    while second.clock.sleepers() == waits {
        tokio::task::yield_now().await;
    }
    for _ in 0..30 {
        second.stall("/api/event");
        second.clock.advance(Duration::from_secs(1)).await;
    }
    let started = tokio::time::timeout(Duration::from_secs(20), started);
    let refused = started.await.unwrap().unwrap().unwrap_err();
    assert!(format!("{refused:?}").contains(RECONNECTING), "{refused:?}");
    assert_eq!(second.requests("/prompt"), 0);
}

/// The stream was heard when the turn was asked for, and breaks before its
/// prompt is sent.
#[tokio::test]
async fn a_stream_that_breaks_while_a_turn_is_set_up_starts_none() {
    let mut second = Second::open().await;
    second.stall("/model");
    let turn = start_turn(&second.thread, 1, "one");
    let runtime = Arc::clone(&second.runtime);
    let started = tokio::spawn(async move { runtime.start_turn(turn).await });
    second.reached_stall().await;
    second.stall("/api/event");
    second.lose();
    second
        .event(|event| {
            let lost = phases(&[event]) == [Some("connecting".to_owned())];
            lost.then_some(())
        })
        .await;
    second.server.release.notify_one();
    let started = tokio::time::timeout(Duration::from_secs(20), started);
    let started = started.await.expect("the start never returned").unwrap();
    let refused = started.unwrap_err();
    assert!(format!("{refused:?}").contains(RECONNECTING), "{refused:?}");
    assert_eq!(second.requests("/prompt"), 0);
}

/// An execution ended before the gap, and the turn waited for a steer to be
/// read. Another one runs since.
#[tokio::test]
async fn a_turn_that_runs_again_is_not_over_when_its_steer_is_dropped() {
    let mut second = Second::open().await;
    let (_, inbox) = steered(&mut second).await;
    second.said("second").await;
    second.went_on(Vec::new());
    second.server.world().active = vec![SESSION];
    second.lose();
    second.back().await;
    let dropped = json!({"sessionID": SESSION, "inboxID": inbox});
    second.push("session.inbox.cancelled", dropped);
    second.push(
        "session.text.ended",
        json!({
            "sessionID": SESSION, "assistantMessageID": "msg_after", "ordinal": 0,
            "text": "Arrived after.",
        }),
    );
    second.execution("session.execution.succeeded");
    let (seen, status, _) = second.rest().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
    let words = said(&seen);
    assert_eq!(words.last().unwrap(), "Arrived after.");
}

/// Nobody hears the end of the execution that Stop ended: the first one after
/// the gap is the next turn's.
#[tokio::test]
async fn a_stop_whose_end_is_missed_does_not_take_the_next_turns() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    second.unavailable(503, 1);
    second.lose();
    second.until_read("/api/session/active", 1).await;
    second.stop(turn, false).await;
    let (_, status, _) = second.rest().await;
    assert!(matches!(status, TerminalStatus::Interrupted { .. }));
    second.clock.advance(Duration::from_secs(2)).await;
    second
        .event(|event| (phases(&[event]) == [None]).then_some(()))
        .await;
    second.runs = 1;
    second.start("two").await;
    second.execution("session.execution.started");
    second.execution("session.execution.succeeded");
    let (_, status, _) = second.rest().await;
    assert!(
        matches!(status, TerminalStatus::Completed { .. }),
        "{status:?}"
    );
}

/// The run of a wake never comes, and nothing else names the subagent it
/// started.
#[tokio::test]
async fn what_a_lost_wake_started_is_stopped() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    second.over().await;
    let ended = json!({"source": "codemode", "jobID": "job_1", "state": "completed"});
    second.reported("inbox_1", ended);
    second.execution("session.execution.started");
    let created = json!({"sessionID": "ses_a", "parentID": SESSION, "title": "Sleep"});
    second.push("session.created", created);
    let offer = tokio::time::timeout(Duration::from_secs(20), second.offers.recv());
    offer.await.unwrap().unwrap();
    second.server.world().active = vec!["ses_a"];
    second.lose();
    second.back().await;
    second.until_requested("/ses_a/interrupt", 1).await;
    second.until_beside(false).await;
}

#[tokio::test]
async fn a_retry_goes_on_as_the_history_has_it() {
    let retry = json!({
        "attempt": 2, "at": 5000, "error": {"type": "unknown", "message": "Overloaded."},
    });
    let of = |events: &[AdapterEvent]| {
        let rows = rows(events).into_iter();
        let mut rows = rows.filter(|it| it["retry"].is_object());
        rows.next_back()
            .map(|it| (it["status"].clone(), it["retry"].clone()))
    };
    for announced in [true, false] {
        let mut second = Second::open().await;
        running(&mut second).await;
        let mut response = answered(json!([]));
        if announced {
            let mut data = retry.clone();
            data["sessionID"] = SESSION.into();
            second.push("session.retry.scheduled", data);
            // It answers since.
            response = answered(json!([text("Sent while down.")]));
        } else {
            response["retry"] = retry.clone();
        }
        second.went_on(vec![response]);
        second.server.world().active = vec![SESSION];
        second.lose();
        let seen = second.back().await;
        let (status, shown) = of(&seen).expect("no retry was shown");
        assert_eq!(status, if announced { "completed" } else { "running" });
        assert_eq!(shown["attempt"], 1);
        let left = if announced { 4999 } else { 5000 };
        assert_eq!(shown["retryDelayMs"], left);
    }
}

/// A prompt of another client that waited before the gap: an execution may
/// have begun with it unheard, so it does not say where a later one begins.
#[tokio::test]
async fn a_prompt_from_before_the_gap_does_not_begin_the_history_of_a_wake() {
    let mut second = Second::open().await;
    let payload = json!({"text": "first?", "files": []});
    let item = json!({"type": "user", "payload": payload});
    let waits = json!({"sessionID": SESSION, "inboxID": "msg_a", "item": item});
    second.push("session.inbox.enqueued", waits);
    second.lose();
    second.back().await;
    second.execution("session.execution.started");
    let read = json!({"sessionID": SESSION, "inboxID": "msg_a"});
    second.push("session.inbox.delivered", read);
    second.execution("session.execution.succeeded");
    let offer = tokio::time::timeout(Duration::from_secs(20), second.offers.recv());
    let offer = offer.await.unwrap().unwrap();
    second.go_on(&offer).await;
    let (seen, _, _) = second.rest().await;
    let turn = seen.iter().rev().find_map(|event| match event {
        AdapterEvent::TurnUpdated { turn, .. } => Some(serde_json::to_value(turn).unwrap()),
        _ => None,
    });
    assert_ne!(turn.unwrap()["nativeTurnRef"]["nativeId"], "msg_a");
}
