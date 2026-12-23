//! Claude's subagents: each has a node and an item in the turn, and a thread of
//! its own that shows its prompt, its work and its result.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::Value;
use talia_contracts::{
    OrchestrationV2Actor, OrchestrationV2AppThreadForkedFrom,
    OrchestrationV2AppThreadForkedFromNode, OrchestrationV2AppThreadLineage,
    OrchestrationV2AppThreadLineageRelationshipToParent, OrchestrationV2ConversationMessageRole,
    OrchestrationV2CreationSource, OrchestrationV2ExecutionNodeKind, OrchestrationV2SubagentOrigin,
    OrchestrationV2SubagentStatus, OrchestrationV2SubagentWorkflow,
    OrchestrationV2TurnItemSubagentOrigin, OrchestrationV2UserMessageInputIntent,
    OrchestrationV2WorkflowRunHandles, ProviderOptionSelection, ProviderOptionSelectionValue,
    ProviderOptionSelections, lit,
};
use talia_model::*;
use talia_prims::js;
use talia_provider::AdapterEvent;
use unicode_segmentation::UnicodeSegmentation;

use crate::api::ProcessId;
use crate::frames::{self, collapse_whitespace, str_of};
use crate::items::{Common, Status, Strong, driver, item, item_id, native_ref, non_blank};
use crate::present::first_text;
use crate::session::{ClaudeEvents, Process};
use crate::tools::ToolCall;
use crate::transcript::Follows;
use crate::turn::{Frame, TurnState};
use crate::workflow::{self, Coordinator, Workflows};

const PENDING_LAUNCHES: usize = 64;
const PENDING_FRAMES: usize = 256;

/// `ActiveClaudeSubagent`.
#[derive(Clone)]
struct Child {
    task: Subagent,
    root_node: NodeId,
    child_thread: ThreadId,
    /// The thread as it was made, which those of a workflow's agents hang under.
    thread: Option<Arc<Thread>>,
    child_root: NodeId,
    item: TurnItemId,
    item_ordinal: u64,
    turn: ProviderTurnId,
    run_tool_use: Option<String>,
    effort: Option<String>,
    has_thread: bool,
    next_ordinal: u64,
    result_item: String,
    result_ordinal: Option<u64>,
    last_text: Option<String>,
    last_message: Option<String>,
    /// The CLI, or its end, said how it ended (`confirmedOutcome`).
    confirmed: bool,
}

impl Child {
    fn runs(&self) -> bool {
        self.task.status == OrchestrationV2SubagentStatus::Running
    }

    fn ordinal(&mut self) -> u64 {
        self.next_ordinal += 1;
        self.next_ordinal
    }

    /// The closing reply so far: Claude writes the blocks of one message one
    /// at a time.
    fn replied(&mut self, message_id: Option<String>, text: &str) {
        self.last_text = match self.last_text.take() {
            Some(earlier) if message_id.is_some() && message_id == self.last_message => {
                Some(format!("{earlier}\n{text}"))
            }
            _ => Some(text.to_owned()),
        };
        self.last_message = message_id;
    }
}

/// What an `Agent` call asked for, until its task starts.
#[derive(Clone, Default)]
pub(crate) struct Launch {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub owner_tool_use: Option<String>,
}

#[derive(Default)]
pub(crate) struct Subagents {
    by_task: IndexMap<String, Child>,
    by_tool_use: HashMap<String, String>,
    launches: IndexMap<String, Launch>,
    /// Lines of subagents whose start has not come, by the call they name.
    frames: IndexMap<String, Vec<Frame>>,
    /// `context: fork` skills: task id to the call their lines name.
    pub forks: HashMap<String, String>,
    /// Tasks Claude does not wait for (`backgroundedSubagentTaskIds`).
    pub backgrounded: HashSet<String>,
    /// Subagents of subagents: their end wakes their owner, not the main agent.
    pub nested: HashSet<String>,
    /// Their notifications, which come before their last lines.
    pub held_forks: IndexMap<String, Frame>,
    pub workflows: Workflows,
    /// The transcripts of subagents that are read while they run.
    pub follows: Follows,
}

impl Subagents {
    pub fn running(&self) -> impl Iterator<Item = &str> {
        self.by_task
            .iter()
            .filter(|(_, child)| child.runs())
            .map(|(task, _)| task.as_str())
    }

    pub fn is_running(&self, task: &str) -> bool {
        self.by_task.get(task).is_some_and(Child::runs)
    }

    pub fn knows(&self, task: &str) -> bool {
        self.by_task.contains_key(task)
    }

    /// A workflow that runs, and its own thread.
    pub fn running_workflow(
        &self,
        task: &str,
    ) -> Option<(&OrchestrationV2SubagentWorkflow, &Arc<Thread>)> {
        let child = self.by_task.get(task).filter(|child| child.runs())?;
        let workflow = child.task.workflow.as_ref()?.as_ref()?;
        Some((workflow, child.thread.as_ref()?))
    }

    pub fn is_workflow(&self, task: &str) -> bool {
        self.by_task
            .get(task)
            .is_some_and(|child| matches!(child.task.workflow, Some(Some(_))))
    }

    /// The thread a subagent is shown in.
    pub fn thread_shown_in(&self, task: &str) -> Option<&ThreadId> {
        Some(&self.by_task.get(task)?.task.thread_id)
    }

    /// The workflows of a run that go on.
    pub fn workflows_of(&self, run: &RunId) -> Vec<String> {
        self.by_task
            .iter()
            .filter(|(_, child)| {
                child.runs()
                    && matches!(child.task.workflow, Some(Some(_)))
                    && child.task.run_id.as_ref() == Some(run)
            })
            .map(|(task, _)| task.clone())
            .collect()
    }

