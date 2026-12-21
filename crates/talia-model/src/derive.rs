//! Ids computed from other ids: `derive` of upstream's
//! `provider-core/src/server/IdAllocator.ts:203-395`. Upstream finds rows by
//! computing these again, so the formats must not differ.
//!
//! Random ids (`allocate`, lines 397-470) come from the kernel's `Ids`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::ids::*;

/// JavaScript's `encodeURIComponent`.
pub fn encode_part(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `prefix:part:part`, every part encoded.
pub fn join_id(prefix: &str, parts: &[&str]) -> String {
    let mut out = prefix.to_owned();
    for part in parts {
        out.push(':');
        out.push_str(&encode_part(part));
    }
    out
}

fn compact_digest(key: &str) -> String {
    let mut text = URL_SAFE_NO_PAD.encode(Sha256::digest(key.as_bytes()));
    text.truncate(22);
    text
}

const DELEGATED_TASK_THREAD_PREFIX: &str = "thread:delegated-task:";

pub fn is_delegated_task_thread(thread_id: &ThreadId) -> bool {
    thread_id.as_str().starts_with(DELEGATED_TASK_THREAD_PREFIX)
}

pub fn provider_session(instance: &ProviderInstanceId) -> ProviderSessionId {
    let parts = ["provider-instance", instance.as_str(), "shared"];
    ProviderSessionId::new(join_id("provider-session", &parts))
}

pub fn delegated_task_node(command: &CommandId) -> NodeId {
    NodeId::new(join_id("node", &["delegated-task", command.as_str()]))
}

pub fn delegated_task_thread(command: &CommandId) -> ThreadId {
    let command = encode_part(command.as_str());
    ThreadId::new(format!("{DELEGATED_TASK_THREAD_PREFIX}{command}"))
}

pub fn delegated_task_message(command: &CommandId) -> MessageId {
    MessageId::new(join_id("message", &["delegated-task", command.as_str()]))
}

pub fn delegated_task_turn_item(command: &CommandId) -> TurnItemId {
    TurnItemId::new(join_id("turn-item", &["delegated-task", command.as_str()]))
}

pub fn created_thread_turn_item(command: &CommandId) -> TurnItemId {
    TurnItemId::new(join_id("turn-item", &["created-thread", command.as_str()]))
}

fn native_thread_parts<'a>(
    driver: &'a ProviderDriverKind,
    instance: Option<&'a ProviderInstanceId>,
    native_thread_id: &'a str,
) -> Vec<&'a str> {
    let mut parts = vec!["provider", driver.as_str()];
    if let Some(instance) = instance {
        parts.extend(["provider-instance", instance.as_str()]);
    }
    parts.extend(["native-thread", native_thread_id]);
    parts
}

pub fn thread_from_provider_thread(
    driver: &ProviderDriverKind,
    instance: Option<&ProviderInstanceId>,
    native_thread_id: &str,
) -> ThreadId {
    let parts = native_thread_parts(driver, instance, native_thread_id);
    ThreadId::new(join_id("thread", &parts))
}

/// `is_legacy` says whether a child is stored under its long id, which it keeps.
pub fn subagent_thread(
    driver: &ProviderDriverKind,
    instance: Option<&ProviderInstanceId>,
    native_thread_id: &str,
    is_legacy: impl FnOnce(&ThreadId) -> bool,
) -> ThreadId {
    let legacy = thread_from_provider_thread(driver, instance, native_thread_id);
    if is_legacy(&legacy) {
        return legacy;
    }
    let digest = Sha256::digest(legacy.as_str().as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    ThreadId::new(format!("thread:subagent:{hex}"))
}

pub fn run(thread: &ThreadId, ordinal: i64) -> RunId {
    let ordinal = ordinal.to_string();
    let parts = ["thread", thread.as_str(), "ordinal", &ordinal];
    RunId::new(join_id("run", &parts))
}

pub fn run_attempt(run: &RunId, attempt_ordinal: i64) -> RunAttemptId {
    let digest = compact_digest(run.as_str());
    RunAttemptId::new(join_id("run-attempt", &[&digest, &attempt_ordinal.to_string()]))
}

pub fn root_node(run: &RunId) -> NodeId {
    NodeId::new(join_id("node", &["run", &compact_digest(run.as_str())]))
}

pub fn root_node_attempt(run: &RunId, attempt_ordinal: i64) -> NodeId {
    let digest = compact_digest(run.as_str());
    NodeId::new(join_id("node", &["run", &digest, &attempt_ordinal.to_string()]))
}

pub fn user_turn_item(message: &MessageId) -> TurnItemId {
    TurnItemId::new(join_id("turn-item", &["message", message.as_str()]))
}

pub fn run_signal_turn_item(run: &RunId, signal: &str) -> TurnItemId {
    let parts = ["run", run.as_str(), "signal", signal];
    TurnItemId::new(join_id("turn-item", &parts))
}

pub fn pending_provider_thread(
    driver: &ProviderDriverKind,
    attempt: &RunAttemptId,
) -> ProviderThreadId {
    let key = join_id("pending", &[driver.as_str(), attempt.as_str()]);
    ProviderThreadId::new(format!("provider-thread:{}", compact_digest(&key)))
}

pub fn provider_thread(
    driver: &ProviderDriverKind,
    instance: Option<&ProviderInstanceId>,
    native_thread_id: &str,
) -> ProviderThreadId {
    let parts = native_thread_parts(driver, instance, native_thread_id);
    ProviderThreadId::new(join_id("provider-thread", &parts))
}

pub fn reimported_provider_thread(
    provider_thread: &ProviderThreadId,
    thread: &ThreadId,
) -> ProviderThreadId {
    let parts = ["reimport", thread.as_str(), provider_thread.as_str()];
    ProviderThreadId::new(join_id("provider-thread", &parts))
}

pub fn provider_turn(driver: &ProviderDriverKind, native_turn_id: &str) -> ProviderTurnId {
    let parts = ["provider", driver.as_str(), "native-turn", native_turn_id];
    ProviderTurnId::new(join_id("provider-turn", &parts))
}

fn provider_item(prefix: &str, driver: &ProviderDriverKind, native_item_id: &str) -> String {
    let parts = ["provider", driver.as_str(), "native-item", native_item_id];
    join_id(prefix, &parts)
}

pub fn node_from_provider_item(driver: &ProviderDriverKind, native_item_id: &str) -> NodeId {
    NodeId::new(provider_item("node", driver, native_item_id))
}

pub fn message_from_provider_item(driver: &ProviderDriverKind, native_item_id: &str) -> MessageId {
    MessageId::new(provider_item("message", driver, native_item_id))
}

pub fn turn_item_from_provider_item(
    driver: &ProviderDriverKind,
    native_item_id: &str,
) -> TurnItemId {
    TurnItemId::new(provider_item("turn-item", driver, native_item_id))
}

pub fn approval_node(request: &RuntimeRequestId) -> NodeId {
    NodeId::new(join_id("node", &["runtime-request", request.as_str()]))
}

pub fn approval_turn_item(request: &RuntimeRequestId) -> TurnItemId {
    TurnItemId::new(join_id("turn-item", &["runtime-request", request.as_str()]))
}

pub fn checkpoint_scope(thread: &ThreadId, name: &str) -> CheckpointScopeId {
    let parts = ["thread", thread.as_str(), "name", name];
    CheckpointScopeId::new(join_id("checkpoint-scope", &parts))
}

pub fn checkpoint(scope: &CheckpointScopeId, name: &str) -> CheckpointId {
    let parts = ["scope", scope.as_str(), "name", name];
    CheckpointId::new(join_id("checkpoint", &parts))
}
