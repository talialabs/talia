use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use futures_util::StreamExt;
use futures_util::stream;
use talia_model::*;
use tokio::sync::mpsc;

use crate::ports::Overlay;
use crate::reads::{ReadError, Reads, RecordFilter, TurnStartContext};
use crate::sink::*;

/// Replaces a record by id. The real rules (what a late update may not change)
/// are `talia-fold`'s; a test that depends on them belongs there.
pub struct UpsertOverlay;

macro_rules! upsert {
    ($list:expr, $record:expr) => {{
        let record = $record.as_ref().clone();
        match $list.iter_mut().find(|old| old.id == record.id) {
            Some(old) => *old = record,
            None => $list.push(record),
        }
    }};
}

impl Overlay for UpsertOverlay {
    fn apply(&self, records: &mut ThreadRecords, events: &[Event]) {
        for event in events {
            match &event.body {
                EventBody::RunCreated(r) | EventBody::RunUpdated(r) => upsert!(records.runs, r),
                EventBody::RunAttemptCreated(r) | EventBody::RunAttemptUpdated(r) => {
                    upsert!(records.attempts, r)
                }
                EventBody::NodeUpdated(r) => upsert!(records.nodes, r),
                EventBody::SubagentUpdated(r) => upsert!(records.subagents, r),
                EventBody::ProviderSessionAttached(r) | EventBody::ProviderSessionUpdated(r) => {
                    upsert!(records.provider_sessions, r)
                }
                EventBody::ProviderThreadUpdated(r) => upsert!(records.provider_threads, r),
                EventBody::ProviderTurnUpdated(r) => upsert!(records.provider_turns, r),
                EventBody::RuntimeRequestUpdated(r) => upsert!(records.runtime_requests, r),
                EventBody::MessageUpdated(r) => upsert!(records.messages, r),
                EventBody::CheckpointScopeCreated(r) => upsert!(records.checkpoint_scopes, r),
                EventBody::CheckpointCaptured(r) => upsert!(records.checkpoints, r),
                EventBody::ContextHandoffUpdated(r) => upsert!(records.context_handoffs, r),
                EventBody::ContextTransferCreated(r) | EventBody::ContextTransferUpdated(r) => {
                    upsert!(records.context_transfers, r)
                }
                EventBody::ThreadCreated(r)
                | EventBody::ThreadMetadataUpdated(r)
                | EventBody::ThreadModelSelectionUpdated(r)
                | EventBody::ThreadRuntimeModeUpdated(r)
                | EventBody::ThreadInteractionModeUpdated(r)
                | EventBody::ThreadProviderSwitched(r) => records.thread = r.as_ref().clone(),
                other => panic!("UpsertOverlay does not know {}", other.kind()),
            }
        }
    }
}

/// Records in memory. Answers only the lists that were asked for and ignores
/// the filter: give it the rows the filter should leave.
#[derive(Clone, Default)]
pub struct FakeReads {
    pub threads: HashMap<ThreadId, ThreadRecords>,
}

impl FakeReads {
    pub fn with(records: ThreadRecords) -> Self {
        let threads = HashMap::from([(records.thread.id.clone(), records)]);
        Self { threads }
    }
}

