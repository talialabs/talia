//! Sends an agent's preview call to the browser and says what came of it:
//! upstream's `mcp/PreviewAutomationBroker.ts`, with the server's own browser
//! as its only host. It keeps which tab each agent works on.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_prims::{Clock, js, timeout};

/// The id of the server's browser among the hosts.
const CLIENT_ID: &str = "server-browser";
const RESPONSE_GRACE: u64 = 1_000;
/// A first `open` may install the browser.
const OPEN_TIMEOUT: u64 = 660_000;
const DEFAULT_TIMEOUT: u64 = 15_000;
const MAX_REASON: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Status,
    Open,
    Navigate,
    Resize,
    SetColorScheme,
    Dialog,
    Evaluate,
    Snapshot,
    Click,
    Hover,
    Select,
    Drag,
    Upload,
    Type,
    Press,
    Scroll,
    WaitFor,
    Close,
    RecordingStart,
    RecordingStop,
}

impl Operation {
    pub const ALL: [Self; 20] = [
        Self::Status,
        Self::Open,
        Self::Navigate,
        Self::Resize,
        Self::SetColorScheme,
        Self::Dialog,
        Self::Evaluate,
        Self::Snapshot,
        Self::Click,
        Self::Hover,
        Self::Select,
        Self::Drag,
        Self::Upload,
        Self::Type,
        Self::Press,
        Self::Scroll,
        Self::WaitFor,
        Self::Close,
        Self::RecordingStart,
        Self::RecordingStop,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Open => "open",
            Self::Navigate => "navigate",
            Self::Resize => "resize",
            Self::SetColorScheme => "setColorScheme",
            Self::Dialog => "dialog",
            Self::Evaluate => "evaluate",
            Self::Snapshot => "snapshot",
            Self::Click => "click",
            Self::Hover => "hover",
            Self::Select => "select",
            Self::Drag => "drag",
            Self::Upload => "upload",
            Self::Type => "type",
            Self::Press => "press",
            Self::Scroll => "scroll",
            Self::WaitFor => "waitFor",
            Self::Close => "close",
            Self::RecordingStart => "recordingStart",
            Self::RecordingStop => "recordingStop",
        }
    }
}

/// Who calls.
#[derive(Clone, Debug)]
pub struct Scope {
    pub environment_id: String,
    pub thread_id: String,
    pub provider_session_id: String,
    pub provider_instance_id: String,
}

impl Scope {
    /// What a tab knows its agent by. Providers share a session between
    /// threads, so the thread is part of it.
    #[must_use]
    pub fn agent_session_id(&self) -> String {
        format!(
            "{}\0{}\0{}",
            self.environment_id, self.provider_session_id, self.thread_id
        )
    }
}

/// A call as the browser gets it.
#[derive(Clone, Debug)]
pub struct Request {
    pub request_id: String,
    pub thread_id: String,
    pub tab_id: Option<String>,
    /// The agent named the tab, rather than it being the one it works on.
    pub tab_id_explicit: bool,
    pub agent_session_id: String,
    pub operation: Operation,
    pub input: Value,
    pub timeout_ms: u64,
}

/// Why the browser did not do it (`{_tag, message, detail}`).
#[derive(Clone, Debug, PartialEq)]
pub struct HostError {
    pub tag: String,
    pub message: String,
    pub detail: Option<Value>,
}

impl HostError {
    fn new(tag: &str, message: impl Into<String>, detail: Option<Value>) -> Self {
        Self {
            tag: tag.to_owned(),
            message: message.into(),
            detail,
        }
    }

    pub fn execution(message: impl ToString) -> Self {
        Self::new("PreviewAutomationExecutionError", message.to_string(), None)
    }

    #[must_use]
    pub fn tab_not_found() -> Self {
        Self::new(
            "PreviewAutomationTabNotFoundError",
            "No server preview tab is open for this thread. Call preview_open first.",
            None,
        )
    }

    /// `reason` is a `PreviewAutomationControlReason`.
    #[must_use]
    pub fn interrupted(reason: &str, message: &str) -> Self {
        Self::new(
            "PreviewAutomationControlInterruptedError",
            message,
            Some(reason.into()),
        )
    }

    #[must_use]
    pub fn timed_out(message: String, timeout_ms: u64) -> Self {
        Self::new(
            "PreviewAutomationTimeoutError",
            message,
            Some(json!({ "timeoutMs": timeout_ms })),
        )
    }

    #[must_use]
    pub fn too_large(message: String, maximum: usize) -> Self {
        Self::new(
            "PreviewAutomationResultTooLargeError",
            message,
            Some(json!({ "maximumBytes": maximum })),
        )
    }
}

#[async_trait]
pub trait Host: Send + Sync {
    async fn answer(&self, request: Request) -> Result<Value, HostError>;
}

