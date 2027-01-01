//! Calls from one orchestration crate into another. A crate that needs one asks
//! for `needs::<dyn X>()`, or `wants::<dyn X>()` where the server must run
//! without it.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use futures_util::future::BoxFuture;
use futures_util::stream::BoxStream;
use serde_json::Value;
use talia_app::ClientSession;
pub use talia_contracts::ServerProvidersItem as ProviderSnapshot;
use talia_contracts::{
    OrchestrationV2CommandMessageDispatch, OrchestrationV2MessageMediaSizes,
    OrchestrationV2RemoteTaskChild, OrchestrationV2ThreadHistoryOrigin, Project,
    RepositoryIdentity, SecretReference,
};
use talia_model::*;
use talia_provider::{
    AdapterError, OpenSession, ProviderAdapter, RuntimePolicy, Secret, SessionRuntime, StartTurn,
    TurnMessage, Workspace,
};
use tokio::sync::{OwnedMutexGuard, watch};
use tokio_util::sync::CancellationToken;

use crate::decide::Decide;
use crate::effect::EffectError;
use crate::error::{Cause, DispatchError, cause};
use crate::launches::{Credentials, InstanceUsage};
use crate::lock::ThreadGuard;

/// Applies events to records in memory by the same rules as the stored
/// projection. `talia-fold`.
pub trait Overlay: Send + Sync {
    fn apply(&self, records: &mut ThreadRecords, events: &[Event]);
}

/// Runs commands: receipt, locks, decision, commit. `talia-engine`.
#[async_trait]
pub trait Dispatcher: Send + Sync {
    /// Must not be called from inside a decision; use [`Decide::nested`].
    async fn dispatch(
        &self,
        command: Command,
        options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError>;

    /// The same for a caller that already holds the lock of the command's
    /// thread. Only for a command that needs no other lock.
    async fn dispatch_held(
        &self,
        _lock: &ThreadGuard,
        command: Command,
    ) -> Result<Dispatched, DispatchError> {
        let why = "this dispatcher takes no command under a held lock";
        Err(DispatchError::failed(&command, cause(why)))
    }

    /// [`dispatch_held`](Self::dispatch_held) with options.
    async fn dispatch_held_with(
        &self,
        lock: &ThreadGuard,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        self.dispatch_held(lock, command).await
    }

    /// The lock every decision about a thread holds. For work that must not
    /// overlap a decision and is not a command itself.
    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard;
}

#[derive(Clone, Debug, Default)]
pub struct DispatchOptions {
    /// Refuse if the thread's modes are above these at decision time
    /// (`DispatchModeLimit.ts`): an agent may not act on a thread that may do
    /// more than itself.
    pub mode_limit: Option<(RuntimeMode, ProviderInteractionMode)>,
    /// Stored behind the command's own events, in the same commit. For whoever
    /// also holds the lock of the thread it is about.
    pub also: Option<Box<EventDraft>>,
    /// `CanRememberProjectApproval`: the caller may change settings, so an
    /// answer of theirs may allow a tool for the whole project.
    pub can_remember_project_approval: bool,
    /// What the caller waited to send was called off meanwhile: refuse it with
    /// this as the cause, and record it as refused (`WorkspaceRetryStopped`).
    pub called_off: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct Dispatched {
    pub sequence: i64,
    pub events: Vec<Arc<StoredEvent>>,
    /// The command id had been accepted before.
    pub replayed: bool,
}

/// Removes what is left of a deleted thread, so that it can be made anew
/// (`purgeDeletedThread`). `talia-log`.
#[async_trait]
pub trait DeletedContent: Send + Sync {
    async fn purge_deleted_thread(&self, thread_id: &ThreadId) -> Result<(), Cause>;
}

/// Copies the history of a thread's native session into it
/// (`importNativeHistory`). The thread is bound to that session already, as a
/// launch with an imported native thread leaves it. `talia-projects`; asked by
/// the ACP registry's session import.
#[async_trait]
pub trait NativeHistory: Send + Sync {
    /// How many messages were copied. None once the thread has its history or
    /// has run a turn ([`native_history_pending`]), so a call after a failed
    /// read repairs the thread and any later one does nothing. The session is
    /// opened in the thread's worktree, or else in `workspace_root`.
    async fn import_native_history(
        &self,
        thread_id: &ThreadId,
        workspace_root: &str,
    ) -> Result<usize, Cause>;
}

/// Whether a thread bound to a native session still lacks its history
/// (`isNativeHistoryPending`): not once a turn has run, the session then
/// holding that turn too.
#[must_use]
pub fn native_history_pending(
    origin: Option<OrchestrationV2ThreadHistoryOrigin>,
    has_run: bool,
) -> bool {
    origin != Some(OrchestrationV2ThreadHistoryOrigin::V1Import) && !has_run
}

/// What `subscribeServerLifecycle` tells every client about the server
/// (`ServerLifecycleEvents`). The latest of each type stays. `talia-config`.
pub trait LifecycleNotices: Send + Sync {
    fn publish_notice(&self, kind: &str, payload: Value);
}

/// A thread that was stored in T3 Code's old format gets its transcript before
/// something reads or changes it (`ensureLegacyTranscript`,
/// `ThreadManagementService.ts:758-796`). Most threads have nothing left.
/// `talia-import`.
#[async_trait]
pub trait LegacyTranscripts: Send + Sync {
    async fn ensure_transcript(&self, thread_id: &ThreadId) -> Result<(), Cause>;
}

/// Settlement's first sweep of the stored threads after a start
/// (`ThreadSettlementService.ts`, `start`). `talia-settlement`.
#[async_trait]
pub trait FirstSweep: Send + Sync {
    /// Returns once that sweep is over: what it settles is written.
    async fn swept(&self);
}

/// Holds back clients' commands until startup has repaired what the last
/// process left behind, and refuses them once the server stops
/// (`makeCommandGate`, `serverRuntimeStartup.ts:107-151`). Server code that
/// dispatches on its own does not ask. `talia-engine`.
#[async_trait]
pub trait CommandGate: Send + Sync {
    /// Waits for the turn of one client command. The caller keeps the pass
    /// until the command is done: those that came too early run one by one, in
    /// the order they came.
    async fn enter(&self) -> Result<CommandPass, Cause>;
}

/// See [`CommandGate::enter`].
#[must_use]
#[derive(Debug, Default)]
pub struct CommandPass(pub Option<OwnedMutexGuard<()>>);

/// What happens to a client's command before it is dispatched: uploaded files
/// are claimed, a disabled provider is refused, and a command that is a service
/// call is carried out (`ThreadMessageIntake.dispatchCommand`,
/// `ThreadManagementService.dispatch`, `prepared-run.retry` in `ws.ts:3219`).
/// Without it the engine dispatches the command as it is and refuses the ones
/// with files. Always `wants`. `talia-web` (`IntakeFeature`).
#[async_trait]
pub trait CommandIntake: Send + Sync {
    async fn dispatch(
        &self,
        command: ClientCommand,
        session: &ClientSession,
    ) -> Result<Dispatched, DispatchError>;
}

/// The server settings as they are now. `talia-settings`.
pub trait SettingsReader: Send + Sync {
    fn current(&self) -> Arc<ServerSettings>;
    /// Tells each time the settings may have changed. The default never does.
    fn changes(&self) -> BoxStream<'static, ()> {
        Box::pin(futures_util::stream::pending())
    }
    /// The settings as each change made them, for a switch that must be seen
    /// though the next change has already turned it back. The default never
    /// tells.
    fn values(&self) -> BoxStream<'static, Arc<ServerSettings>> {
        Box::pin(futures_util::stream::pending())
    }
}

/// `remoteSshDeviceHosts` over the `deviceHosts` a client saves: an SSH host
/// that turns out to be this machine is not kept. Always `wants`.
/// `talia-devices`.
#[async_trait]
pub trait DeviceHostFilter: Send + Sync {
    /// Those of `hosts`, as the client sent them, that are another machine, in
    /// their order. One that cannot be read is kept for the settings to refuse.
    async fn remote_hosts(&self, hosts: Vec<Value>) -> Vec<Value>;
}

/// Changes the environment's settings as a client's `server.updateSettings`
/// does, and answers with them as they are then. Always `wants`.
/// `talia-settings`.
#[async_trait]
pub trait SettingsWriter: Send + Sync {
    async fn update(&self, patch: Value) -> Result<Arc<ServerSettings>, Cause>;

    /// `updateProjectMcpServer`: one server of a project's own is added,
    /// replaced or, with `None`, removed, on the settings as they are then.
    async fn update_project_mcp_server(
        &self,
        project: &str,
        name: &str,
        server: Option<Value>,
    ) -> Result<Arc<ServerSettings>, Cause> {
        let _ = (project, name, server);
        Err(crate::cause("these settings have no project servers"))
    }

    /// Takes what the state folder of another server says in its settings and
    /// keybindings and these do not: what somebody set here stays. `projects`
    /// has the id here of each project there; the settings of others are left.
    /// `before` has what came earlier, as [`SettingsTaken`] named it: where it
    /// is not here, somebody removed it, and it does not come again. That folder
    /// is a copy, which this may bring up to date.
    ///
    /// `keys` only where a person said that its API keys come along.
    async fn take_in(
        &self,
        state: &std::path::Path,
        projects: &std::collections::BTreeMap<String, String>,
        before: &std::collections::BTreeSet<String>,
        keys: Option<KeysToTake<'_>>,
    ) -> Result<SettingsTaken, Cause> {
        let _ = (state, projects, before, keys);
        Err(crate::cause("these settings take none of another server"))
    }

    /// The places of the API keys that another server has saved and that
    /// `take_in` can bring. `settings` are those of its own file, `copy` what
    /// comes of them, without a secret.
    fn api_keys(&self, settings: &Value, copy: &Value) -> Vec<String> {
        let _ = (settings, copy);
        Vec::new()
    }

    /// Before the rows of `projects`, new ones of another server, are here: where
    /// "Automatically pull" is on for all projects, switches it off for these,
    /// which that server pulls, and sees to it that no old setting is read from
    /// their rows. Says whether it is on for all.
    async fn hold_pulls(&self, projects: &[String]) -> Result<bool, Cause> {
        let _ = projects;
        Err(crate::cause("these settings pull nothing"))
    }
}

/// An import before December 27, 2026 noted this as seen, and with it
/// `idleCompaction`, which it could not bring though nobody had set it here. The
/// next one that reads the settings brings that, and forgets this.
pub const OF_AN_OLD_IMPORT: &str = "providerDisplayNamesMigrated";

/// What became of the settings of another server, each by its path in the
/// settings, or by its command and keys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsTaken {
    pub taken: Vec<String>,
    /// Different here, so it stays as it is.
    pub kept: Vec<String>,
    /// Why no setting came: this server cannot read that file.
    pub settings_failed: Option<String>,
    pub keybindings_taken: Vec<String>,
    pub keybindings_kept: Vec<String>,
    /// Why not all keybindings came, where that failed.
    pub keybindings_failed: Option<String>,
    /// Both of the settings and the keybindings: those that were the same here.
    pub on_both: Vec<String>,
    /// `None` where nobody asked for them, or none could be looked for.
    pub keys: Option<KeysTaken>,
    /// The settings as they are here now.
    pub here: StoredSettings,
}

/// Settings as their file has them. A secret is marked as saved and not in
/// here, but for a variable that nobody marked as one: so this is not printed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct StoredSettings(pub Value);

impl fmt::Debug for StoredSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredSettings(..)")
    }
}

/// The API keys of another server that a person let come.
#[derive(Clone, Copy, Debug)]
pub struct KeysToTake<'a> {
    /// That server's own state folder, which is only read.
    pub state: &'a std::path::Path,
    /// Their places in its settings. No other key is read.
    pub places: &'a [String],
}

/// What became of the API keys of another server, each by the path of its place
/// in the settings. No key is in here.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeysTaken {
    pub taken: Vec<String>,
    /// There is one here, which stays.
    pub here: Vec<String>,
    /// The entry it is of is not here or another one here.
    pub apart: Vec<String>,
    /// It could not be read there or saved here.
    pub failed: Vec<String>,
}

impl SettingsTaken {
    /// All that the other server had, whatever became of it. What of this is not
    /// here later was removed here, also where it was another one.
    pub fn seen(&self) -> impl Iterator<Item = &String> {
        { self.taken.iter().chain(&self.kept) }
            .chain(&self.keybindings_taken)
            .chain(&self.keybindings_kept)
            .chain(&self.on_both)
    }
}

/// `machine` of `t3_environment_read`: how loaded this computer is. Always
/// `wants`. `talia-host`.
#[async_trait]
pub trait HostMachine: Send + Sync {
    /// `None` where it cannot be read.
    async fn machine(&self) -> Option<Value>;
}

/// Where a sign-in with a code keeps what it was given:
/// `sourceControlHosts.<kind>.signIns[host]`, a secret, which
/// [`SettingsReader::current`] gives filled in. `talia-settings`.
#[async_trait]
pub trait SignInStore: Send + Sync {
    /// Saves `session`, or forgets the saved one with `None`. With `replacing`,
    /// only while that is still the saved one. Answers with what is saved
    /// afterwards.
    async fn save_sign_in(
        &self,
        kind: &str,
        host: &str,
        session: Option<String>,
        replacing: Option<String>,
    ) -> Result<Option<String>, Cause>;
}

/// What this server's data has in common with another server that it was
/// imported from (`talia import`) and that may still run on this machine: the
/// same threads go on there, with the same worktrees and the same sessions of
/// the agents' programs. Whoever would write to one of these, remove it or run
/// a script that does (such as a project's settle script) asks first. Always
/// `wants`: without it nothing is shared. `talia-import`.
pub trait ImportedWork: Send + Sync {
    /// The thread was imported; the other server has it too.
    fn has_thread(&self, thread_id: &ThreadId) -> bool;
    /// When this thread was imported, where that was later than the first
    /// import; else as [`imported_at`](Self::imported_at).
    fn thread_imported_at(&self, thread_id: &ThreadId) -> Option<talia_model::Timestamp> {
        let _ = thread_id;
        self.imported_at()
    }
    /// When the import was made. What a thread did before then the other
    /// server did too; `None` when that is not known.
    fn imported_at(&self) -> Option<talia_model::Timestamp> {
        None
    }
    /// The other server resumes this session of an agent's program, so nothing
    /// may be added to it.
    fn has_native_session(&self, native_id: &str) -> bool;
    /// Removing or moving this folder would take one along that the other
    /// server uses.
    fn has_folder(&self, folder: &std::path::Path) -> bool;
    /// The other server's home. An imported thread whose worktree is gone gets
    /// it back in the folders there.
    fn home(&self) -> Option<std::path::PathBuf> {
        None
    }
    /// The sessions of the agents' programs that threads of the installed
    /// upstream app hold as it is now, whether or not anything was imported:
    /// they come along with that app's threads. Read from its database, so
    /// this blocks. Empty where there is none, or none that can be read.
    fn sessions_elsewhere(&self) -> std::collections::HashSet<String> {
        std::collections::HashSet::new()
    }
}

/// Project folders. `talia-projects`.
#[async_trait]
pub trait ProjectFolders: Send + Sync {
    /// `None` for a project that does not exist or was deleted.
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause>;
    /// As `workspace_root`, also for a deleted project: a thread that is left in
    /// one still works in its folder.
    async fn workspace_root_also_deleted(
        &self,
        project_id: &ProjectId,
    ) -> Result<Option<String>, Cause> {
        self.workspace_root(project_id).await
    }
    /// Whether a project that was not deleted has `root` as its folder
    /// (`findActiveByWorkspaceRoot`), written as it is stored.
    async fn is_active_root(&self, _root: &str) -> Result<bool, Cause> {
        Ok(false)
    }
    /// Whether the project is put away (`archivedAt`): no thread moves into it.
    async fn is_archived(&self, _project_id: &ProjectId) -> Result<bool, Cause> {
        Ok(false)
    }
    /// The projects from `cursor` on, oldest first, each with its repository
    /// looked up, and where the next page starts (`ProjectService.listPage`).
    async fn page(
        &self,
        _cursor: usize,
        _limit: usize,
    ) -> Result<(Vec<Project>, Option<usize>), Cause> {
        Ok((Vec::new(), None))
    }
    /// The canonical key (`host/owner/name`) of the repository a folder is a
    /// clone of. Two environments know the same project by it.
    async fn repository_key(&self, _folder: &str) -> Option<String> {
        None
    }
    /// A run may have added a project's first remote (`git remote add`,
    /// `gh repo create`): looks again for a project that had none, and tells the
    /// clients if there is one now (`refreshMissingRepositoryIdentity`).
    async fn find_repository(&self, _project_id: &ProjectId) {}
}

/// What the logins of the forges' tools say of a remote that its URL does not
/// (`refineRepositoryIdentity`, `server.ts:487-507`). `talia-pull-requests`.
#[async_trait]
pub trait ForgeLogins: Send + Sync {
    /// The identity with the forge a login confirms for its host, and with the
    /// address of its web pages where that is not the remote's host. As it came
    /// where no login says anything.
    async fn refine(&self, identity: RepositoryIdentity) -> RepositoryIdentity;
}

/// The thread's mode is above what the organisation allows
/// (`RuntimePolicyAboveCeilingError`). Trying again cannot help, so
/// [`PolicyResolver::resolve`] puts this at the top of its [`Cause`]. The
/// message is shown to the user.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PolicyAboveCeiling(pub String);

/// Git makes no checkout there, because an undo that was cut off left a lock and what
/// it set aside is not found, or git did not finish the one that is there. Only a
/// person can go on, so the message is shown to them, also for an undo ([`WorktreeRestore::make_again_for_undo`]).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct WorktreeLocked(pub String);

/// The project settings of the server settings, which clients resolve a
/// project's defaults from (`projectSettingsOverrides`). `talia-settings`.
#[async_trait]
pub trait ProjectSettings: Send + Sync {
    /// Merges a change into the project's entry
    /// (`updateProjectSettingsOverrides`).
    async fn update(
        &self,
        project_id: &ProjectId,
        change: ProjectSettingsChange,
    ) -> Result<(), Cause>;

