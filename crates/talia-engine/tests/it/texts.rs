//! `tests/texts.json` is what upstream says about the same errors.

use std::error::Error;

use serde_json::Value;
use talia_engine::text::{user_facing, wire};
use talia_kernel::testing::id;
use talia_kernel::{Cause, DispatchError, ReadError, cause};
use talia_rules::{Capability, CapabilityUnsupported};
use talia_store::rusqlite;

#[derive(Debug)]
struct Because(String, Option<Cause>);

impl std::fmt::Display for Because {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Because {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.1.as_ref().map(|cause| cause.as_ref() as _)
    }
}

fn read_cause(json: &Value) -> Option<Cause> {
    match json {
        Value::Null => None,
        Value::String(text) => Some(cause(text.as_str())),
        json if json["missing"].is_string() => {
            let thread = json["missing"].as_str().expect("a thread");
            Some(cause(ReadError::NotFound(id(thread))))
        }
        json => {
            let message = json["message"].as_str().expect("a message").to_owned();
            Some(cause(Because(message, read_cause(&json["cause"]))))
        }
    }
}

fn read_error(case: &Value) -> DispatchError {
    let fields = &case["fields"];
    let text = |name: &str| fields[name].as_str().expect("a field").to_owned();
    let command_id = || id(&text("commandId"));
    let thread_id = || id(&text("threadId"));
    let mode = |name: &str| serde_json::from_value(fields[name].clone()).expect("a mode");
    let command_type = "thread.archive";
    let cause = read_cause(&case["cause"]);
    match case["error"].as_str().expect("a class") {
        "OrchestratorDispatchError" => DispatchError::Dispatch {
            command_id: command_id(),
            command_type,
            cause,
        },
        "OrchestratorCommandRejectedError" => DispatchError::Rejected {
            command_id: command_id(),
            command_type,
            cause,
        },
        "OrchestratorProjectionError" => DispatchError::Projection {
            thread_id: thread_id(),
            cause,
        },
        "OrchestratorDomainEventStreamError" => DispatchError::EventStream { cause },
        "OrchestratorProviderAdapterError" => DispatchError::Adapter {
            command_id: command_id(),
            provider_instance_id: id(&text("providerInstanceId")),
            cause,
        },
        "OrchestratorThreadAlreadyExistsError" => DispatchError::ThreadExists {
            command_id: command_id(),
            thread_id: thread_id(),
        },
        "OrchestratorSubagentThreadReadOnlyError" => DispatchError::SubagentReadOnly {
            command_id: command_id(),
            thread_id: thread_id(),
        },
        "OrchestratorThreadMovedError" => DispatchError::ThreadMoved {
            command_id: command_id(),
            thread_id: thread_id(),
            label: text("label"),
            departed: text("state") == "departed",
        },
        "OrchestratorThreadAboveModeLimitError" => DispatchError::AboveModeLimit {
            command_id: command_id(),
            thread_id: thread_id(),
            mode: "runtime",
            runtime_mode: mode("runtimeMode"),
            interaction_mode: serde_json::from_value(fields["interactionMode"].clone())
                .expect("a mode"),
        },
        "OrchestratorProviderSelectionBusyError" => DispatchError::SelectionBusy {
            command_id: command_id(),
            thread_id: thread_id(),
        },
        // The sentences of these two are made by `talia-rules`.
        "OrchestratorSteerBlockedByQuestionError" => DispatchError::SteerBlockedByQuestion {
            command_id: command_id(),
            thread_id: thread_id(),
            request_ids: Vec::new(),
            message: case["message"].as_str().expect("a message").to_owned(),
        },
        "OrchestratorRuntimeModeAboveCeilingError" => DispatchError::AboveCeiling {
            command_id: command_id(),
            thread_id: thread_id(),
            message: case["message"].as_str().expect("a message").to_owned(),
        },
        "OrchestratorCommandPreviouslyRejectedError" => DispatchError::PreviouslyRejected {
            command_id: command_id(),
            command_type,
            detail: text("detail"),
        },
        "OrchestratorCommandIdConflictError" => DispatchError::CommandIdConflict {
            command_id: command_id(),
            command_type,
            receipt_thread_id: id(&text("receiptThreadId")),
            command_thread_id: id(&text("commandThreadId")),
        },
        other => panic!("{other} has no counterpart"),
    }
}

/// SQLite's refusal with `code`, as `rusqlite` passes it on.
fn refused(code: i32) -> rusqlite::Error {
    let why = Some("database or disk is full".to_owned());
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), why)
}

/// A cause of `database.json`.
fn database_cause(json: &Value) -> Cause {
    if let Some(text) = json.as_str() {
        return cause(text);
    }
    if let Some(code) = json["sqlite"].as_i64() {
        return cause(refused(i32::try_from(code).expect("a code")));
    }
    if let Some(capability) = json["capability"].as_str() {
        let provider = json["provider"].as_str().expect("a provider");
        return cause(CapabilityUnsupported {
            command_id: id("c"),
            thread_id: id("t"),
            provider_instance_id: id(provider),
            capability: [
                Capability::QueuedMessages,
                Capability::Interrupt,
                Capability::NativeFork,
                Capability::Rollback,
            ]
            .into_iter()
            .find(|known| known.as_str() == capability)
            .expect("a capability of the cases"),
            detail: "Not supported.".into(),
        });
    }
    if let Some(read) = json.get("read") {
        return cause(ReadError::Failed {
            cause: database_cause(read),
        });
    }
    let message = json["message"].as_str().expect("a message").to_owned();
    cause(Because(message, Some(database_cause(&json["cause"]))))
}

#[test]
fn a_refusing_database_and_a_missing_capability_are_told_as_upstream_tells_them() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../database.json")).expect("cases");
    assert!(cases.len() > 25);
    for case in cases {
        let error = DispatchError::Dispatch {
            command_id: id("c"),
            command_type: "thread.archive",
            cause: Some(database_cause(&case["cause"])),
        };
        assert_eq!(
            user_facing(&error).as_deref(),
            case["detail"].as_str(),
            "{case}"
        );
    }
}

#[test]
fn errors_are_told_as_upstream_tells_them() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("../texts.json")).expect("cases");
    assert!(cases.len() > 20);
    for case in cases {
        let error = read_error(&case);
        assert_eq!(error.to_string(), case["message"], "{case}");
        assert_eq!(user_facing(&error).as_deref(), case["detail"].as_str());
        let sent = wire(&id("c"), "thread.archive", &error);
        assert_eq!(talia_json::stringify(&sent), case["wire"], "{case}");
    }
}
