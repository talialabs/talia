//! Claude's plans: its todo list, its task list and what `ExitPlanMode`
//! proposes.

use indexmap::IndexMap;
use serde_json::Value;
use talia_contracts::{
    OrchestrationV2ExecutionNodeKind, OrchestrationV2PlanArtifactProposedPlan,
    OrchestrationV2PlanArtifactProposedPlanStatus as PlanStatus,
    OrchestrationV2PlanArtifactTodoList, OrchestrationV2PlanStep, OrchestrationV2PlanStepStatus,
    lit,
};
use talia_model::*;
use talia_prims::{ids, js, uuid};
use talia_provider::AdapterEvent;

use crate::api::ListedTask;
use crate::failure::regex;
use crate::frames::str_of;
use crate::items::{Common, Status, Strong, item, native_ref, node, non_blank};
use crate::output::Output;
use crate::session::ClaudeEvents;
use crate::tools::ToolCall;
use crate::turn::TurnState;

enum Content {
    Todo(Vec<OrchestrationV2PlanStep>),
    Proposed(String),
}

/// `claudeProposedPlan`.
pub(crate) fn proposed_plan(input: &Value) -> Option<String> {
    text(input, "plan")
}

fn text(value: &Value, key: &str) -> Option<String> {
    str_of(value, key)
        .map(js::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn step(
    id: &str,
    text: &str,
    status: OrchestrationV2PlanStepStatus,
) -> Option<OrchestrationV2PlanStep> {
    Some(OrchestrationV2PlanStep {
        id: non_blank(id)?,
        text: non_blank(text)?,
        status,
        duration_anchor_at: None,
        duration_ms: None,
    })
}

/// `claudeTodoSteps`: the input of `TodoWrite`.
pub(crate) fn todo_steps(input: &Value) -> Vec<OrchestrationV2PlanStep> {
    let todos = input.get("todos").and_then(Value::as_array);
    todos
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, todo)| {
            let status = match str_of(todo, "status") {
                Some("completed") => OrchestrationV2PlanStepStatus::Completed,
                Some("in_progress") => OrchestrationV2PlanStepStatus::Running,
                _ => OrchestrationV2PlanStepStatus::Pending,
            };
            step(&format!("todo-{index}"), &text(todo, "content")?, status)
        })
        .collect()
}

type Tasks = IndexMap<String, ListedTask>;

/// `claudeTaskStatus`, in the words of a plan's step.
fn task_status(value: &Value) -> Option<&'static str> {
    match str_of(value, "status")? {
        "pending" => Some("pending"),
        "in_progress" => Some("running"),
        "completed" => Some("completed"),
        _ => None,
    }
}

/// `applyClaudeTaskTool`: the task list after one call, or `None` when it did
/// not change.
fn apply_task_tool(tasks: &Tasks, tool: &str, input: &Value, result: &Value) -> Option<Tasks> {
    regex!(CREATED, r"(?s)^Task #(\S+) created successfully: (.+)$");
    let mut next = tasks.clone();
    match tool {
        "TaskList" => {
            let listed = result.get("tasks")?.as_array()?;
            next.clear();
            for task in listed {
                if let (Some(id), Some(text), Some(status)) =
                    (text(task, "id"), text(task, "subject"), task_status(task))
                {
                    let status = status.to_owned();
                    next.insert(id.clone(), ListedTask { id, text, status });
                }
            }
            (!next.is_empty() || !tasks.is_empty()).then_some(next)
        }
        "TaskCreate" => {
            let created = result.get("task").unwrap_or(&Value::Null);
            let said = result.as_str().and_then(|text| CREATED.captures(text));
            let id = text(created, "id").or_else(|| Some(said.as_ref()?[1].to_owned()))?;
            let text = text(created, "subject")
                .or_else(|| Some(js::trim(&said.as_ref()?[2]).to_owned()))
                .or_else(|| text(input, "subject"))?;
            let status = "pending".to_owned();
            next.insert(id.clone(), ListedTask { id, text, status });
            Some(next)
        }
        "TaskUpdate" => {
            if result.get("success") == Some(&Value::Bool(false))
                || result
                    .as_str()
                    .is_some_and(|text| !text.starts_with("Updated task #"))
            {
                return None;
            }
            let id = text(input, "taskId").or_else(|| text(result, "taskId"))?;
            let task = next.get_mut(&id)?;
            if str_of(input, "status") == Some("deleted") {
                next.shift_remove(&id);
                return Some(next);
            }
            if let Some(text) = text(input, "subject") {
                task.text = text;
            }
            if let Some(status) = task_status(input) {
                task.status = status.to_owned();
            }
            (next != *tasks).then_some(next)
        }
        _ => None,
    }
}

