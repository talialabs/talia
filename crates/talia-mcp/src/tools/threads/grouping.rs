//! Puts the threads an agent starts in one group with it, while Thread groups
//! is on (`mcp/spawnGroup.ts`).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use talia_contracts::ThreadGroup;
use talia_kernel::{DispatchError, Dispatched};
use talia_model::{ClientCommand, Thread, ThreadId};
use talia_rules::new_group_for;
use tokio::sync::watch;

use super::Services;
use crate::caller::Caller;

/// The launches in flight for one parent. The parent leaves a group made here
/// only when the last of them ends and no thread joined it.
#[derive(Default)]
struct Batch {
    launches: usize,
    made: Vec<ThreadGroup>,
    joined: HashSet<String>,
    /// Set while the parent leaves an empty group. A launch that starts
    /// meanwhile waits for it.
    undoing: Option<watch::Receiver<()>>,
}

/// Where the new thread is, and so who is asked to take the group.
enum Child {
    Here(ThreadId),
    /// In a linked environment. A launch there cannot be told from a retry
    /// here, so `once` names it: the parent's command runs one time per thread.
    There {
        once: String,
        place: Box<dyn FnOnce(ThreadGroup) -> Placed + Send>,
    },
}

/// Whether the thread there joined.
type Placed = Pin<Box<dyn Future<Output = bool> + Send>>;

pub(in crate::tools) struct SpawnGroups {
    services: Arc<Services>,
    batches: Mutex<HashMap<String, Batch>>,
}

impl SpawnGroups {
    pub fn new(services: Arc<Services>) -> Arc<Self> {
        Arc::new(Self {
            services,
            batches: Mutex::default(),
        })
    }

    /// Groups a thread `parent` has just started. Never call it for a retry: a
    /// retry leaves the thread's group to the user. Nothing here fails the
    /// call, and a call that is cancelled still finishes it.
    pub async fn join(self: &Arc<Self>, caller: &Caller, parent: &ThreadId, child: ThreadId) {
        self.joined(caller, parent, Child::Here(child)).await;
    }

    /// [`Self::join`] for a thread `parent` started in a linked environment,
    /// which is asked to take the group. It refuses while its own Thread groups
    /// is off.
    pub async fn join_there(
        self: &Arc<Self>,
        caller: &Arc<Caller>,
        parent: &ThreadId,
        environment: &str,
        thread: &str,
    ) {
        let once = format!("{environment}:{thread}");
        let services = Arc::clone(&self.services);
        let asking = Arc::clone(caller);
        let (environment, thread) = (environment.to_owned(), thread.to_owned());
        let place = move |group: ThreadGroup| -> Placed {
            Box::pin(async move {
                let mut arguments = serde_json::Map::new();
                arguments.insert("threadId".to_owned(), Value::String(thread));
                arguments.insert("action".to_owned(), json!("group"));
                arguments.insert("group".to_owned(), json!(group));
                let asked =
                    services.call_there(&asking, &environment, "t3_thread_group", arguments);
                asked.await.is_ok()
            })
        };
        let child = Child::There {
            once,
            place: Box::new(place),
        };
        self.joined(caller, parent, child).await;
    }

    async fn joined(self: &Arc<Self>, caller: &Caller, parent: &ThreadId, child: Child) {
        if !caller.thread_groups {
            return;
        }
        let groups = Arc::clone(self);
        let parent = parent.clone();
        let task = tokio::spawn(async move {
            groups.batch(&parent, |batch| batch.launches += 1);
            groups.group(&parent, child).await;
            groups.leave(&parent).await;
        });
        if let Err(error) = task.await {
            tracing::warn!(%error, "a new thread was not grouped");
        }
    }

    fn batches(&self) -> MutexGuard<'_, HashMap<String, Batch>> {
        self.batches.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn batch<T>(&self, parent: &ThreadId, change: impl FnOnce(&mut Batch) -> T) -> T {
        let mut batches = self.batches();
        change(batches.entry(parent.as_str().to_owned()).or_default())
    }

    async fn parent(&self, id: &ThreadId) -> Option<Thread> {
        let reads = self.services.reads().ok()?;
        reads.find_thread(id).await.ok().flatten()
    }

