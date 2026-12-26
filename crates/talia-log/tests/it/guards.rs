//! Writes that are only made while something still holds.

use serde_json::{Value, json};
use talia_kernel::{CancelEffects, EventSink, Guard, ReceiptStatus, WorkRecord, Write};
use talia_model::*;

use crate::harness::{Harness, commit, id, note, turn_start};
use crate::records::*;

/// Writes one note and says whether it was committed.
async fn guarded(h: &Harness, n: u32, guard: Guard) -> bool {
    let write = Write {
        events: vec![note("thread:a", n)],
        guard,
        ..Write::default()
    };
    let written = h.log.write(write).await.unwrap();
    assert_eq!(written.events.len(), usize::from(written.committed));
    written.committed
}

async fn event_count(h: &Harness) -> String {
    h.column("SELECT COUNT(*) FROM orchestration_events")
        .await
        .remove(0)
}

fn run_current(attempt: &str, status: &str) -> Guard {
    Guard::RunCurrent {
        thread_id: id("thread:a"),
        run_id: id("run:1"),
        attempt_id: id(attempt),
        status: typed(&Value::from(status)),
        unless_interrupt_requested: None,
    }
}

#[tokio::test]
async fn a_node_that_is_stored_already_is_not_written_again() {
    let h = Harness::new().await;
    let running = node("node:1", "thread:a", "running");
    h.seed_node(&running).await;
    let write = |event| Write {
        events: vec![event],
        skip_unchanged_node: true,
        ..Write::default()
    };

    let same = about("thread:a", "event:1", "node.updated", &running);
    let written = h.log.write(write(same.clone())).await.unwrap();
    assert!(written.committed && written.events.is_empty());
    assert_eq!(event_count(&h).await, "0");

    let done = node("node:1", "thread:a", "completed");
    let changed = about("thread:a", "event:2", "node.updated", &done);
    let written = h.log.write(write(changed)).await.unwrap();
    assert_eq!(written.events.len(), 1);

    // Only a write of one node is checked.
    let mut two = write(same);
    two.events.push(note("thread:a", 1));
    assert_eq!(h.log.write(two).await.unwrap().events.len(), 2);
}

#[tokio::test]
async fn a_condition_is_asked_inside_the_transaction() {
    let h = Harness::new().await;
    assert!(!guarded(&h, 1, Guard::OnlyIf(Box::new(|| false))).await);
    assert_eq!(event_count(&h).await, "0");
    assert!(guarded(&h, 2, Guard::OnlyIf(Box::new(|| true))).await);
    assert_eq!(event_count(&h).await, "1");
}

#[tokio::test]
async fn a_write_for_a_run_needs_its_status_and_attempt() {
    let h = Harness::new().await;
    assert!(!guarded(&h, 1, run_current("attempt:1", "running")).await);
    h.seed_run(&run("run:1", "thread:a", "running", "attempt:1"))
        .await;

    assert!(!guarded(&h, 2, run_current("attempt:2", "running")).await);
    assert!(!guarded(&h, 3, run_current("attempt:1", "completed")).await);
    assert!(guarded(&h, 4, run_current("attempt:1", "running")).await);
}

#[tokio::test]
async fn a_write_for_a_run_waits_for_a_requested_interrupt_to_be_answered() {
    let h = Harness::new().await;
    h.seed_run(&run("run:1", "thread:a", "running", "attempt:1"))
        .await;
    let guard = || Guard::RunCurrent {
        thread_id: id("thread:a"),
        run_id: id("run:1"),
        attempt_id: id("attempt:1"),
        status: RunStatus::Running,
        unless_interrupt_requested: Some((id("item:request"), id("item:result"))),
    };
    let item = user_input_item("item:request", "thread:a", "request:1", "pending");

    assert!(guarded(&h, 1, guard()).await);
    h.seed_turn_item("item:request", "thread:a", &item).await;
    assert!(!guarded(&h, 2, guard()).await);
    h.seed_turn_item("item:result", "thread:a", &item).await;
    assert!(guarded(&h, 3, guard()).await);
}