    /// Drops the entry of a deleted project, keeping only its worktree cleanup
    /// policy (`deletedProjectOverridePatch`).
    async fn clear(&self, project_id: &ProjectId) -> Result<(), Cause>;
}

/// What a project change sets. A field that is `None` stays; `Some(None)`
/// removes the key, so the project inherits the machine's setting again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProjectSettingsChange {
    /// `defaultProjectScripts`.
    pub scripts: Option<Vec<ProjectScript>>,
    /// `defaultModelSelection`.
    pub default_model_selection: Option<Option<ModelSelection>>,
    /// `defaultThreadEnvMode`.
    pub default_thread_env_mode: Option<Option<ThreadEnvMode>>,
    /// `defaultAutoPull`.
    pub auto_pull: Option<bool>,
}

/// Mode, folder and environment a thread's turns run with
/// (`RuntimePolicy.ts:72-78`). `talia-session-effects`.
#[async_trait]
pub trait PolicyResolver: Send + Sync {
    async fn resolve(
        &self,
        thread: &Thread,
        selection: &ModelSelection,
        include_workspace: bool,
    ) -> Result<RuntimePolicy, Cause>;
}

/// The highest mode the organisation's managed policy allows, fixed for the
/// server's life (`ServerSettingsService.managedPolicy`). Always `wants`:
/// without it no policy file is read and nothing is limited. `talia-settings`.
pub trait ManagedCeiling: Send + Sync {
    fn runtime_mode(&self) -> Option<RuntimeModeCeiling>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeModeCeiling {
    pub organization: String,
    pub max: RuntimeMode,
}

/// The modes a provider instance offers (`supportedRuntimeModes` of its
/// snapshot). Always `wants`: without it every mode is passed on, as for an
/// instance that names none, Claude's among them. `talia-providers`.
#[async_trait]
pub trait InstanceModes: Send + Sync {
    /// Empty when the instance does not exist or does not say.
    async fn supported_runtime_modes(&self, instance: &ProviderInstanceId) -> Vec<RuntimeMode>;
}

/// The further folders a thread works in (`WorkspaceFolders.forThread`). Always
/// `wants`: without it a turn runs in its own folder only. `talia-projects`.
#[async_trait]
pub trait ThreadFolders: Send + Sync {
    async fn for_thread(
        &self,
        project_id: &ProjectId,
        worktree_path: Option<&str>,
    ) -> Result<Workspace, Cause>;
}

/// A repository a thread reaches besides its own folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadRepository {
    pub name: String,
    /// Where the thread has it checked out.
    pub path: String,
    /// The checkout of the project that `path` stands in for; `path` itself
    /// without one. It names the same repository in every worktree.
    pub repository_path: String,
}

/// The folder made for a thread of a project with several repositories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadTaskFolder {
    /// Else the project's folder is no repository, and only linked into it.
    pub project_is_worktree: bool,
    /// The worktrees of the tracked repositories.
    pub worktrees: Vec<String>,
}

/// The tracked repositories of a thread and the submodules below them and its
/// own folder (`WorkspaceFolders.forThread` and `submodules`). Always `wants`:
/// without it only a thread's own folder has checkpoints. `talia-vcs`.
#[async_trait]
pub trait ThreadRepositories: Send + Sync {
    async fn of_thread(
        &self,
        project_id: &ProjectId,
        worktree_path: Option<&str>,
    ) -> Result<Vec<ThreadRepository>, Cause>;

    /// The task folder that is, or contains, a thread's worktree.
    async fn task_folder(&self, worktree_path: &str) -> Result<Option<ThreadTaskFolder>, Cause>;
}

/// What the forge of a checkout adds to the environment of its agents
/// (`AgentSourceControlEnvironment.forCheckout`). Always `wants`: without it
/// nothing is added.
#[async_trait]
pub trait ForgeEnvironment: Send + Sync {
    async fn for_checkout(&self, cwd: &str) -> BTreeMap<String, Secret>;
}

/// What each provider instance last said of itself, as the web app is told: its
/// health and its models. Always `wants`. `talia-providers`.
#[async_trait]
pub trait ProviderSnapshots: Send + Sync {
    fn current(&self) -> Vec<ProviderSnapshot>;
    /// Checks one instance first (`refreshInstance`).
    async fn refresh(&self, instance: &ProviderInstanceId) -> Vec<ProviderSnapshot>;
    /// Checks one instance whose account has just changed. A check that runs
    /// already may have asked before the change, so it does not count.
    async fn account_changed(&self, instance: &ProviderInstanceId) {
        self.refresh(instance).await;
    }
    /// A person had this secret read once more and it could be
    /// (`applySecretAndRefresh`): the instances that read it take the new value
    /// and are checked.
    async fn secret_checked(&self, _reference: &SecretReference, _value: &Secret) {}
    /// Reads the usage limits of one instance again (`refreshUsage`).
    async fn refresh_usage(&self, _instance: &ProviderInstanceId) {}
    /// Publishes what an instance has to add to its entry by now
    /// ([`ProviderStatus::restate`]), also while it is being checked.
    fn restate(&self, _instance: &ProviderInstanceId) {}
    /// Finds out what an instance offers in one folder first, unless that is
    /// known (`refreshWorkspaceSnapshot`).
    async fn refresh_folder(
        &self,
        _instance: &ProviderInstanceId,
        _cwd: &str,
    ) -> Vec<ProviderSnapshot> {
        self.current()
    }
    /// Reads `cwd` again for every instance that has read it or is reading it,
    /// after something wrote into it (`rescanWorkspace`). Does not wait.
    fn rescan_workspace(&self, _cwd: &str) {}
    /// [`ProviderSnapshots::rescan_workspace`] for the one instance that says
    /// its folder changed (`workspaceRescans`). Does not wait.
    fn rescan_instance_workspace(&self, _instance: &ProviderInstanceId, _cwd: &str) {}
    /// [`ProviderSnapshots::refresh_folder`] that asks again, after dropping
    /// what the other instances know of the folder (`fresh`).
    async fn rescan_folder(
        &self,
        instance: &ProviderInstanceId,
        cwd: &str,
    ) -> Vec<ProviderSnapshot> {
        self.refresh_folder(instance, cwd).await
    }
    /// The same list with what the limits are known from.
    fn usage(&self) -> Vec<InstanceUsage> {
        self.current()
            .into_iter()
            .map(InstanceUsage::whole)
            .collect()
    }
    /// Tells each time the list may have changed. The default never does.
    fn changes(&self) -> BoxStream<'static, ()> {
        Box::pin(futures_util::stream::pending())
    }
}

/// The text of the documents among a message's files, made before the agent
/// is told where they are (`makeAttachmentTextPreparer`). Always `wants`.
/// `talia-web`; `talia-sessions` asks before a turn starts or is steered.
#[async_trait]
pub trait AttachmentTexts: Send + Sync {
    async fn prepare(&self, attachments: &[ChatAttachment]);
}

/// Keeps a program that the model manifest rates broken from being run
/// (`ProviderAdapterRegistry.ts`, `refuseBroken`). Always `wants`.
/// `talia-providers`; `talia-sessions` asks before it opens a session.
#[async_trait]
pub trait BrokenRuntimes: Send + Sync {
    /// Why no session of the instance is opened, written for the user.
    async fn refusal(&self, instance: &ProviderInstanceId) -> Option<String>;
}

/// Keeps sessions from opening while the credentials they would use are being
/// changed (`ProviderAdapterRegistry.ts`, `withAccess`). Always `wants`.
/// `talia-sign-ins`; `talia-sessions` asks before it opens one.
pub trait SignInGate: Send + Sync {
    /// The error is written for the user.
    fn admit(&self, instance: &ProviderInstanceId) -> Result<SignInPass, Cause>;

    /// Signs the instance's account out when that is what a message without
    /// attachments asks for; `false`: the message is for the agent
    /// (`tryHandlePromptCommand`). The error is written for the user.
    /// `talia-turn-start` asks before a turn starts.
    fn prompt_command<'a>(
        &'a self,
        _instance: &'a ProviderInstanceId,
        _text: &'a str,
        _sent_by_person: bool,
    ) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async { Ok(false) })
    }

    /// `credentialBinding`: `None` for an instance that has no sign-in here.
    fn credentials(&self, _instance: &ProviderInstanceId) -> Option<Credentials> {
        None
    }
}

/// Lets a session open until the credentials change.
#[derive(Clone, Debug, Default)]
pub struct SignInPass(pub Vec<CancellationToken>);

impl SignInPass {
    /// Ends when a session that is still opening must not go on.
    pub async fn withdrawn(&self) {
        if self.0.is_empty() {
            return std::future::pending().await;
        }
        let tokens = self.0.iter().map(|token| Box::pin(token.cancelled()));
        futures_util::future::select_all(tokens).await;
    }
}

/// The sizes of the pictures in an answer, so that a client keeps their place
/// while they load (`readMessageMediaSizes`). Always `wants`. `talia-files`;
/// `talia-run` asks when an answer is finished.
#[async_trait]
pub trait MediaSizes: Send + Sync {
    /// Of the files that `markdown` shows, those of this machine that can be
    /// read. Relative paths start at `folder`. `None` when there is none.
    async fn read(&self, markdown: &str, folder: &str) -> Option<OrchestrationV2MessageMediaSizes>;
}

/// When the accounts behind a hub can work again (`UsageLimitResetFallback`),
/// for an agent that hit a limit there and does not say. Always `wants`.
/// `talia-limit-sources`; `talia-run` asks when a turn has failed.
#[async_trait]
pub trait HubResets: Send + Sync {
    /// The first reset, in ISO, of the accounts that the hub at `endpoint` gives
    /// `model` to. `None` when no such hub is known, or one of the accounts has
    /// room left or could not be read. Must answer within seconds: the end of
    /// the turn waits for it.
    async fn reset_at(
        &self,
        driver: &ProviderDriverKind,
        endpoint: &str,
        model: Option<&str>,
    ) -> Option<String>;
}

/// Where the turns of an instance report what its account has left
/// (`onUsageLimits` of an adapter). Always `wants`. `talia-providers`.
pub trait RateLimitReports: Send + Sync {
    /// `info` is what [`ProviderStatus::reported`] of the instance reads. For
    /// Claude it is the `rate_limit_info` of a `rate_limit_event`.
    fn rate_limit(&self, instance: &ProviderInstanceId, info: &serde_json::Value);
}

/// Threads as the thread list shows them (`readShellRows`). Always `wants`:
/// whoever asks must take a thread it gets no answer for as one that may still
/// work. `talia-shell`.
#[async_trait]
pub trait ThreadShells: Send + Sync {
    /// In no particular order. Deleted threads are left out.
    async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause>;

    /// The rows of the active threads among these as the wire carries them,
    /// in the order listed, and the application sequence they were read at.
    async fn listed_rows(&self, ids: &[ThreadId]) -> Result<(Vec<serde_json::Value>, i64), Cause> {
        let _ = ids;
        Err(cause("no thread rows"))
    }
}

/// The themes this environment publishes and the look it gives its clients
/// (`EnvironmentThemeService`). Always `wants`. `talia-themes`.
#[async_trait]
pub trait EnvironmentThemes: Send + Sync {
    /// `{current, sidebarRowLayout, builtIn, themesDir, guide, themes, theme?}`:
    /// the layout in force written out, each published theme with its id, and
    /// `theme` the one named `theme_id`.
    async fn read(&self, theme_id: Option<&str>) -> Result<serde_json::Value, ThemeRefusal>;

    /// `{themeId?, theme?, appearance?, sidebarRowLayout?}`: publishes `theme`
    /// under `themeId`, then makes what was given the clients' default. A layout
    /// that does not place every item is refused.
    async fn apply(&self, input: serde_json::Value) -> Result<(), ThemeRefusal>;
}

/// Why [`EnvironmentThemes`] did not.
#[derive(Debug, thiserror::Error)]
pub enum ThemeRefusal {
    /// In upstream's words, for the caller.
    #[error("{0}")]
    Refused(String),
    /// Something went wrong here; the text is for the log.
    #[error("{0}")]
    Failed(String),
}

/// The folders threads without a project work in (`ManagedProjectFolders`).
/// `talia-projects`.
#[async_trait]
pub trait ScratchFolders: Send + Sync {
    /// Whether this is the No project project.
    async fn is_scratch_project(&self, project_id: &ProjectId) -> bool;

    /// The No project project, made if it is not there.
    async fn ensure_scratch(&self) -> Result<ProjectId, Cause>;

    /// A new folder for a thread of the No project project, named after `text`;
    /// `None` for any other project.
    async fn folder_for_thread(
        &self,
        project_id: &ProjectId,
        thread_id: &ThreadId,
        text: &str,
    ) -> Result<Option<String>, Cause>;
}

/// The scheduled tasks bound to threads. `talia-schedules`.
#[async_trait]
pub trait ThreadTasks: Send + Sync {
    /// Moves the tasks of these threads to the project they now belong to
    /// (`moveThreadTasks`).
    async fn move_to_project(
        &self,
        thread_ids: &[ThreadId],
        project_id: &ProjectId,
    ) -> Result<(), Cause>;

    /// When the task fires again in this thread, in milliseconds since the
    /// epoch, if it is enabled, continues there and has a next time
    /// (`IdleCompactionService.nextScheduledRunMs`). Waits out a run of the
    /// task that is in progress (`findSettled`).
    async fn next_run_in(
        &self,
        _task_id: &str,
        _thread_id: &ThreadId,
    ) -> Result<Option<i64>, Cause> {
        Ok(None)
    }
}

/// A thread an agent's search found (`ThreadSearchHit`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadHit {
    pub thread_id: ThreadId,
    pub project_id: ProjectId,
    pub title: String,
    pub source: ThreadHitSource,
}

/// Where the query was found, with what a message hit adds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadHitSource {
    /// The title, branch, pull request or project name.
    Title,
    Message {
        from_user: bool,
        snippet: String,
        message_created_at: Option<String>,
    },
}

/// Threads by title, then message text (`ThreadSearch.searchThreads`, what
/// `t3_thread_search` answers). `talia-search`.
#[async_trait]
pub trait ThreadSearch: Send + Sync {
    /// `query` is trimmed, 2 to 200 UTF-16 units, and `limit` 1 to 50 (50
    /// when absent): the caller has checked them.
    async fn search_threads(
        &self,
        query: &str,
        limit: Option<u64>,
        project_id: Option<&ProjectId>,
    ) -> Result<Vec<ThreadHit>, Cause>;
}

/// The git status clients see of a folder
/// (`VcsStatusBroadcaster.refreshLocalStatus`). Always `wants`: without it
/// nothing is refreshed. `talia-vcs`.
#[async_trait]
pub trait VcsStatusRefresh: Send + Sync {
    /// Reads the status of `cwd` again, past every cache, and publishes it to
    /// those who watch the folder. Returns when that is done. Callers run it in
    /// the background, for one folder also several at a time.
    async fn refresh_local_status(&self, cwd: &str) -> Result<CheckedOut, Cause>;

    /// Reads what the status says of the remote and of the branch's pull
    /// request again, without a fetch, also a remembered "there is none"
    /// (`refreshPullRequestStatus`). Only for a folder whose status was read.
    async fn refresh_pull_request_status(&self, _cwd: &str) -> Result<(), Cause> {
        Ok(())
    }

    /// The branch checked out in `cwd` (`resolveBranchName(cwd, "HEAD")`).
    /// `None` when there is none or git cannot say.
    async fn checked_out_branch(&self, _cwd: &str) -> Option<String> {
        None
    }
}

/// What a folder had checked out when its status was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckedOut {
    /// `None` when HEAD names no branch, or the folder is no repository.
    pub ref_name: Option<String>,
    pub is_default_ref: bool,
}

/// The index of a folder's files, which search reads
/// (`WorkspaceEntries.refresh`). Always `wants`. `talia-files`.
#[async_trait]
pub trait FileIndex: Send + Sync {
    /// A run may have changed `cwd`: an index searched in the last minutes is
    /// built again.
    async fn refresh_after_run(&self, cwd: &str);
}

/// The queue of a thread. `talia-cmd-queue`.
#[async_trait]
pub trait QueueControl: Send + Sync {
    /// Starts the next queued run if nothing holds the queue
    /// (`startNextQueuedRunOnce`, `Orchestrator.ts:2922-3933`). True when one
    /// started.
    async fn start_next(&self, lock: &ThreadGuard) -> Result<bool, DispatchError>;

    /// The same with upstream's options. The engine calls it around commands
    /// that move the queue.
    async fn start_next_with(
        &self,
        lock: &ThreadGuard,
        _options: StartNext,
    ) -> Result<bool, DispatchError> {
        self.start_next(lock).await
    }

    /// Puts the messages that the thread's ended turns took and never read back
    /// into the queue, each with a command of its own (`requeueUnreadSteers`,
    /// `Orchestrator.ts:4229-4392`).
    async fn requeue_all_unread_steers(&self, _lock: &ThreadGuard) -> Result<(), DispatchError> {
        Ok(())
    }

    /// The queued run that starts once a rewind of this thread is done
    /// (`rewindStarts`, `Orchestrator.ts:2921`). New messages wait behind it.
    fn start_after_rewind(&self, _thread_id: &ThreadId) -> Option<RunId> {
        None
    }
}

/// The options of `startNextQueuedRunOnce`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartNext {
    /// The user asked for it, so a held queue starts too.
    pub user_started: bool,
    /// This run instead of the next one.
    pub queued_run_id: Option<RunId>,
    /// Treat the latest executed run as the one that just ended.
    pub latest_run_ended: bool,
}

/// Threads whose worktree is still being prepared, or could not be made
/// (`WorktreeSetupTracker.ts:351-389`). Always `wants`: without it nothing
/// prepares a worktree. `talia-vcs`.
#[async_trait]
pub trait WorkspaceHolds: Send + Sync {
    /// `workspaceIsHeld`.
    fn is_held(&self, thread_id: &ThreadId) -> bool;
    /// Waits until nothing holds the workspace (`awaitWorkspaceRelease`).
    async fn released(&self, _thread_id: &ThreadId) {}
    /// Why a launch without a message could not make the thread's worktree
    /// (`workspaceFailure`). The next hold forgets it.
    fn failure(&self, _thread_id: &ThreadId) -> Option<String> {
        None
    }
}

