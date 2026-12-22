//! `ProviderAdapterEvent` as upstream writes it, into this crate's type.

use serde::de::DeserializeOwned;
use serde_json::Value;
use talia_provider::{
    AdapterEvent, Disposition, ModelCooldown, SelectionChange, SteerStatus, TerminalStatus,
    TurnFailure,
};

fn read<T: DeserializeOwned>(json: &Value) -> T {
    T::deserialize(json).unwrap_or_else(|error| panic!("{error}: {json}"))
}

fn optional<T: DeserializeOwned>(json: &Value, key: &str) -> Option<T> {
    json.get(key).filter(|value| !value.is_null()).map(read)
}

fn flag(json: &Value, key: &str) -> bool {
    json[key] == true
}

pub fn adapter_event(json: &Value) -> AdapterEvent {
    let boxed = |key: &str| &json[key];
    match json["type"].as_str().unwrap() {
        "app_thread.created" => AdapterEvent::AppThreadCreated {
            thread: Box::new(read(boxed("appThread"))),
            create_only: flag(json, "createOnly"),
        },
        "provider_thread.updated" => AdapterEvent::ThreadUpdated {
            // As an adapter builds it: a key it did not set stays unset.
            thread: Box::new(talia_contracts::stored::as_written(|| {
                read(boxed("providerThread"))
            })),
            pending_background_work: optional(json, "pendingBackgroundWork"),
            session_scoped: flag(json, "sessionScoped"),
            retained_native_turn_ids: optional(json, "retainedNativeTurnIds"),
        },
        "thread_model_selection.updated" => AdapterEvent::ModelSelectionUpdated {
            thread: read(&json["threadId"]),
            instance: read(&json["instanceId"]),
            model: json
                .get("modelChange")
                .map(|change| (read(&change["from"]), read(&change["to"]))),
            changes: json["changes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|change| SelectionChange {
                    id: read(&change["id"]),
                    from: read(&change["from"]),
                    to: read(&change["to"]),
                })
                .collect(),
        },
        "provider_turn.updated" => AdapterEvent::TurnUpdated {
            thread: optional(json, "threadId"),
            turn: Box::new(read(boxed("providerTurn"))),
            retained_requests: optional(json, "retainedRuntimeRequestIds"),
        },
        "node.updated" => AdapterEvent::NodeUpdated(Box::new(read(boxed("node")))),
        "subagent.updated" => AdapterEvent::SubagentUpdated {
            subagent: Box::new(read(boxed("subagent"))),
            session_scoped: flag(json, "sessionScoped"),
        },
        "message.updated" => AdapterEvent::MessageUpdated(Box::new(read(boxed("message")))),
        "turn_item.updated" => AdapterEvent::TurnItemUpdated {
            item: Box::new(read(boxed("turnItem"))),
            rate_limited: optional(json, "rateLimited"),
            retry_model: optional(json, "retryModel"),
            session_scoped: flag(json, "sessionScoped"),
        },
        "steer.updated" => AdapterEvent::SteerUpdated {
            thread: read(&json["threadId"]),
            run: read(&json["runId"]),
            message: read(&json["messageId"]),
            status: match json["status"].as_str().unwrap() {
                "pending" => SteerStatus::Pending,
                "completed" => SteerStatus::Completed,
                _ => SteerStatus::Cancelled,
            },
            at_prompt_start: flag(json, "atPromptStart"),
        },
        "background_work.updated" => AdapterEvent::BackgroundWorkUpdated {
            turn: read(&json["providerTurnId"]),
            pending: flag(json, "pending"),
        },
        "runtime_request.updated" => AdapterEvent::RuntimeRequestUpdated {
            thread: optional(json, "threadId"),
            request: Box::new(read(boxed("runtimeRequest"))),
        },
        "plan.updated" => AdapterEvent::PlanUpdated(Box::new(read(boxed("plan")))),
        "turn.terminal" => terminal(json),
        other => panic!("{other} is not converted"),
    }
}

fn terminal(json: &Value) -> AdapterEvent {
    let reason = optional(json, "reason");
    AdapterEvent::TurnTerminal {
        provider_thread: read(&json["providerThreadId"]),
        turn: read(&json["providerTurnId"]),
        run_ordinal: read(&json["runOrdinal"]),
        status: match json["status"].as_str().unwrap() {
            "completed" => TerminalStatus::Completed { reason },
            "interrupted" => TerminalStatus::Interrupted { reason },
            "cancelled" => TerminalStatus::Cancelled { reason },
            _ => TerminalStatus::Failed(Box::new(TurnFailure {
                failure: read(&json["failure"]),
                item_ordinal: read(&json["failureItemOrdinal"]),
                item_id: optional(json, "failureItemId"),
                rate_limited: optional(json, "rateLimited"),
                model_cooldown: optional(json, "modelCooldown").map(|cooldown: Value| {
                    ModelCooldown {
                        reset_at: optional(&cooldown, "resetAt"),
                        window_id: optional(&cooldown, "windowId"),
                        account_reset_at: cooldown.get("accountResetAt").map(read),
                    }
                }),
                retry: optional(json, "retry"),
                retry_started_at: optional(json, "retryStartedAt"),
                child_turns_continue: flag(json, "childTurnsContinue"),
            })),
        },
        disposition: if json["threadDisposition"] == "broken" {
            Disposition::Broken
        } else {
            Disposition::Reusable
        },
        prompt_dropped: flag(json, "promptDropped"),
        retained_requests: optional(json, "retainedRuntimeRequestIds"),
    }
}
