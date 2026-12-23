//! Compaction in the background (Labs): what a copy of a session was made
//! from, the copy, and the copies the server holds (`BackgroundCompaction.ts`,
//! `BackgroundCompactions`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use talia_model::{
    ModelSelection, ProviderInstanceId, ProviderSessionId, ProviderThreadId, ThreadId,
};
use tokio::sync::watch;

use crate::SessionRuntime;

/// The copy an agent compacted beside its session, still to be applied
/// (`ProviderAdapterPreparedCompaction`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedCompaction {
    /// The native session that holds the copy.
    pub native_thread_id: String,
    /// The native session it was copied from.
    pub source_native_thread_id: String,
    /// The last native entry of the source that the copy holds; what follows it
    /// is the tail.
    pub cut_point: String,
    /// The copy's context size right after compaction, without the tail. Left
    /// out only by an agent that checks the fit itself when it applies.
    pub after_token_count: Option<u64>,
    /// The source's context size at the cut, when the agent can tell; the tail
    /// is counted from it.
    pub tokens_at_cut: Option<u64>,
}

/// A compaction that was asked for and has not read what it copies yet. Any
/// change of its thread drops it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompactionStart {
    pub app_thread_id: ThreadId,
    pub provider_thread_id: ProviderThreadId,
}

/// What a compaction was made from, kept to tell whether the session moved on
/// since.
#[derive(Clone, Debug, PartialEq)]
pub struct CompactionSource {
    pub app_thread_id: ThreadId,
    pub provider_thread_id: ProviderThreadId,
    pub provider_session_id: ProviderSessionId,
    pub provider_instance_id: ProviderInstanceId,
    pub source_native_thread_id: String,
    pub model_selection: ModelSelection,
    /// False for an agent that records a head after every turn, where a head is
    /// not a rewind.
    pub requires_unpinned_head: bool,
    /// The session's context size when the copy was cut.
    pub used_tokens_at_cut: u64,
}

/// A copy that is ready to be applied, with the session it applies through.
#[derive(Clone)]
pub struct ReadyCompaction {
    /// Tells this attempt from a later one on the same provider thread.
    pub attempt: u64,
    pub source: CompactionSource,
    pub prepared: PreparedCompaction,
    pub owner: Arc<dyn SessionRuntime>,
}

/// What [`BackgroundCompactions::drop_where`] took out.
pub enum DroppedCompaction {
    Starting(CompactionStart),
    Preparing(CompactionSource),
    /// Ready, or being applied: whoever dropped it discards the copy.
    Ready {
        compaction: Box<ReadyCompaction>,
        applying: bool,
    },
}

impl DroppedCompaction {
    /// The threads it was for.
    #[must_use]
    pub fn threads(&self) -> (&ThreadId, &ProviderThreadId) {
        match self {
            Self::Starting(start) => (&start.app_thread_id, &start.provider_thread_id),
            Self::Preparing(source) => (&source.app_thread_id, &source.provider_thread_id),
            Self::Ready { compaction, .. } => (
                &compaction.source.app_thread_id,
                &compaction.source.provider_thread_id,
            ),
        }
    }
}

enum Entry {
    Starting {
        attempt: u64,
        start: CompactionStart,
        settled: watch::Sender<()>,
    },
    Preparing {
        attempt: u64,
        source: CompactionSource,
        settled: watch::Sender<()>,
    },
    Ready(Box<ReadyCompaction>),
    Applying(Box<ReadyCompaction>),
}

#[derive(Default)]
struct Held {
    entries: HashMap<ProviderThreadId, Entry>,
    attempts: u64,
}

/// At most one background compaction per provider thread, in memory: a restart
/// loses them and the thread compacts as it did before. Turn start takes a ready
/// one; the watcher fills and drops them. A taken one stays while turn start
/// applies it, so the watcher can still drop it.
#[derive(Default)]
pub struct BackgroundCompactions(Mutex<Held>);

impl BackgroundCompactions {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers a prepare before its first read, so that every change reaches
    /// it. `None` when the provider thread has one already.
    pub fn reserve(&self, start: CompactionStart) -> Option<u64> {
        let mut held = self.held();
        if held.entries.contains_key(&start.provider_thread_id) {
            return None;
        }
        held.attempts += 1;
        let attempt = held.attempts;
        let thread = start.provider_thread_id.clone();
        let settled = watch::Sender::new(());
        held.entries.insert(
            thread,
            Entry::Starting {
                attempt,
                start,
                settled,
            },
        );
        Some(attempt)
    }

    /// The reserved prepare has read what it copies. False when it was dropped
    /// meanwhile.
    pub fn begin(&self, attempt: u64, source: CompactionSource) -> bool {
        let mut held = self.held();
        let thread = source.provider_thread_id.clone();
        match held.entries.remove(&thread) {
            Some(Entry::Starting {
                attempt: reserved,
                settled,
                ..
            }) if reserved == attempt => {
                let preparing = Entry::Preparing {
                    attempt,
                    source,
                    settled,
                };
                held.entries.insert(thread, preparing);
                true
            }
            other => {
                if let Some(other) = other {
                    held.entries.insert(thread, other);
                }
                false
            }
        }
    }