#[async_trait]
impl Reads for FakeReads {
    /// What the thread's own messages and answers name; it has no forks.
    async fn thread_attachment_ids(
        &self,
        thread_id: &ThreadId,
        _include_shown_by_live_fork: bool,
    ) -> Result<Vec<String>, ReadError> {
        let Some(records) = self.threads.get(thread_id) else {
            return Ok(Vec::new());
        };
        let messages = records.messages.iter().map(serde_json::to_value);
        let items = records.turn_items.iter().map(serde_json::to_value);
        let mut ids: Vec<String> = Vec::new();
        for record in messages.chain(items).flatten() {
            let sent = record["attachments"].as_array().into_iter();
            let answers = record["questionAnswer"]["attachmentsByQuestionId"].as_object();
            let answered = answers
                .into_iter()
                .flat_map(|questions| questions.values().filter_map(|files| files.as_array()));
            for attachment in sent.chain(answered).flatten() {
                if let Some(id) = attachment["id"].as_str()
                    && !ids.iter().any(|known| known == id)
                {
                    ids.push(id.to_owned());
                }
            }
        }
        Ok(ids)
    }

    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        Ok(self.threads.get(thread_id).map(|r| r.thread.clone()))
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        _filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let all = self.threads.get(thread_id);
        let all = all.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;
        let mut records = ThreadRecords::of(all.thread.clone());
        macro_rules! copy {
            ($($field:ident => $list:ident),* $(,)?) => {
                for field in fields {
                    match field { $(RecordField::$field => records.$list = all.$list.clone()),* }
                }
            };
        }
        copy!(
            Runs => runs, Attempts => attempts, Nodes => nodes, Subagents => subagents,
            ProviderSessions => provider_sessions, ProviderThreads => provider_threads,
            ProviderTurns => provider_turns, RuntimeRequests => runtime_requests,
            Messages => messages, Plans => plans, TurnItems => turn_items,
            CheckpointScopes => checkpoint_scopes, Checkpoints => checkpoints,
            ContextHandoffs => context_handoffs, ContextTransfers => context_transfers,
        );
        Ok(records)
    }

    /// Every nested thread there is, whatever its family.
    async fn live_nested_threads(
        &self,
        _thread_id: &ThreadId,
    ) -> Result<Vec<(ThreadId, ThreadId)>, ReadError> {
        let live = self.threads.values().map(|records| &records.thread);
        let live = live.filter(|thread| thread.deleted_at.is_none());
        let mut nested: Vec<_> = live
            .filter_map(|thread| {
                let lineage = serde_json::to_value(&thread.lineage).ok()?;
                let nested =
                    lineage["relationshipToParent"] == "subagent" || lineage["sideChat"] == true;
                let parent = thread.lineage.parent_thread_id.clone();
                parent
                    .filter(|_| nested)
                    .map(|parent| (thread.id.clone(), parent))
            })
            .collect();
        nested.sort();
        Ok(nested)
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let wanted = serde_json::json!(item_id);
        let items = self.threads.get(thread_id).map(|r| r.turn_items.iter());
        // The item is a union; its id is read from the JSON.
        Ok(items
            .into_iter()
            .flatten()
            .find(|item| serde_json::to_value(item).is_ok_and(|json| json["id"] == wanted))
            .cloned())
    }

    /// Every record, complete, without routable subagents.
    async fn turn_start(
        &self,
        thread_id: &ThreadId,
        _run_id: &RunId,
    ) -> Result<TurnStartContext, ReadError> {
        let records = self.threads.get(thread_id).cloned();
        let records = records.ok_or_else(|| ReadError::NotFound(thread_id.clone()))?;
        Ok(TurnStartContext {
            has_conversation: records.messages.len() > 1,
            records,
            omitted_completed_runs: false,
            routable_subagents: Vec::new(),
        })
    }
}

#[derive(Default)]
struct Log {
    events: Vec<Arc<StoredEvent>>,
    commits: Vec<CommandCommit>,
    writes: usize,
    receipts: HashMap<CommandId, CommandReceipt>,
    live: Vec<mpsc::UnboundedSender<Arc<StoredEvent>>>,
}

impl Log {
    fn append(&mut self, command: Option<&CommandId>, events: Vec<Event>) -> Vec<Arc<StoredEvent>> {
        let mut stored = Vec::new();
        for event in events {
            let event = Arc::new(StoredEvent {
                sequence: self.events.len() as i64 + 1,
                command_id: command.cloned(),
                event,
            });
            self.events.push(Arc::clone(&event));
            self.live
                .retain(|live| live.send(Arc::clone(&event)).is_ok());
            stored.push(event);
        }
        stored
    }
}

/// An event log in memory with receipts and subscriptions. Of the guards it
/// honours only [`Guard::OnlyIf`]; any other guard counts as satisfied.
#[derive(Clone, Default)]
pub struct FakeSink(Arc<Mutex<Log>>);

