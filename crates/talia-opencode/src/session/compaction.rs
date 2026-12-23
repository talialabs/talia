//! Compaction in the background (Labs): OpenCode compacts a fork of the session
//! beside the running turn, and the thread moves to that fork between turns
//! (`prepareCompaction`, `applyPreparedCompaction` and
//! `discardPreparedCompaction` of `adapter.ts`).
//!
//! A fork is visible to OpenCode's other clients, so it is used or deleted only
//! while it holds exactly what talia left in it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_model::*;
use talia_provider::{AdapterError, PreparedCompaction};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::{NativeThread, Shared, State, parse_model, patched};
use crate::client::ClientError;

/// OpenCode 1.x's own constants: `COMPACTION_BUFFER` of `session/overflow.ts`
/// and `OUTPUT_TOKEN_MAX` of `provider/transform.ts`.
const COMPACTION_BUFFER: f64 = 20_000.0;
const OUTPUT_TOKEN_MAX: f64 = 32_000.0;
/// Summarizing a large session takes minutes; one still running after this is
/// stuck.
const PREPARE: Duration = Duration::from_secs(20 * 60);
const CALL: Duration = Duration::from_secs(10);
const RETRY: Duration = Duration::from_secs(4);
/// The key, on the message that ends a compacted copy, naming the session it
/// was copied from. OpenCode keeps it, and upstream writes the same.
pub(super) const COMPACTED_FROM: &str = "t3CompactedFrom";

/// What the server's `compaction` setting says.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Config {
    pub auto: Option<bool>,
    pub reserved: Option<f64>,
}

/// A model's limits in the server's catalog.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Limit {
    pub context: f64,
    pub input: Option<f64>,
    pub output: f64,
}

