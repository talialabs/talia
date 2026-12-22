//! The part of a thread that recovery decides about
//! (`getRuntimeRecoveryProjection`, `ProjectionStore.ts:8182-8535`), taken from
//! a complete read, so that the recovery can also run on states it wrote itself.
//! `talia-reads` has the real query.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2ExecutionNodeKind as NodeKind,
    OrchestrationV2ProviderSessionStatus as SessionStatus,
    OrchestrationV2ProviderThreadStatus as ProviderThreadStatus,
    OrchestrationV2RuntimeRequestStatus as RequestStatus,
    OrchestrationV2SubagentOrigin as SubagentOrigin,
    OrchestrationV2SubagentStatus as SubagentStatus,
};
use talia_model::*;
use talia_rules::never_started;

use crate::snapshot::{cases, read, records};

/// For every status type.
trait Open {
    fn is_open(&self) -> bool;
}

impl<T: Serialize> Open for T {
    fn is_open(&self) -> bool {
        let status = json!(self);
        ["pending", "running", "waiting"].contains(&status.as_str().expect("a status"))
    }
}

/// What all turn items have in common.
struct Head {
    id: String,
    run_id: Option<RunId>,
    node_id: Option<NodeId>,
    provider_thread_id: Option<ProviderThreadId>,
    ordinal: u64,
    status: Value,
}

fn head(item: &TurnItem) -> Head {
    let item = json!(item);
    Head {
        id: read(&item["id"]),
        run_id: read(&item["runId"]),
        node_id: read(&item["nodeId"]),
        provider_thread_id: read(&item["providerThreadId"]),
        ordinal: read(&item["ordinal"]),
        status: item["status"].clone(),
    }
}

fn can_run_in_background(item: &TurnItem) -> bool {
    matches!(
        item,
        TurnItem::CommandExecution(_) | TurnItem::DynamicTool(_) | TurnItem::Subagent(_)
    )
}

fn is_live(session: &ProviderSession) -> bool {
    !matches!(
        session.status,
        SessionStatus::Stopped | SessionStatus::Error
    )
}

fn unfinished(run: &Run) -> bool {
    matches!(
        run.status,
        RunStatus::Queued
            | RunStatus::Preparing
            | RunStatus::Starting
            | RunStatus::Running
            | RunStatus::Waiting
    )
}

/// The last ended run of each provider thread that lists background tasks: it
/// is the one that carries their loss, also after a handoff.
fn owners_of_background_work(all: &ThreadRecords) -> HashSet<RunId> {
    let of = |provider_thread: &ProviderThread| {
        let ended = all.runs.iter().filter(|run| {
            run.provider_thread_id.as_ref() == Some(&provider_thread.id)
                && !unfinished(run)
                && run.status != RunStatus::RolledBack
                && !never_started(run)
        });
        let last = ended.max_by_key(|run| {
            let end = run.completed_at;
            (end.is_none(), end, run.ordinal)
        });
        last.map(|run| run.id.clone())
    };
    all.provider_threads
        .iter()
        .filter(|thread| {
            thread.app_thread_id.as_ref() == Some(&all.thread.id)
                && !thread.pending_background_tasks.is_empty()
        })
        .filter_map(of)
        .collect()
}

