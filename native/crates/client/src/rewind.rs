//! "Edit from here": the thread goes back to before a message, and the message comes back into the
//! field. It throws away messages and can change files, so everything that decides about it is here,
//! as functions of what the server said (upstream's `session-logic.ts`, `threadCheckpoints.ts`,
//! `useTimelineRewind.ts` and `chatViewSend.ts`).

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::changes::Checkpoint;
use crate::wire::{Attempt, ProviderThread, ProviderTurn, Run};

/// The words of the confirmation.
pub const TITLE: &str = "Edit from here?";
pub const ABOUT: &str = "Rewind chat to before this message. Your prompt and attachments return to \
    the composer. “Revert files too” also undoes your own edits.";
pub const RESTORE: &str = "Revert files too";
pub const ABOUT_REPOSITORIES: &str = "Rewind chat to before this message. Your prompt and \
    attachments return to the composer. “Revert repositories too” also undoes your own edits in \
    this thread’s repository worktrees. Files in the project folder itself stay as they are.";
pub const RESTORE_REPOSITORIES: &str = "Revert repositories too";
pub const KEEP: &str = "Revert and keep changes";

pub const CHANGED: &str = "The thread has changed. Select a message to rewind again.";
pub const TIMED_OUT: &str = "Timed out waiting for the thread to rewind.";
/// For one that was still waiting when its connection was put away.
pub const NO_ANSWER: &str =
    "No answer came for the rewind. The thread may or may not have gone back.";
pub const PREPARING: &str = "Wait for attachments to finish preparing before rewinding.";
pub const NO_ROOM: &str =
    "Make room for this message's attachments in the composer before rewinding.";
pub const UNKNOWN_ATTACHMENT: &str = "This message has an attachment that cannot be restored.";
/// The web app holds these as drafts of their own, which this app does not have.
pub const LOST_CONTEXT: &str =
    "This message carries context that this app cannot put back. Rewind it in the web app.";
/// How long a rewind may take before the app says that it did.
pub const PATIENCE_MS: i64 = 120_000;

/// What the thread says of itself, of which only what a rewind needs is read.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRecord {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub active_provider_thread_id: Option<String>,
    #[serde(default)]
    pub provider_instance_id: String,
    #[serde(default)]
    pub model_selection: Selection,
    #[serde(default)]
    pub history_origin: Option<String>,
    /// Where the thread was forked from.
    #[serde(default)]
    pub forked_from: Option<crate::wire::ForkSource>,
    /// The rewind that was given up, and why.
    #[serde(default)]
    pub rollback_failure: Option<Failure>,
    /// Repositories that a finished rewind left as they were.
    #[serde(default)]
    pub rollback_unrestored: Option<Unrestored>,
    #[serde(default)]
    pub archived_at: Option<String>,
    #[serde(default)]
    pub deleted_at: Option<String>,
    /// What [`crate::guest_share::Share::read`] reads.
    #[serde(default)]
    pub guest_share: Value,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Selection {
    pub instance_id: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Failure {
    pub request_id: String,
    pub message: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Unrestored {
    pub request_id: String,
    pub repositories: Vec<String>,
}

/// Where checkpoints are taken: the thread's folder, or a repository that it tracks.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Scope {
    pub id: String,
    pub repository_path: Option<String>,
    /// The folder it is taken in, and the name a person gave that.
    pub cwd: String,
    pub label: Option<String>,
}

/// One checkpoint, without its files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mark {
    pub id: String,
    pub scope: String,
    pub run: Option<String>,
    /// Which turn of the thread it follows.
    pub turn: Option<u32>,
    pub ordinal_in_scope: u32,
    /// `ready`, `missing`, `error` or `stale`.
    pub status: String,
    pub conversation_only: bool,
}

impl Mark {
    #[must_use]
    pub fn of(checkpoint: &Checkpoint) -> Self {
        Self {
            id: checkpoint.id.clone(),
            scope: checkpoint.scope_id.clone(),
            run: checkpoint.run_id.clone(),
            turn: checkpoint.app_run_ordinal,
            ordinal_in_scope: checkpoint.ordinal_within_scope,
            status: checkpoint.status.clone(),
            conversation_only: checkpoint.conversation_only == Some(true),
        }
    }
}

