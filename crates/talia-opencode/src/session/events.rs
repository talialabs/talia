//! What the server says happens (`GET /event`, `routeEvent` of `adapter.ts`).
//! One task reads the events and handles them one at a time.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_agent_names::{stored_label, stored_server};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::*;
use talia_prims::UuidSource;

use super::open::Server;
use super::records::{self, Ending};
use super::requests::Asked;
use super::wake::Held;
use super::{Action, CatalogModel, Out, Shared, Signal, State, Turn, parse_model, record};
use crate::client::{Broken, ClientError, Events};
use crate::usage::{Ownership, Step};

/// OpenCode 1.x sends a delta per chunk of the model; running text is sent at
/// most this often.
const COALESCE: i64 = 50;

/// A prompt OpenCode has taken while the session went idle: whether it is at
/// work on it has to be asked.
pub(super) struct Reconcile {
    pub native: String,
    pub generation: u64,
}

/// Connects to the server's events and reads them until the session ends.
pub(super) async fn start(shared: &Arc<Shared>) -> Result<(), ClientError> {
    let events = shared.client.events().await?;
    let exit = match &*shared.server.lock().unwrap_or_else(|it| it.into_inner()) {
        Some(Server::Owned { server, .. }) => Some(server.serving.exit()),
        _ => None,
    };
    if let Some(exit) = exit {
        // Beside the reader: one that waits for a broken stream to come back
        // would never see it.
        let shared = Arc::clone(shared);
        tokio::spawn(async move {
            tokio::select! {
                () = shared.ended.cancelled() => {}
                code = exit => shared.exited(code),
            }
        });
    }
    tokio::spawn(read(Arc::clone(shared), events));
    Ok(())
}

async fn read(shared: Arc<Shared>, mut events: Events) {
    let mut broken = 0_u32;
    loop {
        let clock = &shared.instance.host.env.clock;
        let due = shared.lock().text_due;
        let held = due.map(|due| {
            let wait = u64::try_from(due - clock.now_millis()).unwrap_or(0);
            clock.sleep(Duration::from_millis(wait))
        });
        tokio::select! {
            () = shared.ended.cancelled() => return,
            () = async {
                match held {
                    Some(held) => held.await,
                    None => std::future::pending().await,
                }
            } => shared.update(|state, out| state.flush_text(None, out)),
            () = shared.changed.notified() => {}
            next = events.next() => match next {
                Some(Ok(event)) => {
                    broken = 0;
                    shared.client.heard(&event);
                    shared.take(&event).await;
                }
                // The connection broke: opened again, as the SDK does.
                Some(Err(Broken)) => loop {
                    let wait = 3_000_u64.saturating_mul(1 << broken.min(4)).min(30_000);
                    broken += 1;
                    tokio::select! {
                        () = shared.ended.cancelled() => return,
                        () = clock.sleep(Duration::from_millis(wait)) => {}
                    }
                    let opened = tokio::select! {
                        () = shared.ended.cancelled() => return,
                        opened = shared.client.events() => opened,
                    };
                    if let Ok(again) = opened {
                        events = again;
                        break;
                    }
                },
                None => {
                    shared.stream_ended();
                    return;
                }
            }
        }
    }
}

pub(super) fn transport(detail: &str) -> ProviderFailure {
    records::failure(detail, FailureClass::TransportError, None, None, None)
}

