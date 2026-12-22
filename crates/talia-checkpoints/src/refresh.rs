//! What clients see of a thread's folder, read again after a run's capture
//! (`RunFinalizationService.ts`): the file index, the git status, the pull
//! request of the branch and a first remote of the project.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::{StreamExt, stream};
use talia_app::Want;
use talia_kernel::{CheckedOut, FileIndex, ProjectFolders, ThreadShells, VcsStatusRefresh};
use talia_model::{ProjectId, RunId, ThreadId};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// How many tracked repositories are read at once.
const REPOSITORIES_AT_ONCE: usize = 4;

/// Who is told after a run. Each may be absent.
#[derive(Clone)]
pub struct RefreshPorts {
    pub status: Want<dyn VcsStatusRefresh>,
    pub files: Want<dyn FileIndex>,
    pub projects: Want<dyn ProjectFolders>,
    pub shells: Want<dyn ThreadShells>,
}

impl Default for RefreshPorts {
    /// Nobody is told.
    fn default() -> Self {
        Self {
            status: Want::absent(),
            files: Want::absent(),
            projects: Want::absent(),
            shells: Want::absent(),
        }
    }
}

/// A run whose capture ended.
pub(crate) struct AfterCapture {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    /// The folder the run worked in.
    pub cwd: String,
    /// The folders of the tracked repositories it has a checkpoint of.
    pub repositories: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Repositories(ThreadId),
    Identity(ProjectId),
    PullRequest(String),
}

/// One thing that is read again, now or after what reads it now.
#[derive(Default)]
struct Latest {
    running: tokio::sync::Mutex<()>,
    asked: AtomicU64,
}

/// The refreshes that run. The thread's next turn does not wait for them: they
/// change only what is shown. Clones share them.
#[derive(Clone)]
pub struct Refreshes {
    ports: RefreshPorts,
    running: TaskTracker,
    stop: CancellationToken,
    latest: Arc<Mutex<HashMap<Key, Arc<Latest>>>>,
}

impl Refreshes {
    pub fn new(ports: RefreshPorts) -> Self {
        Self {
            ports,
            running: TaskTracker::new(),
            stop: CancellationToken::new(),
            latest: Arc::default(),
        }
    }

    pub(crate) fn wanted(&self) -> bool {
        self.ports.status.get().is_some() || self.ports.files.get().is_some()
    }

    /// Never takes the place of one that runs: with turns back to back, none
    /// would come to publish anything.
    pub(crate) fn start(&self, run: AfterCapture) {
        let refreshes = self.clone();
        self.spawn(async move { refreshes.after(run).await });
    }

    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let stop = self.stop.clone();
        self.running.spawn(async move {
            stop.run_until_cancelled(work).await;
        });
    }

    /// Runs `work` when nothing else reads the same. Of those that wait only
    /// the newest runs, which reads what the others would have.
    fn newest(&self, key: Key, work: impl Future<Output = ()> + Send + 'static) {
        let latest = {
            let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(latest.entry(key).or_default())
        };
        let asked = latest.asked.fetch_add(1, Ordering::SeqCst) + 1;
        self.spawn(async move {
            let _running = latest.running.lock().await;
            if latest.asked.load(Ordering::SeqCst) == asked {
                work.await;
            }
        });
    }

    async fn after(&self, run: AfterCapture) {
        let AfterCapture {
            thread_id,
            run_id,
            cwd,
            repositories,
        } = run;
        self.repositories(&thread_id, repositories);
        let index = async {
            if let Some(files) = self.ports.files.get() {
                files.refresh_after_run(&cwd).await;
            }
        };
        let status = async {
            match self.ports.status.get() {
                Some(status) => Some(status.refresh_local_status(&cwd).await),
                None => None,
            }
        };
        let ((), local) = tokio::join!(index, status);
        let local = match local {
            Some(Ok(local)) => local,
            Some(Err(error)) => {
                tracing::warn!(
                    cwd,
                    error = &*error as &dyn std::error::Error,
                    "failed to refresh the workspace after a checkpoint"
                );
                return;
            }
            None => return,
        };
        let Some(shells) = self.ports.shells.get() else {
            return;
        };
        let thread = match shells.thread_shells(std::slice::from_ref(&thread_id)).await {
            Ok(shells) => shells.into_iter().next(),
            Err(error) => {
                tracing::warn!(
                    cwd,
                    error = &*error as &dyn std::error::Error,
                    "failed to refresh the workspace after a checkpoint"
                );
                return;
            }
        };
        let Some(thread) = thread else {
            return;
        };
        // Asking the forge can take minutes, so nothing waits for these two.
        self.identity(thread.project_id.clone());
        let branch = thread.branch.as_ref().map(|branch| branch.as_str());
        if pull_request_is_due(&local, branch, thread.active_run_id.as_ref(), &run_id) {
            self.pull_request(cwd);
        }
    }

    fn repositories(&self, thread_id: &ThreadId, folders: Vec<String>) {
        let Some(status) = self.ports.status.get().map(Arc::clone) else {
            return;
        };
        if folders.is_empty() {
            return;
        }
        let thread = thread_id.clone();
        self.newest(Key::Repositories(thread_id.clone()), async move {
            let read = |cwd: String| {
                let (status, thread) = (Arc::clone(&status), thread.clone());
                async move {
                    if let Err(error) = status.refresh_local_status(&cwd).await {
                        tracing::warn!(
                            %thread,
                            cwd,
                            error = &*error as &dyn std::error::Error,
                            "failed to refresh repository status after run completion"
                        );
                    }
                }
            };
            let reads = stream::iter(folders).map(read);
            reads
                .buffer_unordered(REPOSITORIES_AT_ONCE)
                .collect::<()>()
                .await;
        });
    }

    /// A run can add the first remote, which "no repository" would hide.
    fn identity(&self, project_id: ProjectId) {
        let Some(projects) = self.ports.projects.get().map(Arc::clone) else {
            return;
        };
        self.newest(Key::Identity(project_id.clone()), async move {
            if let Err(error) = projects.notice_repository(&project_id).await {
                tracing::warn!(
                    %project_id,
                    error = &*error as &dyn std::error::Error,
                    "failed to refresh repository identity after run completion"
                );
            }
        });
    }

    fn pull_request(&self, cwd: String) {
        let Some(status) = self.ports.status.get().map(Arc::clone) else {
            return;
        };
        self.newest(Key::PullRequest(cwd.clone()), async move {
            if let Err(error) = status.refresh_pull_request_status(&cwd).await {
                tracing::warn!(
                    cwd,
                    error = &*error as &dyn std::error::Error,
                    "failed to refresh pull request status after run completion"
                );
            }
        });
    }

    /// Ends those that run.
    pub async fn stop(&self) {
        self.stop.cancel();
        self.running.close();
        self.running.wait().await;
    }
}

/// `shouldRefreshPullRequestStatus`: the run may have changed the pull request
/// of the thread's branch, and no newer run is at work.
fn pull_request_is_due(
    local: &CheckedOut,
    thread_branch: Option<&str>,
    active_run: Option<&RunId>,
    completed: &RunId,
) -> bool {
    local.ref_name.is_some()
        && !local.is_default_ref
        && thread_branch == local.ref_name.as_deref()
        && active_run.is_none_or(|active| active == completed)
}
