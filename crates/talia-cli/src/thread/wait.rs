//! `--wait`: following one run to its end (`waitForRun`, `finishRun`).

use serde_json::{Map, Value, json};

use super::{Tools, items, print_json, read, text};
use crate::failure::Failure;

/// Short enough that a run which stops to ask something is noticed soon, since
/// `t3_thread_wait` only returns on a terminal run.
const SLICE_MS: u64 = 15_000;
const WAKE_GRACE_MS: u64 = 10_000;
const WAKE_POLL_MS: u64 = 500;

enum Outcome {
    Ended {
        run: Option<String>,
        status: String,
        output: Option<Value>,
    },
    NeedsInput,
}

fn ended(waited: &Value) -> Outcome {
    Outcome::Ended {
        run: waited
            .get("runId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        status: text(waited, "status").to_owned(),
        output: waited.get("output").cloned(),
    }
}

fn timed_out(waited: &Value) -> bool {
    waited.get("timedOut").and_then(Value::as_bool) == Some(true)
}

/// Whether the thread has nothing left to do: no active run and no delegated
/// or background work. Only then is the work a later wait settles this send's.
pub(crate) async fn idle(tools: &mut Tools<'_>, thread: &str) -> Result<bool, Failure> {
    let waited = tools
        .call(
            "t3_thread_wait",
            json!({ "threadId": thread, "timeoutMs": 1, "untilDelegatedWorkSettled": true }),
        )
        .await?;
    Ok(!timed_out(&waited))
}

async fn slice(
    tools: &mut Tools<'_>,
    thread: &str,
    run: &str,
    millis: u64,
    settled: bool,
) -> Result<Value, Failure> {
    let mut arguments = json!({ "threadId": thread, "runId": run, "timeoutMs": millis });
    if settled && let Some(arguments) = arguments.as_object_mut() {
        arguments.insert("untilDelegatedWorkSettled".to_owned(), true.into());
    }
    tools.call("t3_thread_wait", arguments).await
}

/// How many questions the thread waits on.
async fn pending(tools: &mut Tools<'_>, thread: &str) -> Result<u64, Failure> {
    let read = tools
        .call(
            "t3_thread_read",
            json!({ "threadId": thread, "limit": 1, "runLimit": 1 }),
        )
        .await?;
    Ok(read
        .pointer("/thread/pendingRequestCount")
        .and_then(Value::as_u64)
        .unwrap_or(0))
}

struct After {
    later: Vec<Value>,
    /// One of them holds a message someone sent.
    sent: bool,
}

/// The runs after `run`. Background work wakes a run with a notification, never
/// a user message, so a run with one is another request.
async fn after(tools: &mut Tools<'_>, thread: &str, run: &str) -> Result<After, Failure> {
    let read = tools
        .call(
            "t3_thread_read",
            json!({ "threadId": thread, "limit": 1, "runLimit": 50 }),
        )
        .await?;
    let runs = items(&read, "recentRuns");
    let ordinal = |run: &Value| run.get("ordinal").and_then(Value::as_u64).unwrap_or(0);
    let Some(own) = runs.iter().find(|known| text(known, "runId") == run) else {
        return Ok(After {
            later: Vec::new(),
            sent: true,
        });
    };
    let later: Vec<Value> = runs
        .iter()
        .filter(|other| ordinal(other) > ordinal(own))
        .cloned()
        .collect();
    if later.is_empty() {
        return Ok(After { later, sent: false });
    }
    let all = read::timeline(tools, thread, "messages").await?;
    let sent = all.iter().any(|item| {
        text(item, "type") == "user_message"
            && later
                .iter()
                .any(|run| text(run, "runId") == text(item, "runId"))
    });
    Ok(After { later, sent })
}

/// A provider records the run that background work wakes only after that work
/// has ended, so the thread briefly looks settled in between.
async fn wake_recorded(tools: &mut Tools<'_>, thread: &str, run: &str) -> Result<bool, Failure> {
    let mut waited = 0;
    while waited < WAKE_GRACE_MS {
        tools.sleep(WAKE_POLL_MS).await;
        let found = after(tools, thread, run).await?;
        if found.sent {
            return Ok(false);
        }
        if !found.later.is_empty() {
            return Ok(true);
        }
        waited += WAKE_POLL_MS;
    }
    Ok(false)
}

/// Waits for this run, following a restart to its continuation, so a message
/// another client sends meanwhile cannot stand in for its result.
async fn own_run(tools: &mut Tools<'_>, thread: &str, run: &str) -> Result<Outcome, Failure> {
    loop {
        let waited = slice(tools, thread, run, SLICE_MS, false).await?;
        if !timed_out(&waited) {
            return Ok(ended(&waited));
        }
        // A question on this run, or on an earlier run this one is queued
        // behind, blocks it until someone answers.
        if pending(tools, thread).await? > 0 {
            // The count is thread-wide: if this run ended since the slice, the
            // question belongs to a later run.
            let again = slice(tools, thread, run, 1, false).await?;
            return Ok(if timed_out(&again) {
                Outcome::NeedsInput
            } else {
                ended(&again)
            });
        }
    }
}

/// With `follow_wakes`, a completed run is followed further to the runs its
/// background work wakes, as long as no one else sends to the thread.
async fn run_to_end(
    tools: &mut Tools<'_>,
    thread: &str,
    run: &str,
    follow_wakes: bool,
) -> Result<Outcome, Failure> {
    let outcome = own_run(tools, thread, run).await?;
    let Outcome::Ended {
        run: final_run,
        status,
        output,
    } = outcome
    else {
        return Ok(Outcome::NeedsInput);
    };
    let settled = |output: Option<Value>| Outcome::Ended {
        run: final_run.clone(),
        status: status.clone(),
        output,
    };
    if !follow_wakes || status != "completed" {
        return Ok(settled(output));
    }
    let followed = final_run.clone().unwrap_or_else(|| run.to_owned());
    let mut work_outlived = false;
    loop {
        let waited = slice(tools, thread, run, SLICE_MS, true).await?;
        // `resultRun` is the thread's latest finished run, whoever sent it.
        let result = waited.get("resultRun").filter(|_| !timed_out(&waited));
        // A later run can submit the result the asked run owes, so read it
        // again.
        let owed = waited.get("output").cloned().or_else(|| output.clone());
        let found = after(tools, thread, &followed).await?;
        if found.sent {
            return Ok(settled(owed));
        }
        if !timed_out(&waited) {
            if let Some(result) = result
                && found
                    .later
                    .iter()
                    .any(|run| text(run, "runId") == text(result, "runId"))
            {
                // A run that work woke was not asked for the result; the run
                // before it holds it.
                return Ok(Outcome::Ended {
                    run: Some(text(result, "runId").to_owned()),
                    status: text(result, "status").to_owned(),
                    output: owed,
                });
            }
            if !work_outlived {
                return Ok(settled(owed));
            }
            if found
                .later
                .iter()
                .any(|run| !read::has_ended(text(run, "status")))
            {
                continue;
            }
            if found.later.is_empty() && wake_recorded(tools, thread, &followed).await? {
                continue;
            }
            return Ok(settled(owed));
        }
        work_outlived = true;
        // Earlier runs have ended, so a question is on a run this one's work
        // woke.
        if pending(tools, thread).await? > 0 {
            return Ok(Outcome::NeedsInput);
        }
    }
}

/// Waits, prints the outcome and ends accordingly. With `--json` the result
/// always reaches stdout, so a script keeps the thread id when the run fails.
pub(crate) async fn finish(
    tools: &mut Tools<'_>,
    thread: &str,
    run: &str,
    as_json: bool,
    follow_wakes: bool,
) -> Result<(), Failure> {
    let outcome = run_to_end(tools, thread, run, follow_wakes).await?;
    let needs_input = matches!(outcome, Outcome::NeedsInput);
    let (run, status, output) = match outcome {
        Outcome::Ended {
            run: ended,
            status,
            output,
        } => (ended.unwrap_or_else(|| run.to_owned()), status, output),
        Outcome::NeedsInput => (run.to_owned(), "waiting".to_owned(), None),
    };
    let reply = if status == "completed" {
        read::run_result(tools, thread, &run, "assistant_message").await?
    } else {
        None
    };
    let error = if status == "completed" || status == "waiting" {
        None
    } else {
        read::run_result(tools, thread, &run, "error").await?
    };
    if as_json {
        let mut printed = Map::from_iter([
            ("threadId".to_owned(), Value::from(thread)),
            ("runId".to_owned(), Value::from(run)),
            ("status".to_owned(), Value::from(status.as_str())),
            ("reply".to_owned(), json!(reply)),
            ("error".to_owned(), json!(error)),
        ]);
        if let Some(output) = output {
            printed.insert("output".to_owned(), output);
        }
        print_json(&Value::Object(printed))?;
    } else if let Some(reply) = &reply {
        crate::print(reply);
    }
    if needs_input {
        return Err(Failure::needs_input(format!(
            "Thread {thread} is waiting for an answer. Open it in talia to respond."
        )));
    }
    if status != "completed" {
        let reason = error.map_or_else(|| ".".to_owned(), |error| format!(": {error}"));
        return Err(Failure::new(format!(
            "Thread {thread} stopped with status {status}{reason}"
        )));
    }
    Ok(())
}
