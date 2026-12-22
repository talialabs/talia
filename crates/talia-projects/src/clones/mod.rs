//! Cloning a repository as a new project (`project/ProjectCloneTracker.ts`):
//! `projectClone.{start,cancel,retry}` and `subscribeProjectClones`.
//!
//! The project is there at once, with an empty folder; git runs beside it and
//! its progress is told to every client. Nothing of this is stored: a server
//! that starts again knows of no clone. The folders are in [`staging`], the git
//! and GitHub work behind the kernel's `RepositoryCloner`.

mod staging;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming, Want};
use talia_contracts::{CommandId, ProjectId, TrimmedNonEmptyString, lit};
use talia_contracts_rpc::{ProjectMutationProjectCreate, ProjectMutationProjectUpdate};
use talia_kernel::{
    CloneProgress, CloneSource, Env, ProjectClones, RepositoryCloner, VcsStatusRefresh,
};
use talia_prims::DateTimeUtc;
use talia_prims::js::utf16_len;
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle};
use tokio_util::sync::CancellationToken;

use crate::error::ProjectError;
use crate::paths;
use crate::service::Projects;
use staging::Staging;

/// A finished clone stays listed this long.
const DONE_RETENTION: Duration = Duration::from_secs(30);
/// Git prints nothing while a transfer waits on the network, and the system can
/// take a quarter of an hour to give up on it.
const STALL_AFTER: Duration = Duration::from_secs(20);
const DETAIL_MAX: usize = 200;
const ERROR_MAX: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Running,
    Done,
    Failed,
    Cancelled,
}

/// `ProjectCloneSnapshot`, in its schema's order.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    project_id: String,
    remote_url: String,
    destination_path: String,
    repository: Value,
    phase: Phase,
    stage: &'static str,
    percent: Option<u8>,
    detail: Option<String>,
    stalled: bool,
    error: Option<String>,
    started_at: String,
    ended_at: Option<String>,
    sequence: u64,
}

struct Running {
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

struct Tracked {
    snapshot: Snapshot,
    source: CloneSource,
    subdirectory: Option<String>,
    /// Which of the clones of this entry, so that an ended one writes nothing
    /// into the next.
    attempt: u64,
    running: Option<Running>,
    /// Takes a finished clone off the list.
    forgetting: Option<AbortHandle>,
}

#[derive(Default)]
struct State {
    /// In the order clients list them.
    tracked: Vec<Tracked>,
    sequence: u64,
    attempts: u64,
}

impl State {
    fn find(&mut self, project_id: &str) -> Option<&mut Tracked> {
        self.tracked
            .iter_mut()
            .find(|tracked| tracked.snapshot.project_id == project_id)
    }

