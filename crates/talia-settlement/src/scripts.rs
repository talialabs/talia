//! The settle script of a settled thread's worktree (`runSettleScript` and
//! `cleanUpSettledThread`, `ThreadSettlementService.ts`).
//!
//! `pending_settle_scripts` holds the settlements whose script has not reached
//! a shell; the fold writes a row with the settlement. One script starts at a
//! time, and only once no open thread is left in the worktree.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt as _;
use talia_contracts::OrchestrationV2AppThreadSettledOverride as Settled;
use talia_kernel::{Cause, MayWrite, SettleRun, SettleScript, cause};
use talia_model::{Thread, ThreadId, Timestamp};
use talia_store::rusqlite::{OptionalExtension as _, params};
use talia_store::{Error, Json};

use crate::service::{Settlement, lock};

/// A script that still runs after this stops holding back the next one.
const SLOT_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// A settlement's script that waits for the last open thread in its worktree.
struct Held {
    worktree: String,
    settled_at: Timestamp,
}

/// Who types the command for a settlement. After a slot timeout several shells
/// can cover the same one.
#[derive(Clone, Copy)]
struct Action {
    settled_at: Timestamp,
    /// Zero once the command was written.
    pending_writes: u32,
    waiting: bool,
    serial: u64,
}

#[derive(Default)]
struct Memory {
    held: HashMap<ThreadId, Held>,
    actions: HashMap<ThreadId, Action>,
    serial: u64,
}

impl Memory {
    fn claim(&mut self, thread: &ThreadId, settled_at: Timestamp) -> u64 {
        self.serial += 1;
        let action = Action {
            settled_at,
            pending_writes: 1,
            waiting: false,
            serial: self.serial,
        };
        self.actions.insert(thread.clone(), action);
        self.serial
    }

    /// The action, if it is still the one of that claim.
    fn action(&mut self, thread: &ThreadId, serial: u64) -> Option<&mut Action> {
        let action = self.actions.get_mut(thread);
        action.filter(|action| action.serial == serial)
    }
}

#[derive(Default)]
pub(crate) struct Scripts {
    /// One script starts at a time.
    slot: tokio::sync::Mutex<()>,
    memory: Mutex<Memory>,
}

impl Settlement {
    async fn thread(&self, id: &ThreadId) -> Result<Option<Thread>, Cause> {
        let id = id.as_str().to_owned();
        let read = self.services().store.get().read(move |conn| {
            let sql = "SELECT payload_json FROM orchestration_v2_projection_threads
                       WHERE thread_id = ?1";
            let row = conn.query_row(sql, [id], |row| row.get::<_, Json<Thread>>(0));
            Ok::<_, Error>(row.optional()?.map(|thread| thread.0))
        });
        read.await.map_err(cause)
    }

    /// The live and archived threads that work in that folder.
    async fn threads_in(&self, worktree: &str) -> Result<Vec<Thread>, Cause> {
        let worktree = worktree.to_owned();
        let read = self.services().store.get().read(move |conn| {
            let sql = "SELECT payload_json FROM orchestration_v2_projection_threads
                       WHERE deleted_at IS NULL
                         AND json_extract(payload_json, '$.worktreePath') = ?1";
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([worktree], |row| row.get::<_, Json<Thread>>(0))?;
            let threads = rows.map(|row| row.map(|thread| thread.0));
            Ok::<_, Error>(threads.collect::<Result<Vec<_>, _>>()?)
        });
        read.await.map_err(cause)
    }

    /// Whether this settlement's script still waits, or any of the thread's.
    async fn queued(&self, id: &ThreadId, settled_at: Option<Timestamp>) -> Result<bool, Cause> {
        let id = id.as_str().to_owned();
        let at = settled_at.map(|at| at.to_string());
        let read = self.services().store.get().read(move |conn| {
            let sql = "SELECT 1 FROM pending_settle_scripts
                       WHERE thread_id = ?1 AND (?2 IS NULL OR settled_at = ?2)";
            let row = conn.query_row(sql, params![id, at], |_| Ok(()));
            Ok::<_, Error>(row.optional()?.is_some())
        });
        read.await.map_err(cause)
    }

