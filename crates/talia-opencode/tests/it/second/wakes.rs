//! What OpenCode goes on with by itself: it is held, a run is asked for, and
//! that run shows it (upstream's tests of the same in
//! `OpenCode2Adapter.test.ts`).

use talia_provider::{ContinuationDelivery, StartTurn};

use super::*;

/// What a turn showed, as `type: text`.
fn words(item: &TurnItem) -> Option<String> {
    let item = serde_json::to_value(item).unwrap();
    let text = item["text"].as_str().or(item["summary"].as_str())?;
    Some(format!("{}: {text}", item["type"].as_str().unwrap()))
}

impl Second {
    async fn offer(&mut self) -> ContinuationRequest {
        let next = tokio::time::timeout(Duration::from_secs(20), self.offers.recv());
        next.await.expect("no run was asked for").unwrap()
    }

    fn continuation(&mut self, offer: &ContinuationRequest) -> StartTurn {
        self.runs += 1;
        let text = offer.detail.clone().unwrap_or_default();
        let mut turn = start_turn(&self.thread, self.runs, &text);
        // The run is known by the message that was asked for.
        let ContinuationDelivery::BufferedAs(id) = &offer.delivery else {
            panic!("nothing names the run");
        };
        turn.message.message_id = id.clone();
        turn.message.created_by = "agent".to_owned();
        turn.message.creation_source = "provider".to_owned();
        turn
    }

    /// The run that was asked for begins.
    pub(super) async fn go_on(&mut self, offer: &ContinuationRequest) {
        let turn = self.continuation(offer);
        self.runtime.start_turn(turn).await.unwrap();
    }

    /// What is shown until the turn ends, and the record of the turn then.
    async fn shown(&mut self) -> (Vec<String>, ProviderTurn) {
        let mut shown = Vec::new();
        let mut last = None;
        self.event(|event| {
            match event {
                AdapterEvent::TurnItemUpdated { item, .. } => shown.extend(words(&item)),
                AdapterEvent::TurnUpdated { turn, .. } => last = Some(*turn),
                AdapterEvent::TurnTerminal { .. } => return Some(()),
                _ => {}
            }
            None
        })
        .await;
        (shown, last.unwrap())
    }

    fn enqueued(&self, inbox: &str, item: Value) {
        let data = json!({"sessionID": SESSION, "inboxID": inbox, "item": item});
        self.push("session.inbox.enqueued", data);
    }

    fn delivered(&self, inbox: &str) {
        let data = json!({"sessionID": SESSION, "inboxID": inbox});
        self.push("session.inbox.delivered", data);
    }

    fn says(&self, words: &str) {
        let data = json!({
            "sessionID": SESSION, "assistantMessageID": format!("msg_{words}"),
            "ordinal": 0, "text": words,
        });
        self.push("session.text.ended", data);
    }

    /// The turn calls a subagent that works beside it.
    pub(super) fn delegated(&self, call: &str, child: &str) {
        let of = |more: Value| {
            let mut data = json!({"sessionID": SESSION, "id": call});
            data.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            data
        };
        self.push(
            "session.tool.input.started",
            of(json!({"name": "subagent"})),
        );
        let input = json!({"description": "Sleep", "prompt": "work", "background": true});
        self.push("session.tool.called", of(json!({ "input": input })));
        let created = json!({"sessionID": child, "parentID": SESSION, "title": "Sleep"});
        self.push("session.created", created);
        let metadata = json!({"sessionID": child, "status": "running"});
        self.push("session.tool.success", of(json!({ "metadata": metadata })));
    }

    /// Its report wakes the session, which answers `words` and goes on.
    fn woken(&self, inbox: &str, child: &str, report: &str, words: &str) {
        let text = format!("<subagent sessionID=\"{child}\">\n{report}\n</subagent>");
        let metadata = json!({"source": "subagent", "childID": child, "state": "completed"});
        let payload = json!({"text": text, "metadata": metadata});
        self.enqueued(inbox, json!({"type": "synthetic", "payload": payload}));
        self.execution("session.execution.started");
        self.delivered(inbox);
        self.says(words);
    }
}

#[tokio::test]
async fn what_a_report_wakes_the_model_to_say_is_a_run_of_its_own() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.delegated("call_a", "ses_a");
    second.over().await;
    second.ended().await;
    second.woken("inbox_a", "ses_a", "A project.", "It is one.");
    let offer = second.offer().await;
    let told = serde_json::to_value(&offer.notification).unwrap();
    assert_eq!(told["summary"], "Subagent \"Sleep\" finished");
    assert_eq!(told["outcome"], "completed");
    assert!(offer.detail.as_deref().unwrap().contains("A project."));
    assert!((offer.current)());
    assert!(second.works_beside().await);

    // Nothing of it is shown before the run is there, and it goes on in it.
    second.go_on(&offer).await;
    assert!(!(offer.current)());
    second.execution("session.execution.succeeded");
    let (shown, turn) = second.shown().await;
    let own: Vec<&String> = { shown.iter() }
        .filter(|it| !it.starts_with("subagent"))
        .collect();
    assert_eq!(own, ["assistant_message: It is one."]);
    // Undo and fork cut at the report.
    let turn = serde_json::to_value(&turn).unwrap();
    assert_eq!(turn["nativeTurnRef"]["nativeId"], "inbox_a");
    assert_eq!(turn["status"], "completed");
    second.until_beside(false).await;
}

