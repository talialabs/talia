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

/// Old tool calls are deleted without an event, so a client can still show a
/// fold whose first row is gone.
#[tokio::test]
async fn a_fold_whose_first_row_is_deleted_opens_with_the_rest() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
    let opened = store
        .write(move |conn| {
            let made = thread_of(conn, &mut Dice(11), "t", 40, None, true)?;
            let thread = ThreadId::new(made.thread.as_str()).map_err(crate::error::invalid)?;
            let cache = HistoryCache::default();
            let last = made.rows.last().expect("rows");
            let request = HistoryRequest {
                cursor: Cursor {
                    snapshot_sequence: 1,
                    source_thread_id: made.thread.clone(),
                    source_item_id: last.id.clone(),
                    position: made.rows.len() as u64 - 1,
                    ordinal: Some(last.ordinal),
                    inclusive: true,
                    deferred_turn: false,
                    deferred_subagents: None,
                },
                through_entry_id: None,
                through_start: false,
                conversation_only: false,
                detach: false,
                work: Work::Folded(Fold::Work),
            };
            let ids = |page: &str| -> Result<Vec<String>> {
                let page: Value = serde_json::from_str(page)?;
                let rows = page["items"].as_array().into_iter().flatten();
                Ok({ rows.filter_map(|row| row["sourceItemId"].as_str()) }
                    .map(str::to_owned)
                    .collect())
            };
            let folded: Value = serde_json::from_str(&page(conn, None, &thread, &request, None)?)?;
            let mut opened = 0;
            for row in folded["items"].as_array().into_iter().flatten() {
                let Some(cursor) = row["item"]["deferredWork"]["cursor"].as_str() else {
                    continue;
                };
                let anchor = row["sourceItemId"].as_str().expect("a row").to_owned();
                let open = HistoryRequest {
                    cursor: Cursor::decode(cursor)?,
                    through_entry_id: Some(anchor.clone()),
                    work: Work::Opened,
                    ..request.clone()
                };
                let mut before = ids(&page(conn, Some(&cache), &thread, &open, None)?)?;
                before.retain(|id| *id != anchor);
                if before.is_empty() || open.cursor.source_item_id == anchor {
                    continue;
                }
                let gone = "DELETE FROM orchestration_v2_projection_turn_items
                    WHERE turn_item_id = ?1";
                assert_eq!(conn.execute(gone, [&anchor])?, 1);
                // A row that nobody deleted is no row of this thread, as ever.
                let unmark = "DELETE FROM orchestration_v2_projection_metadata
                    WHERE projection_name = ?1";
                let mark = format!("{}{}", folding::DELETED_STEPS, made.thread);
                conn.execute(unmark, [&mark])?;
                let refused = page(conn, None, &thread, &open, None);
                assert!(matches!(refused, Err(Error::InvalidCursor)));
                let marked = "INSERT INTO orchestration_v2_projection_metadata
                    (projection_name, schema_version, last_sequence, updated_at)
                    VALUES (?1, 2, 0, '')";
                conn.execute(marked, [&mark])?;
                for (cache, step) in [(None, None), (Some(&cache), None), (None, Some(1))] {
                    let after = ids(&page(conn, cache, &thread, &open, step)?)?;
                    assert!(!after.contains(&anchor), "{after:?}");
                    let missing = before.iter().find(|id| !after.contains(id));
                    assert_eq!(missing, None, "of {before:?} in {after:?}");
                }
                opened += 1;
            }
            Ok::<_, Error>(opened)
        })
        .await?;
    assert!(opened > 0);
    Ok(())
}

/// A folded opening is measured by fewer statements than upstream's where they
/// cannot matter: it keeps the same rows as with them all.
#[tokio::test]
async fn folded_openings_keep_the_same_rows() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
    let (whole, folds) = store
        .write(move |conn| {
            let mut dice = Dice(5);
            let (mut whole, mut folds) = (0, 0);
            for round in 0..24 {
                let name = format!("t{round}");
                let long = round % 2 == 0;
                let turns = 2 + dice.below(24);
                let made = thread_of(conn, &mut dice, &name, turns, None, long)?;
                if made.rows.is_empty() {
                    continue;
                }
                // Some with a run at work, some with nothing that waits.
                let last = &made.runs[made.runs.len() - 1];
                for sql in [
                    "UPDATE orchestration_v2_projection_runs SET status = 'running'
                     WHERE run_id = ?1",
                    "UPDATE orchestration_v2_projection_runs SET status = 'completed'
                     WHERE thread_id = ?1 AND status = 'queued'",
                    "UPDATE orchestration_v2_projection_runs SET status = 'interrupted'
                     WHERE thread_id = ?1 AND status = 'completed'",
                ] {
                    let id = if sql.contains("run_id = ?1") {
                        last
                    } else {
                        &made.thread
                    };
                    if dice.one_in(3) {
                        conn.execute(sql, [id])?;
                    }
                }
                let thread = ThreadId::new(made.thread.as_str()).map_err(crate::error::invalid)?;
                for (rows, turns) in [(policy::SNAPSHOT_ROW_LIMIT, 10), (5, 2), (0, 10)] {
                    for anchor in [None, Some(dice.below(made.rows.len() as u64) as usize)] {
                        let anchor = anchor.map(|at| made.rows[at].id.as_str());
                        let window = crate::window::Window {
                            row_limit: rows,
                            user_turn_limit: Some(turns),
                            anchor_item_id: anchor
                                .map(talia_model::TurnItemId::new)
                                .transpose()
                                .map_err(crate::error::invalid)?,
                            ..Default::default()
                        };
                        for fold in [Fold::Work, Fold::Turns] {
                            let (all, ways) =
                                crate::fold::window::ways(conn, &thread, &window, fold)?;
                            whole += usize::from(ways.len() > 1);
                            folds += usize::from(all.iter().any(|it| it.contains("deferredWork")));
                            for way in ways {
                                assert_eq!(way, all, "{name}: {window:?} {fold:?}");
                            }
                        }
                    }
                }
            }
            Ok::<_, Error>((whole, folds))
        })
        .await?;
    assert!(whole > 20 && folds > 20, "{whole} whole, {folds} folded");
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