/// OpenCode stores `<none>` when it cannot read the answer of the model's
/// provider (`readableProviderErrorMessage`).
pub(crate) fn readable(
    message: Option<&str>,
    status: Option<i64>,
    body: Option<&str>,
) -> Option<String> {
    let text = message.map(talia_prims::js::trim).unwrap_or_default();
    if !text.is_empty() && talia_prims::js::to_lower_case(text) != "<none>" {
        return Some(text.to_owned());
    }
    regex!(TITLE, r"(?i)<title[^>]*>([^<]*)</title>");
    let title = body
        .and_then(|body| TITLE.captures(body))
        .map(|found| {
            let words = found[1].split(talia_prims::js::is_js_whitespace);
            words
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|title| !title.is_empty());
    match (title, status) {
        (Some(title), Some(status)) => Some(format!("{title} (HTTP {status}).")),
        (Some(title), None) => Some(title),
        (None, Some(status)) => Some(format!(
            "The model provider failed the request (HTTP {status})."
        )),
        (None, None) => (!text.is_empty()).then(|| {
            "The model provider failed the request and did not include an error message.".to_owned()
        }),
    }
}

pub(crate) fn is_usage_limit(message: &str) -> bool {
    regex!(HIT, r"^You've hit your [^\n·]*(?-u:\b)limit(?-u:\b)");
    regex!(
        WORDS,
        r"(?i)(?-u:\b)(?:usage|rate)[ _-]?limit(?-u:\b)|(?-u:\b)too[ _]many[ _]requests(?-u:\b)|(?-u:\b)quota(?-u:\b)|(?-u:\b)usage exceeded(?-u:\b)|(?-u:\b)free messages(?-u:\b)"
    );
    HIT.is_match(message) || WORDS.is_match(message)
}

/// The time a message says the limit resets, when it names its offset.
pub(crate) fn reset_at(message: &str) -> Option<String> {
    regex!(
        AT,
        r"(?i)(?-u:\b)Resets at ([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(?:Z|[+-][0-9]{2}:[0-9]{2}))\.?\s*$"
    );
    AT.captures(message).map(|found| found[1].to_owned())
}

/// The failure of a `session.error`.
fn session_failure(error: &Value) -> ProviderFailure {
    let name = error["name"].as_str();
    let data = &error["data"];
    let status = data["statusCode"].as_i64();
    let message = if error.is_null() {
        "OpenCode session failed without an error payload.".to_owned()
    } else {
        readable(
            data["message"].as_str(),
            status,
            data["responseBody"].as_str(),
        )
        .or_else(|| name.map(str::to_owned))
        .unwrap_or_default()
    };
    let limited = match name {
        Some("APIError") => {
            status == Some(429) || (status != Some(402) && is_usage_limit(&message))
        }
        Some("UnknownError") => is_usage_limit(&message),
        _ => false,
    };
    let (class, reset) = if limited {
        (FailureClass::UsageLimit, reset_at(&message))
    } else {
        (FailureClass::ProviderError, None)
    };
    records::failure(&message, class, name, None, reset.as_deref())
}

/// After a step of a thread's own turn, while a background compaction may
/// start from it. The window is what was read already.
fn report_usage(
    reports: bool,
    catalog: &HashMap<String, Option<CatalogModel>>,
    turn: &Turn,
    out: &mut Out,
) {
    if !reports || !turn.is_root {
        return;
    }
    let model = turn.selection.model.to_string();
    let entry =
        parse_model(&model).and_then(|(provider, name)| catalog.get(&format!("{provider}/{name}")));
    let window = entry
        .and_then(Option::as_ref)
        .and_then(|entry| entry.window);
    records::running_usage(turn, out, window);
}

/// Which held text must be sent before an event: `None` for events that send
/// nothing, one session's for its own records, else all.
fn flushes(kind: &str, properties: &Value) -> Option<Option<String>> {
    let of = |value: &Value| Some(value.as_str().map(str::to_owned));
    match kind {
        "message.part.updated" => of(&properties["part"]["sessionID"]),
        "message.updated" | "todo.updated" | "session.compacted" => of(&properties["sessionID"]),
        "session.status" | "session.idle" | "session.error" | "session.deleted"
        | "permission.asked" | "question.asked" | "permission.replied" | "question.replied"
        | "question.rejected" => Some(None),
        _ => None,
    }
}

impl Shared {
    /// One event of the server, as it came: held when its session works
    /// without a turn.
    async fn take(self: &Arc<Self>, event: &Value) {
        let _order = self.order.lock().await;
        self.accept_event(event).await;
    }

    /// The same for a caller that holds the order.
    pub(super) async fn accept_event(self: &Arc<Self>, event: &Value) {
        let held = self.lock().hold(event);
        match held {
            Held::No => self.handle(event, false).await,
            Held::Yes => {}
            Held::Offer(offer) => self.offer(offer),
        }
    }

    /// `routeEvent`. `inherited` marks what OpenCode did for itself in the
    /// thread's session before a turn with a prompt of its own: its end is not
    /// that turn's, and its replies do not answer the prompt.
    pub(super) async fn handle(self: &Arc<Self>, event: &Value, inherited: bool) {
        let kind = event["type"].as_str().unwrap_or_default();
        let properties = &event["properties"];
        if inherited && matches!(kind, "session.status" | "session.idle" | "session.error") {
            return;
        }
        match kind {
            "permission.asked" => {
                self.ask(Asked::Permission(properties.clone()), event).await;
                return;
            }
            "question.asked" => {
                self.ask(Asked::Question(properties.clone()), event).await;
                return;
            }
            "message.part.updated" => {
                let part = &properties["part"];
                if part["tool"] == "task" {
                    self.child_named(part).await;
                }
                self.learn_servers(part).await;
            }
            "session.created" => {
                self.lock().relate(&properties["info"]);
                self.child_created(&properties["info"]).await;
            }
            "session.updated" => self.lock().relate(&properties["info"]),
            "session.deleted" => {
                if let Some(id) = properties["info"]["id"].as_str() {
                    self.lock().children.remove(id);
                }
            }
            "message.updated" => self.child_position(&properties["info"]).await,
            _ => {}
        }
        // A turn that ends needs the model's context window.
        let ends = matches!(kind, "session.idle" | "session.error")
            || (kind == "session.status" && properties["status"]["type"] == "idle");
        let window = match properties["sessionID"].as_str() {
            Some(native) if ends => self.window(native).await,
            _ => None,
        };
        let uuids = &*self.instance.host.env.uuids;
        let reports = self.compacts_beside();
        let reconcile = self.update(|state, out| {
            state.reports_usage = reports;
            state.route(event, inherited, window, uuids, out)
        });
        if let Some(reconcile) = reconcile {
            tokio::spawn(Arc::clone(self).reconcile(reconcile));
        }
    }

    /// The model's entry, when the turn of a session is about to count it.
    pub(super) async fn window(&self, native: &str) -> Option<CatalogModel> {
        let model = {
            let state = self.lock();
            let turn = state.threads.get(native)?.turn.as_ref()?;
            turn.usage.last.as_ref()?;
            turn.selection.model.to_string()
        };
        self.catalog_model(&model).await
    }

    /// A tool named like an MCP server's: which servers there are is asked once
    /// a turn.
    async fn learn_servers(&self, part: &Value) {
        let name = part["tool"].as_str().unwrap_or_default();
        let Some(native) = part["sessionID"].as_str() else {
            return;
        };
        if part["type"] != "tool" || !records::may_be_of_server(name) {
            return;
        }
        let known = |state: &State| {
            let turn = state.threads.get(native).and_then(|it| it.turn.as_ref());
            turn.is_none_or(|turn| turn.mcp_servers.is_some())
        };
        if known(&self.lock()) {
            return;
        }
        let asked = self.client.get("/mcp");
        let clock = &*self.instance.host.env.clock;
        let answer = talia_prims::timeout(clock, Duration::from_secs(1), asked).await;
        let Some(Ok(Value::Object(servers))) = answer else {
            return;
        };
        let names = servers.keys().map(|name| stored_server(name).to_owned());
        let names = names.collect();
        if let Some(thread) = self.lock().threads.get_mut(native)
            && let Some(turn) = thread.turn.as_mut()
        {
            turn.mcp_servers = Some(names);
        }
    }

    /// A subagent from before talia started goes on: where its new turn
    /// stands is counted from what it was asked (`storedUserMessagePosition`).
    async fn child_position(&self, message: &Value) {
        let (Some(native), Some(id)) = (message["sessionID"].as_str(), message["id"].as_str())
        else {
            return;
        };
        if message["role"] != "user" {
            return;
        }
        let unknown = |state: &State| {
            let thread = state.threads.get(native);
            thread.is_some_and(|thread| {
                thread.turn.is_none()
                    && thread
                        .child
                        .as_ref()
                        .is_some_and(|it| it.next_turn.is_none())
            })
        };
        if !unknown(&self.lock()) {
            return;
        }
        let path = format!("/session/{native}/message");
        let listed = match self.client.get(&path).await {
            Ok(listed) => listed,
            Err(error) => {
                tracing::warn!(status = error.status, "could not count a subagent's turns");
                return;
            }
        };
        let asked = listed
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["info"]["role"] == "user")
            .map(|entry| entry["info"]["id"].as_str())
            .collect::<Vec<_>>();
        let at = asked.iter().position(|it| *it == Some(id));
        let at = i64::try_from(at.unwrap_or(asked.len())).unwrap_or(0) + 1;
        if let Some(thread) = self.lock().threads.get_mut(native)
            && let Some(child) = thread.child.as_mut()
        {
            child.next_turn = Some(at);
        }
    }

    /// The thread's session a session of OpenCode belongs to: itself, or an
    /// ancestor.
    async fn owner(&self, native: &str) -> Option<String> {
        let mut at = native.to_owned();
        for _ in 0..5 {
            if self.lock().threads.contains_key(&at) {
                return Some(at);
            }
            let session = self.client.get(&format!("/session/{at}")).await.ok()?;
            at = session["parentID"].as_str()?.to_owned();
        }
        None
    }

    async fn ask(self: &Arc<Self>, asked: Asked, event: &Value) {
        let session = asked.payload()["sessionID"].as_str().unwrap_or_default();
        let uuid = self.instance.host.env.uuids.v4();
        let show = |owner: Option<String>, asked: Asked| {
            self.update(|state, out| {
                if let Some((_, flush)) = flushes(
                    event["type"].as_str().unwrap_or_default(),
                    &event["properties"],
                )
                .map(|flush| ((), flush))
                {
                    state.flush_text(flush.as_deref(), out);
                }
                owner.is_some_and(|owner| {
                    state.show_request(&owner, asked, &uuid, &self.session_id, out)
                })
            })
        };
        let owner = self.owner(session).await;
        let mut ours = owner.is_some();
        if show(owner, asked.clone()) {
            return;
        }
        // A subagent's question can come before its parent is known.
        let shared = Arc::clone(self);
        let session = session.to_owned();
        tokio::spawn(async move {
            let clock = Arc::clone(&shared.instance.host.env.clock);
            for retry in 0..5 {
                let wait = 200_u64.saturating_mul(1 << retry).min(2_000);
                tokio::select! {
                    () = shared.ended.cancelled() => return,
                    () = clock.sleep(Duration::from_millis(wait)) => {}
                }
                let Some(owner) = shared.owner(&session).await else {
                    continue;
                };
                ours = true;
                let uuid = shared.instance.host.env.uuids.v4();
                let session_id = shared.session_id.clone();
                let asked = asked.clone();
                if shared
                    .update(|state, out| state.show_request(&owner, asked, &uuid, &session_id, out))
                {
                    return;
                }
            }
            // No turn takes it, and OpenCode would wait for ever. A turn it
            // started by itself is one such.
            if ours {
                shared.refuse(&asked).await;
            }
        });
    }

    /// Answers a question or request with no.
    async fn refuse(&self, asked: &Asked) {
        let Some(id) = asked.payload()["id"].as_str() else {
            return;
        };
        let (path, body) = match asked {
            Asked::Permission(_) => (
                format!("/permission/{id}/reply"),
                Some(json!({"reply": "reject"})),
            ),
            Asked::Question(_) => (format!("/question/{id}/reject"), None),
        };
        if let Err(error) = self.client.post(&path, body.as_ref()).await {
            tracing::warn!(
                status = error.status,
                "could not refuse a request of OpenCode"
            );
        }
    }

    /// Asks whether the session is at work on a prompt whose idle came first.
    pub(super) async fn reconcile(self: Arc<Self>, of: Reconcile) {
        let current = |state: &State| {
            let turn = state.threads.get(&of.native)?.turn.as_ref()?;
            (!turn.interrupted
                && turn.admission.pending
                && turn.admission.generation == of.generation)
                .then_some(turn.admission.status_sequence)
        };
        let started = {
            let mut state = self.lock();
            let turn = state
                .threads
                .get_mut(&of.native)
                .and_then(|it| it.turn.as_mut());
            match turn {
                Some(turn) if turn.admission.reconciling != Some(of.generation) => {
                    turn.admission.reconciling = Some(of.generation);
                    true
                }
                _ => false,
            }
        };
        if !started {
            return;
        }
        let clock = Arc::clone(&self.instance.host.env.clock);
        loop {
            let Some(sequence) = current(&self.lock()) else {
                break;
            };
            let asked = self.busy(&of.native);
            let busy = talia_prims::timeout(&*clock, Duration::from_secs(10), asked).await;
            let busy = busy.and_then(Result::ok);
            let window = self.window(&of.native).await;
            let over = self.update(|state, out| {
                let Some(now) = current(state) else {
                    return true;
                };
                let Some(busy) = busy else {
                    return false;
                };
                if now != sequence {
                    return false;
                }
                let turn = state
                    .threads
                    .get_mut(&of.native)
                    .and_then(|it| it.turn.as_mut());
                if let Some(turn) = turn {
                    turn.admission.pending = false;
                }
                if !busy {
                    state.finalize(&of.native, out, Ending::of("completed"), window);
                }
                true
            });
            if over {
                break;
            }
            tokio::select! {
                () = self.ended.cancelled() => return,
                () = clock.sleep(Duration::from_millis(250)) => {}
            }
        }
        if let Some(thread) = self.lock().threads.get_mut(&of.native)
            && let Some(turn) = thread.turn.as_mut()
            && turn.admission.reconciling == Some(of.generation)
        {
            turn.admission.reconciling = None;
        }
    }

    /// The server's events are over: the session can do nothing more.
    fn stream_ended(&self) {
        let detail = "OpenCode event stream ended unexpectedly.";
        self.update(|state, out| {
            state.lose(detail, out);
            state.close_events();
        });
    }

    /// The server talia started is gone.
    fn exited(&self, code: Option<i32>) {
        // Upstream reads 0 for a server a signal ended.
        let code = code.unwrap_or(0);
        let detail = format!("OpenCode server exited unexpectedly ({code}).");
        self.update(|state, out| {
            if !state.closing {
                state.lose(&detail, out);
            }
        });
    }
}

