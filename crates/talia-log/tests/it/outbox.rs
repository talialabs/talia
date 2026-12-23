//! The effect rows as a worker sees them.

use std::pin::pin;
use std::time::Duration;

use futures_util::FutureExt;
use talia_kernel::{
    CancelEffects, ClaimedEffect, EffectRequest, EventSink, Lane, Outbox, PendingEffect, TitleKind,
};
use talia_store::{Query, rusqlite};

use crate::harness::{Harness, at, commit, effect, id, note, turn_start};

const ROWS: &str = "SELECT effect_id || ' ' || status || ' ' || attempt_count || ' ' \
    || COALESCE(last_error, '-') FROM orchestration_v2_effect_outbox ORDER BY rowid";

/// Stores effects through a command that writes no event.
async fn add(h: &Harness, command: &str, effects: Vec<PendingEffect>) {
    let mut wanted = commit(command, "thread:a", Vec::new());
    wanted.effects = effects;
    h.log.commit_command(wanted).await.unwrap();
}

async fn claim(h: &Harness, lane: Lane) -> Option<ClaimedEffect> {
    h.log.claim_next(lane, "worker:1").await.unwrap()
}

async fn claimed(h: &Harness, lane: Lane) -> Option<String> {
    claim(h, lane).await.map(|claimed| claimed.effect.id)
}

async fn done(h: &Harness, effect_id: &str) {
    assert!(h.log.succeed(effect_id, "worker:1").await.unwrap());
}

fn title(effect_id: &str, thread: &str) -> PendingEffect {
    let request = EffectRequest::TitleGenerate {
        kind: TitleKind::Regenerate,
    };
    effect(effect_id, "command:x", thread, request)
}

fn capture(effect_id: &str, thread: &str) -> PendingEffect {
    let request = EffectRequest::CheckpointCapture {
        run_id: id("run:1"),
        scope_id: id("scope:1"),
    };
    effect(effect_id, "command:x", thread, request)
}

fn interrupt(effect_id: &str, thread: &str) -> PendingEffect {
    let request = EffectRequest::TurnInterrupt {
        provider_session_id: id("session:1"),
        provider_thread_id: id("provider-thread:1"),
        provider_turn_id: id("turn:1"),
        subagent: None,
    };
    effect(effect_id, "command:x", thread, request)
}

fn steer(effect_id: &str, thread: &str) -> PendingEffect {
    let request = EffectRequest::TurnSteer {
        provider_session_id: id("session:1"),
        provider_thread_id: id("provider-thread:1"),
        provider_turn_id: id("turn:1"),
        message_id: id("message:1"),
        model_selection: None,
        steer_follow_up_after_run_ordinal: None,
    };
    effect(effect_id, "command:x", thread, request)
}

#[tokio::test]
async fn a_lane_hands_out_each_due_effect_once() {
    let h = Harness::new().await;
    let effects = vec![
        turn_start("effect:1", "thread:a"),
        turn_start("effect:2", "thread:b"),
    ];
    add(&h, "command:1", effects.clone()).await;

    let first = claim(&h, Lane::Turns).await.unwrap();
    assert_eq!(first.attempt, 1);
    assert_eq!(first.effect.id, "effect:1");
    assert_eq!(first.effect.request, effects[0].request);
    assert_eq!(
        first.effect.available_at,
        Some(at("1970-01-01T00:00:00.000Z"))
    );
    assert!(!first.cancelled.is_cancelled());
    assert_eq!(claimed(&h, Lane::Turns).await.as_deref(), Some("effect:2"));
    assert_eq!(claimed(&h, Lane::Turns).await, None);
    assert_eq!(claimed(&h, Lane::Control).await, None);
}

#[tokio::test]
async fn effects_of_one_thread_run_one_at_a_time() {
    let h = Harness::new().await;
    let effects = vec![
        turn_start("effect:1", "thread:a"),
        capture("effect:2", "thread:a"),
    ];
    add(&h, "command:1", effects).await;

    assert_eq!(claimed(&h, Lane::Turns).await.as_deref(), Some("effect:1"));
    assert_eq!(claimed(&h, Lane::Housekeeping).await, None);
    done(&h, "effect:1").await;
    let next = claimed(&h, Lane::Housekeeping).await;
    assert_eq!(next.as_deref(), Some("effect:2"));
}

#[tokio::test]
async fn a_stop_and_a_title_do_not_wait_for_the_turn() {
    let h = Harness::new().await;
    let effects = vec![
        steer("effect:1", "thread:a"),
        interrupt("effect:2", "thread:a"),
        title("effect:3", "thread:a"),
        title("effect:4", "thread:a"),
    ];
    add(&h, "command:1", effects).await;

    assert_eq!(claimed(&h, Lane::Turns).await.as_deref(), Some("effect:1"));
    assert_eq!(
        claimed(&h, Lane::Control).await.as_deref(),
        Some("effect:2")
    );
    assert_eq!(claimed(&h, Lane::Titles).await.as_deref(), Some("effect:3"));
    // Titles keep their own order.
    assert_eq!(claimed(&h, Lane::Titles).await, None);
}

