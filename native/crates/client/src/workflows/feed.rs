//! One run's steps as the story of the run (`buildWorkflowTimeline`, `buildWorkflowFeed`): what
//! took time or involved someone is a beat, the quick steps between two beats fold into one row,
//! and steps that ran at once stand together.

use std::sync::Arc;

use serde_json::Value;

use super::{Run, Status, Step, StepKind, StepStatus, ThreadPlace};
use crate::time::{self, Millis};

/// A step this short is bookkeeping between the parts of a run that take time.
const QUICK: Millis = 1_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Beat {
    pub kind: StepKind,
    pub name: String,
    pub status: StepStatus,
    pub attempts: u64,
    /// A failure's reason, or when a sleep wakes.
    pub detail: Option<String>,
    pub result: Value,
    pub said: Option<String>,
    pub ahead: Option<u64>,
    pub start: Millis,
    /// When it ended, or now while it is under way.
    pub end: Millis,
    pub thread: Option<ThreadPlace>,
    /// The run this step invoked and waited for.
    pub child: Option<Arc<Run>>,
}

impl Beat {
    fn open_end(&self) -> Millis {
        if self.status == StepStatus::Running {
            Millis::MAX
        } else {
            self.end
        }
    }

    /// How long it took, to the second while it is under way.
    #[must_use]
    pub fn elapsed(&self) -> Millis {
        let length = self.end - self.start;
        if self.status == StepStatus::Running {
            whole_seconds(length)
        } else {
            length
        }
    }