impl State {
    /// Ends every turn because the server cannot be heard.
    fn lose(&mut self, detail: &str, out: &mut Out) {
        if self.closing {
            return;
        }
        self.lost = Some(transport(detail));
        self.session_status("error", Some(json!(detail)), out);
        // No run can take what these hold.
        self.drop_wakes();
        let working: Vec<String> = self.threads.keys().cloned().collect();
        for native in working {
            let ending = Ending {
                status: "failed",
                failure: Some(transport(detail)),
                broken: true,
            };
            self.finalize(&native, out, ending, None);
            self.settle_subagents(&native, Some("failed"), out);
        }
    }

    /// Sends the text that waits, of one session or of all.
    pub(super) fn flush_text(&mut self, only: Option<&str>, out: &mut Out) {
        for (native, thread) in &mut self.threads {
            if only.is_some_and(|only| only != native) {
                continue;
            }
            if let Some(turn) = thread.turn.as_mut()
                && let Some(part) = turn.held_text.take()
            {
                records::text_part(turn, out, &part, false);
            }
        }
        let waits = |thread: &super::NativeThread| {
            thread
                .turn
                .as_ref()
                .is_some_and(|turn| turn.held_text.is_some())
        };
        if !self.threads.values().any(waits) {
            self.text_due = None;
        }
    }

