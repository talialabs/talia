//! `orchestration_v2_effect_outbox` (`orchestration-v2/EffectOutbox.ts`): the
//! rows, and what wakes and cancels the workers that run them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use talia_contracts::stored;
use talia_kernel::{
    CancelEffects, ClaimedEffect, DelegateFilter, EffectRequest, Lane, Outbox, PendingEffect,
    SinkError, cause,
};
use talia_model::{CommandId, ThreadId, Timestamp};
use talia_prims::meter;
use talia_store::rusqlite::{Connection, OptionalExtension, ToSql, params_from_iter};
use talia_store::{Query, WriteTx};
use tokio::sync::{Semaphore, watch};
use tokio_util::sync::CancellationToken;

use crate::delegates;
use crate::error::Failure;
use crate::events::id;
use crate::{Log, Shared};

/// Wake-ups a lane can hold (upstream's dropping queues).
const WAKES: usize = 64;

/// One queue of wake-ups per lane.
pub(crate) struct Lanes([Semaphore; 4]);

impl Default for Lanes {
    fn default() -> Self {
        Self(std::array::from_fn(|_| Semaphore::new(0)))
    }
}

impl Lanes {
    fn queue(&self, lane: Lane) -> &Semaphore {
        &self.0[match lane {
            Lane::Control => 0,
            Lane::Turns => 1,
            Lane::Titles => 2,
            Lane::Housekeeping => 3,
        }]
    }

    pub fn wake(&self, lanes: &[Lane], count: usize) {
        for lane in lanes {
            let queue = self.queue(*lane);
            let room = WAKES.saturating_sub(queue.available_permits());
            queue.add_permits(count.min(room));
        }
    }

    async fn wait(&self, lane: Lane) {
        // The semaphores are never closed.
        if let Ok(permit) = self.queue(lane).acquire().await {
            permit.forget();
        }
    }
}

/// A token for every effect that is claimed and not yet settled.
#[derive(Default)]
pub(crate) struct Cancellations(Mutex<HashMap<String, CancellationToken>>);