/// A call an agent's tool makes.
#[derive(Clone, Debug)]
pub struct Ask {
    pub operation: Operation,
    pub input: Value,
    pub tab_id: Option<String>,
    pub timeout_ms: Option<u64>,
    /// Off for reads of the server's own, which must not change the tab the
    /// agent works on.
    pub keeps_tab: bool,
}

impl Ask {
    #[must_use]
    pub fn new(operation: Operation, input: Value, tab_id: Option<String>) -> Self {
        Self {
            operation,
            input,
            tab_id,
            timeout_ms: None,
            keeps_tab: true,
        }
    }
}

/// What the agent is told when a call fails.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub tag: String,
    /// What the `preview_*` tools answer.
    pub message: String,
    /// What the `t3_preview_*` tools answer, as JSON.
    pub wire: Value,
}

pub struct Outcome {
    pub result: Result<Value, Failure>,
    /// The tab the call went to, if one was known.
    pub tab_id: Option<String>,
}

/// The tab an agent session works on.
#[derive(Default)]
struct Current {
    tab_id: Option<String>,
    /// Of the call that set it, so that a late answer does not undo a newer one.
    sequence: Option<u64>,
}

pub struct Broker {
    host: Arc<dyn Host>,
    clock: Arc<dyn Clock>,
    connection_id: String,
    calls: AtomicU64,
    current: Mutex<HashMap<String, Current>>,
}

/// What an error says about the call it ends.
struct Context<'a> {
    operation: &'static str,
    scope: &'a Scope,
    connection_id: &'a str,
    request_id: &'a str,
    tab_id: Option<&'a str>,
    timeout_ms: u64,
    /// `locator` or `selector`, and its length.
    selector: Option<(&'static str, usize)>,
}

impl Context<'_> {
    fn fields(&self, tag: &str) -> Map<String, Value> {
        let mut fields = Map::new();
        let mut put = |key: &str, value: Value| {
            fields.insert(key.to_owned(), value);
        };
        put("_tag", tag.into());
        put("operation", self.operation.into());
        put("environmentId", self.scope.environment_id.clone().into());
        put("threadId", self.scope.thread_id.clone().into());
        put(
            "providerSessionId",
            self.scope.provider_session_id.clone().into(),
        );
        put(
            "providerInstanceId",
            self.scope.provider_instance_id.clone().into(),
        );
        put("clientId", CLIENT_ID.into());
        put("connectionId", self.connection_id.into());
        put("requestId", self.request_id.into());
        if let Some(tab_id) = self.tab_id {
            put("tabId", tab_id.into());
        }
        put("timeoutMs", self.timeout_ms.into());
        fields
    }

    fn timed_out(&self) -> Failure {
        const TAG: &str = "PreviewAutomationTimeoutError";
        Failure {
            tag: TAG.to_owned(),
            message: format!(
                "Preview automation {} timed out after {}ms.",
                self.operation, self.timeout_ms
            ),
            wire: self.fields(TAG).into(),
        }
    }
}

fn truncated(reason: &str) -> &str {
    let mut units = 0;
    for (at, c) in reason.char_indices() {
        units += c.len_utf16();
        if units > MAX_REASON {
            return &reason[..at];
        }
    }
    reason
}

fn kind_of(detail: &Value) -> &'static str {
    match detail {
        Value::Null => "null",
        Value::Array(_) => "array",
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Object(_) => "object",
    }
}

fn positive(value: &Value) -> Option<u64> {
    value.as_u64().filter(|number| *number > 0)
}

fn control_message(reason: &str) -> Option<&'static str> {
    let message = match reason {
        "agentMismatch" => {
            "This browser tab belongs to another agent session or a human. Open your own tab."
        }
        "unclaimedTab" => {
            "This tab has no agent owner. Ask the user to close it in the browser panel."
        }
        "humanControl" => "A human controls this browser tab. Wait until they release control.",
        "tabRequired" => {
            "Multiple browser tabs belong to this session. Pass a tabId from preview_open or from the tabs listed by preview_status."
        }
        "dialogPending" => {
            "A browser dialog is pending. Read preview_status and resolve it with preview_dialog."
        }
        "tabLimit" => {
            "Too many server browser tabs are open. Close one with t3_preview_close, or reuse a tabId from preview_status tabs."
        }
        "closed" => "This browser tab is closed. Call preview_open.",
        "interrupted" => "Browser control changed. Take a fresh snapshot before trying again.",
        _ => return None,
    };
    Some(message)
}

