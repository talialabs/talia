//! Which threads wait for the user because a subagent of theirs, or a side chat, asks
//! (`pendingSubagentRequestsByThread`).

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use crate::thread::agent;
use crate::time::{Millis, millis};
use crate::wire::Thread;

/// What a thread's subagent asks of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asking {
    /// The thread that asks: there it is answered.
    pub thread: String,
    pub title: String,
    /// An approval; else an answer to a question.
    pub approval: bool,
}

/// From the weakest to the strongest. A question only the user can answer keeps its place when the
/// coordinator above it is at work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Request {
    Input,
    OnlyUser,
    Approval,
}

fn request_of(thread: &Thread) -> Option<Request> {
    match thread.pending_runtime_request.as_ref()?.kind.as_str() {
        "auth_refresh" => None,
        "user_input" => Some(Request::Input),
        _ => Some(Request::Approval),
    }
}

fn waits_on_user(thread: &Thread) -> bool {
    let mut tasks = thread.pending_background_tasks.iter();
    tasks.any(|task| task.needs_user_action)
}

fn only_user(thread: &Thread) -> bool {
    let asked = thread.pending_runtime_request.as_ref();
    asked.is_some_and(|request| request.user_only)
}

/// Whether a run of it goes on. Older servers leave the activity run out.
fn is_live(thread: &Thread) -> bool {
    match &thread.activity_run_status {
        Some(activity) => activity.is_some(),
        None => matches!(
            thread.status.as_str(),
            "preparing" | "starting" | "running" | "waiting"
        ),
    }
}

fn is_subagent(thread: &Thread) -> bool {
    thread.lineage.relationship_to_parent.as_deref() == Some("subagent")
}

/// What a subagent asks its parent. Those of the provider's own program ask on the parent itself.
fn request_of_subagent(thread: &Thread) -> Option<Request> {
    if !is_subagent(thread) || thread.creation_source.as_deref() == Some("provider") {
        return None;
    }
    let asked = (is_live(thread) || only_user(thread))
        .then(|| request_of(thread))
        .flatten();
    let request = asked.or_else(|| waits_on_user(thread).then_some(Request::Input))?;
    let only = request == Request::Input && (only_user(thread) || waits_on_user(thread));
    Some(if only { Request::OnlyUser } else { request })
}

/// The server wakes an idle parent for its child's question a little later: until a run that was
/// asked for after the question, or a stop after it, the coordinator is still about to answer.
fn wake_is_pending(parent: &Thread, asked: &str) -> bool {
    let asked = millis(asked);
    let after = |time: &Option<String>| {
        let time = time.as_deref().and_then(millis);
        time.zip(asked).is_some_and(|(time, asked)| time >= asked)
    };
    let stopped = matches!(parent.status.as_str(), "interrupted" | "cancelled")
        && after(&parent.latest_run_completed_at);
    parent.status == "queued" || !(after(&parent.latest_run_requested_at) || stopped)
}

/// By the thread to be marked: the one below it that asks. The strongest request wins, of equals
/// the one that has waited longest.
pub(crate) fn rolled_up(threads: &HashMap<String, Thread>) -> HashMap<String, Asking> {
    let mut found: HashMap<String, (Request, &Thread)> = HashMap::new();
    let mut children: Vec<&Thread> = threads.values().collect();
    children.sort_by_key(|thread| {
        let asked = thread.pending_runtime_request.as_ref();
        (asked.and_then(|one| one.created_at.as_deref()), &thread.id)
    });
    let mut mark = |parent: &str, request: Request, child| {
        let known = found.get(parent);
        if known.is_none_or(|(known, _)| request > *known) {
            found.insert(parent.to_owned(), (request, child));
        }
    };
    for child in children {
        let parent = child.lineage.parent_thread_id.as_deref();
        if child.lineage.side_chat == Some(true) {
            // A side chat asks its user itself, so questions reach the parent as approvals do.
            let asked =
                request_of(child).or_else(|| waits_on_user(child).then_some(Request::Input));
            if let Some((parent, request)) = parent.zip(asked) {
                mark(parent, request, child);
            }
            continue;
        }
        let Some(request) = request_of_subagent(child) else {
            continue;
        };
        let asked = child.pending_runtime_request.as_ref();
        let asked = asked.and_then(|one| one.created_at.as_deref());
        let above = parent.and_then(|id| threads.get(id));
        if request == Request::Input
            && let Some((above, asked)) = above.zip(asked)
            && wake_is_pending(above, asked)
        {
            continue;
        }
        let mut next = parent;
        let mut seen = HashSet::from([child.id.as_str()]);
        while let Some(id) = next.filter(|id| seen.insert(id)) {
            let above = threads.get(id);
            // A coordinator at work can answer a child's question; an idle one needs the user.
            if request == Request::Input && above.is_none_or(is_live) {
                break;
            }
            mark(id, request, child);
            next = above
                .filter(|above| is_subagent(above) || above.lineage.side_chat == Some(true))
                .and_then(|above| above.lineage.parent_thread_id.as_deref());
        }
    }
    let asking = |(request, child): (Request, &Thread)| Asking {
        thread: child.id.clone(),
        title: agent::title(&child.title),
        approval: request == Request::Approval,
    };
    let found = found.into_iter();
    found.map(|(id, one)| (id, asking(one))).collect()
}

