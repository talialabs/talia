//! Compaction in the background, after upstream's cases in
//! `provider-opencode/src/server/adapter.test.ts`.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{
    AdapterEvent, ForkThread, PreparedCompaction, RollbackTarget, RollbackThread,
};
use tokio::sync::oneshot;

use super::fake::{Opened, native, reply, said, user};

const COPY: &str = "copy-1";

/// `BG_SOURCE`
fn source() -> Vec<Value> {
    let image = json!({"type": "file", "mime": "image/png", "url": "data:image/png;base64,AAAA"});
    vec![
        user("msg-1", "remember the code"),
        reply("msg-2", json!([{"type": "text", "text": "ok"}, image])),
        user("msg-3", "run the tests"),
        said("msg-4", "running them"),
    ]
}

fn with(mut messages: Vec<Value>, more: impl IntoIterator<Item = Value>) -> Vec<Value> {
    messages.extend(more);
    messages
}

/// A session whose thread has [`source`] behind it, with the switch on.
async fn opened() -> Opened {
    let opened = Opened::new(true).await;
    set_source(&opened, source());
    opened
}

fn set_source(opened: &Opened, messages: Vec<Value>) {
    let native = opened.native();
    opened.fake.world().messages.insert(native, messages);
}

fn messages(opened: &Opened, session: &str) -> Option<Vec<Value>> {
    opened.fake.world().messages.get(session).cloned()
}

async fn prepare(opened: &Opened) -> Result<PreparedCompaction, String> {
    let made = opened
        .runtime
        .prepare_compaction(&opened.thread, &Opened::selection())
        .await;
    match made {
        Ok(prepared) => Ok(prepared.expect("there is a cut")),
        Err(talia_provider::AdapterError::Protocol { detail, .. }) => Err(detail),
        Err(error) => Err(error.to_string()),
    }
}

async fn apply(opened: &Opened, prepared: &PreparedCompaction) -> Option<ProviderThread> {
    opened
        .runtime
        .apply_prepared_compaction(&opened.thread, prepared, &Opened::selection())
        .await
        .unwrap()
}

/// The messages talia wrote into sessions.
fn written(opened: &Opened) -> Vec<String> {
    let world = opened.fake.world();
    let calls = world.calls.iter().map(|(call, _)| call.clone());
    calls
        .filter(|call| call.starts_with("POST ") && call.ends_with("/message"))
        .collect()
}

fn calls(opened: &Opened, ending: &str) -> Vec<(String, Value)> {
    let world = opened.fake.world();
    let found = world
        .calls
        .iter()
        .filter(|(call, _)| call.ends_with(ending));
    found.cloned().collect()
}

#[tokio::test]
async fn a_copy_is_made_while_a_turn_runs_and_kept_once_another_writes_into_it() {
    let mut opened = opened().await;
    opened.start("run the tests").await;
    let unfinished = json!({
        "info": {"id": "msg-5", "role": "assistant", "time": {"created": 3}},
        "parts": [],
    });
    set_source(&opened, with(source(), [unfinished]));

    let prepared = prepare(&opened).await.unwrap();

    assert_eq!(prepared.native_thread_id, COPY);
    assert_eq!(prepared.source_native_thread_id, opened.native());
    let forked = format!("POST /session/{}/fork", opened.native());
    assert_eq!(
        opened.fake.world().requests(&forked),
        [json!({"messageID": "msg-5"})]
    );
    assert_eq!(
        opened
            .fake
            .world()
            .requests("POST /session/copy-1/summarize"),
        [json!({"providerID": "anthropic", "modelID": "claude-parity", "auto": false})]
    );
    assert!(calls(&opened, "/abort").is_empty());
    assert_eq!(opened.prompted(), [opened.native()]);

    let mut continued = messages(&opened, COPY).unwrap();
    continued.push(user("msg-7", "keep me"));
    opened
        .fake
        .world()
        .messages
        .insert(COPY.to_owned(), continued.clone());
    opened.runtime.discard_prepared_compaction(&prepared).await;
    assert_eq!(messages(&opened, COPY), Some(continued));
}