    /// What a workflow reported between turns: the subagent as it now is, and
    /// the root of its thread.
    /// The workflow run as `task`, as its agents are made from it.
    pub fn coordinator(&self, task: &str) -> Option<(Subagent, Arc<Thread>, NodeId)> {
        let child = self.by_task.get(task)?;
        let thread = Arc::clone(child.thread.as_ref()?);
        Some((child.task.clone(), thread, child.child_root.clone()))
    }

    /// What the agents' transcripts told of them, which is no news of the run.
    pub fn told_workflow(
        &mut self,
        task: &str,
        workflow: OrchestrationV2SubagentWorkflow,
    ) -> Option<Subagent> {
        let child = self.by_task.get_mut(task)?;
        child.task.workflow = Some(Some(workflow));
        Some(child.task.clone())
    }

    pub fn set_workflow(
        &mut self,
        task: &str,
        workflow: &OrchestrationV2SubagentWorkflow,
        progress: Option<String>,
        now: Timestamp,
    ) -> Option<(Subagent, NodeId)> {
        let child = self.by_task.get_mut(task)?;
        child.task.workflow = Some(Some(workflow.clone()));
        if let Some(progress) = progress {
            child.task.progress = Some(Some(progress));
        }
        child.task.updated_at = now;
        Some((child.task.clone(), child.child_root.clone()))
    }

    pub fn task_of_tool_use(&self, tool_use_id: &str) -> Option<&str> {
        self.by_tool_use.get(tool_use_id).map(String::as_str)
    }

    /// Whether the call's subagent runs and Claude waits for it.
    pub fn is_foreground_call(&self, tool_use_id: &str) -> bool {
        self.by_task.iter().any(|(task, child)| {
            child.runs()
                && child.run_tool_use.as_deref() == Some(tool_use_id)
                && !self.backgrounded.contains(task)
        })
    }

    /// `resolveSubagentByToolUseId`.
    pub fn task_of(&self, turn: &TurnState, tool_use_id: &str) -> Option<String> {
        self.by_tool_use
            .get(tool_use_id)
            .or_else(|| turn.subagents_by_tool_use.get(tool_use_id))
            .filter(|task| self.by_task.contains_key(*task))
            .cloned()
    }

    /// Thread, root node and next ordinal of a subagent's thread.
    pub fn child_of(&mut self, task: &str) -> Option<(ThreadId, NodeId, u64)> {
        let child = self.by_task.get_mut(task)?;
        let ordinal = child.ordinal();
        Some((
            child.child_thread.clone(),
            child.child_root.clone(),
            ordinal,
        ))
    }

    /// The thread of `task` and the ordinal of its last item.
    pub fn thread_end(&self, task: &str) -> Option<(ThreadId, NodeId, u64)> {
        let child = self.by_task.get(task)?;
        let (thread, root) = (child.child_thread.clone(), child.child_root.clone());
        Some((thread, root, child.next_ordinal))
    }

    pub fn set_thread_end(&mut self, task: &str, ordinal: u64) {
        if let Some(child) = self.by_task.get_mut(task) {
            child.next_ordinal = ordinal;
        }
    }

    pub fn replied(&mut self, task: &str, message_id: Option<String>, text: &str) {
        if let Some(child) = self.by_task.get_mut(task) {
            child.replied(message_id, text);
        }
    }

    /// Whether the effort of `task` still has to be read from its transcript.
    pub fn lacks_effort(&self, task: &str) -> bool {
        self.by_task.get(task).is_some_and(|child| {
            child.runs()
                && child.effort.is_none()
                && child.task.model_selection.is_some()
                && !matches!(child.task.workflow, Some(Some(_)))
        })
    }

    /// Of a subagent shown in `thread`: when it started, and how it ended where
    /// the CLI has said so.
    pub fn known_end(
        &self,
        thread: &ThreadId,
        task: &str,
    ) -> Option<(Option<Timestamp>, Option<SubagentEnd>)> {
        let child = self.by_task.get(task)?;
        if child.task.thread_id != *thread {
            return None;
        }
        let status = match child.task.status {
            OrchestrationV2SubagentStatus::Completed => Some("completed"),
            OrchestrationV2SubagentStatus::Failed => Some("failed"),
            OrchestrationV2SubagentStatus::Cancelled => Some("cancelled"),
            _ => None,
        };
        let end = status
            .zip(child.task.completed_at)
            .filter(|_| child.confirmed);
        let end = end.map(|(status, completed_at)| SubagentEnd {
            status,
            completed_at,
            result: child.task.result.clone(),
        });
        Some((child.task.started_at, end))
    }

    pub fn thread_of(&self, task: &str) -> Option<ThreadId> {
        Some(self.by_task.get(task)?.child_thread.clone())
    }

    /// A subagent that had ended runs again while no turn does. Gives the call
    /// it ran under; `None` when it was running, or is not known.
    pub fn reopen(
        &mut self,
        task: &str,
        run: Option<&str>,
        now: Timestamp,
    ) -> Option<Option<String>> {
        let child = self.by_task.get_mut(task).filter(|child| !child.runs())?;
        if let Some(run) = run {
            child.result_item = format!("task:{task}:result:{run}");
        }
        child.result_ordinal = None;
        child.task.progress = None;
        child.task.status = OrchestrationV2SubagentStatus::Running;
        child.task.result = None;
        child.task.started_at = Some(now);
        child.task.completed_at = None;
        child.task.updated_at = now;
        Some(child.run_tool_use.clone())
    }

    pub fn title(&self, task: &str) -> Option<&str> {
        self.by_task.get(task)?.task.title.as_deref()
    }

    pub fn last_text(&self, task: &str) -> Option<&str> {
        self.by_task.get(task)?.last_text.as_deref()
    }