    /// Whether OpenCode works, as it says it, for the sessions of this one.
    fn note_busy(&mut self, session: &str, busy: bool) {
        if !busy {
            self.busy.remove(session);
        } else if self.threads.contains_key(session) || self.related.contains_key(session) {
            self.busy.insert(session.to_owned());
        }
    }

    /// `message.updated`
    fn message(&mut self, properties: &Value, admits: bool, out: &mut Out) -> Option<Reconcile> {
        let native = properties["sessionID"].as_str()?.to_owned();
        let message = &properties["info"];
        let id = message["id"].as_str()?.to_owned();
        let role = message["role"].as_str()?.to_owned();
        // A message of the user's side in a subagent's session starts a turn.
        let thread = self.threads.get(&native)?;
        if role == "user" && !thread.user_messages.contains(&id) {
            self.child_turn(&native, message, out);
        }
        let thread = self.threads.get_mut(&native)?;
        thread.roles.insert(id.clone(), role.clone());
        let mut reconcile = None;
        if role == "assistant" {
            if let Some(turn) = thread.turn.as_mut() {
                let usage = &mut turn.usage;
                let prior = usage.replies.get(&id).copied();
                let ownership = match prior {
                    Some(known) if known != Ownership::Unknown => known,
                    _ => match message["parentID"].as_str().filter(|it| !it.is_empty()) {
                        None => Ownership::Unknown,
                        Some(parent) if usage.prompts.contains(parent) => Ownership::Owned,
                        Some(_) => Ownership::Other,
                    },
                };
                usage.replies.insert(id.clone(), ownership);
                if ownership != Ownership::Unknown
                    && let Some(steps) = usage.waiting.remove(&id)
                    && ownership == Ownership::Owned
                {
                    for step in steps.values() {
                        usage.count(step);
                    }
                    report_usage(self.reports_usage, &self.catalog, turn, out);
                }
            }
        } else {
            if let Some(receipt) = self.receipts.get(&id) {
                receipt.send_replace(true);
            }
            let new = !thread.user_messages.contains(&id);
            if new {
                thread.user_messages.push(id.clone());
            }
            if let Some(turn) = thread.turn.as_mut()
                && turn
                    .admission_message
                    .as_ref()
                    .is_none_or(|admitted| *admitted == id)
            {
                turn.usage.prompts.insert(id.clone());
                if turn.native_user_message.is_none() {
                    turn.native_user_message = Some(id.clone());
                    records::provider_turn(turn, out, "running", None, false, None);
                }
                if turn.admission.pending
                    && turn.admission.advance(Signal::UserMessage) == Action::ReconcileIdle
                {
                    reconcile = Some(Reconcile {
                        native: native.clone(),
                        generation: turn.admission.generation,
                    });
                }
            }
        }
        // A completed reply: the server may have given the prompt another id.
        if role == "assistant"
            && !message["time"]["completed"].is_null()
            && let Some(turn) = thread.turn.as_mut()
        {
            let parent = message["parentID"].as_str().unwrap_or_default();
            if admits && !turn.prior_wake_prompts.contains(parent) {
                turn.admission.advance(Signal::AssistantCompleted);
            }
            let parts = turn.message_parts.get(&id).cloned().unwrap_or_default();
            for part in parts {
                records::text_part(turn, out, &part, true);
            }
        }
        reconcile
    }