#[tokio::test]
async fn a_copy_that_does_not_match_the_cut_or_was_not_compacted_is_refused_and_removed() {
    let edited = opened().await;
    edited.fake.on("fork", |world, copy| {
        world.messages.get_mut(copy).unwrap()[0]["parts"][0]["text"] = json!("edited");
        Ok(())
    });
    assert_eq!(
        prepare(&edited).await.unwrap_err(),
        "OpenCode's copy does not match the cut"
    );
    assert!(calls(&edited, "/summarize").is_empty());

    let empty = opened().await;
    empty.fake.on("summarize", |world, copy| {
        let summary = world.messages.get_mut(copy).unwrap().last_mut().unwrap();
        summary["parts"] = json!([]);
        Ok(())
    });
    assert_eq!(
        prepare(&empty).await.unwrap_err(),
        "OpenCode did not compact the copy"
    );
    // Nothing of another client's is in it: it goes.
    assert!(messages(&empty, COPY).is_none());
}

#[tokio::test]
async fn a_move_that_is_not_committed_is_undone() {
    let mut opened = opened().await;
    let prepared = prepare(&opened).await.unwrap();

    let moved = apply(&opened, &prepared).await.unwrap();
    assert_eq!(native(&moved), COPY);
    // 200 000 of context less the 32 000 a reply may take.
    assert_eq!(
        opened.runtime.compaction_threshold(COPY).await,
        Some(168_000)
    );

    opened.runtime.discard_prepared_compaction(&prepared).await;
    assert!(messages(&opened, COPY).is_none());
    assert_eq!(opened.runtime.compaction_threshold(COPY).await, None);
    opened.start("next").await;
    assert_eq!(opened.prompted(), [opened.native()]);
}

#[tokio::test]
async fn a_failed_abort_is_tried_again_at_the_end_only_for_our_own_summary() {
    for outcome in ["streaming", "completed", "edited", "replaced"] {
        let opened = opened().await;
        opened.fake.on("summarize", |world, copy| {
            let summary = world.messages.get_mut(copy).unwrap().last_mut().unwrap();
            let parent = summary["info"]["parentID"].clone();
            *summary = json!({
                "info": {
                    "id": "summary", "role": "assistant", "summary": true,
                    "parentID": parent, "time": {"created": 4},
                },
                "parts": [],
            });
            Ok(())
        });
        let mut aborts = 0;
        opened.fake.on("abort", move |world, copy| {
            // Closing a session of a server somebody else runs stops the
            // thread's own session too.
            if copy != COPY {
                return Ok(());
            }
            aborts += 1;
            let messages = world.messages.get_mut(copy).unwrap();
            let count = messages.len();
            if aborts == 1 {
                match outcome {
                    "edited" => messages.push(user("new", "keep this")),
                    _ => {
                        let summary = &mut messages[count - 1];
                        summary["parts"] = json!([{"type": "text", "text": "new text"}]);
                        if outcome == "completed" {
                            summary["info"]["time"]["completed"] = json!(5);
                            // OpenCode points at the turns it keeps only then.
                            let kept = messages[2]["info"]["id"].clone();
                            messages[count - 2]["parts"][0]["tail_start_id"] = kept;
                        }
                    }
                }
                return Err(());
            }
            if outcome == "replaced" {
                messages[count - 1]["info"]["id"] = json!("replacement");
            }
            Ok(())
        });

        assert_eq!(
            prepare(&opened).await.unwrap_err(),
            "OpenCode did not compact the copy",
            "{outcome}"
        );
        opened.runtime.close().await;

        let expected = if outcome == "edited" { 1 } else { 2 };
        let asked = calls(&opened, &format!("/{COPY}/abort"));
        assert_eq!(asked.len(), expected, "{outcome}");
        assert!(messages(&opened, &opened.native()).is_some());
        let kept = messages(&opened, COPY).is_some();
        assert_eq!(kept, matches!(outcome, "edited" | "replaced"), "{outcome}");
    }
}