    #[must_use]
    pub fn title(&self) -> &str {
        self.child.as_ref().map_or(&self.name, |child| &child.title)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Beat(Box<Beat>),
    /// Steps too quick to stand alone.
    Quick {
        steps: Vec<Step>,
        start: Millis,
        end: Millis,
    },
    /// Beats that overlapped.
    Together(Vec<Beat>),
}

impl Row {
    /// What names the row when a person picks it, as the web app's keys do.
    #[must_use]
    pub fn beats(&self) -> &[Beat] {
        match self {
            Self::Beat(beat) => std::slice::from_ref(beat),
            Self::Together(beats) => beats,
            Self::Quick { .. } => &[],
        }
    }
}

/// The rows of a run. `children` are the runs it invoked.
#[must_use]
pub fn rows(run: &Run, steps: &[Step], children: &[&Arc<Run>], now: Millis) -> Vec<Row> {
    let child = |name: &str| {
        children.iter().find(|child| {
            child.parent.as_deref() == Some(run.id.as_str())
                && child.parent_step.as_deref() == Some(name)
        })
    };
    // Now is never before anything the run has done.
    let now = steps
        .iter()
        .map(|step| step.ended.unwrap_or(step.started))
        .chain([run.started])
        .fold(now, Millis::max);
    let mut rows = Vec::new();
    let mut quick: Vec<Step> = Vec::new();
    let flush = |quick: &mut Vec<Step>, rows: &mut Vec<Row>| {
        let (Some(first), Some(last)) = (quick.first(), quick.last()) else {
            return;
        };
        let (start, end) = (first.started, last.ended.unwrap_or(last.started));
        rows.push(Row::Quick {
            steps: std::mem::take(quick),
            start,
            end,
        });
    };
    for step in steps {
        // The step that started an invoked run is told by the wait that follows it.
        if step.kind == StepKind::Step
            && step
                .name
                .strip_suffix("/start")
                .is_some_and(|name| child(name).is_some())
        {
            continue;
        }
        let end = step.ended.unwrap_or(now);
        let invoked = (step.kind == StepKind::Wait)
            .then(|| child(&step.name))
            .flatten();
        // A place given at once is bookkeeping too; a wait for one is a beat.
        let beat = !matches!(step.kind, StepKind::Step | StepKind::Queue)
            || step.status != StepStatus::Completed
            || step.attempts > 1
            || end - step.started >= QUICK;
        if !beat {
            quick.push(step.clone());
            continue;
        }
        flush(&mut quick, &mut rows);
        rows.push(Row::Beat(Box::new(Beat {
            kind: step.kind,
            name: step.name.clone(),
            status: step.status,
            attempts: step.attempts,
            detail: step.detail.clone(),
            result: step.result.clone(),
            said: step.said.clone(),
            ahead: step.ahead,
            start: step.started,
            end: end.max(step.started),
            thread: step.thread.clone(),
            child: invoked.map(|child| Arc::clone(child)),
        })));
    }
    flush(&mut quick, &mut rows);
    together(rows)
}

/// Beats that overlapped become one row, so two reviewers at once look like two at once.
fn together(rows: Vec<Row>) -> Vec<Row> {
    let all: Vec<(Millis, Millis)> = rows
        .iter()
        .flat_map(Row::beats)
        .map(|beat| (beat.start, beat.open_end()))
        .collect();
    let mut out: Vec<Row> = Vec::new();
    let mut held: Vec<Beat> = Vec::new();
    let mut until = 0;
    let flush = |held: &mut Vec<Beat>, out: &mut Vec<Row>| match held.len() {
        0 => {}
        1 => out.extend(held.pop().map(|beat| Row::Beat(Box::new(beat)))),
        _ => out.push(Row::Together(std::mem::take(held))),
    };
    let mut index = 0;
    for row in rows {
        match row {
            Row::Beat(beat) => {
                let (start, end) = (beat.start, beat.open_end());
                let parallel = all
                    .iter()
                    .enumerate()
                    .any(|(other, &(from, to))| other != index && start < to && from < end);
                index += 1;
                if held.is_empty() || !parallel || start >= until {
                    flush(&mut held, &mut out);
                    until = end;
                } else {
                    until = until.max(end);
                }
                held.push(*beat);
            }
            other => {
                flush(&mut held, &mut out);
                out.push(other);
            }
        }
    }
    flush(&mut held, &mut out);
    out
}

pub fn beats(rows: &[Row]) -> impl Iterator<Item = &Beat> {
    rows.iter().flat_map(Row::beats)
}

/// The step a paused run stopped at: the last that failed, unless the run went on after it.
#[must_use]
pub fn paused_at(rows: &[Row], status: Status) -> Option<&Beat> {
    if status != Status::Paused {
        return None;
    }
    let failed = beats(rows)
        .filter(|beat| beat.status == StepStatus::Failed)
        .last()?;
    let went_on = rows.iter().any(|row| match row {
        Row::Quick { start, .. } => *start >= failed.end,
        row => row
            .beats()
            .iter()
            .any(|beat| !std::ptr::eq(beat, failed) && beat.start >= failed.end),
    });
    (!went_on).then_some(failed)
}

/// The key of a row, for picking it.
#[must_use]
pub fn step_key(name: &str) -> String {
    format!("step:{name}")
}

#[must_use]
pub fn quick_key(steps: &[Step]) -> String {
    let first = steps.first().map_or("", |step| step.name.as_str());
    format!("quick:{first}")
}

pub const PAUSE_KEY: &str = "pause";
pub const END_KEY: &str = "end";

/// Which part of a run's flow to open on: what waits on a person, then where it failed, then how
/// it ended, then what is under way.
#[must_use]
pub fn focus(rows: &[Row], run: &Run, questions: &[String]) -> Option<String> {
    if let Some(asked) = questions.first() {
        let at = beats(rows).find(|beat| {
            beat.kind == StepKind::Ask
                && beat.status == StepStatus::Running
                && questions.contains(&beat.name)
        });
        return Some(match at {
            Some(beat) => step_key(&beat.name),
            None => format!("question:{asked}"),
        });
    }
    if run.status == Status::Paused {
        return Some(
            paused_at(rows, run.status)
                .map_or_else(|| PAUSE_KEY.to_owned(), |beat| step_key(&beat.name)),
        );
    }
    if run.ended.is_some() {
        return Some(END_KEY.to_owned());
    }
    let running = beats(rows)
        .filter(|beat| beat.status == StepStatus::Running)
        .last();
    running
        .or_else(|| beats(rows).last())
        .map(|beat| step_key(&beat.name))
}

/// A time still counting is told to the second: its tenths would only flicker.
#[must_use]
pub fn whole_seconds(length: Millis) -> Millis {
    ((length + 500) / 1000 * 1000).max(1000)
}

/// A step's time in one shape down a column: 0.3s, 9.7s, 12s, then minutes.
#[must_use]
pub fn step_time(length: Millis) -> String {
    if length < 9_950 && length % 1000 != 0 {
        let tenths = (length.max(100) + 50) / 100;
        return format!("{}.{}s", tenths / 10, tenths % 10);
    }
    let seconds = (length + 500) / 1000;
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        time::duration(length)
    }
}