/// What is known of the thread, as far as a rewind needs it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub thread: ThreadRecord,
    pub scopes: Vec<Scope>,
    pub marks: Vec<Mark>,
    pub agents: Vec<ProviderThread>,
    pub turns: Vec<ProviderTurn>,
    pub attempts: Vec<Attempt>,
    pub runs: Vec<Run>,
    /// A queued run is about to start.
    pub starting: bool,
    /// The messages of the runs that are about to start: neither the queue nor, maybe, a row
    /// shows one for that moment.
    pub starting_messages: Vec<String>,
    /// Where the thread stands in the server's log: what a command there did is shown from its
    /// sequence on.
    pub sequence: i64,
    /// The messages that can be edited, by item: the turn that each goes back to. 0 is the start.
    pub targets: HashMap<String, u32>,
}

/// A message or an answer of this thread that is shown, in the order of the conversation.
#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    pub item: &'a str,
    pub run: &'a str,
    pub by_user: bool,
    /// The message began its turn (`turn_start` or `queued_turn`); one that steered did not.
    pub starts: bool,
}

fn active_agent(facts: &Facts) -> Option<&ProviderThread> {
    let id = facts.thread.active_provider_thread_id.as_deref()?;
    facts.agents.iter().find(|agent| agent.id == id)
}

/// The provider whose ability to rewind counts: the one that has the conversation, else the one
/// that is chosen.
#[must_use]
pub fn instance(facts: &Facts) -> &str {
    active_agent(facts)
        .and_then(|agent| agent.provider_instance_id.as_deref())
        .unwrap_or(&facts.thread.model_selection.instance_id)
}

/// `supportsConversationRollback` of the server's configuration. A provider that is not listed
/// cannot.
#[must_use]
pub fn supported(config: &Value, instance: &str) -> bool {
    let providers = config["providers"].as_array();
    providers.is_some_and(|providers| {
        providers.iter().any(|provider| {
            provider["instanceId"] == instance
                && provider["supportsConversationRollback"] != json!(false)
        })
    })
}

fn is_unsettled(run: &Run) -> bool {
    matches!(
        run.status.as_str(),
        "queued" | "preparing" | "starting" | "running" | "waiting"
    )
}

/// The checkpoint that going back to `turn` restores: the newest of the thread's own folder.
#[must_use]
pub fn mark_for(facts: &Facts, turn: u32) -> Option<&Mark> {
    let repository = |scope: &str| {
        let mut scopes = facts.scopes.iter();
        scopes.any(|it| it.id == scope && it.repository_path.is_some())
    };
    facts.marks.iter().rev().find(|mark| {
        !repository(&mark.scope)
            && mark.status != "stale"
            && (mark.turn == Some(turn)
                || mark.turn.is_none()
                    && mark.ordinal_in_scope == turn
                    && (turn == 0 || mark.conversation_only))
    })
}

/// `deriveAvailableRevertTurnCounts`: whether the start can be gone back to, and the runs that can
/// be. Nothing can without the agent's session, or after another provider was chosen.
fn available(facts: &Facts) -> Option<HashMap<&str, u32>> {
    let agent = active_agent(facts)?;
    agent.provider_session_id.as_ref()?;
    let chosen = &facts.thread.model_selection.instance_id;
    if agent.provider_instance_id.as_ref() != Some(chosen) {
        return None;
    }
    // Made into maps first: a long thread has hundreds of each.
    let captured: HashSet<&str> = { facts.marks.iter() }
        .filter(|mark| mark.turn.is_some() && mark.status != "stale")
        .filter_map(|mark| mark.run.as_deref())
        .collect();
    let mut latest: HashMap<&str, &ProviderTurn> = HashMap::new();
    let mut turns: HashMap<&str, &ProviderTurn> = HashMap::new();
    for turn in &facts.turns {
        turns.insert(&turn.id, turn);
        if let Some(attempt) = &turn.run_attempt_id {
            let known = latest.entry(attempt).or_insert(turn);
            if turn.ordinal > known.ordinal {
                *known = turn;
            }
        }
    }
    let attempts: HashMap<&str, &str> = { facts.attempts.iter() }
        .filter_map(|it| Some((it.id.as_str(), it.provider_turn_id.as_deref()?)))
        .collect();
    let runs = facts.runs.iter().filter_map(|run| {
        let attempt = run.active_attempt_id.as_deref()?;
        if !captured.contains(run.id.as_str()) {
            return None;
        }
        let turn = latest.get(attempt).copied().or_else(|| {
            let id = attempts.get(attempt)?;
            turns.get(id).copied()
        })?;
        // A checkpoint of the files alone cannot restore the agent's conversation.
        let ordinal = u32::try_from(run.ordinal).ok()?;
        (turn.provider_thread_id.as_ref() == Some(&agent.id)).then_some((run.id.as_str(), ordinal))
    });
    Some(runs.collect())
}