/// Milliseconds of processor time this thread has used: the machine is shared,
/// and a wait for others is nobody's cost.
fn used() -> f64 {
    let text = std::fs::read_to_string("/proc/thread-self/schedstat").unwrap_or_default();
    let nanos = text.split(' ').next().and_then(|text| text.parse().ok());
    nanos.unwrap_or(0.0) / 1e6
}

/// MiB this process has read from the disk itself.
fn fetched() -> f64 {
    let text = std::fs::read_to_string("/proc/self/io").unwrap_or_default();
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("read_bytes: "));
    line.and_then(|text| text.parse().ok()).unwrap_or(0.0) / 1048576.0
}

/// What a reader of the made-up thread `name` asks, by how it folds.
fn costs(
    conn: &Connection,
    cache: &HistoryCache,
    name: &str,
    fold: Option<Fold>,
    what: &str,
) -> Result<Option<String>> {
    let thread = ThreadId::new(format!("thread:{name}")).map_err(crate::error::invalid)?;
    let wire = WireOptions {
        compact_turn_items: true,
        dedupe_bodies: true,
        compact_ids: true,
        compact_item_bodies: true,
        prune_off_window_messages: true,
    };
    let options = read::SnapshotOptions {
        row_limit: policy::SNAPSHOT_ROW_LIMIT,
        user_turn_limit: Some(policy::PAGE.max_user_turns),
        prune_off_window_messages: true,
        detach_prompt: true,
        fold,
    };
    let open = || -> Result<String> {
        let window = read::snapshot_window(conn, &thread, &options)?;
        let fields = crate::bounded_snapshot(window, wire)?.fields;
        Ok(talia_json::stringify(&Value::Object(fields)))
    };
    if what == "open" {
        return open().map(Some);
    }
    let older = |request: &HistoryRequest| -> Result<String> {
        let page = history_page(conn, &thread, request, WireOptions::default())?;
        Ok(talia_json::stringify(&Value::Object(page)))
    };
    // Found out by the row's place, so that a cold read reads nothing before.
    let last: i64 = conn.query_row(
        "SELECT MAX(ordinal) FROM orchestration_v2_projection_turn_items WHERE thread_id = ?1",
        [thread.as_str()],
        |row| row.get(0),
    )?;
    let of_turn = last / 2_000;
    let cursor = |ordinal: i64, inclusive: bool| Cursor {
        snapshot_sequence: 0,
        source_thread_id: thread.to_string(),
        source_item_id: format!("item:{name}:{ordinal:07}"),
        position: ordinal as u64,
        ordinal: None,
        inclusive,
        deferred_turn: inclusive && fold == Some(Fold::Turns),
        deferred_subagents: None,
    };
    let request = HistoryRequest {
        cursor: cursor(last - 10 * of_turn + 1, false),
        through_entry_id: None,
        through_start: false,
        conversation_only: false,
        detach: false,
        work: fold.map_or(Work::Whole, Work::Folded),
    };
    if what == "page" {
        return older(&request).map(Some);
    }
    if what == "jump" {
        // To the fifth turn from the start, which leaves a gap.
        let jump = HistoryRequest {
            through_entry_id: Some(format!("item:{name}:{:07}", 5 * of_turn + 1)),
            detach: true,
            ..request
        };
        let page = history_page_cached(conn, cache, &thread, &jump, WireOptions::default())?;
        return Ok(Some(talia_json::stringify(&Value::Object(page))));
    }
    if fold.is_none() || of_turn < 152 {
        return Ok(None);
    }
    let first = last - 5 * of_turn + 2;
    older(&HistoryRequest {
        cursor: cursor(first + of_turn - 3, true),
        through_entry_id: Some(format!("item:{name}:{first:07}")),
        work: Work::Opened,
        ..request
    })
    .map(Some)
}

