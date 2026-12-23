//! A page cut from a window, or from a kept index, is byte for byte the page
//! cut from the whole, over made-up threads with hidden rows and forks.

use std::sync::atomic::Ordering;

use serde_json::json;
use talia_store::rusqlite::{Connection, params};
use talia_store::{Options, StateDir, Store};

use super::*;

const AT: &str = "2026-01-01T00:00:00.000Z";

/// Made-up choices, the same every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) % limit
    }

    fn one_in(&mut self, limit: u64) -> bool {
        self.below(limit) == 0
    }
}

/// A row of a made-up thread.
#[derive(Clone)]
struct Row {
    id: String,
    ordinal: u64,
}

struct Made {
    thread: String,
    rows: Vec<Row>,
    runs: Vec<String>,
}

fn event(conn: &Connection, thread: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version,
           event_type, occurred_at, actor_kind, payload_json, metadata_json,
           application_event_version)
         VALUES ('e' || (SELECT COALESCE(MAX(sequence), 0) + 1 FROM orchestration_events),
           'thread', ?1, (SELECT COALESCE(MAX(sequence), 0) + 1 FROM orchestration_events),
           'turn-item.updated', ?2, 'server', '{}', '{}', 2)",
        [thread, AT],
    )?;
    Ok(())
}

fn item(
    conn: &Connection,
    thread: &str,
    row: &Row,
    kind: &str,
    run: Option<&str>,
    more: Value,
) -> Result<()> {
    let node = format!("node:{}", row.id);
    let mut payload = json!({
        "type": kind, "id": row.id, "threadId": thread, "runId": run, "nodeId": node,
        "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "parentItemId": null, "ordinal": row.ordinal, "status": "completed", "title": null,
        "startedAt": null, "completedAt": null, "updatedAt": AT,
    });
    if let (Some(payload), Value::Object(more)) = (payload.as_object_mut(), more) {
        payload.extend(more);
    }
    // Read back as the server reads it, so that a made-up row is a real one.
    serde_json::from_value::<TurnItem>(payload.clone())?;
    conn.execute(
        "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id, run_id,
           node_id, ordinal, type, status, updated_at, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'completed', ?7, ?8)",
        params![
            row.id,
            thread,
            run,
            node,
            row.ordinal as i64,
            kind,
            AT,
            payload.to_string()
        ],
    )?;
    Ok(())
}

/// A thread of `turns` runs, forked from a run of `from` when given.
fn thread(
    conn: &Connection,
    dice: &mut Dice,
    name: &str,
    turns: u64,
    from: Option<&Made>,
) -> Result<Made> {
    thread_of(conn, dice, name, turns, from, false)
}