#[tokio::test]
async fn the_end_of_the_session_removes_only_the_copies_that_were_not_used() {
    for action in ["idle", "discard", "apply", "reject", "retry", "edited"] {
        let opened = opened().await;
        let mut fail = matches!(action, "retry" | "edited");
        opened.fake.on("delete", move |_, _| {
            if std::mem::take(&mut fail) {
                return Err(());
            }
            Ok(())
        });
        let prepared = prepare(&opened).await.unwrap();
        match action {
            "discard" => opened.runtime.discard_prepared_compaction(&prepared).await,
            "retry" | "edited" => {
                opened.runtime.discard_prepared_compaction(&prepared).await;
                assert!(messages(&opened, COPY).is_some(), "{action}");
                if action == "edited" {
                    let mut world = opened.fake.world();
                    let copy = world.messages.get_mut(COPY).unwrap();
                    copy.push(user("new", "keep this"));
                }
            }
            "reject" => {
                let native = opened.native();
                let mut world = opened.fake.world();
                world.infos.get_mut(&native).unwrap()["revert"] = json!({"messageID": "msg-3"});
            }
            _ => {}
        }
        if matches!(action, "apply" | "reject" | "retry") {
            let moved = apply(&opened, &prepared).await;
            match action {
                "apply" => assert_eq!(native(&moved.unwrap()), COPY),
                _ => assert!(moved.is_none(), "{action}"),
            }
        }

        opened.runtime.close().await;

        assert!(messages(&opened, &opened.native()).is_some(), "{action}");
        let kept = messages(&opened, COPY).is_some();
        assert_eq!(kept, matches!(action, "apply" | "edited"), "{action}");
    }
}

fn provider_turn(id: &str, ordinal: i64, native: &str) -> ProviderTurn {
    let value = json!({
        "id": id, "providerThreadId": "thread", "nodeId": "node", "runAttemptId": null,
        "nativeTurnRef": {"driver": "opencode", "nativeId": native, "strength": "weak"},
        "ordinal": ordinal, "status": "completed", "startedAt": null, "completedAt": null,
    });
    talia_contracts::stored::as_written(|| serde_json::from_value(value)).unwrap()
}

async fn fork(
    opened: &Opened,
    thread: &ProviderThread,
    turns: &[ProviderTurn],
    at: &ProviderTurn,
    target: &str,
) -> Result<ProviderThread, talia_provider::AdapterError> {
    opened
        .runtime
        .fork_thread(ForkThread {
            source: thread.clone(),
            source_turns: turns.to_vec(),
            turn: Some(at.id.clone()),
            message: None,
            target_thread: talia_contracts::stored::as_written(|| {
                serde_json::from_value(json!(target))
            })
            .unwrap(),
            owner_node: None,
            model_selection: None,
            runtime_policy: None,
        })
        .await
}

