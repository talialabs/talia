//! Cases of upstream's `CodexAdapter.test.ts`, with its own assertions. The
//! number before each is its line in that file
//! (`docs/design/as-built/talia-codex-cases.md`).

mod agents;
mod approvals;
mod archive;
mod commands;
mod failures;
mod history;
mod replies;
mod settings;
mod threads;
mod turns;

use serde_json::{Value, json};
use talia_provider::TerminalStatus;

use crate::play::Play;

/// The turn every case but a few has.
const ROOT: (&str, &str) = ("native", "root");

async fn completes(play: &mut Play) {
    play.ends(ROOT.0, ROOT.1, "completed", Value::Null).await;
}

/// How the runs ended, by name.
async fn ends(play: &mut Play) -> Vec<&'static str> {
    let ended = play.ended().await;
    { ended.iter() }
        .map(|end| match end {
            TerminalStatus::Completed { .. } => "completed",
            TerminalStatus::Interrupted { .. } => "interrupted",
            TerminalStatus::Cancelled { .. } => "cancelled",
            TerminalStatus::Failed(_) => "failed",
        })
        .collect()
}

/// One field of each.
fn each<'a>(of: &'a [Value], field: &str) -> Vec<&'a Value> {
    of.iter().map(|it| &it[field]).collect()
}

/// The commands Codex still runs.
fn listed(processes: &[&str]) -> Value {
    let data: Vec<_> = { processes.iter() }
        .map(|id| json!({ "processId": id }))
        .collect();
    json!({ "data": data, "nextCursor": null })
}

/// What the next turn of the thread was asked to say.
fn woken(play: &mut Play) -> Vec<String> {
    let mut woken = Vec::new();
    while let Ok(request) = play.wakes.try_recv() {
        woken.push(request.detail.expect("what ended"));
    }
    woken
}
