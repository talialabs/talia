//! Threads a usage limit stopped, against what upstream's queries and
//! `limitRecoveryCommand` answered for the same rows
//! (`tests/upstream/make-limit-fixtures.mjs`).

use anyhow::{Context, Result};
use serde_json::{Value, json};
use talia_model::{ThreadId, Timestamp};
use talia_settlement::limits::{self, Asked, Limited};

use crate::support::Database;

const FIXTURE: &str = include_str!("../fixtures/limits.json");

fn time(millis: i64) -> Result<Timestamp> {
    Timestamp::from_epoch_millis(millis).context("a time")
}

fn asked(entry: &Value, now: i64) -> Result<Asked> {
    let flag = |name: &str| entry[name].as_bool().context("a flag");
    let hours = entry["hours"].as_f64().context("hours")?;
    Ok(Asked {
        now: time(now + (hours * 3_600_000.0) as i64)?,
        auto_resume: flag("autoResume")?,
        snooze: flag("snooze")?,
        include_pending_resumes: flag("includePendingResumes")?,
    })
}

fn row(found: &Limited) -> Value {
    let mut row = json!({
        "id": found.thread.id,
        "runId": found.run_id,
        "resetAt": found.reset_at,
        "completedAt": found.run_completed_at.map(Timestamp::epoch_millis),
        "refusedOf": found.refused_continuation_of,
    });
    if found.run_completed_at.is_none() {
        row["requestedAt"] = json!(found.run_requested_at.epoch_millis());
    }
    row
}

async fn read(database: &Database, only: Option<&str>, asked: Asked) -> Result<Vec<Limited>> {
    let only = only
        .map(|id| ThreadId::try_from(id.to_owned()))
        .transpose()?;
    Ok(database
        .store
        .read(move |conn| limits::limited(conn, only.as_ref(), asked))
        .await?)
}

#[tokio::test]
async fn the_threads_and_what_to_do_about_them_are_upstreams() -> Result<()> {
    let fixture: Value = serde_json::from_str(FIXTURE)?;
    let now = fixture["now"].as_i64().context("now")?;
    let database = Database::new(&fixture["tables"]).await?;
    let list = |name: &str| fixture[name].as_array().cloned().unwrap_or_default();

    let queries = list("queries");
    assert!(!queries.is_empty());
    for query in &queries {
        let found = read(&database, None, asked(query, now)?).await?;
        let rows: Vec<Value> = found.iter().map(row).collect();
        let without = |entry: &Value| {
            let mut entry = entry.clone();
            if let Some(entry) = entry.as_object_mut() {
                entry.retain(|_, value| !value.is_null());
            }
            entry
        };
        let expected = query["candidates"].as_array().context("candidates")?;
        assert_eq!(
            rows.iter().map(without).collect::<Vec<_>>(),
            expected.iter().map(without).collect::<Vec<_>>(),
            "{} {query:.120}",
            query["hours"]
        );
    }

    let decisions = list("commands");
    let mut commands = 0;
    for entry in &decisions {
        let asked = asked(entry, now)?;
        let found = read(&database, None, asked).await?;
        let id = entry["id"].as_str().context("an id")?;
        let limited = found
            .iter()
            .find(|limited| limited.thread.id.as_str() == id)
            .with_context(|| format!("{id} is not found"))?;
        let command = limited
            .step(asked.auto_resume, asked.now.epoch_millis(), asked.snooze)
            .map(|step| serde_json::to_value(step.command(&limited.thread.id)))
            .transpose()?;
        commands += usize::from(command.is_some());
        assert_eq!(
            command.unwrap_or(Value::Null),
            entry["command"],
            "{id} {} {} {}",
            entry["hours"],
            asked.auto_resume,
            asked.snooze
        );
    }
    assert!(commands > 100, "{commands}");

    for one in list("one") {
        let options = Asked {
            now: time(now)?,
            auto_resume: true,
            snooze: true,
            include_pending_resumes: true,
        };
        let found = read(&database, one["id"].as_str(), options).await?;
        let ids: Vec<Value> = found.iter().map(|found| json!(found.thread.id)).collect();
        let expected = one["candidates"].as_array().context("candidates")?;
        let expected: Vec<Value> = expected.iter().map(|row| row["id"].clone()).collect();
        assert_eq!(ids, expected, "{}", one["id"]);
    }

    for wake in list("wakes") {
        let hours = wake["hours"].as_f64().context("hours")?;
        let at = time(now + (hours * 3_600_000.0) as i64)?;
        let found = database
            .store
            .read(move |conn| limits::wake_at(conn, at))
            .await?;
        let expected = wake["at"].as_f64().map(|millis| millis.round() as i64);
        assert_eq!(found, expected, "{hours}");
    }
    Ok(())
}