/// Of all below a thread that ask, the one that asked last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Newest {
    pub thread: String,
    pub title: String,
    pub at: Option<Millis>,
}

/// By each thread above them, the one below it that asked last (`childThreadInputsAtom`, as the
/// second line of a row and its place among those that need the user read it). It need not be the
/// one that marks the row ([`rolled_up`]): a question that a coordinator at work may still answer
/// counts here.
pub(crate) fn newest(threads: &HashMap<String, Thread>) -> HashMap<String, Newest> {
    let asks = |thread: &Thread| {
        let aside = thread.lineage.side_chat == Some(true)
            && (request_of(thread).is_some() || waits_on_user(thread));
        aside || request_of_subagent(thread).is_some()
    };
    let shown_above =
        |thread: &Thread| is_subagent(thread) || thread.lineage.side_chat == Some(true);
    let asked = |thread: &Thread| {
        let request = thread.pending_runtime_request.as_ref();
        request.and_then(|one| one.created_at.as_deref().and_then(millis))
    };
    let mut children: Vec<_> = { threads.values() }
        .filter(|thread| shown_above(thread) && asks(thread))
        .map(|thread| (asked(thread), thread))
        .collect();
    children.sort_by_key(|(at, thread)| (Reverse(*at), &thread.id));
    let mut found: HashMap<String, Newest> = HashMap::new();
    for (at, child) in children {
        let mut next = child.lineage.parent_thread_id.as_deref();
        let mut seen = HashSet::from([child.id.as_str()]);
        while let Some(id) = next.filter(|id| seen.insert(id)) {
            found.entry(id.to_owned()).or_insert_with(|| Newest {
                thread: child.id.clone(),
                title: if is_subagent(child) {
                    agent::title(&child.title)
                } else {
                    child.title.clone()
                },
                at,
            });
            next = { threads.get(id) }
                .filter(|above| shown_above(above))
                .and_then(|above| above.lineage.parent_thread_id.as_deref());
        }
    }
    found
}

