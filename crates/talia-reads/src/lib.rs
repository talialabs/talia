//! The reads that decisions and turns make ([`Reads`]): the records of one
//! thread, single records and facts, and what startup recovery looks at.
//! They answer as upstream's `ProjectionStore.ts` does on the same database.
//!
//! Every read is one snapshot of the database.

mod attachments;
mod command_runs;
mod control;
mod error;
mod order;
mod query;
mod records;
mod recovery;
mod support;
mod turn_start;

use std::sync::Arc;

use async_trait::async_trait;
use talia_app::{Feature, Need, Registry, Want};
use talia_kernel::{
    FolderUser, ItemTail, LegacyTranscripts, ReadError, Reads, RecordFilter, StoredEffect,
    TurnStartContext,
};
use talia_model::*;
use talia_store::Store;
use talia_store::rusqlite::Connection;
use talia_timeline::projection::Visibility;

use crate::error::Failure;

/// [`Reads`] over the server's database.
pub struct SqlReads {
    store: Need<Store>,
    transcripts: Want<dyn LegacyTranscripts>,
}

/// Provides [`Reads`]; needs the [`Store`].
pub struct ReadsFeature;

impl Feature for ReadsFeature {
    fn name(&self) -> &'static str {
        "reads"
    }

    fn register(&self, app: &mut Registry) {
        let store = app.needs::<Store>();
        let transcripts = app.wants();
        let reads = Arc::new(SqlReads { store, transcripts });
        app.provides::<dyn Reads>(reads);
    }
}

impl SqlReads {
    pub fn new(store: Store) -> Self {
        Self {
            store: Need::ready(Arc::new(store)),
            transcripts: Want::absent(),
        }
    }

    async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, Failure> + Send + 'static,
    ) -> Result<T, ReadError> {
        Ok(self.store.get().read(work).await?)
    }
}

