//! The Claude side of a compaction in the background (`ClaudeAdapter.ts`,
//! `prepareCompaction` to `discardPreparedCompaction`): a fork of the session is
//! compacted by a CLI of its own, and the session later moves to it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_claude_cli::transcripts::ForkOptions;
use talia_claude_cli::{Message, Options, Query, Settings, UserMessage};
use talia_claude_events::{ClaudeEvents, ProcessId};
use talia_kernel::{Cause, cause};
use talia_model::*;
use talia_prims::clock::timeout;
use talia_provider::{AdapterError, AdapterEvent, PreparedCompaction};
use talia_rules::should_prepare_background_compaction;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::open::{Launched, blocking};
use super::{Shared, State, TEN_SECONDS, record, required_native_id};
use crate::adapter::{Adapter, driver, protocol};
use crate::compaction::transcript::{self, ReadOptions, TailInput};
use crate::compaction::{files, retained_budget};

/// `CLAUDE_BACKGROUND_COMPACTION_TIMEOUT`.
const PREPARE_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const SETTINGS_TIMEOUT: Duration = Duration::from_secs(5);
const THRESHOLD_TIMEOUT: Duration = Duration::from_secs(15);

/// What the running CLI adds to this.
pub(super) struct Source {
    /// What it was started with; a copy's CLI is opened like it.
    options: Box<Options>,
    /// The MCP servers registered with it. They hold a token: never on a
    /// command line.
    servers: Vec<(String, Value)>,
    /// Whether the last turn on it may be copied, told when the turn ends.
    turn: Option<(ProviderTurnId, watch::Sender<Option<bool>>)>,
    /// Whether its own precomputed compaction is off, so that no two summaries
    /// are paid for.
    claimed: Option<bool>,
    /// The tokens it compacts at, with the selection that was read for.
    threshold: Option<(String, u64)>,
    reading_threshold: bool,
}

impl Source {
    pub(super) fn new(options: Options, servers: Vec<(String, Value)>) -> Self {
        Self {
            options: Box::new(options),
            servers,
            turn: None,
            claimed: None,
            threshold: None,
            reading_threshold: false,
        }
    }

    /// A turn starts; without `may` its end is not waited for.
    pub(super) fn begin(&mut self, turn: ProviderTurnId, may: bool) {
        let (gate, _) = watch::channel((!may).then_some(false));
        self.turn = Some((turn, gate));
        self.reading_threshold = false;
    }

    fn tell(gate: &watch::Sender<Option<bool>>, may: bool) {
        gate.send_if_modified(|told| {
            let first = told.is_none();
            told.get_or_insert(may);
            first
        });
    }

    pub(super) fn settled(&self, turn: &ProviderTurnId, completed: bool) {
        if let Some((current, gate)) = &self.turn
            && current == turn
        {
            Self::tell(gate, completed);
        }
    }

    /// Claude compacts by itself, so this turn's session is not copied.
    fn compacts(&self) {
        if let Some((_, gate)) = &self.turn {
            Self::tell(gate, false);
        }
    }
}

/// A threshold to ask the CLI of `process` for.
pub(super) struct ThresholdRead {
    query: Query,
    identity: String,
}

impl State {
    /// A line of the CLI that says it compacts.
    pub(super) fn note_compaction(&mut self, message: &Message, adapter: &Adapter) {
        let text = |key: &str| message.raw.get(key).and_then(Value::as_str);
        let boundary = text("subtype") == Some("compact_boundary");
        let starts = text("subtype") == Some("status") && text("status") == Some("compacting");
        if text("type") != Some("system") || !(boundary || starts) {
            return;
        }
        let Some(live) = &self.live else {
            return;
        };
        live.copies.compacts();
        // A failed or interrupted attempt leaves the retained context in place.
        if boundary {
            adapter.adopted().remove(&live.native);
        }
    }