/// Prepares the folder of a run that was committed as "preparing" by someone
/// else than a launch (`ThreadLaunchService.prepareRun`). Always `wants`:
/// without it nothing may commit such a run. `talia-launch`.
#[async_trait]
pub trait RunPreparations: Send + Sync {
    /// Starts it and returns. The run starts when its folder is there, or fails
    /// with the reason. `command_id` committed the run and names the commands of
    /// the preparation; a second call with it does nothing.
    async fn prepare_run(&self, command_id: &CommandId, thread_id: &ThreadId, run_id: &RunId);
}

/// What waits to act on a thread and gives up when the thread is stopped
/// (`stopWorkspaceRetries`). The engine tells it of every `thread.stop` it
/// accepts, whoever sent it, while it still holds the thread's lock: so what
/// takes that lock and then looks cannot miss a Stop. Always `wants`.
/// `talia-web`, for the retries of a preparation.
pub trait StopListener: Send + Sync {
    fn stopped(&self, thread_id: &ThreadId);
}

/// Brings back the worktree of a thread whose folder is gone, say after a cleanup
/// (`restoreMissingWorktree.ts`). Always `wants`: without it such a thread cannot
/// go on. `talia-vcs`.
#[async_trait]
pub trait WorktreeRestore: Send + Sync {
    /// The thread's worktree when it is gone or holds only leftovers
    /// (`findRemovedWorktree`).
    async fn removed(&self, thread: &Thread) -> Option<String>;
    /// Checks the thread's branch out again where it was, if that is gone and in
    /// a folder for worktrees. The message of an error is for the user.
    async fn restore(&self, thread: &Thread) -> Result<(), Cause>;
    /// The same for a caller that has the folder already ([`FolderLeases`]), for
    /// whom `restore` would wait for ever.
    async fn restore_held(&self, thread: &Thread, _lease: Arc<FolderLease>) -> Result<(), Cause> {
        self.restore(thread).await
    }
    /// Why nothing may work in `folder`, for the user: git did not finish the
    /// worktree that it is in. `None` when there is nothing to refuse.
    async fn unfinished(&self, _folder: &Path) -> Option<String> {
        None
    }
    /// What an undo finds instead of the thread's worktree, when it needs one and
    /// this server would have made it.
    async fn missing_for_undo(
        &self,
        _thread: &Thread,
        _restores_files: bool,
    ) -> Option<MissingWorktree> {
        None
    }
    /// Checks the thread's branch out again for an undo that has the folder. A
    /// folder that is still there is moved aside and given back.
    async fn make_again_for_undo(
        &self,
        _thread: &Thread,
        _missing: MissingWorktree,
        _lease: Option<Arc<FolderLease>>,
        _attempt: UndoAttempt,
    ) -> Result<Option<Box<dyn ReplacedFolder>>, Cause> {
        Ok(None)
    }
    /// Folders with files that undos of this thread moved out of the way and that
    /// did not go back, for the message to the person: from then on no undo deletes
    /// what is in the `most` it names. Once the last [`ReplacedFolder`] is dropped
    /// and done. With `only_new` without those that the message of another request
    /// has named, else these come last.
    async fn kept_by_undos(
        &self,
        _thread: &Thread,
        _request_id: &CommandId,
        _only_new: bool,
        _most: usize,
    ) -> KeptByUndos {
        KeptByUndos::default()
    }
    /// Whether [`Self::set_up`] has something to do.
    async fn needs_set_up(&self, _thread: &Thread) -> bool {
        false
    }
    /// Runs the project's setup script in a restored worktree, again when it
    /// failed before. False when nothing had to be done. The message of an error
    /// is for the user. It opens a terminal there, so the caller must not have
    /// the folder.
    async fn set_up(&self, thread: &Thread) -> Result<bool, Cause>;
    /// The folder to scan for what `cwd` offers: the project's own for a
    /// worktree of a thread that is gone (`workspaceScanDirectory`).
    async fn scan_directory(&self, cwd: &str) -> String {
        cwd.to_owned()
    }
}

/// See [`WorktreeRestore::missing_for_undo`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissingWorktree {
    Gone,
    /// A folder without its checkout, as a failed removal leaves it. It can have
    /// files of the user's.
    Leftover,
    /// The worktree is there, but an undo that was cut off, as by the end of the
    /// server, left files of the folder before it set aside.
    SetAside,
    /// The thread works in the folder of a task: what is gone of its checkouts is
    /// made again, and what is there stays. That can be all of it.
    OfTask {
        is_own_gone: bool,
    },
}

impl MissingWorktree {
    /// Whether the thread's own checkout is made anew, without what an earlier
    /// attempt of the undo did in it.
    pub fn is_own_made_again(self) -> bool {
        match self {
            Self::Gone | Self::Leftover => true,
            Self::SetAside => false,
            Self::OfTask { is_own_gone } => is_own_gone,
        }
    }
}

/// See [`WorktreeRestore::kept_by_undos`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeptByUndos {
    pub named: Vec<String>,
    /// How many there are besides. An undo can still take these up.
    pub more: usize,
}

/// Which attempt of an undo wants a worktree again.
#[derive(Clone, Debug)]
pub struct UndoAttempt {
    /// All attempts of one undo have the same.
    pub request_id: CommandId,
    /// If this one fails the next goes on with the checkout that it made.
    pub will_retry: bool,
}

/// The folder that was in the way of a new checkout. Dropped before
/// [`Self::merge`] it goes back in the place of that, unless another undo made the
/// checkout, or it has more than git's files and there is another attempt, which
/// takes it; dropped after it, the rest stays aside, the log says where, and
/// the next undo that puts files back takes it up. So an undo that fails, is
/// stopped or dies with the server loses nothing.
#[async_trait]
pub trait ReplacedFolder: Send {
    /// Moves into the new checkout what that does not have, such as ignored
    /// files. What is left are other contents of files that it has.
    async fn merge(&mut self);
    /// Removes what is left, once the undo has put the files back. Not another
    /// version of a file that git ignores: no checkpoint has it.
    async fn discard(self: Box<Self>);
}

/// Keeps those who use a folder apart (`workspaceLease.ts`): what one of them
/// writes must not be lost to another who puts files back, switches the branch
/// or removes the folder. Every method waits until the folder is free; to stop
/// waiting, drop the call. Always `wants`: without it nothing else changes
/// folders. `talia-vcs`.
#[async_trait]
pub trait FolderLeases: Send + Sync {
    /// For an undo, from before the agent forgets its turns to the last file
    /// (`withWorkspaceLease`): the folder is not removed or used meanwhile. When
    /// it `restores_files`, also no turn starts in a folder above or below it
    /// (`withCheckpointRestoreReservation`). In the folder of a task the same goes
    /// for its other repositories.
    async fn undo(&self, worktree: &str, restores_files: bool) -> FolderLease;
    /// For the start of a turn, until its run is shown as running
    /// (`withTurnStartReservation`, `withTurnStartLeases`). No branch switch, pull
    /// or commit meanwhile, no terminal opens and nobody removes the folder.
    /// Without a worktree the thread works in its project's folder and in those
    /// the project lists, as they are once this returns. When they cannot be read
    /// nothing is kept free, so the turn must not start.
    async fn start_turn(
        &self,
        project_id: &ProjectId,
        worktree: Option<&str>,
    ) -> Result<FolderLease, Cause>;
    /// For opening a terminal in the folder, until its shell runs
    /// (`withTerminalLease`).
    async fn open_terminal(&self, folder: &str) -> FolderLease;
}

/// Gives the folder back when dropped.
#[must_use]
pub struct FolderLease(Box<dyn std::any::Any + Send + Sync>);

impl FolderLease {
    /// `held` ends the lease when it is dropped.
    pub fn new(held: impl Send + Sync + 'static) -> Self {
        Self(Box::new(held))
    }
}

impl std::fmt::Debug for FolderLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FolderLease")
            .field(&self.0.type_id())
            .finish()
    }
}

/// Who has something to do with a folder that the server made for itself and
/// wants to delete. Always `wants`: without it the folder stays. `talia-vcs`.
#[async_trait]
pub trait FolderInUse: Send + Sync {
    /// Why the folder stays: a project or a thread has it or one inside it, a
    /// program works in it, it has a repository of its own or another disk in
    /// it, or one of these cannot be told. `None` only when all was looked at.
    async fn reason_to_keep(&self, folder: &Path) -> Option<String>;
}

/// Removes worktrees that nobody needs any more (the git part of
/// `storageCleanup.ts`). Which are due is the caller's to say; whether one can
/// go without losing anything is checked here, and more strictly than upstream.
/// Always `wants`: without it no worktree is cleaned up. `talia-vcs`.
#[async_trait]
pub trait WorktreeCleanup: Send + Sync {
    /// Whether the folder is there and cleanup may look at it at all.
    async fn place(&self, worktree: &str) -> WorktreePlace;
    /// Removes the worktree or says why it stays. Goes on when dropped.
    async fn remove(&self, worktree: UnneededWorktree) -> WorktreeRemoval;
    /// Finishes removals that ended half-way in an earlier sweep.
    async fn finish(&self, dry_run: bool) -> Result<Vec<FinishedRemoval>, Cause>;
    /// The folders among this server's worktrees that no thread has, not even a
    /// deleted one. They are only reported.
    async fn unused(&self) -> Result<Vec<UnusedFolder>, Cause>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreePlace {
    Missing,
    /// Why cleanup never removes it, whatever the settings say.
    OffLimits(String),
    /// Its real path, the same for every name of the folder.
    Ours(PathBuf),
    /// The same for the folder of a thread without a project, which no git knows.
    Scratch(PathBuf),
    /// In the folder of a task in several repositories, which goes as a whole:
    /// whoever uses any part of it keeps it.
    Task {
        root: PathBuf,
        /// The thread's own place in it, which may be gone.
        worktree: PathBuf,
    },
}

/// Asked again right before the removal; an answer is why the worktree stays.
pub type KeptSince = Arc<dyn Fn() -> BoxFuture<'static, Option<String>> + Send + Sync>;

#[derive(Clone)]
pub struct UnneededWorktree {
    pub path: String,
    /// The project's folder, whose repository the worktree belongs to.
    pub project_root: String,
    /// The branch the threads are on. The worktree stays on any other. Empty for
    /// [`WorktreePlace::Scratch`].
    pub branch: String,
    /// The threads that may have this worktree. It stays if another one does.
    pub threads: Vec<ThreadId>,
    /// Files that git ignores keep it (`any-local-files`).
    pub keep_ignored_files: bool,
    /// `None` when it is due whatever its commits are.
    pub only_if: Option<ShippedRule>,
    /// For a subagent's thread that is settled: the branches of the threads it
    /// works for, nearest first. Its work also ships through theirs.
    pub finished_for: Option<Vec<String>>,
    /// The same for all of one sweep: what is asked of a remote is asked once in
    /// each.
    pub sweep: u64,
    /// Everything is looked at and nothing removed.
    pub dry_run: bool,
    /// What the report says of it, for a later [`FinishedRemoval`].
    pub entry: serde_json::Value,
    pub kept_since: KeptSince,
}

/// Which commits make a worktree due that is not due by age.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShippedRule {
    /// Its pull request was merged with them.
    pub merged: bool,
    /// The default branch has them all.
    pub unchanged: bool,
}