/// `classifyResponseError`: the error of a known kind, with the message its
/// class writes.
fn classify(context: &Context<'_>, error: &HostError) -> Failure {
    let operation = context.operation;
    let detail = error.detail.as_ref();
    let member = |name: &str| detail.and_then(|detail| detail.get(name));
    let tag = match error.tag.as_str() {
        known @ ("PreviewAutomationTabNotFoundError"
        | "PreviewAutomationTimeoutError"
        | "PreviewAutomationControlInterruptedError"
        | "PreviewAutomationInvalidSelectorError"
        | "PreviewAutomationTargetNotEditableError"
        | "PreviewAutomationResultTooLargeError") => known,
        "PreviewAutomationUnavailableError" => "PreviewAutomationRemoteUnavailableError",
        _ => "PreviewAutomationExecutionError",
    };
    let mut fields = context.fields(tag);
    let mut cause = json!({ "_tag": error.tag, "message": error.message });
    if let Some(detail) = detail {
        cause["detail"] = detail.clone();
    }
    fields.insert("remoteTag".to_owned(), error.tag.clone().into());
    fields.insert(
        "remoteMessageLength".to_owned(),
        js::utf16_len(&error.message).into(),
    );
    if let Some(detail) = detail {
        fields.insert("remoteDetailKind".to_owned(), kind_of(detail).into());
    }
    fields.insert("cause".to_owned(), cause);
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };

    let message = match tag {
        "PreviewAutomationTabNotFoundError" => match context.tab_id {
            Some(tab_id) => format!(
                "Preview tab {tab_id} was not found for {operation}. Omit tabId to use the current tab, or call preview_open."
            ),
            None => {
                format!("No active preview tab was found for {operation}. Call preview_open first.")
            }
        },
        "PreviewAutomationTimeoutError" => {
            let remote = member("timeoutMs").and_then(positive);
            let after = remote.map_or(context.timeout_ms, |ms| ms.min(context.timeout_ms));
            let mut message = format!("Preview automation {operation} timed out after {after}ms.");
            put("timeoutMs", after.into());
            let stages: Vec<&str> = member("pendingStages")
                .filter(|_| remote.is_some())
                .and_then(Value::as_array)
                .map(|stages| stages.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if !stages.is_empty() {
                message.push_str(&format!(" Waiting for: {}.", stages.join(", ")));
                put("pendingStages", json!(stages));
            }
            if let Some(reason) = member("reason").and_then(Value::as_str) {
                let reason = truncated(reason);
                message.push(' ');
                message.push_str(reason);
                put("reason", reason.into());
            }
            message
        }
        "PreviewAutomationControlInterruptedError" => {
            let reason = detail.and_then(Value::as_str);
            match reason.and_then(|reason| Some((reason, control_message(reason)?))) {
                Some((reason, told)) => {
                    put("reason", reason.into());
                    told.to_owned()
                }
                None => {
                    format!("Preview automation {operation} was interrupted on client {CLIENT_ID}.")
                }
            }
        }
        "PreviewAutomationInvalidSelectorError" => {
            let stale = member("staleRef") == Some(&Value::Bool(true));
            if let Some((kind, length)) = context.selector {
                put("selectorKind", kind.into());
                put("selectorLength", length.into());
            }
            if stale {
                put("staleRef", true.into());
                "This element ref is stale. Navigation, dialogs, and new snapshots replace refs; take a fresh snapshot and use its refs.".to_owned()
            } else if let Some((kind, length)) = context.selector {
                let guidance = if kind == "locator" {
                    "Use aria-ref=<ref> from the latest snapshot or a Playwright role/text selector; put CSS in selector."
                } else {
                    "selector takes CSS; use locator for aria-ref=<ref>, role, or text targets."
                };
                format!(
                    "Preview automation {operation} received an invalid {kind} ({length} characters). {guidance}"
                )
            } else {
                format!("Preview automation {operation} received an invalid selector.")
            }
        }
        "PreviewAutomationTargetNotEditableError" => {
            let remote_kind = member("selectorKind")
                .and_then(Value::as_str)
                .filter(|kind| matches!(*kind, "focused-element" | "locator" | "selector"));
            let kind = remote_kind.or(context.selector.map(|(kind, _)| kind));
            let length = member("selectorLength").and_then(Value::as_u64).or(context
                .selector
                .and_then(|(_, length)| u64::try_from(length).ok()));
            if let Some(kind) = kind {
                put("selectorKind", kind.into());
            }
            if let Some(length) = length {
                put("selectorLength", length.into());
            }
            match (kind, length) {
                (Some("focused-element"), _) => {
                    format!("Preview automation {operation} requires an editable focused element.")
                }
                (Some(kind), Some(length)) => format!(
                    "Preview automation {operation} requires an editable {kind} ({length} characters)."
                ),
                _ => format!("Preview automation {operation} requires an editable target."),
            }
        }
        "PreviewAutomationResultTooLargeError" => match member("maximumBytes").and_then(positive) {
            Some(maximum) => {
                put("maximumBytes", maximum.into());
                format!(
                    "Preview automation {operation} produced a result larger than {maximum} bytes."
                )
            }
            None => format!("Preview automation {operation} produced a result that is too large."),
        },
        "PreviewAutomationRemoteUnavailableError" => {
            format!("Preview automation {operation} is unavailable on client {CLIENT_ID}.")
        }
        _ => {
            let reason = truncated(&error.message);
            put("reason", reason.into());
            format!("Preview automation {operation} failed: {reason}")
        }
    };
    Failure {
        tag: tag.to_owned(),
        message,
        wire: fields.into(),
    }
}

