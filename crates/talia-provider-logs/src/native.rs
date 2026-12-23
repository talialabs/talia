//! What the adapters record through [`NativeSink`], made into upstream's
//! records: `makeClaudeAgentSdkProtocolLogger` and
//! `makeCodexAppServerProtocolLogger`. Upstream keeps these of Claude and
//! Codex; talia keeps them of every agent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::{Value, json};
use talia_provider::{NativeSink, SessionLog};

use crate::known::{Heard, Known};
use crate::record::Stream;
use crate::redact::REMOVED;
use crate::store::Store;

const OPENCODE: &str = "opencode.http";
/// The protocol whose one process serves several threads.
pub(crate) const CODEX: &str = "codex.app-server";
/// Under it each `thread/start` names its thread (`CODEX_THREAD_ENV_CONFIG_KEY`).
const CODEX_THREAD: &str = "shell_environment_policy.set.T3CODE_THREAD_ID";

/// The sink of the store that is put in `slot`; until then no record is kept,
/// and what is secret is remembered for it.
#[derive(Clone, Default)]
pub struct Sink {
    slot: Arc<OnceLock<Store>>,
    early: Arc<Mutex<Known>>,
}

impl Sink {
    /// From now on records go to `store`. Only the first one counts.
    pub fn attach(&self, store: Store) {
        // Held until the store is there, so that nothing falls between.
        let mut early = self.early.lock().unwrap_or_else(PoisonError::into_inner);
        if self.slot.get().is_none() {
            store.adopt(std::mem::take(&mut early));
            let _ = self.slot.set(store);
        }
    }

    /// Whether there is no store yet, and `keep` therefore ran on what is kept
    /// for it.
    fn keep_early(&self, keep: impl FnOnce(&mut Known)) -> bool {
        let mut early = self.early.lock().unwrap_or_else(PoisonError::into_inner);
        let early_still = self.slot.get().is_none();
        if early_still {
            keep(&mut early);
        }
        early_still
    }

    #[must_use]
    pub fn store(&self) -> Option<&Store> {
        self.slot.get()
    }
}

impl NativeSink for Sink {
    fn session(&self, provider: &str, session: &str, thread: &str) -> Arc<dyn SessionLog> {
        Arc::new(Session {
            sink: self.clone(),
            provider: provider.to_owned(),
            session: session.to_owned(),
            thread: thread.to_owned(),
            router: Mutex::default(),
        })
    }

    fn hide(&self, settings: &Value) {
        if !self.keep_early(|known| known.add(Heard::given(settings)))
            && let Some(store) = self.store()
        {
            store.hide(settings);
        }
    }
}

struct Session {
    sink: Sink,
    provider: String,
    session: String,
    thread: String,
    router: Mutex<CodexThreads>,
}

impl SessionLog for Session {
    fn frame(&self, protocol: &str, outgoing: bool, decoded: bool, mut payload: Value) {
        if protocol == OPENCODE {
            let keys = provider_keys(&mut payload);
            if !keys.is_empty() {
                self.sink.hide(&keys.into());
            }
        }
        let learn = |known: &mut Known| {
            known.add(Heard::record(&payload));
            let answers = known.answered(&payload);
            known.keep(answers);
        };
        if self.sink.keep_early(learn) {
            return;
        }
        let Some(store) = self.sink.store() else {
            return;
        };
        if passing(protocol, &payload) {
            return;
        }
        let thread = if protocol == CODEX {
            let mut router = self.router.lock().unwrap_or_else(PoisonError::into_inner);
            decoded.then(|| router.route(outgoing, &payload)).flatten()
        } else {
            Some(self.thread.clone())
        };
        let record = json!({
            "provider": self.provider,
            "protocol": protocol,
            "kind": "protocol",
            "providerSessionId": self.session,
            "event": {
                "direction": if outgoing { "outgoing" } else { "incoming" },
                "stage": if decoded { "decoded" } else { "decode_failed" },
                "payload": shaped(payload),
            },
        });
        store.write(Stream::Native, thread.as_deref(), &record);
    }

    fn hide(&self, value: &Value) {
        self.sink.hide(value);
    }
}

