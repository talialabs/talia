//! The line that folds away an attempt which a later one of the same run replaced
//! (`deriveSupersededAttemptFolds`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::Row;
use super::super::times::{Phase, stamp};
use super::shown_state;
use crate::thread::agent::State;
use crate::thread::{Item, Kind, RunStatus, Status, ThreadView};

pub(super) const KEY: &str = "attempt-fold:";

#[derive(Default)]
pub(super) struct Folds {
    /// The line that stands before an item.
    pub lines: HashMap<usize, Row>,
    /// What is out of sight under a closed line.
    pub shut: HashSet<usize>,
}

/// The replies that stay in sight whatever folds (`retainedAssistantReplyEntryIds`): a final
/// answer, and, where the provider does not say, the last thing a replaced attempt put out if it
/// is a reply finished before the attempt ended.
pub(super) fn answers(thread: &ThreadView, shown: &[Arc<Item>]) -> HashSet<usize> {
    let mut kept = HashSet::new();
    let mut last = HashMap::new();
    for (at, item) in shown.iter().enumerate() {
        let stamp = stamp(&thread.stamps, item);
        if stamp.phase == Phase::Final {
            kept.insert(at);
        }
        let Some(attempt) = stamp.attempt else {
            continue;
        };
        let output = !matches!(
            item.kind,
            Kind::User { .. }
                | Kind::Wake(_)
                | Kind::Notice { .. }
                | Kind::McpSignIn(_)
                | Kind::SentMessage(_)
        );
        if output {
            let done = matches!(
                item.kind,
                Kind::Assistant {
                    streaming: false,
                    ..
                }
            ) && stamp.phase == Phase::Unsaid
                && item.status == Status::Done
                && item
                    .completed
                    .zip(attempt.ended)
                    .is_some_and(|(at, end)| at < end);
            last.insert(attempt.id.clone(), (at, done));
        }
    }
    kept.extend((last.into_values()).filter_map(|(at, done)| done.then_some(at)));
    kept
}

pub(super) fn folds(
    thread: &ThreadView,
    shown: &[Arc<Item>],
    open: &HashSet<String>,
    asking: &HashSet<String>,
) -> Folds {
    let mut folds = Folds {
        lines: HashMap::new(),
        shut: HashSet::new(),
    };
    let answered: HashSet<String> = (answers(thread, shown).into_iter())
        .filter_map(|at| stamp(&thread.stamps, &shown[at]).attempt)
        .map(|attempt| attempt.id.clone())
        .collect();
    let live = super::live_agents(shown, asking);
    let failed = |run: &str| {
        (thread.runs.iter()).any(|times| times.id == run && times.status == RunStatus::Failed)
    };
    let mut seen = HashSet::new();
    for (at, item) in shown.iter().enumerate() {
        let Some(attempt) = stamp(&thread.stamps, item).attempt else {
            continue;
        };
        // What can be acted on, and what is waited for, is never folded away.
        let stays = matches!(
            item.kind,
            Kind::User { .. }
                | Kind::Handoff(_)
                | Kind::ContextHandoff(_)
                | Kind::Fork { .. }
                | Kind::Created { .. }
                | Kind::Secret(_)
                | Kind::Link(_)
                | Kind::Page(_)
                | Kind::App(_)
                | Kind::HomeWidget
                | Kind::SentMessage(_)
                | Kind::McpSignIn(_)
                | Kind::Notice { sign_in: true, .. }
        );
        if stays
            || answered.contains(&attempt.id)
            || live.contains(&at)
            || item.run.as_deref().is_some_and(failed)
        {
            continue;
        }
        let key = format!("{KEY}{}", attempt.id);
        let is_open = open.contains(&key);
        if seen.insert(attempt.id.clone()) {
            folds.lines.insert(
                at,
                Row::Fold {
                    key,
                    label: "Superseded attempt".to_owned(),
                    open: is_open,
                    diff: None,
                    turn: None,
                },
            );
        }
        let waits = match &item.kind {
            Kind::Approval(approval) => approval.waiting.pending,
            Kind::Agent(agent) => shown_state(agent, asking) == State::Waiting,
            _ => false,
        };
        if !is_open && !waits {
            folds.shut.insert(at);
        }
    }
    folds
}
