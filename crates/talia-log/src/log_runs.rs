//! The runs of the server in the database ([`LogRuns`]), as upstream writes them
//! (`OrchestrationEventStore.ts`): one row each, whose sequence is the head of the log when it began.

use talia_kernel::LogRuns;
use talia_store::rusqlite::params;

use crate::Log;
use crate::error::Failure;

const NAME: &str = "event-log-run:";
const SCHEMA_VERSION: i64 = 1;
/// A client that was away for longer gets a snapshot.
const KEPT: i64 = 1_000;

/// Writes down that this run begins, before it appends anything.
pub(crate) async fn begin(log: &Log, runs: &LogRuns) -> Result<(), Failure> {
    let mut name = log.0.env.get().uuids.v4().replace('-', "");
    name.truncate(16);
    let row = format!("{NAME}{name}");
    let at = log.0.now().to_string();
    let written = log.store().write(move |tx| -> Result<_, Failure> {
        tx.execute(
            "INSERT INTO orchestration_v2_projection_metadata
              (projection_name, schema_version, last_sequence, updated_at)
            SELECT ?1, ?2, COALESCE((SELECT MAX(sequence) FROM orchestration_events), 0), ?3",
            params![row, SCHEMA_VERSION, at],
        )?;
        tx.execute(
            "DELETE FROM orchestration_v2_projection_metadata
            WHERE projection_name LIKE ?1 || '%' AND rowid NOT IN (
              SELECT rowid FROM orchestration_v2_projection_metadata
              WHERE projection_name LIKE ?1 || '%' ORDER BY rowid DESC LIMIT ?2)",
            params![NAME, KEPT],
        )?;
        let mut statement = tx.prepare(
            "SELECT substr(projection_name, ?2), last_sequence
            FROM orchestration_v2_projection_metadata
            WHERE projection_name LIKE ?1 || '%' ORDER BY rowid",
        )?;
        let after = i64::try_from(NAME.len() + 1).unwrap_or(i64::MAX);
        let rows = statement.query_map(params![NAME, after], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    });
    let mut earlier = written.await?;
    if let Some(now) = earlier.pop() {
        runs.begin(earlier, now);
    }
    Ok(())
}