    /// The usage of a turn: a session that moved to a copy has to grow again,
    /// and where Claude does not say at which size it compacts, it is asked.
    pub(super) fn note_usage(
        &mut self,
        event: &AdapterEvent,
        wanted: bool,
        adapter: &Adapter,
    ) -> Option<ThresholdRead> {
        let AdapterEvent::TurnUpdated { turn, .. } = event else {
            return None;
        };
        let usage = turn.token_usage.as_ref()?.as_ref()?;
        let live = self.live.as_mut()?;
        let current = live.copies.turn.as_ref();
        if current.is_none_or(|(current, _)| *current != turn.id) {
            return None;
        }
        if let Some(input) = usage.input_tokens.flatten() {
            if input == 0 {
                return None;
            }
            // The adopted summary and its replayed tail can already exceed the
            // trigger. Growth is counted against what is left, from Claude's
            // first measurement.
            let mut adopted = adapter.adopted();
            if let Some(baseline) = adopted.get_mut(&live.native) {
                let baseline = *baseline.get_or_insert(input);
                let threshold = live.copies.threshold.as_ref().map(|(_, tokens)| *tokens);
                if should_prepare_background_compaction(Some(usage), threshold, baseline) {
                    adopted.remove(&live.native);
                }
            }
        }
        if usage.auto_compact_threshold.is_some() || !wanted || live.copies.reading_threshold {
            return None;
        }
        live.copies.reading_threshold = true;
        Some(ThresholdRead {
            query: live.query.clone(),
            identity: live.selection.query_identity.clone(),
        })
    }
}

/// A copy that is being made. Dropped before [`Made::keep`], it goes again,
/// after the CLI that writes it is gone. A preparation that failed waits for
/// that with [`Made::discard`].
struct Made {
    shared: Arc<Shared>,
    projects: PathBuf,
    native: String,
    cut: String,
    query: Option<Query>,
    kept: bool,
}

impl Made {
    fn keep(mut self) -> String {
        self.kept = true;
        std::mem::take(&mut self.native)
    }

    fn removal(&mut self) -> impl Future<Output = ()> + Send + 'static {
        self.kept = true;
        let shared = Arc::clone(&self.shared);
        let query = self.query.take();
        let projects = std::mem::take(&mut self.projects);
        let (native, cut) = (
            std::mem::take(&mut self.native),
            std::mem::take(&mut self.cut),
        );
        async move {
            if let Some(query) = query {
                query.close();
                let clock = &*shared.adapter.host.env.clock;
                timeout(clock, TEN_SECONDS, query.wait_exit()).await;
            }
            discard_copy(projects, native, cut).await;
        }
    }

    async fn discard(mut self) {
        self.removal().await;
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        if self.kept {
            if let Some(query) = &self.query {
                query.close();
            }
            return;
        }
        let removal = self.removal();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(removal);
        }
    }
}

async fn discard_copy(projects: PathBuf, native: String, cut: String) {
    let copy = native.clone();
    let discarded = blocking(move || files::discard(&projects, &copy, &cut)).await;
    let failed = match discarded {
        Ok(Ok(())) => return,
        Ok(Err(error)) => cause(error),
        Err(error) => error,
    };
    tracing::warn!(
        native_thread_id = native,
        error = %failed,
        "could not discard a compacted copy"
    );
}

/// What `/compact` on a copy said.
#[derive(Default)]
struct Compacted {
    compacted: bool,
    boundary: bool,
    notified: bool,
    after: Option<u64>,
    at_cut: Option<u64>,
}

impl Compacted {
    /// Whether this line ends it.
    fn take(&mut self, raw: &Value) -> bool {
        let text = |key: &str| raw.get(key).and_then(Value::as_str);
        match (text("type"), text("subtype")) {
            (Some("result"), subtype) => {
                // The turn of a note on a task of the original session. While
                // that session is open, no `task_notification` line comes first.
                let origin = raw.get("origin").and_then(|origin| origin.get("kind"));
                if origin.and_then(Value::as_str) == Some("task-notification") {
                    self.notified = false;
                    return false;
                }
                let succeeded =
                    subtype == Some("success") && raw.get("is_error") != Some(&Value::Bool(true));
                // A copy that inherits a background job first answers its task
                // notification in a turn of its own; /compact runs after that. An
                // older CLI does not say which of the two a result is of. A
                // /compact that failed is a success without a boundary too.
                let notification_turn =
                    self.notified && !self.boundary && succeeded && text("local_command").is_none();
                self.compacted = succeeded;
                self.notified = false;
                return !notification_turn;
            }
            (Some("system"), Some("task_notification")) => self.notified = true,
            (Some("system"), Some("compact_boundary")) => {
                let count = |key: &str| {
                    let tokens = raw.get("compact_metadata")?.get(key)?.as_f64()?;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    (tokens.is_finite() && tokens > 0.0).then(|| tokens.round() as u64)
                };
                self.compacted = false;
                self.boundary = true;
                self.after = count("post_tokens");
                // The copy before /compact is the source at the cut.
                self.at_cut = count("pre_tokens");
            }
            _ => {}
        }
        false
    }
}