    /// `message.part.updated`
    fn part(&mut self, part: &Value, out: &mut Out) {
        let Some(native) = part["sessionID"].as_str() else {
            return;
        };
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        let message = part["messageID"].as_str().unwrap_or_default();
        let by_user = thread.roles.get(message).is_some_and(|role| role == "user");
        let known_role = thread.roles.contains_key(message);
        let Some(turn) = thread.turn.as_mut() else {
            return;
        };
        let kind = part["type"].as_str().unwrap_or_default();
        if kind == "text" && by_user {
            if !turn.is_root {
                Self::child_prompt(turn, part, out);
            }
            return;
        }
        let id = part["id"].as_str().unwrap_or_default();
        if kind == "step-finish" {
            let usage = &mut turn.usage;
            let step = Step::of(part);
            match usage.replies.get(message).copied() {
                Some(Ownership::Owned) => {
                    if usage.count(&step) {
                        report_usage(self.reports_usage, &self.catalog, turn, out);
                    }
                }
                Some(Ownership::Unknown) => {
                    let waiting = usage.waiting.entry(message.to_owned()).or_default();
                    waiting.insert(id.to_owned(), step);
                }
                None if !known_role => {
                    let waiting = usage.waiting.entry(message.to_owned()).or_default();
                    waiting.insert(id.to_owned(), step);
                }
                _ => {}
            }
            return;
        }
        if kind == "tool" {
            if let (Some(call), Some(tool)) = (part["callID"].as_str(), part["tool"].as_str()) {
                let tool = stored_label(tool).into_owned();
                turn.tool_names.insert(call.to_owned(), tool);
            }
            records::settle_retry(turn, out);
            let tool = part["tool"].as_str().unwrap_or_default();
            if talia_prims::js::to_lower_case(tool) == "task" {
                let native = native.to_owned();
                self.subagent_part(&native, part, None, out);
            } else {
                records::tool_part(turn, out, part);
            }
            return;
        }
        turn.parts.insert(id.to_owned(), part.clone());
        let of_message = turn.message_parts.entry(message.to_owned()).or_default();
        if !of_message.iter().any(|it| it == id) {
            of_message.push(id.to_owned());
        }
        if kind == "text" || kind == "reasoning" {
            records::text_part(turn, out, id, false);
        }
    }

