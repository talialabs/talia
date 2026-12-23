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

/// The id `daily` gives now for one it gave when ids followed the spelling
/// (`daily:9:00:all`, `daily:09:00:3,1,1`; `currentScheduleId`). Any other id is
/// returned as it is.
fn current_schedule_id(id: &str) -> String {
    let current = || {
        let (time, days) = id.strip_prefix("daily:")?.rsplit_once(':')?;
        let (hour, minute) = time.trim().split_once(':')?;
        let number = |text: &str, digits: std::ops::RangeInclusive<usize>| {
            let written = digits.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
            written.then(|| text.parse::<u8>().ok()).flatten()
        };
        let hour = number(hour, 1..=2).filter(|hour| *hour < 24)?;
        let minute = number(minute, 2..=2).filter(|minute| *minute < 60)?;
        let mut on = std::collections::BTreeSet::new();
        if days != "all" && !days.is_empty() {
            for day in days.split(',') {
                on.insert(number(day, 1..=1).filter(|day| *day < 7)?);
            }
        }
        let days = if on.is_empty() || on.len() == 7 {
            "all".to_owned()
        } else {
            let on: Vec<String> = on.iter().map(u8::to_string).collect();
            on.join(",")
        };
        Some(format!("daily:{hour:02}:{minute:02}:{days}"))
    };
    current().unwrap_or_else(|| id.to_owned())
}

/// The id each watched trigger's state is kept under (`stateId`): a daily
/// schedule saved under an id that followed its spelling keeps that one, for its
/// next time and the keys of its runs, so a time it has started is not started
/// again.
fn under_saved_ids(watched: &mut [(String, &Definition, &Trigger)], saved: &[String]) {
    for (id, definition, trigger) in watched {
        if trigger.kind != "schedule" || saved.contains(id) {
            continue;
        }
        let prefix = format!("{}/", definition.name);
        let same = |held: &&String| {
            let held = held.strip_prefix(&prefix);
            held.is_some_and(|held| Some(current_schedule_id(held)) == trigger.id)
        };
        if let Some(earlier) = saved.iter().filter(same).min() {
            id.clone_from(earlier);
        }
    }
}

impl Engine {
    async fn saved_ids(&self) -> Result<Vec<String>> {
        self.store
            .read(|conn| -> Result<_> {
                let held: Vec<One> = conn.all("SELECT trigger_id FROM workflow_triggers", [])?;
                Ok(held.into_iter().map(|One(id)| id).collect())
            })
            .await
    }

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
        let mut kept = watched(&registered);
        under_saved_ids(&mut kept, &self.saved_ids().await?);
        let kept: Vec<String> = kept.into_iter().map(|(id, ..)| id).collect();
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
        let mut schedules = watched(&registered);
        under_saved_ids(&mut schedules, &self.saved_ids().await?);
        for (id, definition, trigger) in schedules {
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

#[cfg(test)]
mod tests {
    use super::current_schedule_id;

    #[test]
    fn reads_an_id_that_followed_its_spelling() {
        for (held, now) in [
            ("daily:9:00:all", "daily:09:00:all"),
            ("daily:09:00:3,1,1", "daily:09:00:1,3"),
            ("daily: 9:05 :", "daily:09:05:all"),
            ("daily:23:59:0,1,2,3,4,5,6", "daily:23:59:all"),
            ("daily:24:00:all", "daily:24:00:all"),
            ("daily:9:00:7", "daily:9:00:7"),
            ("daily:9:0:all", "daily:9:0:all"),
            ("every:60000", "every:60000"),
        ] {
            assert_eq!(current_schedule_id(held), now, "{held}");
        }
    }
}