#[tokio::test]
async fn a_refused_write_cancels_nothing_and_an_accepted_one_cancels_the_runs_thread() {
    let h = Harness::new().await;
    let mut queue = commit("command:1", "thread:a", Vec::new());
    queue.effects = vec![turn_start("effect:1", "thread:a")];
    h.log.commit_command(queue).await.unwrap();
    h.seed_run(&run("run:1", "thread:a", "running", "attempt:1"))
        .await;
    // The event is another thread's; the guard names the run's.
    let write = |attempt| Write {
        events: vec![note("thread:b", 1)],
        cancel_effects: Some(CancelEffects {
            thread_ids: Vec::new(),
            kinds: vec!["provider-turn.start"],
            reason: "Over.".to_owned(),
        }),
        guard: run_current(attempt, "running"),
        ..Write::default()
    };
    let status = "SELECT status FROM orchestration_v2_effect_outbox";

    assert!(!h.log.write(write("attempt:2")).await.unwrap().committed);
    assert_eq!(h.column(status).await, ["pending"]);
    assert!(h.log.write(write("attempt:1")).await.unwrap().committed);
    assert_eq!(h.column(status).await, ["cancelled"]);
}

#[tokio::test]
async fn a_write_for_a_provider_thread_needs_its_owning_run_and_ordinal() {
    let h = Harness::new().await;
    h.seed_provider_thread(&provider_thread("provider-thread:1", "thread:a", "n1"))
        .await;
    h.seed_run(&run("run:1", "thread:a", "running", "attempt:1"))
        .await;
    let owner = |attempt, ordinal| Guard::ProviderThreadOwner {
        provider_thread_id: id("provider-thread:1"),
        run_id: id("run:1"),
        attempt_id: id(attempt),
        last_run_ordinal: ordinal,
    };

    assert!(!guarded(&h, 1, owner("attempt:2", 2)).await);
    assert!(!guarded(&h, 2, owner("attempt:1", 1)).await);
    assert!(guarded(&h, 3, owner("attempt:1", 2)).await);
}

#[tokio::test]
async fn a_write_over_a_record_needs_it_unchanged() {
    let h = Harness::new().await;
    let thread = provider_thread("provider-thread:1", "thread:a", "n1");
    let task = subagent("node:2", "thread:a", "running");
    let item = user_input_item("item:1", "thread:a", "request:1", "pending");
    h.seed_provider_thread(&thread).await;
    h.seed_subagent(&task).await;
    h.seed_turn_item("item:1", "thread:a", &item).await;

    let same = [
        Guard::ProviderThreadUnchanged(Box::new(typed(&thread))),
        Guard::SubagentUnchanged(Box::new(typed(&task))),
        Guard::TurnItemUnchanged(Box::new(typed(&item))),
    ];
    for (n, guard) in (1..).zip(same) {
        assert!(guarded(&h, n, guard).await);
    }
    let other = provider_thread("provider-thread:1", "thread:a", "n2");
    let finished = subagent("node:2", "thread:a", "completed");
    let answered = user_input_item("item:1", "thread:a", "request:1", "completed");
    let changed = [
        Guard::ProviderThreadUnchanged(Box::new(typed(&other))),
        Guard::SubagentUnchanged(Box::new(typed(&finished))),
        Guard::TurnItemUnchanged(Box::new(typed(&answered))),
    ];
    for (n, guard) in (4..).zip(changed) {
        assert!(!guarded(&h, n, guard).await);
    }
}

#[tokio::test]
async fn a_late_write_does_not_open_ended_work() {
    let h = Harness::new().await;
    let ended = |mut record: Value, status: &str, at: Value| {
        record["status"] = json!(status);
        record["completedAt"] = at;
        record
    };
    let end = json!("2026-12-01T00:00:10.000Z");
    let done = ended(
        subagent("done", "thread:a", "completed"),
        "completed",
        end.clone(),
    );
    h.seed_subagent(&done).await;
    let node = ended(node("node:1", "thread:a", "failed"), "failed", end.clone());
    h.seed_node(&node).await;
    let item = user_input_item("item:1", "thread:a", "request:1", "completed");
    let item = ended(item, "cancelled", end);
    h.seed_turn_item("item:1", "thread:a", &item).await;
    h.seed_subagent(&subagent("open", "thread:a", "running"))
        .await;
    h.seed_subagent(&subagent("undated", "thread:a", "completed"))
        .await;
    let guard = |record: &WorkRecord, second: u32| Guard::NotEndedAfter {
        record: record.clone(),
        at: typed(&json!(format!("2026-12-01T00:00:{second:02}.000Z"))),
    };
    let mut n = 0;
    let mut allowed = async |record: &WorkRecord, second: u32| {
        n += 1;
        guarded(&h, n, guard(record, second)).await
    };
    for record in [
        WorkRecord::Subagent(id("done")),
        WorkRecord::Node(id("node:1")),
        WorkRecord::TurnItem(id("item:1")),
    ] {
        assert!(!allowed(&record, 5).await, "{record:?}");
        assert!(allowed(&record, 10).await, "{record:?}");
        assert!(allowed(&record, 11).await, "{record:?}");
    }
    for record in [
        WorkRecord::Subagent(id("open")),
        WorkRecord::Subagent(id("undated")),
        WorkRecord::ProviderTurn(id("nowhere")),
    ] {
        assert!(allowed(&record, 10).await, "{record:?}");
    }
}