    async fn set(
        &self,
        command_id: String,
        thread_id: &ThreadId,
        group: Option<&ThreadGroup>,
        expected: Option<&ThreadGroup>,
    ) -> Option<Result<Dispatched, DispatchError>> {
        let command: ClientCommand = serde_json::from_value(json!({
            "type": "thread.group.set",
            "commandId": command_id,
            "threadId": thread_id,
            "group": group,
            "expectedGroup": expected,
        }))
        .inspect_err(|error| tracing::warn!(%error, "a group command does not read"))
        .ok()?;
        let dispatcher = self.services.dispatcher.get()?;
        Some(
            dispatcher
                .dispatch(command.into(), Default::default())
                .await,
        )
    }

    async fn group(&self, parent_id: &ThreadId, child: Child) {
        let undoing = self.batch(parent_id, |batch| batch.undoing.clone());
        if let Some(mut undoing) = undoing {
            // The sender is dropped when the undo is done.
            let _ = undoing.changed().await;
        }
        let Some(parent) = self.parent(parent_id).await else {
            return;
        };
        // A subagent made before subagents stopped inheriting groups still
        // carries its parent's.
        if !talia_rules::can_share_group(&parent) {
            return;
        }
        let current = parent.group.clone().flatten();
        let new = || {
            let id = self.services.env.get().uuids.v4().to_string();
            new_group_for(&parent, &id)
        };
        let Some(mut group) = current.clone().or_else(new) else {
            return;
        };
        let once = match &child {
            Child::Here(_) => None,
            Child::There { once, .. } => Some(once.clone()),
        };
        if current.is_none() || once.is_some() {
            let launch = once.unwrap_or_else(|| self.services.env.get().uuids.v4().to_string());
            let command = format!("spawn-group:launch:{launch}");
            match self
                .set(command, parent_id, Some(&group), current.as_ref())
                .await
            {
                Some(Ok(dispatched)) if dispatched.replayed => return,
                Some(Ok(_)) if current.is_some() => {}
                Some(Ok(_)) => self.batch(parent_id, |batch| batch.made.push(group.clone())),
                Some(Err(DispatchError::PreviouslyRejected { .. })) | None => return,
                Some(Err(_)) => {
                    // Another launch or the user changed the parent's group
                    // first: the new thread follows it. An unchanged group was
                    // refused for another reason.
                    let now = self
                        .parent(parent_id)
                        .await
                        .and_then(|it| it.group.flatten());
                    let Some(now) = now.filter(|now| current.as_ref() != Some(now)) else {
                        return;
                    };
                    group = now;
                }
            }
        }
        let id = group.id.as_str().to_owned();
        let taken = match child {
            Child::Here(child) => {
                let command = format!("spawn-group:child:{child}");
                matches!(
                    self.set(command, &child, Some(&group), None).await,
                    Some(Ok(_))
                )
            }
            Child::There { place, .. } => place(group).await,
        };
        if taken {
            let joined = id;
            self.batch(parent_id, |batch| batch.joined.insert(joined));
        }
    }

    async fn leave(&self, parent: &ThreadId) {
        let (empty, _done) = {
            let mut batches = self.batches();
            let Some(batch) = batches.get_mut(parent.as_str()) else {
                return;
            };
            batch.launches -= 1;
            if batch.launches > 0 || batch.undoing.is_some() {
                return;
            }
            let joined = std::mem::take(&mut batch.joined);
            let empty: Vec<ThreadGroup> = std::mem::take(&mut batch.made)
                .into_iter()
                .filter(|group| !joined.contains(group.id.as_str()))
                .collect();
            if empty.is_empty() {
                batches.remove(parent.as_str());
                return;
            }
            let (done, undoing) = watch::channel(());
            batch.undoing = Some(undoing);
            (empty, done)
        };
        // `expectedGroup` refuses the undo when the user or a later launch
        // moved the parent.
        for group in &empty {
            let command = format!("spawn-group:undo:{}", self.services.env.get().uuids.v4());
            let _ = self.set(command, parent, None, Some(group)).await;
        }
        let mut batches = self.batches();
        if let Some(batch) = batches.get_mut(parent.as_str()) {
            batch.undoing = None;
            if batch.launches == 0 {
                batches.remove(parent.as_str());
            }
        }
    }
}
