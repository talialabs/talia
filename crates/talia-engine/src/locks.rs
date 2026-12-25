//! Which locks a command holds, and in which order they are taken
//! (`dispatchWithReceipt`, `Orchestrator.ts:19778-19872`).
//!
//! The order is: thread deletion, native import, message intake, then threads,
//! a parent before its child and a fork's source before the fork. An archive or
//! a deletion holds the threads it takes along too, ancestors first. Nobody waits
//! for a lock further left while holding one further right.
//!
//! A person's Stop takes the intake too, and it does so where a client's command
//! comes in ([`Locks::arrive`]), as the messages of clients do: so nothing that a
//! message waits for lets a later Stop go first. The Stops that the server sends
//! itself must not: whoever sends one may hold the lock of a thread that such a
//! message waits for.

use std::collections::HashMap;
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Duration;

use talia_contracts::{
    OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
};
use talia_kernel::{DispatchError, KeyedLocks, Place, ReadError, Reads, ThreadGuard, cause};
use talia_model::*;
use talia_prims::{Clock, timeout};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::cascade::cascade;
use crate::policy::{self, set};

/// How long a Stop waits for the messages before it. The agent it is to stop goes
/// on working meanwhile, which is worse than a message that runs after it.
const STOP_WAIT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Locks {
    pub threads: KeyedLocks<ThreadId>,
    /// Keeps messages to one thread in the order they came, across the read of
    /// the thread's parent.
    intake: KeyedLocks<ThreadId>,
    /// Who holds `intake` since it came in, until it asks for its other locks.
    arrived: std::sync::Mutex<HashMap<ThreadId, (CommandId, Place)>>,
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
    /// Calls for one thread get the locks in the order of their first poll. The
    /// place is kept for the dispatch of this command, from whichever task that
    /// comes; [`Locks::place`] takes it. A Stop goes on without one when it has
    /// waited for [`STOP_WAIT`].
    pub async fn arrive(&self, command: &Command, clock: &dyn Clock) {
        let is_message = policy::sends_followup(command).is_some();
        let lock = self.intake.lock(command.thread_id().clone());
        let lock = async {
            if is_message {
                return Some(lock.await);
            }
            timeout(clock, STOP_WAIT, lock).await
        };
        // Without tokio's budget, which could make the first poll return before
        // it is in the line.
        let Some(lock) = tokio::task::unconstrained(lock).await else {
            let thread_id = command.thread_id();
            tracing::warn!(%thread_id, "a Stop no longer waits for the message before it");
            return;
        };
        let place = (command.command_id().clone(), Place(Some(lock)));
        self.arrived().insert(command.thread_id().clone(), place);
    }

    /// The place the command got when it came in, if it did so on its own.
    pub fn place(&self, thread_id: &ThreadId, command_id: &CommandId) -> Place {
        let mut arrived = self.arrived();
        match arrived.get(thread_id) {
            Some((id, _)) if id == command_id => arrived
                .remove(thread_id)
                .map_or_else(Place::default, |of| of.1),
            _ => Place::default(),
        }
    }

    fn arrived(&self) -> MutexGuard<'_, HashMap<ThreadId, (CommandId, Place)>> {
        self.arrived.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Calls for one thread get the locks in the order of their first poll.
    pub async fn acquire(
        &self,
        command: &Command,
        reads: &dyn Reads,
        place: Place,
    ) -> Result<Held, DispatchError> {
        let thread_id = command.thread_id();
        let (mut parent, mut outer, mut deletion) = (None, place.0, None);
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
                    if outer.is_none() {
                        outer = Some(self.intake.lock(thread_id.clone()).await);
                    }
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