impl FakeSink {
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn events(&self) -> Vec<Arc<StoredEvent>> {
        self.log().events.clone()
    }
    /// The commands committed, with their effects.
    pub fn commits(&self) -> Vec<CommandCommit> {
        self.log().commits.clone()
    }
    pub fn write_count(&self) -> usize {
        self.log().writes
    }
}

#[async_trait]
impl EventSink for FakeSink {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        let mut log = self.log();
        if let Some(receipt) = log.receipts.get(&commit.command_id).cloned() {
            let of_command =
                |e: &&Arc<StoredEvent>| e.command_id.as_ref() == Some(&commit.command_id);
            return Ok(Committed {
                receipt,
                events: log.events.iter().filter(of_command).cloned().collect(),
                committed: false,
                cancelled_effects: 0,
            });
        }
        let events = log.append(Some(&commit.command_id), commit.events.clone());
        let receipt = CommandReceipt {
            command_id: commit.command_id.clone(),
            thread_id: commit.thread_id.clone(),
            command_type: commit.command_type.to_owned(),
            accepted_at: commit.accepted_at,
            result_sequence: log.events.len() as i64,
            status: ReceiptStatus::Accepted,
            error: None,
        };
        log.receipts
            .insert(commit.command_id.clone(), receipt.clone());
        log.commits.push(commit);
        Ok(Committed {
            receipt,
            events,
            committed: true,
            cancelled_effects: 0,
        })
    }

    async fn commit_rejected(
        &self,
        rejected: RejectedCommand,
    ) -> Result<CommandReceipt, SinkError> {
        let mut log = self.log();
        let receipt = CommandReceipt {
            command_id: rejected.command_id.clone(),
            thread_id: rejected.thread_id,
            command_type: rejected.command_type.to_owned(),
            accepted_at: rejected.rejected_at,
            result_sequence: log.events.len() as i64,
            status: ReceiptStatus::Rejected,
            error: Some(rejected.error),
        };
        let stored = log.receipts.entry(rejected.command_id).or_insert(receipt);
        Ok(stored.clone())
    }

    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        if let Guard::OnlyIf(holds) = write.guard
            && !holds()
        {
            return Ok(Written::default());
        }
        let mut log = self.log();
        log.writes += 1;
        let events = log.append(write.command_id.as_ref(), write.events);
        Ok(Written {
            committed: true,
            events,
        })
    }

    /// The fake keeps no order of items.
    async fn reserve_turn_item(
        &self,
        _thread_id: &ThreadId,
        _item_id: &TurnItemId,
        _run_id: Option<&RunId>,
    ) -> Result<(), SinkError> {
        Ok(())
    }

    async fn receipt(&self, command_id: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        Ok(self.log().receipts.get(command_id).cloned())
    }

    async fn latest_sequence(&self, thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
        let log = self.log();
        let mut newest = log.events.iter().rev();
        let last = newest.find(|e| thread_id.is_none_or(|id| e.event.thread_id == *id));
        Ok(last.map_or(0, |e| e.sequence))
    }

    fn subscribe(&self, wanted: Subscription) -> EventStream {
        let mut log = self.log();
        let through = wanted.through_sequence;
        let matches = move |event: &Arc<StoredEvent>| {
            event.sequence > wanted.after_sequence
                && through.is_none_or(|last| event.sequence <= last)
                && wanted
                    .kind
                    .is_none_or(|kind| event.event.body.kind() == kind)
                && wanted.filter.includes(&event.event.body)
                && wanted
                    .thread_id
                    .as_ref()
                    .is_none_or(|id| event.event.thread_id == *id)
        };
        let stored: Vec<_> = log
            .events
            .iter()
            .filter(|e| matches(e))
            .cloned()
            .map(Ok)
            .collect();
        if through.is_some() {
            return stream::iter(stored).boxed();
        }
        let (send, receive) = mpsc::unbounded_channel();
        log.live.push(send);
        let live = stream::unfold(receive, |mut receive| async move {
            receive.recv().await.map(|event| (event, receive))
        });
        let live = live
            .filter(move |event| std::future::ready(matches(event)))
            .map(Ok);
        stream::iter(stored).chain(live).boxed()
    }
}