fn failed(detail: &str, error: Cause) -> AdapterError {
    AdapterError::Protocol {
        driver: driver(),
        detail: detail.to_owned(),
        reason: None,
        payload: None,
        cause: Some(error),
    }
}

/// `claudeRetainedBudget`'s answer on the thread, without what belongs to the
/// session it moved from.
fn moved(
    thread: &ProviderThread,
    copy: &str,
    budget: Option<crate::prompt::Budget>,
    now: Timestamp,
) -> Result<ProviderThread, AdapterError> {
    let mut moved = talia_contracts::stored::to_value(thread)
        .map_err(|error| failed("Failed to read the provider thread", cause(error)))?;
    moved["nativeThreadRef"]["nativeId"] = json!(copy);
    moved["updatedAt"] = json!(now);
    if let Some(metadata) = moved
        .get_mut("nativeMetadata")
        .and_then(Value::as_object_mut)
    {
        // The next turn has to name the copy as the thread.
        if budget.is_some() || !metadata.is_empty() {
            metadata.shift_remove("claudeDeliveredAppContext");
            metadata.shift_remove("title");
        }
    }
    if let Some(budget) = budget {
        moved["nativeMetadata"]["claudeAttachmentBudget"] =
            json!({ "bytesUsed": budget.bytes, "pagesUsed": budget.pages });
    }
    record(moved)
}

impl Shared {
    pub(super) fn compacts_in_background(&self) -> bool {
        let settings = self.adapter.host.settings.as_ref();
        settings.is_some_and(|settings| settings.current().background_compaction_enabled)
    }

    fn projects(&self, cwd: Option<&str>) -> PathBuf {
        self.adapter.instance.config_dir_in(cwd).join("projects")
    }

    /// Whether the turn that starts on `process` may be copied when it ends:
    /// only once Claude's own precomputed compaction is off there.
    pub(super) async fn claim_compaction(&self, process: ProcessId, query: &Query) -> bool {
        if !self.compacts_in_background() {
            return false;
        }
        let claimed = |state: &State| {
            let live = state.live.as_ref().filter(|live| live.process == process);
            live.and_then(|live| live.copies.claimed)
        };
        if let Some(claimed) = claimed(&self.lock()) {
            return claimed;
        }
        let precompute = |settings: Value| {
            settings
                .get("effective")?
                .get("precomputeCompactionEnabled")
                .cloned()
        };
        let claim = async {
            let before = precompute(query.get_settings().await.ok()?);
            if before == Some(Value::Bool(false)) {
                return Some(false);
            }
            let off = json!({ "precomputeCompactionEnabled": false });
            query.apply_flag_settings(off).await.ok()?;
            let after = precompute(query.get_settings().await.ok()?);
            Some(after == Some(Value::Bool(false)))
        };
        let answer = timeout(&*self.adapter.host.env.clock, SETTINGS_TIMEOUT, claim).await;
        let answer = answer.flatten().unwrap_or(false);
        self.with_live(process, |live| live.copies.claimed = Some(answer));
        answer
    }

