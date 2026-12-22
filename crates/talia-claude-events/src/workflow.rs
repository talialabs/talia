//! A workflow Claude runs in its own session: a script of phases whose agents
//! each get a thread of their own. What the CLI reports of it
//! (`claudeWorkflowProgress.ts`) and what the adapter makes of that and of the
//! agents' transcript files (`projectClaudeWorkflowMembers`).

use std::collections::{BTreeMap, HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::Value;
use talia_contracts::{
    OrchestrationV2Actor, OrchestrationV2ExecutionNodeKind, OrchestrationV2ExecutionNodeStatus,
    OrchestrationV2SubagentOrigin, OrchestrationV2SubagentStatus, OrchestrationV2SubagentWorkflow,
    OrchestrationV2WorkflowAgent, OrchestrationV2WorkflowAgentState, OrchestrationV2WorkflowPhase,
    OrchestrationV2WorkflowRunHandles,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::AdapterEvent;

use crate::api::{Action, ProcessId, TranscriptCursor};
use crate::items::{Status, Strong, driver, native_ref, non_blank};
use crate::session::ClaudeEvents;
use crate::subagents::{Change, Said, child_thread};
use crate::tools::ToolCall;
use crate::transcript::{self, FLUSH_MS, Metadata, POLL_MS, Reply, Target};
use crate::turn::TurnState;

pub(crate) const TASK_TYPE: &str = "local_workflow";

type Workflow = OrchestrationV2SubagentWorkflow;
type Member = OrchestrationV2WorkflowAgent;
type State = OrchestrationV2WorkflowAgentState;

/// What an agent of a workflow was last shown as.
#[derive(Clone)]
pub(crate) struct Shown {
    status: OrchestrationV2SubagentStatus,
    attempt: u64,
    result: Option<String>,
    label: String,
    prompt: String,
    model: String,
    created_at: Timestamp,
    started_at: Option<Timestamp>,
    completed_at: Option<Timestamp>,
    next_ordinal: u64,
    result_shown: bool,
    transcript: Transcript,
}

/// What was read of an agent's transcript file.
#[derive(Clone, Default)]
struct Transcript {
    agent: Option<String>,
    cursor: TranscriptCursor,
    metadata: Metadata,
    /// The closing reply of an answer reused from an earlier run, and what
    /// of it was shown.
    reply: Option<Reply>,
    said: Option<String>,
    /// The calls that still wait for a result.
    calls: IndexMap<String, ToolCall>,
    text_shown: bool,
    turn_ended: bool,
    /// Reads of the agent while it was settled and the run went on.
    reads: u32,
    /// Read to the end after the run ended.
    done: bool,
}

/// A Stop the user asked for. Older Claude versions report the agents it ended
/// as plain failures, so which had failed before it is the only evidence.
pub(crate) struct Stop {
    failed_before: HashSet<String>,
    requested_at: Timestamp,
    accepted: bool,
}

/// What is kept of workflows between lines.
#[derive(Default)]
pub(crate) struct Workflows {
    stops: HashMap<String, Stop>,
    shown: HashMap<String, Shown>,
    /// The running workflows whose agents' transcripts are read between their
    /// reports, and when next.
    follow: HashMap<String, i64>,
    /// The ended workflows with an agent whose last lines may still be on
    /// their way to its file, and when to look again.
    flush: HashMap<String, i64>,
}

impl Workflows {
    pub fn follow(&mut self, task: &str, now: Timestamp) {
        let due = now.epoch_millis() + POLL_MS;
        self.follow.entry(task.to_owned()).or_insert(due);
    }

    pub fn due(&self) -> Option<i64> {
        self.follow
            .values()
            .chain(self.flush.values())
            .copied()
            .min()
    }

    /// A rejected Stop ends nothing: it counts once Claude took it, or once
    /// the run ended stopped.
    pub fn failed_before_stop(&self, task: &str, ended_stopped: bool) -> Option<&HashSet<String>> {
        self.stops
            .get(task)
            .filter(|stop| stop.accepted || ended_stopped)
            .map(|stop| &stop.failed_before)
    }

    /// A workflow that runs again: an old Stop says nothing about it.
    pub fn forget_stop(&mut self, task: &str) {
        self.stops.remove(task);
    }
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    let text = js::trim(value.get(key)?.as_str()?);
    (!text.is_empty()).then_some(text)
}

/// A whole number that is not negative and that JavaScript holds exactly.
fn count(value: &Value, key: &str) -> Option<u64> {
    let number = value.get(key)?.as_f64()?;
    let safe = number >= 0.0 && number.fract() == 0.0 && number <= 9_007_199_254_740_991.0;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    safe.then_some(number as u64)
}

/// Milliseconds that are a date in JavaScript.
fn millis(value: &Value, key: &str) -> Option<u64> {
    count(value, key).filter(|millis| *millis <= 8_640_000_000_000_000)
}

fn date(millis: u64) -> Option<Timestamp> {
    Timestamp::from_epoch_millis(i64::try_from(millis).ok()?)
}

fn preview<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .filter(|preview| !preview.is_empty())
}

/// `hasClaudeWorkflowSnapshot`.
pub(crate) fn has_snapshot(message: &Value) -> bool {
    message
        .get("workflow_progress")
        .and_then(Value::as_array)
        .is_some_and(|entries| !entries.is_empty())
}

/// `parseClaudeWorkflowRunHandles`: only the launch's own result says where
/// the run keeps its files.
pub(crate) fn run_handles(output: &Value) -> Option<OrchestrationV2WorkflowRunHandles> {
    if text(output, "taskType") != Some(TASK_TYPE) {
        return None;
    }
    let part = |key: &str| text(output, key).and_then(non_blank).map(Some);
    let handles = OrchestrationV2WorkflowRunHandles {
        run_id: part("runId"),
        transcript_dir: part("transcriptDir"),
        script_path: part("scriptPath"),
    };
    let any = handles.run_id.is_some()
        || handles.transcript_dir.is_some()
        || handles.script_path.is_some();
    any.then_some(handles)
}

fn parse_phase(entry: &Value) -> Option<OrchestrationV2WorkflowPhase> {
    Some(OrchestrationV2WorkflowPhase {
        index: count(entry, "index")?,
        title: non_blank(text(entry, "title")?)?,
    })
}

fn parse_member(entry: &Value) -> Option<Member> {
    let index = count(entry, "index")?;
    let label = non_blank(text(entry, "label")?)?;
    let started_at = millis(entry, "startedAt");
    // Claude marks an agent `start` when it is scheduled; it runs once it has a
    // slot, which is when it has a start.
    let state = match text(entry, "state").unwrap_or("") {
        "start" if started_at.is_none() => State::Queued,
        "queued" => State::Queued,
        "done" => State::Completed,
        "error" => State::Failed,
        _ => State::Running,
    };
    let ended = matches!(state, State::Completed | State::Failed);
    let stopped = state == State::Failed && text(entry, "endedWithRun") == Some("stopped");
    let string = |key: &str| text(entry, key).and_then(non_blank).map(Some);
    let number = |key: &str| count(entry, key).map(Some);
    Some(Member {
        index,
        label,
        state,
        // The run's Stop reports `error` too; only this reason tells.
        stopped: stopped.then_some(Some(true)),
        cached: (entry.get("cached") == Some(&Value::Bool(true))).then_some(Some(true)),
        agent_id: string("agentId"),
        child_thread_id: None,
        phase_index: number("phaseIndex"),
        phase_title: string("phaseTitle"),
        model: string("model"),
        attempt: number("attempt"),
        total_tokens: number("tokens"),
        tool_calls: number("toolCalls"),
        duration_ms: number("durationMs"),
        queued_at: millis(entry, "queuedAt").map(Some),
        started_at: started_at.map(Some),
        // The last progress tick is the nearest end Claude reports.
        completed_at: ended
            .then(|| millis(entry, "lastProgressAt"))
            .flatten()
            .map(Some),
        prompt: preview(entry, "promptPreview").map(str::to_owned).map(Some),
        result: preview(entry, "resultPreview").map(str::to_owned).map(Some),
        effort: None,
        speed: None,
    })
}

/// `{ ...under, ...over }`.
fn overlay(under: &Member, over: &Member) -> Member {
    macro_rules! either {
        ($($field:ident),*) => {
            Member {
                index: over.index,
                label: over.label.clone(),
                state: over.state,
                $($field: over.$field.clone().or_else(|| under.$field.clone()),)*
            }
        };
    }
    either!(
        stopped,
        cached,
        agent_id,
        child_thread_id,
        phase_index,
        phase_title,
        model,
        attempt,
        total_tokens,
        tool_calls,
        duration_ms,
        queued_at,
        started_at,
        completed_at,
        prompt,
        result,
        effort,
        speed
    )
}

fn attempt_of(member: &Member) -> Option<u64> {
    member.attempt.flatten()
}

fn attempt_key(member: &Member) -> String {
    format!("{}:{}", member.index, attempt_of(member).unwrap_or(1))
}

/// The attempts that have failed so far.
fn failed_attempts(workflow: &Workflow) -> HashSet<String> {
    workflow
        .agents
        .iter()
        .filter(|member| member.state == State::Failed)
        .map(attempt_key)
        .collect()
}

/// One agent's report over what was known of it.
fn merged(prior: Option<&Member>, member: &Member) -> Option<Member> {
    let attempt = attempt_of(member)
        .or_else(|| prior.and_then(attempt_of))
        .unwrap_or(1);
    let before = prior.map(|prior| attempt_of(prior).unwrap_or(1));
    if before.is_some_and(|before| attempt < before) {
        return None;
    }
    let restarted = before.is_some_and(|before| attempt > before);
    let Some(prior) = prior else {
        return Some(member.clone());
    };
    let ended = matches!(prior.state, State::Completed | State::Failed);
    let regressed = !restarted
        && (ended && member.state != prior.state
            || prior.state == State::Running && member.state == State::Queued);
    let mut next = if regressed {
        overlay(member, prior)
    } else if restarted {
        let kept = Member {
            phase_index: prior.phase_index,
            phase_title: prior.phase_title.clone(),
            // The thread is the agent's, whichever attempt.
            child_thread_id: prior.child_thread_id.clone(),
            ..member.clone()
        };
        overlay(&kept, member)
    } else {
        overlay(prior, member)
    };
    // Claude's own reason counts from the report that carries it.
    let stopped = next.state == State::Failed
        && (member.stopped == Some(Some(true)) || !restarted && prior.stopped == Some(Some(true)));
    next.stopped = stopped.then_some(Some(true));
    Some(next)
}

/// A workflow's report over what was known of it.
pub(crate) struct Report<'a> {
    pub previous: Option<&'a Workflow>,
    pub name: Option<&'a str>,
    pub handles: Option<OrchestrationV2WorkflowRunHandles>,
    /// Set once a Stop took effect.
    pub failed_before_stop: Option<&'a HashSet<String>>,
    pub message: Option<&'a Value>,
}