    /// `message.part.delta`
    fn delta(&mut self, properties: &Value, out: &mut Out) {
        let delta = properties["delta"].as_str().unwrap_or_default();
        if properties["field"] != "text" || delta.is_empty() {
            return;
        }
        let (Some(native), Some(id)) = (
            properties["sessionID"].as_str(),
            properties["partID"].as_str(),
        ) else {
            return;
        };
        let now = out.now;
        let Some(turn) = self.threads.get_mut(native).and_then(|it| it.turn.as_mut()) else {
            return;
        };
        let Some(part) = turn.parts.get_mut(id) else {
            return;
        };
        if part["type"] != "text" && part["type"] != "reasoning" {
            return;
        }
        let mut text = part["text"].as_str().unwrap_or_default().to_owned();
        text.push_str(delta);
        part["text"] = json!(text);
        let part = part.clone();
        // Later deltas of the running part last sent only change its text.
        if !part["time"]["start"].is_null() && part["time"]["end"].is_null() && turn.retry.is_none()
        {
            let started = records::time(&part["time"]["start"], now);
            let key = records::running_key(turn, &part, started);
            if turn.running_node.as_deref() == Some(key.as_str()) {
                turn.held_text = Some(id.to_owned());
                self.text_due.get_or_insert(now.epoch_millis() + COALESCE);
                return;
            }
        }
        if let Some(held) = turn.held_text.take()
            && held != id
        {
            records::text_part(turn, out, &held, false);
        }
        records::text_part(turn, out, id, false);
    }

