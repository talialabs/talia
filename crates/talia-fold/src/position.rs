//! Where a turn item sits in its thread: its run's ordinal times a million,
//! plus its place in the run.

use std::collections::HashMap;

use talia_model::{Event, RunId, ThreadId, TurnItemId};
use talia_store::rusqlite::{ToSql, params_from_iter};
use talia_store::{Query, WriteTx};

use crate::error::{Cause, FoldError};
use crate::turn_item::TurnItemFields;

/// Where a new position goes within its run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placement {
    #[default]
    Append,
    /// The run's unused first slot, ahead of its items; appends once it is taken.
    RunStart,
}

/// What `TurnItemPositionStore.allocate` takes.
#[derive(Clone, Copy, Debug)]
pub struct Allocation<'a> {
    pub thread_id: &'a ThreadId,
    pub turn_item_id: &'a TurnItemId,
    pub run_id: Option<&'a RunId>,
    /// Read from the stored run when `None`.
    pub run_ordinal: Option<u64>,
    pub placement: Placement,
    /// Keep an existing position even when it lies outside the run's range.
    pub keep_existing: bool,
    pub move_to_end: bool,
}

const POSITION: &str = "SELECT ordinal FROM orchestration_v2_turn_item_positions
    WHERE thread_id = ?1 AND turn_item_id = ?2";

/// The position of a turn item, giving it one or moving it as upstream does
/// (`TurnItemPositionStore.ts:45-89`).
///
/// # Errors
///
/// When the database refuses.
pub fn allocate(tx: &WriteTx<'_>, input: &Allocation<'_>) -> Result<u64, FoldError> {
    position(tx, input).map_err(|cause| FoldError::Position {
        thread_id: input.thread_id.clone(),
        turn_item_id: input.turn_item_id.clone(),
        cause: Box::new(cause),
    })
}

fn position(tx: &WriteTx<'_>, input: &Allocation<'_>) -> Result<u64, Cause> {
    let run_ordinal = input.run_ordinal.map(|ordinal| ordinal as i64);
    let run_id = input.run_id.map(|id| id.as_str());
    let (run, run_value): (&str, &dyn ToSql) = match &run_ordinal {
        Some(ordinal) => ("?3", ordinal),
        None => (
            "(SELECT ordinal FROM orchestration_v2_projection_runs
              WHERE thread_id = ?1 AND run_id = ?3)",
            &run_id,
        ),
    };
    let bounds = format!("WITH bounds AS (SELECT {run} * 1000000 AS base)");
    let lo = "(SELECT COALESCE(base,0) FROM bounds)";
    let range = format!("thread_id = ?1 AND ordinal BETWEEN {lo} AND {lo}+999999");
    let last =
        format!("(SELECT MAX(ordinal) FROM orchestration_v2_turn_item_positions WHERE {range})");
    let next = format!("COALESCE({last},{lo})+1");
    let allocated = match input.placement {
        Placement::Append => next,
        Placement::RunStart => format!(
            "CASE WHEN EXISTS(SELECT 1 FROM orchestration_v2_turn_item_positions
             WHERE thread_id = ?1 AND ordinal = {lo}) THEN {next} ELSE {lo} END"
        ),
    };
    let thread_id = input.thread_id.as_str();
    let item_id = input.turn_item_id.as_str();
    let values: [&dyn ToSql; 3] = [&thread_id, &item_id, run_value];
    let in_a_run = input.run_id.is_some() || input.run_ordinal.is_some();
    if input.move_to_end || (!input.keep_existing && in_a_run) {
        // A steer that missed its turn moves into the next run's range.
        let moves = if input.move_to_end {
            format!("ordinal IS NOT {last}")
        } else {
            "ordinal NOT BETWEEN (SELECT base FROM bounds) AND (SELECT base+999999 FROM bounds)"
                .to_owned()
        };
        tx.run(
            &format!(
                "{bounds} UPDATE orchestration_v2_turn_item_positions
                 SET ordinal = ({allocated})
                 WHERE thread_id = ?1 AND turn_item_id = ?2 AND {moves}"
            ),
            params_from_iter(values),
        )?;
    }
    tx.run(
        &format!(
            "{bounds} INSERT INTO orchestration_v2_turn_item_positions(thread_id,turn_item_id,ordinal)
             SELECT ?1,?2,({allocated}) WHERE NOT EXISTS ({POSITION})"
        ),
        params_from_iter(values),
    )?;
    let ordinal: i64 = tx.query_row(POSITION, [thread_id, item_id], |row| row.get(0))?;
    Ok(ordinal as u64)
}

/// Gives each turn item of one write its position and puts it in the event
/// (`EventSink.ts:594-624`, `normalizeEvents`). Runs before the events are
/// stored. `move_to_end` is the write's `moveTurnItemToEnd`.
///
/// # Errors
///
/// When the database refuses.
pub fn place(
    tx: &WriteTx<'_>,
    events: &mut [Event],
    move_to_end: Option<&TurnItemId>,
) -> Result<(), FoldError> {
    let run_ordinals: HashMap<RunId, u64> = events
        .iter()
        .filter_map(|event| match &event.body {
            talia_model::EventBody::RunCreated(run) | talia_model::EventBody::RunUpdated(run) => {
                Some((run.id.clone(), run.ordinal))
            }
            _ => None,
        })
        .collect();
    for event in events {
        let talia_model::EventBody::TurnItemUpdated(item) = &mut event.draft.body else {
            continue;
        };
        let fields = TurnItemFields::of(item);
        let ordinal = allocate(
            tx,
            &Allocation {
                thread_id: fields.thread_id,
                turn_item_id: fields.id,
                run_id: fields.run_id,
                run_ordinal: fields.run_id.and_then(|run| run_ordinals.get(run).copied()),
                placement: Placement::Append,
                // Queued steers keep their submission order until their run starts.
                keep_existing: fields.status == "pending",
                move_to_end: move_to_end == Some(fields.id),
            },
        )?;
        crate::turn_item::set_ordinal(item, ordinal);
    }
    Ok(())
}