/// `mergeClaudeWorkflowProgress`; `None` without any sign of a workflow, as
/// progress lines carry no task type and a plain subagent reports usage too.
pub(crate) fn merge(report: Report<'_>) -> Option<Workflow> {
    let previous = report.previous;
    let entries = report
        .message
        .filter(|message| has_snapshot(message))
        .and_then(|message| message.get("workflow_progress"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let of = |kind: &'static str| {
        entries
            .iter()
            .filter(move |entry| text(entry, "type") == Some(kind))
    };
    let phases: Vec<_> = of("workflow_phase").filter_map(parse_phase).collect();
    let members: Vec<_> = of("workflow_agent").filter_map(parse_member).collect();
    if previous.is_none()
        && report.name.is_none()
        && report.handles.is_none()
        && phases.is_empty()
        && members.is_empty()
    {
        return None;
    }
    let mut by_phase: BTreeMap<u64, OrchestrationV2WorkflowPhase> = previous
        .iter()
        .flat_map(|workflow| &workflow.phases)
        .map(|phase| (phase.index, phase.clone()))
        .collect();
    by_phase.extend(phases.into_iter().map(|phase| (phase.index, phase)));
    let mut by_member: BTreeMap<u64, Member> = previous
        .iter()
        .flat_map(|workflow| &workflow.agents)
        .map(|member| (member.index, member.clone()))
        .collect();
    for member in members {
        if let Some(next) = merged(by_member.get(&member.index), &member) {
            by_member.insert(member.index, next);
        }
    }
    // A Stop that took effect ended every attempt first seen failed after it
    // was asked for.
    if let Some(before) = report.failed_before_stop {
        for member in by_member.values_mut() {
            if member.state == State::Failed && !before.contains(&attempt_key(member)) {
                member.stopped = Some(Some(true));
            }
        }
    }
    let handles = match (
        previous.and_then(|it| it.run_handles.clone()),
        report.handles,
    ) {
        (kept, None) => kept,
        (kept, Some(new)) => {
            let old = kept.flatten();
            let part = |of: fn(&OrchestrationV2WorkflowRunHandles) -> &Option<Option<_>>| {
                of(&new)
                    .clone()
                    .or_else(|| old.as_ref().and_then(|it| of(it).clone()))
            };
            Some(Some(OrchestrationV2WorkflowRunHandles {
                run_id: part(|it| &it.run_id),
                transcript_dir: part(|it| &it.transcript_dir),
                script_path: part(|it| &it.script_path),
            }))
        }
    };
    let usage = report.message.and_then(|message| message.get("usage"));
    let total = |key: &str, before: Option<Option<u64>>| {
        usage
            .and_then(|usage| count(usage, key))
            .map(Some)
            .or(before)
    };
    Some(Workflow {
        name: report
            .name
            .and_then(non_blank)
            .map(Some)
            .or_else(|| previous.and_then(|it| it.name.clone())),
        run_handles: handles,
        phases: by_phase.into_values().collect(),
        agents: by_member.into_values().collect(),
        total_tokens: total("total_tokens", previous.and_then(|it| it.total_tokens)),
        tool_calls: total("tool_uses", previous.and_then(|it| it.tool_calls)),
        duration_ms: total("duration_ms", previous.and_then(|it| it.duration_ms)),
    })
}

/// Where the agent `index` of the workflow shown in `coordinator` is kept.
fn member_key(coordinator: &ThreadId, index: u64) -> String {
    format!("{coordinator}:agent:{index}")
}

fn node_status(status: OrchestrationV2SubagentStatus) -> OrchestrationV2ExecutionNodeStatus {
    use OrchestrationV2ExecutionNodeStatus as Node;
    match status {
        OrchestrationV2SubagentStatus::Pending => Node::Pending,
        OrchestrationV2SubagentStatus::Completed => Node::Completed,
        OrchestrationV2SubagentStatus::Failed => Node::Failed,
        OrchestrationV2SubagentStatus::Cancelled => Node::Cancelled,
        OrchestrationV2SubagentStatus::Interrupted => Node::Interrupted,
        _ => Node::Running,
    }
}

/// The workflow's own subagent, as its agents are made from it.
pub(crate) struct Coordinator<'a> {
    /// The task id of the run.
    pub id: &'a str,
    pub task: &'a Subagent,
    /// Its thread, which the agents' threads hang under.
    pub thread: &'a Thread,
    pub root: &'a NodeId,
}