#[tokio::test]
async fn the_thread_moves_to_the_copy_with_the_work_done_since_the_cut() {
    let mut opened = opened().await;
    let first = opened.native();
    let tool = json!({
        "type": "tool", "tool": "bash", "callID": "call-1",
        "state": {
            "status": "completed", "input": {"command": "echo TAIL"}, "output": "TAIL-OUTPUT",
            "title": "echo", "metadata": {}, "time": {"start": 1, "end": 2},
        },
    });
    // The cut is taken before the tail is there.
    let prepared = prepare(&opened).await.unwrap();
    let original = with(
        source(),
        [
            reply("msg-5", json!([tool])),
            said("msg-6", "The tests print TAIL-OUTPUT."),
        ],
    );
    set_source(&opened, original.clone());

    let moved = apply(&opened, &prepared).await.unwrap();

    assert_eq!(native(&moved), COPY);
    let sent = opened.fake.world().requests("POST /session/copy-1/message");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0]["model"],
        json!({"providerID": "anthropic", "modelID": "claude-parity"})
    );
    assert_eq!(sent[0]["agent"], "build");
    assert_eq!(sent[0]["noReply"], true);
    assert_eq!(sent[0]["parts"][0]["synthetic"], true);
    assert_eq!(
        sent[0]["parts"][0]["text"],
        "The conversation continued after the summary above. What happened since, in order:\n\n\
         Assistant called bash with {\"command\":\"echo TAIL\"}\n\
         bash returned: TAIL-OUTPUT\n\n\
         Assistant: The tests print TAIL-OUTPUT."
    );
    let from = &sent[0]["parts"][0]["metadata"]["t3CompactedFrom"];
    assert_eq!(
        (from["id"].as_str(), from["count"].as_i64()),
        (Some(first.as_str()), Some(6))
    );

    // What OpenCode says of the copy is the thread's now.
    opened.fake.push(json!({
        "type": "session.status",
        "properties": {"sessionID": first, "status": {"type": "busy"}},
    }));
    opened.fake.push(json!({
        "type": "session.status",
        "properties": {"sessionID": COPY, "status": {"type": "busy"}},
    }));
    let changed = opened
        .event(|event| match event {
            AdapterEvent::ThreadUpdated { thread, .. } => Some(native(&thread)),
            _ => None,
        })
        .await;
    assert_eq!(changed, COPY);

    let turns = [
        provider_turn("turn-1", 1, "msg-1"),
        provider_turn("turn-2", 2, "msg-3"),
    ];
    set_source_of(
        &opened,
        &first,
        with(original.clone(), [user("later", "more work")]),
    );
    let rewound = opened
        .runtime
        .rollback_thread(RollbackThread {
            provider_thread: moved.clone(),
            target: RollbackTarget::Turn {
                checkpoint: talia_contracts::stored::as_written(|| {
                    serde_json::from_value(json!("checkpoint"))
                })
                .unwrap(),
                run_ordinal: 1,
                turn: Box::new(turns[0].clone()),
                message: None,
            },
            turns: turns.to_vec(),
        })
        .await
        .unwrap();
    assert_eq!(native(&rewound.provider_thread), "copy-2");

    let forked = fork(&opened, &moved, &turns, &turns[0], "fork")
        .await
        .unwrap();
    assert_eq!(native(&forked), "copy-3");
    let gone = [
        turns[0].clone(),
        turns[1].clone(),
        provider_turn("turn-3", 3, "msg-gone"),
    ];
    assert!(
        fork(&opened, &moved, &gone, &turns[1], "lost")
            .await
            .is_err()
    );
    let mut edited = original.clone();
    edited[0] = user("msg-1", "edited");
    set_source_of(&opened, &first, edited);
    assert!(
        fork(&opened, &moved, &turns, &turns[0], "edited")
            .await
            .is_err()
    );
    set_source_of(&opened, &first, original);

    // Copies of copies are followed back to where the message is.
    let mut head = COPY.to_owned();
    for step in 2..=9 {
        let next = format!("{COPY}-{step}");
        let behind = messages(&opened, &head).unwrap();
        let text = talia_json::stringify(&Value::Array(behind.clone()));
        let from = json!({"id": head, "count": behind.len(), "snapshot": sha256(&text)});
        let tail = json!({
            "info": {"id": format!("{next}-tail"), "role": "user", "time": {"created": 5}},
            "parts": [{
                "type": "text", "text": "since", "synthetic": true,
                "metadata": {"t3CompactedFrom": from},
            }],
        });
        set_source_of(&opened, &next, vec![tail]);
        head = next;
    }
    let mut deep = moved.clone();
    let mut reference = serde_json::to_value(&deep.native_thread_ref).unwrap();
    reference["nativeId"] = json!(head);
    deep.native_thread_ref = serde_json::from_value(reference).unwrap();
    fork(&opened, &deep, &turns, &turns[0], "deep")
        .await
        .unwrap();
    let asked = opened.fake.world().calls.last().cloned().unwrap();
    assert_eq!(
        asked,
        (
            format!("POST /session/{first}/fork"),
            json!({"messageID": "msg-3"})
        )
    );

    opened.thread = moved;
    opened.start("next").await;
    assert_eq!(opened.prompted(), [COPY]);
}

fn set_source_of(opened: &Opened, session: &str, messages: Vec<Value>) {
    let mut world = opened.fake.world();
    world.messages.insert(session.to_owned(), messages);
}

