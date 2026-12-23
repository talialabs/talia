//! What starts a run by itself at a time: `every` and `daily`. Upstream:
//! `fireSchedules` of `WorkflowEngine.ts`; the times are those of scheduled
//! tasks (`talia-schedules`), on the server's clock.
//!
//! A trigger's next time is a row of `workflow_triggers`. A run is keyed by
//! the time it was due, so a crash before the row moves on starts no second
//! one.

use std::sync::Arc;

use serde_json::json;
use talia_contracts_rpc::ScheduledTaskSchedule;
use talia_prims::DateTimeUtc;
use talia_schedules::schedule::{
    current_fixed_time_slot, is_missed_fixed_time_run, next_scheduled_run_at,
};
use talia_store::rusqlite::params;
use talia_store::{Query as _, Result};

use crate::definitions::{Definition, Registered, Trigger};
use crate::engine::Engine;
use crate::store::One;

/// The triggers of the newest version of each workflow that have a state, with
/// the id their row has.
pub(crate) fn watched(registered: &Registered) -> Vec<(String, &Definition, &Trigger)> {
    let mut names: Vec<&str> = Vec::new();
    for definition in registered.definitions.iter() {
        if !names.contains(&definition.name.as_str()) {
            names.push(&definition.name);
        }
    }
    let mut watched = Vec::new();
    for definition in names.into_iter().filter_map(|name| registered.latest(name)) {
        for trigger in &definition.triggers {
            if trigger.kind == "webhook" {
                continue;
            }
            if let Some(id) = &trigger.id {
                watched.push((format!("{}/{id}", definition.name), definition, trigger));
            }
        }
    }
    watched
}

impl Engine {
    pub(crate) async fn next_of(&self, id: &str) -> Result<Option<String>> {
        let id = id.to_owned();
        self.store
            .read(move |conn| -> Result<_> {
                let held: Option<One> = conn.first(
                    "SELECT next_at FROM workflow_triggers WHERE trigger_id = ?1",
                    [&id],
                )?;
                Ok(held.map(|held| held.0))
            })
            .await
    }

    pub(crate) async fn next_set(&self, id: &str, next_at: String) -> Result<()> {
        let id = id.to_owned();
        self.store
            .write(move |tx| -> Result<_> {
                tx.run(
                    "INSERT INTO workflow_triggers (trigger_id, next_at) VALUES (?1, ?2) \
                     ON CONFLICT (trigger_id) DO UPDATE SET next_at = excluded.next_at",
                    params![id, next_at],
                )?;
                Ok(())
            })
            .await
    }

    /// Forgets the triggers no file defines any more: one taken out and put
    /// back is new again, its first run one interval away.
    pub(crate) async fn keep_triggers(&self) -> Result<()> {
        let registered = self.registered();
        // Nothing was loaded yet, or nothing can be: what is kept stays.
        if !registered.loaded {
            return Ok(());
        }
        let kept: Vec<String> = watched(&registered)
            .into_iter()
            .map(|(id, ..)| id)
            .collect();
        self.store
            .write(move |tx| -> Result<_> {
                let held: Vec<One> = tx.all("SELECT trigger_id FROM workflow_triggers", [])?;
                for One(id) in held {
                    if !kept.contains(&id) {
                        tx.run("DELETE FROM workflow_triggers WHERE trigger_id = ?1", [&id])?;
                    }
                }
                Ok(())
            })
            .await
    }

    /// Starts what each schedule is due for, once, however long ago that was.
    /// A daily time the server was more than ten minutes late for is skipped.
    pub(crate) async fn fire_schedules(self: &Arc<Self>) -> Result<()> {
        let now = self.now();
        let registered = self.registered();
        for (id, definition, trigger) in watched(&registered) {
            if trigger.kind != "schedule" {
                continue;
            }
            let Some(schedule) = trigger.schedule() else {
                continue;
            };
            let mut interval_due = None;
            if let Some(due) = self.next_of(&id).await? {
                let Some(due_at) = DateTimeUtc::parse(&due) else {
                    continue;
                };
                if now < due_at {
                    continue;
                }
                let missed = is_missed_fixed_time_run(&schedule, due_at, now);
                // A missed daily time does not skip a later one the server is
                // back in time for.
                let scheduled_at = if missed {
                    current_fixed_time_slot(&schedule, now, &self.zone).map(DateTimeUtc::format_iso)
                } else {
                    Some(due.clone())
                };
                if let Some(scheduled_at) = scheduled_at {
                    let key = format!("trigger:{id}:{scheduled_at}");
                    let tick = json!({ "scheduledAt": scheduled_at });
                    // Not moved past a time it has not started: the next sweep
                    // tries that one again.
                    if let Err(error) = self.start(&definition.name, tick, &key).await {
                        tracing::warn!(trigger = id, %error, "a scheduled workflow run did not start");
                        continue;
                    }
                }
                if !missed {
                    interval_due = Some(due_at);
                }
            }
            let next = next_scheduled_run_at(&schedule, now, interval_due, &self.zone);
            if let Some(next) = next {
                self.next_set(&id, next.format_iso()).await?;
            }
        }
        Ok(())
    }
}

impl Trigger {
    fn schedule(&self) -> Option<ScheduledTaskSchedule> {
        serde_json::from_value(self.schedule.clone()?).ok()
    }
}
