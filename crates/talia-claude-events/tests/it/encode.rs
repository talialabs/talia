//! An [`AdapterEvent`] in the JSON of upstream's `ProviderAdapterEvent`.

use serde::Serialize;
use serde_json::{Map, Value, json};
use talia_provider::{
    AdapterEvent, Disposition, ModelCooldown, SteerStatus, TerminalStatus, TurnFailure,
};

struct Event(Map<String, Value>);

impl Event {
    fn new(kind: &str) -> Self {
        let mut fields = Map::new();
        fields.insert("type".into(), kind.into());
        fields.insert("driver".into(), "claudeAgent".into());
        Self(fields)
    }

    fn set(mut self, key: &str, value: impl Serialize) -> Self {
        self.0
            .insert(key.into(), serde_json::to_value(value).unwrap());
        self
    }

    fn some(self, key: &str, value: Option<impl Serialize>) -> Self {
        match value {
            Some(value) => self.set(key, value),
            None => self,
        }
    }

    fn when(self, key: &str, value: bool) -> Self {
        if value { self.set(key, true) } else { self }
    }
}

pub fn event(event: &AdapterEvent) -> Value {
    let event = match event {
        AdapterEvent::AppThreadCreated {
            thread,
            create_only,
        } => Event::new("app_thread.created")
            .set("appThread", thread)
            .when("createOnly", *create_only),
        AdapterEvent::SessionUpdated(session) => {
            Event::new("provider_session.updated").set("providerSession", session)
        }
        AdapterEvent::ThreadUpdated {
            thread,
            pending_background_work,
            session_scoped,
            retained_native_turn_ids,
        } => Event::new("provider_thread.updated")
            .set("providerThread", thread)
            .some("pendingBackgroundWork", *pending_background_work)
            .when("sessionScoped", *session_scoped)
            .some("retainedNativeTurnIds", retained_native_turn_ids.as_ref()),
        AdapterEvent::ModelSelectionUpdated {
            thread,
            instance,
            model,
            changes,
        } => Event::new("thread_model_selection.updated")
            .set("threadId", thread)
            .set("instanceId", instance)
            .some(
                "modelChange",
                model
                    .as_ref()
                    .map(|(from, to)| json!({"from": from, "to": to})),
            )
            .set(
                "changes",
                changes
                    .iter()
                    .map(|change| json!({"id": change.id, "from": change.from, "to": change.to}))
                    .collect::<Vec<_>>(),
            ),
        AdapterEvent::TurnUpdated {
            thread,
            turn,
            retained_requests,
        } => Event::new("provider_turn.updated")
            .some("threadId", thread.as_ref())
            .set("providerTurn", turn)
            .some("retainedRuntimeRequestIds", retained_requests.as_ref()),
        AdapterEvent::NodeUpdated(node) => Event::new("node.updated").set("node", node),
        AdapterEvent::SubagentUpdated {
            subagent,
            session_scoped,
        } => Event::new("subagent.updated")
            .set("subagent", subagent)
            .when("sessionScoped", *session_scoped),
        AdapterEvent::MessageUpdated(message) => {
            Event::new("message.updated").set("message", message)
        }
        AdapterEvent::TurnItemUpdated {
            item,
            rate_limited,
            retry_model,
            session_scoped,
        } => Event::new("turn_item.updated")
            .set("turnItem", item)
            .some("rateLimited", *rate_limited)
            .some("retryModel", retry_model.as_ref())
            .when("sessionScoped", *session_scoped),
        AdapterEvent::SteerUpdated {
            thread,
            run,
            message,
            status,
            at_prompt_start,
        } => Event::new("steer.updated")
            .set("threadId", thread)
            .set("runId", run)
            .set("messageId", message)
            .set(
                "status",
                match status {
                    SteerStatus::Pending => "pending",
                    SteerStatus::Completed => "completed",
                    SteerStatus::Cancelled => "cancelled",
                },
            )
            .when("atPromptStart", *at_prompt_start),
        AdapterEvent::BackgroundWorkUpdated { turn, pending } => {
            Event::new("background_work.updated")
                .set("providerTurnId", turn)
                .set("pending", pending)
        }
        AdapterEvent::BackgroundWorkLost {
            thread,
            provider_thread,
            tasks,
        } => Event::new("background_work.lost")
            .set("threadId", thread)
            .set("providerThreadId", provider_thread)
            .set("tasks", tasks),
        AdapterEvent::CommandOutput {
            thread,
            item,
            chunk,
            replace,
        } => Event::new("command_output.delta")
            .set("threadId", thread)
            .set("itemId", item)
            .set("chunk", chunk)
            .when("replace", *replace),
        AdapterEvent::PromptSuggestion { thread, run, text } => {
            Event::new("prompt_suggestion.updated")
                .set("threadId", thread)
                .set("runId", run)
                .set("text", text)
        }
        AdapterEvent::RuntimeRequestUpdated { thread, request } => {
            Event::new("runtime_request.updated")
                .some("threadId", thread.as_ref())
                .set("runtimeRequest", request)
        }
        AdapterEvent::PlanUpdated(plan) => Event::new("plan.updated").set("plan", plan),
        AdapterEvent::TurnTerminal {
            provider_thread,
            turn,
            run_ordinal,
            status,
            disposition,
            prompt_dropped,
            retained_requests,
        } => {
            let event = Event::new("turn.terminal")
                .set("providerThreadId", provider_thread)
                .set("providerTurnId", turn)
                .set("runOrdinal", run_ordinal)
                .set(
                    "threadDisposition",
                    match disposition {
                        Disposition::Reusable => "reusable",
                        Disposition::Broken => "broken",
                    },
                )
                .when("promptDropped", *prompt_dropped)
                .some("retainedRuntimeRequestIds", retained_requests.as_ref());
            let ended = |event: Event, status: &str, reason: &Option<String>| {
                event
                    .set("status", status)
                    .set("failure", Value::Null)
                    .some("reason", reason.as_ref())
            };
            match status {
                TerminalStatus::Completed { reason } => ended(event, "completed", reason),
                TerminalStatus::Interrupted { reason } => ended(event, "interrupted", reason),
                TerminalStatus::Cancelled { reason } => ended(event, "cancelled", reason),
                TerminalStatus::Failed(failure) => failed(event, failure),
            }
        }
    };
    Value::Object(event.0)
}

fn failed(event: Event, failure: &TurnFailure) -> Event {
    event
        .set("status", "failed")
        .set("failure", &failure.failure)
        .set("failureItemOrdinal", failure.item_ordinal)
        .some("failureItemId", failure.item_id.as_ref())
        .some("rateLimited", failure.rate_limited)
        .some(
            "modelCooldown",
            failure.model_cooldown.as_ref().map(cooldown),
        )
        .some("retry", failure.retry.as_ref())
        .some("retryStartedAt", failure.retry_started_at)
        .when("childTurnsContinue", failure.child_turns_continue)
}

/// Upstream's codec writes a key that holds `undefined` as null, so the
/// recordings do not tell "not reported" from "reported without a time".
fn cooldown(cooldown: &ModelCooldown) -> Value {
    json!({
        "resetAt": cooldown.reset_at,
        "windowId": cooldown.window_id,
        "accountResetAt": cooldown.account_reset_at.clone().flatten(),
    })
}
