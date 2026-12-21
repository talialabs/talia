//! What a client that asked for less is left without: idle subagents and all
//! but the newest settled threads (`ShellStream.ts` `shellTrimFacts` onwards).

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use talia_contracts::DateTimeUtc;
use talia_store::rusqlite::Connection;

use crate::ReadError;
use crate::shell::{Lineage, Shell, millis};

const INDEX: &str = include_str!("sql/index.sql");
/// The newest settled threads a snapshot keeps.
const NEWEST_SETTLED_KEPT: usize = 25;

/// What the trims read of a thread, from the store's index or from its shell.
#[derive(Debug, Default)]
pub(crate) struct Entry {
    id: String,
    project_id: String,
    parent: Option<String>,
    root: String,
    subagent: bool,
    listed: bool,
    side_chat: bool,
    delegated: bool,
    /// When it was settled by hand or by rule, in epoch milliseconds.
    settled_at: Option<i64>,
    pinned: bool,
    snoozed_until: Option<i64>,
    may_be_live: bool,
    has_remote_tasks: bool,
}

impl Entry {
    fn older_than(&self, before: i64) -> bool {
        self.listed && !self.delegated && self.settled_at.is_some_and(|at| at < before)
    }

    fn of(shell: &Shell) -> Self {
        let lineage = shell.lineage();
        Self {
            id: shell.id().to_owned(),
            project_id: shell.project_id().to_owned(),
            parent: lineage.parent.map(str::to_owned),
            root: lineage.root.to_owned(),
            subagent: lineage.is_subagent(),
            listed: lineage.is_listed(),
            side_chat: lineage.side_chat,
            delegated: shell.has("delegatedFrom"),
            settled_at: shell
                .millis("settledAt")
                .filter(|_| shell.text("settledOverride") == Some("settled")),
            pinned: shell.has("pinnedAt"),
            snoozed_until: shell.millis("snoozedUntil"),
            may_be_live: shell.is_live_subagent(),
            has_remote_tasks: false,
        }
    }
}

/// `listActiveShellIndex`: one light row per thread that is not archived.
pub(crate) fn index(conn: &Connection) -> Result<Vec<Entry>, ReadError> {
    let mut statement = conn.prepare_cached(INDEX)?;
    let rows = statement.query_map([], |row| {
        let text = |name: &str| row.get::<_, Option<String>>(name);
        let flag = |name: &str| row.get::<_, Option<i64>>(name).map(|v| v == Some(1));
        let parent = text("parent_thread_id")?;
        let relationship = text("relationship_to_parent")?;
        let root = text("root_thread_id")?.unwrap_or_default();
        let side_chat = flag("side_chat")?;
        let lineage = Lineage {
            parent: parent.as_deref(),
            relationship: relationship.as_deref(),
            root: &root,
            side_chat,
            workflow_step: false,
        };
        let (subagent, listed) = (lineage.is_subagent(), lineage.is_listed());
        let settled = text("settled_override")?.as_deref() == Some("settled");
        Ok(Entry {
            id: row.get("thread_id")?,
            project_id: row.get("project_id")?,
            parent,
            root,
            subagent,
            listed,
            side_chat,
            delegated: text("delegated_from_environment_id")?.is_some()
                && text("delegated_from_thread_id")?.is_some(),
            settled_at: text("settled_at")?
                .as_deref()
                .and_then(millis)
                .filter(|_| settled),
            pinned: text("pinned_at")?.is_some(),
            snoozed_until: text("snoozed_until")?.as_deref().and_then(millis),
            may_be_live: flag("may_be_live")?,
            has_remote_tasks: flag("has_remote_tasks")?,
        })
    })?;
    Ok(rows.collect::<talia_store::rusqlite::Result<_>>()?)
}

/// What every thread says about the trims, the ones left out included.
pub(crate) struct Facts {
    pub subagent_ids: HashSet<String>,
    /// Only the store's index knows these.
    remote_task_parents: HashSet<String>,
    nested_subagent_ancestors: HashSet<String>,
    /// `None` when no thread is settled, so none is older.
    before: Option<i64>,
    /// Older settled threads per project, in the order first met.
    counts: Vec<(String, u64)>,
}

impl Facts {
    pub(crate) fn of(entries: &[Entry]) -> Self {
        let mut subagent_parents = HashSet::new();
        let mut subagent_ids = HashSet::new();
        let mut remote_task_parents = HashSet::new();
        let mut settled = Vec::new();
        for entry in entries {
            if entry.has_remote_tasks {
                remote_task_parents.insert(entry.id.clone());
            }
            if entry.subagent {
                subagent_ids.insert(entry.id.clone());
                if let Some(parent) = &entry.parent {
                    subagent_parents.insert(parent.clone());
                }
            } else if entry.listed
                && let Some(at) = entry.settled_at
            {
                settled.push(at);
            }
        }
        settled.sort_unstable_by(|a, b| b.cmp(a));
        // With fewer than 25 the oldest one is the cut, so nothing is older.
        let before = settled
            .get(NEWEST_SETTLED_KEPT - 1)
            .or(settled.last())
            .copied();
        let mut counts: Vec<(String, u64)> = Vec::new();
        let mut counted = HashMap::new();
        let mut nested_subagent_ancestors = HashSet::new();
        for entry in entries {
            if before.is_some_and(|before| entry.older_than(before)) {
                let at = *counted.entry(entry.project_id.clone()).or_insert_with(|| {
                    counts.push((entry.project_id.clone(), 0));
                    counts.len() - 1
                });
                counts[at].1 += 1;
            }
            if entry.subagent && subagent_parents.contains(&entry.id) {
                nested_subagent_ancestors.extend(entry.parent.clone());
                nested_subagent_ancestors.insert(entry.root.clone());
            }
        }
        Self {
            subagent_ids,
            remote_task_parents,
            nested_subagent_ancestors,
            before,
            counts,
        }
    }