impl ClaudeEvents {
    /// `withWorkflowMemberThreadIds`.
    pub(crate) fn with_member_threads(
        &self,
        mut workflow: Workflow,
        coordinator: &ThreadId,
    ) -> Workflow {
        for member in &mut workflow.agents {
            let thread = derive::subagent_thread(
                &driver(),
                None,
                &member_key(coordinator, member.index),
                |thread| self.config.lookup.is_legacy_subagent_thread(thread),
            );
            member.child_thread_id = Some(Some(thread));
        }
        workflow
    }

    /// `projectClaudeWorkflowMembers`: each agent as a subagent of the
    /// workflow's thread, with a thread of its own and in it what its
    /// transcript holds. The workflow, where the transcripts told more of its
    /// agents.
    pub(crate) fn project_members(
        &mut self,
        coordinator: &Coordinator<'_>,
        workflow: &Workflow,
        running_only: bool,
    ) -> Option<Workflow> {
        let parent = coordinator.thread;
        let folder = workflow
            .run_handles
            .as_ref()
            .and_then(Option::as_ref)
            .and_then(|handles| handles.transcript_dir.as_ref()?.as_ref())
            .map(ToString::to_string);
        let stops = &self.subagents.workflows.stops;
        let stopped_at = stops.get(coordinator.id).map(|stop| stop.requested_at);
        let mut told = workflow.clone();
        let mut flush: Option<i64> = None;
        for (index, member) in workflow.agents.iter().enumerate() {
            let Some(Some(thread)) = member.child_thread_id.clone() else {
                continue;
            };
            let key = member_key(&parent.id, member.index);
            let previous = self.subagents.workflows.shown.get(&key).cloned();
            let now = self.now;
            let whole = coordinator.task.status;
            use OrchestrationV2SubagentStatus as Shows;
            let status = match member.state {
                State::Queued | State::Running if whole != Shows::Running => whole,
                State::Queued => Shows::Pending,
                _ if member.stopped == Some(Some(true)) => Shows::Cancelled,
                State::Running => Shows::Running,
                State::Completed => Shows::Completed,
                State::Failed => Shows::Failed,
            };
            let settled = !matches!(status, Shows::Pending | Shows::Running);
            if running_only && status != Shows::Running {
                continue;
            }
            let label = member.label.to_string();
            let prompt = member.prompt.clone().flatten().unwrap_or(label.clone());
            let model = member.model.clone().flatten().map_or_else(
                || parent.model_selection.model.to_string(),
                |it| it.to_string(),
            );
            let attempt = attempt_of(member)
                .or(previous.as_ref().map(|it| it.attempt))
                .unwrap_or(1);
            let restarted = previous.as_ref().is_some_and(|it| attempt > it.attempt);
            let same = previous.as_ref().filter(|_| !restarted);
            let created_at = previous.as_ref().map_or(now, |it| it.created_at);
            let started_at = if status == Shows::Pending {
                None
            } else if let Some(started) = member.started_at.flatten() {
                date(started)
            } else {
                same.and_then(|it| it.started_at)
                    .or((status == Shows::Running).then_some(now))
            };
            let completed_at = settled.then(|| {
                let reported = member.completed_at.flatten().and_then(date);
                reported
                    .or_else(|| same.and_then(|it| it.completed_at))
                    .unwrap_or(now)
            });
            let result = member.result.clone().flatten();
            let changed = restarted
                || previous.as_ref().is_none_or(|it| {
                    it.status != status
                        || it.started_at != started_at
                        || it.completed_at != completed_at
                        || it.result != result
                        || it.label != label
                        || it.prompt != prompt
                        || it.model != model
                });
            let agent = member.agent_id.clone().flatten().map(|it| it.to_string());
            // A reused answer's transcript is the earlier run's: its lines
            // derive that run's item ids, so only the closing reply is taken.
            let owns = member.cached != Some(Some(true));
            let whole_runs = whole == Shows::Running;
            let located = folder.as_deref().zip(agent.as_deref());
            let read_settled = settled
                && located.is_some()
                && if whole_runs {
                    same.map_or(0, |it| it.transcript.reads) < 3
                } else {
                    restarted || !previous.as_ref().is_some_and(|it| it.transcript.done)
                };
            let read_live = owns && status == Shows::Running && located.is_some();
            if !changed && !read_settled && !read_live {
                continue;
            }
            let node = derive::node_from_provider_item(&driver(), &key);
            let own_root =
                derive::node_from_provider_item(&driver(), &format!("{key}:thread-root"));
            if previous
                .as_ref()
                .is_none_or(|it| it.label != label || it.model != model)
                && let Some(model) = non_blank(&model)
            {
                let selection = ModelSelection {
                    instance_id: parent.provider_instance_id.clone(),
                    model,
                    options: None,
                };
                let made = child_thread(
                    parent,
                    thread.clone(),
                    node.clone(),
                    &label,
                    selection,
                    created_at,
                );
                if let Some(made) = made {
                    self.emit(AdapterEvent::AppThreadCreated {
                        thread: Box::new(made),
                        create_only: false,
                    });
                }
            }
            if previous.as_ref().is_none_or(|it| it.prompt != prompt) {
                let said = Said {
                    native_item: &format!("{key}:prompt"),
                    prompt: true,
                    sender: None,
                    workflow_script: None,
                    text: &prompt,
                    ordinal: 100,
                };
                self.say(&thread, &own_root, said);
            }
            if changed {
                let native = native_ref(&key, Strong);
                let task = Subagent {
                    id: node.clone(),
                    thread_id: parent.id.clone(),
                    run_id: None,
                    parent_node_id: coordinator.root.clone(),
                    origin: OrchestrationV2SubagentOrigin::ProviderNative,
                    created_by: OrchestrationV2Actor::Agent,
                    driver: driver(),
                    provider_instance_id: parent.provider_instance_id.clone(),
                    provider_thread_id: None,
                    child_thread_id: Some(thread.clone()),
                    remote_child: None,
                    remote_result_run_id: None,
                    native_task_ref: Some(native.clone()),
                    prompt: prompt.clone(),
                    title: Some(label.clone()),
                    model: Some(model.clone()),
                    model_selection: None,
                    executed_model: None,
                    completion_wake: None,
                    completion_delivery: None,
                    cancelled_run_id: None,
                    status,
                    parked: None,
                    progress: None,
                    workflow: None,
                    result: result.clone(),
                    started_at,
                    completed_at,
                    updated_at: now,
                    prompt_omitted: None,
                    result_omitted: None,
                };
                let in_parent = Node {
                    id: node,
                    thread_id: parent.id.clone(),
                    run_id: None,
                    parent_node_id: Some(coordinator.root.clone()),
                    root_node_id: coordinator.root.clone(),
                    kind: OrchestrationV2ExecutionNodeKind::Subagent,
                    status: node_status(status),
                    counts_for_run: false,
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: Some(native),
                    runtime_request_id: None,
                    checkpoint_scope_id: None,
                    started_at,
                    completed_at,
                };
                let own = Node {
                    id: own_root.clone(),
                    thread_id: thread.clone(),
                    parent_node_id: None,
                    root_node_id: own_root.clone(),
                    kind: OrchestrationV2ExecutionNodeKind::RootTurn,
                    ..in_parent.clone()
                };
                self.emit(AdapterEvent::NodeUpdated(Box::new(in_parent)));
                self.emit(AdapterEvent::NodeUpdated(Box::new(own)));
                self.emit(AdapterEvent::SubagentUpdated {
                    subagent: Box::new(task),
                    session_scoped: false,
                });
            }
            let mut next_ordinal = previous.as_ref().map_or(100, |it| it.next_ordinal);
            let mut result_shown = same.is_some_and(|it| it.result_shown);
            let mut file = previous
                .as_ref()
                .map(|it| it.transcript.clone())
                .unwrap_or_default();
            if restarted {
                self.end_calls_of(&mut file.calls);
                file.reads = 0;
                file.done = false;
            }
            // A retry may rewrite its transcript past the cursor; reading it
            // from the start repeats only what is shown already.
            if restarted || previous.is_none() || file.agent != agent {
                let calls = std::mem::take(&mut file.calls);
                file = Transcript {
                    calls,
                    agent: agent.clone(),
                    reads: file.reads,
                    done: file.done,
                    text_shown: file.text_shown && !restarted,
                    turn_ended: file.turn_ended && !restarted,
                    ..Transcript::default()
                };
            }
            let mut read = None;
            if (read_settled || read_live)
                && let Some((folder, agent)) = located
            {
                let Transcript {
                    cursor,
                    metadata,
                    reply,
                    calls,
                    text_shown,
                    turn_ended,
                    ..
                } = &mut file;
                read = self.read_transcript(folder, agent, cursor, |events, line| {
                    let Some(line) = line else {
                        *reply = None;
                        return;
                    };
                    transcript::metadata(metadata, &line);
                    if owns {
                        let mut target = Target {
                            thread: &thread,
                            root: &own_root,
                            ordinal: &mut next_ordinal,
                            calls: &mut *calls,
                            stopped_at,
                        };
                        *text_shown |= events.project_line(&mut target, &line);
                    } else {
                        *reply = transcript::reply(reply.take(), &line);
                    }
                    *turn_ended = transcript::ends_turn(&line);
                });
            }
            let was_read = read.is_some();
            let effort = file.metadata.effort.as_deref().and_then(non_blank);
            let speed = file.metadata.speed.as_deref().and_then(non_blank);
            if was_read
                && (effort != member.effort.clone().flatten()
                    || speed != member.speed.clone().flatten())
            {
                // Both are said, the one not known as `null`, as upstream.
                told.agents[index].effort = Some(effort);
                told.agents[index].speed = Some(speed);
            }
            // Claude may still be writing the last lines of an agent that
            // ended. Text before a tool call is not the reply: wait for the
            // end of its turn before the excerpt of the progress stands in.
            let left = completed_at.map_or(0, |done| {
                FLUSH_MS - (now.epoch_millis() - done.epoch_millis())
            });
            let waiting = !whole_runs
                && settled
                && was_read
                && !file.turn_ended
                && !result_shown
                && (result.is_some() || !owns)
                && left > 0;
            if waiting {
                let due = now.epoch_millis() + left;
                flush = Some(flush.map_or(due, |it| it.min(due)));
            }
            if settled {
                self.end_calls_of(&mut file.calls);
                let reply = file
                    .reply
                    .as_ref()
                    .map(|it| it.text.clone())
                    .filter(|text| file.said.as_deref() != Some(text.as_str()));
                let excerpt = result
                    .as_ref()
                    .filter(|_| !file.text_shown && !result_shown)
                    .map(|result| format!("Partial answer from workflow progress:\n\n{result}"));
                let reused = reply.is_some();
                if !waiting && let Some(text) = reply.or(excerpt) {
                    next_ordinal += 1;
                    let said = Said {
                        native_item: &format!("{key}:result:{attempt}"),
                        prompt: false,
                        sender: None,
                        workflow_script: None,
                        text: &text,
                        ordinal: next_ordinal,
                    };
                    self.say(&thread, &own_root, said);
                    if reused {
                        file.text_shown = true;
                        file.said = Some(text);
                    } else {
                        result_shown = true;
                    }
                }
            }
            // A reused reply is final only at its turn's end, so that a block
            // written after this read is still taken.
            file.done |= read_settled
                && read == Some(true)
                && file.text_shown
                && (owns || file.turn_ended)
                && !whole_runs
                && !waiting;
            file.reads += u32::from(read_settled);
            let shown = Shown {
                status,
                attempt,
                result,
                label,
                prompt,
                model,
                created_at,
                started_at,
                completed_at,
                next_ordinal,
                result_shown,
                transcript: file,
            };
            self.subagents.workflows.shown.insert(key, shown);
        }
        if !running_only {
            match flush {
                Some(due) => {
                    let task = coordinator.id.to_owned();
                    self.subagents.workflows.flush.insert(task, due);
                }
                None => {
                    self.subagents.workflows.flush.remove(coordinator.id);
                }
            }
        }
        (told.agents != workflow.agents).then_some(told)
    }