    /// `session.status` of the retry kind.
    fn retrying(&mut self, native: &str, status: &Value, out: &mut Out) {
        self.thread_changed(native, out, json!({"status": "active"}));
        let now = out.now;
        let Some(turn) = self.threads.get_mut(native).and_then(|it| it.turn.as_mut()) else {
            return;
        };
        let message = readable(status["message"].as_str(), None, None);
        let reason = status["action"]["reason"].as_str();
        let limited = matches!(reason, Some("account_rate_limit" | "free_tier_limit"))
            || is_usage_limit(message.as_deref().unwrap_or_default());
        #[allow(clippy::cast_precision_loss)]
        let now_ms = now.epoch_millis() as f64;
        let next = status["next"].as_f64().unwrap_or(now_ms);
        let reset = message.as_deref().filter(|_| limited).and_then(reset_at);
        let class = if limited {
            FailureClass::UsageLimit
        } else {
            FailureClass::ProviderError
        };
        let mut failure =
            talia_provider::failure::provider_failure(talia_provider::failure::FailureInput {
                message: message.as_deref(),
                code: reason,
                class: Some(class),
                retryable: Some(true),
                reset_at: reset.as_deref(),
                ..Default::default()
            });
        let attempt = status["attempt"]
            .as_f64()
            .map_or(1.0, |it| it.trunc().max(1.0));
        #[allow(clippy::cast_possible_truncation)]
        let retry_record = json!({
            "attempt": attempt as i64,
            "maxAttempts": null,
            "retryDelayMs": (next - now_ms).trunc().max(0.0) as i64,
        });
        let Ok(retry) = record::<ProviderRetry>(out.driver(), retry_record) else {
            return;
        };
        let before = turn.retry.as_ref();
        if failure.class == FailureClass::UsageLimit && failure.reset_at.is_none() {
            failure.reset_at = before.and_then(|it| it.failure.reset_at.clone());
        }
        let started_at = before.map_or(now, |it| it.started_at);
        turn.retry = Some(super::Retry {
            retry,
            failure,
            started_at,
        });
        records::retry(turn, out, "running", None);
    }

    /// The session went idle.
    fn idle(&mut self, native: &str, window: Option<CatalogModel>, out: &mut Out) {
        let Some(turn) = self.threads.get_mut(native).and_then(|it| it.turn.as_mut()) else {
            return;
        };
        // What ended is the work from before the prompt, which goes out now.
        if let Some(prior) = &turn.prior_wake {
            if turn.context_overflow.is_some() {
                self.finalize(native, out, Ending::of("completed"), window);
            } else {
                prior.send_replace(true);
            }
            return;
        }
        if turn.admission.pending {
            turn.admission.advance(Signal::Idle);
            return;
        }
        let status = if turn.interrupted {
            "interrupted"
        } else {
            "completed"
        };
        self.finalize(native, out, Ending::of(status), window);
    }

    /// `session.error`
    fn session_error(&mut self, properties: &Value, window: Option<CatalogModel>, out: &mut Out) {
        let error = &properties["error"];
        let native = properties["sessionID"].as_str();
        let failure = session_failure(error);
        if error["name"] == "ContextOverflowError"
            && let Some(turn) = native
                .and_then(|native| self.threads.get_mut(native))
                .and_then(|it| it.turn.as_mut())
        {
            // OpenCode stays busy and compacts; the turn fails only if it
            // goes idle without.
            turn.context_overflow = Some(failure);
            return;
        }
        let aborted = error["name"] == "MessageAbortedError";
        if let Some(native) = native {
            let outcome = if aborted { "interrupted" } else { "failed" };
            self.error_outcomes.insert(native.to_owned(), outcome);
        }
        let states: Vec<String> = match native {
            None => self
                .threads
                .iter()
                .filter(|(_, thread)| thread.turn.is_some())
                .map(|(native, _)| native.clone())
                .collect(),
            Some(native) => self
                .threads
                .contains_key(native)
                .then(|| native.to_owned())
                .into_iter()
                .collect(),
        };
        // A subagent's failure is its own.
        let of_thread = states
            .iter()
            .any(|it| self.threads.get(it).is_some_and(|it| it.child.is_none()));
        if !aborted && (native.is_none() || of_thread) {
            self.session_status("error", Some(json!(failure.message)), out);
        }
        for state in states {
            let Some(turn) = self.threads.get(&state).and_then(|it| it.turn.as_ref()) else {
                continue;
            };
            // An abort that was asked before this prompt was taken is of the
            // turn before, like its idle.
            if aborted && turn.admission.pending && !turn.interrupted {
                continue;
            }
            let status = if turn.interrupted || aborted {
                "interrupted"
            } else {
                "failed"
            };
            let ending = Ending {
                status,
                failure: Some(failure.clone()),
                broken: native.is_none(),
            };
            self.finalize(&state, out, ending, window.clone());
        }
    }