    pub(super) fn read_threshold(self: &Arc<Self>, process: ProcessId, read: ThresholdRead) {
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            let clock = Arc::clone(&shared.adapter.host.env.clock);
            let asked = read.query.get_context_usage(Some("summary"));
            let answer = timeout(&*clock, THRESHOLD_TIMEOUT, asked).await;
            shared.with_live(process, |live| {
                let answer = answer.and_then(Result::ok);
                // Tried again on the turn's next usage. Another selection
                // applied meanwhile makes the answer stale.
                let Some(usage) = answer.filter(|_| live.selection.query_identity == read.identity)
                else {
                    live.copies.reading_threshold = false;
                    return;
                };
                let enabled = usage["isAutoCompactEnabled"] == true;
                let tokens = usage["autoCompactThreshold"].as_u64().filter(|_| enabled);
                live.copies.threshold = tokens
                    .filter(|tokens| *tokens > 0)
                    .map(|tokens| (read.identity.clone(), tokens));
            });
        });
    }

    pub(super) fn compaction_threshold(&self, native: &str) -> Option<u64> {
        if !self.compacts_in_background() {
            return None;
        }
        let state = self.lock();
        let live = state.live.as_ref().filter(|live| live.native == native)?;
        let (identity, tokens) = live.copies.threshold.as_ref()?;
        (*identity == live.selection.query_identity).then_some(*tokens)
    }

    pub(super) async fn prepare_compaction(
        self: &Arc<Self>,
        thread: &ProviderThread,
        selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        let native = required_native_id(thread)?.to_owned();
        let not_running =
            || protocol("Claude is not running this session, so it cannot compact a copy of it");
        let (process, turn, mut gate, cwd, launch) = {
            let state = self.lock();
            let live = state.live.as_ref().filter(|live| {
                thread.app_thread_id.is_some()
                    && thread.native_conversation_head_ref.is_none()
                    && state.events.native_thread_id(&native) == native
                    && !live.stopping
                    && live.native == native
            });
            let live = live.ok_or_else(not_running)?;
            let Some((turn, gate)) = &live.copies.turn else {
                return Ok(None);
            };
            let (cwd, launch) = (live.cwd.clone(), live.launch_settings.clone());
            (live.process, turn.clone(), gate.subscribe(), cwd, launch)
        };
        // A fork cannot be adopted during a tool loop: /compact runs only once
        // the turn ends without compacting, on the latest complete cut.
        let clock = Arc::clone(&self.adapter.host.env.clock);
        let told = async { gate.wait_for(Option::is_some).await.map(|told| *told) };
        let may = match timeout(&*clock, PREPARE_TIMEOUT, told).await {
            None => {
                return Err(protocol(
                    "The turn did not end in time to compact a copy of it",
                ));
            }
            // The CLI is gone, or another turn took its place.
            Some(told) => told.unwrap_or(None),
        };
        // The CLI can stay open across edits: the settings are looked at again.
        let refused = {
            let instance = Arc::clone(&self.adapter.instance);
            let (cwd, launch) = (cwd.clone(), launch.clone());
            blocking(move || instance.refuses_precompute(cwd.as_deref(), launch.as_ref()))
                .await
                .map_err(|error| failed("Failed to read Claude's settings", error))?
        };
        let wanted = self
            .models_for(cwd.as_deref(), launch.as_ref())
            .compile(selection);
        let (options, servers) = {
            let state = self.lock();
            let live = state.live.as_ref();
            let Some(live) = live.filter(|live| live.process == process && !live.stopping) else {
                return Ok(None);
            };
            let same_turn = live
                .copies
                .turn
                .as_ref()
                .is_some_and(|(now, _)| *now == turn);
            if may != Some(true)
                || self.adapter.adopted().contains_key(&native)
                || !same_turn
                || refused
            {
                return Ok(None);
            }
            if live.pending_selection.is_some()
                || live.selection.query_identity != wanted.query_identity
            {
                return Err(protocol(
                    "Claude runs this session with another model selection than the thread's",
                ));
            }
            let options = copy_options(&live.copies.options, &live.selection);
            (options, live.copies.servers.clone())
        };
        let projects = self.projects(cwd.as_deref());
        let source = {
            let (projects, native) = (projects.clone(), native.clone());
            let live = ReadOptions {
                live: true,
                ..ReadOptions::default()
            };
            blocking(move || files::read(&projects, &native, live))
                .await
                .and_then(|read| read.map_err(cause))
                .map_err(|error| failed("Could not read the session's transcript", error))?
        };
        let Some((_, source)) = source else {
            return Ok(None);
        };
        let Some(cut) = transcript::cut_point(source.entries.as_deref()) else {
            return Ok(None);
        };

        let forking = self.fork_copy(native.clone(), cut.clone(), projects);
        let made = forking
            .await
            .map_err(|error| failed("Claude could not fork the session", cause(error)))??;
        let Some(mut made) = made else {
            return Ok(None);
        };
        let detach = source.background_tasks.then_some(native.as_str());
        let sizes = self
            .compact_made(&mut made, detach, options, &servers)
            .await;
        let (after, at_cut) = match sizes {
            Ok(sizes) => sizes,
            Err(error) => {
                made.discard().await;
                return Err(error);
            }
        };
        Ok(Some(PreparedCompaction {
            native_thread_id: made.keep(),
            source_native_thread_id: native,
            cut_point: cut,
            after_token_count: Some(after),
            tokens_at_cut: Some(at_cut),
        }))
    }

    /// Forks the session up to `cut`. A task of its own: the copy is written
    /// also when nobody waits for it any more, and then goes again.
    fn fork_copy(
        self: &Arc<Self>,
        native: String,
        cut: String,
        projects: PathBuf,
    ) -> JoinHandle<Result<Option<Made>, AdapterError>> {
        let shared = Arc::clone(self);
        tokio::spawn(async move {
            let fork = ForkOptions {
                up_to_message_id: Some(cut.clone()),
                title: Some(transcript::TITLE.to_owned()),
                ..ForkOptions::default()
            };
            let host = &shared.adapter.host;
            let (ids, clock) = (Arc::clone(&host.ids), Arc::clone(&host.env.clock));
            let copy = shared
                .transcripts
                .fork_session(&native, fork, ids, clock)
                .await
                .map_err(|error| failed("Claude could not fork the session", cause(error)))?;
            if copy == native {
                return Ok(None);
            }
            Ok(Some(Made {
                shared: Arc::clone(&shared),
                projects,
                native: copy,
                cut,
                query: None,
                kept: false,
            }))
        })
    }

    /// Compacts the fork, without the tasks it inherited from the session
    /// `tasks_of`: its size then, and the session's at the cut.
    async fn compact_made(
        self: &Arc<Self>,
        made: &mut Made,
        tasks_of: Option<&str>,
        options: Options,
        servers: &[(String, Value)],
    ) -> Result<(u64, u64), AdapterError> {
        let copy = made.native.clone();
        if let Some(native) = tasks_of {
            let (projects, copy, native) = (made.projects.clone(), copy.clone(), native.to_owned());
            let unique = self.adapter.host.env.uuids.v4();
            let detached = blocking(move || {
                let Some((path, read)) = files::read(&projects, &copy, ReadOptions::default())?
                else {
                    return Ok(false);
                };
                if !transcript::is_unused_copy(read.entries.as_deref(), None) {
                    return Ok(false);
                }
                files::detach_tasks(&path, &native, &unique).map(|()| true)
            })
            .await
            .and_then(|detached| detached.map_err(cause))
            .map_err(|error| failed("Claude could not detach background tasks", error))?;
            if !detached {
                return Err(protocol(
                    "Claude could not detach background tasks from the copy",
                ));
            }
        }

        let clock = &*self.adapter.host.env.clock;
        let compaction = self.compact_copy(options, servers, &copy, made);
        let compaction = timeout(clock, PREPARE_TIMEOUT, compaction)
            .await
            .ok_or_else(|| protocol("Claude took too long to compact a copy of the session"))??;
        if !compaction.compacted {
            return Err(protocol("Claude did not compact the copy"));
        }
        // Closing the stream can return while the CLI still writes the summary.
        if let Some(query) = &made.query
            && timeout(clock, TEN_SECONDS, query.wait_exit())
                .await
                .is_none()
        {
            return Err(failed(
                "Claude could not compact a copy of the session",
                cause(std::io::Error::other("the CLI of the copy did not exit")),
            ));
        }
        // Without its size the copy cannot be shown to fit once the tail is added.
        match (compaction.after, compaction.at_cut) {
            (Some(after), Some(at_cut)) => Ok((after, at_cut)),
            _ => Err(protocol("Claude did not report the copy's size")),
        }
    }

    /// Runs `/compact` on the fork in a process of its own, with the MCP
    /// servers of the session, and closes it.
    async fn compact_copy(
        self: &Arc<Self>,
        mut options: Options,
        servers: &[(String, Value)],
        copy: &str,
        made: &mut Made,
    ) -> Result<Compacted, AdapterError> {
        options.resume = Some(copy.to_owned());
        let not_run =
            |error: Cause| failed("Claude could not compact a copy of the session", error);
        let Launched {
            query,
            mut messages,
            ..
        } = self
            .launch(None, options, servers, None, &mut made.query)
            .await
            .map_err(not_run)?;
        query
            .send(UserMessage::text("/compact"))
            .map_err(|error| not_run(cause(error)))?;
        let mut compacted = Compacted::default();
        loop {
            let message = tokio::select! {
                // The session closed; dropping the copy ends its process.
                () = self.ended.cancelled() => return Err(protocol("The session closed")),
                message = messages.next() => message,
            };
            let Some(message) = message else {
                break;
            };
            let message = message.map_err(|error| not_run(cause(error)))?;
            if compacted.take(&message.raw) {
                break;
            }
        }
        query.close();
        Ok(compacted)
    }

    pub(super) async fn apply_prepared_compaction(
        self: &Arc<Self>,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        let detail = format!(
            "Could not move Claude provider thread {} to its compacted copy",
            thread.id
        );
        let io_failed = |error: Cause| failed(&detail, error);
        let Some(source) = super::native_id(thread).map(str::to_owned) else {
            return Ok(None);
        };
        // No turn starts while the session moves.
        let _turns = self.turns.lock().await;
        let busy = || {
            let state = self.lock();
            state.events.active_turn().is_some() || state.events.owes_anything(&source)
        };
        {
            let state = self.lock();
            if source != prepared.source_native_thread_id
                || thread.native_conversation_head_ref.is_some()
                || state.events.native_thread_id(&source) != source
            {
                return Ok(None);
            }
        }
        // Closing the source drops what its process still owes the agent.
        if busy() {
            return Ok(None);
        }
        let projects = {
            let state = self.lock();
            let cwd = state.live.as_ref().and_then(|live| live.cwd.clone());
            self.projects(cwd.as_deref().or(Some(self.session.cwd.as_str())))
        };
        let read = |native: &str, options: ReadOptions| {
            let (projects, native) = (projects.clone(), native.to_owned());
            async move {
                blocking(move || files::read(&projects, &native, options))
                    .await
                    .and_then(|read| read.map_err(cause))
            }
        };
        let digest = ReadOptions {
            digest: true,
            ..ReadOptions::default()
        };
        let copy = read(&prepared.native_thread_id, digest)
            .await
            .map_err(io_failed)?;
        let Some((path, copy)) = copy else {
            return Ok(None);
        };
        let Some(copy_entries) = copy.entries.as_deref() else {
            return Ok(None);
        };
        if !transcript::is_unused_copy(Some(copy_entries), None) {
            return Ok(None);
        }
        let of_source = |live: bool| ReadOptions {
            live,
            keep_after: Some(prepared.cut_point.clone()),
            digest: false,
        };
        let plan = |entries, settled_cursor| {
            transcript::tail(&TailInput {
                source: entries,
                settled_cursor,
                copy: copy_entries,
                source_session: &source,
                copy_session: &prepared.native_thread_id,
                cut_point: &prepared.cut_point,
            })
            .is_some()
        };
        let open = read(&source, of_source(true)).await.map_err(io_failed)?;
        let Some((_, open)) = open else {
            return Ok(None);
        };
        if !plan(open.entries.as_deref(), None) || busy() {
            return Ok(None);
        }
        // Claude can still be writing the turn's last entries; only an exited
        // process is done.
        let settled_cursor = self
            .lock()
            .events
            .settled_cursor(&source)
            .map(str::to_owned);
        if !self.close_source(&source).await {
            return Ok(None);
        }
        let done = read(&source, of_source(false)).await.map_err(io_failed)?;
        let Some((_, done)) = done else {
            return Ok(None);
        };
        let Some(tail) = transcript::tail(&TailInput {
            source: done.entries.as_deref(),
            settled_cursor: settled_cursor.as_deref(),
            copy: copy_entries,
            source_session: &source,
            copy_session: &prepared.native_thread_id,
            cut_point: &prepared.cut_point,
        }) else {
            return Ok(None);
        };
        let lines = tail.lines(|| self.adapter.host.env.uuids.v4());
        let budget = tail.retained.as_deref().map(retained_budget);
        let digest = {
            let path = path.clone();
            blocking(move || files::digest(&path))
                .await
                .and_then(|digest| digest.map_err(cause))
                .map_err(io_failed)?
        };
        if Some(digest) != copy.digest {
            return Ok(None);
        }
        let now = self.adapter.host.env.now();
        let thread = moved(thread, &prepared.native_thread_id, budget, now)?;
        let ends = copy.ends_with_newline;
        blocking(move || files::append(&path, &lines, ends))
            .await
            .and_then(|appended| appended.map_err(cause))
            .map_err(io_failed)?;
        let mut state = self.lock();
        let copy = prepared.native_thread_id.clone();
        state.events.app_context_forgotten(&copy);
        self.adapter.adopted().insert(copy.clone(), None);
        state.opened.insert(copy);
        Ok(Some(thread))
    }

    /// Closes the CLI of the session that is moved from. `false` when it is
    /// still there after ten seconds.
    async fn close_source(&self, native: &str) -> bool {
        let live = {
            let mut state = self.lock();
            let is_live = state
                .live
                .as_ref()
                .is_some_and(|live| live.native == native);
            if !is_live {
                return true;
            }
            state.mark_stopping()
        };
        let Some((_, query, closed)) = live else {
            return true;
        };
        query.close();
        let gone = async {
            closed.cancelled().await;
            query.wait_exit().await;
        };
        let clock = &*self.adapter.host.env.clock;
        timeout(clock, TEN_SECONDS, gone).await.is_some()
    }

    pub(super) async fn discard_prepared_compaction(&self, prepared: &PreparedCompaction) {
        if prepared.native_thread_id == prepared.source_native_thread_id {
            return;
        }
        let cwd = {
            let state = self.lock();
            // The conversation is the copy once it was adopted, also while it
            // has nothing of its own that `files::discard` could see.
            let copy = &prepared.native_thread_id;
            if state.opened.contains(copy) || self.adapter.adopted().contains_key(copy) {
                return;
            }
            state.live.as_ref().and_then(|live| live.cwd.clone())
        };
        let cwd = cwd.unwrap_or_else(|| self.session.cwd.as_str().to_owned());
        discard_copy(
            self.projects(Some(&cwd)),
            prepared.native_thread_id.clone(),
            prepared.cut_point.clone(),
        )
        .await;
    }

    /// The turn that `attempt` starts is the one whose end a copy waits for.
    pub(super) fn copy_turn(state: &mut State, attempt: &RunAttemptId, may: bool) {
        if let Some(live) = &mut state.live {
            live.copies.begin(ClaudeEvents::turn_id(attempt), may);
        }
    }
}

/// The options of the running CLI without what ties it to its session and to
/// this server: the copy's CLI asks nobody.
fn copy_options(live: &Options, selection: &crate::catalog::Selection) -> Options {
    let mut options = live.clone();
    options.session_id = None;
    options.resume_session_at = None;
    options.fork_session = false;
    options.can_use_tool = None;
    options.on_user_dialog = None;
    options.supported_dialog_kinds = None;
    options.on_elicitation = None;
    options.hooks = Vec::new();
    options.effort = selection.effort.clone();
    options.model = Some(selection.api_model_id.clone());
    options.prompt_suggestions = Some(false);
    let mut settings = match options.settings.take() {
        Some(Settings::Inline(Value::Object(values))) => values,
        _ => Map::new(),
    };
    settings.insert("precomputeCompactionEnabled".to_owned(), false.into());
    options.settings = Some(Settings::Inline(Value::Object(settings)));
    options
}
