//! What the two sides of a move share: the services they use and the way they
//! read and write a thread.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::Value;
use talia_app::{Environment, Need, ServerOptions, Want};
use talia_contracts::{
    OrchestrationV2ThreadHandoff as Handoff, OrchestrationV2TurnItemHandoffRequest as Card,
};
use talia_git::{GitDriver, GitSettings};
use talia_kernel::{
    DispatchOptions, Dispatched, Dispatcher, Env, EventSink, ImportedWork, KeyedLocks,
    LinkedEnvironments, PendingUploads, ProjectFolders, ReadError, Reads, RecordFilter,
    ScratchFolders, SettingsReader, ThreadShells, WorktreeRestore,
};
use talia_model::{
    Command, CommandId, InternalCommand, RecordField, Thread, ThreadId, ThreadRecords, TurnItem,
    TurnItemId,
};
use talia_store::Store;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::depart::Recovery;
use crate::refusal::Refusal;

pub(crate) struct Services {
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
    pub store: Need<Store>,
    pub environment: Need<dyn Environment>,
    pub reads: Need<dyn Reads>,
    pub shells: Need<dyn ThreadShells>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub sink: Need<dyn EventSink>,
    pub projects: Need<dyn ProjectFolders>,
    pub uploads: Need<dyn PendingUploads>,
    pub scratch: Want<dyn ScratchFolders>,
    pub settings: Want<dyn SettingsReader>,
    pub linked: Want<dyn LinkedEnvironments>,
    pub restores: Want<dyn WorktreeRestore>,
    pub imported: Want<dyn ImportedWork>,
}

/// Cheap to clone. See the module.
#[derive(Clone)]
pub(crate) struct Moves(pub Arc<Inner>);

pub(crate) struct Inner {
    pub services: Services,
    environment_id: OnceCell<String>,
    git: OnceLock<GitDriver>,
    /// Moves whose outcome is unknown, tried again every half minute.
    pub recovering: Mutex<HashMap<ThreadId, Recovery>>,
    /// The handoffs being sent right now.
    pub departing: Mutex<HashSet<String>>,
    /// Who a pending upload belongs to, and when it was made.
    pub owners: Mutex<HashMap<String, (String, i64)>>,
    /// One import of a thread at a time.
    pub imports: KeyedLocks<ThreadId>,
    /// One checkout made or taken back in a repository at a time.
    pub repositories: KeyedLocks<String>,
    /// What goes on after the caller stopped waiting.
    pub tasks: TaskTracker,
    /// The imports under way. The server's stop ends and waits for them: what
    /// they made is taken back. A move that is cut off on the sending side is
    /// picked up at the next start.
    pub arriving: TaskTracker,
    pub stopping: CancellationToken,
}

impl std::ops::Deref for Moves {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

pub(crate) fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a filter needs for the request cards of a thread.
fn cards_filter() -> RecordFilter {
    RecordFilter {
        turn_item_types: Some(vec!["handoff_request"]),
        message_roles: Some(Vec::new()),
        ..RecordFilter::default()
    }
}

impl Moves {
    pub fn new(services: Services) -> Self {
        Self(Arc::new(Inner {
            services,
            environment_id: OnceCell::new(),
            git: OnceLock::new(),
            recovering: Mutex::default(),
            departing: Mutex::default(),
            owners: Mutex::default(),
            imports: KeyedLocks::default(),
            repositories: KeyedLocks::default(),
            tasks: TaskTracker::new(),
            arriving: TaskTracker::new(),
            stopping: CancellationToken::new(),
        }))
    }

    pub async fn stop_arriving(&self) {
        self.stopping.cancel();
        self.arriving.close();
        self.arriving.wait().await;
    }

    /// Git for the other machine's files: no hook of a repository runs.
    pub fn git(&self) -> &GitDriver {
        self.git.get_or_init(|| {
            let mut settings = GitSettings::new(std::env::vars_os().collect());
            // A folder under the state directory never belongs to a
            // repository around it, say after `git init ~`.
            settings.ceiling = Some(self.services.options.get().base_dir.clone());
            let env = self.services.env.get();
            GitDriver::new(settings, Arc::clone(&env.uuids)).without_hooks()
        })
    }