#[async_trait]
impl Reads for SqlReads {
    async fn find_thread(&self, thread_id: &ThreadId) -> Result<Option<Thread>, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| records::thread(conn, &thread_id))
            .await
    }

    async fn thread_records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let spoken = [RecordField::Messages, RecordField::TurnItems];
        if let Some(transcripts) = self.transcripts.get()
            && fields.iter().any(|field| spoken.contains(field))
        {
            let ensured = transcripts.ensure_transcript(thread_id).await;
            ensured.map_err(|cause| ReadError::Failed { cause })?;
        }
        self.records_as_stored(thread_id, fields, filter).await
    }

    async fn records_as_stored(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let thread_id = thread_id.clone();
        let fields = fields.to_vec();
        self.read(move |conn| records::thread_records(conn, &thread_id, &fields, &filter))
            .await
    }

    async fn fork_source_run_ids(&self, thread_id: &ThreadId) -> Result<Vec<RunId>, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| control::fork_source_run_ids(conn, &thread_id))
            .await
    }

    async fn visible_items(&self, thread_id: &ThreadId) -> Result<Vec<TurnItem>, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| {
            let projection = talia_timeline::read::projection(conn, &thread_id);
            let projection = projection.map_err(|error| match error {
                talia_timeline::Error::NotFound(id) => Failure::from(ReadError::NotFound(id)),
                other => ReadError::Failed {
                    cause: talia_kernel::cause(other),
                }
                .into(),
            })?;
            Ok(projection
                .visible_turn_items
                .into_iter()
                .filter(|row| row.visibility != Visibility::Synthetic)
                .map(|row| Arc::unwrap_or_clone(row.item))
                .collect())
        })
        .await
    }

    async fn is_run_shown_by_live_fork(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<bool, ReadError> {
        let (thread_id, run_id) = (thread_id.clone(), run_id.clone());
        self.read(move |conn| control::is_run_shown_by_live_fork(conn, &thread_id, &run_id))
            .await
    }

    async fn thread_attachment_ids(
        &self,
        thread_id: &ThreadId,
        include_shown_by_live_fork: bool,
    ) -> Result<Vec<String>, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| {
            attachments::thread_attachment_ids(conn, &thread_id, include_shown_by_live_fork)
        })
        .await
    }

    async fn turn_item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, ReadError> {
        let (thread_id, item_id) = (thread_id.clone(), item_id.clone());
        self.read(move |conn| control::turn_item(conn, &thread_id, &item_id))
            .await
    }

    async fn turn_item_tail(
        &self,
        thread_id: &ThreadId,
        tail: ItemTail,
    ) -> Result<Vec<TurnItem>, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| control::turn_item_tail(conn, &thread_id, &tail))
            .await
    }

    async fn next_turn_item_ordinal(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| control::next_turn_item_ordinal(conn, &thread_id))
            .await
    }

    async fn group_members(&self, group_id: &str) -> Result<Vec<ThreadId>, ReadError> {
        let group_id = group_id.to_owned();
        self.read(move |conn| control::group_members(conn, &group_id))
            .await
    }

    async fn app_owned_children(&self, thread_id: &ThreadId) -> Result<Vec<ThreadId>, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| control::app_owned_children(conn, &thread_id))
            .await
    }

    async fn app_owned_task_thread(&self, task_id: &NodeId) -> Result<Option<ThreadId>, ReadError> {
        let task_id = task_id.clone();
        self.read(move |conn| control::app_owned_task_thread(conn, &task_id))
            .await
    }

    async fn open_remote_tasks(&self) -> Result<Vec<(ThreadId, NodeId)>, ReadError> {
        self.read(control::open_remote_tasks).await
    }

    async fn has_unsettled_capture(&self, thread_id: &ThreadId) -> Result<bool, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| control::has_unsettled_capture(conn, &thread_id))
            .await
    }

    async fn has_provider_thread(
        &self,
        _thread_id: &ThreadId,
        provider_thread_id: &ProviderThreadId,
    ) -> Result<bool, ReadError> {
        let provider_thread_id = provider_thread_id.clone();
        self.read(move |conn| control::has_provider_thread(conn, &provider_thread_id))
            .await
    }

    async fn live_nested_threads(
        &self,
        thread_id: &ThreadId,
    ) -> Result<Vec<(ThreadId, ThreadId)>, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| control::live_nested_threads(conn, &thread_id))
            .await
    }

    async fn folder_users(&self) -> Result<Vec<FolderUser>, ReadError> {
        self.read(control::folder_users).await
    }

    async fn has_provider_work(&self) -> Result<bool, ReadError> {
        self.read(recovery::has_provider_work).await
    }

    async fn threads_to_recover(&self) -> Result<Vec<ThreadId>, ReadError> {
        self.read(recovery::threads_to_recover).await
    }

    async fn recovery_records(&self, thread_id: &ThreadId) -> Result<ThreadRecords, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| recovery::recovery_records(conn, &thread_id))
            .await
    }

    async fn command_effects(
        &self,
        command_id: &CommandId,
    ) -> Result<Vec<StoredEffect>, ReadError> {
        let command_id = command_id.clone();
        self.read(move |conn| control::command_effects(conn, &command_id))
            .await
    }

    async fn first_steers(
        &self,
        thread_id: &ThreadId,
        message_ids: &[MessageId],
    ) -> Result<Vec<StoredEffect>, ReadError> {
        let (thread_id, message_ids) = (thread_id.clone(), message_ids.to_vec());
        self.read(move |conn| control::first_steers(conn, &thread_id, &message_ids))
            .await
    }

    async fn threads_with_unread_steers(&self) -> Result<Vec<ThreadId>, ReadError> {
        self.read(recovery::threads_with_unread_steers).await
    }

    async fn threads_with_unsent_results(&self) -> Result<Vec<ThreadId>, ReadError> {
        self.read(recovery::threads_with_unsent_results).await
    }

    async fn threads_with_open_wakes(&self) -> Result<Vec<ThreadId>, ReadError> {
        self.read(recovery::threads_with_open_wakes).await
    }

    async fn owes_delegated_result(&self, child_id: &ThreadId) -> Result<bool, ReadError> {
        let child_id = child_id.clone();
        self.read(move |conn| control::owes_delegated_result(conn, &child_id))
            .await
    }

    async fn stored_effect(&self, effect_id: &str) -> Result<Option<StoredEffect>, ReadError> {
        let effect_id = effect_id.to_owned();
        self.read(move |conn| control::stored_effect(conn, &effect_id))
            .await
    }

    async fn effect_created_at(&self, effect_id: &str) -> Result<Timestamp, ReadError> {
        let effect_id = effect_id.to_owned();
        self.read(move |conn| control::effect_created_at(conn, &effect_id))
            .await
    }

    async fn message_count(&self, thread_id: &ThreadId) -> Result<u64, ReadError> {
        let thread_id = thread_id.clone();
        self.read(move |conn| control::message_count(conn, &thread_id))
            .await
    }

    async fn effect_is_unsettled(&self, effect_id: &str) -> Result<bool, ReadError> {
        let effect_id = effect_id.to_owned();
        self.read(move |conn| control::effect_is_unsettled(conn, &effect_id))
            .await
    }

    async fn command_has_unsettled_effects(
        &self,
        command_id: &CommandId,
    ) -> Result<bool, ReadError> {
        let command_id = command_id.clone();
        self.read(move |conn| control::command_has_unsettled_effects(conn, &command_id))
            .await
    }

    async fn turn_start(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> Result<TurnStartContext, ReadError> {
        let (thread_id, run_id) = (thread_id.clone(), run_id.clone());
        self.read(move |conn| turn_start::turn_start(conn, &thread_id, &run_id))
            .await
    }
}