/// `deriveRevertTurnCountByUserMessageId`: which messages can be edited, and the turn each goes
/// back to. `more_history`: there are older rows that are not loaded.
#[must_use]
pub fn targets(facts: &Facts, said: &[Said], more_history: bool) -> HashMap<String, u32> {
    let mut targets = HashMap::new();
    let Some(available) = available(facts) else {
        return targets;
    };
    let from_start = !more_history && mark_for(facts, 0).is_some();
    let mut of_run: HashMap<&str, Option<u32>> = HashMap::new();
    let mut previous: Option<&str> = None;
    let unsettled: HashSet<&str> = { facts.runs.iter() }
        .filter(|run| is_unsettled(run))
        .map(|run| run.id.as_str())
        .collect();
    for said in said {
        let target = *of_run.entry(said.run).or_insert_with(|| {
            let target = match previous {
                None => from_start.then_some(0),
                Some(previous) => available.get(previous).copied(),
            };
            previous = Some(said.run);
            target
        });
        if said.by_user
            && said.starts
            && !unsettled.contains(said.run)
            && let Some(target) = target
        {
            targets.insert(said.item.to_owned(), target);
        }
    }
    targets
}

/// What "too" reverts besides the chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restore {
    Files,
    /// The repositories of a task folder, whose own folder has no snapshot.
    Repositories,
}

/// `repositoryRewindCheckpoint`: whether the marks of one repository can take it back to `turn`.
fn rewindable(marks: &[&Mark], turn: u32) -> bool {
    let ready =
        { marks.iter() }.filter(|mark| mark.status == "ready" && mark.ordinal_in_scope >= turn);
    let Some(first) = ready.min_by_key(|mark| mark.ordinal_in_scope) else {
        return false;
    };
    // A later run's own snapshot holds that run's changes, not the state before them.
    if first.ordinal_in_scope != turn && first.run.is_some() {
        return false;
    }
    // A run whose snapshot failed in between may have changed the repository unrecorded.
    !marks.iter().any(|mark| {
        mark.run.is_some()
            && matches!(mark.status.as_str(), "error" | "missing")
            && mark.ordinal_in_scope > turn
            && mark.ordinal_in_scope < first.ordinal_in_scope
    })
}

/// `rewindFileRestore`. The server restores only in a worktree of the thread's own.
/// `project_is_worktree` is what the task folder says of itself, once it has been asked: it is
/// asked only where the folder's own snapshot is missing.
#[must_use]
pub fn file_restore(
    facts: &Facts,
    mark: &Mark,
    worktree: bool,
    project_is_worktree: Option<bool>,
) -> Option<Restore> {
    if !worktree || mark.conversation_only {
        return None;
    }
    if mark.status == "ready" {
        return Some(Restore::Files);
    }
    if mark.status != "missing" || project_is_worktree != Some(false) {
        return None;
    }
    let turn = mark.turn.unwrap_or(0);
    let repositories = facts
        .scopes
        .iter()
        .filter(|scope| scope.repository_path.is_some());
    let can = repositories.into_iter().any(|scope| {
        let marks: Vec<&Mark> = { facts.marks.iter() }
            .filter(|mark| mark.scope == scope.id)
            .collect();
        rewindable(&marks, turn)
    });
    can.then_some(Restore::Repositories)
}

/// What has to hold to begin, and again when the answer to the confirmation arrives.
#[derive(Clone, Copy, Debug)]
pub struct Conditions<'a> {
    pub supported: bool,
    pub connected: bool,
    /// What the server calls its machine.
    pub environment: &'a str,
    /// A turn runs, or a message is on its way, or another rewind is.
    pub busy: bool,
}

/// Why a rewind is not begun, in the web app's words.
#[must_use]
pub fn refusal(conditions: Conditions) -> Option<String> {
    if !conditions.supported {
        Some(
            "This provider does not support reverting conversation history. Start a new thread \
             instead."
                .to_owned(),
        )
    } else if !conditions.connected {
        let environment = conditions.environment;
        Some(format!(
            "Reconnect {environment} before reverting checkpoints."
        ))
    } else if conditions.busy {
        Some("Interrupt the current turn before reverting checkpoints.".to_owned())
    } else {
        None
    }
}