    /// `routeEvent`
    fn route(
        &mut self,
        event: &Value,
        inherited: bool,
        window: Option<CatalogModel>,
        uuids: &dyn UuidSource,
        out: &mut Out,
    ) -> Option<Reconcile> {
        let kind = event["type"].as_str().unwrap_or_default();
        let properties = &event["properties"];
        if self.text_due.is_some()
            && let Some(only) = flushes(kind, properties)
        {
            self.flush_text(only.as_deref(), out);
        }
        let session = properties["sessionID"].as_str();
        match kind {
            "session.created" => {
                let info = &properties["info"];
                if !info["parentID"].is_null()
                    && let Some(id) = info["id"].as_str()
                {
                    self.unstarted.insert(id.to_owned());
                }
            }
            "session.deleted" => {
                let id = properties["info"]["id"].as_str()?;
                self.related.remove(id);
                self.busy.remove(id);
                self.unstarted.remove(id);
                self.settle_subagents(id, Some("interrupted"), out);
            }
            "server.connected" => {
                if self.connected {
                    for thread in self.threads.values_mut() {
                        if let Some(turn) = thread.turn.as_mut() {
                            turn.usage.broken = true;
                        }
                    }
                }
                self.connected = true;
            }
            "message.updated" => return self.message(properties, !inherited, out),
            "session.compacted" => {
                let native = session?;
                let thread = self.threads.get_mut(native)?;
                let turn = thread.turn.as_mut()?;
                turn.context_overflow = None;
                if records::compaction(turn, out) && thread.record.context_usage.is_some() {
                    self.thread_changed(native, out, json!({"contextUsage": null}));
                }
            }
            "message.part.updated" => self.part(&properties["part"], out),
            "message.part.delta" => self.delta(properties, out),
            "todo.updated" => {
                let native = session?;
                let turn = self.threads.get_mut(native)?.turn.as_mut()?;
                if turn.plan.is_none() {
                    let id = talia_prims::ids::plan(
                        turn.thread.as_str(),
                        out.driver().as_str(),
                        turn.run.as_ref().map(RunId::as_str),
                        &uuids.v4(),
                    );
                    turn.plan = PlanId::try_from(id).ok();
                }
                let todos = properties["todos"].as_array()?;
                records::todo(turn, out, native, todos);
            }
            "permission.replied" | "question.replied" | "question.rejected" => {
                let request = properties["requestID"].as_str()?;
                if self.answered.len() >= 2_048 {
                    self.answered.clear();
                }
                self.answered.insert(request.to_owned());
                let status = if kind == "question.rejected" {
                    "cancelled"
                } else {
                    "resolved"
                };
                self.resolve_request(request, status, out, None);
            }
            "session.status" => {
                let native = session?;
                let status = properties["status"]["type"].as_str();
                self.unstarted.remove(native);
                self.note_busy(native, matches!(status, Some("busy" | "retry")));
                let thread = self.threads.get_mut(native)?;
                if let Some(turn) = thread.turn.as_mut()
                    && turn.admission.pending
                {
                    turn.admission.status_sequence += 1;
                }
                let working = thread.turn.is_some();
                match properties["status"]["type"].as_str() {
                    Some("busy") => {
                        self.thread_changed(native, out, json!({"status": "active"}));
                    }
                    Some("retry") if working => {
                        self.retrying(native, &properties["status"], out);
                    }
                    Some("idle") => {
                        self.idle(native, window, out);
                        self.settle_subagents(native, None, out);
                    }
                    _ => {}
                }
            }
            "session.idle" => {
                let native = session?;
                self.note_busy(native, false);
                self.unstarted.remove(native);
                if let Some(thread) = self.threads.get_mut(native)
                    && let Some(turn) = thread.turn.as_mut()
                    && turn.admission.pending
                {
                    turn.admission.status_sequence += 1;
                }
                self.idle(native, window, out);
                self.settle_subagents(native, None, out);
            }
            "session.error" => self.session_error(properties, window, out),
            _ => {}
        }
        None
    }

    /// Ends the session's event stream.
    pub(super) fn close_events(&mut self) {
        self.out = None;
    }
}