fn sha256(text: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::test]
async fn the_source_is_kept_when_a_client_does_something_while_the_copy_is_written() {
    for change in [
        "gains a message",
        "rewinds",
        "rewrites the tail",
        "receives a wake",
    ] {
        let mut opened = Opened::new(true).await;
        let before = if change == "receives a wake" {
            source()
        } else {
            with(source(), [said("msg-5", "first answer")])
        };
        set_source(&opened, before.clone());
        let native = opened.native();
        let prepared = prepare(&opened).await.unwrap();
        let fake = opened.fake.clone();
        let session = native.clone();
        let (release, held) = oneshot::channel();
        let mut held = Some(held);
        opened.fake.on("prompted", move |world, copy| {
            match change {
                "gains a message" => {
                    let added = with(before.clone(), [user("msg-6", "one more thing")]);
                    world.messages.insert(session.clone(), added);
                }
                "rewinds" => {
                    world.infos.get_mut(&session).unwrap()["revert"] =
                        json!({"messageID": "msg-3"});
                }
                "rewrites the tail" => {
                    let tail = world.messages.get_mut(copy).unwrap().last_mut().unwrap();
                    tail["parts"][0]["text"] = json!("edited");
                }
                _ => {
                    let info = json!({"id": "msg-late", "role": "user", "time": {"created": 5}});
                    fake.push(json!({
                        "type": "message.updated",
                        "properties": {"sessionID": session, "info": info},
                    }));
                    fake.push(json!({
                        "type": "session.status",
                        "properties": {"sessionID": session, "status": {"type": "busy"}},
                    }));
                    // The write is answered only once the work was seen.
                    world.answer_after = held.take();
                }
            }
            Ok(())
        });

        let offers = opened.offers.take();
        let (applied, ()) = tokio::join!(apply(&opened, &prepared), async {
            if change == "receives a wake" {
                offers.unwrap().recv().await.unwrap();
                release.send(()).unwrap();
            }
        });
        assert!(applied.is_none(), "{change}");
        if change == "gains a message" {
            opened.start("next").await;
            assert_eq!(opened.prompted(), [native]);
        }
    }
}

#[tokio::test]
async fn the_source_is_kept_when_the_copy_would_lose_something() {
    let attachment =
        json!({"type": "file", "mime": "image/png", "url": "data:image/png;base64,AAAA"});
    let mut other_model = user("msg-5", "go");
    other_model["info"]["model"]["modelID"] = json!("claude-opus");
    let compacted = [
        super::fake::compaction_request("source-compaction", None),
        super::fake::summary("source-summary", "summary"),
    ];
    let cases = [
        ("pending revert", None),
        ("cut gone", Some(source()[..3].to_vec())),
        (
            "tail attachment",
            Some(with(source(), [reply("msg-5", json!([attachment]))])),
        ),
        ("self-compacted", Some(with(source(), compacted))),
        ("model changed", Some(with(source(), [other_model]))),
        ("copy edited", None),
        ("active turn", None),
        ("copy has child", None),
        ("copy keeps attachment", None),
        ("no room", None),
        ("unknown limit", None),
    ];
    for (name, changed) in cases {
        let mut opened = opened().await;
        match name {
            "copy keeps attachment" | "no room" => {
                let kept = if name == "no room" { 2 } else { 0 };
                opened.fake.on("summarize", move |world, copy| {
                    let messages = world.messages.get_mut(copy).unwrap();
                    let from = messages[kept]["info"]["id"].clone();
                    let request = messages.len() - 2;
                    messages[request]["parts"][0]["tail_start_id"] = from;
                    Ok(())
                });
                if name == "no room" {
                    opened.fake.world().limit = Some(json!({"context": 55, "output": 10}));
                }
            }
            "unknown limit" => opened.fake.world().limit = None,
            _ => {}
        }
        let prepared = prepare(&opened).await.unwrap();
        match name {
            "pending revert" => {
                let native = opened.native();
                let mut world = opened.fake.world();
                world.infos.get_mut(&native).unwrap()["revert"] = json!({"messageID": "msg-3"});
            }
            "copy edited" => {
                let mut world = opened.fake.world();
                world.messages.get_mut(COPY).unwrap()[0]["parts"][0]["text"] = json!("edited");
            }
            "copy has child" => {
                opened.fake.world().children.insert(COPY.to_owned());
            }
            "active turn" => {
                opened.start("still working").await;
            }
            _ => {}
        }
        if let Some(changed) = changed {
            set_source(&opened, changed);
        }

        assert!(apply(&opened, &prepared).await.is_none(), "{name}");
        if name == "copy has child" {
            opened.runtime.discard_prepared_compaction(&prepared).await;
            assert!(messages(&opened, COPY).is_some());
        }
        assert!(written(&opened).is_empty(), "{name}");
    }
}