    pub fn status(&self, task: &str) -> Option<OrchestrationV2SubagentStatus> {
        Some(self.by_task.get(task)?.task.status)
    }

    pub fn run_of(&self, task: &str) -> Option<Option<RunId>> {
        Some(self.by_task.get(task)?.task.run_id.clone())
    }

    pub fn model(&self, task: &str) -> Option<&str> {
        self.by_task.get(task)?.task.model.as_deref()
    }

    pub fn set_tool_use(&mut self, tool_use_id: &str, task: &str) {
        self.by_tool_use
            .insert(tool_use_id.to_owned(), task.to_owned());
    }

    /// `rememberPendingClaudeSubagentLaunch`.
    pub fn remember(&mut self, tool_use_id: &str, launch: Launch) {
        let known = self.launches.entry(tool_use_id.to_owned()).or_default();
        known.model = launch.model.or(known.model.take());
        known.effort = launch.effort.or(known.effort.take());
        known.owner_tool_use = launch.owner_tool_use.or(known.owner_tool_use.take());
        if self.launches.len() > PENDING_LAUNCHES {
            self.launches.shift_remove_index(0);
        }
    }

    pub fn take_launch(&mut self, tool_use_id: &str) -> Launch {
        self.launches.shift_remove(tool_use_id).unwrap_or_default()
    }

    /// Keeps a line until its subagent starts.
    pub fn hold(&mut self, tool_use_id: &str, frame: Frame) {
        let frames = self.frames.entry(tool_use_id.to_owned()).or_default();
        if frames.len() < PENDING_FRAMES {
            frames.push(frame);
        }
        if self.frames.len() > PENDING_LAUNCHES {
            self.frames.shift_remove_index(0);
        }
    }

    /// `takeReleasableSubagentFrames`: lines that waited for this task.
    pub fn release(&mut self, message: &talia_claude_cli::Message) -> Vec<Frame> {
        let about_task = ["task_started", "task_progress", "task_notification"]
            .iter()
            .any(|subtype| frames::is_system(message, subtype));
        let ids = str_of(&message.raw, "tool_use_id").zip(str_of(&message.raw, "task_id"));
        let Some((tool_use, task)) = ids.filter(|(_, task)| about_task && self.knows(task)) else {
            return Vec::new();
        };
        self.set_tool_use(tool_use, task);
        self.frames.shift_remove(tool_use).unwrap_or_default()
    }
}

/// How a subagent ended, as the CLI said it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentEnd {
    /// `completed`, `failed` or `cancelled`.
    pub status: &'static str,
    pub completed_at: Timestamp,
    pub result: Option<String>,
}

/// What a Stop of one subagent finds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentToStop {
    pub started_at: Option<Timestamp>,
    pub end: Option<SubagentEnd>,
    /// The CLI that runs it, where one still can be told.
    pub process: Option<ProcessId>,
}

impl ClaudeEvents {
    /// The subagent shown in `thread` that `claude` knows as `task`
    /// (`stopSubagent`).
    #[must_use]
    pub fn subagent_to_stop(&self, thread: &ThreadId, task: &str) -> Option<SubagentToStop> {
        let (started_at, end) = self.subagents.known_end(thread, task)?;
        let live = self.process.as_ref().filter(|live| !live.stopping);
        let process = live.filter(|live| !live.earlier_subagents.contains(task));
        Some(SubagentToStop {
            started_at,
            end,
            process: process.map(|live| live.id),
        })
    }
}

/// A change of one subagent (`updateClaudeSubagentNode`'s input).
pub(crate) struct Change<'a> {
    pub task: &'a str,
    pub tool_use: Option<&'a str>,
    pub status: Status,
    pub prompt: Option<String>,
    pub title: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The task of the subagent that started it.
    pub owner: Option<String>,
    pub progress: Option<String>,
    pub result: Option<String>,
    /// `task_started`: only this wakes a subagent that ended.
    pub reopen: bool,
    pub native_run: Option<String>,
    pub only_if_running_in: Option<Option<RunId>>,
    /// The line that reports on a workflow.
    pub workflow_frame: Option<&'a Value>,
    /// The change is the CLI's word, or its end's, of how the subagent ended.
    pub native_outcome: bool,
    pub workflow_name: Option<String>,
    pub run_handles: Option<OrchestrationV2WorkflowRunHandles>,
}

impl<'a> Change<'a> {
    pub fn new(task: &'a str, status: Status) -> Self {
        Self {
            task,
            tool_use: None,
            status,
            prompt: None,
            title: None,
            model: None,
            effort: None,
            owner: None,
            progress: None,
            result: None,
            reopen: false,
            native_run: None,
            only_if_running_in: None,
            workflow_frame: None,
            native_outcome: false,
            workflow_name: None,
            run_handles: None,
        }
    }
}

/// `subagentThreadTitle`.
fn thread_title(parent: &str, title: Option<&str>, prompt: &str, ordinal: usize) -> String {
    let detail = [title.unwrap_or(""), prompt]
        .into_iter()
        .map(js::trim)
        .find(|text| !text.is_empty());
    let Some(detail) = detail else {
        return format!("{parent} subagent {ordinal}");
    };
    if js::utf16_len(detail) <= 72 {
        return detail.to_owned();
    }
    let (mut prefix, mut length) = (String::new(), 0);
    for cluster in detail.graphemes(true) {
        length += js::utf16_len(cluster);
        if length > 69 {
            break;
        }
        prefix.push_str(cluster);
    }
    format!("{prefix}...")
}

