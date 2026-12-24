//! A thread's relatives, as the web app's "Lineage" section lists them
//! (`ThreadRelationshipsControl.tsx`, `threadRelationships.ts`), merging a fork back into the thread
//! it came from, and disconnecting the agent's session.
//!
//! A thread's subagents are not listed here: they are followed elsewhere. Neither are side chats,
//! which this app does not have.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::time::Millis;
use crate::wire::{Run, Thread};

/// What a thread of the list is to others.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kin {
    /// The thread it was forked from, or started by.
    pub parent: Option<String>,
    /// It is a fork of its parent, which it can be merged back into.
    pub fork: bool,
    /// It is a subagent of its parent.
    pub agent: bool,
    pub side_chat: bool,
    pub created: Option<Millis>,
    /// Of the run that is at work, or else of the thread.
    pub status: String,
    /// A run of it goes on.
    pub live: bool,
    /// The agent's own thread it talks to now.
    pub provider_thread: Option<String>,
    /// Set for one that an agent of a linked environment delegated.
    pub delegator: Option<Delegator>,
}

/// The thread on a linked environment whose agent delegated this one (`delegatedFrom`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delegator {
    pub environment_id: String,
    pub thread_id: String,
    /// The title it had then.
    pub title: String,
    /// What the link calls its machine, for an app that does not have that one (`linkOrigin`).
    pub label: Option<String>,
}

impl Delegator {
    fn of(thread: &Thread) -> Option<Self> {
        let from = &thread.delegated_from;
        let said = |field: &str| from[field].as_str().map(str::to_owned);
        let origin = thread.link_origin.as_ref();
        Some(Self {
            environment_id: said("environmentId")?,
            thread_id: said("threadId")?,
            title: said("title")?,
            label: origin.map(|origin| origin.label.clone()),
        })
    }
}

impl Kin {
    #[must_use]
    pub fn of(thread: &Thread) -> Self {
        let relation = thread.lineage.relationship_to_parent.as_deref();
        let forked = thread
            .forked_from
            .as_ref()
            .filter(|from| from.kind == "run");
        Self {
            parent: forked
                .map(|from| from.thread_id.clone())
                .or_else(|| thread.lineage.parent_thread_id.clone()),
            fork: relation == Some("fork"),
            agent: relation == Some("subagent"),
            side_chat: thread.lineage.side_chat == Some(true),
            created: crate::time::millis(&thread.created_at),
            status: thread
                .activity_run_status
                .clone()
                .flatten()
                .unwrap_or_else(|| thread.status.clone()),
            live: crate::shell::is_live(thread),
            provider_thread: thread.active_provider_thread_id.clone(),
            delegator: Delegator::of(thread),
        }
    }
}

/// Conversation that one thread hands to another (`contextTransfers`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Transfer {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub source_thread_id: String,
    pub target_thread_id: String,
    pub status: String,
    pub source_provider_instance_id: Option<String>,
    /// Where of the source it was taken.
    pub source_point: serde_json::Value,
    pub resolution: serde_json::Value,
    /// How full the source's context was.
    pub source_token_usage: Option<crate::wire::TokenUsage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    /// The thread this one was forked from.
    ParentThread,
    /// The thread that runs this one as its subagent.
    ParentAgent,
    Fork,
    Transfer,
}

