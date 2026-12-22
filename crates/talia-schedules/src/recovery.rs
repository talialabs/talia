//! What a stopped server left under way (`ScheduledTaskService`'s startup): a
//! run caught between its claim and its record neither runs twice nor is lost,
//! and turns not yet ended are followed again.

use talia_contracts_rpc::{ScheduledTask, ScheduledTaskSchedule};
use talia_model::ThreadId;
use talia_prims::{DateTimeUtc, Zone};
use talia_store::rusqlite::Connection;

use crate::error::Failure;
use crate::rows::{self, TaskRow};
use crate::schedule::{current_fixed_time_slot, next_scheduled_run_at};
use crate::service::Schedules;
use crate::sql::{self, Pending};
use crate::timing::next_run_after_run;

impl Schedules {
    /// Run once, before the first poll.
    pub async fn recover(&self) {
        if let Err(error) = self.end_interrupted().await {
            tracing::warn!(%error, "could not reset interrupted schedule task runs");
        }
        if let Err(error) = self.follow_unfinished().await {
            tracing::warn!(%error, "could not resume scheduled run outcome watches");
        }
    }

    /// Ends the rows left running, which the due query passes over for good.
    async fn end_interrupted(&self) -> Result<(), Failure> {
        let now = self.now();
        let zone = self.zone().clone();
        let ended = self
            .ports()
            .store
            .get()
            .write(move |tx| {
                let mut ended = 0;
                for row in rows::all(tx)? {
                    if row.last_run_status == "running" {
                        end(tx, &row, now, &zone)?;
                        ended += 1;
                    }
                }
                Ok::<_, Failure>(ended)
            })
            .await?;
        if ended > 0 {
            self.notify();
        }
        Ok(())
    }

    async fn follow_unfinished(&self) -> Result<(), talia_store::Error> {
        let unfinished: Vec<Pending> = self.ports().store.get().read(sql::unfinished).await?;
        for run in unfinished {
            if let Ok(thread_id) = ThreadId::new(&run.thread_id) {
                self.watch_outcome(&run.task_id, &run.started, &thread_id, &run.message_id);
            }
        }
        Ok(())
    }
}

/// One interrupted run. Whether it is run again depends on whether its command
/// was accepted before the server stopped.
fn end(conn: &Connection, row: &TaskRow, now: DateTimeUtc, zone: &Zone) -> Result<(), Failure> {
    let Ok(task) = row.task() else {
        tracing::warn!(task_id = %row.task_id, "recovering an undecodable schedule task row");
        sql::fail_interrupted(conn, &row.task_id, &now.format_iso())?;
        return Ok(());
    };
    let times = Times::of(&task, now, zone);
    let id = task.id.as_str();
    let command_ids = times
        .started
        .map(|started| sql::direct_command_ids(id, started.millis()));
    // Which of the run's commands were accepted; unknown when not asked, or
    // when the receipts cannot be read.
    let asks = times.retry_at.is_some() || times.interval_slot;
    let accepted = command_ids
        .as_ref()
        .filter(|_| asks)
        .and_then(|ids| sql::accepted(conn, ids).ok());
    // A one-time run, a fixed-time slot still in its grace period or an
    // interval run that was due commits its dispatch with a receipt; without
    // one it runs again.
    let retry = times
        .retry_at
        .filter(|_| accepted.as_ref().is_some_and(Vec::is_empty));
    // A dispatched scheduled run keeps the cadence of its slot, as when it
    // finishes.
    let keeps_cadence = accepted
        .iter()
        .flatten()
        .any(|id| id.ends_with(":scheduled"));
    let next_run_at = match retry {
        Some(retry) => Some(retry.format_iso()),
        None if keeps_cadence => next_run_after_run(
            task.enabled,
            &task.schedule,
            task.last_run_at.as_deref(),
            now,
            task.next_run_at.as_deref(),
            zone,
        ),
        None => times.next,
    };
    sql::end_interrupted(
        conn,
        id,
        &command_ids.unwrap_or_default(),
        next_run_at.as_deref(),
        &now.format_iso(),
        retry.is_none(),
    )?;
    Ok(())
}

/// Where an interrupted run stood against its schedule.
struct Times {
    started: Option<DateTimeUtc>,
    /// The next run, if this one counts as done.
    next: Option<String>,
    /// When to run it again, if nothing was accepted.
    retry_at: Option<DateTimeUtc>,
    /// An interval task with a stored slot.
    interval_slot: bool,
}

impl Times {
    fn of(task: &ScheduledTask, now: DateTimeUtc, zone: &Zone) -> Self {
        let parse = |text: &str| DateTimeUtc::parse_in(text, zone);
        let started = task.last_run_at.as_deref().and_then(parse);
        // A clock step back across the interrupted slot must not hide it from
        // the receipt check.
        let at = started.map_or(now, |started| started.max(now));
        let slot = task
            .enabled
            .then(|| current_fixed_time_slot(&task.schedule, at, zone))
            .flatten();
        let scheduled_next = task.next_run_at.as_deref().and_then(parse);
        // A slot still on time that came after the interrupted run started was
        // never sent, unless an edit during the run already saved a later one.
        let unsent = slot.filter(|&slot| {
            let later = next_scheduled_run_at(&task.schedule, slot, None, zone);
            started.is_some_and(|started| started < slot)
                && !later.is_some_and(|later| scheduled_next.is_some_and(|next| next >= later))
        });
        let next = match unsent {
            Some(slot) => Some(slot.format_iso()),
            None => next_run_after_run(
                task.enabled,
                &task.schedule,
                task.last_run_at.as_deref(),
                now,
                None,
                zone,
            ),
        };
        let interval = scheduled_next.filter(|_| {
            task.enabled && matches!(task.schedule, ScheduledTaskSchedule::Interval(_))
        });
        let retry_at = match &task.schedule {
            ScheduledTaskSchedule::Once(once) if next.is_none() && task.enabled => {
                parse(&once.run_at)
            }
            _ => {
                let sent_slot = slot.filter(|&slot| {
                    started.is_some_and(|started| started >= slot)
                        && scheduled_next.is_some_and(|next| next <= slot)
                });
                sent_slot.or_else(|| {
                    interval.filter(|&due| started.is_some_and(|started| due <= started))
                })
            }
        };
        Self {
            started,
            next,
            retry_at,
            interval_slot: interval.is_some(),
        }
    }
}