/// `makeSubagentChildThread`.
pub(crate) fn child_thread(
    parent: &Thread,
    id: ThreadId,
    node: NodeId,
    title: &str,
    selection: ModelSelection,
    now: Timestamp,
) -> Option<Thread> {
    Some(Thread {
        created_by: OrchestrationV2Actor::Agent,
        creation_source: OrchestrationV2CreationSource::Provider,
        id,
        title: non_blank(title)?,
        title_regeneration: Some(None),
        title_renamed: Some(Some(false)),
        linked_pull_request: Some(None),
        pull_requests: Some(Some(Vec::new())),
        issues: Some(Some(Vec::new())),
        history_origin: Some(None),
        provider_instance_id: selection.instance_id.clone(),
        model_selection: selection,
        active_provider_thread_id: None,
        delegated_from: None,
        handoff: None,
        group: None,
        lineage: OrchestrationV2AppThreadLineage {
            parent_thread_id: Some(parent.id.clone()),
            relationship_to_parent: Some(
                OrchestrationV2AppThreadLineageRelationshipToParent::Subagent,
            ),
            root_thread_id: parent.lineage.root_thread_id.clone(),
            side_chat: None,
            side_chat_context_thread_id: None,
            workflow_step: None,
        },
        forked_from: Some(OrchestrationV2AppThreadForkedFrom::Node(
            OrchestrationV2AppThreadForkedFromNode {
                r#type: lit::Node,
                node_id: node,
            },
        )),
        created_at: now,
        updated_at: now,
        archived_at: None,
        settled_override: None,
        settled_at: None,
        snoozed_until: Some(None),
        snoozed_at: Some(None),
        pinned_at: Some(None),
        pin_order_key: Some(None),
        auto_settle_disabled_at: Some(None),
        guest_share: Some(None),
        last_visited_at: None,
        deleted_at: None,
        ..parent.clone()
    })
}

/// A message in a subagent's thread.
pub(crate) struct Said<'a> {
    pub native_item: &'a str,
    /// What the subagent was asked, not its own words.
    pub prompt: bool,
    /// The thread that wrote the prompt, where one did.
    pub sender: Option<ThreadId>,
    pub workflow_script: Option<bool>,
    pub text: &'a str,
    pub ordinal: u64,
}

