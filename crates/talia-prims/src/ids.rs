//! The ids upstream builds (`packages/provider-core/src/server/IdAllocator.ts`):
//! a prefix and parts joined by `:`, each part `encodeURIComponent`-ed, and
//! digests where the parts would nest too long.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use talia_json::utf16::to_well_formed;

use crate::js::encode_uri_component;

/// The thread's part of an attachment id and of its file name
/// (`toSafeThreadAttachmentSegment`). `None` when nothing of the id is usable.
#[must_use]
pub fn attachment_thread_segment(thread_id: &str) -> Option<String> {
    let mut out = String::new();
    for c in crate::js::trim(thread_id).to_lowercase().chars() {
        let c = if c.is_ascii_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    let edge = |c| c == '-' || c == '_';
    let mut out: String = out.trim_matches(edge).chars().take(80).collect();
    out.truncate(out.trim_end_matches(edge).len());
    match out.as_str() {
        "" => None,
        "pending" => Some("_pending".to_owned()),
        _ => Some(out),
    }
}

/// The most typed characters that Muse takes for an answer, in JavaScript's
/// length.
pub const MUSE_ANSWER: usize = 500;

/// The attachment id of the text file that holds an answer longer than
/// [`MUSE_ANSWER`]. No record names it: whoever deletes the thread's files
/// builds it again from the answer's record.
#[must_use]
pub fn muse_answer_file(thread: &str, request: &str, question: &str) -> Option<String> {
    let segment = attachment_thread_segment(thread)?;
    let key = join("muse-answer", &[thread, request, question]);
    let digest = Sha256::digest(key.as_bytes());
    let hex: String = digest[..16].iter().map(|it| format!("{it:02x}")).collect();
    let parts = [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ];
    Some(format!("{segment}-{}-txt", parts.join("-")))
}

/// `joinId`: `prefix` as it is, then each part encoded.
///
/// A part with a lone surrogate, on which upstream throws, has it replaced by
/// U+FFFD here.
#[must_use]
pub fn join(prefix: &str, parts: &[&str]) -> String {
    let mut id = prefix.to_owned();
    for part in parts {
        id.push(':');
        // Well-formed text always encodes.
        id.push_str(&encode_uri_component(&to_well_formed(part)).unwrap_or_default());
    }
    id
}

/// The first 22 characters of the key's SHA-256 in base64url.
fn compact_digest(key: &str) -> String {
    let mut text = URL_SAFE_NO_PAD.encode(Sha256::digest(to_well_formed(key).as_bytes()));
    text.truncate(22);
    text
}

/// `["provider-instance", id]` when there is one.
fn provider_keyed(prefix: &str, driver: &str, instance: Option<&str>, native: &str) -> String {
    let mut parts = vec!["provider", driver];
    if let Some(instance) = instance {
        parts.extend(["provider-instance", instance]);
    }
    parts.extend(["native-thread", native]);
    join(prefix, &parts)
}

#[must_use]
pub fn thread_from_provider_thread(driver: &str, instance: Option<&str>, native: &str) -> String {
    provider_keyed("thread", driver, instance, native)
}

/// A subagent's thread: a short digest of the id [`thread_from_provider_thread`]
/// gives, unless `is_legacy` says a thread already exists under that id.
#[must_use]
pub fn subagent_thread(
    driver: &str,
    instance: Option<&str>,
    native: &str,
    is_legacy: impl FnOnce(&str) -> bool,
) -> String {
    let legacy = thread_from_provider_thread(driver, instance, native);
    if is_legacy(&legacy) {
        return legacy;
    }
    let digest = Sha256::digest(to_well_formed(&legacy).as_bytes());
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("thread:subagent:{hex}")
}

#[must_use]
pub fn provider_thread(driver: &str, instance: Option<&str>, native: &str) -> String {
    provider_keyed("provider-thread", driver, instance, native)
}

#[must_use]
pub fn reimported_provider_thread(provider_thread: &str, thread: &str) -> String {
    join("provider-thread", &["reimport", thread, provider_thread])
}

#[must_use]
pub fn pending_provider_thread(driver: &str, attempt: &str) -> String {
    let key = join("pending", &[driver, attempt]);
    format!("provider-thread:{}", compact_digest(&key))
}

#[must_use]
pub fn shared_provider_session(instance: &str) -> String {
    join(
        "provider-session",
        &["provider-instance", instance, "shared"],
    )
}

#[must_use]
pub fn delegated_task_node(command: &str) -> String {
    join("node", &["delegated-task", command])
}

/// How every delegated task's thread id starts.
pub const DELEGATED_TASK_THREAD_PREFIX: &str = "thread:delegated-task:";

#[must_use]
pub fn delegated_task_thread(command: &str) -> String {
    join("thread", &["delegated-task", command])
}

#[must_use]
pub fn delegated_task_message(command: &str) -> String {
    join("message", &["delegated-task", command])
}

#[must_use]
pub fn delegated_task_turn_item(command: &str) -> String {
    join("turn-item", &["delegated-task", command])
}

#[must_use]
pub fn created_thread_turn_item(command: &str) -> String {
    join("turn-item", &["created-thread", command])
}

#[must_use]
pub fn run(thread: &str, ordinal: u64) -> String {
    join("run", &["thread", thread, "ordinal", &ordinal.to_string()])
}

#[must_use]
pub fn run_attempt(run: &str, attempt: u64) -> String {
    join("run-attempt", &[&compact_digest(run), &attempt.to_string()])
}

#[must_use]
pub fn root_node(run: &str) -> String {
    join("node", &["run", &compact_digest(run)])
}

#[must_use]
pub fn root_node_attempt(run: &str, attempt: u64) -> String {
    join("node", &["run", &compact_digest(run), &attempt.to_string()])
}

#[must_use]
pub fn user_turn_item(message: &str) -> String {
    join("turn-item", &["message", message])
}

#[must_use]
pub fn run_signal_turn_item(run: &str, signal: &str) -> String {
    join("turn-item", &["run", run, "signal", signal])
}

#[must_use]
pub fn provider_turn(driver: &str, native_turn: &str) -> String {
    join(
        "provider-turn",
        &["provider", driver, "native-turn", native_turn],
    )
}

fn provider_item(prefix: &str, driver: &str, native_item: &str) -> String {
    join(prefix, &["provider", driver, "native-item", native_item])
}

#[must_use]
pub fn node_from_provider_item(driver: &str, native_item: &str) -> String {
    provider_item("node", driver, native_item)
}

#[must_use]
pub fn message_from_provider_item(driver: &str, native_item: &str) -> String {
    provider_item("message", driver, native_item)
}

#[must_use]
pub fn turn_item_from_provider_item(driver: &str, native_item: &str) -> String {
    provider_item("turn-item", driver, native_item)
}

#[must_use]
pub fn approval_node(request: &str) -> String {
    join("node", &["runtime-request", request])
}

#[must_use]
pub fn approval_turn_item(request: &str) -> String {
    join("turn-item", &["runtime-request", request])
}

#[must_use]
pub fn checkpoint_scope(thread: &str, name: &str) -> String {
    join("checkpoint-scope", &["thread", thread, "name", name])
}

#[must_use]
pub fn checkpoint(scope: &str, name: &str) -> String {
    join("checkpoint", &["scope", scope, "name", name])
}

/// `event:` and a UUIDv7, so new events sit together in their index.
#[must_use]
pub fn event(uuid_v7: &str) -> String {
    format!("event:{uuid_v7}")
}

// The ids below end in a fresh UUIDv4 (`UuidSource::v4`).

#[must_use]
pub fn command(fixture: &str, name: &str, uuid: &str) -> String {
    join("command", &["fixture", fixture, name, uuid])
}

#[must_use]
pub fn raw_event(provider_session: &str, method: Option<&str>, uuid: &str) -> String {
    let mut parts = vec!["provider-session", provider_session];
    if let Some(method) = method {
        parts.extend(["method", method]);
    }
    parts.push(uuid);
    join("raw-event", &parts)
}

#[must_use]
pub fn project(fixture: &str, uuid: &str) -> String {
    join("project", &["fixture", fixture, uuid])
}

#[must_use]
pub fn thread(fixture: Option<&str>, project: Option<&str>, uuid: &str) -> String {
    let mut parts = Vec::new();
    if let Some(fixture) = fixture {
        parts.extend(["fixture", fixture]);
    }
    if let Some(project) = project {
        parts.extend(["project", project]);
    }
    parts.push(uuid);
    join("thread", &parts)
}

#[must_use]
pub fn message(thread: &str, ordinal: u64, uuid: &str) -> String {
    let ordinal = ordinal.to_string();
    join("message", &["thread", thread, "ordinal", &ordinal, uuid])
}

#[must_use]
pub fn provider_session(instance: &str, thread: &str, uuid: &str) -> String {
    let parts = ["provider-instance", instance, "thread", thread, uuid];
    join("provider-session", &parts)
}

#[must_use]
pub fn runtime_request(
    driver: &str,
    provider_turn: Option<&str>,
    native_request: Option<&str>,
    uuid: &str,
) -> String {
    let mut parts = vec!["provider", driver];
    if let Some(turn) = provider_turn {
        parts.extend(["provider-turn", turn]);
    }
    if let Some(request) = native_request {
        parts.extend(["native-request", request]);
    }
    parts.push(uuid);
    join("runtime-request", &parts)
}

#[must_use]
pub fn context_handoff(thread: &str, from: &str, to: &str, uuid: &str) -> String {
    let parts = [
        "thread",
        thread,
        "from-provider-instance",
        from,
        "to-provider-instance",
        to,
        uuid,
    ];
    join("context-handoff", &parts)
}

#[must_use]
pub fn context_transfer(kind: &str, source: &str, target: &str, uuid: &str) -> String {
    let parts = [
        "type",
        kind,
        "source-thread",
        source,
        "target-thread",
        target,
        uuid,
    ];
    join("context-transfer", &parts)
}

#[must_use]
pub fn plan(thread: &str, driver: &str, run: Option<&str>, uuid: &str) -> String {
    let mut parts = vec!["thread", thread, "provider", driver];
    if let Some(run) = run {
        parts.extend(["run", run]);
    }
    parts.push(uuid);
    join("plan", &parts)
}