/// The same, or with `long` runs that nobody stops, which fold.
fn thread_of(
    conn: &Connection,
    dice: &mut Dice,
    name: &str,
    turns: u64,
    from: Option<&Made>,
    long: bool,
) -> Result<Made> {
    let id = format!("thread:{name}");
    let forked = from.map(|source| {
        let run = &source.runs[dice.below(source.runs.len() as u64) as usize];
        json!({ "type": "run", "threadId": source.thread, "runId": run })
    });
    let payload = json!({
        "createdBy": "user", "creationSource": "web", "id": id, "projectId": "project:1",
        "title": name, "providerInstanceId": "codex",
        "modelSelection": { "instanceId": "codex", "model": "a-model" },
        "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
        "worktreePath": null, "activeProviderThreadId": null,
        "lineage": {
            "parentThreadId": from.map(|source| source.thread.clone()),
            "relationshipToParent": from.map(|_| "fork"),
            "rootThreadId": from.map_or(&id, |source| &source.thread),
        },
        "forkedFrom": forked, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
        "deletedAt": null,
    });
    conn.execute(
        "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title,
           default_provider, runtime_mode, interaction_mode, created_at, updated_at,
           payload_json, provider_instance_id)
         VALUES (?1, 'project:1', ?2, 'codex', 'full-access', 'default', ?3, ?3, ?4, 'codex')",
        params![id, name, AT, payload.to_string()],
    )?;
    let mut made = Made {
        thread: id.clone(),
        rows: Vec::new(),
        runs: Vec::new(),
    };
    // Across the edges of the buckets that count rows.
    let mut ordinal = match dice.below(3) {
        0 => 1,
        1 => (1 << 26) - 3_000,
        _ => 900,
    };
    for turn in 1..=turns {
        let run = format!("run:{name}:{turn}");
        let (status, started) = match dice.below(12) {
            0 => ("rolled_back", true),
            1 => ("queued", false),
            2 => ("cancelled", false),
            3 => ("cancelled", true),
            _ => ("completed", true),
        };
        let payload = json!({
            "id": run, "threadId": id, "ordinal": turn, "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "a-model" },
            "providerThreadId": null, "userMessageId": format!("message:{name}:{turn}"),
            "rootNodeId": format!("node:{run}"), "activeAttemptId": null, "status": status,
            "queuePosition": null, "requestedAt": AT, "startedAt": started.then_some(AT),
            "completedAt": null, "checkpointId": null, "contextHandoffId": null,
        });
        serde_json::from_value::<talia_model::Run>(payload.clone())?;
        conn.execute(
            "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider,
               status, requested_at, payload_json)
             VALUES (?1, ?2, ?3, 'codex', ?4, ?5, ?6)",
            params![run, id, turn as i64, status, AT, payload.to_string()],
        )?;
        made.runs.push(run.clone());
        let superseded = dice.one_in(6).then_some(made.rows.len());
        let mut next = |dice: &mut Dice, made: &mut Made| {
            // Now and then two rows share an ordinal, or the next is far up.
            ordinal += match dice.below(40) {
                0 => 0,
                1 => 2_000,
                _ => 1 + dice.below(3),
            };
            let row = Row {
                id: format!("item:{name}:{:06}", made.rows.len()),
                ordinal,
            };
            made.rows.push(row.clone());
            row
        };
        let of_run = |dice: &mut Dice| (!dice.one_in(30)).then_some(run.as_str());
        if !dice.one_in(8) {
            let row = next(dice, &mut made);
            let by = ["user", "agent"][usize::from(dice.one_in(3))];
            let intent = ["turn_start", "queued_turn", "steer"][dice.below(3) as usize];
            let more = json!({
                "createdBy": by, "creationSource": "web", "messageId": format!("m:{}", row.id),
                "inputIntent": intent, "text": "words", "attachments": [],
            });
            let run = of_run(dice);
            item(conn, &id, &row, "user_message", run, more)?;
        }
        let length = match dice.below(if long { 3 } else { 10 }) {
            0 => dice.below(400),
            _ => dice.below(8),
        };
        for _ in 0..length {
            let row = next(dice, &mut made);
            let (kind, more) = match dice.below(14) {
                0 => (
                    "notification",
                    json!({ "source": { "kind": "system" }, "outcome": "completed",
                            "summary": "done", "detail": null }),
                ),
                1 | 2 if long => ("reasoning", json!({ "text": "Hm.", "streaming": false })),
                1 => ("run_interrupt_request", json!({ "message": "stop" })),
                2 => ("run_interrupt_result", json!({ "message": "stopped" })),
                3 => (
                    "assistant_message",
                    json!({ "messageId": format!("m:{}", row.id), "text": "answer",
                            "streaming": false }),
                ),
                _ => ("command_execution", json!({ "input": "ls", "output": "x" })),
            };
            let run = of_run(dice);
            item(conn, &id, &row, kind, run, more)?;
        }
        if let Some(first) = superseded
            && let Some(row) = made.rows.get(first + 1)
        {
            let attempt = format!("attempt:{run}");
            let root = format!("node:{}", row.id);
            let payload = json!({
                "id": attempt, "nativeThreadId": "native", "runId": run, "attemptOrdinal": 1,
                "rootNodeId": root, "providerInstanceId": "codex",
                "providerThreadId": "provider-thread:1", "providerTurnId": null,
                "reason": "initial", "status": "superseded", "startedAt": AT, "completedAt": AT,
            });
            serde_json::from_value::<talia_model::RunAttempt>(payload.clone())?;
            conn.execute(
                "INSERT INTO orchestration_v2_projection_run_attempts (attempt_id, thread_id,
                   run_id, attempt_ordinal, root_node_id, provider, provider_thread_id, status,
                   payload_json)
                 VALUES (?1, ?2, ?3, 1, ?4, 'codex', 'provider-thread:1', 'superseded', ?5)",
                params![attempt, id, run, root, payload.to_string()],
            )?;
        }
    }
    event(conn, &id)?;
    Ok(made)
}

fn page(
    conn: &Connection,
    cache: Option<&HistoryCache>,
    thread: &ThreadId,
    request: &HistoryRequest,
    first_step: Option<i64>,
) -> Result<String> {
    let options = WireOptions::default();
    let page = read_page(conn, cache, thread, request, options, first_step)?;
    Ok(talia_json::stringify(&Value::Object(page)))
}