/// Where OpenCode 1.x starts compacting on its own (`session/overflow.ts`);
/// `None` when it never does.
fn auto_compact_threshold(limit: Option<Limit>, config: Config, output_max: f64) -> Option<u64> {
    let limit = limit.filter(|limit| limit.context != 0.0)?;
    if config.auto == Some(false) {
        return None;
    }
    let output = limit.output.min(output_max);
    let output = if output == 0.0 { output_max } else { output };
    let usable = match limit.input.filter(|input| *input != 0.0) {
        Some(input) => {
            input
                - config
                    .reserved
                    .unwrap_or_else(|| COMPACTION_BUFFER.min(output))
        }
        None => limit.context - output,
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (usable > 0.0).then(|| usable.floor() as u64)
}

/// `Number.parseInt`, for `OPENCODE_EXPERIMENTAL_OUTPUT_TOKEN_MAX`.
fn output_token_max(variable: Option<&str>) -> f64 {
    let text = variable.map(talia_prims::js::trim).unwrap_or_default();
    let sign = usize::from(text.starts_with(['+', '-']));
    let digits = text[sign..]
        .chars()
        .take_while(char::is_ascii_digit)
        .count();
    let number = text[..sign + digits].parse::<f64>().unwrap_or(0.0);
    if number == 0.0 {
        OUTPUT_TOKEN_MAX
    } else {
        number
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Ready,
    Discard,
    /// Its compaction has to be stopped first. The summary, once seen.
    Abort(Option<String>),
}

/// A copy talia made and has not handed over.
#[derive(Debug, Clone)]
struct Owned {
    /// What it held when talia last wrote to it.
    snapshot: String,
    phase: Phase,
}

/// A copy the thread was moved to, until turn start has committed the move.
struct Claim {
    snapshot: String,
    source: String,
    thread: NativeThread,
}

/// The copies of one session.
#[derive(Default)]
pub(crate) struct Copies {
    /// One copy is changed at a time: applied, discarded or removed at the end.
    turn: tokio::sync::Mutex<()>,
    /// By the copy's session.
    owned: Mutex<IndexMap<String, Owned>>,
    claimed: Mutex<HashMap<String, Claim>>,
    /// OpenCode reads its config once per server; `None` until read.
    config: Mutex<Option<Config>>,
    /// The preparations under way, and what stops them.
    tasks: TaskTracker,
    stop: CancellationToken,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

fn role(message: &Value) -> &str {
    message["info"]["role"].as_str().unwrap_or_default()
}

fn parts(message: &Value) -> &[Value] {
    message["parts"].as_array().map_or(&[], Vec::as_slice)
}

fn complete(message: &Value) -> bool {
    role(message) == "user" || message["info"]["time"].get("completed").is_some()
}

/// The first messages, all of them when there are fewer.
fn first(messages: &[Value], count: usize) -> &[Value] {
    &messages[..count.min(messages.len())]
}

/// OpenCode can edit a message in place without changing its id.
pub(super) fn snapshot(messages: &[Value]) -> String {
    let text = talia_json::to_string(messages).unwrap_or_default();
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A fork gives messages and parts new ids: the content and the links between
/// messages, to tell whether two lists say the same (`openCodeForkContent`).
pub(super) fn fork_content(messages: &[Value]) -> Vec<Value> {
    let places: HashMap<&str, usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(at, message)| Some((message["info"]["id"].as_str()?, at)))
        .collect();
    let link = |id: &Value| {
        let place = id.as_str().and_then(|id| places.get(id));
        place.map_or_else(|| id.clone(), |at| json!(at))
    };
    let cleared = |value: &Value, keys: &[&str]| {
        let mut value = value.clone();
        if let Some(fields) = value.as_object_mut() {
            for key in keys {
                fields.shift_remove(*key);
            }
        }
        value
    };
    messages
        .iter()
        .map(|message| {
            let mut info = cleared(&message["info"], &["id", "sessionID"]);
            if info["role"] == "assistant" {
                info["parentID"] = link(&message["info"]["parentID"]);
            }
            let parts: Vec<Value> = parts(message)
                .iter()
                .map(|part| {
                    let mut part = cleared(part, &["id", "sessionID", "messageID"]);
                    if part["type"] == "compaction" && part.get("tail_start_id").is_some() {
                        part["tail_start_id"] = link(&part["tail_start_id"]);
                    }
                    part
                })
                .collect();
            json!({"info": info, "parts": parts})
        })
        .collect()
}

/// The last reply with nothing incomplete before it: what a compaction copies.
fn cut_index(messages: &[Value]) -> Option<usize> {
    let end = messages.iter().position(|message| !complete(message));
    first(messages, end.unwrap_or(messages.len()))
        .iter()
        .rposition(|message| role(message) == "assistant")
}

fn has_attachment(message: &Value) -> bool {
    parts(message).iter().any(|part| {
        part["type"] == "file"
            || (part["type"] == "tool"
                && part["state"]["status"] == "completed"
                && part["state"]["attachments"]
                    .as_array()
                    .is_some_and(|attachments| !attachments.is_empty()))
    })
}

fn is_compaction(message: &Value) -> bool {
    (role(message) == "assistant" && message["info"]["summary"] == true)
        || parts(message)
            .iter()
            .any(|part| part["type"] == "compaction")
}

/// The copy's summary when it holds exactly the cut's messages, then one
/// finished compaction.
fn copy_summary(copy: &[Value], cut: usize) -> Option<&Value> {
    if copy.len() != cut + 3 {
        return None;
    }
    let (request, summary) = (&copy[cut + 1], &copy[cut + 2]);
    let info = &summary["info"];
    let finished = parts(request)
        .iter()
        .any(|part| part["type"] == "compaction")
        && info["role"] == "assistant"
        && info["summary"] == true
        && info.get("finish").is_some()
        && info.get("error").is_none()
        && info["time"].get("completed").is_some()
        && parts(summary).iter().any(|part| {
            part["type"] == "text"
                && part["ignored"] != true
                && part["text"]
                    .as_str()
                    .is_some_and(|text| !talia_prims::js::trim(text).is_empty())
        });
    finished.then_some(info)
}

/// What a template of JavaScript writes for a value that should be a string.
fn text_of(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| talia_json::stringify(value), str::to_owned)
}

/// The source's messages after the cut, turn by turn, as text for the copy:
/// OpenCode cannot copy messages between sessions.
fn render_tail<'a>(messages: impl IntoIterator<Item = &'a Value>) -> String {
    let mut blocks = Vec::new();
    for message in messages {
        let mut lines = Vec::new();
        let speaker = if role(message) == "user" {
            "User"
        } else {
            "Assistant"
        };
        for part in parts(message) {
            match part["type"].as_str().unwrap_or_default() {
                "text" => {
                    let text = part["text"].as_str().unwrap_or_default();
                    let text = talia_prims::js::trim(text);
                    if part["ignored"] != true && !text.is_empty() {
                        lines.push(format!("{speaker}: {text}"));
                    }
                }
                "file" => {
                    let url = part["url"].as_str().unwrap_or_default();
                    let name = part["filename"].as_str().unwrap_or_else(|| {
                        if url.starts_with("data:") {
                            "a file"
                        } else {
                            url
                        }
                    });
                    let mime = text_of(&part["mime"]);
                    lines.push(format!("{speaker} attached {name} ({mime})"));
                }
                "subtask" => lines.push(format!(
                    "User asked the {} agent: {}",
                    text_of(&part["agent"]),
                    text_of(&part["prompt"])
                )),
                "tool" => {
                    let tool = text_of(&part["tool"]);
                    let state = &part["state"];
                    let input = talia_json::stringify(&state["input"]);
                    lines.push(format!("Assistant called {tool} with {input}"));
                    if state["status"] == "completed" {
                        lines.push(format!("{tool} returned: {}", text_of(&state["output"])));
                    } else if state["status"] == "error" {
                        lines.push(format!("{tool} failed: {}", text_of(&state["error"])));
                    }
                }
                _ => {}
            }
        }
        if !lines.is_empty() {
            blocks.push(lines.join("\n"));
        }
    }
    blocks.join("\n\n")
}

/// OpenCode's own estimate (`util/token.ts`): four characters a token.
fn token_estimate(text: &str) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let length = text.encode_utf16().count() as f64;
    (length / 4.0).round()
}

