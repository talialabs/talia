//! The rows that only say again what the usage-limit notice over the field says
//! (`deriveUsageLimitNoticeRows` and `withoutUsageLimitNoticeRows`, with as much of
//! `deriveThreadStructureRuntime` as they ask). They are back once another run executes.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use super::{Entry, Kind};
use crate::forks::Session;
use crate::time::{Millis, millis};
use crate::wire::{Run, TurnItem};

/// Claude Code's own limit messages, such as "You've hit your 5-hour limit · resets 7:10am".
static PROVIDER_LIMIT_NOTICE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?:You[’']ve hit your (?:(?:5-hour|session|weekly|usage) )?limit|You[’']re out of extra usage|Claude AI usage limit reached)(?: · resets (?:[1-9]|1[0-2])(?::[0-5]\d)?(?:am|pm)(?: \([A-Za-z0-9_+-]+(?:/[A-Za-z0-9_+-]+)*\))?)?\.?$",
    )
    .ok()
});

/// Of a failed turn's error, what the rules look at.
#[derive(Clone, Debug)]
pub(super) struct Refusal {
    limit: bool,
    message: String,
    updated: Option<Millis>,
}

impl Refusal {
    pub(super) fn of(item: &TurnItem) -> Option<Box<Self>> {
        (item.kind == "error" && item.status == "failed").then(|| {
            Box::new(Self {
                limit: item.failure["class"] == "usage_limit",
                message: item.failure["message"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                updated: item.updated_at.as_deref().and_then(millis),
            })
        })
    }
}

/// The latest error of the run's own node, if the run failed (`latestRootProviderFailureItem`).
fn failure<'a>(run: &Run, entries: &'a [Entry]) -> Option<(&'a Entry, &'a Refusal)> {
    if run.status != "failed" {
        return None;
    }
    entries
        .iter()
        .filter(|entry| of_root(entry, run))
        .filter_map(|entry| Some((entry, entry.wire.refusal.as_deref()?)))
        .max_by(|(one, a), (other, b)| {
            (a.updated, one.ordinal, &one.wire.id).cmp(&(b.updated, other.ordinal, &other.wire.id))
        })
}

fn of_root(entry: &Entry, run: &Run) -> bool {
    entry.wire.run.as_ref() == Some(&run.id) && entry.wire.node == run.root_node_id
}

/// Whether the run's failure is what counts, or the session has failed since with other words
/// (`threadErrorSummary`).
fn limited(run: &Run, entries: &[Entry], said: Option<&str>) -> bool {
    failure(run, entries).is_some_and(|(_, refusal)| {
        refusal.limit && said.is_none_or(|said| said == refusal.message)
    })
}

/// The run the thread stands at a usage limit with.
fn stopped<'a>(runs: &'a [Run], entries: &[Entry], said: Option<&str>) -> Option<&'a Run> {
    // A limited run keeps its place when the runs after it never started
    // (`usageLimitRunPresentedAsLatest`).
    let ran = runs.iter().filter(|run| {
        run.status != "queued" && !(run.status == "cancelled" && run.started_at.is_none())
    });
    let ended = |run: &Run| {
        let at = run.completed_at.as_deref().and_then(millis);
        (at.unwrap_or(Millis::MAX), run.ordinal)
    };
    let executed = ran.max_by_key(|run| ended(run));
    if let Some(run) = executed.filter(|run| limited(run, entries, said))
        && runs.iter().any(|other| other.ordinal > run.ordinal)
    {
        return Some(run);
    }
    if runs.iter().any(|run| {
        matches!(
            run.status.as_str(),
            "preparing" | "starting" | "running" | "waiting"
        )
    }) {
        return None;
    }
    let outlived = |run: &Run| {
        let cancelled = run.completed_at.as_deref().and_then(millis);
        run.status == "cancelled"
            && run.started_at.is_none()
            && cancelled.is_some_and(|cancelled| {
                runs.iter().any(|earlier| {
                    earlier.ordinal < run.ordinal
                        && earlier.status != "queued"
                        && (earlier.completed_at.as_deref().and_then(millis))
                            .is_none_or(|end| end >= cancelled)
                })
            })
    };
    let latest = runs
        .iter()
        .filter(|run| !(run.status == "queued" && run.queue_held == Some(true)))
        .filter(|run| !outlived(run))
        .max_by_key(|run| run.ordinal)?;
    limited(latest, entries, said).then_some(latest)
}

/// The run the thread stands at a usage limit with, and the ids of the items that are not shown.
pub(super) fn repeats(
    runs: &[Run],
    entries: &[Entry],
    sessions: &[Session],
    instance: &str,
) -> (Option<String>, HashSet<String>) {
    let mut hidden = HashSet::new();
    let session = sessions
        .iter()
        .rfind(|session| session.provider_instance_id == instance);
    let said = session.and_then(|session| session.last_error.as_deref());
    let Some(run) = stopped(runs, entries, said) else {
        return (None, hidden);
    };
    let limited = Some(run.id.clone());
    let latest = failure(run, entries).map(|(entry, _)| entry.wire.id.as_str());
    let mut turn = None;
    for entry in entries {
        if of_root(entry, run) && entry.wire.refusal.as_ref().is_some_and(|it| it.limit) {
            hidden.insert(entry.wire.id.clone());
            if Some(entry.wire.id.as_str()) == latest {
                turn = entry.wire.turn.as_deref();
            }
        }
    }
    let Some(turn) = turn else {
        return (limited, hidden);
    };
    let pause = format!("usage-limit:{turn}:");
    // The last thing the provider said in that turn may be its own word of the limit.
    let mut last: Option<(i64, &str, &str)> = None;
    for entry in entries {
        let wire = &entry.wire;
        if wire.run.as_ref() != Some(&run.id) || wire.turn.as_deref() != Some(turn) || wire.parented
        {
            continue;
        }
        let paused = wire
            .native
            .as_ref()
            .is_some_and(|native| native.driver == "claudeAgent" && native.id.starts_with(&pause));
        if paused && wire.kind == "system_notice" && wire.node == run.root_node_id {
            hidden.insert(wire.id.clone());
        }
        if let Some(Kind::Assistant { text, .. }) = entry.item.as_deref().map(|item| &item.kind)
            && last.is_none_or(|(ordinal, ..)| entry.ordinal > ordinal)
        {
            last = Some((entry.ordinal, &wire.id, text));
        }
    }
    let notice = PROVIDER_LIMIT_NOTICE.as_ref();
    if let Some((_, id, text)) = last
        && notice.is_some_and(|notice| notice.is_match(text.trim()))
    {
        hidden.insert(id.to_owned());
    }
    (limited, hidden)
}
