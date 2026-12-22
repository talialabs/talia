//! Services that fail the first times they are asked.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use talia_app::Need;
use talia_kernel::{
    CommandCommit, CommandReceipt, Committed, DispatchError, DispatchOptions, Dispatched,
    Dispatcher, EventSink, EventStream, ReadError, Reads, RecordFilter, RejectedCommand, SinkError,
    Subscription, ThreadGuard, Write, Written, cause,
};
use talia_model::*;

/// How many more times something fails.
#[derive(Clone, Default)]
pub struct Failures(Arc<AtomicUsize>);

impl Failures {
    pub fn next(&self, times: usize) {
        self.0.store(times, Ordering::SeqCst);
    }

    fn due(&self) -> bool {
        let less = |left: usize| left.checked_sub(1);
        self.0
            .try_update(Ordering::SeqCst, Ordering::SeqCst, less)
            .is_ok()
    }
}

pub struct FailingSink {
    pub sink: Need<dyn EventSink>,
    pub writes: Failures,
    /// The next read fails once this has written.
    pub then: Option<Failures>,
}

#[async_trait]
impl EventSink for FailingSink {
    async fn commit_command(&self, commit: CommandCommit) -> Result<Committed, SinkError> {
        self.sink.get().commit_command(commit).await
    }
    async fn commit_rejected(
        &self,
        rejected: RejectedCommand,
    ) -> Result<CommandReceipt, SinkError> {
        self.sink.get().commit_rejected(rejected).await
    }
    async fn write(&self, write: Write) -> Result<Written, SinkError> {
        if self.writes.due() {
            return Err(SinkError::Write {
                event_count: write.events.len(),
                cause: Some(cause("the disk is full")),
            });
        }
        let written = self.sink.get().write(write).await;
        if let Some(reads) = &self.then {
            reads.next(1);
        }
        written
    }
    async fn receipt(&self, id: &CommandId) -> Result<Option<CommandReceipt>, SinkError> {
        self.sink.get().receipt(id).await
    }
    async fn latest_sequence(&self, thread_id: Option<&ThreadId>) -> Result<i64, SinkError> {
        self.sink.get().latest_sequence(thread_id).await
    }
    fn subscribe(&self, subscription: Subscription) -> EventStream {
        self.sink.get().subscribe(subscription)
    }
}

/// Reads of the parent fail.
pub struct FailingReads {
    pub reads: Need<dyn Reads>,
    pub failures: Failures,
}

#[async_trait]
impl Reads for FailingReads {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        self.reads.get().find_thread(thread_id).await
    }
    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        if thread_id.as_str() == "thread:parent" && self.failures.due() {
            let cause = cause("the disk is gone");
            return Err(ReadError::Failed { cause });
        }
        let reads = self.reads.get();
        reads.thread_records(thread_id, fields, filter).await
    }
    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        self.reads.get().turn_item(thread_id, item_id).await
    }
    async fn message_count(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        self.reads.get().message_count(thread_id).await
    }
    async fn effect_is_unsettled(&self, effect_id: &str) -> Result<bool, ReadError> {
        self.reads.get().effect_is_unsettled(effect_id).await
    }
}

pub struct FailingDispatcher {
    pub dispatcher: Need<dyn Dispatcher>,
    pub dispatches: Failures,
}

#[async_trait]
impl Dispatcher for FailingDispatcher {
    async fn dispatch(
        &self,
        command: Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        if self.dispatches.due() {
            return Err(DispatchError::failed(&command, cause("the disk is full")));
        }
        self.dispatcher.get().dispatch(command, options).await
    }
    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        self.dispatcher.get().lock_thread(thread_id).await
    }
}
