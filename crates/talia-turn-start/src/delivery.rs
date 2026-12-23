//! What the agent is told ahead of the user's words, and the session that
//! puts it there (`deliverContextHandoffs`, `ContextHandoffDelivery.ts:45-186`;
//! `makeDeliverySession` and `startWithHandoffs`,
//! `ProviderTurnStartService.ts:611-660, 3284-3455`).
//!
//! A handoff is stored as `pending` before it goes out, as `injected` once the
//! agent put it into its history, and as `inline` once it took the prompt. A `pending` one that stays behind says that nobody
//! knows what the native session holds.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use talia_contracts::{
    OrchestrationV2ContextHandoffDelivery as Delivery,
    OrchestrationV2ContextHandoffDeliveryStatus as DeliveryStatus,
    OrchestrationV2ContextHandoffStatus as HandoffStatus,
    OrchestrationV2ContextHandoffStrategy as Strategy,
};
use talia_kernel::{Cause, SinkError, Write, cause};
use talia_model::*;
use talia_prims::js;
use talia_provider::*;
use talia_rules::history::{self, Omitted, Selection};

use crate::handoff::{self, Earlier};
use crate::prompt;
use crate::starter::Start;

/// The prompt of one run, as the server composed it.
#[derive(Clone, Debug)]
pub(crate) struct Prompt {
    /// The user's words, with the sender and the output schema.
    pub text: String,
    /// Notes of the server; empty when there are none.
    pub context: String,
    /// The user's files.
    pub attachments: Vec<ChatAttachment>,
    /// Messages in `text` that the attempt before this one was sent and did not
    /// read.
    pub carried_steers: Vec<MessageId>,
    /// The provider runs this message as a command.
    pub slash_command: bool,
    /// The turn continues after a restart by being told so, not natively.
    pub continues_with_note: bool,
}

impl Prompt {
    pub fn carries_context(&self) -> bool {
        !self.context.is_empty() || self.continues_with_note
    }

    /// The turn as the agent gets it, with `context` ahead of the words.
    fn apply(&self, mut turn: StartTurn, context: &str, files: Vec<ChatAttachment>) -> StartTurn {
        if self.continues_with_note {
            turn.restart_continuation_of = None;
        }
        let prompted = !context.is_empty() || !files.is_empty();
        if turn.resume && !prompted {
            return turn;
        }
        // A resume with context needs a request, or the agent has nothing to do.
        let request = if turn.resume && self.text.is_empty() {
            prompt::RESUME
        } else {
            &self.text
        };
        let text = if self.slash_command {
            self.text.clone()
        } else {
            prompt::with_context(context, request)
        };
        turn.resume = false;
        turn.inline_context_length =
            (text != self.text).then(|| js::utf16_len(&text) - js::utf16_len(&self.text));
        turn.message.text = text;
        turn.message.attachments.splice(0..0, files);
        turn
    }
}

/// The request takes so much room that no history fits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NoRoom;

impl NoRoom {
    fn failure(self) -> KnownFailure {
        KnownFailure("The request leaves too little context for a provider handoff. Shorten the request or use a larger-context model; the current request has not been truncated.".into())
    }
}

/// Handoffs packed for one native session.
pub(crate) struct Parcel {
    pending: Vec<ContextHandoff>,
    selection: Selection,
    native: Option<String>,
    run_id: RunId,
}