    /// Looks at the agents of the run `task` again.
    fn look_again(&mut self, task: &str, running_only: bool) {
        let Some((subagent, thread, root)) = self.subagents.coordinator(task) else {
            return;
        };
        let Some(Some(workflow)) = &subagent.workflow else {
            return;
        };
        let coordinator = Coordinator {
            id: task,
            task: &subagent,
            thread: &thread,
            root: &root,
        };
        let told = self.project_members(&coordinator, workflow, running_only);
        if let Some(subagent) = told.and_then(|told| self.subagents.told_workflow(task, told)) {
            self.emit(AdapterEvent::SubagentUpdated {
                subagent: Box::new(subagent),
                session_scoped: false,
            });
        }
    }

    /// `followWorkflowMemberTranscripts`, as Claude reports a run's progress
    /// only now and then, and the last look at agents whose files were late.
    pub(crate) fn run_workflow_timers(&mut self) {
        let now = self.now.epoch_millis();
        let due = |timers: &HashMap<String, i64>| {
            let mut due: Vec<_> = timers
                .iter()
                .filter(|(_, at)| **at <= now)
                .map(|(task, _)| task.clone())
                .collect();
            due.sort();
            due
        };
        for task in due(&self.subagents.workflows.flush) {
            self.subagents.workflows.flush.remove(&task);
            self.look_again(&task, false);
        }
        for task in due(&self.subagents.workflows.follow) {
            if self.subagents.running_workflow(&task).is_none() {
                self.subagents.workflows.follow.remove(&task);
                continue;
            }
            self.subagents
                .workflows
                .follow
                .insert(task.clone(), now + POLL_MS);
            self.look_again(&task, true);
        }
    }