/// Reasons are for the user, without a capital or a full stop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorktreeRemoval {
    Missing,
    /// `only_if` does not hold, with the reason if it could not be checked.
    NotShipped(Option<String>),
    Kept(String),
    Failed(String),
    Removed {
        bytes: Option<u64>,
        /// Which of `only_if` held.
        shipped: Option<String>,
    },
    /// What a dry run says of one that would be removed.
    WouldRemove {
        shipped: Option<String>,
    },
    /// Of a task in several repositories. In a dry run `removed` would go.
    Checkouts {
        removed: Vec<RemovedCheckout>,
        /// The path and why it stays.
        kept: Vec<(String, String)>,
        shipped: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedCheckout {
    pub path: String,
    pub bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finishing {
    /// In a dry run, it would be.
    Removed,
    Kept,
    Failed,
}

/// What became of a removal that had ended half-way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishedRemoval {
    /// [`UnneededWorktree::entry`] of then.
    pub entry: serde_json::Value,
    pub outcome: Finishing,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnusedFolder {
    pub path: String,
    pub reason: String,
    pub bytes: Option<u64>,
}

/// Makes the worktrees of launched threads and shows clients how far each is
/// (the git part of `ThreadLaunchService.ts`, and `WorktreeSetupTracker.ts`).
/// Always `wants`: without it such a launch is refused. `talia-vcs`.
#[async_trait]
pub trait WorktreeLaunches: Send + Sync {
    /// True only when the project's folder is known not to be a git repository
    /// (`isNonGitProject`).
    async fn is_plain_folder(&self, project_id: &ProjectId) -> bool;
    /// Whether a worktree of the project is a task folder with repositories of
    /// its own (`taskFolders.plan`), which a plain folder can have too.
    async fn has_task_folder(&self, _project_id: &ProjectId) -> bool {
        false
    }
    /// Refuses a base or a branch that cannot work before the thread exists
    /// (`checkWorktreeBase`).
    async fn check(
        &self,
        project_id: &ProjectId,
        wanted: &WantedWorktree,
    ) -> Result<(), WorktreeRefusal>;
    /// The repositories that the worktree of a delegated task names, for a parent
    /// in `worktree` or else in the project's folder; `None` leaves them to the
    /// launch (`childWorktreeRepositories`). Refused when the worktree would hold
    /// none of them, in words for the agent that delegates.
    async fn child_repositories(
        &self,
        _project_id: &ProjectId,
        _worktree: Option<&str>,
    ) -> Result<Option<Vec<String>>, WorktreeRefusal> {
        Ok(None)
    }
    /// The base of a worktree for a task that a thread of the project delegates:
    /// what the parent has checked out, in `worktree` or else in the project's
    /// folder. It is `branch`, the parent's, while that points there, else the
    /// commit (`delegateTask`, `OrchestratorMcpService.ts:3406-3490`). The refusal
    /// is written for the agent that delegates.
    async fn base_of_child(
        &self,
        project_id: &ProjectId,
        worktree: Option<&str>,
        branch: Option<&str>,
    ) -> Result<String, WorktreeRefusal>;
    /// Messages to the thread wait until the hold drops (`holdWorkspace`).
    fn hold(&self, thread_id: &ThreadId) -> WorkspaceHold;
    /// Remembers why the thread has no worktree (`failWorkspace`).
    fn fail(&self, thread_id: &ThreadId, detail: &str);
    /// Starts to track one attempt. A client's `worktreeSetup.cancel` cancels it
    /// and is answered once the attempt is dropped.
    fn begin(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
        wanted: WantedWorktree,
    ) -> Arc<dyn WorktreeAttempt>;
    /// Starts the project's setup script for a launch into a worktree that is
    /// there already, and waits for nothing. `asked_by` as in
    /// [`WantedWorktree`].
    async fn run_setup_script(
        &self,
        thread_id: &ThreadId,
        project_id: &ProjectId,
        worktree_path: &str,
        asked_by: Option<ThreadId>,
    ) -> Result<(), Cause>;
    /// Gives the branch of a worktree another name, with a suffix when that is
    /// taken, and returns the name it got.
    async fn rename_branch(
        &self,
        worktree_path: &str,
        branch: &str,
        wanted: &str,
    ) -> Result<String, Cause>;

    /// The other checkouts whose branch [`Self::rename_branch`] renames with
    /// this worktree's: the repositories of the task folder it is the folder
    /// of. Threads work in them too.
    async fn checkouts_renamed_with(&self, _worktree_path: &str) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WantedWorktree {
    pub base_ref: String,
    /// `None` for a temporary name.
    pub branch: Option<String>,
    pub start_from_origin: bool,
    /// The repositories to check out beside the project's; `None` takes the
    /// default ones.
    pub repositories: Option<Vec<String>>,
    /// The chosen ones were picked for an agent that could not name them, so a
    /// found one that fails is left out.
    pub discovered_optional: bool,
    /// The default repositories are all of them, past the usual number: a
    /// scheduled run has nobody to choose.
    pub uncapped: bool,
    /// When the launch began to look for the base the client did not name.
    pub project_check_started_at: Option<Timestamp>,
    /// The thread of the agent that asked for it, if one did. The project's own
    /// commands run for it only in full access.
    pub asked_by: Option<ThreadId>,
    /// The worktree that a preparation which then failed had made. It is set up
    /// again: nothing is checked out, and it is never removed.
    pub reused: Option<MadeWorktree>,
}

/// A launch that cannot get its worktree. The message is shown to the user.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{message}")]
pub struct WorktreeRefusal {
    /// Upstream's `_tag`.
    pub name: &'static str,
    pub message: String,
    /// As `Schema.Defect` writes it.
    pub cause: Option<serde_json::Value>,
}

/// Ends the hold when dropped.
#[must_use]
pub struct WorkspaceHold(pub Option<Box<dyn FnOnce() + Send + Sync>>);

impl Drop for WorkspaceHold {
    fn drop(&mut self) {
        if let Some(end) = self.0.take() {
            end();
        }
    }
}

/// One worktree on its way. Dropping the future of [`WorktreeAttempt::create`]
/// would leave git's leftovers behind; cancel the attempt instead.
#[async_trait]
pub trait WorktreeAttempt: Send + Sync {
    fn cancel(&self);
    fn is_cancelled(&self) -> bool;
    /// Waits for a cancel.
    async fn cancelled(&self);
    /// The branch got this name, which [`WorktreeAttempt::discard`] must know.
    fn branch_renamed(&self, branch: &str);
    /// Fetches the base and checks out the new branch. Fails soon after a
    /// cancel.
    async fn create(&self) -> Result<MadeWorktree, Cause>;
    /// Types the project's setup script into a terminal and waits for it, unless
    /// it is one that runs beside the agent. Fails when it does, and soon after a
    /// cancel, which ends the script.
    async fn run_setup_script(&self) -> Result<(), Cause>;
    /// The turn is about to start; a client can no longer cancel
    /// (`markUncancellable`).
    fn starting_agent(&self);
    fn agent_started(&self);
    /// Waits for a script that runs beside the agent. How it ended is shown to
    /// clients and changes nothing else.
    async fn setup_script_ended(&self);
    async fn finish(&self, end: WorktreeEnd<'_>);
    /// Removes the worktree and its branch, unless another thread works there.
    /// True when they are gone.
    async fn discard(&self) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeWorktree {
    pub path: String,
    pub branch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeEnd<'a> {
    Done,
    Cancelled,
    Failed(&'a str),
}

/// What a delegated task may have missed ([`DelegationHooks::recover`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissedEnd<'a> {
    /// This run ended.
    Run(&'a RunId),
    /// A restart cut this run off, and it was carried on or will not be.
    Continuation(&'a RunId),
}

/// Delegated tasks as the rest of the server sees them. Always `wants`.
/// `talia-cmd-delegation`.
#[async_trait]
pub trait DelegationHooks: Send + Sync {
    /// A run of a child thread ended: complete the parent's task and wake it.
    /// The caller holds no thread lock; this takes the parent's.
    async fn child_run_ended(&self, child: &ThreadId, run: &Run) -> Result<(), DispatchError>;
    /// Whether the event may have settled work that kept a child's task open: a
    /// subagent that ended, or a task that left an agent process's roster. Asked
    /// of every such event once, in order.
    fn settles_child_work(&self, _event: &StoredEvent) -> bool {
        false
    }
    /// Tells the parent of `child` where the child stands now. The caller holds
    /// no thread lock. It is whoever reacts to the ends of the child's runs, and
    /// after them: an end that is tried again or leaves a message to read is
    /// dealt with before the task gets a result.
    async fn child_work_settled(&self, _child: &ThreadId) -> Result<(), DispatchError> {
        Ok(())
    }
    /// Any run ended, seen before the queue moves on. When it was the wake of
    /// delegated tasks, they are delivered or wait for the next one
    /// (`finalizeDelegatedCompletionDelivery`, `Orchestrator.ts:18335`). The caller
    /// holds no thread lock; this takes the run's.
    async fn run_ended(&self, _run: &Run) -> Result<(), DispatchError> {
        Ok(())
    }
    /// Part of the decision that stops or archives `cx.lock()`'s thread.
    async fn parent_stopped(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
    ) -> Result<(), DispatchError>;
    /// Part of the decision that deletes the queued wake for `run`'s tasks,
    /// which carried `carried`: an answer one of them shares with another task of
    /// a linked environment moves on to that one. Returns the tasks of `run`
    /// that wait for an answer now.
    async fn wake_deleted(
        &self,
        _cx: &mut Decide<'_>,
        _run: &RunId,
        _tasks: &[Subagent],
        _carried: &[NodeId],
    ) -> Result<Vec<NodeId>, DispatchError> {
        Ok(Vec::new())
    }
    /// Part of the decision that sends `message` to `cx.lock()`'s thread, after
    /// its events. When it gives a delegated child new work after its result, the
    /// parent gets a task for it (`recordSubagentFollowup`,
    /// `Orchestrator.ts:11858`). The parent's lock is held too.
    async fn message_sent(
        &self,
        _cx: &mut Decide<'_>,
        _command: &Command,
        _message: &OrchestrationV2CommandMessageDispatch,
    ) -> Result<(), DispatchError> {
        Ok(())
    }
    /// Part of the decision that gives a running turn another input, so that its
    /// end says nothing of the message it began with. When that was the wake of
    /// delegated tasks they are delivered, and the next wake is made
    /// (`acceptDelegatedCompletionDelivery`, `Orchestrator.ts:2573`).
    async fn wake_landed(
        &self,
        _cx: &mut Decide<'_>,
        _command: &Command,
        _message_id: &MessageId,
    ) -> Result<(), DispatchError> {
        Ok(())
    }
    /// Makes up for an end that no reaction saw, or whose reaction failed: a wake
    /// this run answered is settled, and the parent gets the thread's result if it
    /// has none (`recoverDelegatedTask`, `Orchestrator.ts:20474`). The caller holds
    /// no thread lock, and tries again after an error.
    async fn recover(
        &self,
        _thread_id: &ThreadId,
        _missed: MissedEnd<'_>,
    ) -> Result<(), DispatchError> {
        Ok(())
    }
    /// Offers completions that wait for delivery to the parent `lock` holds
    /// (`offerDelegatedCompletionDeliveries`, `Orchestrator.ts:2539`). The engine
    /// calls it after commands that can free one.
    async fn offer_deliveries(&self, _lock: &ThreadGuard) -> Result<(), DispatchError> {
        Ok(())
    }
}

/// Checkpoint scopes and baselines in git. `talia-checkpoints`.
#[async_trait]
pub trait CheckpointScopes: Send + Sync {
    async fn prepare_root_run_scope(&self, input: RootScopeInput)
    -> Result<CheckpointScope, Cause>;
    /// Snapshots the folder before a run changes it.
    async fn capture_baseline(&self, input: BaselineInput) -> Result<(), Cause>;
    /// Makes the next snapshot of a project's folder faster, for a person who
    /// is typing into it (`prepareProjectCheckpoint`). Nothing to wait for:
    /// a snapshot never waits for this, and it fails quietly.
    async fn prepare_project_checkpoint(&self, _cwd: &str) {}
    /// Ends what git still does for later snapshots in the folder and below it,
    /// which would stand in the way of its removal. Returns when it has ended.
    async fn leave_folder(&self, _folder: &std::path::Path) {}
}

#[derive(Clone, Debug)]
pub struct RootScopeInput {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub root_node_id: NodeId,
    pub provider_thread_id: ProviderThreadId,
    pub cwd: String,
    pub created_at: Timestamp,
}

#[derive(Clone, Debug)]
pub struct BaselineInput {
    pub scope: CheckpointScope,
    pub ordinal_within_scope: u64,
    /// An earlier checkpoint that still holds this baseline.
    pub source_ordinal_within_scope: Option<u64>,
    pub project_id: ProjectId,
    pub worktree_path: Option<String>,
}

/// Prepares a stored run and hands it to the agent
/// (`ProviderTurnStartService.ts:440-457`). `talia-turn-start`.
#[async_trait]
pub trait TurnStarter: Send + Sync {
    /// Returns once the agent accepted the turn. Without another attempt
    /// (`will_retry` false) a failure is also recorded on the run.
    async fn start(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        will_retry: bool,
    ) -> Result<(), EffectError>;
    async fn fail_starting_run(&self, run: StartingRun) -> Result<(), EffectError>;
}

#[derive(Clone, Debug)]
pub struct StartingRun {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub attempt_id: RunAttemptId,
    pub root_node_id: NodeId,
    pub message: Option<String>,
}

/// Follows one turn from the prompt to the run's final events
/// (`RunExecutionService.ts:703-778`). `talia-run`.
#[async_trait]
pub trait RunExecutor: Send + Sync {
    /// Returns when the agent accepted the prompt. The rest of the turn runs in
    /// a task the executor owns.
    async fn start_root_run(&self, run: RootRun) -> Result<(), RunError>;
    /// Starts the baseline while the session is still opening.
    fn fork_baseline(&self, input: BaselineInput) -> BoxFuture<'static, ()>;
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum RunError {
    #[error(transparent)]
    Adapter(#[from] AdapterError),
    #[error("Failed to start the run.")]
    Failed {
        #[source]
        cause: Cause,
    },
}

pub struct RootRun {
    pub command_id: CommandId,
    pub app_thread: Thread,
    pub provider_session_id: ProviderSessionId,
    pub session: Arc<dyn SessionRuntime>,
    pub run: Run,
    pub root_node: Node,
    pub checkpoint_scope: CheckpointScope,
    pub provider_thread: ProviderThread,
    pub attempt: RunAttempt,
    /// From [`RunExecutor::fork_baseline`]; without it the run captures one.
    pub baseline: Option<BoxFuture<'static, ()>>,
    pub provider_turn_ordinal: u64,
    pub native_thread_has_turns: Option<bool>,
    pub resume: bool,
    pub related_thread_ids: Vec<ThreadId>,
    pub related_provider_thread_ids: Vec<ProviderThreadId>,
    pub message: TurnMessage,
    pub inline_context_length: Option<usize>,
    pub model_selection: ModelSelection,
    pub runtime_policy: RuntimePolicy,
    pub controls: Arc<dyn RunControls>,
}

/// Questions a running turn asks about stored state that may have changed since
/// it started (`makeRunControls`, `ProviderTurnStartService.ts:511-610`, and the
/// `load*` callbacks of `RunExecutionService.ts:703-764`). `talia-turn-start`
/// implements it for each run.
#[async_trait]
pub trait RunControls: Send + Sync {
    async fn should_start_turn(&self) -> Result<bool, Cause>;
    async fn should_finalize(&self) -> Result<bool, Cause>;
    async fn has_unpaired_interrupt_request(&self) -> bool;
    async fn interrupt_reason(&self) -> Option<String>;
    async fn latest_provider_turn_ordinal(&self) -> Result<u64, Cause>;
    async fn workspace_moved(&self) -> bool {
        false
    }
    async fn dropped_inline_handoffs(&self) -> Vec<ContextHandoff> {
        Vec::new()
    }
    /// Commands of earlier runs that still run in this native session, with
    /// the run each belongs to (`loadInheritedBackgroundTurnItems`).
    async fn inherited_background_items(&self) -> Result<Vec<(TurnItemId, RunId)>, Cause> {
        Ok(Vec::new())
    }
    /// Unfinished nodes, items and subagents of a thread, as stored now.
    async fn unsettled_work(
        &self,
        _thread_id: &ThreadId,
        _node_ids: &[NodeId],
    ) -> Result<Option<ThreadRecords>, Cause> {
        Ok(None)
    }
    /// Called when the prompt could not be sent. When the agent no longer has
    /// the native session, this moves the turn to a new one, *sends the prompt
    /// to it* and returns its provider thread; the caller must not start the
    /// turn again. `None` when it did nothing: then the turn failed.
    async fn recover_lost_session(
        &self,
        _turn: &StartTurn,
        _error: &AdapterError,
    ) -> Result<Option<ProviderThread>, AdapterError> {
        Ok(None)
    }
}

/// Which busy turns a caller of [`Sessions::release_unless_busy`] already ended
/// itself.
#[derive(Clone, Debug)]
pub struct OwnTurns {
    pub provider_thread_ids: Vec<ProviderThreadId>,
    pub through_run_ordinal: i64,
}

/// Asked right before the session is removed; true keeps it.
pub type KeepIf = Arc<dyn Fn() -> BoxFuture<'static, bool> + Send + Sync>;

/// The live agent processes (`ProviderSessionManager.ts:264-358`).
/// `talia-sessions`.
#[async_trait]
pub trait Sessions: Send + Sync {
    /// Returns the live session of that id, or opens it.
    async fn open(&self, input: OpenSession) -> Result<Arc<dyn SessionRuntime>, SessionError>;
    async fn get(&self, id: &ProviderSessionId) -> Option<Arc<dyn SessionRuntime>>;
    async fn release(
        &self,
        id: &ProviderSessionId,
        reason: ReleaseReason,
        detail: Option<String>,
    ) -> Result<(), SessionError>;
    /// Takes one thread off a session; the process ends when it was the last.
    async fn detach(
        &self,
        id: &ProviderSessionId,
        thread_id: &ThreadId,
        detail: Option<String>,
    ) -> Result<(), SessionError>;
    /// Whether the session is there. Unlike [`Sessions::get`] this is no use of
    /// it.
    async fn is_live(&self, _id: &ProviderSessionId) -> bool {
        false
    }
    /// For a start of an instance's program that opens no session: waits while
    /// it is held, then counts it as in use until the guard drops.
    async fn enter_instance(&self, _: &ProviderInstanceId) -> Box<dyn std::any::Any + Send + Sync> {
        Box::new(())
    }
    /// Until the guard drops, no session of these instances starts a process:
    /// their program is being replaced. Who asks meanwhile waits, as does who
    /// wants a session of Codex that is there, which an update ends.
    fn hold_instances(
        &self,
        _instances: &[ProviderInstanceId],
    ) -> Box<dyn std::any::Any + Send + Sync> {
        Box::new(())
    }
    /// Releases the sessions of these instances that no turn runs on.
    async fn release_idle(&self, _instances: &[ProviderInstanceId]) {}
    /// Looks again at what each agent was started with and deals with those
    /// whose instance has other settings by now. A change of the settings does
    /// this by itself; a rotated secret is none, so whoever reads it says so.
    async fn release_reconfigured(&self) {}
    /// Whether an update of these instances' program has to wait: one of them is
    /// being started or asked for a text, or works with an agent that reads the
    /// program's files while it runs.
    async fn at_work(&self, _instances: &[ProviderInstanceId]) -> bool {
        false
    }
    /// The other threads whose agent is the same process; none when it serves
    /// one thread at a time.
    async fn threads_sharing(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
    ) -> Vec<ThreadId> {
        Vec::new()
    }
    /// Releases the session of an agent that no longer answers and kills its
    /// processes, unless another turn than the caller's own is using it or
    /// `keep_if` says so. True when it was released. The release goes on
    /// when the caller stops waiting.
    async fn release_unless_busy(
        &self,
        id: &ProviderSessionId,
        _reason: ReleaseReason,
        _detail: Option<String>,
        _own: OwnTurns,
        _keep_if: Option<KeepIf>,
    ) -> Result<bool, SessionError> {
        Err(SessionError::Failed {
            action: "release",
            id: id.clone(),
            cause: None,
        })
    }
    /// [`Sessions::detach`] for a thread that another session is about to take
    /// over (`handoffProviderThread`): fails unless this one has let go of the
    /// native thread, because two agents must not write to it.
    async fn detach_for_handoff(
        &self,
        id: &ProviderSessionId,
        _thread_id: &ThreadId,
        _detail: Option<String>,
        _provider_thread: &ProviderThread,
    ) -> Result<(), SessionError> {
        Err(SessionError::Failed {
            action: "release",
            id: id.clone(),
            cause: None,
        })
    }
    /// The session must load this native thread again before its next turn, not
    /// assume that it still has it (`forgetLoadedProviderThread`). Does nothing
    /// when the session has loaded another one for the thread since.
    async fn forget_loaded_thread(
        &self,
        _id: &ProviderSessionId,
        _thread_id: &ThreadId,
        _provider_thread: &ProviderThread,
    ) {
    }
    /// Keeps the session from being released as idle until the guard drops.
    async fn hold_for_turn(
        &self,
        id: &ProviderSessionId,
        provider_thread_id: &ProviderThreadId,
        run_ordinal: u64,
    ) -> TurnHold;
    /// The adapter events of one run's turn, from now on. Called before the
    /// prompt is sent, so nothing is missed.
    ///
    /// On a session of several threads the stream also carries events of other
    /// turns; the run picks its own. When the server shuts down the stream does
    /// not end, it goes silent, so that the run stays as it is for the next
    /// start's recovery.
    async fn turn_events(
        &self,
        id: &ProviderSessionId,
        provider_thread_ids: &[ProviderThreadId],
    ) -> Result<talia_provider::AdapterEvents, SessionError>;
    async fn shutdown(&self);
}

/// Stores an adapter event that belongs to the session and not to a turn, such
/// as a question asked before any run listens
/// (`ProviderEventIngestor.ingestNormalized`). `talia-run`; `talia-sessions`
/// calls it.
#[async_trait]
pub trait SessionEventStore: Send + Sync {
    async fn store(
        &self,
        session: &ProviderSession,
        thread_id: &ThreadId,
        event: talia_provider::AdapterEvent,
    ) -> Result<(), Cause>;
}

/// Where the live output of a session's commands goes (`CommandOutputHub`).
/// Nothing of it is stored. `talia-thread-stream`; without it the output is
/// dropped.
pub trait CommandOutput: Send + Sync {
    fn append(&self, thread_id: &ThreadId, item_id: &TurnItemId, chunk: &str, replace: bool);
    /// The command is over.
    fn finish(&self, thread_id: &ThreadId, item_id: &TurnItemId);
}

/// Signs agents in to the server's own MCP endpoint. `talia-mcp`. Without it
/// agents get no tools of this server.
#[async_trait]
pub trait McpCredentials: Send + Sync {
    /// Gives the thread's agent a credential before its session opens or takes
    /// the thread over; one that still fits is kept (`prepareMcpSession`). The
    /// adapter finds it in [`talia_provider::McpSessions`].
    async fn prepare(&self, thread_id: &ThreadId, instance: &ProviderInstanceId) -> McpLease;
    /// The thread's agent works, so its credential stays valid
    /// (`touchActiveMcpThread`).
    fn touch(&self, thread_id: &ThreadId);
    /// Ends every credential of the thread (`clearMcpSession`,
    /// `ProviderSessionManager.ts:972`).
    async fn revoke_thread(&self, thread_id: &ThreadId);
}

/// Keeps a credential valid. It is revoked when its last lease is dropped.
pub struct McpLease(
    /// What dropping the lease runs.
    pub Option<Box<dyn FnOnce() + Send + Sync>>,
    /// What [`McpLease::end_routes`] runs.
    pub Option<Box<dyn Fn() + Send + Sync>>,
);

impl McpLease {
    /// The thread left the session that holds this lease: the routes its
    /// credential holds through this server's gateway end, unless another
    /// lease holds the credential too (`revokeDetached`,
    /// `ProviderSessionManager.ts:4186`). The credential itself stays.
    pub fn end_routes(&self) {
        if let Some(end) = &self.1 {
            end();
        }
    }
}

impl Drop for McpLease {
    fn drop(&mut self) {
        if let Some(end) = self.0.take() {
            end();
        }
    }
}

/// The agent that calls one of the server's own tools: the thread of an
/// `McpInvocationScope`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentCaller {
    pub thread_id: ThreadId,
    pub instance_id: ProviderInstanceId,
    /// `requestNamespace`: ids made from a key of the agent start with it, so
    /// that a repeated call finds what the first one did.
    pub request_namespace: String,
    /// Its credential allows orchestration.
    pub may_orchestrate: bool,
    /// The environment this server is.
    pub environment_id: String,
}

/// One thread that `create_threads` is asked to make.
#[derive(Clone, Debug)]
pub struct CreatedThread<'a> {
    /// The thread that asks.
    pub parent: &'a Thread,
    /// The command that creates it; a receipt of it makes the call a retry.
    pub command_id: &'a CommandId,
    pub thread_id: &'a ThreadId,
    /// The request's `target`, as the call sent it.
    pub target: Option<serde_json::Value>,
    /// `None` inherits the parent's.
    pub runtime_mode: Option<RuntimeMode>,
    pub interaction_mode: Option<ProviderInteractionMode>,
}

/// What a thread of [`CreatedThread`] runs with, never more than its parent.
#[derive(Clone, Debug)]
pub struct CreatedThreadTarget {
    pub selection: ModelSelection,
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
    /// The command had a receipt: the call only asks for its answer again.
    pub is_retry: bool,
}

/// `OrchestratorMcpFailure`: why a tool refused, in words for the agent.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct AgentToolFailure {
    /// One of upstream's, such as `task_not_found`.
    pub code: &'static str,
    pub message: String,
}

/// How far the work that followed from a run is (`delegatedWorkResult`).
#[derive(Clone, Debug, Default)]
pub struct DelegatedWork {
    /// The run whose reply answers once all of it has settled, and `None`
    /// while some is open.
    pub result: Option<Run>,
    /// The runs that belong to it.
    pub runs: Vec<Run>,
}

/// The tasks an agent hands to others (`delegateTask`, `taskStatus` and
/// `cancelTask` of `OrchestratorMcpService.ts`). Always `wants`: without it
/// agents are not offered these tools. `talia-mcp` calls it.
///
/// The arguments fit the tool's input schema, without the ones that were
/// `null`. `talia-mcp` has checked that the caller's agent still works
/// (`actsAsCaller`). The result has the fields of the tool's output schema, in
/// any order. A call is dropped when the agent gives up on it.
#[async_trait]
pub trait DelegatedTasks: Send + Sync {
    /// The work `run` led to and the run whose reply answers for it.
    /// `anchor` is set for a wait that named a run: later messages then start
    /// work of their own.
    async fn work_result(
        &self,
        _thread_id: &ThreadId,
        _run: &Run,
        _anchor: Option<&Run>,
    ) -> Result<DelegatedWork, Cause> {
        Err(crate::cause("delegated work cannot be followed here"))
    }

    /// `delegate_task`. With `mode: "wait"` it takes as long as upstream waits.
    async fn delegate(
        &self,
        caller: &AgentCaller,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, AgentToolFailure>;
    /// `task_status`. It also takes the result as read.
    async fn status(
        &self,
        caller: &AgentCaller,
        task_id: &NodeId,
    ) -> Result<serde_json::Value, AgentToolFailure>;
    /// `task_cancel`.
    async fn cancel(
        &self,
        caller: &AgentCaller,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, AgentToolFailure>;

    /// Stops what the tasks of `thread_id` started, for an agent that stopped
    /// that thread, under the agent's modes `limit` (`stopDelegatedTasks` under
    /// `DispatchModeLimit`): a helper its user raised above them goes on. The
    /// failure names it.
    async fn stop_delegated_tasks(
        &self,
        thread_id: &ThreadId,
        command_id: CommandId,
        reason: String,
        limit: (RuntimeMode, ProviderInteractionMode),
    ) -> Result<(), AgentToolFailure> {
        let _ = (thread_id, command_id, reason, limit);
        Err(AgentToolFailure {
            code: "orchestration_error",
            message: "The operation could not be completed.".to_owned(),
        })
    }

    /// `orchestrator_capabilities`: the agents and models the thread
    /// `caller` may delegate to, under the modes it holds its own threads to.
    /// A linked environment has no thread here.
    async fn capabilities(
        &self,
        caller: Option<&Thread>,
        runtime_mode: RuntimeMode,
        interaction_mode: ProviderInteractionMode,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, AgentToolFailure> {
        let _ = (caller, runtime_mode, interaction_mode, arguments);
        Err(AgentToolFailure {
            code: "orchestration_error",
            message: "The operation could not be completed.".to_owned(),
        })
    }

    /// The agent, model, options and modes a thread of `create_threads` runs
    /// with (`resolveTarget` and what `createThreads` checks after it).
    async fn created_thread(
        &self,
        request: CreatedThread<'_>,
    ) -> Result<CreatedThreadTarget, AgentToolFailure> {
        let _ = request;
        Err(AgentToolFailure {
            code: "orchestration_error",
            message: "The operation could not be completed.".to_owned(),
        })
    }

    /// The selection a new top-level thread may start with when its caller
    /// names one (`validateLaunchModelSelection`): the model is advertised,
    /// the options are the model's, and no agent mode above the caller's is
    /// picked. `folder` is where that thread will work, whose own provider
    /// config can add models.
    async fn launch_selection(
        &self,
        caller: Option<&Thread>,
        caller_runtime_mode: RuntimeMode,
        requested: ModelSelection,
        folder: Option<&str>,
    ) -> Result<ModelSelection, AgentToolFailure> {
        let _ = (caller, caller_runtime_mode, requested, folder);
        Err(AgentToolFailure {
            code: "orchestration_error",
            message: "The operation could not be completed.".to_owned(),
        })
    }
}

/// A call of one of the server's own tools that is to run in a linked
/// environment (`PeerForwarding`).
#[derive(Clone, Debug)]
pub struct LinkedCall {
    pub environment_id: String,
    pub tool: String,
    /// As the agent gave them, without `environmentId`.
    pub arguments: serde_json::Map<String, serde_json::Value>,
    /// The caller's own modes. The environment there allows no more than these,
    /// and no more than the link.
    pub runtime_mode: RuntimeMode,
    pub interaction_mode: ProviderInteractionMode,
    /// The thread here that calls: an `OrchestrationV2LinkedSender`.
    pub sender: Option<serde_json::Value>,
    /// What keeps the `clientRequestId`s of two callers apart there.
    pub request_namespace: String,
    /// For who follows a task there. `None` for an agent's call, whose read
    /// without a position gets the newest page.
    pub follower: Option<Follower>,
}

/// See [`LinkedCall::follower`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Follower {
    /// Ends a wait there when the open questions are others than these.
    pub question_cursor: Option<String>,
}

/// Work that a link below full access started here uses none of this
/// environment's links (`assertNotLinked`): the other side would see this
/// environment instead of that link, and could not hold the work to it.
pub fn may_use_links(thread: &Thread) -> Result<(), AgentToolFailure> {
    let Some(Some(origin)) = &thread.link_origin else {
        return Ok(());
    };
    let is_full = matches!(
        origin.access,
        Some(Some(talia_contracts::AuthMcpClientAccess::FullAccess))
    );
    if is_full || matches!(origin.adopted, Some(Some(_))) {
        return Ok(());
    }
    Err(AgentToolFailure {
        code: "capability_denied",
        message: format!(
            "This work was started from {} through a linked environment, so it cannot use this environment's links. A link paired with full access is not limited this way.",
            origin.label
        ),
    })
}

/// A link of this environment to another.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedEnvironment {
    pub label: String,
    /// The most that work there may do.
    pub access: talia_contracts::AuthMcpClientAccess,
}

/// The workflows Claude runs in its own session, for `t3_workflow_stop`.
/// `talia-claude`. Always `wants`.
#[async_trait]
pub trait ClaudeWorkflows: Send + Sync {
    /// `stopWorkflow`: tells the session's CLI to stop the workflow.
    async fn stop(&self, thread: &ThreadId, subagent: &NodeId) -> Result<(), WorkflowStopRefusal>;
}

/// Why a workflow was not stopped: upstream's `reason`s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkflowStopRefusal {
    NotRunning,
    Unsupported,
    Unavailable,
    StopFailed,
}

/// The other environments of the user that this one is linked to. Always
/// `wants`: without it agents reach only this one. `talia-peers`.
#[async_trait]
pub trait LinkedEnvironments: Send + Sync {
    /// Runs a tool there. Who may call was checked; what the call may do there
    /// is checked there.
    async fn call(&self, call: LinkedCall) -> Result<serde_json::Value, AgentToolFailure>;

    /// The rows of `t3_environment_links`.
    async fn list(&self) -> Result<Vec<serde_json::Value>, AgentToolFailure>;

    /// The link to an environment, if there is one.
    async fn find(
        &self,
        environment_id: &str,
    ) -> Result<Option<LinkedEnvironment>, AgentToolFailure>;

    /// Whether a wait there for a run tells of that run's answer. An older
    /// environment tells of the thread's latest (`runScopedThreadWait`).
    async fn waits_by_run(&self, environment_id: &str) -> Result<bool, AgentToolFailure>;

    /// Forgets a link. The answer has upstream's fields.
    async fn unlink(&self, environment_id: &str) -> Result<serde_json::Value, AgentToolFailure>;

    /// Sends a file to an address the environment signed
    /// (`t3_attachment_prepare_upload`): the status and what it answered.
    async fn upload(
        &self,
        _environment_id: &str,
        _relative_url: &str,
        _content_type: &str,
        _bytes: Vec<u8>,
    ) -> Result<(u16, String), AgentToolFailure> {
        Err(AgentToolFailure {
            code: "orchestration_error",
            message: "No link sends files here.".to_owned(),
        })
    }

    /// `t3_environment_link`: asks the user to link a machine, in a card of the
    /// calling thread.
    async fn ask_for_link(
        &self,
        caller: &AgentCaller,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, AgentToolFailure>;
}

/// The tasks agents here gave to threads in linked environments
/// (`RemoteDelegation`). Always `wants`: without it no task leaves.
/// `talia-peers`.
#[async_trait]
pub trait RemoteTasks: Send + Sync {
    /// Follows a task that was recorded here until its thread there ends, and
    /// then completes it here. Goes on after a restart.
    fn follow(&self, parent: &ThreadId, task: &NodeId);

    /// Stops a thread there that was launched for a task which could not be
    /// recorded here: nobody would follow it.
    async fn abandon(&self, parent: &ThreadId, child: &OrchestrationV2RemoteTaskChild);

    /// A message to the thread of a finished task is a new task. Answers what
    /// the send answered, with the task's id if it made one.
    async fn follow_up(
        &self,
        thread_id: &ThreadId,
        environment_id: &str,
        arguments: &serde_json::Map<String, serde_json::Value>,
        sent: serde_json::Value,
    ) -> Result<serde_json::Value, AgentToolFailure>;

    /// `task_cancel` of such a task.
    async fn cancel(
        &self,
        caller: &AgentCaller,
        task: &Subagent,
        reason: Option<&str>,
        client_request_id: Option<&str>,
    ) -> Result<serde_json::Value, AgentToolFailure>;

    /// The status of its run there. `None` if nobody there answers.
    async fn run_status(&self, caller: &AgentCaller, task: &Subagent) -> Option<String>;
}

/// Ends the hold when dropped.
pub struct TurnHold(pub Option<Box<dyn FnOnce() + Send + Sync>>);

impl Drop for TurnHold {
    fn drop(&mut self) {
        if let Some(end) = self.0.take() {
            end();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseReason {
    IdleTimeout,
    RuntimeError,
    ManualShutdown,
    ServerShutdown,
}

impl ReleaseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::IdleTimeout => "idle_timeout",
            Self::RuntimeError => "runtime_error",
            Self::ManualShutdown => "manual_shutdown",
            Self::ServerShutdown => "server_shutdown",
        }
    }
}

#[derive(Clone, Debug, thiserror::Error)]
pub enum SessionError {
    /// The adapter's error is the source too, so that a look through the chain
    /// (`curatedCauseMessages`) finds it and what it wraps.
    #[error("{0}")]
    Adapter(#[from] AdapterError),
    /// The thread's folder is gone.
    #[error("{0}")]
    WorkspaceMissing(String),
    #[error("Failed to {action} provider session {id}.")]
    Failed {
        /// `open`, `close` or `release`.
        action: &'static str,
        id: ProviderSessionId,
        #[source]
        cause: Option<Cause>,
    },
}

/// Builds the adapter of one driver from an instance's settings. Each adapter
/// crate puts one into [`DriverList`]; `talia-providers` turns them into the
/// `AdapterCatalog`.
pub trait DriverFactory: Send + Sync {
    fn driver(&self) -> &'static str;
    /// `config` is the instance's entry in the server settings.
    fn adapter(
        &self,
        instance: &ProviderInstanceId,
        config: &serde_json::Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause>;
    /// What the provider list says about an instance. `None`: the driver is
    /// listed as one that does not work here. (Claude's is in `talia-providers`.)
    /// An error says why `config` does not read.
    /// `config` is as for [`Self::adapter`], with `enabled` always set to
    /// whether the instance is on.
    fn status(
        &self,
        _instance: &ProviderInstanceId,
        _config: &serde_json::Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(None)
    }
    /// Who writes titles and commit messages with this driver. `None`: nobody.
    fn text_generator(&self) -> Option<Arc<dyn TextGenerator>> {
        None
    }
}

/// The program that runs an instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningProgram {
    pub path: PathBuf,
    /// It is the server's own download.
    pub downloaded: bool,
}

/// The server's own download of an agent's program, for its one-click update
/// (`AntigravityDriver.ts`, `CodexManagedProvider.ts`). `talia-install`.
/// `driver` says whose: `antigravity` or `codex`.
#[async_trait]
pub trait AgentDownloads: Send + Sync {
    /// The release that is installed and the one an install would bring, the
    /// vendor asked at most hourly and not at all with update checks off.
    async fn releases(&self, driver: &str) -> (Option<String>, Option<String>);
    /// The newest release the vendor's channel names, asked now.
    async fn channel_release(&self, driver: &str) -> Option<String>;
    /// Installs the newest release, telling each step.
    async fn install(
        &self,
        driver: &str,
        told: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), String>;
}

/// One instance as the provider list shows it (`ManagedProvider` of
/// `provider-core/src/server/managedProvider.ts`). Snapshots are `ServerProvider`
/// as JSON. The list sets `instanceId`, `driver`, `checkedAt`, `accentColor`,
/// and `displayName` when the settings give one. `continuation.groupKey` is the
/// adapter's `continuation_key`. Keys may come in any order.
#[async_trait]
pub trait ProviderStatus: Send + Sync {
    /// For a driver that sees by itself that what a check would find has
    /// changed, such as a sign-in in a terminal: each message asks for one.
    /// Asked before each check; the first answer is the only one.
    fn outside_changes(&self) -> Option<tokio::sync::mpsc::Receiver<()>> {
        None
    }
    /// The program that ran the last check, where the settings do not name it
    /// and only the driver knows which one is taken.
    fn program(&self) -> Option<RunningProgram> {
        None
    }
    /// What is shown until the first check has ended, and all that is shown of
    /// an instance that is off. `now` is in epoch milliseconds.
    fn pending(&self, now: i64) -> serde_json::Value;
    /// Brings an entry up to date with what has happened since it was made,
    /// without asking the agent.
    fn restate(&self, _shown: &mut serde_json::Value) {}
    /// What the driver has to do once an update of its program has run, before
    /// the check that verifies it (`ProviderInstance.afterUpdate`).
    async fn after_update(&self) {}
    /// Asks the agent. With `usageLimits` when the account's are known.
    async fn check(&self, now: i64) -> serde_json::Value;
    /// The limits alone (`ServerProviderUsageLimits`), for when somebody asks
    /// again. `None`: this driver has none. `auth` beside them names what the
    /// reading said about the account: `email`, `workspaceId`, `label`.
    async fn limits(&self, _now: i64) -> Option<serde_json::Value> {
        None
    }
    /// A second reading that goes with `whole`, limits this driver returned:
    /// those of the workspace, where `whole` are those of a key of its own
    /// (`workspaceUsage`). It is not published.
    fn workspace_usage(&self, _whole: &serde_json::Value) -> Option<serde_json::Value> {
        None
    }
    /// [`Self::limits`] where no person asked for a new reading (`fresh` is
    /// off): a driver may answer `None` and read in its own time.
    async fn recent_limits(&self, now: i64) -> Option<serde_json::Value> {
        self.limits(now).await
    }
    /// The periodic [`check`](Self::check) of a ready entry. A failure of it
    /// is not shown until a check soon after has found it too, so it is not to
    /// be recorded either (`DeferringFailedCheck`).
    async fn check_deferring(&self, now: i64) -> serde_json::Value {
        self.check(now).await
    }
    /// Whether the periodic check asks the agent again about an entry that
    /// shows `shown` (`refreshOnInterval`).
    fn checks_on_interval(&self, _shown: &serde_json::Value) -> bool {
        true
    }
    /// Whether the periodic check reads the limits alone instead, of a ready,
    /// signed-in entry that shows windows of them or whose last reading of them
    /// failed (`refreshUsageOnInterval`, `recoverUsageOnInterval`).
    fn rereads_limits(&self) -> bool {
        false
    }
    /// The windows of the limits that a turn's report changes, as an array of
    /// `ServerProviderUsageWindow`. The default takes the report for just that.
    fn reported(&self, info: &serde_json::Value) -> Option<serde_json::Value> {
        Some(info.clone())
    }
    /// What the instance offers in one folder, `None` when that is what it
    /// offers everywhere. `machine` is the last checked snapshot.
    async fn folder(&self, _cwd: &str, _machine: &serde_json::Value) -> Option<FolderCatalog> {
        None
    }
    /// Asks again for what only a session of its own tells, for somebody who
    /// wants the models anew (`refreshModels`). `None` where a check asks for
    /// all there is; `Err` says why it could not.
    async fn refresh_models(&self) -> Option<Result<(), String>> {
        None
    }
}

/// The commands and skills of one project beside the user's own.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderCatalog {
    pub skills: serde_json::Value,
    pub slash_commands: serde_json::Value,
    /// The agent did not answer for this folder, so `slash_commands` are the
    /// machine's.
    pub pending: bool,
    /// The folder's models, where they are others than the machine's.
    pub models: Option<serde_json::Value>,
    /// The models were not read, so what was found before stays.
    pub models_pending: bool,
}

/// One question to a model outside of any thread, answered in the form of
/// `schema`.
#[derive(Clone)]
pub struct TextQuestion {
    /// The provider instance's entry in the settings, `null` for a built-in one.
    pub instance: serde_json::Value,
    pub selection: ModelSelection,
    /// Whose settings say which other instances may answer.
    pub project: Option<String>,
    pub cwd: String,
    pub prompt: String,
    /// As stored; images are shown to the model.
    pub attachments: Vec<serde_json::Value>,
    pub schema: &'static str,
    /// Run in a folder kept for titles instead of `cwd`.
    pub for_title: bool,
}

/// Without the entry, which holds the secrets it names once they are read.
impl std::fmt::Debug for TextQuestion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextQuestion")
            .field("selection", &self.selection)
            .field("project", &self.project)
            .field("cwd", &self.cwd)
            .field("schema", &self.schema)
            .field("for_title", &self.for_title)
            .finish_non_exhaustive()
    }
}

/// `TextGenerationOperations.Runner`. Dropping the future stops the model.
#[async_trait]
pub trait TextGenerator: Send + Sync {
    /// Whether it writes for instances of this driver.
    fn writes(&self, driver: &str) -> bool;
    /// The object the model answered with; whether it fits the schema is for
    /// the asker to check. The error is upstream's `TextGenerationError.detail`.
    async fn ask(&self, question: &TextQuestion) -> Result<serde_json::Value, String>;
    /// As [`Self::ask`], by a model that may read the files and the history of
    /// `question.cwd` and is given longer (`investigate`). `project` is the
    /// folder the user's own relative paths resolve in. Only for drivers that
    /// can be held to reading; the default is for those that cannot.
    async fn investigate(
        &self,
        _question: &TextQuestion,
        _project: &std::path::Path,
    ) -> Result<serde_json::Value, String> {
        Err("This agent cannot investigate a checkout read-only. Choose another review guide model, or source control writer model when none is set.".to_owned())
    }
    /// SECURITY: as [`Self::ask`], by a model that is given no tool it could act
    /// or read with, for a prompt that has what strangers wrote. `ask` alone
    /// promises less: some agents keep a shell or a reading tool there. The
    /// default is for those that cannot promise it. talia's own.
    async fn ask_without_tools(
        &self,
        _question: &TextQuestion,
    ) -> Result<serde_json::Value, String> {
        Err(KEEPS_ITS_TOOLS.to_owned())
    }
}

/// Of an agent that cannot be asked without its tools.
pub const KEEPS_ITS_TOOLS: &str =
    "This agent cannot be kept from its tools, so it writes no reports. Choose another one.";

/// The models that write a report about talia from a person's words alone,
/// without any tool. talia's own, `talia-launch`.
#[async_trait]
pub trait ReportModel: Send + Sync {
    /// The object that exactly this model answered with: nobody stands in for
    /// it. Dropping the future stops it.
    async fn write(
        &self,
        selection: ModelSelection,
        prompt: String,
    ) -> Result<serde_json::Value, String>;
}

/// One review guide to be written from a checkout of the change.
#[derive(Debug, Clone)]
pub struct GuideQuestion {
    pub project_id: String,
    /// What [`ReviewGuideModel::chosen`] named.
    pub selection: ModelSelection,
    /// A checkout of the change.
    pub cwd: PathBuf,
    /// The project's folder.
    pub project_cwd: PathBuf,
    pub prompt: String,
    /// The JSON schema of the answer.
    pub schema: &'static str,
}

/// What the model answered with; whether it fits the schema is for the asker
/// to check.
#[derive(Debug, Clone)]
pub struct GuideAnswer {
    pub value: serde_json::Value,
    /// Who answered, as an error about the answer names it: `Claude`, `Codex`.
    pub by: &'static str,
}

/// The models that write review guides of pull requests (`generateReviewGuide`
/// of `TextGeneration.ts`). `talia-launch`.
#[async_trait]
pub trait ReviewGuideModel: Send + Sync {
    /// The model the settings name for the guides of this project
    /// (`resolveReviewGuideModelSelection`).
    async fn chosen(&self, project_id: &str) -> Result<ModelSelection, String>;
    /// Asks that model, or the one standing in for it. The error is upstream's
    /// `TextGenerationError.detail`. Dropping the future stops the model.
    async fn write(&self, question: GuideQuestion) -> Result<GuideAnswer, String>;
}

/// Text generators set up in settings: model APIs that write texts and run no
/// agents (`TextGenerators.ts`). `talia-telemetry`.
#[async_trait]
pub trait ModelApis: Send + Sync {
    /// What the generator that `question.selection` names answered with, checked
    /// against `question.schema`; `None` when it names no generator.
    async fn ask(&self, question: &TextQuestion) -> Option<Result<serde_json::Value, String>>;
}

#[derive(Clone, Default)]
pub struct DriverList(pub Vec<Arc<dyn DriverFactory>>);

/// Whether work that nobody asked for may run now (`BackgroundPolicy`): the
/// host is not saving or locked, and for a folder's status somebody looks at
/// it. Always `wants`: without it such work always runs. `talia-telemetry`.
pub trait BackgroundWork: Send + Sync {
    /// `shouldRunHostWork`.
    fn host_work(&self) -> bool;

    /// `shouldRunScopeWork` for the `vcs-status` of this folder, named as the
    /// client that reports it did.
    fn status_work(&self, cwd: &str) -> bool;

    /// `shouldRunScopeWork` for `provider-status`: whether a client asks for
    /// the periodic work on all providers, or on `instance` alone.
    fn provider_work(&self, instance: Option<&str>) -> bool {
        let _ = instance;
        true
    }

    /// Changes when a client is looked at that was not before, or asks for
    /// something else, for work that waits for that. `None`: nobody says.
    fn looks(&self) -> Option<tokio::sync::watch::Receiver<u64>> {
        None
    }
}

/// The devices a thread has claimed (`cleanupDevices` of the effect
/// `terminal.cleanup`, which `talia-terminal` runs). Always `wants`: without it
/// there are none. `talia-devices`.
#[async_trait]
pub trait ThreadDeviceClaims: Send + Sync {
    /// Releases them as `device_close` does; the devices stay booted. An error
    /// means a claim is still held, and the cleanup is tried again.
    async fn release(&self, thread_id: &ThreadId) -> Result<(), Cause>;
}

/// Whether a program still runs in one of a thread's terminals
/// (`TerminalManager.hasActiveSubprocess`). Always `wants`: without it none
/// does. `talia-terminal`.
#[async_trait]
pub trait TerminalActivity: Send + Sync {
    async fn has_active_subprocess(&self, thread_id: &ThreadId) -> bool;

    /// Whether a terminal of any thread is open that was started in one of
    /// these folders or inside one, wherever its shell is now (`hasTerminal`
    /// of `storageCleanup.ts`). Real paths and names both count.
    async fn is_open_in(&self, _folders: &[PathBuf]) -> bool {
        false
    }

    /// Closes what a settled thread has no further use for
    /// (`TerminalManager.closeOnSettle`); returns once they are closed.
    async fn close_on_settle(&self, _thread_id: &ThreadId) {}

    /// The shells that have a command running, so that what the command starts
    /// (a dev server) can be told apart from the machine's other processes.
    fn running_shells(&self) -> Vec<RunningShell> {
        Vec::new()
    }
}

/// The shell of a terminal that is running a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningShell {
    pub thread_id: ThreadId,
    pub terminal_id: String,
    pub pid: u32,
}

/// The local servers that agents started (`PortDiscovery` of
/// `preview/PortScanner.ts`). Always `wants`: without it no thread has one.
/// `talia-telemetry`.
#[async_trait]
pub trait AgentServers: Send + Sync {
    /// Whether an agent of one of these threads started a server that listens
    /// on a port of this machine now (`hasAgentServerForThreads`).
    async fn listening(&self, threads: &[ThreadId]) -> bool;
}

/// Who looks at a thread (`ThreadViewers.isViewed`): a client that follows it.
/// Always `wants`: without it nobody does. `talia-thread-stream`.
pub trait ThreadViewers: Send + Sync {
    fn is_viewed(&self, thread_id: &ThreadId) -> bool;
}

/// How the server exports one signal (`traces`, `metrics` or `logs`), for the
/// check of a collector's address. Not `Debug`: the address and the headers can
/// hold secrets.
pub struct SignalExport {
    /// Where it goes now; `None` when it is not exported.
    pub url: Option<String>,
    /// Sent with each export to `url`, and nowhere else.
    pub headers: Vec<(String, String)>,
    /// `http/protobuf` instead of `http/json`.
    pub protobuf: bool,
}

/// What the server exports of itself (`config.otlp*Export`). Always `wants`:
/// without it nothing is exported. `talia-host`.
pub trait Exporting: Send + Sync {
    fn signal(&self, signal: &str) -> SignalExport;
}

/// Told of an agent command that a person stops from outside its turn
/// (`AgentCommandStopWatcher` of `preview/PortScanner.ts`), so that its end
/// asks for no turn. Always `wants`. `talia-codex`, the only agent that names
/// its commands.
pub trait CommandStops: Send + Sync {
    /// The variable the CLI sets on each command it starts, naming that command.
    fn variable(&self) -> &'static str;
    /// Before the signal: the CLI can report the exit at once.
    fn stopping(&self, command: &str);
    /// The signal never reached it: it still runs, or ended by itself.
    fn abandoned(&self, command: &str);
}

/// Runs the settle script of a project (`ProjectSetupScriptRunner.ts`, trigger
/// `settle`). Always `wants`: without it none runs. `talia-vcs`.
#[async_trait]
pub trait SettleScripts: Send + Sync {
    /// Opens a new terminal of the thread in its worktree and types the
    /// project's settle script into it once the shell reads. `None` if the
    /// project has none, or nothing may be run for the thread.
    async fn start(&self, script: SettleScript) -> Result<Option<SettleRun>, Cause>;
}

pub struct SettleScript {
    pub thread_id: ThreadId,
    pub project_id: ProjectId,
    pub worktree: String,
    /// Asked when the shell is ready.
    pub may_write: MayWrite,
}

/// A settle script that was started. It goes on when this is dropped.
pub struct SettleRun {
    /// False when the script was not typed into the shell.
    pub written: BoxFuture<'static, bool>,
    /// Ends when the script did. The terminal of one that worked is closed.
    pub ended: BoxFuture<'static, ()>,
}

/// The canonical form of the address of a file a code host may ask a login for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostMediaUrl {
    pub fetch_url: String,
    pub file_name: String,
    /// The bytes at it never change.
    pub immutable: bool,
}

/// One request for such a file.
#[derive(Clone, Debug)]
pub struct HostMediaRequest {
    /// The `fetch_url`.
    pub url: String,
    /// The client's conditional and range headers.
    pub headers: Vec<(String, String)>,
    /// `owner/name` of the change request's repository, as the client said it.
    pub repository: Option<String>,
    /// The checkout, whose repository stands for an absent `repository`.
    pub cwd: String,
}

/// What the host answered, after its redirects.
pub struct HostMediaAnswer {
    pub status: u16,
    /// By lowercase name.
    pub headers: BTreeMap<String, String>,
    pub body: BoxStream<'static, std::io::Result<Vec<u8>>>,
}

/// Pictures and videos of pull requests that only a login gets
/// (`sourceControlMedia`, `assets/sourceControlMediaResponse.ts`). Always
/// `wants`: without it the client loads the address itself.
/// `talia-pull-requests`.
#[async_trait]
pub trait HostMedia: Send + Sync {
    /// `None` for an address no host here reads.
    fn claim(&self, url: &str) -> Option<HostMediaUrl>;

    /// `None` when the client is to load the address itself.
    async fn fetch(&self, request: HostMediaRequest) -> Result<Option<HostMediaAnswer>, Cause>;
}

/// What automatic settlement asks about pull requests: the parts of
/// `PullRequestService`, `GitManager` and `RepositoryIdentityResolver` that
/// `ThreadSettlementService.ts` calls. Always `wants`: without it every answer
/// is unknown, as upstream's is without a login. `talia-pull-requests`.
#[async_trait]
pub trait SettlementPullRequests: Send + Sync {
    /// The state of a linked pull request (`PullRequestService.summary`,
    /// without retrying a transient failure).
    async fn summary(
        &self,
        reference: &PullRequestReference,
        bypass_cache: bool,
    ) -> Result<PullRequestSummary, Cause>;

    /// The pull request of a checkout's branch (`GitManager.branchPullRequest`);
    /// `None` when it has none, and for a folder that is no repository.
    async fn branch_pull_request(
        &self,
        cwd: &str,
        branch: &str,
        lookup: BranchLookup,
    ) -> Result<Option<CheckoutPullRequest>, Cause>;

    /// Forgets what is cached of a checkout's status
    /// (`GitManager.invalidateStatus`).
    async fn invalidate_status(&self, _cwd: &str) {}

    /// The canonical key (`host/owner/name`) of the repository the folder is a
    /// clone of, read fresh (`RepositoryIdentityResolver.resolve`).
    async fn repository_key(&self, workspace_root: &str) -> Option<String>;

    /// Merges made through the server.
    fn merges(&self) -> BoxStream<'static, PullRequestMerge> {
        Box::pin(futures_util::stream::pending())
    }

    /// Each time somebody refreshed pull requests by hand.
    fn refreshes(&self) -> BoxStream<'static, ()> {
        Box::pin(futures_util::stream::pending())
    }
}

/// A pull request as a thread names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestReference {
    pub project_id: ProjectId,
    /// `owner/name`.
    pub repository: String,
    pub number: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullRequestOutcome {
    Open,
    Closed,
    Merged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestSummary {
    pub state: PullRequestOutcome,
    /// ISO 8601, as the host writes it.
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckoutPullRequest {
    pub state: PullRequestOutcome,
    pub number: u64,
    pub url: String,
    /// The canonical key of the repository the pull request is on.
    pub repository_key: Option<String>,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
}

/// The options of one `branchPullRequest` call. By default an answer from the
/// cache will do, and one that says the pull request is closed or merged is
/// checked again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BranchLookup {
    /// Ask the host again.
    pub refresh: bool,
    /// Ask again before answering that it is closed or merged
    /// (`confirmTerminal`).
    pub confirm_terminal: bool,
    /// Read the branch and remote from git again (`freshGitState`).
    pub fresh_git_state: bool,
}

impl Default for BranchLookup {
    fn default() -> Self {
        Self {
            refresh: false,
            confirm_terminal: true,
            fresh_git_state: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequestMerge {
    pub project_id: ProjectId,
    pub repository: String,
    pub number: u64,
    pub merged_at: String,
}

/// Terminals a project's script is typed into: what upstream's
/// `ProjectSetupScriptRunner.ts` uses of its terminal manager.
/// `talia-terminal`.
#[async_trait]
pub trait ScriptTerminals: Send + Sync {
    /// Starts a shell, or takes the one the terminal of that id already runs.
    /// `None` when it has no shell. It finishes even if the caller is dropped;
    /// a caller that gives up closes the terminal.
    async fn open(&self, terminal: ScriptTerminal) -> Result<Option<ScriptShell>, Cause>;

    /// What the terminal does from now on. Taken before [`Self::open`], it
    /// misses nothing of the new shell. What is not read is held, so a reader
    /// that is done drops the stream.
    fn watch(&self, thread_id: &str, terminal_id: &str) -> BoxStream<'static, ShellEvent>;

    /// Types `data` into the shell of process `pid`, and nothing into another
    /// one. `may_write` is asked at the moment of writing; false when it said
    /// no.
    async fn write(
        &self,
        thread_id: &str,
        terminal_id: &str,
        data: String,
        pid: Option<i32>,
        may_write: Option<MayWrite>,
    ) -> Result<bool, Cause>;

    /// Closes the terminal; with `pid`, only if that process runs in it.
    async fn close(
        &self,
        thread_id: &str,
        terminal_id: &str,
        pid: Option<i32>,
    ) -> Result<(), Cause>;

    /// Closes the terminal and forgets what it showed.
    async fn delete(&self, thread_id: &str, terminal_id: &str) -> Result<(), Cause>;

    /// Closes it only if the shell runs no command and prints nothing while it
    /// is looked at.
    async fn close_idle(&self, thread_id: &str, terminal_id: &str, pid: Option<i32>);
}

pub type MayWrite = Arc<dyn Fn() -> BoxFuture<'static, bool> + Send + Sync>;

#[derive(Clone, Debug, Default)]
pub struct ScriptTerminal {
    pub thread_id: String,
    pub terminal_id: String,
    pub cwd: String,
    pub worktree_path: Option<String>,
    /// Added to the environment of the shell.
    pub env: BTreeMap<String, String>,
    /// The terminal closes when its thread is settled.
    pub stop_on_settle: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptShell {
    pub pid: i32,
    /// The program, for example `/bin/zsh`.
    pub shell: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellEvent {
    /// A new shell, which runs nothing yet.
    Started,
    /// Output as the program wrote it.
    Output(String),
    /// Whether the shell runs a command.
    Activity {
        running: bool,
    },
    Exited {
        code: Option<i64>,
        signal: Option<i64>,
    },
    Closed,
    /// The shell could not be started.
    Failed(String),
}

/// The pull request of the branch a folder is on, for the folder's status
/// (`lookupStatusPr`, `GitManager.ts`). Always `wants`: without it no status
/// names a pull request. `talia-pull-requests`.
#[async_trait]
pub trait BranchPullRequests: Send + Sync {
    /// Never fails: what cannot be read is the last answer for the branch, or
    /// none. `refresh_missing` asks again if the last answer was that there is
    /// none, as after a run.
    async fn branch_pull_request(
        &self,
        head: BranchHead<'_>,
        refresh_missing: bool,
    ) -> BranchPullRequest;

    /// Drops what was read for the folder, after a change made to it.
    fn forget(&self, cwd: &str);
}

/// A branch a folder is on.
#[derive(Clone, Copy, Debug)]
pub struct BranchHead<'a> {
    pub cwd: &'a str,
    pub branch: &'a str,
    pub upstream_ref: Option<&'a str>,
    pub default_branch: Option<&'a str>,
    pub is_default_branch: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BranchPullRequest {
    /// The `pr` of the folder's status.
    pub pr: Option<serde_json::Value>,
    /// The checked-out commit is what that pull request merged into the default
    /// branch, so nothing of it is left to ship.
    pub shipped: bool,
    /// The commit that `pr` has or had at its head, if the forge said it.
    pub head_sha: Option<String>,
    /// The forge could not be asked: the two above are at best what was seen
    /// last, and nothing may be removed on their word.
    pub failed: bool,
    /// Why, in upstream's words, for GitHub and GitLab.
    pub failure: Option<String>,
}

/// Where a project's icon is, as a signed asset URL names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FaviconSource {
    /// Below a project's folder; no path when it has no icon.
    Workspace {
        root: String,
        relative: Option<String>,
    },
    /// A file outside it, which the project names.
    External { path: String },
}

/// What `assets.createUrl` signs for a project's icon.
#[derive(Clone, Debug)]
pub struct Favicon {
    pub source: FaviconSource,
    /// The last part of the URL.
    pub name: String,
    /// Where the icon comes from, as the app shows it.
    pub source_path: Option<String>,
    /// When the file last changed, in milliseconds since the epoch; `None` where that is not known.
    pub changed_at: Option<i64>,
}

/// Projects' icons. `talia-files`; `talia-web` signs and serves them.
#[async_trait]
pub trait ProjectFavicons: Send + Sync {
    /// The icon for a `project-favicon` resource. The error is the wire one.
    async fn locate(&self, resource: &serde_json::Value) -> Result<Favicon, serde_json::Value>;
    /// The file to serve for a signed source, checked again: a link can be
    /// repointed after the URL was issued.
    async fn file(&self, source: &FaviconSource) -> Option<PathBuf>;
}

/// What a signed URL of a file on this machine names (`AssetAccess.ts`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssetSource {
    /// One file anywhere, by its identity when the URL was issued.
    MediaFile {
        path: String,
        download: bool,
        device: String,
        inode: String,
    },
    /// One file of a workspace.
    WorkspaceFile { root: String, relative: String },
    /// An HTML page of a workspace and the files beside it. `base` is the
    /// page's folder, `entry` its name.
    Preview {
        root: String,
        base: String,
        entry: Option<String>,
    },
}

/// A file that may be served, for `assets.createUrl` to sign.
#[derive(Debug)]
pub struct LocatedAsset {
    pub source: AssetSource,
    /// The last part of the URL.
    pub name: String,
    /// The file as it was checked, to read an image's size from.
    pub image: Option<std::fs::File>,
    pub revision: Option<String>,
}

/// The file a signed URL asks for.
#[derive(Debug)]
pub struct ServedAsset {
    pub path: PathBuf,
    /// Set when the answer must come from this descriptor, not from the path.
    pub file: Option<std::fs::File>,
    pub mime_type: Option<&'static str>,
    pub download: bool,
    /// A page of a workspace or a file it loads (`file-preview`).
    pub preview: bool,
}

/// Files of this machine as assets. `talia-files`; `talia-web` signs and
/// serves them.
#[async_trait]
pub trait FileAssets: Send + Sync {
    /// For a `media-file`, `workspace-file` or `draft-workspace-file` resource
    /// as decoded. The error is the wire one.
    async fn locate(&self, resource: &serde_json::Value)
    -> Result<LocatedAsset, serde_json::Value>;
    /// The file to serve under a signed source for the name in the URL, still
    /// percent-encoded; every check is made again.
    async fn open(&self, source: &AssetSource, name: &str) -> Option<ServedAsset>;
}

/// A new thread and its first message, started by the server itself for a
/// scheduled task: `ThreadLaunchService.launch` with the fields only the
/// server sets.
#[derive(Debug, Clone)]
pub struct ServerLaunch {
    pub input: talia_contracts::OrchestrationV2ThreadLaunchInput,
    /// Who the thread and its message are from.
    pub created_by: talia_contracts::OrchestrationV2Actor,
    pub scheduled_task_id: String,
}

/// The durable workflow runs (upstream's `Workflows`), as `t3_workflow` asks
/// for them; `talia-workflows`. What it answers with is upstream's JSON.
#[async_trait]
pub trait WorkflowRuns: Send + Sync {
    /// Runs, newest first.
    async fn runs(&self, filter: WorkflowFilter)
    -> Result<Vec<serde_json::Value>, WorkflowRefusal>;
    /// One run with its steps and questions.
    async fn run(&self, run_id: &str) -> Result<serde_json::Value, WorkflowRefusal>;
    async fn questions(&self) -> Result<Vec<serde_json::Value>, WorkflowRefusal>;
    /// The paths that start runs. A path holds its secret.
    async fn hooks(&self) -> Result<Vec<serde_json::Value>, WorkflowRefusal>;
    /// The id of the run under `key`, started if there is none.
    async fn start(
        &self,
        name: &str,
        input: serde_json::Value,
        key: &str,
    ) -> Result<String, WorkflowRefusal>;
    async fn resume(&self, run_id: &str) -> Result<(), WorkflowRefusal>;
    async fn cancel(&self, run_id: &str, reason: Option<String>) -> Result<(), WorkflowRefusal>;
    /// `Workflows.signal`. `address` is `{runId, wait}` or `{workflow, channel}`, the same
    /// `id` is the same signal and `answered_by` is what the caller's client is called.
    async fn signal(
        &self,
        address: serde_json::Value,
        value: serde_json::Value,
        id: &str,
        answered_by: Option<String>,
    ) -> Result<SignalDelivery, WorkflowRefusal>;
    /// Closes an open question without an answer; `false` when none is open.
    async fn withdraw(
        &self,
        run_id: &str,
        wait: &str,
        by: &str,
        reason: Option<String>,
    ) -> Result<bool, WorkflowRefusal>;
    /// What workflows keep under keys that start with `prefix`.
    async fn stored(&self, prefix: &str) -> Result<Vec<serde_json::Value>, WorkflowRefusal>;
    /// Keeps `value` under `key`; `None` removes the key.
    async fn store(
        &self,
        key: &str,
        value: Option<serde_json::Value>,
    ) -> Result<(), WorkflowRefusal>;
}

/// Which runs to list. With `limit` or `before`, one page of a single list.
#[derive(Debug, Clone, Default)]
pub struct WorkflowFilter {
    pub status: Option<String>,
    pub tag: Option<String>,
    /// A subject's web address or key.
    pub subject: Option<String>,
    /// Only runs after the run with this id.
    pub before: Option<String>,
    pub limit: Option<u32>,
}

/// What became of a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalDelivery {
    /// It ended a wait.
    Delivered,
    /// Nothing waits for it yet; it is kept.
    Buffered,
    /// A retry of one that already ended its wait. (A new signal to a question that has closed
    /// is kept: only a person's answer is bound to one asking.)
    AlreadyDelivered,
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum WorkflowRefusal {
    /// Upstream's sentence for the caller.
    #[error("{0}")]
    Refused(String),
    /// It broke here; the caller is not told what.
    #[error("{0}")]
    Failed(String),
}

/// `talia-launch`.
#[async_trait]
pub trait ServerLaunches: Send + Sync {
    /// The thread that was made or taken. The error is the short reason a
    /// run's history keeps. Once called, the launch ends even if the future
    /// is dropped.
    async fn launch_for_server(&self, launch: ServerLaunch) -> Result<ThreadId, String>;

    /// A thread the server makes on its own, as the first start in a folder
    /// does: from the system, with no scheduled task behind it, and with a
    /// title that the first message may replace.
    async fn launch_for_system(
        &self,
        input: talia_contracts::OrchestrationV2ThreadLaunchInput,
    ) -> Result<ThreadId, String> {
        let _ = input;
        Err("This server launches no threads of its own.".to_owned())
    }

    /// The launch of `t3_thread_launch` (`ThreadMessageIntake.launchThread`
    /// with `createdBy: agent`). Answers the encoded
    /// `OrchestrationV2ThreadLaunchResult`.
    async fn launch_for_agent(
        &self,
        launch: AgentLaunch,
    ) -> Result<serde_json::Value, AgentLaunchError> {
        let _ = launch;
        Err(AgentLaunchError::Unavailable)
    }

    /// The new thread of a workflow's agent step (`WorkflowAgentThreads.start`):
    /// from the system, its title chosen. A launch with the same ids as an
    /// earlier one answers with that one's thread and starts nothing.
    async fn launch_for_workflow(&self, launch: WorkflowLaunch) -> Result<ThreadId, String> {
        let _ = launch;
        Err("This server launches no threads for workflows.".to_owned())
    }

    /// The registered git worktree of the repository at `root` that `path`
    /// is, as git names it.
    async fn registered_worktree(&self, root: &str, path: &str) -> Option<String> {
        let _ = (root, path);
        None
    }

    /// Where a new worktree of the repository at `root` starts when the launch
    /// names no base: the primary remote's default branch, else the branch
    /// checked out, else `HEAD`. `None` when git cannot say.
    async fn default_worktree_base(&self, root: &str) -> Option<String> {
        let _ = root;
        None
    }
}

/// See [`ServerLaunches::launch_for_workflow`].
#[derive(Debug, Clone)]
pub struct WorkflowLaunch {
    pub input: talia_contracts::OrchestrationV2ThreadLaunchInput,
    /// The schema of the result the first message asks for.
    pub output_schema: Option<serde_json::Value>,
    /// The run and step the thread works for (`OrchestrationV2WorkflowOrigin`),
    /// upstream's JSON.
    pub origin: serde_json::Value,
}

/// See [`ServerLaunches::launch_for_agent`].
#[derive(Debug, Clone)]
pub struct AgentLaunch {
    pub input: talia_contracts::OrchestrationV2ThreadLaunchInput,
    /// The thread whose agent asks. `None` when a linked environment does.
    pub sender_thread_id: Option<ThreadId>,
    /// The caller's tool switches, which the new thread starts with.
    pub tool_overrides: Option<serde_json::Value>,
    pub link: LinkedLaunch,
    /// The schema of the result the first message asks for. A client's launch
    /// cannot name one.
    pub output_schema: Option<serde_json::Value>,
    /// The pull request the new thread is to review: `{host, repository,
    /// number, url}`. A client's launch cannot name one.
    pub review_pull_request: Option<serde_json::Value>,
}

/// What a launch for a linked environment stores with the thread. The values
/// are upstream's JSON.
#[derive(Debug, Clone, Default)]
pub struct LinkedLaunch {
    /// The link the thread belongs to (`OrchestrationV2LinkOrigin`). Also set
    /// for what the agent of such a thread launches.
    pub origin: Option<serde_json::Value>,
    /// The thread there that delegated it (`OrchestrationV2DelegatedFrom`).
    pub delegated_from: Option<serde_json::Value>,
    /// The thread there that wrote the first message
    /// (`OrchestrationV2LinkedSender`).
    pub sender: Option<serde_json::Value>,
    /// The workflow run there whose step the thread is
    /// (`OrchestrationV2WorkflowOrigin`). Only beside `origin`.
    pub workflow_run: Option<serde_json::Value>,
}

/// Why an agent's launch made no thread.
#[derive(Debug, Clone)]
pub enum AgentLaunchError {
    /// The uploads cannot be claimed (`AttachmentClaimError`).
    Attachment(String),
    /// The instance is off for the project, or the mode is above the
    /// organisation's limit.
    Refused(String),
    /// The worktree cannot be made (`checkWorktreeBase`); nothing was stored.
    Worktree(WorktreeRefusal),
    Unavailable,
}

/// The scheduled tasks as the agent tools use them: `list`, `upsert`, `delete`
/// and `runNow` of `ScheduledTaskService`. A task and an input are the JSON of
/// upstream's `ScheduledTask` and `ScheduledTaskUpsertInput`. What the caller
/// may see and change is for the tool to check. An error is the message of
/// upstream's `ScheduledTaskError`.
#[async_trait]
pub trait ScheduledTaskTools: Send + Sync {
    /// Every task, newest first.
    async fn list_tasks(&self) -> Result<Vec<serde_json::Value>, String>;
    async fn save_task(&self, input: serde_json::Value) -> Result<serde_json::Value, String>;
    async fn delete_task(&self, task_id: &str) -> Result<(), String>;
    /// Runs on when the caller leaves.
    async fn run_task_now(&self, task_id: &str) -> Result<ScheduledTaskRan, String>;
    /// An import wrote rows of tasks: tells the clients to read them again.
    fn arrived(&self) {}
}

/// A request on a webhook URL, as it was received. SECURITY: the URL is open to
/// anyone, and the token in it is all that says the sender may call it.
#[derive(Clone)]
pub struct HookRequest {
    pub hook_id: String,
    pub token: String,
    pub method: String,
    pub query: String,
    /// Lower-case names, each once, without cookies.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Set by [`RelayHooks::delivery`] and by nothing else.
    pub relayed: Option<RelayedDelivery>,
}

/// Without the token, the headers, the query or the body, which may carry
/// credentials.
impl std::fmt::Debug for HookRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookRequest")
            .field("hook_id", &self.hook_id)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// What the sender of a webhook is told.
#[derive(Debug, Clone, PartialEq)]
pub struct HookAnswer {
    pub status: u16,
    pub body: serde_json::Value,
    /// The `x-t3-hook-outcome` header.
    pub outcome: &'static str,
}

/// The webhook URLs of scheduled tasks (`triggerWebhook`). `talia-schedules`;
/// `talia-workflows`, which owns the route, asks it about every hook that is not
/// a workflow's.
#[async_trait]
pub trait TaskHooks: Send + Sync {
    async fn deliver(&self, request: HookRequest) -> HookAnswer;

    /// The answer to a request whose token does not open this hook, before its
    /// body is read. `None` lets it go on to [`deliver`](Self::deliver), which
    /// checks the token again.
    async fn refused(&self, hook_id: &str, token: &str) -> Option<HookAnswer>;
}

/// A request that the account service passed on, as the service's own signature
/// says. A sender cannot say it: anyone can send the headers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayedDelivery {
    /// The same each time that the service sends the request again.
    pub id: String,
    /// When the service had it from its sender, which can be hours ago.
    pub received_at: String,
}

/// The webhooks of a machine that is linked with an account
/// (`ScheduledTaskWebhookOrigin`, `RelayDeliveryProof`). `talia-connect`.
#[async_trait]
pub trait RelayHooks: Send + Sync {
    /// Where the account service takes this machine's hooks: a hook's id and
    /// token follow. `None` while the machine is not linked.
    async fn address(&self) -> Option<String>;

    /// Changes when the link does. `None` before the server has started.
    fn changes(&self) -> Option<watch::Receiver<()>>;

    /// What the account service vouches for in the headers of a request for
    /// this hook; `None` for a request that came here itself.
    async fn delivery(
        &self,
        hook_id: &str,
        headers: &[(String, String)],
    ) -> Option<RelayedDelivery>;
}

/// A value the user entered for an agent, handed over once
/// (`SecretRequests.consume`). The error is the sentence the agent reads.
/// `talia-mcp`.
#[async_trait]
pub trait SecretRefs: Send + Sync {
    async fn consume_secret(&self, reference: &str, project: &ProjectId) -> Result<Secret, String>;
}

/// What a run asked for by hand left.
#[derive(Debug, Clone)]
pub struct ScheduledTaskRan {
    /// The task afterwards.
    pub task: serde_json::Value,
    /// The thread that took the prompt.
    pub thread_id: Option<ThreadId>,
    pub dispatch_failed: bool,
}

/// One question to the model that writes for source control.
#[derive(Debug, Clone)]
pub struct ModelQuestion {
    pub cwd: String,
    /// Whose settings choose the model.
    pub project_id: Option<String>,
    pub prompt: String,
    /// The JSON schema of the answer.
    pub schema: &'static str,
}

/// Upstream's `textGeneration` with the model of the source control writer:
/// commit messages and change request texts. `talia-launch`.
#[async_trait]
pub trait SourceControlModel: Send + Sync {
    /// The object the model answered with, which fits the question's schema.
    /// The error is upstream's `TextGenerationError.detail`. Dropping the
    /// future stops the model.
    async fn ask(&self, question: ModelQuestion) -> Result<serde_json::Value, String>;

    /// Whether Claude is the writer chosen for the project (`isClaudeWriter`):
    /// only its question takes the repository's `CLAUDE.md` along.
    fn claude_writes(&self, project_id: Option<&str>) -> bool;
}

/// Upstream's `textGeneration.generateTranscriptionPostProcessing`, with the
/// model chosen for cleaning up dictation. `talia-launch`; always `wants`.
#[async_trait]
pub trait TranscriptCleanup: Send + Sync {
    /// The transcript the model makes of `prompt`, asked in the folder `cwd`.
    /// The error is upstream's `TextGenerationError.detail`. Dropping the
    /// future stops the model.
    async fn clean(&self, cwd: String, prompt: String) -> Result<String, String>;
}

/// Where a branch's commits are published, as a pull request of it names them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublishedHead {
    pub local_branch: String,
    /// The branch's name there.
    pub head_branch: String,
    /// The names a listing is asked for, the likeliest first.
    pub selectors: Vec<String>,
    pub remote_name: Option<String>,
    /// `owner/name` of the repository it is published in.
    pub repository: Option<String>,
    pub owner: Option<String>,
    /// Published in another repository than the one requests are opened in.
    pub cross_repository: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPullRequest {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub base: String,
    pub head: String,
    pub draft: bool,
}

/// Why the forge did not answer, as its error goes over the wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeFailure {
    pub operation: &'static str,
    pub reference: Option<String>,
    pub detail: String,
    pub reason: Option<&'static str>,
    /// The failure underneath: its name and message.
    pub cause: Option<(&'static str, String)>,
}

/// What a git action needs of GitHub to open a pull request. Implemented by
/// `talia-pull-requests`.
#[async_trait]
pub trait PullRequestCreation: Send + Sync {
    /// A git action pushed: pull requests may have been opened or moved, so the
    /// project's are read again, listings too (`refreshPushedPullRequests`).
    async fn pushed(&self, _project: &str) {}

    /// Where `branch` is published (`resolveBranchHeadContext`).
    /// `remote_name` is read in place of the branch's configured remote.
    async fn published_head(
        &self,
        cwd: &str,
        branch: &str,
        upstream_ref: Option<&str>,
        remote_name: Option<&str>,
    ) -> PublishedHead;

    /// The open pull request of that head, and into `base` when one is named
    /// (`findOpenPr`).
    async fn open_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: Option<&str>,
    ) -> Result<Option<OpenPullRequest>, ForgeFailure>;

    /// The default branch of the repository requests are opened in.
    async fn default_branch(&self, cwd: &str) -> Result<Option<String>, ForgeFailure>;

    /// Opens a pull request of `head` into `base` (`createChangeRequest`).
    async fn create_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure>;

    /// The same, opened as a draft.
    async fn create_draft_pull_request(
        &self,
        cwd: &str,
        head: &PublishedHead,
        base: &str,
        title: &str,
        body: &str,
    ) -> Result<(), ForgeFailure>;
}

/// A pull request that an agent asks to have opened (`createPullRequest` of
/// `GitManager.ts`).
#[derive(Clone, Debug)]
pub struct AgentPullRequest {
    pub cwd: String,
    /// The branch to open it for: the one checked out in `cwd` when `None`,
    /// else in whichever worktree has it.
    pub head: Option<String>,
    pub title: String,
    pub body: String,
    pub base: Option<String>,
    pub draft: bool,
    pub private: bool,
    pub hooks: PushHooks,
}

/// What a push for an agent may do with the repository's push hooks, which are
/// its owner's code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushHooks {
    Run,
    /// Only what a person approved runs: the hooks this digest was taken of,
    /// none yet for `None`. A push that finds others is refused and names them.
    Approved(Option<String>),
    /// Nobody can be asked: they are left out.
    Off,
}

/// Hooks a push would run and nobody has approved
/// (`GitPushHooksUnapprovedError`). Nothing was pushed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnapprovedPushHooks {
    pub branch: String,
    /// The files the digest covers, by their full paths.
    pub files: Vec<String>,
    /// The hooks of git's configuration, by name and command.
    pub commands: Vec<(String, String)>,
    pub digest: String,
}

/// Why no pull request was opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentPullRequestError {
    /// What the agent is told.
    Failed(String),
    /// A person has to be asked first.
    Unapproved(Box<UnapprovedPushHooks>),
}

