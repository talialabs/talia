//! A workflow Claude runs in its own session: a script of phases whose agents
//! each get a thread of their own. What the CLI reports of it
//! (`claudeWorkflowProgress.ts`) and what the adapter makes of that
//! (`projectClaudeWorkflowMembers`, without the agents' transcript files).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;
use talia_contracts::{
    OrchestrationV2Actor, OrchestrationV2ExecutionNodeKind,
    OrchestrationV2ExecutionNodeStatus, OrchestrationV2SubagentOrigin,
    OrchestrationV2SubagentStatus, OrchestrationV2SubagentWorkflow, OrchestrationV2WorkflowAgent,
    OrchestrationV2WorkflowAgentState, OrchestrationV2WorkflowPhase,
    OrchestrationV2WorkflowRunHandles,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::AdapterEvent;

use crate::api::{Action, ProcessId};
use crate::items::{Status, Strong, driver, native_ref, non_blank};
use crate::session::ClaudeEvents;
use crate::subagents::{Change, Said, child_thread};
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
}

/// A Stop the user asked for. Older Claude versions report the agents it ended
/// as plain failures, so which had failed before it is the only evidence.
pub(crate) struct Stop {
    failed_before: HashSet<String>,
    accepted: bool,
}

/// What is kept of workflows between lines.
#[derive(Default)]
pub(crate) struct Workflows {
    stops: HashMap<String, Stop>,
    shown: HashMap<String, Shown>,
}

impl Workflows {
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
        prompt: preview(entry, "promptPreview")
            .map(str::to_owned)
            .map(Some),
        result: preview(entry, "resultPreview")
            .map(str::to_owned)
            .map(Some),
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
        && (member.stopped == Some(Some(true))
            || !restarted && prior.stopped == Some(Some(true)));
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
    let handles = match (previous.and_then(|it| it.run_handles.clone()), report.handles) {
        (kept, None) => kept,
        (kept, Some(new)) => {
            let old = kept.flatten();
            let part = |of: fn(&OrchestrationV2WorkflowRunHandles) -> &Option<Option<_>>| {
                of(&new).clone().or_else(|| old.as_ref().and_then(|it| of(it).clone()))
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
    /// workflow's thread, with a thread of its own.
    pub(crate) fn project_members(&mut self, coordinator: &Coordinator<'_>, workflow: &Workflow) {
        let parent = coordinator.thread;
        for member in &workflow.agents {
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
            let label = member.label.to_string();
            let prompt = member.prompt.clone().flatten().unwrap_or(label.clone());
            let model = member
                .model
                .clone()
                .flatten()
                .map_or_else(|| parent.model_selection.model.to_string(), |it| it.to_string());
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
            if !changed {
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
            let mut next_ordinal = previous.as_ref().map_or(100, |it| it.next_ordinal);
            let mut result_shown = same.is_some_and(|it| it.result_shown);
            // The transcript that has the whole answer is not read; progress
            // carries its beginning.
            if settled
                && !result_shown
                && let Some(result) = &result
            {
                next_ordinal += 1;
                result_shown = true;
                let said = Said {
                    native_item: &format!("{key}:result:{attempt}"),
                    prompt: false,
                    sender: None,
                    workflow_script: None,
                    text: &format!("Partial answer from workflow progress:\n\n{result}"),
                    ordinal: next_ordinal,
                };
                self.say(&thread, &own_root, said);
            }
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
            };
            self.subagents.workflows.shown.insert(key, shown);
        }
    }

    /// `applyWorkflowProgressWithoutTurn`: a workflow goes on reporting while
    /// no turn runs.
    pub(crate) fn workflow_progress_between_turns(&mut self, message: &Value) {
        if !has_snapshot(message) {
            return;
        }
        let Some(task) = message.get("task_id").and_then(Value::as_str) else {
            return;
        };
        let failed_before = self.subagents.workflows.failed_before_stop(task, false);
        let Some((previous, thread)) = self.subagents.running_workflow(task) else {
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
        let Some((task, root)) = self.subagents.set_workflow(task, &workflow, progress, now) else {
            return;
        };
        self.emit(AdapterEvent::SubagentUpdated {
            subagent: Box::new(task.clone()),
            session_scoped: false,
        });
        let coordinator = Coordinator {
            task: &task,
            thread: &thread,
            root: &root,
        };
        self.project_members(&coordinator, &workflow);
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
    pub fn request_workflow_stop(&mut self, thread: &ThreadId, task: &str) -> Option<ProcessId> {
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