/// The command `checkpoint.rollback`.
#[must_use]
pub fn command(thread: &str, request: &str, mark: &Mark, restore_files: bool) -> Value {
    json!({
        "type": "checkpoint.rollback",
        "commandId": request,
        "threadId": thread,
        "scopeId": mark.scope,
        "checkpointId": mark.id,
        "restoreFiles": restore_files,
    })
}

/// What tells that a rewind that was asked for is done, as it was when it was asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Watch {
    pub request: String,
    turn: u32,
    /// The newest run that has to be rolled back.
    witness: String,
    agent: Option<ProviderThread>,
    agents: Vec<String>,
}

/// None when there is no run that going back to `turn` would discard: the thread has changed.
#[must_use]
pub fn watch(facts: &Facts, request: &str, turn: u32) -> Option<Watch> {
    let over = |run: &&Run| {
        matches!(
            run.status.as_str(),
            "completed" | "interrupted" | "failed" | "cancelled"
        )
    };
    let witness = { facts.runs.iter() }
        .filter(over)
        .filter(|run| run.ordinal > i64::from(turn))
        .max_by_key(|run| run.ordinal)?;
    Some(Watch {
        request: request.to_owned(),
        turn,
        witness: witness.id.clone(),
        agent: active_agent(facts).cloned(),
        agents: facts.agents.iter().map(|agent| agent.id.clone()).collect(),
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Waiting,
    /// With the repositories that keep their changes.
    Done(Vec<String>),
    Failed(String),
}

/// `waitForRevertedMessage`. `accepted`: the server has answered the command.
#[must_use]
pub fn outcome(facts: &Facts, watch: &Watch, accepted: bool) -> Outcome {
    let failure = facts.thread.rollback_failure.as_ref();
    if let Some(failure) = failure.filter(|failure| failure.request_id == watch.request) {
        return Outcome::Failed(failure.message.clone());
    }
    let last = (watch.turn > 0).then_some(watch.turn);
    let initial = watch.agent.as_ref();
    let cut = facts.agents.iter().any(|agent| {
        // Claude begins a session of its own when it goes back to the start.
        let same = initial.is_some_and(|initial| initial.id == agent.id)
            || (watch.turn == 0
                || initial.and_then(|it| it.first_run_ordinal) == Some(watch.turn + 1))
                && agent.owner_node_id.is_none()
                && agent.app_thread_id.as_ref() == Some(&facts.thread.id)
                && agent.provider_instance_id
                    == initial.and_then(|it| it.provider_instance_id.clone())
                && !watch.agents.contains(&agent.id);
        same && agent.last_run_ordinal == last
    });
    let rolled_back =
        { facts.runs.iter() }.any(|run| run.id == watch.witness && run.status == "rolled_back");
    if !(accepted && cut && rolled_back) {
        return Outcome::Waiting;
    }
    let unrestored = facts.thread.rollback_unrestored.as_ref();
    Outcome::Done(
        unrestored
            .filter(|it| it.request_id == watch.request)
            .map(|it| it.repositories.clone())
            .unwrap_or_default(),
    )
}

/// What is said when a finished rewind left repositories as they were.
#[must_use]
pub fn unrestored_warning(repositories: &[String]) -> Option<String> {
    let names = repositories.join(", ");
    let keeps = match repositories.len() {
        0 => return None,
        1 => "it keeps",
        _ => "they keep",
    };
    Some(format!(
        "Some repositories were not rewound. {names} had no snapshot from before these turns, so \
         {keeps} the changes. Check the uncommitted changes there."
    ))
}

/// A picture or file that the message carries and that has to be got before anything is thrown
/// away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carried {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub picture: bool,
}

/// # Errors
/// [`UNKNOWN_ATTACHMENT`] for what cannot be put back.
pub fn carried(attachments: &[Value]) -> Result<Vec<Carried>, &'static str> {
    let one = |stored: &Value| {
        let picture = match stored["type"].as_str() {
            Some("image") => true,
            Some("file") => false,
            _ => return Err(UNKNOWN_ATTACHMENT),
        };
        let text = |key: &str| stored[key].as_str().ok_or(UNKNOWN_ATTACHMENT);
        Ok(Carried {
            id: text("id")?.to_owned(),
            name: text("name")?.to_owned(),
            mime: text("mimeType")?.to_owned(),
            picture,
        })
    };
    attachments.iter().map(one).collect()
}

