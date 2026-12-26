use std::sync::Arc;

use serde_json::Value;
use talia_kernel::{Cause, EffectStatus, Unreadable, cause};
use talia_model::*;
use talia_recovery::{Summary, Trigger};

use crate::snapshot::{cases, read};
use crate::world::{World, Written, effect, row};

/// What upstream wrote, in the shape of ours. Event ids are random.
fn expected(step: &Value) -> Vec<Written> {
    let writes = step["writes"].as_array().expect("writes").iter();
    writes
        .map(|write| Written {
            command_id: read(&write["commandId"]),
            events: {
                let events = write["events"].as_array().expect("events").iter();
                events.map(|event| read::<Event>(event).draft).collect()
            },
            effects: {
                let effects = write["effects"].as_array().map(Vec::as_slice);
                let effects = effects.unwrap_or_default().iter();
                effects
                    .map(|e| {
                        let request = e["request"].clone();
                        effect(&e["id"], &e["commandId"], &e["threadId"], request)
                    })
                    .collect()
            },
            cancels: write.get("cancelUnsettledEffects").map(|cancel| {
                let mut kinds: Vec<String> = read(&cancel["effectTypes"]);
                kinds.sort();
                (kinds, read(&cancel["reason"]))
            }),
        })
        .collect()
}

fn check_writes(at: &str, found: &[Written], step: &Value) {
    let expected = expected(step);
    for (found, expected) in found.iter().zip(&expected) {
        let kinds = |write: &Written| -> Vec<&str> {
            write.events.iter().map(|event| event.body.kind()).collect()
        };
        assert_eq!(kinds(found), kinds(expected), "{at}: the events");
        for (index, (found, expected)) in found.events.iter().zip(&expected.events).enumerate() {
            assert_eq!(found, expected, "{at}: event {index}");
        }
        assert_eq!(found, expected, "{at}");
    }
    assert_eq!(found.len(), expected.len(), "{at}: {found:#?}");
}

/// The outbox afterwards.
fn check_effects(at: &str, world: &World, step: &Value) {
    let listed = |effects: Vec<(String, EffectStatus)>| {
        let mut effects = effects;
        effects.sort_by(|a, b| a.0.cmp(&b.0));
        effects
    };
    let found = world.state();
    let found = found.effects.iter();
    let found = found
        .map(|row| (row.effect.id.clone(), row.status))
        .collect();
    let expected = step["effects"].as_array().expect("effects").iter().map(row);
    let expected = expected.map(|row| (row.effect.id, row.status)).collect();
    assert_eq!(listed(found), listed(expected), "{at}: the outbox");
}

fn check_summary(at: &str, found: Summary, step: &Value) {
    let count = |key: &str| read::<usize>(&step["summary"][key]);
    assert_eq!(found.terminalized_runs, count("terminalizedRuns"), "{at}");
    assert_eq!(found.stopped_sessions, count("stoppedSessions"), "{at}");
    assert_eq!(found.closed_requests, count("closedRequests"), "{at}");
    assert_eq!(found.requeued_effects, count("requeuedEffects"), "{at}");
    assert!(found.retired_effects <= count("retiredEffects"), "{at}");
}

/// Nothing looks as if it still ran.
fn check_at_rest(at: &str, world: &World) {
    let state = world.state();
    for (thread_id, records) in &state.threads {
        let at = format!("{at}, {thread_id}");
        let capture_is_due = |run: &Run| {
            let mut effects = state.effects.iter();
            effects.any(|row| {
                row.status == EffectStatus::Pending
                    && row.effect.command_id.as_str()
                        == format!("command:effect:checkpoint.capture:{}", run.id)
            })
        };
        let is_resent = |run: &Run| {
            let mut effects = state.effects.iter();
            effects.any(|row| {
                row.status == EffectStatus::Pending
                    && row.effect.command_id.as_str()
                        == format!("command:restart-resend:{}", run.id)
            })
        };
        for run in &records.runs {
            match run.status {
                RunStatus::Preparing | RunStatus::Running => panic!("{at}: {} runs", run.id),
                RunStatus::Starting => assert!(is_resent(run), "{at}: {} starts", run.id),
                RunStatus::Waiting => assert!(capture_is_due(run), "{at}: {} waits", run.id),
                RunStatus::Queued => assert_eq!(run.queue_held, Some(Some(true)), "{at}"),
                _ => {}
            }
        }
        let text = |value: &dyn erased::Json| value.json();
        let detached = state.detached.get(thread_id).into_iter().flatten();
        for session in records.provider_sessions.iter().chain(detached) {
            let status = text(session)["status"].clone();
            assert!(status == "stopped" || status == "error", "{at}: {status}");
        }
        for thread in &records.provider_threads {
            assert_ne!(text(thread)["status"], "active", "{at}");
            assert!(thread.pending_background_tasks.is_empty(), "{at}");
        }
        for request in &records.runtime_requests {
            let request = text(request);
            if request["status"] == "pending" {
                assert_eq!(request["responseCapability"]["type"], "message", "{at}");
            }
        }
        for message in &records.messages {
            assert!(!message.streaming, "{at}: {} streams", message.id);
        }
        for turn in &records.provider_turns {
            assert_ne!(text(turn)["status"], "running", "{at}");
        }
        for item in &records.turn_items {
            let item = text(item);
            let kind = item["type"].as_str().expect("a type");
            let delegated = kind == "subagent" && item["origin"] == "app_owned";
            let asks = matches!(kind, "user_input_request" | "approval_request");
            if item["status"] == "running" {
                assert!(delegated || asks, "{at}: {kind} runs");
            }
        }
    }
}