/// Takes the `key` of each provider out of OpenCode's list of them, and says
/// what they were, as variables that are marked secret.
fn provider_keys(record: &mut Value) -> Vec<Value> {
    fn take(value: &mut Value, into: &mut Vec<Value>) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(|item| take(item, into)),
            Value::Object(map) => {
                for (name, nested) in map {
                    if name == "key" && nested.is_string() {
                        let key = std::mem::replace(nested, REMOVED.into());
                        into.push(json!({ "value": key, "sensitive": true }));
                    } else {
                        take(nested, into);
                    }
                }
            }
            _ => {}
        }
    }
    let listed = record["path"].as_str().is_some_and(|path| {
        let path = path.split('?').next().unwrap_or_default();
        path.ends_with("/provider") || path.ends_with("/providers")
    });
    let mut keys = Vec::new();
    if listed && let Some(body) = record.get_mut("body") {
        take(body, &mut keys);
    }
    keys
}

/// The deltas of the agents upstream keeps no native log of, which its rules
/// (`shouldPersistProviderEvent`) therefore do not know.
fn passing(protocol: &str, message: &Value) -> bool {
    match protocol {
        "muse.msp" => message["method"] == "item/delta",
        "pi.rpc" => {
            message["type"] == "tool_execution_update"
                || (message["type"] == "message_update"
                    && message["assistantMessageEvent"]["type"]
                        .as_str()
                        .is_some_and(|kind| kind.ends_with("_delta")))
        }
        _ => false,
    }
}

/// A notification of ACP as upstream's logger sees one, which is how its
/// passing updates are known (`shouldPersistProviderEvent`).
fn shaped(mut message: Value) -> Value {
    if message["method"] != "session/update" {
        return message;
    }
    match message.get_mut("params").map(Value::take) {
        Some(params) => json!({ "method": "session/update", "payload": params }),
        None => message,
    }
}

fn path<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().try_fold(value, |found, key| found.get(*key))
}

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    path(value, keys).and_then(Value::as_str)
}

/// `makeCodexProtocolThreadRouter`: which thread a frame of the app-server
/// belongs to. One tied to none, such as `initialize`, goes to the global log.
#[derive(Default)]
pub struct CodexThreads {
    by_native: HashMap<String, String>,
    by_request: HashMap<String, String>,
}

impl CodexThreads {
    pub fn route(&mut self, outgoing: bool, frame: &Value) -> Option<String> {
        let request = frame.get("method").is_some_and(Value::is_string);
        let key = match frame.get("id") {
            Some(Value::String(id)) => Some(id.clone()),
            Some(Value::Number(id)) => Some(id.to_string()),
            _ => None,
        };
        let key = key.map(|id| {
            let asker = if request == outgoing {
                "client"
            } else {
                "server"
            };
            format!("{asker}:{id}")
        });
        if !request {
            let thread = self.by_request.remove(&key?);
            if let Some(thread) = &thread
                && let Some(native) = text(frame, &["result", "thread", "id"])
            {
                self.by_native.insert(native.to_owned(), thread.clone());
            }
            return thread;
        }
        let params = frame.get("params").unwrap_or(&Value::Null);
        let native = path(params, &["threadId"])
            .filter(|found| !found.is_null())
            .or_else(|| path(params, &["thread", "id"]))
            .and_then(Value::as_str);
        let mut thread = match text(params, &["config", CODEX_THREAD]) {
            Some(configured) => Some(configured.to_owned()),
            None => native.and_then(|native| self.by_native.get(native).cloned()),
        };
        if thread.is_none()
            && let Some(native) = native
        {
            let parent = [
                "thread",
                "source",
                "subAgent",
                "thread_spawn",
                "parent_thread_id",
            ];
            thread = text(params, &parent).and_then(|it| self.by_native.get(it).cloned());
            if let Some(thread) = &thread {
                self.by_native.insert(native.to_owned(), thread.clone());
            }
        }
        if let (Some(thread), Some(key)) = (&thread, key) {
            self.by_request.insert(key, thread.clone());
        }
        thread
    }
}