/// Why a copy could not be made or read.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Server(#[from] ClientError),
    #[error("OpenCode did not answer in time")]
    Slow,
    #[error("the compaction was stopped")]
    Stopped,
}

fn refused(why: &str) -> Failure {
    Failure::Refused(why.to_owned())
}

/// A copy as it was read, when it is still talia's.
struct Read {
    session: Value,
    messages: Vec<Value>,
}

/// The message talia ends a copy with.
struct Tail<'a> {
    id: &'a str,
    text: &'a str,
    source: &'a str,
}

/// A caller of [`Shared::prepare_copy`] that may give up.
struct Waiting {
    shared: Arc<Shared>,
    stop: CancellationToken,
    task: Option<JoinHandle<Result<Option<PreparedCompaction>, Failure>>>,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let Some(task) = self.task.take() else {
            return;
        };
        self.stop.cancel();
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let shared = Arc::clone(&self.shared);
        // The copy can finish just as its caller stops waiting for it.
        self.shared.copies.tasks.spawn_on(
            async move {
                if let Ok(Ok(Some(copy))) = task.await {
                    shared.discard_copy(&copy, true).await;
                }
            },
            &runtime,
        );
    }
}

impl State {
    /// Whether OpenCode still works on a thread's session or below it. What
    /// arrives there after a move to a copy would be lost.
    fn source_busy(&self, source: &str) -> bool {
        let thread = self.threads.get(source);
        thread.is_some_and(|thread| thread.turn.is_some() || thread.wake.is_some())
            || self.busy.iter().chain(&self.unstarted).any(|session| {
                let owner = self.owner_of(session).unwrap_or_else(|| session.clone());
                self.top_of(&owner).0 == source
            })
    }
}

impl Shared {
    /// The switch of the server's settings, as it stands.
    pub(super) fn compacts_beside(&self) -> bool {
        (self.instance.host.background_compaction)()
    }

    /// `config.get`, once. A failed read is tried again next time.
    pub(super) async fn read_compaction_config(&self) {
        if held(&self.copies.config).is_some() {
            return;
        }
        let Ok(config) = self.within(CALL, self.client.get("/config")).await else {
            return;
        };
        let compaction = &config["compaction"];
        *held(&self.copies.config) = Some(Config {
            auto: compaction["auto"].as_bool(),
            reserved: compaction["reserved"].as_f64(),
        });
    }

    /// From what was read already: no request.
    fn threshold_of(&self, model: &str) -> Option<u64> {
        let config = (*held(&self.copies.config))?;
        let (provider, name) = parse_model(model)?;
        let limit = self
            .lock()
            .catalog
            .get(&format!("{provider}/{name}"))
            .and_then(Option::as_ref)
            .and_then(|entry| entry.limit);
        // A server talia did not start may run with another output cap;
        // OpenCode does not report it.
        let variable = (!self.external)
            .then(|| {
                let env = &self.instance.env;
                env.get(std::ffi::OsStr::new(
                    "OPENCODE_EXPERIMENTAL_OUTPUT_TOKEN_MAX",
                ))
            })
            .flatten()
            .and_then(|value| value.to_str());
        auto_compact_threshold(limit, config, output_token_max(variable))
    }

    /// `compactionThreshold`
    pub(super) fn compaction_threshold_of(&self, native: &str) -> Option<u64> {
        if !self.compacts_beside() {
            return None;
        }
        let model = self.lock().threads.get(native)?.compaction_model.clone()?;
        self.threshold_of(&model)
    }