impl ClaudeEvents {
    /// `emitClaudePlanProjection`.
    fn emit_plan(&mut self, turn: &mut TurnState, native_item: &str, content: Content) {
        let todo = matches!(content, Content::Todo(_));
        let kind = if todo { "todo_list" } else { "proposed_plan" };
        let key = format!("{kind}:{native_item}");
        let thread_id = turn.input().thread_id.clone();
        let run_id = turn.input().run_id.clone();
        let plan_id = turn.plan_ids.get(&key).cloned().unwrap_or_else(|| {
            let uuid = uuid::v4(self.config.random.as_ref());
            PlanId::try_from(ids::plan(
                thread_id.as_str(),
                "claudeAgent",
                Some(run_id.as_str()),
                &uuid,
            ))
            .expect("a plan id is not blank")
        });
        turn.plan_ids.insert(key.clone(), plan_id.clone());
        let native = native_ref(native_item, Strong);
        let node_kind = if todo {
            OrchestrationV2ExecutionNodeKind::TodoList
        } else {
            OrchestrationV2ExecutionNodeKind::Plan
        };
        let mut record =
            node(turn.node_of(&key, node_kind, Status::Completed, self.now, Some(self.now)));
        record.native_item_ref = Some(native.clone());
        let common = Common {
            node_id: Some(record.id.clone()),
            ordinal: turn.ordinal(&key),
            native: Some(native),
            ..turn.common(&key, self.now)
        };
        let node_id = record.id.clone();
        let (plan, item) = match content {
            Content::Todo(steps) => {
                let done = steps
                    .iter()
                    .all(|step| step.status == OrchestrationV2PlanStepStatus::Completed);
                let plan = Plan::TodoList(OrchestrationV2PlanArtifactTodoList {
                    id: plan_id.clone(),
                    thread_id: thread_id.clone(),
                    run_id: Some(run_id),
                    node_id,
                    status: if done {
                        PlanStatus::Completed
                    } else {
                        PlanStatus::Active
                    },
                    detail_in_turn_item: None,
                    kind: lit::TodoList,
                    steps: steps.clone(),
                    explanation: None,
                    reported_by_run_id: None,
                });
                let item = item!(TodoList, OrchestrationV2TurnItemTodoList, common, {
                    plan_id: plan_id.clone(),
                    steps: steps,
                    explanation: None,
                });
                (plan, item)
            }
            Content::Proposed(markdown) => {
                let plan = Plan::ProposedPlan(OrchestrationV2PlanArtifactProposedPlan {
                    id: plan_id.clone(),
                    thread_id: thread_id.clone(),
                    run_id: Some(run_id),
                    node_id,
                    status: PlanStatus::Active,
                    detail_in_turn_item: None,
                    kind: lit::ProposedPlan,
                    markdown: markdown.clone(),
                });
                let item = item!(ProposedPlan, OrchestrationV2TurnItemProposedPlan, common, {
                    plan_id: plan_id.clone(),
                    markdown: markdown,
                    streaming: false,
                });
                (plan, item)
            }
        };
        // This session never completes a proposed plan, so what is superseded
        // needs no look at its status.
        let previous = self.latest_plans.insert((thread_id, todo), plan.clone());
        if let Some(mut previous) = previous {
            let (id, status) = match &mut previous {
                Plan::TodoList(plan) => (&plan.id, &mut plan.status),
                Plan::ProposedPlan(plan) => (&plan.id, &mut plan.status),
            };
            if *id != plan_id {
                *status = PlanStatus::Superseded;
                self.emit(AdapterEvent::PlanUpdated(Box::new(previous)));
            }
        }
        self.emit(AdapterEvent::NodeUpdated(Box::new(record)));
        self.emit(AdapterEvent::PlanUpdated(Box::new(plan)));
        self.emit_item(item);
    }

    pub(crate) fn show_todo_list(
        &mut self,
        turn: &mut TurnState,
        tool_use_id: &str,
        input: &Value,
    ) {
        self.emit_plan(turn, tool_use_id, Content::Todo(todo_steps(input)));
    }

    pub(crate) fn show_proposed_plan(
        &mut self,
        turn: &mut TurnState,
        tool_use_id: &str,
        markdown: String,
    ) {
        self.emit_plan(turn, tool_use_id, Content::Proposed(markdown));
    }

    /// The task tools change a list the whole session shares, subagents too.
    pub(crate) fn update_task_list(
        &mut self,
        turn: &mut TurnState,
        call: &ToolCall,
        output: &Output,
    ) {
        let tool = call.name.as_str();
        if !matches!(tool, "TaskCreate" | "TaskUpdate" | "TaskList") {
            return;
        }
        let native = turn.native_thread_id.clone();
        let result = output.value().unwrap_or(Value::Null);
        let by_id = |tasks: Vec<ListedTask>| -> Tasks {
            tasks
                .into_iter()
                .map(|task| (task.id.clone(), task))
                .collect()
        };
        let lists_all = tool == "TaskList" && result.get("tasks").is_some_and(Value::is_array);
        let known = self.task_lists.get(&native).cloned();
        // Claude's own list is read once; later the changes are enough.
        let stored = if known.is_none() && !lists_all {
            let cwd = turn.input().runtime_policy.cwd.clone();
            self.config
                .lookup
                .task_list(cwd.as_deref(), &native)
                .map(by_id)
        } else {
            None
        };
        let known = known.flatten().map(by_id);
        let current = known.clone().or_else(|| stored.clone()).unwrap_or_default();
        let changed = apply_task_tool(&current, tool, &call.input, &result).or(stored);
        let kept = changed.clone().or(known);
        self.task_lists
            .insert(native, kept.map(|tasks| tasks.into_values().collect()));
        if let Some(tasks) = changed {
            let steps = tasks
                .values()
                .filter_map(|task| {
                    let status = match task.status.as_str() {
                        "completed" => OrchestrationV2PlanStepStatus::Completed,
                        "running" => OrchestrationV2PlanStepStatus::Running,
                        _ => OrchestrationV2PlanStepStatus::Pending,
                    };
                    step(&format!("task-{}", task.id), &task.text, status)
                })
                .collect();
            let native_item = format!("claude-tasks:{}", turn.id);
            self.emit_plan(turn, &native_item, Content::Todo(steps));
        }
    }
}
