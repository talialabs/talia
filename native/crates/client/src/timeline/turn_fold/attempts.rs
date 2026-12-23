//! The line that folds away an attempt which a later one of the same run replaced
//! (`deriveSupersededAttemptFolds`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::super::Row;
use super::super::times::stamp;
use super::shown_state;
use crate::thread::agent::State;
use crate::thread::{Item, Kind, RunStatus, Status, ThreadView};

pub(super) const KEY: &str = "attempt-fold:";

pub(super) struct Folds {
    /// The line that stands before an item.
    pub lines: HashMap<usize, Row>,
    /// What is out of sight under a closed line.
    pub shut: HashSet<usize>,
}

/// An attempt's own answer stays in sight, and then nothing of the attempt is folded: the last
/// thing it put out, a finished reply made before the attempt ended.
fn answered<'a>(thread: &'a ThreadView, shown: &[Arc<Item>]) -> HashSet<String> {
    let mut last = HashMap::new();
    for item in shown {
        let Some(attempt) = stamp(&thread.stamps, item).attempt else {
            continue;
        };
        let output = !matches!(
            item.kind,
            Kind::User { .. } | Kind::Wake(_) | Kind::Notice { .. } | Kind::McpSignIn(_)
        );
        if output {
            last.insert(attempt.id.clone(), (item, attempt.ended));
        }
    }
    (last.into_iter())
        .filter(|(_, (item, ended))| {
            matches!(
                item.kind,
                Kind::Assistant {
                    streaming: false,
                    ..
                }
            ) && item.status == Status::Done
                && item.completed.zip(*ended).is_some_and(|(at, end)| at < end)
        })
        .map(|(attempt, _)| attempt)
        .collect()
}

pub(super) fn folds(
    thread: &ThreadView,
    shown: &[Arc<Item>],
    (kept, live): (&HashSet<usize>, &HashSet<usize>),
    open: &HashSet<String>,
    asking: &HashSet<String>,
) -> Folds {
    let mut folds = Folds {
        lines: HashMap::new(),
        shut: HashSet::new(),
    };
    let answered = answered(thread, shown);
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
                | Kind::Fork { .. }
                | Kind::Created { .. }
                | Kind::Secret(_)
                | Kind::Link(_)
                | Kind::Page(_)
                | Kind::App(_)
                | Kind::HomeWidget
                | Kind::McpSignIn(_)
                | Kind::Notice { sign_in: true, .. }
        );
        if stays
            || answered.contains(&attempt.id)
            || kept.contains(&at)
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