impl Cancellations {
    fn tokens(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn arm(&self, effect_id: String, token: CancellationToken) {
        self.tokens().insert(effect_id, token);
    }

    fn forget(&self, effect_id: &str) {
        self.tokens().remove(effect_id);
    }

    pub fn count(&self) -> usize {
        self.tokens().len()
    }

    pub fn signal(&self, effect_ids: &[String]) {
        let tokens = self.tokens();
        for effect_id in effect_ids {
            if let Some(token) = tokens.get(effect_id) {
                token.cancel();
            }
        }
    }
}

/// Counts the commits that may have settled an effect.
pub(crate) struct Settled(watch::Sender<u64>);

impl Default for Settled {
    fn default() -> Self {
        Self(watch::Sender::new(0))
    }
}

impl Settled {
    pub fn announce(&self) {
        self.0.send_modify(|count| *count += 1);
    }
}

/// The lanes these effects wait in.
pub(crate) fn lanes_of(effects: &[PendingEffect]) -> Vec<Lane> {
    let mut lanes = Vec::new();
    for effect in effects {
        if let Some(lane) = Lane::of(effect.request.kind())
            && !lanes.contains(&lane)
        {
            lanes.push(lane);
        }
    }
    lanes
}

/// Stores effect rows. One that is already there is left as it is.
pub(crate) fn enqueue(
    tx: &WriteTx<'_>,
    effects: &[PendingEffect],
    now: Timestamp,
) -> Result<(), Failure> {
    let now = now.to_string();
    for effect in effects {
        let payload = stored::with(|| talia_json::to_string(&effect.request))?;
        let available_at = effect
            .available_at
            .map_or_else(|| now.clone(), |at| at.to_string());
        tx.run(
            "INSERT INTO orchestration_v2_effect_outbox (effect_id, command_id, thread_id, \
             effect_type, payload_json, status, attempt_count, available_at, created_at, \
             updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', 0, ?6, ?7, ?7) \
             ON CONFLICT(effect_id) DO NOTHING",
            (
                &effect.id,
                effect.command_id.as_str(),
                effect.thread_id.as_str(),
                effect.request.kind(),
                payload,
                available_at,
                &now,
            ),
        )?;
    }
    Ok(())
}

/// Cancels the unfinished effects of `own` and the further threads, and
/// returns their ids.
pub(crate) fn cancel(
    tx: &WriteTx<'_>,
    own: Option<&ThreadId>,
    cancel: &CancelEffects,
    now: Timestamp,
) -> Result<Vec<String>, Failure> {
    let threads: Vec<_> = own
        .into_iter()
        .chain(&cancel.thread_ids)
        .map(|id| id.as_str())
        .collect();
    if cancel.kinds.is_empty() || threads.is_empty() {
        return Ok(Vec::new());
    }
    let threads = talia_json::to_string(&threads)?;
    let kinds = talia_json::to_string(&cancel.kinds)?;
    let mut statement = tx.prepare_cached(
        "UPDATE orchestration_v2_effect_outbox SET status = 'cancelled', lease_owner = NULL, \
         completed_at = ?1, updated_at = ?1, last_error = ?2 \
         WHERE thread_id IN (SELECT value FROM json_each(?3)) \
         AND status IN ('pending', 'running') \
         AND effect_type IN (SELECT value FROM json_each(?4)) RETURNING effect_id",
    )?;
    let rows = statement.query_map((now.to_string(), &cancel.reason, threads, kinds), |row| {
        row.get(0)
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Effect types as an SQL list. They are names from this source, not input.
fn sql_list(types: impl Iterator<Item = &'static str>) -> String {
    let quoted: Vec<_> = types.map(|kind| format!("'{kind}'")).collect();
    quoted.join(", ")
}

/// `claimableCandidatePredicate`: the pending rows of a lane that no other
/// effect of their thread holds back. A retry that waits holds back the rows
/// stored after it, so a turn cannot overtake a pending rollback.
fn claimable(lane: Lane) -> String {
    let of_lane = match lane {
        // Also types this build does not know (after a downgrade), so that
        // they fail as unreadable.
        Lane::Housekeeping => {
            let others = Lane::ALL
                .into_iter()
                .filter(|other| *other != lane)
                .flat_map(Lane::types);
            format!("candidate.effect_type NOT IN ({})", sql_list(others))
        }
        _ => format!("candidate.effect_type IN ({})", sql_list(lane.types())),
    };
    format!(
        "candidate.status = 'pending' AND {of_lane} \
         AND NOT EXISTS (SELECT 1 FROM orchestration_v2_effect_outbox AS active \
         WHERE active.thread_id = candidate.thread_id \
         AND active.status IN ('running', 'pending') \
         AND (active.status = 'running' \
              OR (active.status = 'pending' AND active.rowid < candidate.rowid)) \
         AND ((candidate.effect_type = 'thread-title.generate' \
               AND active.effect_type = 'thread-title.generate') \
              OR (candidate.effect_type != 'thread-title.generate' \
                  AND active.effect_type != 'thread-title.generate')) \
         AND NOT (candidate.effect_type = 'provider-thread.rollback' \
              AND COALESCE(json_extract(candidate.payload_json, '$.restoreFiles'), 1) = 0 \
              AND active.effect_type = 'checkpoint.capture') \
         AND NOT (candidate.effect_type = 'provider-turn.interrupt' \
              AND active.effect_type = 'provider-turn.steer'))"
    )
}

const FIRST: &str =
    "ORDER BY candidate.available_at, candidate.created_at, candidate.effect_id LIMIT 1";

/// Takes the next due effect (`?1` now, `?2` the worker). `allowed` is a
/// further condition for it.
fn claim_sql(lane: Lane, allowed: &str) -> String {
    let eligible = format!(
        "FROM orchestration_v2_effect_outbox AS candidate \
         WHERE candidate.available_at <= ?1 AND {} {allowed}",
        claimable(lane)
    );
    let chosen = if lane == Lane::Housekeeping {
        // The cleanup of a deleted thread waits behind other threads' work.
        let cleanup = "candidate.effect_type IN ('scheduled-tasks.cleanup', 'terminal.cleanup', \
             'preview.cleanup', 'attachment.cleanup', 'thread-content.purge') \
             AND EXISTS (SELECT 1 FROM orchestration_v2_effect_outbox AS purge \
             WHERE purge.thread_id = candidate.thread_id \
             AND purge.status IN ('pending', 'running') \
             AND purge.effect_type = 'thread-content.purge')";
        format!(
            "SELECT COALESCE((SELECT candidate.effect_id {eligible} \
             AND oldest.cleanup AND NOT ({cleanup}) {FIRST}), oldest.effect_id) \
             FROM (SELECT candidate.effect_id, ({cleanup}) AS cleanup {eligible} {FIRST}) \
             AS oldest"
        )
    } else {
        format!("SELECT candidate.effect_id {eligible} {FIRST}")
    };
    format!(
        "UPDATE orchestration_v2_effect_outbox SET status = 'running', \
         attempt_count = attempt_count + 1, lease_owner = ?2, updated_at = ?1, last_error = NULL \
         WHERE effect_id = ({chosen}) \
         RETURNING effect_id, command_id, thread_id, effect_type, payload_json, \
         attempt_count, available_at, created_at"
    )
}

struct Row {
    effect_id: String,
    command_id: String,
    thread_id: String,
    effect_type: String,
    payload_json: String,
    attempt_count: u32,
    available_at: String,
    created_at: String,
}

/// How long the effect could have run before it was claimed, for the metrics.
fn waited(shared: &Arc<Shared>, tx: &mut WriteTx<'_>, row: &Row) {
    if !meter::installed() {
        return;
    }
    let millis = |at: &str| Timestamp::parse(at).ok().map(|at| at.epoch_millis());
    let eligible = millis(&row.available_at).max(millis(&row.created_at));
    let Some(eligible) = eligible else { return };
    let wait = shared.now().epoch_millis().saturating_sub(eligible);
    let wait = Duration::from_millis(u64::try_from(wait).unwrap_or(0));
    let kind = row.effect_type.clone();
    tx.after_commit(move || {
        meter::time(&meter::EFFECT_QUEUE_WAIT, &[("effect_type", &kind)], wait);
    });
}

fn decode(row: &Row) -> Result<PendingEffect, Failure> {
    let request: EffectRequest = talia_json::from_str(&row.payload_json)?;
    Ok(PendingEffect {
        id: row.effect_id.clone(),
        command_id: id(row.command_id.clone())?,
        thread_id: id(row.thread_id.clone())?,
        request,
        available_at: Some(Timestamp::parse(&row.available_at)?),
    })
}

fn claim(
    shared: &Arc<Shared>,
    tx: &mut WriteTx<'_>,
    lane: Lane,
    worker: &str,
    filter: &DelegateFilter,
) -> Result<Option<ClaimedEffect>, Failure> {
    let (allowed, blocks) = delegates::allowed(filter, "?3");
    let sql = claim_sql(lane, &allowed);
    loop {
        let now = shared.now().to_string();
        let bound: [&dyn ToSql; 3] = [&now, &worker, &blocks];
        let bound = &bound[..if blocks.is_some() { 3 } else { 2 }];
        let row = tx
            .prepare_cached(&sql)?
            .query_row(bound, |row| {
                Ok(Row {
                    effect_id: row.get(0)?,
                    command_id: row.get(1)?,
                    thread_id: row.get(2)?,
                    effect_type: row.get(3)?,
                    payload_json: row.get(4)?,
                    attempt_count: row.get(5)?,
                    available_at: row.get(6)?,
                    created_at: row.get(7)?,
                })
            })
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        match decode(&row) {
            Ok(effect) => {
                waited(shared, tx, &row);
                let cancelled = CancellationToken::new();
                let (shared, effect_id, token) =
                    (Arc::clone(shared), effect.id.clone(), cancelled.clone());
                // Armed on the writer, so a later cancellation finds it.
                tx.after_commit(move || shared.cancellations.arm(effect_id, token));
                return Ok(Some(ClaimedEffect {
                    effect,
                    attempt: row.attempt_count,
                    cancelled,
                }));
            }
            // Left running, it would block every later effect of its thread.
            Err(error) => {
                tracing::warn!(
                    effect_id = row.effect_id,
                    effect_type = row.effect_type,
                    %error,
                    "failing an orchestration effect this build cannot decode"
                );
                let message = format!(
                    "This server build cannot decode the {} effect.",
                    row.effect_type
                );
                settle(shared, tx, &row.effect_id, worker, &Ending::Failed(message))?;
            }
        }
    }
}

enum Ending {
    Succeeded,
    Retry { error: String, delay_ms: u64 },
    Failed(String),
}

/// False when the worker no longer owns the effect.
fn settle(
    shared: &Arc<Shared>,
    tx: &mut WriteTx<'_>,
    effect_id: &str,
    worker: &str,
    ending: &Ending,
) -> Result<bool, Failure> {
    let now = shared.now();
    let now_text = now.to_string();
    let owned = "WHERE effect_id = ?1 AND status = 'running' AND lease_owner = ?2";
    let changed = match ending {
        Ending::Succeeded => tx.run(
            &format!(
                "UPDATE orchestration_v2_effect_outbox SET status = 'succeeded', \
                 lease_owner = NULL, completed_at = ?3, updated_at = ?3, last_error = NULL {owned}"
            ),
            (effect_id, worker, &now_text),
        )?,
        Ending::Failed(error) => tx.run(
            &format!(
                "UPDATE orchestration_v2_effect_outbox SET status = 'failed', \
                 lease_owner = NULL, completed_at = ?3, updated_at = ?3, last_error = ?4 {owned}"
            ),
            (effect_id, worker, &now_text, error),
        )?,
        Ending::Retry { error, delay_ms } => {
            let delay = i64::try_from(*delay_ms).unwrap_or(i64::MAX);
            let due = Timestamp::from_epoch_millis(now.epoch_millis().saturating_add(delay))
                .ok_or(Failure::Stored {
                    what: "retry delay",
                    value: delay_ms.to_string(),
                })?;
            tx.run(
                &format!(
                    "UPDATE orchestration_v2_effect_outbox SET status = 'pending', \
                     available_at = ?3, lease_owner = NULL, updated_at = ?4, last_error = ?5 \
                     {owned}"
                ),
                (effect_id, worker, due.to_string(), &now_text, error),
            )?
        }
    };
    if changed != 1 {
        return Ok(false);
    }
    let (shared, effect_id) = (Arc::clone(shared), effect_id.to_owned());
    let over = !matches!(ending, Ending::Retry { .. });
    tx.after_commit(move || {
        shared.cancellations.forget(&effect_id);
        shared.lanes.wake(&Lane::ALL, 1);
        if over {
            shared.settled.announce();
        }
    });
    Ok(true)
}

/// After a restart: cancels what was for an agent process that is gone, and
/// requeues what is safe to repeat.
fn reconcile(shared: &Arc<Shared>, tx: &mut WriteTx<'_>) -> Result<(usize, usize), Failure> {
    let now = shared.now().to_string();
    let replay_safe = |safe: bool| {
        sql_list(
            EffectRequest::types().filter(move |kind| EffectRequest::is_replay_safe(kind) == safe),
        )
    };
    let cancelled = tx.run(
        &format!(
            "UPDATE orchestration_v2_effect_outbox SET status = 'cancelled', \
             lease_owner = NULL, completed_at = ?1, updated_at = ?1, \
             last_error = 'Cancelled because the server process ended before the effect completed.' \
             WHERE status IN ('pending', 'running') AND effect_type IN ({})",
            replay_safe(false)
        ),
        [&now],
    )?;
    let requeued = tx.run(
        &format!(
            "UPDATE orchestration_v2_effect_outbox SET status = 'pending', \
             lease_owner = NULL, available_at = ?1, updated_at = ?1, \
             last_error = 'Requeued after the previous server process ended.' \
             WHERE status = 'running' AND effect_type IN ({})",
            replay_safe(true)
        ),
        [&now],
    )?;
    let shared = Arc::clone(shared);
    tx.after_commit(move || {
        shared.lanes.wake(&Lane::ALL, requeued + cancelled);
        shared.settled.announce();
    });
    Ok((requeued, cancelled))
}

fn next_due(
    conn: &Connection,
    lane: Lane,
    filter: &DelegateFilter,
) -> Result<Option<Timestamp>, Failure> {
    let (allowed, blocks) = delegates::allowed(filter, "?1");
    let sql = format!(
        "SELECT candidate.available_at FROM orchestration_v2_effect_outbox AS candidate \
         WHERE {} {allowed} {FIRST}",
        claimable(lane)
    );
    let due: Option<String> = conn
        .prepare_cached(&sql)?
        .query_row(params_from_iter(blocks), |row| row.get(0))
        .optional()?;
    Ok(due.as_deref().map(Timestamp::parse).transpose()?)
}

fn status(conn: &Connection, effect_id: &str) -> Result<Option<String>, Failure> {
    let sql = "SELECT status FROM orchestration_v2_effect_outbox WHERE effect_id = ?1";
    let mut statement = conn.prepare_cached(sql)?;
    Ok(statement
        .query_row([effect_id], |row| row.get(0))
        .optional()?)
}

fn unsettled_of(conn: &Connection, command_id: &str) -> Result<Option<String>, Failure> {
    let sql = "SELECT effect_id FROM orchestration_v2_effect_outbox \
         WHERE command_id = ?1 AND status IN ('pending', 'running') \
         ORDER BY rowid LIMIT 1";
    let mut statement = conn.prepare_cached(sql)?;
    Ok(statement
        .query_row([command_id], |row| row.get(0))
        .optional()?)
}

/// The message of upstream's `EffectOutboxError`.
#[derive(Debug, thiserror::Error)]
#[error("Orchestration effect outbox {operation} failed{}.", for_effect(effect_id.as_deref()))]
struct OutboxFailed {
    operation: &'static str,
    effect_id: Option<String>,
    #[source]
    source: Failure,
}

fn for_effect(effect_id: Option<&str>) -> String {
    effect_id.map(|id| format!(" for {id}")).unwrap_or_default()
}

fn outbox_error(
    operation: &'static str,
    effect_id: Option<&str>,
) -> impl FnOnce(Failure) -> SinkError {
    let effect_id = effect_id.map(str::to_owned);
    move |source| SinkError::Write {
        event_count: 0,
        cause: Some(cause(OutboxFailed {
            operation,
            effect_id,
            source,
        })),
    }
}

impl Log {
    async fn end(
        &self,
        operation: &'static str,
        effect_id: &str,
        worker: &str,
        ending: Ending,
    ) -> Result<bool, SinkError> {
        let shared = Arc::clone(&self.0);
        let (effect, worker) = (effect_id.to_owned(), worker.to_owned());
        self.store()
            .write(move |tx| settle(&shared, tx, &effect, &worker, &ending))
            .await
            .map_err(outbox_error(operation, Some(effect_id)))
    }
}

#[async_trait]
impl Outbox for Log {
    async fn claim_next(
        &self,
        lane: Lane,
        worker: &str,
    ) -> Result<Option<ClaimedEffect>, SinkError> {
        self.claim_filtered(lane, worker, &DelegateFilter::None)
            .await
    }

    async fn claim_filtered(
        &self,
        lane: Lane,
        worker: &str,
        filter: &DelegateFilter,
    ) -> Result<Option<ClaimedEffect>, SinkError> {
        let shared = Arc::clone(&self.0);
        let (worker, filter) = (worker.to_owned(), filter.clone());
        self.store()
            .write(move |tx| claim(&shared, tx, lane, &worker, &filter))
            .await
            .map_err(outbox_error("claim", None))
    }

    async fn next_due(&self, lane: Lane) -> Result<Option<Timestamp>, SinkError> {
        self.next_due_filtered(lane, &DelegateFilter::None).await
    }

    async fn next_due_filtered(
        &self,
        lane: Lane,
        filter: &DelegateFilter,
    ) -> Result<Option<Timestamp>, SinkError> {
        let filter = filter.clone();
        self.store()
            .read(move |conn| next_due(conn, lane, &filter))
            .await
            .map_err(outbox_error("next-claimable", None))
    }

    async fn set_resend_waiting(
        &self,
        effect_id: &str,
        worker: &str,
        waiting: bool,
    ) -> Result<bool, SinkError> {
        let (effect, worker) = (effect_id.to_owned(), worker.to_owned());
        self.store()
            .write(move |tx| delegates::set_resend_waiting(tx, &effect, &worker, waiting))
            .await
            .map_err(outbox_error("resend-wait", Some(effect_id)))
    }

    async fn wait_available(&self, lane: Lane) {
        self.0.lanes.wait(lane).await;
    }

    async fn succeed(&self, effect_id: &str, worker: &str) -> Result<bool, SinkError> {
        self.end("succeed", effect_id, worker, Ending::Succeeded)
            .await
    }

    async fn retry(
        &self,
        effect_id: &str,
        worker: &str,
        error: &str,
        delay_ms: u64,
    ) -> Result<bool, SinkError> {
        let ending = Ending::Retry {
            error: error.to_owned(),
            delay_ms,
        };
        self.end("retry", effect_id, worker, ending).await
    }

    async fn fail(&self, effect_id: &str, worker: &str, error: &str) -> Result<bool, SinkError> {
        let ending = Ending::Failed(error.to_owned());
        self.end("fail", effect_id, worker, ending).await
    }

    fn clear_cancellation(&self, effect_id: &str) {
        self.0.cancellations.forget(effect_id);
    }

    async fn wait_settled(&self, effect_id: &str) -> Result<bool, SinkError> {
        // Watched before the read, so an ending right after it still counts.
        let mut settled = self.0.settled.0.subscribe();
        loop {
            let wanted = effect_id.to_owned();
            let status = self.store().read(move |conn| status(conn, &wanted)).await;
            let status = status.map_err(outbox_error("await-settled", Some(effect_id)))?;
            match status.as_deref() {
                Some("pending" | "running") => {}
                ended => return Ok(ended == Some("failed")),
            }
            // The sender lives as long as this log.
            let _ = settled.changed().await;
        }
    }

    async fn unsettled_of_command(
        &self,
        command_id: &CommandId,
    ) -> Result<Option<String>, SinkError> {
        let command_id = command_id.to_string();
        self.store()
            .read(move |conn| unsettled_of(conn, &command_id))
            .await
            .map_err(outbox_error("list-by-command", None))
    }

    async fn reconcile_after_process_loss(&self) -> Result<(usize, usize), SinkError> {
        let shared = Arc::clone(&self.0);
        self.store()
            .write(move |tx| reconcile(&shared, tx))
            .await
            .map_err(outbox_error("reconcile-process-loss", None))
    }
}