    pub async fn environment_id(&self) -> Result<&str, Refusal> {
        let read = self.environment_id.get_or_try_init(|| async {
            let descriptor = self.services.environment.get().descriptor().await;
            let descriptor = descriptor.map_err(|error| Refusal::failed(error.to_string()))?;
            let id = descriptor.get("environmentId").and_then(Value::as_str);
            id.map(str::to_owned)
                .ok_or_else(|| Refusal::failed("This environment has no id."))
        });
        read.await.map(String::as_str)
    }

    pub fn linked(&self) -> Result<&Arc<dyn LinkedEnvironments>, Refusal> {
        let linked = self.services.linked.get();
        linked.ok_or_else(|| Refusal::failed("This environment has no links."))
    }

    pub async fn records(
        &self,
        thread_id: &ThreadId,
        fields: &[RecordField],
        filter: RecordFilter,
    ) -> Result<ThreadRecords, ReadError> {
        let reads = self.services.reads.get();
        reads.thread_records(thread_id, fields, filter).await
    }

    pub async fn thread(&self, thread_id: &ThreadId) -> Result<Thread, Refusal> {
        let records = self.records(thread_id, &[], RecordFilter::default()).await;
        let records = records.map_err(|error| Refusal::no_thread(thread_id.as_str(), &error))?;
        Ok(records.thread)
    }

    pub async fn dispatch(&self, command: InternalCommand) -> Result<Dispatched, Refusal> {
        let command = Command::from(command);
        let dispatcher = self.services.dispatcher.get();
        let done = dispatcher
            .dispatch(command, DispatchOptions::default())
            .await;
        done.map_err(|error| Refusal::dispatch(&error))
    }

    /// `thread.handoff.update`. `step` names the command with the handoff it is
    /// about, so sending it twice does it once.
    pub async fn set_handoff(&self, update: Update<'_>) -> Result<(), Refusal> {
        let handoff_id = update.handoff.as_ref().map(handoff_id);
        let named = handoff_id.or(update.clearing).unwrap_or("clear");
        let id = format!(
            "command:handoff:{}:{named}:{}",
            update.thread_id, update.step
        );
        let command_id = CommandId::new(id).map_err(|error| Refusal::refused(error.to_string()))?;
        let command = InternalCommand::ThreadHandoffUpdate {
            command_id,
            thread_id: update.thread_id.clone(),
            expected: update.expected.map(str::to_owned),
            handoff: update.handoff.map(Box::new),
            accept_request_id: update.accept_request_id,
        };
        self.dispatch(command).await.map(|_| ())
    }

    pub async fn request_cards(&self, thread_id: &ThreadId) -> Result<Vec<Card>, Refusal> {
        let records = self
            .records(thread_id, &[RecordField::TurnItems], cards_filter())
            .await;
        let records = records.map_err(|error| Refusal::no_thread(thread_id.as_str(), &error))?;
        let cards = records
            .turn_items
            .into_iter()
            .filter_map(|item| match item {
                TurnItem::HandoffRequest(card)
                    if card.run_id.is_some() && card.node_id.is_some() =>
                {
                    Some(*card)
                }
                _ => None,
            });
        Ok(cards.collect())
    }
}

/// See [`Moves::set_handoff`].
pub(crate) struct Update<'a> {
    pub thread_id: &'a ThreadId,
    pub expected: Option<&'a str>,
    pub handoff: Option<Handoff>,
    pub step: &'a str,
    /// The move a clear ends, so clearing a later one is its own command.
    pub clearing: Option<&'a str>,
    pub accept_request_id: Option<TurnItemId>,
}

pub(crate) fn handoff_id(handoff: &Handoff) -> &str {
    match handoff {
        Handoff::Variant0(it) => it.handoff_id.as_str(),
        Handoff::Variant1(it) => it.handoff_id.as_str(),
        Handoff::Variant2(it) => it.handoff_id.as_str(),
        Handoff::Variant3(it) => it.handoff_id.as_str(),
    }
}

/// The state a thread's move is in, if it has one.
pub(crate) fn state(thread: &Thread) -> Option<&'static str> {
    Some(match thread.handoff.as_ref().and_then(Option::as_ref)? {
        Handoff::Variant0(_) => "pending",
        Handoff::Variant1(_) => "departing",
        Handoff::Variant2(_) => "departed",
        Handoff::Variant3(_) => "failed",
    })
}