mod erased {
    pub trait Json {
        fn json(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> serde_json::Value {
            serde_json::to_value(self).expect("JSON")
        }
    }
}

#[tokio::test]
async fn an_orderly_stop_writes_what_upstream_writes() {
    for (name, case) in cases() {
        let shutdown = &case["shutdown"];
        if shutdown.is_null() {
            continue;
        }
        let world = Arc::new(World::of(&case, &shutdown["before"]));
        let at = format!("{name}, prepare");
        let prepared = world.recovery().prepare_for_shutdown().await;
        prepared.expect("prepares");
        check_writes(&at, &world.take_writes(), &shutdown["prepared"]);
        check_effects(&at, &world, &shutdown["prepared"]);
        let world = Arc::new(World::of(&case, &shutdown["between"]));
        let at = format!("{name}, stop");
        let summary = world.recovery().reconcile(Trigger::Shutdown).await;
        let step = &shutdown["reconciled"];
        check_summary(&at, summary.expect("reconciles"), step);
        check_writes(&at, &world.take_writes(), step);
        check_effects(&at, &world, step);
        check_at_rest(&at, &world);
    }
}

#[tokio::test]
async fn a_start_writes_what_upstream_writes() {
    for (name, case) in cases() {
        let startup = &case["startup"];
        let world = Arc::new(World::of(&case, &startup["before"]));
        let at = format!("{name}, start");
        let summary = world.recovery().recover().await.expect("recovers");
        let step = &startup["recovered"];
        check_summary(&at, summary, step);
        check_writes(&at, &world.take_writes(), step);
        check_effects(&at, &world, step);
        check_at_rest(&at, &world);
    }
}

/// On upstream's tables after its first recovery, and on ours.
#[tokio::test]
async fn a_second_start_changes_nothing() {
    for (name, case) in cases() {
        let startup = &case["startup"];
        let again = &startup["again"];
        let effects = &startup["recovered"]["effects"];
        let after = World::new(&case, &startup["after"]["threads"], effects, &again["now"]);
        let after = Arc::new(after);
        let at = format!("{name}, second start");
        after.recovery().recover().await.expect("recovers");
        let written = after.take_writes();
        check_writes(&at, &written, again);
        check_effects(&at, &after, again);

        let ours = Arc::new(World::of(&case, &startup["before"]));
        ours.recovery().recover().await.expect("recovers");
        let resends = ours.take_writes().iter().any(|write| {
            let mut effects = write.effects.iter();
            effects.any(|effect| {
                effect
                    .command_id
                    .as_str()
                    .starts_with("command:restart-resend:")
            })
        });
        ours.clock
            .set_millis(read::<Timestamp>(&again["now"]).epoch_millis())
            .await;
        ours.recovery().recover().await.expect("recovers");
        // Upstream sends an unclaimed prompt again with a new effect.
        if !resends {
            assert_eq!(ours.take_writes(), [], "{at}: ours");
            assert!(written.is_empty(), "{at}: upstream's");
        }
    }
}

/// Upstream 3be75cfbc. A database that fails still stops the start, and an import,
/// which has to settle every thread, still hears of the one.
#[tokio::test]
async fn a_thread_that_cannot_be_read_does_not_keep_the_others() {
    let mut ended = 0;
    for (name, case) in cases() {
        let before = &case["startup"]["before"];
        let ids: Vec<ThreadId> = read(&before["toRecover"]);
        for id in &ids {
            let world = |why: Cause| {
                let world = Arc::new(World::of(&case, before));
                world.state().fails.insert(id.clone(), why);
                world
            };
            let unreadable = || cause(Unreadable(cause("no JSON")));

            let skips = world(unreadable());
            skips.recovery().recover().await.expect("recovers");
            let written = skips.take_writes();
            let of = |id: &ThreadId| {
                { written.iter().flat_map(|write| &write.events) }
                    .filter(|event| event.thread_id == *id)
                    .count()
            };
            assert_eq!(of(id), 0, "{name}: {id}");
            ended += { ids.iter() }.filter(|other| of(other) > 0).count();

            let reports = world(unreadable()).recovery().recover_all().await;
            assert_eq!(reports.unwrap_err().thread_id.as_ref(), Some(id), "{name}");
            let broken = world(cause("disk I/O error")).recovery().recover().await;
            assert_eq!(broken.unwrap_err().thread_id.as_ref(), Some(id), "{name}");
        }
    }
    assert!(ended > 0);
}

/// Upstream's own answer to the point of it all, so that a case which leaves a
/// thread stuck is noticed when it is recorded.
#[test]
fn every_thread_takes_a_new_message() {
    for (name, case) in cases() {
        for (thread_id, status) in case["next"].as_object().expect("threads") {
            let status = status.as_str().expect("a status");
            assert!(
                matches!(status, "starting" | "queued" | "preparing"),
                "{name}: {thread_id} answers {status}"
            );
        }
    }
}