fn selector_of(input: &Value) -> Option<(&'static str, usize)> {
    ["locator", "selector"].into_iter().find_map(|kind| {
        let text = input.get(kind)?.as_str()?;
        Some((kind, js::utf16_len(text)))
    })
}

impl Broker {
    #[must_use]
    pub fn new(host: Arc<dyn Host>, clock: Arc<dyn Clock>, connection_id: String) -> Self {
        Self {
            host,
            clock,
            connection_id,
            calls: AtomicU64::new(0),
            current: Mutex::default(),
        }
    }

    fn current(&self) -> MutexGuard<'_, HashMap<String, Current>> {
        self.current.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the tab the session works on now, unless a newer call did.
    /// `replacing` leaves it alone if the session has moved to another tab.
    fn remember(
        &self,
        session: &str,
        sequence: u64,
        tab_id: Option<&str>,
        replacing: Option<&str>,
    ) {
        let mut current = self.current();
        let Some(held) = current.get_mut(session) else {
            return;
        };
        if held.sequence.is_some_and(|newer| newer > sequence)
            || replacing.is_some_and(|old| held.tab_id.as_deref() != Some(old))
        {
            return;
        }
        held.tab_id = tab_id.map(str::to_owned);
        held.sequence = Some(sequence);
    }

    pub async fn invoke(&self, scope: &Scope, ask: Ask) -> Outcome {
        let session = scope.agent_session_id();
        let sequence = self.calls.fetch_add(1, Ordering::Relaxed);
        let tab_id = {
            let mut current = self.current();
            let held = current.entry(session.clone()).or_default();
            ask.tab_id.clone().or_else(|| held.tab_id.clone())
        };
        let timeout_ms = ask.timeout_ms.unwrap_or(match ask.operation {
            Operation::Open => OPEN_TIMEOUT,
            _ => DEFAULT_TIMEOUT,
        });
        let request_id = format!("preview-{sequence}");
        let selector = selector_of(&ask.input);
        let request = Request {
            request_id: request_id.clone(),
            thread_id: scope.thread_id.clone(),
            tab_id: tab_id.clone(),
            tab_id_explicit: ask.tab_id.is_some(),
            agent_session_id: session.clone(),
            operation: ask.operation,
            input: ask.input.clone(),
            timeout_ms,
        };
        // On its own: the browser finishes what it began, told in time or not.
        let host = Arc::clone(&self.host);
        let answering = tokio::spawn(async move { host.answer(request).await });
        let grace = if ask.keeps_tab { RESPONSE_GRACE } else { 0 };
        let limit = Duration::from_millis(timeout_ms.saturating_add(grace));
        let answer = timeout(&*self.clock, limit, answering).await;

        let mut context = Context {
            operation: ask.operation.name(),
            scope,
            connection_id: &self.connection_id,
            request_id: &request_id,
            tab_id: tab_id.as_deref(),
            timeout_ms,
            selector,
        };
        let answer = match answer {
            None => Err(context.timed_out()),
            Some(Err(died)) => Err(classify(&context, &HostError::execution(died))),
            Some(Ok(Ok(result))) => Ok(result),
            Some(Ok(Err(error))) => {
                // The tab was the one remembered: not named, and dropped.
                if ask.tab_id.is_none()
                    && error.tag == "PreviewAutomationTabNotFoundError"
                    && let Some(gone) = context.tab_id.take()
                    && ask.keeps_tab
                {
                    self.remember(&session, sequence, None, Some(gone));
                }
                Err(classify(&context, &error))
            }
        };
        if let Ok(result) = &answer
            && ask.keeps_tab
        {
            if ask.operation == Operation::Close {
                if let Some(closed) = tab_id.as_deref() {
                    self.remember(&session, sequence, None, Some(closed));
                }
            } else {
                match result.get("tabId") {
                    Some(Value::Null) => self.remember(&session, sequence, None, None),
                    Some(Value::String(tab)) if !tab.is_empty() => {
                        self.remember(&session, sequence, Some(tab), None);
                    }
                    Some(_) => {}
                    None => {
                        if let Some(named) = ask.tab_id.as_deref() {
                            self.remember(&session, sequence, Some(named), None);
                        }
                    }
                }
            }
        }
        Outcome {
            result: answer,
            tab_id,
        }
    }
}