    fn take(&mut self, project_id: &str) -> Option<Tracked> {
        let at = self
            .tracked
            .iter()
            .position(|tracked| tracked.snapshot.project_id == project_id)?;
        let tracked = self.tracked.remove(at);
        if let Some(forgetting) = &tracked.forgetting {
            forgetting.abort();
        }
        Some(tracked)
    }
}

pub(crate) struct Clones {
    projects: Arc<Projects>,
    cloner: Want<dyn RepositoryCloner>,
    status: Want<dyn VcsStatusRefresh>,
    env: Need<Env>,
    /// Start, cancel, retry and discard go one at a time.
    actions: tokio::sync::Mutex<()>,
    state: Mutex<State>,
    shown: watch::Sender<Vec<Value>>,
}

/// `ProjectCloneStartInput`, the parts the tracker reads itself.
struct Start {
    project_id: ProjectId,
    title: TrimmedNonEmptyString,
    provider: String,
    subdirectory: Option<String>,
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn refused(operation: &str, provider: &str, detail: &str) -> Value {
    json!({
        "_tag": "SourceControlRepositoryError",
        "provider": provider,
        "operation": operation,
        "detail": detail,
    })
}

fn in_progress(provider: &str) -> Value {
    refused(
        "cloneRepository",
        provider,
        "A clone into this destination is already in progress.",
    )
}

fn not_created(error: &ProjectError) -> Value {
    json!({
        "_tag": "OrchestrationDispatchCommandError",
        "message": "Failed to create clone project.",
        "cause": error.defect().into_value(),
    })
}

fn unavailable() -> Value {
    json!({
        "_tag": "OrchestrationDispatchCommandError",
        "message": "Cloning is not available on this server.",
    })
}

/// `clampText`.
fn clamped(text: &str, limit: usize) -> String {
    if utf16_len(text) <= limit {
        return text.to_owned();
    }
    format!("{}…", talia_vcs::cut_graphemes(text, limit - 1))
}

/// The folder of the project once cloned (`finishClone`): `subdirectory` of the
/// destination when the checkout has it.
fn project_root(destination: &Path, subdirectory: Option<&str>) -> String {
    let destination = destination.to_string_lossy().into_owned();
    let Some(subdirectory) = subdirectory else {
        return destination;
    };
    let nested = paths::resolve(&destination, subdirectory);
    match paths::is_within(&nested, &destination) && Path::new(&nested).is_dir() {
        true => nested,
        false => destination,
    }
}

impl Clones {
    pub(crate) fn new(
        projects: Arc<Projects>,
        cloner: Want<dyn RepositoryCloner>,
        status: Want<dyn VcsStatusRefresh>,
        env: Need<Env>,
    ) -> Arc<Self> {
        Arc::new(Self {
            projects,
            cloner,
            status,
            env,
            actions: tokio::sync::Mutex::new(()),
            state: Mutex::new(State::default()),
            shown: watch::Sender::new(Vec::new()),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> String {
        let millis = self.env.get().clock.now_millis();
        DateTimeUtc::from_millis(millis).map_or_else(String::new, DateTimeUtc::format_iso)
    }

    /// Tells the clients the list. Held: the state, so that lists go out in
    /// the order they were made.
    fn publish(&self, state: &State) {
        let list = state
            .tracked
            .iter()
            .filter_map(|tracked| serde_json::to_value(&tracked.snapshot).ok())
            .collect();
        self.shown.send_replace(list);
    }

    /// Changes the clone of `project_id`, if `attempt` is still the one there.
    fn modify(&self, project_id: &str, attempt: u64, change: impl FnOnce(&mut Snapshot)) -> bool {
        let mut state = self.state();
        let sequence = state.sequence + 1;
        let Some(tracked) = state.find(project_id).filter(|t| t.attempt == attempt) else {
            return false;
        };
        change(&mut tracked.snapshot);
        tracked.snapshot.sequence = sequence;
        state.sequence = sequence;
        self.publish(&state);
        true
    }

    fn remove(&self, project_id: &str) {
        let mut state = self.state();
        if state.take(project_id).is_some() {
            self.publish(&state);
        }
    }

    /// Whether a running clone is making `destination`.
    fn is_cloning_into(&self, destination: &Path) -> bool {
        self.state().tracked.iter().any(|tracked| {
            tracked.snapshot.phase == Phase::Running && tracked.source.destination == destination
        })
    }

    async fn left_over(&self, destination: PathBuf) {
        if !self.is_cloning_into(&destination) {
            let taken = tokio::task::spawn_blocking(move || {
                staging::remove_left_over(&destination);
            });
            if let Err(error) = taken.await {
                tracing::warn!(%error, "could not look for what a clone left");
            }
        }
    }

    pub(crate) async fn start(self: Arc<Self>, input: Value) -> Result<Value, Value> {
        let read: Option<Start> = (|| {
            Some(Start {
                project_id: ProjectId::new(input["projectId"].as_str()?).ok()?,
                title: TrimmedNonEmptyString::new(input["title"].as_str()?).ok()?,
                provider: input["provider"].as_str().unwrap_or("unknown").to_owned(),
                subdirectory: input["subdirectory"].as_str().map(str::to_owned),
            })
        })();
        let (Some(start), Some(cloner)) = (read, self.cloner.get().cloned()) else {
            return Err(unavailable());
        };
        let _one = self.actions.lock().await;
        let typed = input["destinationPath"].as_str().unwrap_or_default();
        if !typed.trim().is_empty() {
            self.left_over(cloner.resolve_destination(typed)).await;
        }
        let source = cloner.prepare(&input).await?;
        let destination = source.destination.clone();
        let requested = start.project_id.as_str().to_owned();
        let shown = (source.shown_url.clone(), source.repository.clone());
        self.claim(&start, source)?;
        // Listed before the project is, so that no thread starts in it.
        let project_id = match self.create(&start, &destination).await {
            Ok(()) => requested,
            Err(Ok(owner)) => match self.move_claim(&requested, &owner) {
                true => owner,
                false => {
                    self.remove(&requested);
                    return Err(in_progress(&start.provider));
                }
            },
            Err(Err(error)) => {
                self.remove(&requested);
                return Err(not_created(&error));
            }
        };
        self.publish(&self.state());
        self.launch(&project_id);
        Ok(json!({
            "projectId": project_id,
            "cwd": destination.to_string_lossy(),
            "remoteUrl": shown.0,
            "repository": shown.1,
        }))
    }

    /// Takes the destination, unless a clone is running into it or for the
    /// project. A failed or cancelled one left nothing behind.
    fn claim(&self, start: &Start, source: CloneSource) -> Result<(), Value> {
        let project_id = start.project_id.as_str();
        let started_at = self.now();
        let mut state = self.state();
        let stale: Vec<(String, Phase)> = state
            .tracked
            .iter()
            .filter(|tracked| {
                tracked.snapshot.project_id == project_id
                    || tracked.source.destination == source.destination
            })
            .map(|tracked| (tracked.snapshot.project_id.clone(), tracked.snapshot.phase))
            .collect();
        if stale.iter().any(|(_, phase)| *phase == Phase::Running) {
            return Err(in_progress(&start.provider));
        }
        for (stale, _) in stale {
            state.take(&stale);
        }
        state.sequence += 1;
        state.attempts += 1;
        let tracked = Tracked {
            snapshot: Snapshot {
                project_id: project_id.to_owned(),
                remote_url: source.shown_url.clone(),
                destination_path: source.destination.to_string_lossy().into_owned(),
                repository: source.repository.clone(),
                phase: Phase::Running,
                stage: "connecting",
                percent: None,
                detail: None,
                stalled: false,
                error: None,
                started_at,
                ended_at: None,
                sequence: state.sequence,
            },
            source,
            subdirectory: start.subdirectory.clone(),
            attempt: state.attempts,
            running: None,
            forgetting: None,
        };
        state.tracked.push(tracked);
        Ok(())
    }

    /// Makes the project of the clone. `Ok` of the error is the project that
    /// already has the folder.
    async fn create(
        &self,
        start: &Start,
        destination: &Path,
    ) -> Result<(), Result<String, ProjectError>> {
        let id = start.project_id.as_str();
        let text = |error: talia_contracts::BlankStringError| {
            Err(ProjectError::Invalid {
                project_id: id.to_owned(),
                detail: error.to_string(),
            })
        };
        let command_id = CommandId::new(format!("project-clone-create:{id}")).map_err(text)?;
        let workspace_root =
            TrimmedNonEmptyString::new(destination.to_string_lossy().as_ref()).map_err(text)?;
        let input = ProjectMutationProjectCreate {
            r#type: lit::ProjectCreate,
            command_id,
            project_id: start.project_id.clone(),
            title: start.title.clone(),
            workspace_root,
            create_workspace_root_if_missing: Some(Some(true)),
            default_model_selection: None,
            scripts: None,
            tracked_folders: None,
        };
        match self.projects.create(&input).await {
            Ok(_) => Ok(()),
            // A failed clone's project still has its empty folder after a
            // restart forgot the clone: clone for that project.
            Err(ProjectError::Conflict {
                conflicting_project_id,
                ..
            }) => Err(Ok(conflicting_project_id)),
            Err(error) => Err(Err(error)),
        }
    }

    fn move_claim(&self, from: &str, to: &str) -> bool {
        let mut state = self.state();
        if state.find(to).is_some() {
            return false;
        }
        let Some(mut claim) = state.take(from) else {
            return false;
        };
        to.clone_into(&mut claim.snapshot.project_id);
        state.tracked.push(claim);
        true
    }

    /// Starts git for a claimed clone.
    fn launch(self: &Arc<Self>, project_id: &str) {
        let mut state = self.state();
        let Some(tracked) = state.find(project_id) else {
            return;
        };
        let cancel = CancellationToken::new();
        let (source, subdirectory) = (tracked.source.clone(), tracked.subdirectory.clone());
        let task = tokio::spawn(Arc::clone(self).run(
            project_id.to_owned(),
            tracked.attempt,
            source,
            subdirectory,
            cancel.clone(),
        ));
        tracked.running = Some(Running { cancel, task });
    }

    async fn run(
        self: Arc<Self>,
        project_id: String,
        attempt: u64,
        source: CloneSource,
        subdirectory: Option<String>,
        cancel: CancellationToken,
    ) {
        let cloned = self
            .clone_and_move(&project_id, attempt, &source, &cancel)
            .await;
        match cloned {
            Ok(()) => {
                // From here on a cancel waits and finds the checkout done.
                self.settle(&project_id, &source.destination, subdirectory.as_deref())
                    .await;
                self.finish(&project_id, attempt, Phase::Done, None);
            }
            Err(_) if cancel.is_cancelled() => {
                self.finish(&project_id, attempt, Phase::Cancelled, None);
            }
            Err(error) => self.finish(&project_id, attempt, Phase::Failed, Some(&error)),
        }
    }

    /// Git into a folder of its own, and what it made into the destination.
    /// That folder is gone when this returns.
    async fn clone_and_move(
        &self,
        project_id: &str,
        attempt: u64,
        source: &CloneSource,
        cancel: &CancellationToken,
    ) -> Result<(), String> {
        let cannot = || "The repository could not be cloned.".to_owned();
        let cloner = self.cloner.get().ok_or_else(cannot)?;
        let id = self.env.get().uuids.v4();
        let destination = source.destination.clone();
        let staging = tokio::task::spawn_blocking(move || Staging::new(&destination, &id))
            .await
            .map_err(|_| cannot())?
            .map_err(|_| cannot())?;
        let folder = staging.repository();
        let (sender, mut progress) = mpsc::unbounded_channel();
        let cloning = cloner.clone_to(source, &folder, sender, cancel.clone());
        let done = self
            .follow(project_id, attempt, cloning, &mut progress)
            .await;
        let destination = source.destination.clone();
        tokio::task::spawn_blocking(move || {
            let moved = done.and_then(|()| staging.move_up(&destination));
            staging.remove();
            moved
        })
        .await
        .map_err(|_| cannot())?
    }

    /// Shows git's progress while it runs, and says when it has been quiet.
    async fn follow(
        &self,
        project_id: &str,
        attempt: u64,
        cloning: impl Future<Output = Result<(), String>>,
        progress: &mut mpsc::UnboundedReceiver<CloneProgress>,
    ) -> Result<(), String> {
        let clock = Arc::clone(&self.env.get().clock);
        let mut quiet = clock.sleep(STALL_AFTER);
        let mut stalled = false;
        let mut cloning = std::pin::pin!(cloning);
        loop {
            tokio::select! {
                biased;
                Some(update) = progress.recv() => {
                    self.show(project_id, attempt, update);
                    quiet = clock.sleep(STALL_AFTER);
                    stalled = false;
                }
                done = &mut cloning => {
                    while let Ok(update) = progress.try_recv() {
                        self.show(project_id, attempt, update);
                    }
                    return done;
                }
                () = &mut quiet, if !stalled => {
                    stalled = true;
                    self.modify(project_id, attempt, |snapshot| snapshot.stalled = true);
                }
            }
        }
    }

    fn show(&self, project_id: &str, attempt: u64, update: CloneProgress) {
        self.modify(project_id, attempt, |snapshot| {
            snapshot.stage = update.stage;
            snapshot.percent = update.percent;
            snapshot.detail = update.detail.map(|detail| clamped(&detail, DETAIL_MAX));
            snapshot.stalled = false;
        });
    }

    /// Puts the cloned project on its folder (`finishClone`). Best effort: the
    /// checkout is there whatever happens here.
    async fn settle(&self, project_id: &str, destination: &Path, subdirectory: Option<&str>) {
        let destination = destination.to_owned();
        let subdirectory = subdirectory.map(str::to_owned);
        let found = tokio::task::spawn_blocking(move || {
            project_root(&destination, subdirectory.as_deref())
        });
        let Ok(root) = found.await else {
            return;
        };
        // What was known is of an empty folder.
        self.projects.identities.invalidate(&[&root]);
        let update = (|| {
            Some(ProjectMutationProjectUpdate {
                r#type: lit::ProjectUpdate,
                command_id: CommandId::new(format!("project-clone-done:{project_id}")).ok()?,
                project_id: ProjectId::new(project_id).ok()?,
                title: None,
                workspace_root: Some(Some(TrimmedNonEmptyString::new(root.as_str()).ok()?)),
                default_model_selection: None,
                auto_pull: None,
                project_icon: None,
                favicon_path: None,
                default_thread_env_mode: None,
                scripts: None,
                tracked_folders: None,
                pinned: None,
                archived: None,
                track_folders: None,
                untrack_folders: None,
            })
        })();
        let Some(update) = update else {
            return;
        };
        match self.projects.update(&update).await {
            Ok(row) => {
                self.projects.identities.invalidate(&[&row.workspace_root]);
                self.projects.identities.available(&row.workspace_root);
            }
            Err(error) => {
                tracing::warn!(%error, project_id, "could not settle a cloned project");
                return;
            }
        }
        if let Some(status) = self.status.get()
            && let Err(error) = status.refresh_local_status(&root).await
        {
            tracing::warn!(%error, %root, "could not read the status of a clone");
        }
    }

    fn finish(self: &Arc<Self>, project_id: &str, attempt: u64, phase: Phase, error: Option<&str>) {
        let ended_at = self.now();
        let changed = self.modify(project_id, attempt, |snapshot| {
            snapshot.phase = phase;
            snapshot.ended_at = Some(ended_at);
            if phase == Phase::Done {
                snapshot.percent = Some(100);
            }
            snapshot.stalled = false;
            snapshot.error = error.map(|error| clamped(error, ERROR_MAX));
        });
        if changed && phase == Phase::Done {
            self.forget_later(project_id, attempt);
        }
    }

    fn forget_later(self: &Arc<Self>, project_id: &str, attempt: u64) {
        let slept = self.env.get().clock.sleep(DONE_RETENTION);
        let mut state = self.state();
        let Some(tracked) = state.find(project_id).filter(|t| t.attempt == attempt) else {
            return;
        };
        let (clones, project_id) = (Arc::downgrade(self), project_id.to_owned());
        let task = tokio::spawn(async move {
            slept.await;
            let Some(clones) = clones.upgrade() else {
                return;
            };
            let mut state = clones.state();
            if state
                .find(&project_id)
                .is_some_and(|t| t.attempt == attempt)
            {
                state.take(&project_id);
                clones.publish(&state);
            }
        });
        tracked.forgetting = Some(task.abort_handle());
    }

    /// Ends a running clone and waits until its folder is gone.
    async fn stop(running: Running) {
        running.cancel.cancel();
        if let Err(error) = running.task.await {
            tracing::warn!(%error, "a clone ended badly");
        }
    }

    pub(crate) async fn cancel(&self, project_id: &str) -> bool {
        let _one = self.actions.lock().await;
        let running = self
            .state()
            .find(project_id)
            .filter(|tracked| tracked.snapshot.phase == Phase::Running)
            .and_then(|tracked| tracked.running.take());
        let Some(running) = running else {
            return false;
        };
        Self::stop(running).await;
        true
    }

    pub(crate) async fn retry(self: Arc<Self>, project_id: &str) -> Result<bool, Value> {
        let _one = self.actions.lock().await;
        let destination = self
            .state()
            .find(project_id)
            .filter(|t| matches!(t.snapshot.phase, Phase::Failed | Phase::Cancelled))
            .map(|tracked| tracked.source.destination.clone());
        let Some(destination) = destination else {
            return Ok(false);
        };
        self.left_over(destination.clone()).await;
        let refuse = |detail: &str| refused("discardClone", "unknown", detail);
        let uninspected = || refuse("The clone destination could not be inspected.");
        let empty = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&destination)?;
            Ok::<_, std::io::Error>(std::fs::read_dir(&destination)?.next().is_none())
        });
        let empty = empty.await.map_err(|_| uninspected())?;
        if !empty.map_err(|_| uninspected())? {
            return Err(refuse(
                "Destination path contains files that are not from the clone.",
            ));
        }
        let started_at = self.now();
        {
            let mut state = self.state();
            state.sequence += 1;
            state.attempts += 1;
            let (sequence, attempt) = (state.sequence, state.attempts);
            let Some(tracked) = state.find(project_id) else {
                return Ok(false);
            };
            tracked.attempt = attempt;
            let snapshot = &mut tracked.snapshot;
            snapshot.phase = Phase::Running;
            snapshot.stage = "connecting";
            snapshot.percent = None;
            snapshot.detail = None;
            snapshot.stalled = false;
            snapshot.error = None;
            snapshot.started_at = started_at;
            snapshot.ended_at = None;
            snapshot.sequence = sequence;
            self.publish(&state);
        }
        self.launch(project_id);
        Ok(true)
    }

