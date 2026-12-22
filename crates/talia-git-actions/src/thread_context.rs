//! What a thread's history says about the change it made: a digest of its
//! messages, and which models ran (`readThreadContext` of `GitManager.ts`).

use serde_json::Value;
use talia_kernel::{Reads, RecordFilter};
use talia_model::{ModelSelection, RecordField, Run, ThreadId, TurnItem};
use talia_rules::{TurnItemFields, history};

use crate::writing::Producer;

/// The room the digest has in the question.
const BYTES: i64 = 16_000;
const COVERAGE: &str = "Digest of the thread that made this change, oldest first.";

#[derive(Default)]
pub(crate) struct ThreadContext {
    pub digest: Option<String>,
    pub producers: Vec<Producer>,
}

/// Nothing for a thread that cannot be read: the pull request is written from
/// the commits all the same.
pub(crate) async fn read(reads: &dyn Reads, thread: &str, settings: &Value) -> ThreadContext {
    let Ok(id) = ThreadId::new(thread.to_owned()) else {
        return ThreadContext::default();
    };
    let records = reads.thread_records(&id, &[RecordField::Runs], RecordFilter::default());
    let (records, items) = match tokio::try_join!(records, reads.visible_items(&id)) {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!(%error, "could not read the thread of a pull request");
            return ThreadContext::default();
        }
    };
    let said = items.iter().filter_map(|item| {
        history::historical_message(&history::with_context_sources(item), false)
    });
    let picked = history::select(said.collect(), COVERAGE, &Default::default(), BYTES);
    let digest =
        (!picked.messages.is_empty()).then(|| history::render(&picked.messages, &picked.context));
    // A fork shows work of the threads before it, so their models count too. A
    // later rollback there does not take it from the fork.
    let mut runs = records.runs;
    let mut ancestors: Vec<&ThreadId> = items.iter().map(TurnItemFields::thread_id).collect();
    ancestors.retain(|thread| **thread != id);
    ancestors.sort();
    ancestors.dedup();
    for ancestor in ancestors {
        let read = reads.thread_records(ancestor, &[RecordField::Runs], RecordFilter::default());
        if let Ok(read) = read.await {
            runs.extend(read.runs);
        }
    }
    ThreadContext {
        digest,
        producers: producers(&runs, &items, &records.thread.model_selection, settings),
    }
}

/// A thread can change models on the way, so each model behind a turn that is
/// still there is named.
fn producers(
    runs: &[Run],
    items: &[TurnItem],
    chosen: &ModelSelection,
    settings: &Value,
) -> Vec<Producer> {
    let ran: Vec<&ModelSelection> = runs
        .iter()
        .filter(|run| run.started_at.is_some())
        .filter(|run| items.iter().any(|item| item.run_id() == Some(&run.id)))
        .map(|run| &run.model_selection)
        .collect();
    let ran = if ran.is_empty() { vec![chosen] } else { ran };
    let mut producers: Vec<Producer> = Vec::new();
    for selection in ran {
        let producer = producer(selection, settings);
        if !producers.contains(&producer) {
            producers.push(producer);
        }
    }
    producers
}

fn producer(selection: &ModelSelection, settings: &Value) -> Producer {
    let instance = selection.instance_id.as_str();
    // An instance's own name is a label of the user's, often an account. A
    // default instance is named after its program.
    let driver = settings["providerInstances"][instance]["driver"]
        .as_str()
        .unwrap_or(instance);
    Producer {
        model: selection.model.as_str().to_owned(),
        harness: harness(driver),
    }
}

/// `PROVIDER_DISPLAY_NAMES`
fn harness(driver: &str) -> Option<&'static str> {
    Some(match driver {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        "cursor" => "Grok Build",
        "grok" => "Grok Build (legacy ACP)",
        "fx" => "fx",
        "kiro" => "Kiro",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        _ => return None,
    })
}