/// The provider turns of the events up to the end of the turn.
async fn turns_of(opened: &mut Opened) -> Vec<ProviderTurn> {
    let mut seen = Vec::new();
    opened
        .event(|event| {
            let AdapterEvent::TurnUpdated { turn, .. } = event else {
                return None;
            };
            let over = turn.completed_at.is_some();
            seen.push(*turn);
            over.then_some(())
        })
        .await;
    seen
}

/// A turn of one reply with one step, as OpenCode tells it.
async fn one_step(opened: &mut Opened) -> Vec<ProviderTurn> {
    opened.start("hello").await;
    let native = opened.native();
    let prompt = opened
        .fake
        .world()
        .requests(&format!("POST /session/{native}/prompt_async"))[0]["messageID"]
        .clone();
    let user = json!({"id": prompt, "role": "user", "time": {"created": 1}});
    let assistant = json!({
        "id": "msg-reply", "role": "assistant", "parentID": prompt, "time": {"created": 2},
    });
    let tokens = json!({
        "input": 120_000, "output": 80, "reasoning": 20, "cache": {"read": 300, "write": 40},
    });
    let step = json!({
        "id": "prt-1", "sessionID": native, "messageID": "msg-reply",
        "type": "step-finish", "tokens": tokens,
    });
    for info in [user, assistant] {
        opened.fake.push(json!({
            "type": "message.updated",
            "properties": {"sessionID": native, "info": info},
        }));
    }
    opened
        .fake
        .push(json!({"type": "message.part.updated", "properties": {"part": step}}));
    opened.fake.push(json!({
        "type": "session.status",
        "properties": {"sessionID": native, "status": {"type": "idle"}},
    }));
    turns_of(opened).await
}

#[tokio::test]
async fn a_running_turn_reports_its_context_after_a_step_only_with_the_switch_on() {
    let used = |turn: &ProviderTurn| {
        turn.token_usage
            .as_ref()
            .and_then(Option::as_ref)
            .map(|usage| usage.used_tokens)
    };

    let mut on = Opened::new(true).await;
    let turns = one_step(&mut on).await;
    let running: Vec<_> = turns
        .iter()
        .filter(|turn| turn.completed_at.is_none())
        .collect();
    assert_eq!(running.last().and_then(|turn| used(turn)), Some(120_420));
    let native = on.native();
    // 200 000 of context less the 32 000 a reply may take.
    assert_eq!(
        on.runtime.compaction_threshold(&native).await,
        Some(168_000)
    );
    on.switch.store(false, Ordering::Relaxed);
    assert_eq!(on.runtime.compaction_threshold(&native).await, None);

    let mut off = Opened::new(false).await;
    let turns = one_step(&mut off).await;
    let running = turns.iter().filter(|turn| turn.completed_at.is_none());
    assert!(running.map(used).all(|used| used.is_none()));
    assert_eq!(turns.last().and_then(used), Some(120_420));
    let native = off.native();
    assert_eq!(off.runtime.compaction_threshold(&native).await, None);
    // Nothing is read, forked or compacted for it.
    set_source(&off, source());
    assert_eq!(
        prepare(&off).await.unwrap_err(),
        "Background compaction is off"
    );
    assert!(calls(&off, "/fork").is_empty());
}

/// What the session's log was given: the protocol of each frame, and whether
/// the server sent it.
#[derive(Default)]
struct Heard(std::sync::Mutex<Vec<(String, bool)>>);

impl talia_provider::SessionLog for Heard {
    fn frame(&self, protocol: &str, outgoing: bool, _decoded: bool, _payload: serde_json::Value) {
        self.0.lock().unwrap().push((protocol.to_owned(), outgoing));
    }

    fn hide(&self, _value: &serde_json::Value) {}
}

impl Heard {
    fn both_ways(&self, protocol: &str) -> bool {
        let frames = self.0.lock().unwrap();
        [true, false]
            .iter()
            .all(|outgoing| frames.contains(&(protocol.to_owned(), *outgoing)))
    }
}

#[tokio::test]
async fn what_passes_is_recorded() {
    let heard = Arc::new(Heard::default());
    let log = talia_provider::NativeLog::new(heard.clone());
    let _opened = log.during(Opened::new(false)).await;
    assert!(heard.both_ways("opencode.http"));
}