impl Parcel {
    /// `None` when the session `native` has all of it.
    pub fn pack(
        earlier: &Earlier,
        native: Option<&str>,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<Option<Self>, NoRoom> {
        let pending = earlier.handoffs.iter().filter(|handoff| {
            handoff::delivery(handoff).is_none_or(|delivery| {
                native != Some(delivery.native_thread_id.as_str())
                    || delivery.status == DeliveryStatus::Pending
            })
        });
        let pending: Vec<ContextHandoff> = pending.cloned().collect();
        if pending.is_empty() {
            return Ok(None);
        }
        let budget = earlier.budget;
        let mut coverage = coverage(&pending, thread_id, budget);
        let mut seen: HashSet<&TurnItemId> = earlier.told.iter().collect();
        let histories = || pending.iter().filter_map(|handoff| history_of(handoff));
        let messages = histories().flat_map(|history| &history.messages);
        let messages = messages.filter(|message| seen.insert(&message.item_id));
        let messages: Vec<HistoricalMessage> = messages.map(quoted).collect();
        let summaries = pending
            .iter()
            .filter(|handoff| history_of(handoff).is_none());
        let summaries: Vec<&str> = summaries
            .map(|handoff| handoff.summary_text.as_str())
            .collect();
        let summaries = prompt::quote_slash_commands(&summaries.join("\n\n"));
        if !summaries.is_empty() {
            let with = format!("{coverage}\n{summaries}");
            if history::cost(&[], &with) + 512 <= budget {
                coverage = with;
            }
        }
        let omitted = Omitted {
            count: histories().map(|history| history.omitted_items).sum(),
            ids: histories()
                .flat_map(|history| history.omitted_item_ids.iter().flatten().flatten())
                .cloned()
                .collect(),
        };
        let selection = history::select(messages, &coverage, &omitted, budget);
        if history::cost(&selection.messages, &selection.context) > budget {
            return Err(NoRoom);
        }
        Ok(Some(Self {
            pending,
            selection,
            native: native.map(str::to_owned),
            run_id: run_id.clone(),
        }))
    }

    /// Nobody knows whether the native session holds these already.
    fn is_uncertain(&self) -> bool {
        self.pending.iter().any(|handoff| {
            handoff::delivery(handoff).is_some_and(|delivery| {
                self.native.as_ref() == Some(&delivery.native_thread_id)
                    && delivery.status == DeliveryStatus::Pending
            })
        })
    }

    fn context(&self) -> String {
        history::render(&self.selection.messages, &self.selection.context)
    }

    /// The handoffs with a note of what the session got.
    fn marked(&self, status: DeliveryStatus) -> Vec<ContextHandoff> {
        let selected = &self.selection;
        let left: HashSet<&TurnItemId> = selected.omitted_ids.iter().collect();
        let marked = self.pending.iter().map(|handoff| {
            let mut handoff = handoff.clone();
            let Some(native) = &self.native else {
                return handoff;
            };
            let history = history_of(&handoff);
            let own = || history.iter().flat_map(|history| &history.messages);
            let before = history.iter().flat_map(|history| {
                let ids = history.omitted_item_ids.iter().flatten();
                ids.flatten().cloned()
            });
            let now = own().filter(|message| left.contains(&message.item_id));
            let omitted = before.chain(now.map(|message| message.item_id.clone()));
            let omitted: Vec<TurnItemId> = omitted.collect();
            let ids: HashSet<&TurnItemId> = own().map(|message| &message.item_id).collect();
            let sent = selected.messages.iter().map(|message| &message.item_id);
            let sent = sent.filter(|id| ids.contains(id)).cloned();
            let delivery = Delivery {
                native_thread_id: native.clone(),
                status,
                run_id: Some(Some(self.run_id.clone())),
                item_ids: sent.collect(),
                omitted_item_ids: Some(Some(omitted)),
            };
            handoff.delivery = Some(Some(delivery));
            handoff
        });
        marked.collect()
    }
}

fn history_of(
    handoff: &ContextHandoff,
) -> Option<&talia_contracts::OrchestrationV2ContextHandoffHistory> {
    handoff.history.as_ref().and_then(Option::as_ref)
}

/// An old command must not run again; what it was is noted before it is
/// quoted. Older records do not say whether a `/compact` had files, so it stays
/// a request.
fn quoted(message: &HistoricalMessage) -> HistoricalMessage {
    let mut quoted = message.clone();
    if message.role.as_str() == "user" && prompt::is_compact_text(&message.text) {
        let compaction = message.compaction_command.flatten() == Some(true);
        quoted.compaction_command = Some(Some(compaction));
    }
    quoted.text = prompt::quote_slash_commands(&message.text);
    quoted
}

fn coverage(pending: &[ContextHandoff], thread_id: &ThreadId, budget: i64) -> String {
    let lines = pending.iter().map(|handoff| {
        let strategy = match handoff.strategy {
            Strategy::ForkDeltaSummary => "merge_back / fork_delta_summary",
            strategy => strategy.as_str(),
        };
        let covered = history_of(handoff).map(|history| history.coverage.clone());
        let covered = covered.unwrap_or_else(|| {
            let runs = &handoff.covered_run_ordinals;
            format!(
                "From thread {}, runs {}-{}. Recover history with t3_thread_read, view=activity, afterPosition=-1; paginate with afterPosition=nextPosition, and use itemId/textOffset for long items.",
                handoff.thread_id, runs.from, runs.to
            )
        });
        format!("Context handoff ({strategy}):\n{covered}")
    });
    let lines = lines.collect::<Vec<_>>().join("\n");
    // Compared with half the budget, without the fraction.
    let size = history::cost(&[], &lines);
    if size <= 4_000 && size * 2 <= budget {
        return lines;
    }
    let mut strategies: Vec<&str> = Vec::new();
    for handoff in pending {
        if !strategies.contains(&handoff.strategy.as_str()) {
            strategies.push(handoff.strategy.as_str());
        }
    }
    format!(
        "Context handoff ({}). {} handoff records; detailed coverage references omitted. Recover an omitted item only when the request needs it, with t3_thread_read({{threadId:\"{thread_id}\",view:\"activity\",itemId:\"<omitted item ID>\",maxCharsPerItem:4000}}); continue long text with textOffset=nextTextOffset until null. Follow fork/handoff source references in activity. Items included below need no read.",
        strategies.join(", "),
        pending.len()
    )
}

/// The handoffs in the prompt that is out. The run gets them back when the
/// agent drops the prompt.
#[derive(Default)]
pub(crate) struct Inline(tokio::sync::Mutex<InlineState>);

#[derive(Default)]
struct InlineState {
    handoffs: Vec<ContextHandoff>,
    dropped: bool,
}

impl Inline {
    pub async fn dropped(&self) -> Vec<ContextHandoff> {
        let mut state = self.0.lock().await;
        state.dropped = true;
        state.handoffs.clone()
    }
}

/// Whether the agent refused before it took the prompt, so that its session
/// holds nothing of it.
fn refused(error: &AdapterError) -> bool {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(error);
    for _ in 0..16 {
        let Some(error) = next else { break };
        let error = match error.downcast_ref::<Cause>() {
            Some(shared) => &**shared as &(dyn std::error::Error + 'static),
            None => error,
        };
        if let Some(AdapterError::TurnStart {
            refused_before_prompt: true,
            ..
        }) = error.downcast_ref()
        {
            return true;
        }
        next = error.source();
    }
    find_cause::<NativeSessionLoadFailed>(error).is_some()
}

impl Start {
    async fn store_handoffs(&self, handoffs: Vec<ContextHandoff>) -> Result<(), SinkError> {
        for mut handoff in handoffs {
            let now = self.env().now();
            handoff.updated_at = now;
            let body = EventBody::ContextHandoffUpdated(Box::new(handoff));
            let draft = self.draft(now, body).run(self.run().id.clone());
            let write = Write {
                events: vec![draft.with_id(self.env().event_id())],
                ..Write::default()
            };
            self.sink().write(write).await?;
        }
        Ok(())
    }

    /// Puts what the session missed into its history, where the agent can take
    /// it there. What is left for the prompt comes back.
    async fn deliver_missed(
        &self,
        session: &Arc<dyn SessionRuntime>,
        earlier: &Earlier,
        turn: &StartTurn,
        command: bool,
    ) -> Result<Option<Parcel>, AdapterError> {
        let fails = |error: Cause| self.turn_start_error(session, error);
        let injects = session.features().inject_history;
        // Commands carry no history; the next message still owes it.
        if command && !injects {
            return Ok(None);
        }
        let native = crate::records::native_id(&turn.provider_thread);
        let packed = Parcel::pack(earlier, native, &self.thread().id, &self.run().id);
        let parcel = match packed {
            Ok(Some(parcel)) => parcel,
            Ok(None) => return Ok(None),
            Err(_) if command => return Ok(None),
            Err(error) => return Err(fails(cause(error.failure()))),
        };
        let store = async |handoffs| {
            let stored = self.store_handoffs(handoffs).await;
            stored.map_err(|error| fails(cause(error)))
        };
        if injects && native.is_some() && parcel.is_uncertain() {
            let error = "Historical context delivery is uncertain; replace the native thread before retrying.";
            return Err(fails(cause(KnownFailure(error.into()))));
        }
        store(parcel.marked(DeliveryStatus::Pending)).await?;
        if injects && native.is_some() {
            let selected = &parcel.selection;
            let (messages, context) = (selected.messages.clone(), selected.context.clone());
            let injected = session.inject_history(&turn.provider_thread, messages, context);
            let injected = injected.await;
            if injected.map_err(|error| self.as_turn_start(session, error))? {
                store(parcel.marked(DeliveryStatus::Injected)).await?;
                return Ok(None);
            }
        }
        if command {
            store(parcel.pending).await?;
            return Ok(None);
        }
        Ok(Some(parcel))
    }

    /// Sends the prompt with everything that goes ahead of it, unless the run
    /// was stopped (`startWithHandoffs`).
    pub async fn send(
        &self,
        session: &Arc<dyn SessionRuntime>,
        prompt: &Prompt,
        earlier: &Earlier,
        inline: &Inline,
        turn: StartTurn,
        compact: bool,
    ) -> Result<(), AdapterError> {
        let command = compact || prompt.slash_command;
        let fails = |error: Cause| self.turn_start_error(session, error);
        let parcel = self
            .deliver_missed(session, earlier, &turn, command)
            .await?;
        let running = self.current().is(&[RunStatus::Running]).await;
        if !running.map_err(|error| fails(cause(error)))? {
            return Ok(());
        }
        let side_chat = earlier.side_chat.as_ref().map(|handoff| {
            let mut pending = handoff.clone();
            pending.delivery = None;
            pending.target_run_id = self.run().id.clone();
            pending.to_provider_thread_id = turn.provider_thread.id.clone();
            pending
        });
        // An earlier session took it: it waits again until this one does.
        let again = side_chat.iter().filter(|_| {
            let mut earlier = earlier.side_chat.iter();
            earlier.any(|handoff| handoff.delivery.is_some())
        });
        let again: Vec<ContextHandoff> = again.cloned().collect();
        let native = crate::records::native_id(&turn.provider_thread).map(str::to_owned);
        let target = turn.provider_thread.id.clone();
        let mut context = Vec::new();
        let mut sending = Vec::new();
        if let Some(parcel) = &parcel {
            let handoffs = parcel.pending.iter().cloned().map(|mut handoff| {
                if Some(&handoff.id) == earlier.retry.as_ref() {
                    handoff.status = HandoffStatus::Superseded;
                }
                handoff
            });
            sending.extend(handoffs);
            context.push(parcel.context());
        }
        sending.extend(side_chat.iter().cloned());
        // Noted before the prompt goes out: the agent can drop it at once.
        inline.0.lock().await.handoffs = sending;
        let digest = side_chat.as_ref().filter(|_| !command);
        let digest = digest.map(|handoff| handoff.summary_text.clone());
        context.extend(digest.clone());
        context.push(prompt.context.clone());
        context.retain(|part| !part.is_empty());
        let files = if command {
            Vec::new()
        } else {
            let files = earlier.attachments.iter().filter(|missed| {
                let id = handoff::attachment_id(missed);
                let mut own = turn.message.attachments.iter();
                !own.any(|own| handoff::attachment_id(own) == id)
            });
            files.cloned().collect()
        };
        let turn = prompt.apply(turn, &context.join("\n\n"), files);
        let sent = if turn.resume && !session.features().resume_turn {
            Err(AdapterError::ResumeUnsupported {
                driver: session.driver().clone(),
                thread: self.provider_thread.id.clone(),
            })
        } else if compact {
            session.compact_thread(turn).await
        } else {
            session.start_turn(turn).await
        };
        let run = self.run().id.as_str();
        if let Err(error) = sent {
            if refused(&error) {
                let unsent = parcel.map(|parcel| parcel.pending).unwrap_or_default();
                let unsent = unsent.into_iter().chain(again).collect();
                if let Err(error) = self.store_handoffs(unsent).await {
                    tracing::warn!(run, %error, "cannot store that the agent got no history");
                }
            }
            return Err(self.as_turn_start(session, error));
        }
        let taken = parcel.map(|parcel| parcel.marked(DeliveryStatus::Inline));
        let digest = digest.is_some_and(|digest| !digest.is_empty());
        let side_chat = match (&earlier.side_chat, native) {
            _ if command => again,
            (Some(handoff), Some(native)) if digest => {
                let mut handoff = handoff.clone();
                handoff.to_provider_thread_id = target;
                handoff.delivery = Some(Some(Delivery {
                    native_thread_id: native,
                    status: DeliveryStatus::Inline,
                    run_id: Some(Some(self.run().id.clone())),
                    item_ids: Vec::new(),
                    omitted_item_ids: None,
                }));
                vec![handoff]
            }
            _ => Vec::new(),
        };
        let state = inline.0.lock().await;
        if !state.dropped {
            // The agent has it: a turn that runs does not fail for a note.
            for taken in taken.into_iter().chain([side_chat]) {
                if let Err(error) = self.store_handoffs(taken).await {
                    tracing::warn!(run, %error, "cannot store that the agent got the history");
                }
            }
        }
        Ok(())
    }
}

/// The session of a run whose first turn carries context.
pub(crate) struct DeliverySession {
    start: Arc<Start>,
    session: Arc<dyn SessionRuntime>,
    prompt: Prompt,
    earlier: Earlier,
    inline: Arc<Inline>,
    pending: AtomicBool,
}

impl DeliverySession {
    pub fn new(
        start: Arc<Start>,
        session: Arc<dyn SessionRuntime>,
        prompt: Prompt,
        earlier: Earlier,
        inline: Arc<Inline>,
    ) -> Self {
        Self {
            start,
            session,
            prompt,
            earlier,
            inline,
            pending: AtomicBool::new(true),
        }
    }

    async fn deliver(&self, turn: StartTurn, compact: bool) -> Result<(), AdapterError> {
        if self.pending.swap(false, Ordering::AcqRel) {
            let (prompt, earlier) = (&self.prompt, &self.earlier);
            let start = &self.start;
            let sent = start.send(&self.session, prompt, earlier, &self.inline, turn, compact);
            return sent.await;
        }
        if compact {
            self.session.compact_thread(turn).await
        } else {
            self.session.start_turn(turn).await
        }
    }
}

#[async_trait]
impl SessionRuntime for DeliverySession {
    fn instance_id(&self) -> &ProviderInstanceId {
        self.session.instance_id()
    }
    fn driver(&self) -> &ProviderDriverKind {
        self.session.driver()
    }
    fn provider_session(&self) -> &ProviderSession {
        self.session.provider_session()
    }
    fn shown_session(&self) -> ProviderSession {
        self.session.shown_session()
    }
    fn mcp_apps(&self) -> Option<&dyn McpApps> {
        self.session.mcp_apps()
    }
    fn mcp_sign_in(&self) -> Option<&dyn McpSignIn> {
        self.session.mcp_sign_in()
    }
    fn features(&self) -> SessionFeatures {
        let mut features = self.session.features();
        // Context turns the resume into a prompt, which needs no native resume.
        features.resume_turn |= self.pending.load(Ordering::Acquire);
        features
    }
    fn idle_timeout_ms(&self) -> Option<u64> {
        self.session.idle_timeout_ms()
    }
    fn viewed_idle_timeout_ms(&self) -> Option<u64> {
        self.session.viewed_idle_timeout_ms()
    }
    async fn viewed_idle_invalidated(&self) {
        self.session.viewed_idle_invalidated().await;
    }
    fn is_usage_login_current(&self, retry: Option<(&str, &str)>) -> Option<bool> {
        self.session.is_usage_login_current(retry)
    }
    fn model_context_window(&self, selection: &ModelSelection) -> Option<u64> {
        self.session.model_context_window(selection)
    }
    fn can_reuse_context_usage(&self, previous: &ModelSelection, next: &ModelSelection) -> bool {
        self.session.can_reuse_context_usage(previous, next)
    }
    async fn ensure_thread(&self, input: EnsureThread) -> Result<ProviderThread, AdapterError> {
        self.session.ensure_thread(input).await
    }
    async fn resume_thread(&self, input: ResumeThread) -> Result<ProviderThread, AdapterError> {
        self.session.resume_thread(input).await
    }
    async fn start_turn(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.deliver(input, false).await
    }
    async fn steer_turn(&self, input: SteerTurn) -> Result<(), AdapterError> {
        self.session.steer_turn(input).await
    }
    async fn native_turn_kept(
        &self,
        thread: &ProviderThread,
        native_turn_id: &str,
    ) -> Result<bool, AdapterError> {
        self.session.native_turn_kept(thread, native_turn_id).await
    }
    async fn interrupt_turn(&self, input: InterruptTurn) -> Result<(), AdapterError> {
        self.session.interrupt_turn(input).await
    }
    async fn respond_to_request(&self, input: RequestResponse) -> Result<(), AdapterError> {
        self.session.respond_to_request(input).await
    }
    async fn read_thread_snapshot(
        &self,
        thread: &ProviderThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        self.session.read_thread_snapshot(thread).await
    }
    async fn rollback_thread(&self, input: RollbackThread) -> Result<ThreadSnapshot, AdapterError> {
        self.session.rollback_thread(input).await
    }
    async fn fork_thread(&self, input: ForkThread) -> Result<ProviderThread, AdapterError> {
        self.session.fork_thread(input).await
    }
    async fn has_background_work(&self, thread: Option<&ProviderThread>) -> bool {
        self.session.has_background_work(thread).await
    }
    async fn compact_thread(&self, input: StartTurn) -> Result<(), AdapterError> {
        self.deliver(input, true).await
    }
    fn prepares_compaction(&self) -> bool {
        self.session.prepares_compaction()
    }
    fn compaction_requires_unpinned_head(&self) -> bool {
        self.session.compaction_requires_unpinned_head()
    }
    async fn compaction_threshold(&self, native_thread_id: &str) -> Option<u64> {
        self.session.compaction_threshold(native_thread_id).await
    }
    async fn prepare_compaction(
        &self,
        thread: &ProviderThread,
        selection: &ModelSelection,
    ) -> Result<Option<PreparedCompaction>, AdapterError> {
        self.session.prepare_compaction(thread, selection).await
    }
    async fn apply_prepared_compaction(
        &self,
        thread: &ProviderThread,
        prepared: &PreparedCompaction,
        selection: &ModelSelection,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        let session = &self.session;
        session
            .apply_prepared_compaction(thread, prepared, selection)
            .await
    }
    async fn discard_prepared_compaction(&self, prepared: &PreparedCompaction) {
        self.session.discard_prepared_compaction(prepared).await;
    }
    async fn inject_history(
        &self,
        thread: &ProviderThread,
        messages: Vec<HistoricalMessage>,
        context: String,
    ) -> Result<bool, AdapterError> {
        self.session.inject_history(thread, messages, context).await
    }
    async fn apply_model_selection(
        &self,
        thread: &ProviderThread,
        selection: ModelSelection,
    ) -> Result<(), AdapterError> {
        self.session.apply_model_selection(thread, selection).await
    }
    async fn apply_thread_title(
        &self,
        thread: &ProviderThread,
        title: String,
    ) -> Result<(), AdapterError> {
        self.session.apply_thread_title(thread, title).await
    }
    async fn stop_task(
        &self,
        thread: &ProviderThread,
        task_id: String,
    ) -> Result<(), AdapterError> {
        self.session.stop_task(thread, task_id).await
    }
    async fn stop_subagent(
        &self,
        input: StopSubagent,
    ) -> Result<Option<SubagentOutcome>, AdapterError> {
        self.session.stop_subagent(input).await
    }
    async fn unload_thread(
        &self,
        thread: &ProviderThread,
        await_closed: bool,
    ) -> Result<(), AdapterError> {
        self.session.unload_thread(thread, await_closed).await
    }
    async fn await_background_tasks(
        &self,
        input: AwaitTasks,
    ) -> Result<Result<Vec<String>, UnmatchedTasks>, AdapterError> {
        self.session.await_background_tasks(input).await
    }
    async fn archive_thread(&self, thread: &ProviderThread) -> Result<(), AdapterError> {
        self.session.archive_thread(thread).await
    }
    fn is_thread_archived(&self, thread: &ProviderThread) -> bool {
        self.session.is_thread_archived(thread)
    }
    async fn end_restart_load(&self, thread: &ProviderThread, run: &RunId) {
        self.session.end_restart_load(thread, run).await;
    }
    fn retry_restart_load(&self, thread: &ProviderThread, run: &RunId, retry: &RunId) {
        self.session.retry_restart_load(thread, run, retry);
    }
    async fn upload_feedback(
        &self,
        thread: &ProviderThread,
        reason: Option<String>,
    ) -> Option<Result<String, AdapterError>> {
        self.session.upload_feedback(thread, reason).await
    }
    async fn close(&self) {
        self.session.close().await;
    }
    async fn force_close(&self) {
        self.session.force_close().await;
    }
}