impl ClaudeEvents {
    /// `claudeSubagentModelSelection`.
    fn subagent_selection(
        &self,
        turn: &TurnState,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> ModelSelection {
        let own = &turn.input().model_selection;
        let model = model
            .and_then(non_blank)
            .unwrap_or_else(|| own.model.clone());
        let effort =
            effort.filter(|effort| self.config.models.offers_effort(model.as_str(), effort));
        ModelSelection {
            instance_id: own.instance_id.clone(),
            options: effort
                .and_then(non_blank)
                .zip(non_blank("effort"))
                .map(|(value, id)| {
                    ProviderOptionSelections(vec![ProviderOptionSelection {
                        id,
                        value: ProviderOptionSelectionValue::TrimmedNonEmptyString(value),
                    }])
                }),
            model,
        }
    }

    /// `rememberClaudeSubagentLaunch`: what an `Agent` call asks for.
    pub(crate) fn remember_launch(
        &mut self,
        turn: &TurnState,
        tool_use_id: &str,
        input: &Value,
        owner: Option<&str>,
    ) {
        if turn.subagents_by_tool_use.contains_key(tool_use_id) {
            return;
        }
        let model = match first_text(input, &["model"]) {
            Some("inherit") => owner
                .is_none()
                .then(|| turn.input().model_selection.model.as_str().to_owned()),
            requested => requested.map(|model| self.config.models.slug(model)),
        };
        let known = self.subagents.launches.get(tool_use_id);
        let launch = Launch {
            model: model.filter(|_| known.is_none_or(|known| known.model.is_none())),
            effort: first_text(input, &["effort"]).map(str::to_owned),
            owner_tool_use: owner.map(str::to_owned),
        };
        if launch.model.is_some() || launch.effort.is_some() || launch.owner_tool_use.is_some() {
            self.subagents.remember(tool_use_id, launch);
        }
    }

    fn new_child(&self, turn: &mut TurnState, change: &Change<'_>) -> Child {
        let input = turn.input();
        let native = format!("task:{}", change.task);
        let node = |item: &str| derive::node_from_provider_item(&driver(), item);
        let child_thread = derive::subagent_thread(
            &driver(),
            None,
            &format!("{}:{}", input.provider_thread.id, change.task),
            |thread| self.config.lookup.is_legacy_subagent_thread(thread),
        );
        let parent = change
            .owner
            .as_ref()
            .and_then(|owner| self.subagents.by_task.get(owner))
            .map_or_else(|| input.root_node_id.clone(), |owner| owner.task.id.clone());
        let root_node = input.root_node_id.clone();
        let task = Subagent {
            id: node(&native),
            thread_id: input.thread_id.clone(),
            run_id: Some(input.run_id.clone()),
            parent_node_id: parent,
            origin: OrchestrationV2SubagentOrigin::ProviderNative,
            created_by: OrchestrationV2Actor::Agent,
            driver: driver(),
            provider_instance_id: input.model_selection.instance_id.clone(),
            provider_thread_id: None,
            child_thread_id: Some(child_thread.clone()),
            remote_child: None,
            remote_result_run_id: None,
            native_task_ref: Some(native_ref(change.task, Strong)),
            prompt: String::new(),
            title: None,
            model: None,
            model_selection: None,
            executed_model: None,
            completion_wake: None,
            completion_delivery: None,
            cancelled_run_id: None,
            status: OrchestrationV2SubagentStatus::Running,
            parked: None,
            progress: None,
            workflow: None,
            result: None,
            started_at: Some(self.now),
            completed_at: None,
            updated_at: self.now,
            prompt_omitted: None,
            result_omitted: None,
        };
        let item = format!("{native}:subagent");
        Child {
            task,
            root_node,
            child_thread,
            thread: None,
            child_root: node(&format!("{native}:thread-root")),
            item: item_id(&item),
            item_ordinal: turn.ordinal(&item),
            turn: turn.id.clone(),
            run_tool_use: change.tool_use.map(str::to_owned),
            effort: None,
            has_thread: false,
            next_ordinal: 100,
            result_item: format!("{native}:result"),
            result_ordinal: None,
            last_text: None,
            last_message: None,
            confirmed: false,
        }
    }

    /// `recoverResumedClaudeSubagent`: a message to a subagent of an earlier
    /// session names its own call; the files still name the one that started
    /// it.
    pub(crate) fn recover_resumed(
        &mut self,
        turn: &mut TurnState,
        task: &str,
        call: &str,
        title: &str,
    ) {
        if self.find_tool_call(turn, call).is_none()
            || turn.subagent_tasks.contains(task)
            || self.subagents.by_task.contains_key(task)
        {
            return;
        }
        let Some(launch) = self.launch_call(turn, task).filter(|launch| launch != call) else {
            return;
        };
        let mut child = self.new_child(turn, &Change::new(task, Status::Completed));
        child.task.status = OrchestrationV2SubagentStatus::Completed;
        child.task.title = Some(title.to_owned());
        child.task.completed_at = Some(self.now);
        child.run_tool_use = Some(launch.clone());
        self.subagents.set_tool_use(&launch, task);
        self.subagents.by_task.insert(task.to_owned(), child);
    }

    /// Subagents no line of which named a model, once they ended: their
    /// transcripts do (`transcriptModel`).
    pub(crate) fn name_models(&mut self, turn: &mut TurnState) {
        let tasks: Vec<String> = turn.subagent_tasks.iter().cloned().collect();
        for task in tasks {
            let Some(child) = self.subagents.by_task.get(&task) else {
                continue;
            };
            let status = match child.task.status {
                OrchestrationV2SubagentStatus::Completed => Status::Completed,
                OrchestrationV2SubagentStatus::Failed => Status::Failed,
                OrchestrationV2SubagentStatus::Cancelled => Status::Cancelled,
                _ => continue,
            };
            if child.task.model.is_some() {
                continue;
            }
            let Some(model) = self.transcript_model(turn, &task) else {
                continue;
            };
            let change = Change {
                model: Some(self.config.models.slug(&model)),
                ..Change::new(&task, status)
            };
            self.update_subagent(turn, change);
        }
    }

    /// `updateClaudeSubagentNode`, without what it reads from Claude's
    /// transcript files.
    pub(crate) fn update_subagent(&mut self, turn: &mut TurnState, change: Change<'_>) {
        let now = self.now;
        let running = change.status == Status::Running;
        let by_tool_use = change
            .tool_use
            .filter(|_| change.only_if_running_in.is_none())
            .and_then(|tool_use| turn.subagents_by_tool_use.get(tool_use));
        let registered = &self.subagents.by_task;
        let existing = registered
            .get(change.task)
            .or_else(|| registered.get(by_tool_use?))
            .cloned();
        if let Some(run) = &change.only_if_running_in
            && !existing
                .as_ref()
                .is_some_and(|child| child.runs() && child.task.run_id == *run)
        {
            return;
        }
        let was_running = existing.as_ref().is_some_and(Child::runs);
        let reopens = change.reopen && running && existing.is_some() && !was_running;
        if existing.is_none() && !running
            || existing.is_some() && !was_running && running && !reopens
        {
            return;
        }
        let is_new = existing.is_none();
        // A subagent that is sent a message starts again under that call.
        let resumed_by = change.tool_use.filter(|tool_use| {
            change.reopen
                && change.prompt.is_some()
                && existing
                    .as_ref()
                    .is_some_and(|child| child.run_tool_use.as_deref() != Some(*tool_use))
        });
        let moves = change.reopen && running;
        let status: OrchestrationV2SubagentStatus = change.status.into();
        let lifecycle_changed = is_new
            || moves
            || existing
                .as_ref()
                .is_some_and(|child| child.task.status != status);
        let open_calls_end = existing.is_some() && !running;
        let mut child = match existing {
            Some(child) => child,
            None => self.new_child(turn, &change),
        };
        if reopens {
            child.task.progress = None;
            child.task.result = None;
            child.task.started_at = Some(now);
            child.task.completed_at = None;
            child.result_ordinal = None;
            if let Some(run) = &change.native_run {
                child.result_item = format!("task:{}:result:{run}", change.task);
            }
        }
        if change.reopen {
            child.last_text = None;
            child.last_message = None;
        }
        if moves {
            child.task.run_id = Some(turn.input().run_id.clone());
            child.turn = turn.id.clone();
        }
        if let Some(tool_use) = resumed_by {
            child.run_tool_use = Some(tool_use.to_owned());
        }
        child.effort = child.effort.take().or(change.effort);
        // An effort nobody named stays unknown until the transcript says it,
        // which at the latest is when the subagent ends.
        if child.effort.is_none()
            && lifecycle_changed
            && !running
            && !is_new
            && child.task.model_selection.is_some()
            && !matches!(child.task.workflow, Some(Some(_)))
        {
            child.effort = self.transcript_effort(turn, change.task);
        }
        // A Stop is evidence only about the lifecycle it was asked in.
        let cancelled = change.status == Status::Cancelled;
        let workflows = &self.subagents.workflows;
        let merged = workflow::merge(workflow::Report {
            previous: child.task.workflow.as_ref().and_then(Option::as_ref),
            name: change.workflow_name.as_deref(),
            handles: change.run_handles,
            failed_before_stop: (!reopens)
                .then(|| workflows.failed_before_stop(change.task, cancelled))
                .flatten(),
            message: change.workflow_frame,
        });
        let workflow = merged.map(|it| self.with_member_threads(it, &child.child_thread));
        if reopens {
            self.subagents.workflows.forget_stop(change.task);
        }
        if let Some(workflow) = &workflow {
            child.task.workflow = Some(Some(workflow.clone()));
        }
        let task = &mut child.task;
        task.status = status;
        if let Some(prompt) = change.prompt {
            task.prompt = prompt;
        }
        task.title = change.title.or(task.title.take());
        task.model = change.model.or(task.model.take());
        // One that was found again says nothing of how it runs.
        if is_new || task.model_selection.is_some() {
            task.model_selection = Some(Some(self.subagent_selection(
                turn,
                task.model.as_deref(),
                child.effort.as_deref(),
            )));
        }
        if let Some(progress) = change.progress {
            task.progress = Some(Some(progress));
        }
        if let Some(result) = &change.result {
            task.result = Some(result.clone());
        }
        task.completed_at = if running {
            None
        } else {
            task.completed_at.or(Some(now))
        };
        task.updated_at = now;
        if change.native_outcome {
            child.confirmed = true;
        } else if reopens {
            child.confirmed = false;
        }

        if open_calls_end {
            let (ending, kept): (IndexMap<_, _>, IndexMap<_, _>) =
                std::mem::take(&mut self.subagent_calls)
                    .into_iter()
                    .partition(|(_, call): &(String, ToolCall)| {
                        call.thread_id == child.child_thread
                    });
            self.subagent_calls = kept;
            let status = if change.status == Status::Cancelled {
                Status::Interrupted
            } else {
                Status::Failed
            };
            self.end_tool_calls(turn, ending.into_values().collect(), status);
        }
        turn.subagent_tasks.insert(change.task.to_owned());
        if let Some(tool_use) = change.tool_use {
            turn.subagents_by_tool_use
                .insert(tool_use.to_owned(), change.task.to_owned());
            self.subagents.set_tool_use(tool_use, change.task);
        }
        if !child.has_thread {
            child.has_thread = true;
            let parent = &turn.input().app_thread;
            let title = match child.task.workflow.as_ref().and_then(Option::as_ref) {
                Some(workflow) => {
                    let name = workflow.name.as_ref().and_then(Option::as_deref);
                    let title = name.or(child.task.title.as_deref()).unwrap_or("Untitled");
                    format!("Workflow · {title}")
                }
                None => thread_title(
                    parent.title.as_str(),
                    child.task.title.as_deref(),
                    &child.task.prompt,
                    turn.subagent_tasks.len(),
                ),
            };
            let selection = child.task.model_selection.clone().flatten();
            let thread = child_thread(
                parent,
                child.child_thread.clone(),
                child.task.id.clone(),
                &title,
                selection.unwrap_or_else(|| turn.input().model_selection.clone()),
                now,
            );
            child.thread = thread.clone().map(Arc::new);
            if let Some(thread) = thread {
                self.emit(AdapterEvent::AppThreadCreated {
                    thread: Box::new(thread),
                    // The thread may exist already: it was made before a restart.
                    create_only: !is_new,
                });
            }
        }
        if lifecycle_changed {
            let node = self.subagent_node(turn, &child, false);
            self.emit(AdapterEvent::NodeUpdated(Box::new(node)));
        }
        // First the subagent, so that a resumed run can take over its thread.
        self.emit(AdapterEvent::SubagentUpdated {
            subagent: Box::new(child.task.clone()),
            session_scoped: false,
        });
        if lifecycle_changed {
            let node = self.subagent_node(turn, &child, true);
            self.emit(AdapterEvent::NodeUpdated(Box::new(node)));
        }
        let prompt_item = match (is_new, resumed_by) {
            (true, _) => Some(format!("task:{}:prompt", change.task)),
            (false, Some(tool_use)) => Some(format!("task:{}:prompt:{tool_use}", change.task)),
            (false, None) => None,
        };
        if let Some(prompt_item) = prompt_item {
            let ordinal = if is_new { 100 } else { child.ordinal() };
            let prompt = Said {
                native_item: &prompt_item,
                prompt: true,
                sender: Some(turn.input().thread_id.clone()),
                workflow_script: is_new.then_some(child.task.workflow.is_some()),
                text: &child.task.prompt,
                ordinal,
            };
            self.say(&child.child_thread, &child.child_root, prompt);
        }
        if let (Some(workflow), Some(thread)) = (&workflow, &child.thread) {
            let coordinator = Coordinator {
                id: change.task,
                task: &child.task,
                thread,
                root: &child.child_root,
            };
            if let Some(told) = self.project_members(&coordinator, workflow, false) {
                child.task.workflow = Some(Some(told));
                self.emit(AdapterEvent::SubagentUpdated {
                    subagent: Box::new(child.task.clone()),
                    session_scoped: false,
                });
            }
            if child.runs() {
                self.subagents.workflows.follow(change.task, self.now);
            }
        }
        self.emit_subagent_item(turn, &child);

        let shown = change.status == Status::Completed
            && change.result.as_ref().is_some_and(|result| {
                collapse_whitespace(child.last_text.as_deref().unwrap_or(""))
                    == collapse_whitespace(result)
            });
        if let Some(result) = change
            .result
            .filter(|result| !running && !shown && !js::trim(result).is_empty())
        {
            let ordinal = child.result_ordinal.unwrap_or_else(|| child.ordinal());
            child.result_ordinal = Some(ordinal);
            let said = Said {
                native_item: &child.result_item,
                prompt: false,
                sender: None,
                workflow_script: None,
                text: &result,
                ordinal,
            };
            self.say(&child.child_thread, &child.child_root, said);
        }
        self.subagents.by_task.insert(change.task.to_owned(), child);
    }

    /// The node of a subagent in the turn, or the root of its own thread.
    fn subagent_node(&self, turn: &TurnState, child: &Child, own_thread: bool) -> Node {
        let task = &child.task;
        let (id, root) = if own_thread {
            (child.child_root.clone(), child.child_root.clone())
        } else {
            (task.id.clone(), child.root_node.clone())
        };
        let in_turn = !own_thread;
        Node {
            id,
            thread_id: if own_thread {
                child.child_thread.clone()
            } else {
                task.thread_id.clone()
            },
            run_id: task.run_id.clone().filter(|_| in_turn),
            parent_node_id: in_turn.then(|| task.parent_node_id.clone()),
            root_node_id: root,
            kind: if own_thread {
                OrchestrationV2ExecutionNodeKind::RootTurn
            } else {
                OrchestrationV2ExecutionNodeKind::Subagent
            },
            status: status_of(task.status).into(),
            counts_for_run: false,
            provider_thread_id: in_turn.then(|| turn.input().provider_thread.id.clone()),
            provider_turn_id: in_turn.then(|| turn.id.clone()),
            native_item_ref: task.native_task_ref.clone(),
            runtime_request_id: None,
            checkpoint_scope_id: None,
            started_at: task.started_at,
            completed_at: task.completed_at,
        }
    }

    fn emit_subagent_item(&mut self, turn: &TurnState, child: &Child) {
        let task = &child.task;
        let common = Common {
            id: child.item.clone(),
            thread_id: task.thread_id.clone(),
            run_id: task.run_id.clone(),
            node_id: Some(task.id.clone()),
            provider_thread_id: Some(turn.input().provider_thread.id.clone()),
            provider_turn_id: Some(child.turn.clone()),
            native: task.native_task_ref.clone(),
            ordinal: child.item_ordinal,
            status: status_of(task.status),
            title: task.title.clone(),
            started_at: task.started_at,
            completed_at: task.completed_at,
            updated_at: task.updated_at,
            non_execution: None,
            icon: None,
            source: None,
        };
        self.emit_item(item!(Subagent, OrchestrationV2TurnItemSubagent, common, {
            subagent_id: task.id.clone(),
            origin: OrchestrationV2TurnItemSubagentOrigin::ProviderNative,
            driver: task.driver.clone(),
            provider_instance_id: task.provider_instance_id.clone(),
            child_thread_id: task.child_thread_id.clone(),
            remote_child: None,
            prompt: task.prompt.clone(),
            progress: task.progress.clone(),
            result: task.result.clone(),
            prompt_omitted: None,
            result_omitted: None,
        }));
    }

    fn in_child(
        &self,
        thread: &ThreadId,
        root: &NodeId,
        native_item: &str,
        ordinal: u64,
    ) -> Common {
        Common {
            id: item_id(native_item),
            thread_id: thread.clone(),
            run_id: None,
            node_id: Some(root.clone()),
            provider_thread_id: None,
            provider_turn_id: None,
            native: Some(native_ref(native_item, Strong)),
            ordinal,
            status: Status::Completed,
            title: None,
            started_at: Some(self.now),
            completed_at: Some(self.now),
            updated_at: self.now,
            non_execution: None,
            icon: None,
            source: None,
        }
    }

    /// `emitSubagentConversationMessage`.
    pub(crate) fn say(&mut self, thread: &ThreadId, root: &NodeId, said: Said<'_>) {
        let message_id = derive::message_from_provider_item(&driver(), said.native_item);
        let common = self.in_child(thread, root, said.native_item, said.ordinal);
        let is_prompt = said.prompt;
        let sender = said.sender.map(Some);
        let workflow_script = said.workflow_script.map(Some);
        let text = said.text.to_owned();
        self.emit(AdapterEvent::MessageUpdated(Box::new(Message {
            notification: None,
            created_by: OrchestrationV2Actor::Agent,
            creation_source: OrchestrationV2CreationSource::Provider,
            scheduled_task_id: None,
            follows_thread_selection: None,
            sender_thread_id: sender.clone(),
            linked_sender: None,
            idle_compaction: None,
            retry_of_run_id: None,
            workflow_script,
            id: message_id.clone(),
            thread_id: thread.clone(),
            run_id: None,
            node_id: Some(root.clone()),
            role: if is_prompt {
                OrchestrationV2ConversationMessageRole::User
            } else {
                OrchestrationV2ConversationMessageRole::Assistant
            },
            text: text.clone(),
            context: None,
            attachments: Vec::new(),
            media_sizes: None,
            streaming: false,
            created_at: self.now,
            updated_at: self.now,
            delegated_completion: None,
        })));
        let item = if is_prompt {
            item!(UserMessage, OrchestrationV2TurnItemUserMessage, common, {
                created_by: OrchestrationV2Actor::Agent,
                creation_source: OrchestrationV2CreationSource::Provider,
                message_id: message_id,
                scheduled_task_id: None,
                sender_thread_id: sender,
                linked_sender: None,
                idle_compaction: None,
                retry_of_run_id: None,
                workflow_script: workflow_script,
                fresh_context: None,
                input_intent: OrchestrationV2UserMessageInputIntent::TurnStart,
                text: text,
                text_omitted: None,
                context: None,
                attachments: Vec::new(),
                model_switch: None,
            })
        } else {
            item!(AssistantMessage, OrchestrationV2TurnItemAssistantMessage, common, {
                phase: None,
                delivery: None,
                message_id: message_id,
                text: text,
                text_omitted: None,
                attachments: None,
                media_sizes: None,
                streaming: false,
            })
        };
        self.emit_item(item);
    }

    /// `emitSubagentThinking`.
    pub(crate) fn think(
        &mut self,
        thread: &ThreadId,
        root: &NodeId,
        native_item: &str,
        ordinal: u64,
        text: String,
    ) {
        let common = Common {
            title: Some("Thinking".to_owned()),
            ..self.in_child(thread, root, native_item, ordinal)
        };
        self.emit_item(item!(Reasoning, OrchestrationV2TurnItemReasoning, common, {
            text: text,
            text_omitted: None,
            streaming: false,
        }));
    }

    /// Thinking and text of a subagent's whole message.
    pub(crate) fn subagent_message(
        &mut self,
        turn: &TurnState,
        parent: &str,
        message: &talia_claude_cli::Message,
    ) {
        let Some(task) = self.subagents.task_of(turn, parent) else {
            return;
        };
        let uuid = message.uuid().unwrap_or("");
        let thinking = frames::blocks(message)
            .iter()
            .filter(|block| str_of(block, "type") == Some("thinking"))
            .filter_map(|block| str_of(block, "thinking"))
            .filter(|text| !js::trim(text).is_empty());
        for (index, text) in thinking.enumerate() {
            let Some((thread, root, ordinal)) = self.subagents.child_of(&task) else {
                return;
            };
            let native_item = format!("{uuid}:thinking:{index}");
            self.think(&thread, &root, &native_item, ordinal, text.to_owned());
        }
        let text = frames::text_of(frames::content(message));
        if text.is_empty() {
            return;
        }
        let Some(child) = self.subagents.by_task.get_mut(&task) else {
            return;
        };
        let message_id = frames::api_message(message, "id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        child.replied(message_id, &text);
        let (thread, root, ordinal) = (
            child.child_thread.clone(),
            child.child_root.clone(),
            child.ordinal(),
        );
        let said = Said {
            native_item: uuid,
            prompt: false,
            sender: None,
            workflow_script: None,
            text: &text,
            ordinal,
        };
        self.say(&thread, &root, said);
    }

    /// Threads of subagents that run on after this turn.
    pub(crate) fn child_threads_that_go_on(
        &self,
        turn: &TurnState,
        completed: bool,
    ) -> HashSet<ThreadId> {
        let run = Some(&turn.input().run_id);
        let process = self.process.as_ref();
        self.subagents
            .by_task
            .iter()
            .filter(|(task, child)| {
                child.runs()
                    && (completed || (process.is_some() && child.task.run_id.as_ref() != run))
                    && !process.is_some_and(|live| live.earlier_subagents.contains(*task))
            })
            .map(|(_, child)| child.child_thread.clone())
            .collect()
    }

    /// Subagents of the main agent that the turn started, by their call.
    pub(crate) fn subagents_before_steer(
        &self,
        turn: &TurnState,
    ) -> impl Iterator<Item = (String, Timestamp)> {
        let process = self.process.as_ref();
        turn.subagent_tasks.iter().filter_map(move |task| {
            let child = self.subagents.by_task.get(task)?;
            let call = child.run_tool_use.as_ref()?;
            let started = child.task.started_at?;
            let from_main_agent = child.task.parent_node_id == child.root_node;
            let earlier = process.is_some_and(|live| live.earlier_subagents.contains(task));
            (from_main_agent && !earlier && self.subagents.is_foreground_call(call))
                .then(|| (call.clone(), started))
        })
    }

    /// Upstream ends them in the last turn of their process. Only the last turn
    /// of a native thread is kept here, so a later one can stand in for it.
    fn end_subagents(&mut self, closed: &Process, tasks: &[String], interrupted: bool) {
        if closed.last_turn.is_none() || tasks.is_empty() {
            return;
        }
        let ended = self.take_ended(&closed.native_thread_id);
        let was_ended = ended.is_some();
        let Some(mut turn) = ended.or_else(|| self.take_active()) else {
            return;
        };
        let status = if interrupted {
            Status::Cancelled
        } else {
            Status::Failed
        };
        for task in tasks {
            let outcome = self
                .work_of(&closed.native_thread_id)
                .and_then(|work| work.wakes.outcome_of(task));
            let raw = outcome.as_ref().map(|message| &message.raw);
            let change = Change {
                only_if_running_in: self.subagents.run_of(task),
                result: raw.and_then(|raw| self.notification_result(task, raw)),
                workflow_frame: raw,
                // The process is gone, and with it what could still say otherwise.
                native_outcome: true,
                ..Change::new(task, raw.map_or(status, crate::handle::task_outcome))
            };
            self.update_subagent(&mut turn, change);
        }
        if was_ended {
            self.keep_ended(turn);
        } else {
            self.put_back(Some(turn));
        }
    }

    /// `endSubagentsOfClosedQuery`.
    pub(crate) fn end_subagents_of_closed(&mut self, closed: &Process, interrupted: bool) {
        let tasks: Vec<String> = self
            .subagents
            .running()
            .filter(|task| !closed.earlier_subagents.contains(*task))
            .map(str::to_owned)
            .collect();
        self.end_subagents(closed, &tasks, interrupted);
    }

    /// `endSubagentsOfReplacedQuery`.
    pub(crate) fn end_subagents_of_replaced(&mut self, closed: &Process) {
        let tasks: Vec<String> = self
            .subagents
            .running()
            .filter(|task| closed.handed_off.contains(*task))
            .map(str::to_owned)
            .collect();
        self.end_subagents(closed, &tasks, closed.stopping);
    }
}

pub(crate) fn status_of(status: OrchestrationV2SubagentStatus) -> Status {
    match status {
        OrchestrationV2SubagentStatus::Completed => Status::Completed,
        OrchestrationV2SubagentStatus::Failed => Status::Failed,
        OrchestrationV2SubagentStatus::Cancelled => Status::Cancelled,
        OrchestrationV2SubagentStatus::Interrupted => Status::Interrupted,
        _ => Status::Running,
    }
}