#[tokio::test]
async fn a_run_shows_only_its_own_and_those_before_it_never_came() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.delegated("call_a", "ses_a");
    second.delegated("call_b", "ses_b");
    second.execution("session.execution.succeeded");
    second.woken("inbox_a", "ses_a", "A.", "Reply A.");
    second.execution("session.execution.succeeded");
    second.woken("inbox_b", "ses_b", "B.", "Reply B.");
    second.execution("session.execution.succeeded");
    let (first, next) = (second.offer().await, second.offer().await);
    // The first run is cancelled before it starts.
    second.ended().await;
    second.go_on(&next).await;
    let (shown, _) = second.shown().await;
    let said: Vec<&String> = { shown.iter() }
        .filter(|it| it.starts_with("assistant"))
        .collect();
    assert_eq!(said, ["assistant_message: Reply B."]);
    assert!(!(first.current)());
    second.until_beside(false).await;
}

#[tokio::test]
async fn what_another_client_sends_is_shown_in_the_run_that_answers_it() {
    let mut second = Second::open().await;
    let prompt = |text: &str| json!({"type": "user", "payload": {"text": text, "files": []}});
    // One of talia's own comes after the turn that sent it failed.
    let own = format!("msg_t3_turn_{SESSION}:attempt:late");
    second.enqueued(&own, prompt("mine"));
    second.enqueued("msg_a", prompt("first?"));
    second.execution("session.execution.started");
    second.delivered(&own);
    second.delivered("msg_a");
    second.enqueued("msg_b", prompt("second?"));
    second.delivered("msg_b");
    second.says("Both!");
    second.execution("session.execution.succeeded");
    let offer = second.offer().await;
    assert!(offer.notification.is_none() && offer.detail.is_none());
    second.go_on(&offer).await;
    let (shown, turn) = second.shown().await;
    let wanted = [
        "user_message: first?",
        "user_message: second?",
        "assistant_message: Both!",
    ];
    assert_eq!(shown, wanted);
    let turn = serde_json::to_value(&turn).unwrap();
    assert_eq!(turn["nativeTurnRef"]["nativeId"], "msg_a");
}

#[tokio::test]
async fn a_persons_turn_joins_what_runs_already() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    second.over().await;
    second.ended().await;
    let ended = json!({"source": "codemode", "jobID": "job_1", "state": "completed"});
    second.reported("inbox_1", ended);
    second.execution("session.execution.started");
    second.delivered("inbox_1");
    second.says("It is over.");
    let offer = second.offer().await;
    second.until_beside(true).await;

    second.runs = 1;
    second.start("and now?").await;
    assert_eq!(second.requests("/prompt"), 2);
    assert!(!(offer.current)());
    second.execution("session.execution.succeeded");
    let (shown, joined) = second.shown().await;
    assert_ne!(joined.id, turn);
    assert!(
        shown.contains(&"assistant_message: It is over.".to_owned()),
        "{shown:?}"
    );

    // Its own run was made all the same, and has nothing to do.
    second.go_on(&offer).await;
    let (shown, turn) = second.shown().await;
    assert_eq!(shown, Vec::<String>::new());
    assert!(turn.completed_at.is_some());
}

#[tokio::test]
async fn stop_drops_what_no_run_took_and_ends_what_it_started() {
    let mut second = Second::open().await;
    let turn = running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    second.over().await;
    let ended = json!({"source": "codemode", "jobID": "job_1", "state": "completed"});
    second.reported("inbox_1", ended);
    second.execution("session.execution.started");
    second.delivered("inbox_1");
    let offer = second.offer().await;
    // A subagent of the wake, which no call has named yet.
    let created = json!({"sessionID": "ses_a", "parentID": SESSION, "title": "Sleep"});
    second.push("session.created", created);
    let below = json!({"sessionID": "ses_b", "parentID": "ses_a", "title": "Sleep"});
    second.push("session.created", below);
    // Another wake says that all of it was heard.
    second.execution("session.execution.succeeded");
    second.execution("session.execution.started");
    let next = second.offer().await;
    assert!((offer.current)() && (next.current)());
    second.stop(turn, true).await;
    assert!(!(offer.current)() && !(next.current)());
    second.until_requested("/ses_a/interrupt", 1).await;
    second.until_requested("/ses_b/interrupt", 1).await;
    assert_eq!(second.requests("/ses_1/interrupt"), 1);
    second.until_beside(false).await;
}

#[tokio::test]
async fn a_report_that_a_running_turn_reads_is_shown_there() {
    let mut second = Second::open().await;
    running(&mut second).await;
    second.launched("execute", json!({"jobID": "job_1"}));
    second.says("The answer.");
    let failed = json!({"source": "codemode", "jobID": "job_1", "state": "error"});
    second.reported("inbox_1", failed);
    second.delivered("inbox_1");
    second.execution("session.execution.succeeded");
    let mut shown = Vec::new();
    second
        .event(|event| {
            if let AdapterEvent::TurnItemUpdated { item, .. } = &event {
                let phase = serde_json::to_value(item).unwrap()["phase"].clone();
                shown.extend(words(item).map(|words| (words, phase)));
            }
            matches!(event, AdapterEvent::TurnTerminal { .. }).then_some(())
        })
        .await;
    // The answer is marked, so that what follows does not fold it away.
    let answer = "assistant_message: The answer.".to_owned();
    let told = "notification: Background task \"Code Mode script\" failed".to_owned();
    let wanted = [
        (answer.clone(), Value::Null),
        (answer, json!("final_answer")),
        (told, Value::Null),
    ];
    assert_eq!(shown[shown.len() - 3..], wanted);
    assert!(second.offers.try_recv().is_err());
}