/// What a person answered a question with, when a step's result is such an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub choice: String,
    pub reason: Option<String>,
    /// The client, tool or agent thread that answered, by name.
    pub by: Option<String>,
}

#[must_use]
pub fn answer(result: &Value) -> Option<Answer> {
    Some(Answer {
        choice: result["choice"].as_str()?.to_owned(),
        reason: non_blank(&result["reason"]),
        by: non_blank(&result["answeredBy"]),
    })
}

/// Who withdrew a question unanswered, and why.
#[must_use]
pub fn withdrawal(result: &Value) -> Option<(String, Option<String>)> {
    let withdrawn = &result["withdrawn"];
    Some((
        withdrawn["by"].as_str()?.to_owned(),
        non_blank(&withdrawn["reason"]),
    ))
}

fn non_blank(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (!text.trim().is_empty()).then(|| text.to_owned())
}

const FACT_LENGTH: usize = 48;
/// A string this long is the agent talking, not a fact about its work.
const PROSE_LENGTH: usize = 80;

fn fact(value: &Value) -> Option<String> {
    match value {
        Value::Bool(yes) => Some(if *yes { "yes" } else { "no" }.to_owned()),
        Value::Number(_) => Some(talia_json::stringify(value)),
        Value::String(text) => {
            let text = text.trim();
            (!text.is_empty() && text.len() <= FACT_LENGTH && !text.contains('\n'))
                .then(|| text.to_owned())
        }
        Value::Array(parts) if (1..=4).contains(&parts.len()) => {
            let parts: Option<Vec<String>> = parts.iter().map(fact).collect();
            parts
                .map(|parts| parts.join(", "))
                .filter(|joined| joined.len() <= FACT_LENGTH)
        }
        _ => None,
    }
}

/// `fixedFiles` reads "fixed files".
fn spaced(key: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for letter in key.chars() {
        if letter == '_' || letter == '-' {
            out.push(' ');
            lower = false;
            continue;
        }
        if letter.is_uppercase() && lower {
            out.push(' ');
        }
        lower = letter.is_lowercase() || letter.is_ascii_digit();
        out.extend(letter.to_lowercase());
    }
    out
}

/// What an agent step has to say for itself: its words, and the short facts of its result.
#[must_use]
pub fn summary(result: &Value, said: Option<&str>) -> (Option<String>, Vec<(String, String)>) {
    let kept = said.unwrap_or("").trim().to_owned();
    let kept = (!kept.is_empty()).then_some(kept);
    match result {
        Value::String(text) => {
            let text = text.trim();
            let said = kept.or_else(|| (!text.is_empty()).then(|| text.to_owned()));
            (said, Vec::new())
        }
        Value::Object(fields) => {
            let prose = fields
                .values()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|text| text.len() >= PROSE_LENGTH)
                .max_by_key(|text| text.len());
            let said = kept.or_else(|| prose.map(str::to_owned));
            let facts = fields
                .iter()
                .filter_map(|(key, value)| Some((spaced(key), fact(value)?)))
                .take(6)
                .collect();
            (said, facts)
        }
        _ => (kept, Vec::new()),
    }
}