#[derive(Clone, Debug)]
pub struct OpenedForAgent {
    /// False when the branch already had one.
    pub created: bool,
    /// `None` when the host accepted it and does not list it yet.
    pub url: Option<String>,
    pub head: String,
    /// `None` when the host does not list it.
    pub draft: Option<bool>,
    /// The repository has push hooks, and they did not run.
    pub hooks_skipped: bool,
    /// The base of the request, when it is not the repository's default
    /// branch.
    pub stacked_on: Option<String>,
}

/// Implemented by `talia-git-actions`.
#[async_trait]
pub trait AgentPullRequests: Send + Sync {
    /// Pushes the branch where it needs it and opens its pull request.
    async fn open_for_agent(
        &self,
        input: AgentPullRequest,
    ) -> Result<OpenedForAgent, AgentPullRequestError>;
}

/// A pull request that somebody named by its number, URL or branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedPullRequest {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub base: String,
    pub head: String,
    /// `open`, `closed` or `merged`.
    pub state: &'static str,
    pub head_sha: Option<String>,
    /// Its head is in another repository than the one it was opened in.
    pub cross_repository: bool,
    /// `owner/name` of the head's repository; `None` when that is gone.
    pub head_repository: Option<String>,
    pub head_owner: Option<String>,
}