    async fn within<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = Result<T, ClientError>>,
    ) -> Result<T, Failure> {
        let clock = &*self.instance.host.env.clock;
        let done = talia_prims::timeout(clock, limit, work).await;
        Ok(done.ok_or(Failure::Slow)??)
    }

    async fn session_of(&self, native: &str) -> Result<Value, ClientError> {
        self.client.get(&format!("/session/{native}")).await
    }

    async fn copy_messages(&self, native: &str) -> Result<Vec<Value>, ClientError> {
        let path = format!("/session/{native}/message");
        match self.client.get(&path).await? {
            Value::Array(messages) => Ok(messages),
            _ => Err(ClientError::without_answer(
                "OpenCode session.messages returned no response payload.",
            )),
        }
    }

    /// Forks the session at its latest completed step and summarizes the fork.
    /// The live turn is never touched. Dropping the call, or a failure, removes
    /// what it made.
    pub(super) async fn prepare_copy(
        self: &Arc<Self>,
        thread: &ProviderThread,
        selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        let stop = self.copies.stop.child_token();
        let source = self.native_id(thread).ok();
        let model = selection.model.to_string();
        let (shared, stopped) = (Arc::clone(self), stop.clone());
        let task = self
            .copies
            .tasks
            .spawn(async move { shared.make_copy(source, &model, &stopped).await });
        let mut waiting = Waiting {
            shared: Arc::clone(self),
            stop,
            task: Some(task),
        };
        let Some(task) = waiting.task.as_mut() else {
            return Ok(None);
        };
        let made = task.await;
        waiting.task = None;
        let failed = |detail: String, cause: Option<Failure>| AdapterError::Protocol {
            driver: self.driver().clone(),
            detail,
            reason: None,
            payload: None,
            cause: cause.map(|cause| Arc::new(cause) as _),
        };
        const COULD_NOT: &str = "OpenCode could not compact a copy of the session";
        match made {
            Ok(Ok(prepared)) => Ok(prepared),
            Ok(Err(Failure::Refused(why))) => Err(failed(why, None)),
            Ok(Err(cause)) => Err(failed(COULD_NOT.to_owned(), Some(cause))),
            Err(_) => Err(failed(COULD_NOT.to_owned(), None)),
        }
    }

    async fn make_copy(
        &self,
        source: Option<String>,
        model: &str,
        stop: &CancellationToken,
    ) -> Result<Option<PreparedCompaction>, Failure> {
        if !self.compacts_beside() {
            return Err(refused("Background compaction is off"));
        }
        let Some(source) = source else {
            return Err(refused(
                "OpenCode has no session for this thread, so it cannot compact a copy of it",
            ));
        };
        let Some((provider, name)) = parse_model(model) else {
            return Err(Failure::Refused(format!(
                "OpenCode model '{model}' must use provider/model format"
            )));
        };
        // A move to an earlier copy of this session was committed long ago.
        held(&self.copies.claimed).remove(&source);
        let session = self.within(CALL, self.session_of(&source)).await?;
        if !session["revert"].is_null() {
            return Err(refused("OpenCode's session has a pending revert"));
        }
        let messages = self.within(CALL, self.copy_messages(&source)).await?;
        let Some(cut) = cut_index(&messages) else {
            return Ok(None);
        };
        let prefix = &messages[..=cut];
        let cut_point = snapshot(prefix);
        if stop.is_cancelled() {
            return Err(Failure::Stopped);
        }
        let body = match messages.get(cut + 1) {
            Some(next) => json!({"messageID": next["info"]["id"]}),
            None => json!({}),
        };
        // Not raced with the stop: a fork must be known to be removed.
        let path = format!("/session/{source}/fork");
        let fork = self
            .within(CALL, self.client.post(&path, Some(&body)))
            .await?;
        let Some(copy) = fork["id"].as_str().map(str::to_owned) else {
            return Err(refused(
                "OpenCode session.fork returned no response payload.",
            ));
        };
        let prepared = PreparedCompaction {
            native_thread_id: copy.clone(),
            source_native_thread_id: source.clone(),
            cut_point,
            after_token_count: None,
            tokens_at_cut: None,
        };
        // What the fork held, once it was checked against the cut.
        let mut checked = None;
        let done = {
            let summarized = self.summarize_copy(&prepared, prefix, (provider, name), &mut checked);
            let clock = &*self.instance.host.env.clock;
            tokio::select! {
                biased;
                () = stop.cancelled() => Err(Failure::Stopped),
                done = talia_prims::timeout(clock, PREPARE, summarized) => {
                    done.unwrap_or(Err(Failure::Slow))
                }
            }
        };
        match done {
            Ok(()) => Ok(Some(prepared)),
            Err(error) => {
                self.abandon(&prepared, prefix, checked.as_deref()).await;
                Err(error)
            }
        }
    }

    async fn summarize_copy(
        &self,
        prepared: &PreparedCompaction,
        prefix: &[Value],
        (provider, name): (&str, &str),
        checked: &mut Option<String>,
    ) -> Result<(), Failure> {
        let copy = &prepared.native_thread_id;
        // Without a following message the fork copies all; a step that began
        // since overshoots.
        let fork = self.copy_messages(copy).await?;
        if *copy == prepared.source_native_thread_id || fork_content(&fork) != fork_content(prefix)
        {
            return Err(refused("OpenCode's copy does not match the cut"));
        }
        *checked = Some(snapshot(&fork));
        let body = json!({"providerID": provider, "modelID": name, "auto": false});
        let path = format!("/session/{copy}/summarize");
        self.client.post(&path, Some(&body)).await?;
        let compacted = self.copy_messages(copy).await?;
        if copy_summary(&compacted, prefix.len() - 1).is_none()
            || first(&compacted, fork.len()) != fork
        {
            return Err(refused("OpenCode did not compact the copy"));
        }
        let owned = Owned {
            snapshot: snapshot(&compacted),
            phase: Phase::Ready,
        };
        held(&self.copies.owned).insert(copy.clone(), owned);
        Ok(())
    }

    /// The copy of a preparation that failed or was stopped, when it holds only
    /// what that preparation put there.
    async fn abandoned(
        &self,
        copy: &str,
        prefix: &[Value],
        checked: Option<&str>,
    ) -> Result<Option<Vec<Value>>, ClientError> {
        let messages = self.copy_messages(copy).await?;
        // The first read can itself be stopped, before a summary was asked for.
        let Some(checked) = checked else {
            let same = fork_content(&messages) == fork_content(prefix);
            return Ok(same.then_some(messages));
        };
        if snapshot(first(&messages, prefix.len())) != checked {
            return Ok(None);
        }
        let ours = match messages.get(prefix.len()..).unwrap_or_default() {
            [] => true,
            [request, rest @ ..] if rest.len() <= 1 => {
                let asked = parts(request);
                role(request) == "user"
                    && asked.len() == 1
                    && asked[0]["type"] == "compaction"
                    && asked[0]["auto"] != true
                    && rest.first().is_none_or(|summary| {
                        role(summary) == "assistant"
                            && summary["info"]["summary"] == true
                            && summary["info"]["parentID"] == request["info"]["id"]
                    })
            }
            _ => false,
        };
        Ok(ours.then_some(messages))
    }

    async fn abandon(
        &self,
        prepared: &PreparedCompaction,
        prefix: &[Value],
        checked: Option<&str>,
    ) {
        let copy = &prepared.native_thread_id;
        if *copy == prepared.source_native_thread_id {
            return;
        }
        let read = || self.within(RETRY, self.abandoned(copy, prefix, checked));
        let messages = match read().await {
            Ok(messages) => Ok(messages),
            Err(_) => read().await,
        };
        let messages = match messages {
            Ok(Some(messages)) => messages,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(%error, "could not look at an abandoned compaction copy");
                return;
            }
        };
        // Dropping the request leaves OpenCode's summary running. Only an
        // unfinished compaction of ours is stopped.
        let summary = messages.get(prefix.len() + 1);
        let unfinished = summary.is_none_or(|summary| !complete(summary));
        let owned = if messages.len() > prefix.len() && unfinished {
            let id = summary.and_then(|summary| summary["info"]["id"].as_str());
            Owned {
                snapshot: snapshot(first(&messages, prefix.len() + 1)),
                phase: Phase::Abort(id.map(str::to_owned)),
            }
        } else {
            Owned {
                snapshot: snapshot(&messages),
                phase: Phase::Discard,
            }
        };
        held(&self.copies.owned).insert(copy.clone(), owned);
        self.discard_copy(prepared, false).await;
    }

    /// `readOwnedCopy`: `None` when somebody else has put something into the
    /// copy.
    async fn owned_copy(
        &self,
        copy: &str,
        owned: &mut Owned,
        tail: Option<&Tail<'_>>,
    ) -> Result<Option<Read>, ClientError> {
        // OpenCode deletes children with their parent, and a client can make
        // one without touching the parent.
        let children = format!("/session/{copy}/children");
        let (session, messages, children) = tokio::try_join!(
            self.session_of(copy),
            self.copy_messages(copy),
            self.client.get(&children),
        )?;
        let childless = children.as_array().is_some_and(Vec::is_empty);
        if !session["revert"].is_null() || !childless {
            return Ok(None);
        }
        let mut before = messages.as_slice();
        if let Some(tail) = tail {
            // OpenCode runs mutable `chat.message` hooks even for noReply
            // prompts.
            let Some((last, rest)) = messages.split_last() else {
                return Ok(None);
            };
            let [part] = parts(last) else {
                return Ok(None);
            };
            let meta = talia_json::stringify(&part["metadata"][COMPACTED_FROM]);
            if last["info"]["id"] != tail.id
                || role(last) != "user"
                || part["type"] != "text"
                || part["synthetic"] != true
                || part["ignored"] == true
                || part["text"] != tail.text
                || meta != tail.source
            {
                return Ok(None);
            }
            before = rest;
        }
        if let Phase::Abort(summary) = &mut owned.phase {
            // The summary can keep streaming after a failed abort.
            let last = messages.last().map_or(&Value::Null, |last| &last["info"]);
            if last["role"] == "assistant" {
                let asked = messages.len().checked_sub(2).map(|at| &messages[at]);
                let asked = asked.map_or(&Value::Null, |asked| &asked["info"]["id"]);
                if last["summary"] != true
                    || last["parentID"] != *asked
                    || summary.as_ref().is_some_and(|id| last["id"] != **id)
                {
                    return Ok(None);
                }
                // It may first appear between the failed request and the abort.
                if summary.is_none() {
                    *summary = last["id"].as_str().map(str::to_owned);
                }
                before = &messages[..messages.len() - 1];
            } else if summary.is_some() {
                return Ok(None);
            }
        }
        if snapshot(before) != owned.snapshot && !retained_tail(&messages, before, owned) {
            return Ok(None);
        }
        if tail.is_some() {
            owned.snapshot = snapshot(&messages);
        }
        Ok(Some(Read { session, messages }))
    }

    /// `discardCopy`: deletes a copy that will not be used, as far as it can
    /// be. `unused` is false at the end of the session, when a move onto it is
    /// no longer undone.
    pub(super) async fn discard_copy(&self, prepared: &PreparedCompaction, unused: bool) {
        let copy = &prepared.native_thread_id;
        if *copy == prepared.source_native_thread_id {
            return;
        }
        let _one = self.copies.turn.lock().await;
        // A turn start that could not commit its move gives the copy back.
        let claim = unused
            .then(|| held(&self.copies.claimed).remove(copy))
            .flatten();
        if let Some(claim) = claim {
            let mut state = self.lock();
            state.threads.shift_remove(copy);
            state.threads.insert(claim.source, claim.thread);
            let owned = Owned {
                snapshot: claim.snapshot,
                phase: Phase::Discard,
            };
            held(&self.copies.owned).insert(copy.clone(), owned);
        }
        self.delete_copy(copy).await;
    }

    /// Deletes a copy of [`Copies::owned`]. The caller holds [`Copies::turn`].
    async fn delete_copy(&self, copy: &str) {
        let Some(mut owned) = held(&self.copies.owned).get(copy).cloned() else {
            return;
        };
        // A delete that fails is tried again at the end, but the copy is not
        // taken up again.
        if owned.phase == Phase::Ready {
            owned.phase = Phase::Discard;
        }
        let deleted = self
            .within(CALL, async {
                if self.owned_copy(copy, &mut owned, None).await?.is_none() {
                    return Ok(());
                }
                if matches!(owned.phase, Phase::Abort(_)) {
                    let path = format!("/session/{copy}/abort");
                    self.client.post(&path, None).await?;
                    // Another client can replace the request or the summary
                    // while the abort runs.
                    let Some(stopped) = self.owned_copy(copy, &mut owned, None).await? else {
                        return Ok(());
                    };
                    owned = Owned {
                        snapshot: snapshot(&stopped.messages),
                        phase: Phase::Discard,
                    };
                }
                self.client.delete(&format!("/session/{copy}")).await?;
                Ok(())
            })
            .await;
        match deleted {
            Ok(()) => {
                held(&self.copies.owned).shift_remove(copy);
            }
            Err(error) => {
                tracing::warn!(session = %copy, %error, "could not delete a background compaction copy");
                held(&self.copies.owned).insert(copy.to_owned(), owned);
            }
        }
    }

    /// Stops the preparations and removes the copies that were not used.
    pub(super) async fn close_copies(&self) {
        self.copies.stop.cancel();
        self.copies.tasks.close();
        let clock = &*self.instance.host.env.clock;
        let ended = talia_prims::timeout(clock, 2 * CALL, self.copies.tasks.wait());
        if ended.await.is_none() {
            tracing::warn!("a background compaction did not stop");
        }
        let _one = self.copies.turn.lock().await;
        let left: Vec<String> = held(&self.copies.owned).keys().cloned().collect();
        for copy in left {
            self.delete_copy(&copy).await;
        }
    }

    /// `applyPreparedCompaction`: `Ok(None)` leaves the thread on its session.
    pub(super) async fn apply_copy(
        &self,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
        selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        let _one = self.copies.turn.lock().await;
        let moved = self.within_apply(self.move_to_copy(thread, prepared, selection));
        moved.await.map_err(|error| AdapterError::Protocol {
            driver: self.driver().clone(),
            detail: format!(
                "Could not move OpenCode provider thread {} to its compacted copy",
                thread.id
            ),
            reason: None,
            payload: None,
            cause: Some(Arc::new(error)),
        })
    }

    async fn within_apply(
        &self,
        work: impl Future<Output = Result<Option<ProviderThread>, Failure>>,
    ) -> Result<Option<ProviderThread>, Failure> {
        let clock = &*self.instance.host.env.clock;
        let done = talia_prims::timeout(clock, CALL, work).await;
        done.ok_or(Failure::Slow)?
    }

    async fn move_to_copy(
        &self,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
        selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, Failure> {
        let copy = &prepared.native_thread_id;
        let Some(mut owned) = held(&self.copies.owned).get(copy).cloned() else {
            return Ok(None);
        };
        if owned.phase != Phase::Ready {
            return Ok(None);
        }
        let model = selection.model.to_string();
        let Some((provider, name)) = parse_model(&model) else {
            return Ok(None);
        };
        let Ok(source) = self.native_id(thread) else {
            return Ok(None);
        };
        if source != prepared.source_native_thread_id {
            return Ok(None);
        }
        {
            // Turn start applies before it resumes the thread; unloaded, its
            // work is invisible.
            let state = self.lock();
            if !state.threads.contains_key(&source) || state.source_busy(&source) {
                return Ok(None);
            }
        }
        if !self.session_of(&source).await?["revert"].is_null() {
            return Ok(None);
        }
        let messages = self.copy_messages(&source).await?;
        let original = self.owned_copy(copy, &mut owned, None).await?;
        held(&self.copies.owned).insert(copy.clone(), owned.clone());
        let Some(original) = original else {
            return Ok(None);
        };
        // The fork holds the original messages, the request and the summary.
        let Some(cut) = original.messages.len().checked_sub(3) else {
            return Ok(None);
        };
        if snapshot(first(&messages, cut + 1)) != prepared.cut_point {
            return Ok(None);
        }
        let Some(summary) = copy_summary(&original.messages, cut) else {
            return Ok(None);
        };
        let tail = messages.get(cut + 1..).unwrap_or_default();
        let lost = tail.iter().any(|message| {
            let used = &message["info"]["model"];
            !complete(message)
                || is_compaction(message)
                || has_attachment(message)
                || (role(message) == "user"
                    && (used["providerID"] != provider || used["modelID"] != name))
        });
        if lost {
            return Ok(None);
        }
        // OpenCode keeps the turns from the compaction's `tail_start_id` on as
        // they were.
        let kept_from = parts(&original.messages[cut + 1])
            .iter()
            .find(|part| part["type"] == "compaction" && part.get("tail_start_id").is_some())
            .map(|part| &part["tail_start_id"]);
        let kept_at = kept_from.and_then(|from| {
            let mut ids = original.messages.iter();
            ids.position(|message| message["info"]["id"] == *from)
        });
        if kept_from.is_some() && kept_at.is_none_or(|at| at > cut) {
            return Ok(None);
        }
        let kept = kept_at.map_or(&[] as &[Value], |at| &original.messages[at..=cut]);
        // The estimate of the text cannot count the media OpenCode keeps.
        if kept.iter().any(has_attachment) {
            return Ok(None);
        }
        let since = render_tail(tail);
        let text = if since.is_empty() {
            "The conversation continued after the summary above with nothing new.".to_owned()
        } else {
            format!(
                "The conversation continued after the summary above. What happened since, in order:\n\n{since}"
            )
        };
        tokio::join!(self.catalog_model(&model), self.read_compaction_config());
        // The tail is never cut short; one that does not fit, or an unknown
        // compaction point, leaves compaction to OpenCode.
        let summarized = summary["tokens"]["output"].as_f64().unwrap_or(0.0);
        let after = summarized + token_estimate(&render_tail(kept)) + token_estimate(&text);
        #[allow(clippy::cast_precision_loss)]
        let fits = self
            .threshold_of(&model)
            .is_some_and(|threshold| after < threshold as f64);
        if !fits {
            return Ok(None);
        }
        // Sent even with no tail: its metadata names the source, which a
        // rewind and a fork need.
        let mut random = [0_u8; 28];
        getrandom::fill(&mut random).map_err(|error| Failure::Refused(error.to_string()))?;
        let now = self.instance.host.env.now().epoch_millis();
        let tail_id = self.lock().message_id(now, random);
        let from = json!({"id": source, "count": messages.len(), "snapshot": snapshot(&messages)});
        let link = talia_json::stringify(&from);
        let agent = messages
            .iter()
            .rfind(|message| role(message) == "user")
            .and_then(|message| message["info"].get("agent"));
        let mut body = json!({
            "messageID": tail_id,
            "model": {"providerID": provider, "modelID": name},
        });
        if let Some(agent) = agent {
            body["agent"] = agent.clone();
        }
        body["noReply"] = json!(true);
        body["parts"] = json!([{
            "type": "text",
            "synthetic": true,
            "text": text,
            "metadata": {COMPACTED_FROM: from},
        }]);
        let path = format!("/session/{copy}/message");
        self.client.post(&path, Some(&body)).await?;
        let ending = Tail {
            id: &tail_id,
            text: &text,
            source: &link,
        };
        let written = self.owned_copy(copy, &mut owned, Some(&ending)).await?;
        held(&self.copies.owned).insert(copy.clone(), owned.clone());
        let Some(written) = written else {
            return Ok(None);
        };
        // What the source gained, changed or rewound since it was read would be
        // lost or undone by the move.
        let (session, latest) =
            tokio::try_join!(self.session_of(&source), self.copy_messages(&source))?;
        if !session["revert"].is_null() || from["snapshot"] != snapshot(&latest) {
            return Ok(None);
        }
        let mut reference = json!(thread.native_thread_ref);
        reference["nativeId"] = json!(copy);
        let patch = json!({
            "nativeThreadRef": reference,
            "updatedAt": self.instance.host.env.now(),
        });
        let Some(moved) = patched(self.driver(), thread, patch) else {
            return Ok(None);
        };
        let permission = written.session["permission"].as_array().cloned();
        let mut state = self.lock();
        if state.source_busy(&source) {
            return Ok(None);
        }
        let Some(left) = state.threads.shift_remove(&source) else {
            return Ok(None);
        };
        let mut taken = NativeThread::new(moved.clone(), permission.unwrap_or_default(), None);
        // Its event may still be on the way; a known message starts no wake.
        taken.user_messages.push(tail_id);
        taken.compaction_model = Some(model.clone());
        state.threads.insert(copy.clone(), taken);
        held(&self.copies.owned).shift_remove(copy);
        let claim = Claim {
            snapshot: owned.snapshot,
            source,
            thread: left,
        };
        held(&self.copies.claimed).insert(copy.clone(), claim);
        Ok(Some(moved))
    }
}

/// OpenCode can add a pointer to the turns it keeps when the summary finishes:
/// whether the copy without just that is what talia left.
fn retained_tail(messages: &[Value], before: &[Value], owned: &Owned) -> bool {
    let (Some(summary), Some((request, prefix))) = (messages.last(), before.split_last()) else {
        return false;
    };
    let [part] = parts(request) else {
        return false;
    };
    let finished = summary["info"]["time"].get("completed").is_some();
    if !matches!(owned.phase, Phase::Abort(_))
        || role(summary) != "assistant"
        || !finished
        || part["type"] != "compaction"
        || !prefix
            .iter()
            .any(|message| message["info"]["id"] == part["tail_start_id"])
    {
        return false;
    }
    let mut original = request.clone();
    if let Some(part) = original["parts"][0].as_object_mut() {
        part.shift_remove("tail_start_id");
    }
    let mut without = prefix.to_vec();
    without.push(original);
    snapshot(&without) == owned.snapshot
}
