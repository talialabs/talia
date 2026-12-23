//! The same inputs give what upstream's own code gave
//! (`tests/upstream/regenerate.sh`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_contracts_rpc::TerminalAttachStreamEvent as Event;
use talia_prims::ManualClock;
use talia_terminal::history::History;
use talia_terminal::output::{OutputQueue, Pulled};
use talia_terminal::sanitize::{Pending, sanitize};
use talia_terminal::sequence::{GROUND, retain_snapshot_history, sequence_end, state_after};
use tokio::task::JoinHandle;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn number(value: &Value) -> usize {
    usize::try_from(value.as_u64().unwrap_or_default()).unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

#[test]
fn history_keeps_what_upstreams_does() -> anyhow::Result<()> {
    let cases: Value = serde_json::from_str(include_str!("../upstream/expected/history.json"))?;
    assert_eq!(list(&cases).len(), 400);
    for case in list(&cases) {
        let (lines, bytes) = (number(&case["maxLines"]), number(&case["maxBytes"]));
        let mut history = History::new(lines, "", bytes);
        let mut whole = History::new(10_000, "", 1 << 20);
        let mut pending = Pending::default();
        for (chunk, step) in list(&case["chunks"]).iter().zip(list(&case["steps"])) {
            let mut omitted = Vec::new();
            let mut finished = None;
            let visible = sanitize(&mut pending, text(chunk), Some(&mut omitted), &mut finished);
            history.append(&visible);
            whole.append(&visible);
            let mut ours = json!({
                "visible": visible,
                "pending": pending.as_str(),
                "omitted": omitted.concat(),
                "history": history.value(),
            });
            if let Some(code) = finished {
                ours["commandExitCode"] = json!(code);
            }
            assert_eq!(&ours, step, "{case:#}");
        }
        let all: String = list(&case["chunks"]).iter().map(text).collect();
        assert_eq!(
            state_after(GROUND, &all),
            number(&case["state"]) as u32,
            "{case:#}"
        );
        let from = number(&case["endFrom"]) as u32;
        assert_eq!(sequence_end(from, &all), number(&case["end"]), "{case:#}");
        let (retained, state) =
            retain_snapshot_history(whole.value(), number(&case["retainBytes"]));
        assert_eq!(retained, text(&case["retained"]), "{case:#}");
        assert_eq!(json!(state), case["retainedState"], "{case:#}");
    }
    Ok(())
}

/// An event as the script writes it down, made whole.
fn event(short: &Value) -> anyhow::Result<Event> {
    let data: String = list(&short["text"])
        .iter()
        .map(|run| text(&run[0]).repeat(number(&run[1])))
        .collect();
    let kind = text(&short["type"]);
    let terminal = &short["terminal"];
    let mut full = json!({
        "type": kind, "threadId": "t", "terminalId": terminal, "sequence": short["sequence"],
    });
    match kind {
        "output" => full["data"] = data.into(),
        "error" => full["message"] = data.into(),
        "cleared" => full["pendingControlSequence"] = data.into(),
        "activity" => {
            full["label"] = data.into();
            full["hasRunningSubprocess"] = true.into();
        }
        _ => {
            full = json!({ "type": kind, "snapshot": {
                "threadId": "t", "terminalId": terminal, "history": data, "cwd": "/w",
                "worktreePath": null, "label": "Terminal 1", "sessionGeneration": "g",
                "status": "running", "pid": 1, "exitCode": null, "exitSignal": null,
                "updatedAt": "1970-01-01T00:00:00.000Z",
            }});
        }
    }
    Ok(serde_json::from_value(full)?)
}

/// The script's short form of an event a reader got.
fn written(event: &Event) -> anyhow::Result<Value> {
    let full = serde_json::to_value(event)?;
    let snapshot = &full["snapshot"];
    let (terminal, data) = if snapshot.is_object() {
        (&snapshot["terminalId"], &snapshot["history"])
    } else {
        let fields = ["data", "message", "label", "pendingControlSequence"];
        let data = fields.iter().find_map(|field| full.get(field));
        (&full["terminalId"], data.unwrap_or(&Value::Null))
    };
    let mut runs: Vec<(char, usize)> = Vec::new();
    for c in text(data).chars() {
        match runs.last_mut() {
            Some((last, n)) if *last == c => *n += 1,
            _ => runs.push((c, 1)),
        }
    }
    let sequence = if snapshot.is_object() {
        &Value::Null
    } else {
        &full["sequence"]
    };
    Ok(json!([full["type"], terminal, sequence, runs]))
}

/// Lets the reader do all it can.
async fn settle() {
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
}

/// A read of the queue in a task of its own, resubscribing after an overflow.
fn read(queue: &Arc<OutputQueue>, resync: Event) -> JoinHandle<Vec<Event>> {
    let queue = Arc::clone(queue);
    tokio::spawn(async move {
        loop {
            match queue.pull().await {
                Pulled::Batch(batch) => return batch,
                Pulled::Overflowed => {
                    queue.push(resync.clone());
                }
            }
        }
    })
}

/// What a read gave and after how many milliseconds, or null when nothing came.
async fn finish(reading: JoinHandle<Vec<Event>>, clock: &ManualClock) -> anyhow::Result<Value> {
    for waited in 0..=20 {
        settle().await;
        if reading.is_finished() {
            let batch: anyhow::Result<Vec<Value>> = reading.await?.iter().map(written).collect();
            return Ok(json!([waited, batch?]));
        }
        clock.advance(Duration::from_millis(1)).await;
    }
    reading.abort();
    Ok(Value::Null)
}

#[tokio::test]
async fn batches_are_upstreams() -> anyhow::Result<()> {
    let cases: Value = serde_json::from_str(include_str!("../upstream/expected/output.json"))?;
    let resync = json!({ "type": "snapshot", "terminal": "a", "sequence": 0, "text": [["r", 9]] });
    let resync = event(&resync)?;
    assert_eq!(list(&cases).len(), 120);
    for (index, case) in list(&cases).iter().enumerate() {
        let clock = ManualClock::default();
        let limit = number(&case["limit"]);
        let queue = Arc::new(OutputQueue::new(Arc::new(clock.clone()), limit));
        let steps = list(&case["steps"]).iter().zip(list(&case["seen"]));
        for (at, (step, seen)) in steps.enumerate() {
            let ours = if step["push"].is_array() {
                for short in list(&step["push"]) {
                    queue.push(event(short)?);
                }
                Value::Null
            } else if step["advance"].is_number() {
                let millis = number(&step["advance"]) as u64;
                clock.advance(Duration::from_millis(millis)).await;
                Value::Null
            } else if step["wait"].is_object() {
                let reading = read(&queue, resync.clone());
                settle().await;
                if !reading.is_finished() {
                    queue.push(event(&step["wait"])?);
                    finish(reading, &clock).await?
                } else {
                    let got = finish(reading, &clock).await?;
                    queue.push(event(&step["wait"])?);
                    got
                }
            } else {
                finish(read(&queue, resync.clone()), &clock).await?
            };
            assert_eq!(&ours, seen, "case {index}, step {at}");
        }
    }
    Ok(())
}