/// Compares the ways over one thread: the cursors on its first and last rows,
/// on `marked` ones and on `count` others.
fn compare(
    conn: &Connection,
    dice: &mut Dice,
    made: &Made,
    cache: &HistoryCache,
    count: u64,
    marked: &[usize],
) -> Result<()> {
    let thread = ThreadId::new(made.thread.as_str()).map_err(crate::error::invalid)?;
    let mut cursors = vec![0, made.rows.len() - 1];
    cursors.extend_from_slice(marked);
    for _ in 0..count {
        let at = dice.below(made.rows.len() as u64) as usize;
        // Mostly the deep ones.
        cursors.push(if dice.one_in(2) {
            at.max(made.rows.len() * 3 / 4)
        } else {
            at
        });
    }
    for at in cursors {
        let row = &made.rows[at];
        let request = HistoryRequest {
            cursor: Cursor {
                snapshot_sequence: 1,
                source_thread_id: made.thread.clone(),
                source_item_id: row.id.clone(),
                position: at as u64,
                ordinal: (!dice.one_in(9)).then_some(row.ordinal),
                inclusive: dice.one_in(5),
                deferred_turn: false,
                deferred_subagents: None,
            },
            through_entry_id: None,
            through_start: false,
            conversation_only: dice.one_in(3),
            detach: false,
            work: Work::Whole,
        };
        let whole = page(conn, None, &thread, &request, None)?;
        for step in [1, 3, 40, policy::TURN_SNAPSHOT_ROW_LIMIT] {
            let near = page(conn, None, &thread, &request, Some(step))?;
            assert_eq!(near, whole, "{}: step {step}: {request:?}", made.thread);
        }
        // A jump reads the whole index, and keeps it.
        let jump = HistoryRequest {
            through_entry_id: Some(made.rows[at / 2].id.clone()),
            detach: dice.one_in(2),
            ..request.clone()
        };
        for request in [&jump, &request] {
            let whole = page(conn, None, &thread, request, None)?;
            let kept = page(conn, Some(cache), &thread, request, Some(40))?;
            assert_eq!(kept, whole, "{}: kept: {request:?}", made.thread);
        }
    }
    Ok(())
}

#[tokio::test]
async fn the_ways_cut_the_same_page() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
    store
        .write(move |conn| {
            let mut dice = Dice(7);
            let cache = HistoryCache::default();
            for round in 0..4 {
                let turns = if round % 4 == 0 {
                    60
                } else {
                    1 + dice.below(30)
                };
                let name = format!("t{round}");
                let made = thread(conn, &mut dice, &name, turns, None)?;
                if made.rows.is_empty() {
                    continue;
                }
                compare(conn, &mut dice, &made, &cache, 10, &[])?;
                // A fork of it, whose pages reach into it.
                let name = format!("f{round}");
                let turns = 1 + dice.below(8);
                let fork = self::thread(conn, &mut dice, &name, turns, Some(&made))?;
                if !fork.rows.is_empty() {
                    compare(conn, &mut dice, &fork, &cache, 6, &[])?;
                }
                // An event after a change: the kept index is read again. The
                // cursor of the row now gone still has its page.
                let gone = made.rows.len() / 2;
                conn.execute(
                    "DELETE FROM orchestration_v2_projection_turn_items WHERE turn_item_id = ?1",
                    [&made.rows[gone].id],
                )?;
                event(conn, &made.thread)?;
                let near = [
                    gone.saturating_sub(1),
                    gone,
                    (gone + 1).min(made.rows.len() - 1),
                ];
                compare(conn, &mut dice, &made, &cache, 2, &near)?;
                // And after an undo.
                let run = &made.runs[made.runs.len() / 2];
                conn.execute(
                    "UPDATE orchestration_v2_projection_runs SET status = 'rolled_back',
                       payload_json = json_set(payload_json, '$.status', 'rolled_back')
                     WHERE run_id = ?1",
                    [run],
                )?;
                event(conn, &made.thread)?;
                compare(conn, &mut dice, &made, &cache, 4, &near)?;
                if !fork.rows.is_empty() {
                    compare(conn, &mut dice, &fork, &cache, 2, &[])?;
                }
            }
            Ok::<_, Error>(())
        })
        .await?;
    assert!(WINDOWED.load(Ordering::Relaxed) > 100);
    Ok(())
}

/// The page without the place in its cursor, which a fork counts from its own
/// first row when it reads no others.
fn placeless(page: &str) -> Result<Value> {
    let mut page: Value = serde_json::from_str(page)?;
    if let Some(cursor) = page["nextCursor"].as_str() {
        let mut cursor = Cursor::decode(cursor)?;
        cursor.position = 0;
        page["nextCursor"] = cursor.encode().into();
    }
    Ok(page)
}

