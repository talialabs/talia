//! Which locks a command holds, and in which order they are taken
//! (`dispatchWithReceipt`, `Orchestrator.ts:19778-19872`).
//!
//! The order is: thread deletion, native import, message intake, then threads,
//! a parent before its child and a fork's source before the fork. An archive or
//! a deletion holds the threads it takes along too, ancestors first. Nobody waits
//! for a lock further left while holding one further right.

use std::sync::Arc;

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
};
use talia_kernel::{DispatchError, KeyedLocks, ReadError, Reads, ThreadGuard, cause};
use talia_model::*;
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::cascade::cascade;
use crate::policy::{self, set};

#[derive(Default)]
pub struct Locks {
    pub threads: KeyedLocks<ThreadId>,
    /// Keeps messages to one thread in the order they came, across the read of
    /// the thread's parent.
    intake: KeyedLocks<ThreadId>,
    /// Two threads that import one native session.
    imports: KeyedLocks<ProviderThreadId>,
    /// One deletion at a time: each decides which files the remaining forks
    /// still need.
    deletion: Arc<Mutex<()>>,
}

/// The locks of one command. Dropped in the order of the fields: the innermost
/// first, the outermost last.
pub struct Held {
    _cascade: Vec<OwnedMutexGuard<()>>,
    /// The threads of `_cascade`.
    pub cascade: Vec<ThreadId>,
    pub thread: ThreadGuard,
    _parent: Option<OwnedMutexGuard<()>>,
    _outer: Option<OwnedMutexGuard<()>>,
    _deletion: Option<OwnedMutexGuard<()>>,
}

impl Locks {
    /// Calls for one thread get the locks in the order of their first poll.
    pub async fn acquire(
        &self,
        command: &Command,
        reads: &dyn Reads,
    ) -> Result<Held, DispatchError> {
        let thread_id = command.thread_id();
        let (mut parent, mut outer, mut deletion) = (None, None, None);
        match policy::client(command) {
            Some(ClientCommand::ThreadCreate(create)) => {
                if let Some(native) = set(&create.imported_native_thread) {
                    let id = derive::provider_thread(
                        &native.r#ref.driver,
                        Some(&create.model_selection.instance_id),
                        &native.r#ref.native_id,
                    );
                    outer = Some(self.imports.lock(id).await);
                }
            }
            Some(ClientCommand::ThreadFork(fork)) if fork.source_thread_id != *thread_id => {
                let source = find(reads, &fork.source_thread_id).await?;
                let target = find(reads, thread_id).await?;
                let side_chat = set(&fork.side_chat) == Some(&true);
                // The decision refuses the other cases, and locking them could
                // turn the order around.
                if let (Some(source), None) = (source, target)
                    && !(side_chat && set(&source.lineage.side_chat) == Some(&true))
                {
                    if !side_chat {
                        deletion = Some(self.deletion().await);
                    }
                    parent = Some(self.threads.lock(source.id).await);
                }
            }
            Some(ClientCommand::ThreadDelete(_)) => deletion = Some(self.deletion().await),
            Some(ClientCommand::RuntimeRequestRespond(_)) => {
                parent = self.lock_parent(thread_id, reads).await?;
            }
            _ => {
                if let Some(followup) = policy::sends_followup(command) {
                    outer = Some(self.intake.lock(thread_id.clone()).await);
                    if followup {
                        parent = self.lock_parent(thread_id, reads).await?;
                    }
                }
            }
        }
        let thread = self.threads.thread(thread_id.clone()).await;
        let cascade = cascade(command, reads).await?;
        let mut held = Vec::with_capacity(cascade.len());
        for child in &cascade {
            held.push(self.threads.lock(child.clone()).await);
        }
        Ok(Held {
            _cascade: held,
            cascade,
            thread,
            _parent: parent,
            _outer: outer,
            _deletion: deletion,
        })
    }

    async fn deletion(&self) -> OwnedMutexGuard<()> {
        Arc::clone(&self.deletion).lock_owned().await
    }

    /// The parent that delegated the task this thread works on, if there is one
    /// (`appOwnedSubagentParentThreadId`).
    async fn lock_parent(
        &self,
        thread_id: &ThreadId,
        reads: &dyn Reads,
    ) -> Result<Option<OwnedMutexGuard<()>>, DispatchError> {
        let Some(thread) = find(reads, thread_id).await? else {
            return Err(projection(
                thread_id,
                ReadError::NotFound(thread_id.clone()),
            ));
        };
        let delegated = thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
            && matches!(thread.forked_from, Some(ForkedFrom::Node(_)));
        match thread.lineage.parent_thread_id {
            Some(parent) if delegated => Ok(Some(self.threads.lock(parent).await)),
            _ => Ok(None),
        }
    }
}

pub async fn find(
    reads: &dyn Reads,
    thread_id: &ThreadId,
) -> Result<Option<Thread>, DispatchError> {
    let thread = reads.find_thread(thread_id).await;
    thread.map_err(|error| projection(thread_id, error))
}

pub fn projection(thread_id: &ThreadId, error: ReadError) -> DispatchError {
    DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    }
}
