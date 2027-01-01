//! Forking a thread: the requests, and what their answers mean.

pub mod aside;
pub mod lineage;

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::thread::{Item, Kind, Status, ThreadView};

/// What an open thread says of its forks and relatives, beyond its rows. Empty for most threads.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Origins {
    /// The answers and file changes a fork has from another thread, with that thread.
    pub inherited: HashMap<String, String>,
    /// Answers whose agent can neither fork nor be told the conversation.
    pub unforkable: HashSet<String>,
    /// Conversation this thread hands to another, or has from one.
    pub transfers: Vec<lineage::Transfer>,
    /// The run "Merge back" would hand over.
    pub merge_run: Option<String>,
    pub sessions: lineage::Sessions,
    /// The program behind the session of the account that the thread is on.
    pub driver: Option<String>,
    /// Another program can go on with the conversation.
    pub hands_over: bool,
    /// The account whose agent has said that its turns take no message.
    pub takes_none: Option<String>,
}

/// Where a fork starts: after this run of that thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub thread: String,
    pub run: String,
}

/// Whether "Fork from this response" is offered under an answer, and from where
/// (`canForkProjectedAssistantItem`).
#[must_use]
pub fn point(thread: &ThreadView, item: &Item) -> Option<Point> {
    let finished = item.status == Status::Done && matches!(item.kind, Kind::Assistant { .. });
    if !finished || thread.origins.unforkable.contains(&item.id) {
        return None;
    }
    let source = thread.origins.inherited.get(&item.id);
    Some(Point {
        thread: source.unwrap_or(&thread.id).clone(),
        run: item.run.clone()?,
    })
}

/// A new thread that goes on from a run of another (`forkThreadFromRun`).
#[must_use]
pub fn fork(command: &str, from: &Point, target: &str, title: &str) -> Value {
    json!({
        "type": "thread.fork",
        "commandId": command,
        "createdBy": "user",
        "creationSource": "web",
        "sourceThreadId": from.thread,
        "targetThreadId": target,
        "sourcePoint": {"type": "run", "runId": from.run},
        "title": title,
    })
}