    /// `applyWorkflowProgressWithoutTurn`: a workflow goes on reporting while
    /// no turn runs.
    pub(crate) fn workflow_progress_between_turns(&mut self, message: &Value) {
        if !has_snapshot(message) {
            return;
        }
        let Some(id) = message.get("task_id").and_then(Value::as_str) else {
            return;
        };
        let failed_before = self.subagents.workflows.failed_before_stop(id, false);
        let Some((previous, thread)) = self.subagents.running_workflow(id) else {
            return;
        };
        let report = Report {
            previous: Some(previous),
            name: None,
            handles: None,
            failed_before_stop: failed_before,
            message: Some(message),
        };
        let thread = thread.clone();
        let Some(workflow) = merge(report) else {
            return;
        };
        let workflow = self.with_member_threads(workflow, &thread.id);
        let progress = text(message, "description").map(str::to_owned);
        let now = self.now;
        let Some((task, root)) = self.subagents.set_workflow(id, &workflow, progress, now) else {
            return;
        };
        self.emit(AdapterEvent::SubagentUpdated {
            subagent: Box::new(task.clone()),
            session_scoped: false,
        });
        let coordinator = Coordinator {
            id,
            task: &task,
            thread: &thread,
            root: &root,
        };
        let told = self.project_members(&coordinator, &workflow, false);
        if let Some(task) = told.and_then(|told| self.subagents.told_workflow(id, told)) {
            self.emit(AdapterEvent::SubagentUpdated {
                subagent: Box::new(task),
                session_scoped: false,
            });
        }
    }