/// Where a repository is cloned from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneUrls {
    pub https: String,
    pub ssh: String,
}

/// What a linked pull request or issue says (`SourceControlLinkSubject`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkSubject {
    pub title: String,
    pub body: Option<String>,
}

/// Reads the pull request or issue a link in a message names (`resolveLink`).
/// Implemented by `talia-pull-requests`.
#[async_trait]
pub trait LinkSubjects: Send + Sync {
    /// Whether `url`, an `https:` address without query and fragment, is one
    /// that [`subject`](Self::subject) reads.
    fn reads(&self, url: &str) -> bool;

    /// Read with the checkout `cwd`'s tools. `None` when it could not be.
    async fn subject(&self, cwd: &str, url: &str) -> Option<LinkSubject>;
}

/// What opening an existing pull request as a thread needs of GitHub.
/// Implemented by `talia-pull-requests`.
#[async_trait]
pub trait PullRequestCheckout: Send + Sync {
    /// The pull request `reference` names, for a checkout at `cwd`
    /// (`getChangeRequest`).
    async fn pull_request(
        &self,
        cwd: &str,
        reference: &str,
    ) -> Result<NamedPullRequest, ForgeFailure>;

    /// Checks its branch out in `cwd` itself (`checkoutChangeRequest`). An
    /// existing branch is only fast-forwarded.
    async fn check_out(&self, cwd: &str, reference: &str) -> Result<(), ForgeFailure>;