/// Compares folded pages, and those of the folds in them. Returns how many
/// folds there were.
fn compare_folded(conn: &Connection, dice: &mut Dice, made: &Made, count: u64) -> Result<usize> {
    let thread = ThreadId::new(made.thread.as_str()).map_err(crate::error::invalid)?;
    let cache = HistoryCache::default();
    let same = |request: &HistoryRequest, step: i64| -> Result<Value> {
        let whole = page(conn, None, &thread, request, None)?;
        let near = page(conn, None, &thread, request, Some(step))?;
        let kept = page(conn, Some(&cache), &thread, request, Some(step))?;
        let whole = placeless(&whole)?;
        assert_eq!(placeless(&near)?, whole, "step {step}: {request:?}");
        assert_eq!(placeless(&kept)?, whole, "kept: {request:?}");
        Ok(whole)
    };
    let mut folds = 0;
    for _ in 0..count {
        let at = dice.below(made.rows.len() as u64) as usize;
        let row = &made.rows[at];
        let request = HistoryRequest {
            cursor: Cursor {
                snapshot_sequence: 1,
                source_thread_id: made.thread.clone(),
                source_item_id: row.id.clone(),
                position: at as u64,
                ordinal: Some(row.ordinal),
                inclusive: dice.one_in(5),
                deferred_turn: false,
                deferred_subagents: None,
            },
            through_entry_id: None,
            through_start: false,
            conversation_only: false,
            detach: false,
            work: Work::Folded(if dice.one_in(2) {
                Fold::Turns
            } else {
                Fold::Work
            }),
        };
        let step = [1, 40, policy::TURN_SNAPSHOT_ROW_LIMIT][dice.below(3) as usize];
        let found = same(&request, step)?;
        for row in found["items"].as_array().into_iter().flatten() {
            let work = &row["item"]["deferredWork"];
            let Some(cursor) = work["cursor"].as_str() else {
                continue;
            };
            folds += 1;
            let opened = HistoryRequest {
                cursor: Cursor::decode(cursor)?,
                through_entry_id: row["sourceItemId"].as_str().map(str::to_owned),
                work: Work::Opened,
                ..request.clone()
            };
            let behind = same(&opened, step)?;
            assert_ne!(behind["items"], json!([]), "{opened:?}");
        }
    }
    Ok(folds)
}

#[tokio::test]
async fn folded_pages_are_cut_the_same() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
    let folds = store
        .write(move |conn| {
            let mut dice = Dice(11);
            let mut folds = 0;
            for round in 0..3 {
                let name = format!("t{round}");
                let made = thread_of(conn, &mut dice, &name, 12 + 20 * round, None, true)?;
                folds += compare_folded(conn, &mut dice, &made, 5)?;
                let name = format!("f{round}");
                let fork = thread_of(conn, &mut dice, &name, 8, Some(&made), true)?;
                folds += compare_folded(conn, &mut dice, &fork, 5)?;
            }
            Ok::<_, Error>(folds)
        })
        .await?;
    assert!(folds > 20, "only {folds} folds");
    Ok(())
}

/// A thread of `turns` completed turns, each of a question, `work` rows of it
/// and an answer.
fn steady(conn: &Connection, name: &str, turns: u64, work: u64) -> Result<Made> {
    let mut made = thread(conn, &mut Dice(1), name, 0, None)?;
    let output = "a line of what the command printed\n".repeat(20);
    let mut ordinal = 0;
    for turn in 1..=turns {
        let run = format!("run:{name}:{turn}");
        let payload = json!({
            "id": run, "threadId": made.thread, "ordinal": turn, "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "a-model" },
            "providerThreadId": null, "userMessageId": format!("message:{name}:{turn}"),
            "rootNodeId": format!("node:{run}"), "activeAttemptId": null, "status": "completed",
            "queuePosition": null, "requestedAt": AT, "startedAt": AT, "completedAt": AT,
            "checkpointId": null, "contextHandoffId": null,
        });
        conn.execute(
            "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider,
               status, requested_at, payload_json)
             VALUES (?1, ?2, ?3, 'codex', 'completed', ?4, ?5)",
            params![run, made.thread, turn as i64, AT, payload.to_string()],
        )?;
        for step in 0..work + 2 {
            ordinal += 1;
            let row = Row {
                id: format!("item:{name}:{ordinal:07}"),
                ordinal,
            };
            let message = format!("m:{}", row.id);
            let (kind, more) = if step == 0 {
                (
                    "user_message",
                    json!({ "createdBy": "user", "creationSource": "web", "messageId": message,
                        "inputIntent": "turn_start", "text": "words", "attachments": [] }),
                )
            } else if step == work + 1 || step % 50 == 49 {
                (
                    "assistant_message",
                    json!({ "messageId": message, "text": "answer", "streaming": false }),
                )
            } else {
                (
                    "command_execution",
                    json!({ "input": "ls", "output": output, "exitCode": 0 }),
                )
            };
            item(conn, &made.thread, &row, kind, Some(&run), more)?;
            made.rows.push(row);
        }
    }
    event(conn, &made.thread)?;
    Ok(made)
}