/// `TALIA_FOLD_COST=<directory> cargo test -p talia-timeline --lib
/// what_folding_costs -- --ignored --nocapture`, with
/// `CARGO_PROFILE_DEV_OPT_LEVEL=3` for times that mean something. The databases
/// stay in the directory for the next run.
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn what_folding_costs() -> anyhow::Result<()> {
    let home = std::path::PathBuf::from(std::env::var("TALIA_FOLD_COST")?);
    for work in [10, 60, 200] {
        let name = format!("s{work}");
        let state = home.join(&name);
        if !state.exists() {
            let store = Store::open(Options::new(StateDir::new(&state))).await?;
            let name = name.clone();
            store
                .write(move |conn| steady(conn, &name, 2_000, work).map(|_| ()))
                .await?;
            store.close().await;
        }
        for what in ["open", "page", "fold", "jump"] {
            for (mode, fold) in [
                ("whole", None),
                ("work", Some(Fold::Work)),
                ("turns", Some(Fold::Turns)),
            ] {
                // The first answer of a new connection with nothing of the file
                // in memory, as after a start of the machine; then those that
                // follow it.
                let (mut cold, mut warm) = (Vec::new(), Vec::new());
                let (mut read, mut size) = (0.0, 0);
                for _ in 0..5 {
                    let files = std::fs::read_dir(&state)?
                        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                        .filter(|path| path.to_string_lossy().contains("sqlite"));
                    for path in files {
                        std::process::Command::new("dd")
                            .arg(format!("of={}", path.display()))
                            .args(["oflag=nocache", "conv=notrunc,fdatasync", "count=0"])
                            .stderr(std::process::Stdio::null())
                            .status()?;
                    }
                    let store = Store::open(Options::new(StateDir::new(&state))).await?;
                    let name = name.clone();
                    let round = store
                        .read(move |conn| {
                            let cache = HistoryCache::default();
                            let (start, before) = (used(), fetched());
                            let Some(text) = costs(conn, &cache, &name, fold, what)? else {
                                return Ok(None);
                            };
                            let first = (used() - start, fetched() - before, text.len());
                            let mut times = Vec::new();
                            for _ in 0..8 {
                                let start = used();
                                costs(conn, &cache, &name, fold, what)?;
                                times.push(used() - start);
                            }
                            Ok::<_, Error>(Some((first, times)))
                        })
                        .await?;
                    store.close().await;
                    if let Some((first, times)) = round {
                        cold.push(first.0);
                        (read, size) = (first.1, first.2);
                        warm.extend(times);
                    }
                }
                if warm.is_empty() {
                    continue;
                }
                // Others share the processor's caches: the better quarter says more.
                cold.sort_by(f64::total_cmp);
                warm.sort_by(f64::total_cmp);
                println!(
                    "{work:3} rows a turn, {what}, {mode:5}: {:6.1} ms, first {:6.1} ms and \
                     {read:5.1} MiB from disk, {:4} KiB",
                    warm[warm.len() / 4],
                    cold[1],
                    size / 1024
                );
            }
        }
    }
    Ok(())
}

/// One turn of 10,000 rows, its fold opened page after page: run as
/// [`what_folding_costs`].
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn what_a_long_fold_costs() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let store = Store::open(Options::new(StateDir::new(home.path()))).await?;
    store
        .write(move |conn| {
            steady(conn, "one", 1, 10_000)?;
            let thread = ThreadId::new("thread:one").map_err(crate::error::invalid)?;
            for fold in [Fold::Work, Fold::Turns] {
                let options = read::SnapshotOptions {
                    row_limit: policy::SNAPSHOT_ROW_LIMIT,
                    user_turn_limit: Some(policy::PAGE.max_user_turns),
                    prune_off_window_messages: true,
                    detach_prompt: true,
                    fold: Some(fold),
                };
                let start = used();
                let window = read::snapshot_window(conn, &thread, &options)?;
                let opening = used() - start;
                let mut found = window.projection.turn_items.iter().filter_map(|item| {
                    let item = talia_json::to_string(&**item).ok()?;
                    let item: Value = serde_json::from_str(&item).ok()?;
                    let cursor = item["deferredWork"]["cursor"].as_str()?.to_owned();
                    Some((item["id"].as_str()?.to_owned(), cursor))
                });
                let (anchor, first) = found.next().unwrap_or_default();
                let (mut cursor, mut times, mut rows) = (Some(first), Vec::new(), 0);
                while let Some(at) = cursor {
                    let request = HistoryRequest {
                        cursor: Cursor::decode(&at)?,
                        through_entry_id: Some(anchor.clone()),
                        through_start: false,
                        conversation_only: false,
                        detach: false,
                        work: Work::Opened,
                    };
                    let start = used();
                    let page = history_page(conn, &thread, &request, WireOptions::default())?;
                    times.push(used() - start);
                    rows += page["items"].as_array().map_or(0, Vec::len);
                    cursor = page["nextCursor"].as_str().map(str::to_owned);
                }
                println!(
                    "{fold:?}: opening {opening:.1} ms, {rows} rows in {} pages, first {:.1} ms, \
                     longest {:.1} ms, all {:.1} ms",
                    times.len(),
                    times[0],
                    times.iter().copied().fold(0.0, f64::max),
                    times.iter().sum::<f64>()
                );
            }
            Ok::<_, Error>(())
        })
        .await?;
    Ok(())
}