#[tokio::test]
async fn a_retry_waits_and_holds_back_the_rows_after_it() {
    let h = Harness::new().await;
    let effects = vec![
        turn_start("effect:1", "thread:a"),
        turn_start("effect:2", "thread:a"),
    ];
    add(&h, "command:1", effects).await;
    assert_eq!(claimed(&h, Lane::Turns).await.as_deref(), Some("effect:1"));

    let other = h.log.retry("effect:1", "worker:2", "not yours", 0).await;
    assert!(!other.unwrap());
    let own = h.log.retry("effect:1", "worker:1", "try again", 1000).await;
    assert!(own.unwrap());

    assert_eq!(claimed(&h, Lane::Turns).await, None);
    let due = h.log.next_due(Lane::Turns).await.unwrap();
    assert_eq!(due, Some(at("1970-01-01T00:00:01.000Z")));
    h.clock.advance(Duration::from_millis(999)).await;
    assert_eq!(claimed(&h, Lane::Turns).await, None);
    h.clock.advance(Duration::from_millis(1)).await;
    let again = claim(&h, Lane::Turns).await.unwrap();
    assert_eq!((again.effect.id.as_str(), again.attempt), ("effect:1", 2));
}

#[tokio::test]
async fn only_the_worker_that_holds_an_effect_ends_it() {
    let h = Harness::new().await;
    add(&h, "command:1", vec![turn_start("effect:1", "thread:a")]).await;
    assert!(!h.log.succeed("effect:1", "worker:1").await.unwrap());
    claim(&h, Lane::Turns).await.unwrap();

    assert!(!h.log.succeed("effect:1", "worker:2").await.unwrap());
    assert!(
        h.log
            .fail("effect:1", "worker:1", "it broke")
            .await
            .unwrap()
    );
    assert!(!h.log.succeed("effect:1", "worker:1").await.unwrap());
    assert_eq!(h.column(ROWS).await, ["effect:1 failed 1 it broke"]);
    assert_eq!(h.log.next_due(Lane::Turns).await.unwrap(), None);
}

#[tokio::test]
async fn a_deleted_threads_cleanup_waits_behind_other_work() {
    let h = Harness::new().await;
    let cleanup = |effect_id: &str, request| effect(effect_id, "command:x", "thread:a", request);
    let effects = vec![
        cleanup("effect:1", EffectRequest::TerminalCleanup),
        cleanup("effect:2", EffectRequest::ThreadContentPurge),
        capture("effect:3", "thread:b"),
    ];
    add(&h, "command:1", effects).await;

    for expected in ["effect:3", "effect:1", "effect:2"] {
        let next = claimed(&h, Lane::Housekeeping).await;
        assert_eq!(next.as_deref(), Some(expected));
        done(&h, expected).await;
    }
}

#[tokio::test]
async fn a_command_cancels_effects_and_tells_their_worker() {
    let h = Harness::new().await;
    let effects = vec![
        turn_start("effect:1", "thread:a"),
        turn_start("effect:2", "thread:b"),
        turn_start("effect:3", "thread:c"),
    ];
    add(&h, "command:1", effects).await;
    let running = claim(&h, Lane::Turns).await.unwrap();

    let mut stop = commit("command:2", "thread:a", Vec::new());
    stop.effects = vec![interrupt("effect:4", "thread:a")];
    stop.cancel_effects = Some(CancelEffects {
        thread_ids: vec![id("thread:b")],
        kinds: vec!["provider-turn.start"],
        reason: "Cancelled by a stop.".to_owned(),
    });
    let committed = h.log.commit_command(stop).await.unwrap();

    assert_eq!(committed.cancelled_effects, 2);
    assert!(running.cancelled.is_cancelled());
    assert!(!h.log.succeed("effect:1", "worker:1").await.unwrap());
    let rows = h.column(ROWS).await;
    assert_eq!(rows[0], "effect:1 cancelled 1 Cancelled by a stop.");
    assert_eq!(rows[1], "effect:2 cancelled 0 Cancelled by a stop.");
    assert_eq!(rows[2], "effect:3 pending 0 -");
    assert_eq!(rows[3], "effect:4 pending 0 -");
}

#[tokio::test]
async fn a_new_effect_wakes_the_workers_of_its_lane_only() {
    let h = Harness::new().await;
    let mut turns = pin!(h.log.wait_available(Lane::Turns));
    let mut control = pin!(h.log.wait_available(Lane::Control));
    assert!(turns.as_mut().now_or_never().is_none());
    assert!(control.as_mut().now_or_never().is_none());

    add(&h, "command:1", vec![turn_start("effect:1", "thread:a")]).await;

    turns.await;
    assert!(control.as_mut().now_or_never().is_none());
}