/// The first line of prose of a reply, without its marks, for one line of a list.
#[must_use]
pub fn one_line(text: &str) -> String {
    let mut fenced = false;
    let line = text.lines().map(str::trim).find(|line| {
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            return false;
        }
        !(fenced || line.is_empty() || line.starts_with('#') || line.starts_with('|'))
    });
    let line = line.unwrap_or("");
    let line = line.trim_start_matches(['>', ' ']);
    let line = line
        .strip_prefix("- ")
        .or_else(|| line.strip_prefix("* "))
        .unwrap_or(line);
    let line = line.replace("**", "").replace('`', "");
    // Up to the first sentence's end.
    let end = line
        .char_indices()
        .find(|&(at, letter)| {
            matches!(letter, '.' | '!' | '?')
                && line[at + 1..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace)
        })
        .map_or(line.len(), |(at, _)| at + 1);
    line[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::workflows::Detail;

    fn detail(status: &str) -> Detail {
        let step = |name: &str, kind: &str, status: &str, from: &str, to: Option<&str>| {
            json!({"name": name, "kind": kind, "status": status, "attempts": 1, "detail": null,
                "threadId": null, "environmentId": null, "result": null, "said": null,
                "startedAt": from, "endedAt": to})
        };
        let at = |seconds: &str| format!("2026-12-22T10:00:{seconds}Z");
        let value = json!({"run": {"runId": "r", "workflow": "ship", "version": 1, "title": "Ship",
            "status": status, "detail": null, "result": null, "pauses": 1, "retired": false,
            "resumesAt": null, "parentRunId": null, "parentStep": null, "startedAt": at("00.000"),
            "updatedAt": at("30.000"), "endedAt": null},
            "steps": [
                step("check", "step", "completed", &at("00.000"), Some(&at("00.100"))),
                step("notes", "step", "completed", &at("00.100"), Some(&at("00.200"))),
                step("review-a", "agent", "completed", &at("01.000"), Some(&at("09.000"))),
                step("review-b", "agent", "completed", &at("02.000"), Some(&at("08.000"))),
                step("publish", "step", "failed", &at("10.000"), Some(&at("11.500"))),
            ],
            "references": []});
        Detail::read(&value).unwrap()
    }

    #[test]
    fn quick_steps_fold_and_overlapping_ones_stand_together() {
        let detail = detail("paused");
        let rows = rows(&detail.run, &detail.steps, &[], 0);
        let kinds: Vec<usize> = rows
            .iter()
            .map(|row| match row {
                Row::Quick { steps, .. } => steps.len(),
                Row::Together(beats) => beats.len() * 10,
                Row::Beat(_) => 1,
            })
            .collect();
        assert_eq!(kinds, [2, 20, 1]);
        let paused = paused_at(&rows, Status::Paused).unwrap();
        assert_eq!(paused.name, "publish");
        assert_eq!(focus(&rows, &detail.run, &[]).unwrap(), "step:publish");
    }

    #[test]
    fn times_and_words_read_as_the_web_app_writes_them() {
        assert_eq!(step_time(40), "0.1s");
        assert_eq!(step_time(1_440), "1.4s");
        assert_eq!(step_time(12_000), "12s");
        assert_eq!(step_time(185_000), "3m 5s");
        assert_eq!(spaced("fixedFiles"), "fixed files");
        assert_eq!(
            one_line("## Review\n\n- **Two** findings in `a.rs`. More below."),
            "Two findings in a.rs."
        );
        let (said, facts) = summary(&json!({"ok": true, "files": 3}), Some("Done."));
        assert_eq!(said.as_deref(), Some("Done."));
        assert_eq!(
            facts,
            [
                ("ok".to_owned(), "yes".to_owned()),
                ("files".to_owned(), "3".to_owned())
            ]
        );
    }
}