    /// The end of a turn that did not complete ends the workflows it started.
    pub(crate) fn stop_workflows_of(&mut self, turn: &mut TurnState, status: Status) {
        let run = turn.input().run_id.clone();
        let tasks = self.subagents.workflows_of(&run);
        for task in tasks {
            let live = self.process.as_ref().filter(|live| !live.stopping);
            if let Some(process) = live.map(|live| live.id) {
                self.act(Action::StopTask {
                    process,
                    task_id: task.clone(),
                });
            }
            let status = if status == Status::Failed {
                Status::Failed
            } else {
                Status::Cancelled
            };
            let change = Change {
                only_if_running_in: Some(Some(run.clone())),
                ..Change::new(&task, status)
            };
            self.update_subagent(turn, change);
        }
    }

    /// The user asks to stop a workflow of this thread: the CLI to tell, or
    /// `None` where no such workflow runs.
    pub fn request_workflow_stop(
        &mut self,
        thread: &ThreadId,
        task: &str,
        now: Timestamp,
    ) -> Option<ProcessId> {
        self.now = now;
        let live = self.process.as_ref().filter(|live| !live.stopping)?;
        let id = live.id;
        if live.earlier_subagents.contains(task) {
            return None;
        }
        let (workflow, subagent) = {
            let (workflow, _) = self.subagents.running_workflow(task)?;
            (workflow, self.subagents.thread_shown_in(task)?)
        };
        if subagent != thread {
            return None;
        }
        let stop = Stop {
            failed_before: failed_attempts(workflow),
            requested_at: now,
            accepted: false,
        };
        self.subagents
            .workflows
            .stops
            .entry(task.to_owned())
            .or_insert(stop);
        Some(id)
    }

    /// What the CLI said to a Stop.
    pub fn workflow_stop_answered(&mut self, task: &str, taken: bool) {
        let stops = &mut self.subagents.workflows.stops;
        if taken {
            if let Some(stop) = stops.get_mut(task) {
                stop.accepted = true;
            }
        } else if stops.get(task).is_some_and(|stop| !stop.accepted) {
            stops.remove(task);
        }
    }
}