/// By each thread above them: the threads whose approvals are answered in it too, the longest
/// waiting first (`childThreadInputsAtom`, `createChildThreadApprovalsAtom`). Questions are not
/// among them: the web app answers those where they were asked.
pub(crate) fn approving(threads: &HashMap<String, Thread>) -> HashMap<String, Vec<String>> {
    let asks = |thread: &&Thread| {
        let request = if thread.lineage.side_chat == Some(true) {
            request_of(thread)
        } else {
            request_of_subagent(thread)
        };
        request == Some(Request::Approval)
    };
    let mut children: Vec<&Thread> = threads.values().filter(asks).collect();
    children.sort_by_key(|thread| {
        let asked = thread.pending_runtime_request.as_ref();
        (asked.and_then(|one| one.created_at.as_deref()), &thread.id)
    });
    let mut found: HashMap<String, Vec<String>> = HashMap::new();
    for child in children {
        let mut next = child.lineage.parent_thread_id.as_deref();
        let mut seen = HashSet::from([child.id.as_str()]);
        while let Some(id) = next.filter(|id| seen.insert(id)) {
            found
                .entry(id.to_owned())
                .or_default()
                .push(child.id.clone());
            let above = threads.get(id);
            next = above.and_then(|above| above.lineage.parent_thread_id.as_deref());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn thread(id: &str, status: &str, more: Value) -> (String, Thread) {
        let mut value = json!({"id": id, "title": id, "status": status});
        if let (Some(value), Value::Object(more)) = (value.as_object_mut(), more) {
            value.extend(more);
        }
        let thread = serde_json::from_value(value).expect("a thread");
        (id.to_owned(), thread)
    }

    fn child(parent: &str, request: &str) -> Value {
        json!({
            "lineage": {"parentThreadId": parent, "relationshipToParent": "subagent"},
            "pendingRuntimeRequest": {"kind": request, "createdAt": "2026-01-01T10:00:00.000Z"},
        })
    }

    fn marked(threads: impl IntoIterator<Item = (String, Thread)>) -> Vec<(String, String, bool)> {
        let found = rolled_up(&threads.into_iter().collect());
        let mut found: Vec<_> = { found.into_iter() }
            .map(|(id, asking)| (id, asking.thread, asking.approval))
            .collect();
        found.sort();
        found
    }

    fn mark(id: &str, of: &str, approval: bool) -> (String, String, bool) {
        (id.to_owned(), of.to_owned(), approval)
    }

    #[test]
    fn an_approval_is_marked_up_the_whole_chain_and_wins_over_a_question() {
        let found = marked([
            thread("top", "running", json!({})),
            thread(
                "middle",
                "running",
                json!({
                    "lineage": {"parentThreadId": "top", "relationshipToParent": "subagent"},
                }),
            ),
            thread("asks", "running", child("middle", "command_approval")),
            thread("also", "running", child("top", "user_input")),
        ]);
        assert_eq!(
            found,
            [mark("middle", "asks", true), mark("top", "asks", true)]
        );
    }

    #[test]
    fn a_question_waits_for_the_coordinator_until_it_has_had_its_turn() {
        let asks = || thread("asks", "running", child("top", "user_input"));
        // At work, it can answer itself. Idle but not woken yet, it is about to.
        for status in ["running", "completed", "queued"] {
            let top = thread("top", status, json!({}));
            assert_eq!(marked([top, asks()]), [], "{status}");
        }
        let woken = json!({"latestRunRequestedAt": "2026-01-01T10:00:05.000Z"});
        let top = thread("top", "completed", woken);
        assert_eq!(marked([top, asks()]), [mark("top", "asks", false)]);
    }

    #[test]
    fn what_a_finished_subagent_asked_counts_no_more_and_a_side_chat_counts() {
        let done = thread("done", "completed", child("top", "command_approval"));
        // The provider's own subagents ask on the parent's thread, which says so itself.
        let mut native = child("top", "command_approval");
        native["creationSource"] = json!("provider");
        let aside = json!({
            "lineage": {"parentThreadId": "other", "sideChat": true},
            "pendingRuntimeRequest": {"kind": "user_input"},
        });
        let found = marked([
            thread("top", "completed", json!({})),
            done,
            thread("native", "running", native),
            thread("aside", "completed", aside),
        ]);
        assert_eq!(found, [mark("other", "aside", false)]);
    }

    #[test]
    fn approvals_are_answered_in_every_thread_above_and_questions_are_not() {
        let found = approving(
            &[
                thread("top", "completed", json!({})),
                thread(
                    "middle",
                    "running",
                    json!({
                        "lineage": {"parentThreadId": "top", "relationshipToParent": "subagent"},
                    }),
                ),
                thread("deep", "running", child("middle", "command_approval")),
                thread("asks", "running", child("top", "user_input")),
                thread("done", "completed", child("top", "command_approval")),
                thread(
                    "aside",
                    "completed",
                    json!({
                        "lineage": {"parentThreadId": "top", "sideChat": true},
                        "pendingRuntimeRequest":
                            {"kind": "file_change_approval", "createdAt": "2026-01-01T11:00:00.000Z"},
                    }),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let under = |id: &str| found.get(id).cloned().unwrap_or_default();
        assert_eq!(under("top"), ["deep", "aside"]);
        assert_eq!(under("middle"), ["deep"]);
        assert_eq!(found.len(), 2);
    }
}