pub fn narrow(mut all: ThreadRecords) -> ThreadRecords {
    let thread_id = all.thread.id.clone();
    let open_runs: HashSet<RunId> = {
        let open = all.runs.iter().filter(|run| unfinished(run));
        open.map(|run| run.id.clone()).collect()
    };
    let in_open_run = |run_id: Option<&RunId>| run_id.is_some_and(|id| open_runs.contains(id));
    let open_attempts: HashSet<RunAttemptId> = {
        let open = all.attempts.iter().filter(|a| in_open_run(Some(&a.run_id)));
        open.map(|attempt| attempt.id.clone()).collect()
    };

    all.runtime_requests
        .retain(|request| request.status == RequestStatus::Pending);
    let questions = || {
        let user_input = |request: &&RuntimeRequest| json!(request.kind) == "user_input";
        all.runtime_requests.iter().filter(user_input)
    };
    let question_ids: HashSet<_> = questions().map(|request| request.id.clone()).collect();
    let question_nodes: HashSet<_> = questions().map(|request| request.node_id.clone()).collect();

    // Root turns of a native subagent's thread, which has no runs.
    let runless_roots: HashSet<NodeId> = {
        let roots = all.nodes.iter().filter(|node| {
            node.run_id.is_none() && node.kind == NodeKind::RootTurn && node.status.is_open()
        });
        roots.map(|node| node.id.clone()).collect()
    };

    // Every open item counts for the provider threads, not only those kept.
    let all_open: Vec<TurnItem> = {
        let open = all.turn_items.iter().filter(|i| head(i).status.is_open());
        open.cloned().collect()
    };
    let background: Vec<&TurnItem> = {
        let items = all_open.iter();
        items.filter(|item| can_run_in_background(item)).collect()
    };
    let background_runs: HashSet<RunId> =
        background.iter().filter_map(|i| head(i).run_id).collect();
    let background_nodes: HashSet<NodeId> =
        background.iter().filter_map(|i| head(i).node_id).collect();
    let item_subagents: HashSet<&NodeId> = {
        let ids = all_open.iter().filter_map(|item| match item {
            TurnItem::Subagent(task) => Some(&task.subagent_id),
            _ => None,
        });
        ids.collect()
    };

    let owned_nodes: HashSet<NodeId> = all.nodes.iter().map(|node| node.id.clone()).collect();
    let native_provider_threads: HashSet<ProviderThreadId> = {
        let native = all.subagents.iter();
        let native = native.filter(|task| task.origin == SubagentOrigin::ProviderNative);
        native
            .filter_map(|task| task.provider_thread_id.clone())
            .collect()
    };
    let open_natives: HashSet<NodeId> = {
        let native = all
            .subagents
            .iter()
            .filter(|task| task.origin == SubagentOrigin::ProviderNative && task.status.is_open());
        native.map(|task| task.id.clone()).collect()
    };
    let used_by_open_runs: HashSet<ProviderThreadId> = {
        let open = all.runs.iter().filter(|run| unfinished(run));
        open.filter_map(|run| run.provider_thread_id.clone())
            .collect()
    };
    let used_by_open_items: HashSet<ProviderThreadId> = all_open
        .iter()
        .flat_map(|item| {
            let of = head(item);
            let run = all
                .runs
                .iter()
                .find(|run| Some(&run.id) == of.run_id.as_ref());
            [
                of.provider_thread_id,
                run.and_then(|run| run.provider_thread_id.clone()),
            ]
        })
        .flatten()
        .collect();
    let session_of_open_run: HashSet<ProviderSessionId> = {
        let used = all.provider_threads.iter();
        let used = used.filter(|thread| used_by_open_runs.contains(&thread.id));
        used.filter_map(|thread| thread.provider_session_id.clone())
            .collect()
    };

    let owners = owners_of_background_work(&all);
    let latest = {
        let latest = all.runs.iter().max_by_key(|run| run.ordinal);
        latest.map(|run| run.id.clone())
    };
    all.runs.retain(|run| {
        unfinished(run)
            || Some(&run.id) == latest.as_ref()
            || owners.contains(&run.id)
            || background_runs.contains(&run.id)
    });
    all.runs.sort_by_key(|run| run.ordinal);

    all.attempts.retain(|a| open_runs.contains(&a.run_id));
    all.attempts
        .sort_by(|a, b| (&a.run_id, a.attempt_ordinal).cmp(&(&b.run_id, b.attempt_ordinal)));

    all.nodes.retain(|node| {
        node.status.is_open()
            && (runless_roots.contains(&node.id)
                || question_nodes.contains(&node.id)
                || in_open_run(node.run_id.as_ref())
                || background_nodes.contains(&node.id)
                || item_subagents.contains(&node.id)
                || open_natives.contains(&node.id))
    });
    all.nodes
        .sort_by(|a, b| (a.started_at, &a.id).cmp(&(b.started_at, &b.id)));

    all.subagents.retain(|task| {
        let parked = task.status == SubagentStatus::Idle && matches!(task.parked, Some(Some(_)));
        (task.status.is_open() || parked)
            && (task.origin == SubagentOrigin::ProviderNative
                || in_open_run(task.run_id.as_ref())
                || item_subagents.contains(&task.id))
    });
    all.subagents
        .sort_by(|a, b| (a.started_at, &a.id).cmp(&(b.started_at, &b.id)));

    all.provider_sessions.retain(|session| {
        is_live(session)
            || (session.status == SessionStatus::Error && !session.extension_statuses.is_empty())
            || session_of_open_run.contains(&session.id)
    });
    all.provider_sessions
        .sort_by(|a, b| (a.updated_at, &a.id).cmp(&(b.updated_at, &b.id)));

    all.provider_threads.retain(|thread| {
        let owner = thread.owner_node_id.as_ref();
        let of_thread = thread.app_thread_id.as_ref() == Some(&thread_id)
            || owner.is_some_and(|node| owned_nodes.contains(node))
            || native_provider_threads.contains(&thread.id);
        of_thread
            && (thread.status == ProviderThreadStatus::Active
                || !thread.pending_background_tasks.is_empty()
                || used_by_open_runs.contains(&thread.id)
                || used_by_open_items.contains(&thread.id))
    });
    all.provider_threads.sort_by(|a, b| {
        let first = |thread: &ProviderThread| thread.first_run_ordinal.unwrap_or_default();
        (first(a), &a.id).cmp(&(first(b), &b.id))
    });

    all.provider_turns.retain(|turn| {
        turn.status.is_open()
            && match &turn.run_attempt_id {
                Some(attempt) => open_attempts.contains(attempt),
                None => runless_roots.contains(&turn.node_id),
            }
    });
    all.provider_turns.sort_by(|a, b| {
        (&a.provider_thread_id, a.ordinal).cmp(&(&b.provider_thread_id, b.ordinal))
    });

    all.runtime_requests
        .sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));

    all.messages
        .retain(|message| message.streaming && in_open_run(message.run_id.as_ref()));
    all.messages
        .sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));

    all.turn_items = {
        let kept = all_open.iter().filter(|item| {
            let of = head(item);
            in_open_run(of.run_id.as_ref())
                || can_run_in_background(item)
                || matches!(item, TurnItem::UserInputRequest(question)
                    if question_ids.contains(&question.request_id))
                || (of.run_id.is_none() && of.node_id.is_some_and(|n| runless_roots.contains(&n)))
        });
        kept.cloned().collect()
    };
    all.turn_items.sort_by(|a, b| {
        let (a, b) = (head(a), head(b));
        (a.ordinal, &a.id).cmp(&(b.ordinal, &b.id))
    });
    all
}

