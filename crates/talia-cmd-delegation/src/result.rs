//! The text a finished child gives its parent (`subagentProjection.ts:192-420`).

use talia_contracts::OrchestrationV2ConversationMessageRole as Role;
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_prims::js;
use talia_rules::{TurnItemFields, latest_provider_turn_for_attempt};

use crate::progress::report_runs;

/// The turn item types [`result_of`] reads (`SUBAGENT_RESULT_TURN_ITEM_TYPES`).
pub(crate) const ITEM_TYPES: [&str; 4] = [
    "assistant_message",
    "error",
    "system_notice",
    "run_interrupt_result",
];

/// Run signal of the notice that carries why the provider stopped a run that
/// completed (`PROVIDER_STOP_REASON_SIGNAL`).
const STOP_REASON: &str = "provider-stop-reason";

/// Some agents report the model's id with its thinking level appended.
const THINKING_LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

pub(crate) struct TaskResult {
    pub text: String,
    message_id: Option<MessageId>,
    pub turn_item_id: Option<TurnItemId>,
}

impl TaskResult {
    fn says_something(&self) -> bool {
        self.message_id.is_some() || self.turn_item_id.is_some()
    }
}

/// The result of a run, or of the run its task reported in when this one said
/// nothing (`subagentResultForRun`). `child` needs the `messages`, `turn_items`
/// and `provider_turns` of the run and of `earlier`.
pub(crate) fn result_of(child: &ThreadRecords, run: &Run, earlier: &[&Run]) -> TaskResult {
    let result = result_of_run(child, run);
    if run.status != RunStatus::Completed
        || result.says_something()
        || stop_notice(child, run).is_some()
    {
        return result;
    }
    let mut reports = earlier.iter().map(|run| result_of_run(child, run));
    reports.find(TaskResult::says_something).unwrap_or(result)
}

/// [`result_of`] for a child read with its `runs`.
#[allow(dead_code)]
pub(crate) fn result_among(child: &ThreadRecords, run: &Run) -> TaskResult {
    result_of(child, run, &report_runs(child, run))
}

fn result_of_run(child: &ThreadRecords, run: &Run) -> TaskResult {
    let of_run = |id: Option<&RunId>| id == Some(&run.id);
    let item = { child.turn_items.iter() }
        .filter_map(|item| match item {
            TurnItem::AssistantMessage(item) => Some(item),
            _ => None,
        })
        .filter(|item| of_run(item.run_id.as_ref()) && !js::trim(&item.text).is_empty())
        .reduce(|last, item| {
            if item.ordinal > last.ordinal {
                item
            } else {
                last
            }
        });
    let messages = child.messages.iter().filter(|message| {
        of_run(message.run_id.as_ref())
            && message.role == Role::Assistant
            && !js::trim(&message.text).is_empty()
    });
    // The order of the turn items comes first: providers can finish messages at
    // the same time.
    let message = { messages.clone() }
        .find(|message| item.is_some_and(|item| item.message_id == message.id))
        .or_else(|| {
            messages.reduce(|last, message| {
                let times = |message: &Message| (message.updated_at, message.created_at);
                if times(message) > times(last) {
                    message
                } else {
                    last
                }
            })
        });
    let failure = { child.turn_items.iter() }
        .filter_map(|item| match item {
            TurnItem::Error(item) => Some(item),
            _ => None,
        })
        .filter(|item| run.status == RunStatus::Failed && of_run(item.run_id.as_ref()))
        .reduce(|last, item| {
            if item.ordinal > last.ordinal {
                item
            } else {
                last
            }
        });
    let report = { message.map(|message| message.text.as_str()) }
        .or_else(|| item.map(|item| item.text.as_str()));

    let text = match failure {
        Some(failure) => {
            let said_before = item.is_some_and(|item| item.ordinal < failure.ordinal);
            let why = failure.failure.message.as_str();
            match report.filter(|_| said_before) {
                Some(report) => {
                    format!("{why}\n\nLast assistant message before the run failed:\n\n{report}")
                }
                None => why.to_owned(),
            }
        }
        None => {
            let text = match report {
                Some(report) => report.to_owned(),
                None if run.status == RunStatus::Completed => {
                    "Child task completed without an assistant result.".to_owned()
                }
                None => format!("Child task ended with status {}.", run.status.as_str()),
            };
            match stop_notice(child, run) {
                Some(notice) => format!("{text}\n\n{notice}"),
                None => text,
            }
        }
    };
    let attempt = run.active_attempt_id.as_ref();
    let executed = latest_provider_turn_for_attempt(&child.provider_turns, attempt)
        .and_then(|turn| turn.model.as_ref()?.as_deref());
    TaskResult {
        text: with_model_note(text, run.model_selection.model.as_str(), executed),
        message_id: match failure {
            Some(_) => None,
            None => { message.map(|message| message.id.clone()) }
                .or_else(|| item.map(|item| item.message_id.clone())),
        },
        turn_item_id: { failure.map(|failure| failure.id.clone()) }
            .or_else(|| item.map(|item| item.id.clone())),
    }
}

/// What the provider said when it stopped the run (`subagentStopNotice`). Codex
/// ends a turn its hook stopped as completed or as interrupted, depending on its
/// version.
fn stop_notice<'a>(child: &'a ThreadRecords, run: &Run) -> Option<&'a str> {
    let ids = [
        derive::run_signal_turn_item(&run.id, STOP_REASON),
        derive::run_signal_turn_item(&run.id, "interrupt-result"),
    ];
    child.turn_items.iter().find_map(|item| {
        let message = match item {
            TurnItem::SystemNotice(item) => item.message.as_str(),
            TurnItem::RunInterruptResult(item) => item.message.as_str(),
            _ => return None,
        };
        (ids.contains(item.id()) && item.status() != ItemStatus::Cancelled).then_some(message)
    })
}

/// The text, led by a note when the provider ran another model than was asked for
/// (`withExecutedModelNote`).
pub(crate) fn with_model_note(text: String, requested: &str, executed: Option<&str>) -> String {
    let is_requested = |executed: &str| {
        let level = executed.strip_prefix(requested);
        level.is_some_and(|rest| {
            rest.is_empty() || { rest.strip_prefix('-') }
                .is_some_and(|rest| THINKING_LEVELS.contains(&rest))
        })
    };
    match executed {
        Some(executed) if !is_requested(executed) => format!(
            "Requested model {requested}; the provider reported running {executed}.\n\n{text}"
        ),
        _ => text,
    }
}
