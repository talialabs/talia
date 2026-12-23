//! `every` and `daily`: due times over restarts and a server that was down.

use std::time::Duration;

use super::{World, world_of};
use crate::store::One;
use talia_store::Query as _;

/// A workflow on `trigger` that does nothing.
fn ticking(trigger: &str) -> String {
    format!(
        r#"const {{ workflow, every, daily, Tick }} = T3;
export default workflow(
  "t",
  {{ version: 1, payload: Tick, triggers: [{trigger}] }},
  Effect.fn(function* () {{}}),
);
"#
    )
}

impl World {
    /// The keys of the runs there are, oldest first.
    async fn ticks(&self) -> Vec<String> {
        self.store
            .read(|conn| -> talia_store::Result<_> {
                let rows: Vec<One> = conn.all(
                    "SELECT idempotency_key FROM workflow_runs ORDER BY started_at, rowid",
                    [],
                )?;
                Ok(rows.into_iter().map(|row| row.0).collect())
            })
            .await
            .unwrap()
    }

    async fn later(&mut self, minutes: u64) -> Vec<String> {
        self.clock.advance(Duration::from_secs(minutes * 60)).await;
        self.restart().await;
        self.ticks().await
    }
}

#[tokio::test]
async fn an_interval_fires_when_due_once_however_long_the_server_was_down() {
    let Some(mut world) = world_of(&ticking(r#"every("1 hour")"#)).await else {
        return;
    };
    world.restart().await;
    // Seen for the first time: its first run is one interval away.
    assert!(world.ticks().await.is_empty());
    assert!(world.later(30).await.is_empty());
    let first = "trigger:t/every:3600000:1970-01-01T01:00:00.000Z";
    assert_eq!(world.later(31).await, [first]);
    assert_eq!(world.later(0).await, [first]);
    // Five hours down: one run, for the time that was due, not five.
    let ran = world.later(5 * 60).await;
    assert_eq!(
        ran,
        [first, "trigger:t/every:3600000:1970-01-01T02:00:00.000Z"]
    );
    assert_eq!(world.later(0).await, ran);
}

#[tokio::test]
async fn a_daily_time_missed_by_more_than_ten_minutes_is_skipped() {
    let Some(mut world) = world_of(&ticking(r#"daily("09:00")"#)).await else {
        return;
    };
    world.restart().await;
    assert!(world.later(9 * 60 + 20).await.is_empty());
    let second = "trigger:t/daily:09:00:all:1970-01-02T09:00:00.000Z";
    // The next day, five minutes late: that one still runs.
    assert_eq!(world.later(23 * 60 + 45).await, [second]);
    assert_eq!(world.later(1).await, [second]);
}