    pub(crate) fn of_shells(shells: &[Shell]) -> Self {
        Self::of(&shells.iter().map(Entry::of).collect::<Vec<_>>())
    }
}

/// The subagents `keep` picks and every subagent above them.
fn subagent_chains(entries: &[Entry], keep: impl Fn(&Entry) -> bool) -> HashSet<String> {
    let by_id: HashMap<&str, &Entry> = entries.iter().map(|e| (e.id.as_str(), e)).collect();
    let mut kept = HashSet::new();
    for entry in entries.iter().filter(|e| e.subagent && keep(e)) {
        let mut current = Some(entry);
        while let Some(entry) = current {
            if !entry.subagent || !kept.insert(entry.id.clone()) {
                break;
            }
            current = entry
                .parent
                .as_deref()
                .and_then(|id| by_id.get(id).copied());
        }
    }
    kept
}

/// The threads above a row the sidebar gives no line of its own.
fn hidden_child_ancestors<'a>(entries: impl Iterator<Item = &'a Entry>) -> HashSet<&'a str> {
    let mut ancestors = HashSet::new();
    for entry in entries.filter(|e| !e.listed) {
        ancestors.extend(entry.parent.as_deref());
        ancestors.insert(entry.root.as_str());
    }
    ancestors
}

fn moved(id: &str) -> bool {
    id.starts_with("thread:import:")
}

/// Which trims the client asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trims {
    pub idle_subagents: bool,
    pub older_settled: bool,
}

impl Trims {
    pub(crate) fn any(self) -> bool {
        self.idle_subagents || self.older_settled
    }

    /// `selectSubscriberThreads`: a superset of the rows the trims keep, so
    /// that threads they drop are never built.
    pub(crate) fn select(self, entries: &[Entry], facts: &Facts) -> Vec<String> {
        let kept = subagent_chains(entries, |e| {
            !self.idle_subagents || e.may_be_live || e.has_remote_tasks
        });
        let ancestors = hidden_child_ancestors(
            entries
                .iter()
                .filter(|e| kept.contains(&e.id) || e.side_chat),
        );
        entries
            .iter()
            .filter(|entry| {
                if entry.subagent {
                    return kept.contains(&entry.id);
                }
                !self.older_settled
                    || !facts.before.is_some_and(|before| entry.older_than(before))
                    || entry.pinned
                    || moved(&entry.id)
                    || entry.snoozed_until.is_some()
                    || entry.may_be_live
                    || entry.has_remote_tasks
                    || ancestors.contains(entry.id.as_str())
                    || facts.nested_subagent_ancestors.contains(&entry.id)
            })
            .map(|entry| entry.id.clone())
            .collect()
    }

    /// The rows that stay, and what the client is told about the older
    /// settled ones.
    pub(crate) fn apply(
        self,
        mut shells: Vec<Shell>,
        facts: &Facts,
        sequence: i64,
        now: i64,
    ) -> (Vec<Shell>, Option<Value>) {
        if self.idle_subagents {
            let entries: Vec<Entry> = shells.iter().map(Entry::of).collect();
            let kept = subagent_chains(&entries, |e| {
                e.may_be_live || facts.remote_task_parents.contains(&e.id)
            });
            shells.retain(|s| !s.lineage().is_subagent() || kept.contains(s.id()));
        }
        if !self.older_settled {
            return (shells, None);
        }
        let before = facts.before.unwrap_or(now);
        let entries: Vec<Entry> = shells.iter().map(Entry::of).collect();
        let ancestors = hidden_child_ancestors(entries.iter());
        let mut keep = entries.iter().map(|entry| {
            !entry.older_than(before)
                || entry.pinned
                // Clients hide the copy a move left behind only while they
                // hold this row.
                || moved(&entry.id)
                || entry.snoozed_until.is_some_and(|until| until > now)
                || entry.may_be_live
                || ancestors.contains(entry.id.as_str())
                || facts.nested_subagent_ancestors.contains(&entry.id)
                || facts.remote_task_parents.contains(&entry.id)
        });
        shells.retain(|_| keep.next() == Some(true));
        let counts: Vec<Value> = facts
            .counts
            .iter()
            .map(|(project, count)| json!({ "projectId": project, "count": count }))
            .collect();
        let before = DateTimeUtc::from_epoch_millis(before).map(|at| at.to_string());
        let older = json!({
            "before": before,
            "asOfSequence": sequence,
            "counts": counts,
        });
        (shells, Some(older))
    }
}