/// A thread's records with the sessions it has detached from.
fn complete(state: &Value, thread_id: &str) -> ThreadRecords {
    let mut all = records(&state["threads"][thread_id]);
    let detached: Vec<ProviderSession> = read(&state["detached"][thread_id]);
    all.provider_sessions.extend(detached);
    all
}

/// The recorded states of a case, in time order.
fn states(case: &Value) -> Vec<&Value> {
    let states = [
        &case["shutdown"]["before"],
        &case["shutdown"]["between"],
        &case["startup"]["before"],
    ];
    states
        .into_iter()
        .filter(|state| !state.is_null())
        .collect()
}

#[test]
fn finds_the_records_upstream_reads() {
    for (name, case) in cases() {
        for state in states(&case) {
            for (thread_id, expected) in state["recovery"].as_object().expect("threads") {
                let all = complete(state, thread_id);
                let narrow = narrow(all);
                macro_rules! ids {
                    ($list:ident) => {
                        narrow.$list.iter().map(|r| json!(r.id)).collect::<Vec<_>>()
                    };
                }
                let items: Vec<Value> = {
                    let items = narrow.turn_items.iter();
                    items.map(|item| json!(head(item).id)).collect()
                };
                let found = json!({
                    "runs": ids!(runs),
                    "attempts": ids!(attempts),
                    "nodes": ids!(nodes),
                    "subagents": ids!(subagents),
                    "providerSessions": ids!(provider_sessions),
                    "providerThreads": ids!(provider_threads),
                    "providerTurns": ids!(provider_turns),
                    "runtimeRequests": ids!(runtime_requests),
                    "messages": ids!(messages),
                    "turnItems": items,
                });
                assert_eq!(&found, expected, "{name}, {thread_id} at {}", state["now"]);
            }
        }
    }
}