    /// Takes the script of that settlement off the queue; a later one stays.
    async fn dequeue(&self, id: &ThreadId, settled_at: Timestamp) {
        let (id, at) = (id.as_str().to_owned(), settled_at.to_string());
        let written = self.services().store.get().write(move |tx| {
            let sql = "DELETE FROM pending_settle_scripts
                       WHERE thread_id = ?1 AND settled_at = ?2";
            tx.execute(sql, params![id, at])?;
            Ok::<_, Error>(())
        });
        if let Err(error) = written.await {
            tracing::warn!(%error, "a settle script could not be taken off the queue");
        }
    }

    /// Runs the settlement's script, whenever its turn comes.
    pub(crate) fn run_settle_script(&self, thread: ThreadId, settled_at: Timestamp) {
        let service = self.clone();
        self.spawn(
            async move {
                let _slot = service.scripts().slot.lock().await;
                let ran = service.run_in_slot(&thread, settled_at).await;
                // A failure would fail again at every start.
                if let Err(error) = ran {
                    tracing::warn!(thread = %thread, %error, "running a settle script failed");
                    service.dequeue(&thread, settled_at).await;
                }
            }
            .boxed(),
        );
    }

    /// The settlements whose script had not started before the last stop.
    pub(crate) async fn run_unstarted(&self) {
        let read = self.services().store.get().read(|conn| {
            let sql = "SELECT thread_id, settled_at FROM pending_settle_scripts
                       ORDER BY settled_at";
            let mut statement = conn.prepare(sql)?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            Ok::<_, Error>(rows.collect::<Result<Vec<_>, _>>()?)
        });
        match read.await {
            Ok(rows) => {
                for (thread, at) in rows {
                    let at = serde_json::from_value::<Timestamp>(at.into());
                    if let (Ok(thread), Ok(at)) = (ThreadId::try_from(thread), at) {
                        self.run_settle_script(thread, at);
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "reading unstarted settle scripts failed"),
        }
    }

    /// A thread that settles, archives, is deleted or moves may be the last one
    /// a held script waited for.
    pub(crate) fn retry_held_settle_scripts(&self) {
        let held: Vec<(ThreadId, Timestamp)> = lock(&self.scripts().memory)
            .held
            .iter()
            .map(|(thread, held)| (thread.clone(), held.settled_at))
            .collect();
        for (thread, at) in held {
            self.run_settle_script(thread, at);
        }
    }

    /// What follows a settlement: the thread's unused terminals close, then the
    /// script of its worktree runs.
    pub(crate) async fn clean_up_settled(&self, id: &ThreadId) -> Result<(), Cause> {
        let Some(thread) = self.thread(id).await? else {
            return Ok(());
        };
        if thread.deleted_at.is_some() || thread.settled_override != Some(Settled::Settled) {
            return Ok(());
        }
        let settled_at = match thread.settled_at {
            Some(at) if thread.worktree_path.is_some() && self.queued(id, Some(at)).await? => {
                Some(at)
            }
            _ => None,
        };
        if let Some(terminals) = self.services().terminals.get() {
            terminals.close_on_settle(id).await;
        }
        if let Some(at) = settled_at {
            self.run_settle_script(id.clone(), at);
        }
        Ok(())
    }

    /// The thread's worktree, if the script of that settlement may still run in
    /// it. `None` once there is nothing left to run.
    async fn script_worktree(
        &self,
        id: &ThreadId,
        held_in: Option<&str>,
    ) -> Result<Option<(Thread, String)>, Cause> {
        let Some(thread) = self.thread(id).await? else {
            return Ok(None);
        };
        if thread.deleted_at.is_some() || thread.settled_override != Some(Settled::Settled) {
            return Ok(None);
        }
        let Some(worktree) = thread.worktree_path.as_ref() else {
            return Ok(None);
        };
        let worktree = worktree.as_str().to_owned();
        // A held script tears down the worktree that held it, never the one its
        // thread moved to.
        if held_in.is_some_and(|held| held != worktree) {
            return Ok(None);
        }
        Ok(Some((thread, worktree)))
    }

    async fn run_in_slot(&self, id: &ThreadId, queued_at: Timestamp) -> Result<(), Cause> {
        let done = {
            let mut memory = lock(&self.scripts().memory);
            match memory.actions.get_mut(id) {
                Some(action) if action.settled_at == queued_at => {
                    if action.pending_writes > 0 {
                        action.waiting = true;
                        return Ok(());
                    }
                    true
                }
                _ => false,
            }
        };
        if done {
            // Its command was written and the row stayed.
            self.dequeue(id, queued_at).await;
            return Ok(());
        }
        let Some(scripts) = self.services().scripts.get() else {
            return Ok(());
        };
        let held_in = {
            let mut memory = lock(&self.scripts().memory);
            let held = memory.held.get(id);
            if held.is_some_and(|held| held.settled_at == queued_at) {
                memory.held.remove(id).map(|held| held.worktree)
            } else {
                None
            }
        };
        // Another thread's script in the same worktree may have covered this one.
        if !self.queued(id, Some(queued_at)).await? {
            return Ok(());
        }
        let Some((_, worktree)) = self.script_worktree(id, held_in.as_deref()).await? else {
            self.dequeue(id, queued_at).await;
            return Ok(());
        };
        // Moving the thread dropped the row in its own write.
        if !self.queued(id, None).await? {
            self.dequeue(id, queued_at).await;
            return Ok(());
        }
        if !tokio::fs::try_exists(Path::new(&worktree))
            .await
            .unwrap_or(false)
        {
            tracing::warn!(thread = %id, worktree, "no settle script: the worktree is gone");
            self.dequeue(id, queued_at).await;
            return Ok(());
        }
        // The other server's folder is its to tear down.
        let imported = self.services().imported.get();
        if imported.is_some_and(|imported| imported.has_folder(Path::new(&worktree))) {
            self.dequeue(id, queued_at).await;
            return Ok(());
        }
        let Some((thread, worktree)) = self.script_worktree(id, Some(&worktree)).await? else {
            self.dequeue(id, queued_at).await;
            return Ok(());
        };
        let Some(settled_at) = thread.settled_at else {
            self.dequeue(id, queued_at).await;
            return Ok(());
        };
        let action = lock(&self.scripts().memory).actions.get(id).copied();
        if action.is_some_and(|action| action.settled_at == settled_at) {
            return Ok(());
        }
        // The parent's worktree is the parent's to clean up.
        if let Some(parent) = &thread.lineage.parent_thread_id {
            let parent = self.thread(parent).await?;
            let shared = parent.and_then(|parent| parent.worktree_path);
            if shared.is_some_and(|shared| shared.as_str() == worktree) {
                self.dequeue(id, queued_at).await;
                return Ok(());
            }
        }
        let others = self.threads_in(&worktree).await?;
        if used_by_other_thread(id, &others) {
            // Stays queued: the last thread to leave the worktree retries it.
            let held = Held {
                worktree,
                settled_at: queued_at,
            };
            lock(&self.scripts().memory).held.insert(id.clone(), held);
            return Ok(());
        }
        let serial = lock(&self.scripts().memory).claim(id, settled_at);
        let started = scripts.start(SettleScript {
            thread_id: id.clone(),
            project_id: thread.project_id.clone(),
            worktree: worktree.clone(),
            may_write: self.may_write(id.clone(), settled_at, serial),
        });
        let run = match started.await {
            Ok(run) => run,
            Err(error) => {
                let mut memory = lock(&self.scripts().memory);
                if memory.action(id, serial).is_some() {
                    memory.actions.remove(id);
                }
                return Err(error);
            }
        };
        let Some(run) = run else {
            if let Some(action) = lock(&self.scripts().memory).action(id, serial) {
                action.pending_writes = 0;
            }
            self.dequeue(id, settled_at).await;
            return Ok(());
        };
        let covered = self.cover(id, settled_at, serial, &others).await?;
        self.follow_script(id.clone(), run, covered).await;
        Ok(())
    }

    /// Whether the command may still be typed when the shell is ready.
    fn may_write(&self, thread: ThreadId, settled_at: Timestamp, serial: u64) -> MayWrite {
        let service = self.clone();
        Arc::new(move || {
            let (service, thread) = (service.clone(), thread.clone());
            Box::pin(async move {
                let claimed = {
                    let mut memory = lock(&service.scripts().memory);
                    let action = memory.action(&thread, serial);
                    action.is_some_and(|action| action.pending_writes > 0)
                };
                claimed
                    && service
                        .queued(&thread, Some(settled_at))
                        .await
                        .unwrap_or(false)
            })
        })
    }

    /// The settlements one script serves: its own, and those of the other
    /// settled threads in the worktree.
    async fn cover(
        &self,
        id: &ThreadId,
        settled_at: Timestamp,
        serial: u64,
        others: &[Thread],
    ) -> Result<Vec<(ThreadId, Timestamp, u64)>, Cause> {
        let mut covered = vec![(id.clone(), settled_at, serial)];
        for other in others {
            let Some(at) = other.settled_at.filter(|_| other.id != *id) else {
                continue;
            };
            let queued = self.queued(&other.id, Some(at)).await?;
            let mut memory = lock(&self.scripts().memory);
            let serial = match memory.actions.get_mut(&other.id) {
                Some(action) if action.settled_at == at => {
                    if action.pending_writes > 0 {
                        action.pending_writes += 1;
                    } else if !queued {
                        continue;
                    }
                    action.serial
                }
                _ => memory.claim(&other.id, at),
            };
            covered.push((other.id.clone(), at, serial));
        }
        Ok(covered)
    }

    /// Waits for the script, and takes what it covers off the queue once its
    /// command was written.
    async fn follow_script(
        &self,
        id: ThreadId,
        run: SettleRun,
        covered: Vec<(ThreadId, Timestamp, u64)>,
    ) {
        let SettleRun { written, ended } = run;
        let service = self.clone();
        self.spawn(
            async move {
                if written.await {
                    service.written(&covered).await;
                } else {
                    service.not_written(&id, &covered);
                }
            }
            .boxed(),
        );
        let clock = Arc::clone(&self.services().env.get().clock);
        tokio::select! {
            () = ended => {}
            () = clock.sleep(SLOT_TIMEOUT) => {
                tracing::warn!("settle script still running; starting the next one");
            }
        }
    }

    async fn written(&self, covered: &[(ThreadId, Timestamp, u64)]) {
        // Every claim first: a slower shell can fail while the rows go.
        {
            let mut memory = lock(&self.scripts().memory);
            for (thread, at, serial) in covered {
                if let Some(action) = memory.action(thread, *serial) {
                    action.pending_writes = 0;
                }
                if memory
                    .held
                    .get(thread)
                    .is_some_and(|held| held.settled_at == *at)
                {
                    memory.held.remove(thread);
                }
            }
        }
        for (thread, at, _) in covered {
            self.dequeue(thread, *at).await;
        }
    }

    /// Releases the claims, then runs again for the siblings that yielded.
    fn not_written(&self, id: &ThreadId, covered: &[(ThreadId, Timestamp, u64)]) {
        let waiting: Vec<(ThreadId, Timestamp)> = {
            let mut memory = lock(&self.scripts().memory);
            let mut waiting = Vec::new();
            for (thread, at, serial) in covered {
                let Some(action) = memory.action(thread, *serial) else {
                    continue;
                };
                if action.pending_writes == 0 {
                    continue;
                }
                action.pending_writes -= 1;
                if action.pending_writes > 0 {
                    continue;
                }
                let was_waiting = action.waiting;
                memory.actions.remove(thread);
                if thread != id && was_waiting {
                    waiting.push((thread.clone(), *at));
                }
            }
            waiting
        };
        for (thread, at) in waiting {
            self.run_settle_script(thread, at);
        }
    }
}

/// `worktreeUsedByOtherThread`: another open thread may still need what the
/// script tears down. A child that leaves cleanup to a parent there does not
/// hold it back.
fn used_by_other_thread(id: &ThreadId, worktree: &[Thread]) -> bool {
    worktree.iter().any(|other| {
        other.id != *id
            && other.archived_at.is_none()
            && other.settled_override != Some(Settled::Settled)
            && !other
                .lineage
                .parent_thread_id
                .as_ref()
                .is_some_and(|parent| worktree.iter().any(|thread| thread.id == *parent))
    })
}