    /// `repository` is `owner/name` on `host` (`getRepositoryCloneUrls`).
    async fn clone_urls(
        &self,
        cwd: &str,
        host: &str,
        repository: &str,
    ) -> Result<CloneUrls, ForgeFailure>;

    /// The URL git fetches from, as it is configured (`readRemoteUrl`).
    async fn remote_url(&self, cwd: &str, remote: &str) -> Option<String>;

    /// One name for all the URLs of a repository (`repositoryKeyFromRemote`).
    fn repository_key(&self, url: &str) -> String;

    /// Whether git would fetch from `url` over SSH (`isSshRemoteUrl`).
    fn is_ssh(&self, url: &str) -> bool;
}

/// What the agents' worktree tools ask for (`WorktreeMcpService.ts`).
/// `talia-vcs`; the tools are `talia-mcp`'s.
#[async_trait]
pub trait ThreadWorktrees: Send + Sync {
    /// Moves a thread into a new worktree. A dropped call cancels the move as
    /// long as the thread was not moved, and what it made is taken back; from
    /// the move on it goes on to its end.
    async fn handoff(
        &self,
        handoff: WorktreeHandoff,
    ) -> Result<serde_json::Value, WorktreeToolError>;
    async fn status(&self, thread_id: &ThreadId) -> Result<serde_json::Value, WorktreeToolError>;
    /// `vcs.listRefs` where the thread works: `query` is its input without
    /// `cwd`.
    async fn refs(
        &self,
        thread_id: &ThreadId,
        query: serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Value, WorktreeToolError>;
}

#[derive(Clone, Debug)]
pub struct WorktreeHandoff {
    pub thread_id: ThreadId,
    /// Of the update that moves the thread.
    pub command_id: String,
    /// Of the message that follows it.
    pub message_id: String,
    pub branch: String,
    pub base_ref: Option<String>,
    pub start_from_origin: Option<bool>,
    pub run_setup_script: bool,
    pub continuation_prompt: Option<String>,
    /// The run that asks. Without a prompt the thread is woken after it.
    pub resume_run_id: Option<RunId>,
}

/// `WorktreeMcpFailure`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct WorktreeToolError {
    pub code: &'static str,
    pub message: String,
}