/// `cargo test -p talia-timeline --lib what_folding_costs -- --ignored --nocapture`,
/// with `CARGO_PROFILE_DEV_OPT_LEVEL=3` for times that mean something.
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn what_folding_costs() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
    let wire = WireOptions {
        compact_turn_items: true,
        dedupe_bodies: true,
        compact_ids: true,
        compact_item_bodies: true,
        prune_off_window_messages: true,
    };
    for work in [10, 60, 200] {
        let name = format!("s{work}");
        let made = store
            .write(move |conn| steady(conn, &name, 2_000, work))
            .await?;
        let lines = store
            .read(move |conn| {
                let mut lines = Vec::new();
                let thread = ThreadId::new(made.thread.as_str()).map_err(crate::error::invalid)?;
                for (mode, fold) in [
                    ("whole", None),
                    ("work", Some(Fold::Work)),
                    ("turns", Some(Fold::Turns)),
                ] {
                    let time = |read: &dyn Fn() -> Result<String>| -> Result<(String, String)> {
                        let mut times = Vec::new();
                        let mut text = String::new();
                        for _ in 0..7 {
                            let start = std::time::Instant::now();
                            text = read()?;
                            times.push(start.elapsed().as_secs_f64() * 1000.0);
                        }
                        let first = times[0];
                        times.sort_by(f64::total_cmp);
                        let kib = text.len() / 1024;
                        Ok((
                            format!("{:.1} ms (first {first:.1}), {kib} KiB", times[3]),
                            text,
                        ))
                    };
                    let options = read::SnapshotOptions {
                        row_limit: policy::SNAPSHOT_ROW_LIMIT,
                        user_turn_limit: Some(policy::PAGE.max_user_turns),
                        prune_off_window_messages: true,
                        detach_prompt: true,
                        fold,
                    };
                    let (cost, text) = time(&|| {
                        let window = read::snapshot_window(conn, &thread, &options)?;
                        let fields = crate::bounded_snapshot(window, wire)?.fields;
                        Ok(talia_json::stringify(&Value::Object(fields)))
                    })?;
                    lines.push(format!("{work} rows, {mode}, opening: {cost}"));
                    let window: Value = serde_json::from_str(&text)?;
                    let cursor = window["historyCursor"].as_str().unwrap_or_default();
                    let request = HistoryRequest {
                        cursor: Cursor::decode(cursor)?,
                        through_entry_id: None,
                        through_start: false,
                        conversation_only: false,
                        detach: false,
                        work: fold.map_or(Work::Whole, Work::Folded),
                    };
                    let (cost, text) = time(&|| {
                        let page = history_page(conn, &thread, &request, WireOptions::default())?;
                        Ok(talia_json::stringify(&Value::Object(page)))
                    })?;
                    lines.push(format!("{work} rows, {mode}, an older page: {cost}"));
                    let older: Value = serde_json::from_str(&text)?;
                    let mut rows = older["items"].as_array().into_iter().flatten();
                    let Some(row) = rows.find(|row| !row["item"]["deferredWork"].is_null()) else {
                        continue;
                    };
                    let cursor = row["item"]["deferredWork"]["cursor"].as_str();
                    let opened = HistoryRequest {
                        cursor: Cursor::decode(cursor.unwrap_or_default())?,
                        through_entry_id: row["sourceItemId"].as_str().map(str::to_owned),
                        work: Work::Opened,
                        ..request
                    };
                    let (cost, _) = time(&|| {
                        let page = history_page(conn, &thread, &opened, WireOptions::default())?;
                        Ok(talia_json::stringify(&Value::Object(page)))
                    })?;
                    lines.push(format!("{work} rows, {mode}, a fold opened: {cost}"));
                }
                Ok::<_, Error>(lines)
            })
            .await?;
        for line in lines {
            println!("{line}");
        }
    }
    Ok(())
}