#[tokio::test]
async fn after_a_restart_effects_of_a_lost_process_are_cancelled_and_the_rest_requeued() {
    let h = Harness::new().await;
    let effects = vec![
        turn_start("effect:1", "thread:a"),
        capture("effect:2", "thread:b"),
        title("effect:3", "thread:c"),
        interrupt("effect:4", "thread:d"),
    ];
    add(&h, "command:1", effects).await;
    claim(&h, Lane::Turns).await.unwrap();
    claim(&h, Lane::Housekeeping).await.unwrap();

    let counts = h.log.reconcile_after_process_loss().await.unwrap();

    assert_eq!(counts, (1, 2));
    let lost = "Cancelled because the server process ended before the effect completed.";
    let requeued = "Requeued after the previous server process ended.";
    assert_eq!(
        h.column(ROWS).await,
        [
            format!("effect:1 cancelled 1 {lost}"),
            format!("effect:2 pending 1 {requeued}"),
            "effect:3 pending 0 -".to_owned(),
            format!("effect:4 cancelled 0 {lost}"),
        ]
    );
}

#[tokio::test]
async fn an_effect_this_build_cannot_read_is_failed_and_blocks_nothing() {
    let h = Harness::new().await;
    h.store
        .write(|tx| {
            tx.run(
                "INSERT INTO orchestration_v2_effect_outbox (effect_id, command_id, thread_id, \
                 effect_type, payload_json, status, attempt_count, available_at, created_at, \
                 updated_at) VALUES ('effect:0', 'command:0', 'thread:a', 'something.newer', \
                 '{\"type\":\"something.newer\"}', 'pending', 0, ?1, ?1, ?1)",
                rusqlite::params!["1970-01-01T00:00:00.000Z"],
            )
            .map(drop)
        })
        .await
        .unwrap();
    add(&h, "command:1", vec![capture("effect:1", "thread:a")]).await;

    let next = claimed(&h, Lane::Housekeeping).await;

    assert_eq!(next.as_deref(), Some("effect:1"));
    assert_eq!(
        h.column(ROWS).await,
        [
            "effect:0 failed 1 This server build cannot decode the something.newer effect.",
            "effect:1 running 1 -",
        ]
    );
}

#[tokio::test]
async fn waiting_for_an_effect_ends_when_it_does() {
    let h = Harness::new().await;
    let effects = vec![
        capture("effect:1", "thread:a"),
        capture("effect:2", "thread:b"),
        turn_start("effect:3", "thread:c"),
    ];
    add(&h, "command:1", effects).await;
    assert!(!h.log.wait_settled("effect:none").await.unwrap());
    let command = id("command:x");
    let unsettled = h.log.unsettled_of_command(&command).await.unwrap();
    assert_eq!(unsettled.as_deref(), Some("effect:1"));

    let waits = [1, 2, 3].map(|n| {
        let log = h.log.clone();
        tokio::spawn(async move { log.wait_settled(&format!("effect:{n}")).await.unwrap() })
    });
    let [failing, succeeding, cancelled] = waits;
    claim(&h, Lane::Housekeeping).await.unwrap();
    claim(&h, Lane::Housekeeping).await.unwrap();
    // Another attempt follows, so this is no ending.
    let retried = h.log.retry("effect:1", "worker:1", "Again.", 0).await;
    assert!(retried.unwrap());
    assert!(!failing.is_finished());
    claim(&h, Lane::Housekeeping).await.unwrap();
    assert!(h.log.fail("effect:1", "worker:1", "No.").await.unwrap());
    assert!(failing.await.unwrap());
    done(&h, "effect:2").await;
    assert!(!succeeding.await.unwrap());

    assert!(!cancelled.is_finished());
    let mut stop = commit("command:2", "thread:c", vec![note("thread:c", 1)]);
    stop.cancel_effects = Some(CancelEffects {
        thread_ids: Vec::new(),
        kinds: vec!["provider-turn.start"],
        reason: "Stopped.".to_owned(),
    });
    h.log.commit_command(stop).await.unwrap();
    assert!(!cancelled.await.unwrap());
    let unsettled = h.log.unsettled_of_command(&command).await.unwrap();
    assert_eq!(unsettled, None);
}

#[tokio::test]
async fn a_token_is_held_from_the_claim_until_the_effect_is_over() {
    let h = Harness::new().await;
    let effects = vec![
        turn_start("effect:1", "thread:a"),
        turn_start("effect:2", "thread:b"),
    ];
    add(&h, "command:1", effects).await;
    claim(&h, Lane::Turns).await.unwrap();
    claim(&h, Lane::Turns).await.unwrap();
    assert_eq!(h.log.armed_cancellations(), 2);

    assert!(h.log.succeed("effect:1", "worker:1").await.unwrap());
    assert_eq!(h.log.armed_cancellations(), 1);
    // As the worker does for one that was cancelled and is never settled.
    h.log.clear_cancellation("effect:2");
    assert_eq!(h.log.armed_cancellations(), 0);
}