/// What `prepareClone` found: where a repository goes and what git is given.
#[derive(Clone, Debug, PartialEq)]
pub struct CloneSource {
    pub destination: PathBuf,
    /// What git is given. It may carry credentials and never leaves the server.
    pub url: String,
    /// The same without them, for clients.
    pub shown_url: String,
    /// The `SourceControlRepositoryInfo` it was looked up as, or null.
    pub repository: serde_json::Value,
    /// `auto`, `https` or `ssh`.
    pub protocol: String,
}

/// One line of `git clone --progress` (`parseGitCloneProgressLine`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloneProgress {
    /// A `ProjectCloneStage`.
    pub stage: &'static str,
    pub percent: Option<u8>,
    pub detail: Option<String>,
}

/// Cloning a repository (`SourceControlRepositoryService`).
/// Implemented by `talia-pull-requests`.
#[async_trait]
pub trait RepositoryCloner: Send + Sync {
    /// `path.resolve(expandHomePath(destination))`.
    fn resolve_destination(&self, typed: &str) -> PathBuf;

    /// `prepareClone` of a `projectClone.start`: looks the repository up,
    /// refuses a destination that holds anything and makes the folder above it.
    /// The error is the wire form of `SourceControlRepositoryError`.
    async fn prepare(&self, input: &serde_json::Value) -> Result<CloneSource, serde_json::Value>;

    /// Clones into `folder`, below the folder above the destination, which git
    /// makes. A clone that fires `cancel` ends, git and all, before this
    /// returns. The error is what the user is told.
    async fn clone_to(
        &self,
        source: &CloneSource,
        folder: &std::path::Path,
        progress: tokio::sync::mpsc::UnboundedSender<CloneProgress>,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Result<(), String>;

    /// `sourceControl.cloneRepository` with that call's payload, answered as
    /// there.
    async fn clone_repository(
        &self,
        _input: &serde_json::Value,
    ) -> Result<serde_json::Value, serde_json::Value> {
        Err(serde_json::json!({ "detail": "Repositories cannot be cloned here." }))
    }
}

/// Projects as the agents' tools read and change them (`toolkits/project`).
/// `talia-projects`.
#[async_trait]
pub trait ProjectActions: Send + Sync {
    /// `None` for a project that does not exist or was deleted.
    async fn read(&self, project_id: &ProjectId) -> Result<Option<Project>, Cause>;
    /// A command of `projects.mutate`, answered with the project as it is
    /// then. The error is what the agent is told (`projectFailure`), `None`
    /// where it hears only that it did not work.
    async fn mutate(&self, command: serde_json::Value) -> Result<Project, Option<String>>;
    /// `createNamedProject`: the project, and why its first commit failed. The
    /// error is what the agent is told.
    async fn create_named(&self, title: &str) -> Result<(Project, Option<String>), String>;
    /// An import wrote the rows of these projects: tells the clients of them.
    async fn arrived(&self, project_ids: &[ProjectId]) -> Result<(), Cause> {
        let _ = project_ids;
        Ok(())
    }
}

/// What an import from the other app would bring, in words for the agent that
/// does it together with a person.
#[derive(Clone, Debug)]
pub struct AppImportLook {
    /// Which home it is, by the path that all its names lead to: this is what
    /// the person says yes to.
    pub home: PathBuf,
    pub report: String,
    /// What the person is asked before it.
    pub question: String,
    /// Why it cannot be done now.
    pub refused: Option<String>,
    /// The places of the API keys that come along, where the person has set in
    /// the app that they do, for this thread. `question` names them.
    pub keys: Option<Vec<String>>,
}

/// What came of it.
#[derive(Clone, Debug)]
pub struct AppImported {
    pub report: String,
    /// Whether all of what came was found here afterwards.
    pub is_complete: bool,
}

/// The import of another app of this kind on this computer into this server,
/// which upstream does not have. It only adds, and only reads the other app's
/// data. Whether a person wants it is for the caller to ask.
#[async_trait]
pub trait AppImport: Send + Sync {
    /// The home of the other app, where one is at its usual place.
    fn usual(&self) -> Option<PathBuf>;
    /// `thread` is the one whose agent asks.
    async fn look(&self, home: &Path, thread: &str) -> Result<AppImportLook, Cause>;
    /// Goes on when the caller leaves. `keys` are those of the look that the
    /// person agreed to. Refused where they have not set themselves for `thread`
    /// that keys come.
    async fn bring(
        &self,
        home: &Path,
        thread: &str,
        keys: Option<&[String]>,
    ) -> Result<AppImported, Cause>;
}

/// The repositories being cloned (`ProjectCloneTracker.get`).
/// Implemented by `talia-projects`.
pub trait ProjectClones: Send + Sync {
    /// Why no thread may start in the project yet: its repository is not there.
    fn refusal(&self, project_id: &ProjectId) -> Option<&'static str>;
}

/// The method of [`PullRequestActions`] for who waits for checks: `detail` as
/// the host has it now, from the background's share of the quota, with
/// `missingRequiredChecks`, the names of the checks that the base branch
/// requires and the head does not list yet. Left out when there are none.
/// `requiredChecksUnread` is `true` when the branch requires checks and which
/// ones could not be read.
pub const WATCHED_DETAIL: &str = "watchedDetail";

/// How long a required check may stay unlisted, with nothing else running,
/// before who waits for it is told that it did not come.
pub const MISSING_CHECK_MS: i64 = 15 * 60_000;

/// `PullRequestService` as the agents' tools ask it: a method of the web app's
/// `pullRequests.*` by name, with that method's payload, answered or refused as
/// there. Implemented by `talia-pull-requests`.
///
/// [`WATCHED_DETAIL`] is besides those.
#[async_trait]
pub trait PullRequestActions: Send + Sync {
    async fn pull_requests(
        &self,
        method: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value, serde_json::Value>;
}

/// The `issues.*` calls by name, and what only the agents' tools ask besides:
/// `projectScope`, `resolveUrl` and `linkMetadata`. A failure is the error as
/// a client reads it. `talia-issues`.
#[async_trait]
pub trait IssueActions: Send + Sync {
    async fn issues(
        &self,
        method: &str,
        input: serde_json::Value,
    ) -> Result<serde_json::Value, serde_json::Value>;
}

/// Stopping an agent that ignored Stop (`ThreadManagementService.forceStopThread`),
/// for `t3_thread_force_stop`. Implemented by `talia-cmd-control`.
#[async_trait]
pub trait ThreadForceStop: Send + Sync {
    /// Upstream's `{outcome, sharedWithThreadIds}`, unless a newer run than
    /// `run_id` has started.
    async fn force_stop(
        &self,
        thread_id: ThreadId,
        run_id: RunId,
    ) -> Result<serde_json::Value, ForceStopRefusal>;
}

/// Why [`ThreadForceStop`] did not, in upstream's words.
#[derive(Debug, thiserror::Error)]
pub enum ForceStopRefusal {
    #[error("{0}")]
    Superseded(String),
    #[error("{0}")]
    Failed(String),
}

/// The names this server knows that say whose it is: of its projects, threads,
/// accounts and machines, for a text that must hold none. Not upstream's.
/// `talia-report-names`.
#[async_trait]
pub trait PrivateNames: Send + Sync {
    /// All of them, or none at all: a list that could not be read is an error.
    async fn names(&self) -> Result<Vec<String>, Cause>;
}

/// Whether agents are offered `t3_feedback`, and clients the capability
/// `agentFeedback`. Off, because the web app's card asks whether to send the
/// report to the T3 team and says it was sent, in words talia cannot change,
/// and talia sends nothing to anybody. Switch it on once there is a place to
/// send to.
pub const AGENT_FEEDBACK_OFFERED: bool = false;

/// Reports about the app that an agent writes (`FeedbackService.submit`), for
/// `t3_feedback`. Implemented by `talia-feedback`.
#[async_trait]
pub trait AgentFeedback: Send + Sync {
    /// [`AGENT_FEEDBACK_OFFERED`], unless a test switched it on.
    fn offered(&self) -> bool;

    /// Upstream's answer: a stored report, or that a card waits for the user.
    async fn submit(&self, draft: FeedbackDraft) -> Result<serde_json::Value, FeedbackRefusal>;
}

/// One call of [`AgentFeedback::submit`].
#[derive(Debug, Clone)]
pub struct FeedbackDraft {
    /// The tool's arguments.
    pub input: serde_json::Value,
    /// The thread of the calling agent.
    pub thread: Option<FeedbackThread>,
    /// `t3 feedback` asks.
    pub from_cli: bool,
    /// Every tool this server has, which a report may name.
    pub tool_names: Vec<String>,
}

/// What a report needs to know of its thread.
#[derive(Debug, Clone)]
pub struct FeedbackThread {
    pub id: ThreadId,
    pub active_run_id: Option<RunId>,
    /// Words that no report may hold: the project's and thread's names and places.
    pub private: Vec<String>,
}

/// Why no report was made, in upstream's words.
#[derive(Debug, thiserror::Error)]
pub enum FeedbackRefusal {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Failed(String),
}

/// A page to draw for an agent: HTML that brings everything with it.
#[derive(Clone, Debug)]
pub struct PageToDraw {
    pub html: String,
    /// Put behind the page's address, where its bootstrap reads the theme.
    pub fragment: String,
}

/// Something a drawn page or its browser said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageMessage {
    /// `log`, `info`, `warning` or `error`.
    pub level: &'static str,
    pub text: String,
}

/// A screenshot of a page.
#[derive(Clone, Debug)]
pub struct PagePicture {
    /// PNG, in base64.
    pub png: String,
    pub content_height: u32,
    /// What the picture shows of it.
    pub captured_height: u32,
    pub console: Vec<PageMessage>,
}

/// Why a page was not drawn, in words for the agent.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PageNotDrawn(pub String);

/// Draws an agent's page (`htmlRender/`), without a browser and in a process of its own: the page
/// gets no file of this machine and nothing of any network. Every call ends by itself.
/// `talia-pages`.
#[async_trait]
pub trait PageRenderer: Send + Sync {
    /// The page `width` CSS pixels wide, for a `light` or a dark viewer.
    async fn picture(
        &self,
        page: PageToDraw,
        width: u32,
        light: bool,
    ) -> Result<PagePicture, PageNotDrawn>;

    /// The page's height at each of `widths`, as `(width, height)`. `None`
    /// where the page cannot be measured in time.
    async fn heights(&self, page: PageToDraw, widths: &[u32]) -> Option<Vec<(u32, u32)>>;
}
