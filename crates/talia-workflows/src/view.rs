//! Rows as the wire says them (`toRun`, `questionsOf`, `get`).

use std::time::Duration;

use serde_json::{Map, Value};
use talia_contracts_rpc::{
    Number, WorkflowQuestion, WorkflowQuestionThread, WorkflowRun, WorkflowRunProgress,
    WorkflowRunProgressStep, WorkflowRunReference, WorkflowRunStatus, WorkflowStep,
};
use talia_prims::DateTimeUtc;
use talia_store::Result;
use talia_store::rusqlite::Connection;

use crate::definitions::Registered;
use crate::store::{self, ProgressRow, QuestionRow, ReferenceRow, RunRow, StepRow};

/// A larger result is listed as one line.
const LISTED_RESULT_BYTES: usize = 2_000;
const LISTED_LINE_KEPT: usize = 300;

/// A count or a number of a row, as JavaScript holds it.
#[allow(clippy::cast_precision_loss)]
pub(crate) fn num(value: i64) -> Number {
    Number::new(value as f64)
}

/// A number of a definition file.
pub(crate) fn num_of(value: &serde_json::Number) -> Number {
    Number::new(value.as_f64().unwrap_or_default())
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The first line of `text`, at most `kept` units long with its ellipsis.
fn listed_line(text: &str, kept: usize) -> String {
    let trimmed = js_trim(text);
    let line = js_trim(trimmed.split(['\r', '\n']).next().unwrap_or_default());
    if utf16_len(line) <= kept {
        return line.to_owned();
    }
    let mut cut = talia_timeline::grapheme_prefix(line, kept - 1);
    cut.push('…');
    cut
}

/// `String.prototype.trim`, which takes what JavaScript calls white space.
fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// The key `Object.entries` gives first: the smallest array index, else the
/// first written.
fn first_entry(object: &Map<String, Value>) -> Option<(&String, &Value)> {
    let index = |key: &String| {
        key.parse::<u32>()
            .ok()
            .filter(|number| *number < u32::MAX && number.to_string() == *key)
    };
    object
        .iter()
        .filter_map(|(key, value)| index(key).map(|number| (number, key, value)))
        .min_by_key(|(number, _, _)| *number)
        .map(|(_, key, value)| (key, value))
        .or_else(|| object.iter().next())
}

fn shorten(result: &Value) -> Value {
    match result {
        Value::String(text) => listed_line(text, LISTED_LINE_KEPT).into(),
        Value::Array(_) => listed_line(&talia_json::stringify(result), LISTED_LINE_KEPT).into(),
        Value::Object(object) => {
            let Some((label, value)) = first_entry(object) else {
                return result.clone();
            };
            let text = match value {
                Value::String(text) => text.clone(),
                other => talia_json::stringify(other),
            };
            // A list reads it as `label: value`.
            let room = LISTED_LINE_KEPT.checked_sub(utf16_len(label) + 2);
            match room {
                Some(room) if room > 0 && !label.contains(['\r', '\n']) => Value::Object(
                    Map::from_iter([(label.clone(), listed_line(&text, room).into())]),
                ),
                _ => listed_line(&format!("{label}: {text}"), LISTED_LINE_KEPT).into(),
            }
        }
        other => other.clone(),
    }
}

/// What a list keeps of a large result (`resultPreviewJson`).
pub(crate) fn preview(json: &str) -> Option<String> {
    if json.len() <= LISTED_RESULT_BYTES {
        return None;
    }
    let value = talia_json::parse(json).ok()?;
    Some(talia_json::stringify(&shorten(&value)))
}

/// The result of each row cut as a list sends it, and the cuts to keep.
pub(crate) fn cut_results(rows: &mut [RunRow]) -> Vec<(String, String)> {
    let mut cuts = Vec::new();
    for row in rows {
        let Some(cut) = row.result_json.as_deref().and_then(preview) else {
            continue;
        };
        cuts.push((row.run_id.clone(), cut.clone()));
        row.result_json = Some(cut);
    }
    cuts
}

fn status(text: &str) -> WorkflowRunStatus {
    match text {
        "waiting" => WorkflowRunStatus::Waiting,
        "paused" => WorkflowRunStatus::Paused,
        "completed" => WorkflowRunStatus::Completed,
        "stopped" => WorkflowRunStatus::Stopped,
        "skipped" => WorkflowRunStatus::Skipped,
        "cancelled" => WorkflowRunStatus::Cancelled,
        _ => WorkflowRunStatus::Running,
    }
}

fn parsed(text: &str) -> Value {
    talia_json::parse(text).unwrap_or(Value::Null)
}

/// When the sweep resumes a paused run; none once it has used up its tries.
pub(crate) fn resumes_at(row: &RunRow, registered: &Registered) -> Option<DateTimeUtc> {
    if row.status != "paused" || row.held == 1 {
        return None;
    }
    let index = usize::try_from(row.pauses.checked_sub(1)?).ok()?;
    let rest = *registered
        .get(&row.engine_tag)?
        .resume_after_ms
        .get(index)?;
    if !rest.is_finite() {
        return None;
    }
    let updated = DateTimeUtc::parse(&row.updated_at)?;
    let rest = Duration::try_from_secs_f64(rest.max(0.0) / 1000.0).ok()?;
    updated.checked_add_millis(i64::try_from(rest.as_millis()).ok()?)
}

/// A run's subject as it is kept, when it can be read.
pub(crate) fn subject(json: &str) -> Option<Value> {
    talia_json::parse(json).ok()
}

pub(crate) fn run(row: &RunRow, registered: &Registered) -> WorkflowRun {
    let tags: Vec<String> = serde_json::from_str(&row.tags_json).unwrap_or_default();
    WorkflowRun {
        run_id: row.run_id.clone(),
        workflow: row.workflow.clone(),
        version: Number::new(row.version),
        title: row.title.clone(),
        status: status(&row.status),
        detail: row.detail.clone(),
        result: row.result_json.as_deref().map(parsed),
        pauses: num(row.pauses),
        retired: row.ended_at.is_none() && registered.get(&row.engine_tag).is_none(),
        resumes_at: resumes_at(row, registered).map(|at| at.to_string()),
        parent_run_id: row.parent_run_id.clone(),
        parent_step: row.parent_wait.clone(),
        // Left out of a run with none: every run is in each whole list sent.
        tags: (!tags.is_empty()).then_some(Some(tags)),
        subject: row
            .subject_json
            .as_deref()
            .and_then(|json| serde_json::from_str(json).ok())
            .map(Some),
        progress: None,
        started_at: row.started_at.clone(),
        updated_at: row.updated_at.clone(),
        ended_at: row.ended_at.clone(),
    }
}

pub(crate) fn progress(row: ProgressRow) -> (String, WorkflowRunProgress) {
    (
        row.run_id,
        WorkflowRunProgress {
            done: num(row.done),
            failed: num(row.failed),
            step: Some(WorkflowRunProgressStep {
                name: row.name,
                kind: row.kind,
                status: row.status,
                started_at: row.started_at,
            }),
        },
    )
}

/// The rows as questions, each with its run's newest agent thread.
pub(crate) fn questions(conn: &Connection, rows: &[QuestionRow]) -> Result<Vec<WorkflowQuestion>> {
    let ids: Vec<String> = rows.iter().map(|row| row.run_id.clone()).collect();
    let threads = store::latest_threads(conn, &ids)?;
    Ok(rows
        .iter()
        .map(|row| {
            let request = parsed(&row.request_json);
            let kind = request
                .get("kind")
                .and_then(Value::as_str)
                .map(str::to_owned);
            WorkflowQuestion {
                run_id: row.run_id.clone(),
                name: row.name.clone(),
                request,
                kind: kind.map(Some),
                asked_at: row.opened_at.clone(),
                thread: threads.get(&row.run_id).map(|(thread, environment)| {
                    WorkflowQuestionThread {
                        thread_id: thread.clone(),
                        environment_id: environment.clone(),
                    }
                }),
            }
        })
        .collect())
}

pub(crate) fn step(row: StepRow) -> Option<WorkflowStep> {
    Some(WorkflowStep {
        name: row.name,
        kind: serde_json::from_value(row.kind.into()).ok()?,
        status: serde_json::from_value(row.status.into()).ok()?,
        attempts: num(row.attempts),
        detail: row.detail,
        thread_id: row.thread_id,
        environment_id: row.environment_id,
        result: row.result_json.as_deref().map(parsed),
        said: row.said,
        ahead: row.ahead.map(|ahead| Some(num(ahead))),
        started_at: row.started_at,
        ended_at: row.ended_at,
    })
}

pub(crate) fn reference(row: ReferenceRow) -> Option<WorkflowRunReference> {
    let value = Value::Object(Map::from_iter([
        ("kind".to_owned(), row.kind.into()),
        ("key".to_owned(), row.key.into()),
        ("address".to_owned(), parsed(&row.address_json)),
        ("title".to_owned(), row.title.into()),
        ("url".to_owned(), row.url.into()),
        ("state".to_owned(), row.state.into()),
        ("steps".to_owned(), parsed(&row.steps_json)),
        ("origin".to_owned(), row.origin.into()),
    ]));
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_large_result_is_listed_as_a_line() {
        let long = "x".repeat(400);
        assert_eq!(
            shorten(&json!(format!("  first\nsecond {long}"))),
            json!("first")
        );
        let cut = shorten(&json!({ "summary": long }));
        assert_eq!(cut["summary"].as_str().map(utf16_len), Some(291));
        assert_eq!(shorten(&json!({})), json!({}));
        assert_eq!(shorten(&json!(7)), json!(7));
    }
}