impl Relation {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::ParentThread => "Parent thread",
            Self::ParentAgent => "Parent agent",
            Self::Fork => "Fork",
            Self::Transfer => "Context transfer",
        }
    }

    /// What a press does.
    #[must_use]
    pub fn hint(self) -> &'static str {
        match self {
            Self::ParentThread => "Open parent thread in this chat",
            Self::ParentAgent => "Open parent agent in this chat",
            Self::Fork => "Open fork in this chat",
            Self::Transfer => "Open context transfer in this chat",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relative {
    pub thread: String,
    pub relation: Relation,
    pub status: String,
}

/// The thread a fork merges back into (`resolveMergeBackTargetThreadId`).
#[must_use]
pub fn merge_target(own: &Kin) -> Option<&str> {
    own.parent.as_deref().filter(|_| own.fork)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tie {
    Fork,
    Agent,
    Transfer,
}

struct Edge<'a> {
    source: &'a str,
    target: &'a str,
    tie: Tie,
    status: &'a str,
}

/// The threads `current` is tied to: its parent first, then the one it merges back into, then the
/// newest. `threads` is the list, with `current` in it.
#[must_use]
pub fn relatives<'a>(
    current: &str,
    threads: &[(&'a str, &'a Kin)],
    transfers: &'a [Transfer],
) -> Vec<Relative> {
    let kin = |id: &str| {
        { threads.iter() }
            .find(|(known, _)| *known == id)
            .map(|(_, kin)| *kin)
    };
    let mut edges: Vec<Edge<'a>> = Vec::new();
    for &(id, thread) in threads {
        let Some(parent) = thread.parent.as_deref() else {
            continue;
        };
        edges.push(Edge {
            source: parent,
            target: id,
            tie: if thread.agent { Tie::Agent } else { Tie::Fork },
            status: &thread.status,
        });
    }
    for transfer in transfers {
        // Those of a subagent go with its row, which the web app has from the thread itself.
        if transfer.source_thread_id == transfer.target_thread_id
            || transfer.kind.starts_with("subagent_")
        {
            continue;
        }
        // A fork's stays pending until its first turn starts: the fork is idle, not queued.
        let status = if transfer.kind == "fork" && transfer.status == "pending" {
            "idle"
        } else {
            &transfer.status
        };
        let (source, target) = (&transfer.source_thread_id, &transfer.target_thread_id);
        match edges.iter_mut().find(|edge| {
            edge.tie == Tie::Transfer && edge.source == source && edge.target == target
        }) {
            Some(edge) => edge.status = status,
            None => edges.push(Edge {
                source,
                target,
                tie: Tie::Transfer,
                status,
            }),
        }
    }
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for edge in &edges {
        let other = match (edge.source == current, edge.target == current) {
            (true, _) => edge.target,
            (false, true) => edge.source,
            (false, false) => continue,
        };
        if !seen.insert(other) {
            continue;
        }
        let parent = edge.tie != Tie::Transfer && edge.target == current;
        let relation = match edge.tie {
            Tie::Transfer => Relation::Transfer,
            Tie::Fork if parent => Relation::ParentThread,
            Tie::Agent if parent => Relation::ParentAgent,
            Tie::Fork => Relation::Fork,
            Tie::Agent => continue,
        };
        if !parent && kin(other).is_some_and(|kin| kin.side_chat) {
            continue;
        }
        let status = if edge.tie == Tie::Transfer || other == edge.target {
            edge.status
        } else {
            kin(other).map_or("", |kin| kin.status.as_str())
        };
        rows.push(Relative {
            thread: other.to_owned(),
            relation,
            status: status.to_owned(),
        });
    }
    let target = kin(current).and_then(merge_target);
    // `orderWebThreadLineageRows`.
    rows.sort_by(|left, right| {
        let rank = |row: &Relative| match row.relation {
            Relation::ParentThread | Relation::ParentAgent => 0,
            _ if target == Some(&row.thread) => 1,
            _ => 2,
        };
        let created = |row: &Relative| kin(&row.thread).and_then(|kin| kin.created);
        rank(left)
            .cmp(&rank(right))
            // Newest first, those without a time last.
            .then_with(|| created(right).cmp(&created(left)))
            .then_with(|| left.thread.cmp(&right.thread))
    });
    rows
}