/// The agent behind a thread while it runs, of which only what it can do is read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Session {
    pub id: String,
    pub status: String,
    pub capabilities: Option<Capabilities>,
    #[serde(rename = "providerInstanceId")]
    pub provider_instance_id: String,
    pub driver: String,
    #[serde(rename = "lastError")]
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub sessions: SessionCapabilities,
    pub threads: ThreadCapabilities,
    pub identity: Identity,
    pub context: ContextCapabilities,
    pub turns: TurnCapabilities,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionCapabilities {
    pub supports_provider_switching_via_handoff: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnCapabilities {
    /// Not said by a server from before it was asked, which counts as able.
    pub supports_native_resume: Option<bool>,
    pub supports_active_steering: Option<bool>,
    pub supports_interrupt: Option<bool>,
    pub supports_steering_by_interrupt_restart: Option<bool>,
}

impl TurnCapabilities {
    /// A message can go into a turn, or the turn is begun again with it
    /// (`decideSteeringExecution`). What is not said counts as able.
    pub(crate) fn takes_messages(&self) -> bool {
        self.supports_active_steering != Some(false)
            || self.supports_interrupt != Some(false)
                && self.supports_steering_by_interrupt_restart != Some(false)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ThreadCapabilities {
    pub can_fork_thread: bool,
    pub can_fork_from_turn: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Identity {
    /// `strong`, `weak` or `none`.
    pub native_thread_ids: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContextCapabilities {
    pub supports_full_thread_handoff: bool,
}

impl Capabilities {
    /// The agent copies its own conversation, or a new one can be told all of it.
    #[must_use]
    pub fn can_fork(&self) -> bool {
        let natively = self.threads.can_fork_thread
            && self.threads.can_fork_from_turn
            && self.identity.native_thread_ids == "strong";
        natively || self.context.supports_full_thread_handoff
    }
}

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;
    use crate::thread::ThreadFold;

    /// A fork: an answer it has from its source, the marker, and two answers of its own.
    fn forked() -> ThreadFold {
        let row = |visibility: &str, thread: &str, ordinal: i64, item: Value| {
            json!({"position": ordinal, "visibility": visibility, "sourceThreadId": thread,
                "sourceItemId": item["id"], "item": item})
        };
        let answer = |id: &str, agent: &str| {
            json!({"id": id, "type": "assistant_message", "runId": format!("run:{id}"),
                "ordinal": 1, "status": "completed", "text": id, "providerThreadId": agent})
        };
        let marker = json!({"id": "marker", "type": "fork", "runId": null, "ordinal": 0,
            "status": "completed", "source": {"type": "run", "threadId": "source", "runId": "r"},
            "targetThreadId": "fork"});
        let mine = [answer("copies", "a1"), answer("stuck", "a2")];
        let snapshot = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
            "thread": {"id": "fork", "providerInstanceId": "gone"},
            "runs": [], "turnItems": mine,
            "visibleTurnItems": [
                row("inherited", "source", 0, answer("old", "a2")),
                row("synthetic", "source", 1, marker),
                row("local", "fork", 2, mine[0].clone()),
                row("local", "fork", 3, mine[1].clone()),
            ],
            "providerThreads": [
                {"id": "a1", "updatedAt": "", "providerSessionId": "s1"},
                {"id": "a2", "updatedAt": "", "providerSessionId": "s2"},
            ],
            "providerSessions": [
                {"id": "s1", "driver": "codex", "providerInstanceId": "gone",
                 "capabilities": {"context": {"supportsFullThreadHandoff": true}}},
                {"id": "s2", "driver": "grok", "providerInstanceId": "other",
                 "capabilities": {"context": {"supportsFullThreadHandoff": false}}},
            ],
        }});
        let mut fold = ThreadFold::new("fork");
        fold.apply(serde_json::from_value(snapshot).unwrap())
            .unwrap();
        fold
    }

    #[test]
    fn a_fork_starts_where_the_answer_is_from_if_its_agent_can() {
        let mut fold = forked();
        let view = fold.view();
        assert_eq!(view.origins.driver.as_deref(), Some("codex"));
        let from = |view: &ThreadView, id: &str| {
            let item = view.items.iter().find(|item| item.id == id).unwrap();
            point(view, item).map(|point| (point.thread, point.run))
        };
        let inherited = ("source".to_owned(), "run:old".to_owned());
        assert_eq!(from(&view, "old"), Some(inherited));
        let own = ("fork".to_owned(), "run:copies".to_owned());
        assert_eq!(from(&view, "copies"), Some(own));
        assert_eq!(from(&view, "stuck"), None);
        assert_eq!(from(&view, "marker"), None);
        let marker = view.items.iter().find(|item| item.id == "marker").unwrap();
        let expected = Kind::Fork {
            thread: "source".into(),
            from: true,
        };
        assert_eq!(marker.kind, expected);

        // Once its session is gone nothing is known, and the server decides.
        let detached = json!({"kind": "event", "sequence": 2, "event": {
            "type": "provider-session.detached", "payload": {"providerSessionId": "s2"}}});
        fold.apply(serde_json::from_value(detached).unwrap())
            .unwrap();
        assert!(from(&fold.view(), "stuck").is_some());
    }

    #[test]
    fn the_contract_reads_the_fork() {
        let from = Point {
            thread: "thread:a".into(),
            run: "run:thread:a:1".into(),
        };
        let sent = fork("command:1", &from, "thread:b", "Title fork");
        let read: Command = serde_json::from_value(sent).unwrap();
        let Command::ThreadFork(read) = read else {
            panic!("{read:?}");
        };
        assert_eq!(read.source_thread_id.as_str(), "thread:a");
        assert_eq!(read.target_thread_id.as_str(), "thread:b");
    }

    #[test]
    fn an_agent_that_cannot_fork_can_still_be_told_the_conversation() {
        let read = |native: &str, told: bool| {
            let capabilities: Capabilities = serde_json::from_value(json!({
                "threads": {"canForkThread": true, "canForkFromTurn": true},
                "identity": {"nativeThreadIds": native},
                "context": {"supportsFullThreadHandoff": told},
            }))
            .unwrap();
            capabilities.can_fork()
        };
        assert!(read("strong", false));
        assert!(read("weak", true));
        assert!(!read("weak", false));
    }
}