    /// The copy is compacted. False when the entry was dropped while it was made.
    pub fn finish(
        &self,
        provider_thread_id: &ProviderThreadId,
        attempt: u64,
        prepared: PreparedCompaction,
        owner: Arc<dyn SessionRuntime>,
    ) -> bool {
        let mut held = self.held();
        match held.entries.remove(provider_thread_id) {
            // Dropping `settled` wakes whoever waits for it.
            Some(Entry::Preparing {
                attempt: reserved,
                source,
                ..
            }) if reserved == attempt => {
                let ready = ReadyCompaction {
                    attempt,
                    source,
                    prepared,
                    owner,
                };
                held.entries
                    .insert(provider_thread_id.clone(), Entry::Ready(Box::new(ready)));
                true
            }
            other => {
                if let Some(other) = other {
                    held.entries.insert(provider_thread_id.clone(), other);
                }
                false
            }
        }
    }

    pub fn ready(&self, provider_thread_id: &ProviderThreadId) -> Option<ReadyCompaction> {
        match self.held().entries.get(provider_thread_id) {
            Some(Entry::Ready(ready)) => Some((**ready).clone()),
            _ => None,
        }
    }

    /// Marks it applying. False when another caller took it or it was dropped
    /// first.
    pub fn take(&self, compaction: &ReadyCompaction) -> bool {
        let mut held = self.held();
        let thread = &compaction.source.provider_thread_id;
        match held.entries.remove(thread) {
            Some(Entry::Ready(ready)) if ready.attempt == compaction.attempt => {
                held.entries.insert(thread.clone(), Entry::Applying(ready));
                true
            }
            other => {
                if let Some(other) = other {
                    held.entries.insert(thread.clone(), other);
                }
                false
            }
        }
    }

    /// Removes a taken one. False when it was dropped while it was applied.
    pub fn release(&self, compaction: &ReadyCompaction) -> bool {
        let mut held = self.held();
        let thread = &compaction.source.provider_thread_id;
        let taken = matches!(
            held.entries.get(thread),
            Some(Entry::Applying(applying)) if applying.attempt == compaction.attempt
        );
        if taken {
            held.entries.remove(thread);
        }
        taken
    }

    /// Whether a follow-up on the thread needs this session: for its copy being
    /// made, or for one that is ready.
    pub fn for_follow_up(
        &self,
        session_id: &ProviderSessionId,
        provider_thread_id: Option<&ProviderThreadId>,
    ) -> bool {
        let held = self.held();
        match provider_thread_id.and_then(|thread| held.entries.get(thread)) {
            Some(Entry::Preparing { source, .. }) => source.provider_session_id == *session_id,
            Some(Entry::Ready(ready)) => ready.source.provider_session_id == *session_id,
            _ => false,
        }
    }

    pub fn has(&self, provider_thread_id: &ProviderThreadId) -> bool {
        self.held().entries.contains_key(provider_thread_id)
    }

    /// Waits until a copy that is being made is ready or dropped; false at once
    /// when none is.
    pub async fn settled(&self, provider_thread_id: &ProviderThreadId) -> bool {
        let mut waiting = match self.held().entries.get(provider_thread_id) {
            Some(Entry::Starting { settled, .. } | Entry::Preparing { settled, .. }) => {
                settled.subscribe()
            }
            _ => return false,
        };
        // Nothing is ever sent: the channel closes when the entry goes.
        while waiting.changed().await.is_ok() {}
        true
    }

    /// Takes out every entry whose start or source matches.
    pub fn drop_where(
        &self,
        matches: impl Fn(&CompactionStart, Option<&CompactionSource>) -> bool,
    ) -> Vec<DroppedCompaction> {
        let mut held = self.held();
        let started = |source: &CompactionSource| CompactionStart {
            app_thread_id: source.app_thread_id.clone(),
            provider_thread_id: source.provider_thread_id.clone(),
        };
        let found: Vec<ProviderThreadId> = held
            .entries
            .iter()
            .filter(|(_, entry)| match entry {
                Entry::Starting { start, .. } => matches(start, None),
                Entry::Preparing { source, .. } => matches(&started(source), Some(source)),
                Entry::Ready(ready) | Entry::Applying(ready) => {
                    matches(&started(&ready.source), Some(&ready.source))
                }
            })
            .map(|(thread, _)| thread.clone())
            .collect();
        found
            .iter()
            .filter_map(|thread| held.entries.remove(thread))
            .map(|entry| match entry {
                Entry::Starting { start, .. } => DroppedCompaction::Starting(start),
                Entry::Preparing { source, .. } => DroppedCompaction::Preparing(source),
                Entry::Ready(compaction) => DroppedCompaction::Ready {
                    compaction,
                    applying: false,
                },
                Entry::Applying(compaction) => DroppedCompaction::Ready {
                    compaction,
                    applying: true,
                },
            })
            .collect()
    }
}