/// A parent agent's title as the card shows it (`formatSubagentDisplayTitle`): without "Subagent:",
/// and a path of an agent as its last name.
#[must_use]
pub fn agent_title(title: &str) -> String {
    let plain = match title.get(..9) {
        Some(start) if start.eq_ignore_ascii_case("subagent:") => title[9..].trim_start(),
        _ => title,
    };
    let name = { plain.strip_prefix("/root/") }
        .map(|path| path.strip_suffix('/').unwrap_or(path))
        .filter(|path| !path.split('/').any(str::is_empty))
        .and_then(|path| path.rsplit('/').next());
    let Some(name) = name else {
        return plain.to_owned();
    };
    let words = name
        .split(|sign: char| sign == '_' || sign.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut signs = word.chars();
            signs.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(signs).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    if words.is_empty() {
        plain.to_owned()
    } else {
        words
    }
}

/// `threadRelationshipStatusLabel`.
#[must_use]
pub fn status_label(status: &str) -> &'static str {
    match status {
        "preparing" | "starting" => "Starting",
        "running" | "in_progress" => "Running",
        "pending" | "queued" => "Queued",
        "waiting" | "blocked" => "Waiting",
        "completed" => "Done",
        "failed" | "error" => "Failed",
        "cancelled" | "interrupted" => "Stopped",
        "rolled_back" => "Reverted",
        "resolved_native" => "Resolved (native)",
        "resolved_portable" => "Resolved (portable)",
        "consumed" => "Consumed",
        "superseded" => "Superseded",
        "idle" => "Idle",
        _ => "Unknown",
    }
}

/// The run a merge back hands over (`resolveLatestMergeBackRun`): the newest one the agent has
/// finished, unless a newer one is at work.
#[must_use]
pub fn merge_run(runs: &[Run]) -> Option<&str> {
    let latest = { runs.iter() }
        .filter(|run| matches!(run.status.as_str(), "waiting" | "completed"))
        // The first of equals, as upstream's `reduce` keeps it.
        .reduce(|latest, run| {
            if run.ordinal > latest.ordinal {
                run
            } else {
                latest
            }
        })?;
    let newer = runs.iter().any(|run| {
        run.ordinal > latest.ordinal
            && matches!(run.status.as_str(), "preparing" | "starting" | "running")
    });
    (!newer).then_some(latest.id.as_str())
}

/// "Merge back" (`mergeThreadBack`).
#[must_use]
pub fn merge_back(command: &str, source: &str, target: &str, run: &str) -> Value {
    json!({
        "type": "thread.merge_back",
        "commandId": command,
        "createdBy": "user",
        "creationSource": "web",
        "sourceThreadId": source,
        "targetThreadId": target,
        "sourcePoint": {"type": "run", "runId": run},
    })
}

/// What an open thread says of its agent's sessions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sessions {
    /// The agent's thread of the run that is at work.
    pub at_work: Option<String>,
    /// The agent's threads: id, the thread of the app, the session.
    pub agents: Vec<(String, Option<String>, Option<String>)>,
    /// The sessions, in the server's order: id and status.
    pub sessions: Vec<(String, String)>,
}

impl Sessions {
    /// Whether "Disconnect agent session" is offered (`canDetachThreadProviderSession`).
    /// `talking_to` is the agent's thread the thread itself names.
    #[must_use]
    pub fn can_detach(&self, thread: &str, talking_to: Option<&str>) -> bool {
        let open = |status: &str| !matches!(status, "stopped" | "error");
        let named = self.at_work.as_deref().or(talking_to);
        let attached = named
            .and_then(|named| self.agents.iter().find(|(id, ..)| id == named))
            .or_else(|| {
                self.agents
                    .iter()
                    .find(|(_, app, session)| app.as_deref() == Some(thread) && session.is_some())
            });
        match attached.and_then(|(.., session)| session.as_deref()) {
            Some(session) => { self.sessions.iter() }
                .find(|(id, _)| id == session)
                .is_some_and(|(_, status)| open(status)),
            None => self.sessions.iter().any(|(_, status)| open(status)),
        }
    }
}

/// "Disconnect agent session", one command for each session (`stopThreadSession`).
#[must_use]
pub fn detach(command: &str, thread: &str, session: &str) -> Value {
    json!({
        "type": "provider-session.detach",
        "commandId": format!("{command}:detach:{session}"),
        "threadId": thread,
        "providerSessionId": session,
        "reason": "client-requested",
    })
}

#[cfg(test)]
mod tests;