    /// Stops tracking the clone of a project that was deleted.
    pub(crate) async fn discard(&self, project_id: &str) {
        let _one = self.actions.lock().await;
        let running = self
            .state()
            .find(project_id)
            .and_then(|tracked| tracked.running.take());
        if let Some(running) = running {
            Self::stop(running).await;
        }
        self.remove(project_id);
    }

    /// Ends every clone, so that none leaves its folder behind.
    pub(crate) async fn shutdown(&self) {
        let _one = self.actions.lock().await;
        let running: Vec<Running> = self
            .state()
            .tracked
            .iter_mut()
            .filter_map(|tracked| tracked.running.take())
            .collect();
        for running in &running {
            running.cancel.cancel();
        }
        for running in running {
            Self::stop(running).await;
        }
    }

    /// The clients' list, as it is and as it changes.
    pub(crate) fn watch(&self) -> watch::Receiver<Vec<Value>> {
        self.shown.subscribe()
    }
}

impl ProjectClones for Clones {
    fn refusal(&self, project_id: &talia_model::ProjectId) -> Option<&'static str> {
        let phase = self.state().find(project_id.as_str())?.snapshot.phase;
        match phase {
            Phase::Done => None,
            Phase::Running => Some("The repository is still being cloned."),
            Phase::Failed | Phase::Cancelled => {
                Some("The repository was not cloned. Retry the clone first.")
            }
        }
    }
}

fn project_of(request: &RpcRequest) -> Result<String, RpcError> {
    request.payload["projectId"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| die("no projectId"))
}

/// `projectClone.start`. A client that leaves does not leave it half made.
pub(crate) async fn start(clones: Arc<Clones>, request: RpcRequest) -> Result<Value, RpcError> {
    let task = tokio::spawn(clones.start(request.payload));
    task.await.map_err(die)?.map_err(RpcError::Fail)
}

pub(crate) async fn cancel(clones: Arc<Clones>, request: RpcRequest) -> Result<Value, RpcError> {
    let project_id = project_of(&request)?;
    let task = tokio::spawn(async move { clones.cancel(&project_id).await });
    Ok(json!({ "applied": task.await.map_err(die)? }))
}

pub(crate) async fn retry(clones: Arc<Clones>, request: RpcRequest) -> Result<Value, RpcError> {
    let project_id = project_of(&request)?;
    let task = tokio::spawn(async move { clones.retry(&project_id).await });
    let applied = task.await.map_err(die)?.map_err(RpcError::Fail)?;
    Ok(json!({ "applied": applied }))
}

/// `subscribeProjectClones`: the whole list, then each time it changes. A
/// client that falls behind gets the newest.
pub(crate) struct Subscribe(pub(crate) Arc<Clones>);

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let mut list = self.0.watch();
        loop {
            let now = list.borrow_and_update().clone();
            sink.send(vec![Value::Array(now)]).await?;
            tokio::select! {
                () = request.cancelled.cancelled() => return Ok(()),
                changed = list.changed() => if changed.is_err() {
                    return Ok(());
                },
            }
        }
    }
}