#[tokio::test]
async fn a_native_session_of_another_thread_is_not_taken() {
    let h = Harness::new().await;
    h.seed_provider_thread(&provider_thread("provider-thread:1", "thread:a", "n1"))
        .await;
    let import = |thread: &str, native: &str| {
        let wanted = provider_thread("provider-thread:2", thread, native);
        Write {
            events: vec![about(
                thread,
                &format!("event:{thread}:{native}"),
                "provider-thread.updated",
                &wanted,
            )],
            unless_native_thread_owned: Some(Box::new(typed(&wanted))),
            ..Write::default()
        }
    };

    let taken = h.log.write(import("thread:b", "n1")).await.unwrap();
    assert!(!taken.committed && taken.events.is_empty());
    assert!(
        h.log
            .write(import("thread:b", "n2"))
            .await
            .unwrap()
            .committed
    );
    assert!(
        h.log
            .write(import("thread:a", "n1"))
            .await
            .unwrap()
            .committed
    );
}

#[tokio::test]
async fn a_fork_needs_a_live_source_or_a_live_fork_that_shows_the_run() {
    let h = Harness::new().await;
    let fork = |command: &str, run_id: &str| {
        let mut thread = thread("thread:new");
        thread["forkedFrom"] = json!({"type": "run", "threadId": "thread:a", "runId": run_id});
        let created = about("thread:new", command, "thread.created", &thread);
        let mut wanted = commit(command, "thread:new", vec![created]);
        wanted.command_type = "thread.fork";
        wanted
    };

    let refused = h
        .log
        .commit_command(fork("command:1", "run:1"))
        .await
        .unwrap();
    assert!(!refused.committed && refused.events.is_empty());
    assert_eq!(refused.receipt.status, ReceiptStatus::Rejected);
    let error = "Cannot fork a missing or deleted thread.";
    assert_eq!(refused.receipt.error.as_deref(), Some(error));
    assert_eq!(event_count(&h).await, "0");
    // A retry gets the same answer.
    let again = h
        .log
        .commit_command(fork("command:1", "run:1"))
        .await
        .unwrap();
    assert_eq!(again.receipt, refused.receipt);

    // The deleted source's first run is still shown by an earlier fork.
    let mut shown_by = thread("thread:fork");
    shown_by["forkedFrom"] = json!({"type": "run", "threadId": "thread:a", "runId": "run:1"});
    h.seed_thread(&shown_by).await;
    h.seed_run(&run("run:1", "thread:a", "completed", "attempt:1"))
        .await;
    let mut later = run("run:2", "thread:a", "completed", "attempt:2");
    later["ordinal"] = json!(2);
    h.seed_run(&later).await;
    h.seed(
        "INSERT INTO orchestration_v2_projection_context_transfers (context_transfer_id, \
         source_thread_id, target_thread_id, type, status, updated_at, payload_json) \
         VALUES ('transfer:1', 'thread:a', 'thread:fork', 'fork', '', '', '{}')",
        &[],
    )
    .await;

    let later_run = h
        .log
        .commit_command(fork("command:2", "run:2"))
        .await
        .unwrap();
    assert!(!later_run.committed);
    let shown = h
        .log
        .commit_command(fork("command:3", "run:1"))
        .await
        .unwrap();
    assert!(shown.committed);
}

#[tokio::test]
async fn a_merge_back_needs_a_live_source() {
    let h = Harness::new().await;
    let merge = |command: &str| {
        let created = about(
            "thread:b",
            command,
            "context-transfer.created",
            &merge_back(),
        );
        let mut wanted = commit(command, "thread:b", vec![created]);
        wanted.command_type = "thread.merge_back";
        wanted
    };

    let refused = h.log.commit_command(merge("command:1")).await.unwrap();
    let error = "Cannot merge back from a missing or deleted thread.";
    assert_eq!(refused.receipt.error.as_deref(), Some(error));

    h.seed_thread(&thread("thread:a")).await;
    assert!(
        h.log
            .commit_command(merge("command:2"))
            .await
            .unwrap()
            .committed
    );
}
