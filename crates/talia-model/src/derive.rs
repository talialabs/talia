//! Ids computed from other ids, with their types: `derive` of upstream's
//! `provider-core/src/server/IdAllocator.ts:203-395`. The formats are in
//! [`talia_prims::ids`].

use talia_prims::ids;

use crate::records::*;

/// Every id here has a fixed prefix and encoded parts, so it is never blank.
fn id<T: TryFrom<String, Error: std::fmt::Debug>>(text: String) -> T {
    T::try_from(text).expect("a derived id is not blank")
}

pub fn is_delegated_task_thread(thread_id: &ThreadId) -> bool {
    thread_id.as_str().starts_with("thread:delegated-task:")
}

/// `is_legacy` says whether a child is stored under its long id, which it keeps.
pub fn subagent_thread(
    driver: &ProviderDriverKind,
    instance: Option<&ProviderInstanceId>,
    native_thread_id: &str,
    is_legacy: impl FnOnce(&ThreadId) -> bool,
) -> ThreadId {
    let instance = instance.map(ProviderInstanceId::as_str);
    id(ids::subagent_thread(
        driver.as_str(),
        instance,
        native_thread_id,
        |legacy| is_legacy(&id(legacy.to_owned())),
    ))
}

pub fn provider_session(instance: &ProviderInstanceId) -> ProviderSessionId {
    id(ids::shared_provider_session(instance.as_str()))
}

pub fn delegated_task_node(command: &CommandId) -> NodeId {
    id(ids::delegated_task_node(command.as_str()))
}

pub fn delegated_task_thread(command: &CommandId) -> ThreadId {
    id(ids::delegated_task_thread(command.as_str()))
}

pub fn delegated_task_message(command: &CommandId) -> MessageId {
    id(ids::delegated_task_message(command.as_str()))
}

pub fn delegated_task_turn_item(command: &CommandId) -> TurnItemId {
    id(ids::delegated_task_turn_item(command.as_str()))
}

pub fn created_thread_turn_item(command: &CommandId) -> TurnItemId {
    id(ids::created_thread_turn_item(command.as_str()))
}

pub fn run(thread: &ThreadId, ordinal: u64) -> RunId {
    id(ids::run(thread.as_str(), ordinal))
}

pub fn run_attempt(run: &RunId, attempt_ordinal: u64) -> RunAttemptId {
    id(ids::run_attempt(run.as_str(), attempt_ordinal))
}

pub fn root_node(run: &RunId) -> NodeId {
    id(ids::root_node(run.as_str()))
}

pub fn root_node_attempt(run: &RunId, attempt_ordinal: u64) -> NodeId {
    id(ids::root_node_attempt(run.as_str(), attempt_ordinal))
}

pub fn user_turn_item(message: &MessageId) -> TurnItemId {
    id(ids::user_turn_item(message.as_str()))
}

pub fn run_signal_turn_item(run: &RunId, signal: &str) -> TurnItemId {
    id(ids::run_signal_turn_item(run.as_str(), signal))
}

pub fn pending_provider_thread(
    driver: &ProviderDriverKind,
    attempt: &RunAttemptId,
) -> ProviderThreadId {
    id(ids::pending_provider_thread(
        driver.as_str(),
        attempt.as_str(),
    ))
}

pub fn thread_from_provider_thread(
    driver: &ProviderDriverKind,
    instance: Option<&ProviderInstanceId>,
    native_thread_id: &str,
) -> ThreadId {
    id(ids::thread_from_provider_thread(
        driver.as_str(),
        instance.map(ProviderInstanceId::as_str),
        native_thread_id,
    ))
}

pub fn provider_thread(
    driver: &ProviderDriverKind,
    instance: Option<&ProviderInstanceId>,
    native_thread_id: &str,
) -> ProviderThreadId {
    id(ids::provider_thread(
        driver.as_str(),
        instance.map(ProviderInstanceId::as_str),
        native_thread_id,
    ))
}

pub fn reimported_provider_thread(
    provider_thread: &ProviderThreadId,
    thread: &ThreadId,
) -> ProviderThreadId {
    id(ids::reimported_provider_thread(
        provider_thread.as_str(),
        thread.as_str(),
    ))
}

pub fn provider_turn(driver: &ProviderDriverKind, native_turn_id: &str) -> ProviderTurnId {
    id(ids::provider_turn(driver.as_str(), native_turn_id))
}

pub fn node_from_provider_item(driver: &ProviderDriverKind, native_item_id: &str) -> NodeId {
    id(ids::node_from_provider_item(
        driver.as_str(),
        native_item_id,
    ))
}

pub fn message_from_provider_item(driver: &ProviderDriverKind, native_item_id: &str) -> MessageId {
    id(ids::message_from_provider_item(
        driver.as_str(),
        native_item_id,
    ))
}

pub fn turn_item_from_provider_item(
    driver: &ProviderDriverKind,
    native_item_id: &str,
) -> TurnItemId {
    id(ids::turn_item_from_provider_item(
        driver.as_str(),
        native_item_id,
    ))
}

pub fn approval_node(request: &RuntimeRequestId) -> NodeId {
    id(ids::approval_node(request.as_str()))
}

pub fn approval_turn_item(request: &RuntimeRequestId) -> TurnItemId {
    id(ids::approval_turn_item(request.as_str()))
}

pub fn checkpoint_scope(thread: &ThreadId, name: &str) -> CheckpointScopeId {
    id(ids::checkpoint_scope(thread.as_str(), name))
}

pub fn checkpoint(scope: &CheckpointScopeId, name: &str) -> CheckpointId {
    id(ids::checkpoint(scope.as_str(), name))
}