/// Where the bytes of an attachment can be got (`assets.createUrl`).
#[must_use]
pub fn resource(carried: &Carried) -> Value {
    json!({"resource": {
        "_tag": "attachment",
        "attachmentId": carried.id,
        "fileName": carried.name,
        "mimeType": carried.mime,
    }})
}

/// Whether the message has context that would be gone: a part of a page, a comment on a pull
/// request and the like. Attachments come back as they are, a mention stays as its words, and
/// lines of a diff or of a terminal go back into the field (see [`carried_context`]).
#[must_use]
pub fn loses_context(context: &Value) -> bool {
    let records = context["records"].as_array();
    records.is_some_and(|records| {
        records.iter().any(|record| match record["kind"].as_str() {
            Some("image" | "file" | "thread" | "environment" | "terminal" | "response") => false,
            // This app has nowhere to keep which pull request it is about.
            Some("review-comment") => !record["pullRequest"].is_null(),
            _ => true,
        })
    })
}

/// The records of a message that go back into the field with its words: comments on lines,
/// excerpts of a terminal, and its own pictures and files, which come back with it.
#[must_use]
pub fn carried_context(context: &Value) -> Vec<Value> {
    let records = context["records"].as_array().into_iter().flatten();
    records
        .filter(|record| {
            let kind = record["kind"].as_str();
            let own = matches!(kind, Some("image" | "file"));
            (own || matches!(kind, Some("review-comment" | "terminal" | "response")))
                && record["contextId"].is_string()
        })
        .cloned()
        .collect()
}

pub(crate) const ULTRATHINK: &str = "Ultrathink:\n";
pub(crate) const ATTACHMENTS_ONLY: &str = "[User attached one or more files without additional text. \
    Respond using the conversation context and the attached files.]";
pub(crate) const PLAN_IMPLEMENTATION: &str = "PLEASE IMPLEMENT THIS PLAN:\n";
const CHIP: &str = "](t3-context://v1/";

/// A line's chips, `[label](t3-context://v1/…)`, as their labels, except those of `kept`.
fn without_chips(line: &str, kept: &[Value]) -> String {
    let mut rest = line;
    let mut out = String::new();
    while let Some(at) = rest.find(CHIP) {
        let open = rest[..at].rfind('[');
        let target = at + CHIP.len();
        let close = rest[target..].find([')', ' ']);
        match (open, close) {
            (Some(open), Some(close))
                if rest[target + close..].starts_with(')') && !rest[open + 1..at].contains(']') =>
            {
                let end = target + close + 1;
                let id = rest[target..end - 1].rsplit('/').next();
                if kept.iter().any(|one| one["contextId"].as_str() == id) {
                    out.push_str(&rest[..end]);
                } else {
                    let before = &rest[..open];
                    out.push_str(before.strip_suffix('!').unwrap_or(before));
                    out.push_str(&rest[open + 1..at]);
                }
                rest = &rest[end..];
            }
            _ => {
                out.push_str(&rest[..target]);
                rest = &rest[target..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The text of a sent message as the field can hold it (`recallableComposerPrompt`). Empty for a
/// message that the app wrote itself. The chips of the records of `kept` stay chips.
#[must_use]
pub fn restored_prompt(sent: &str, kept: &[Value]) -> String {
    let text = sent.trim();
    let text = text.strip_prefix(ULTRATHINK).unwrap_or(text);
    let mut fenced = false;
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let fence = line.trim_start();
            if fence.starts_with("```") || fence.starts_with("~~~") {
                fenced = !fenced;
            }
            if fenced {
                line.to_owned()
            } else {
                without_chips(line, kept)
            }
        })
        .collect();
    let text = lines.join("\n");
    let text = text.trim();
    if text == ATTACHMENTS_ONLY || text.starts_with(PLAN_IMPLEMENTATION) {
        return String::new();
    }
    text.to_owned()
}

/// What the field holds after a rewind: what was typed since stays in front.
#[must_use]
pub fn joined(typed: &str, restored: &str) -> String {
    match (typed.is_empty(), restored.is_empty()) {
        (_, true) => typed.to_owned(),
        (true, false) => restored.to_owned(),
        (false, false) => format!("{typed}\n\n{restored}"),
    }
}

#[cfg(test)]
mod tests;
