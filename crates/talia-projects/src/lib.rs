//! Projects: their rows and events (`v2/ProjectStore.ts`,
//! `v2/ProjectCommands.ts`), creating, updating and deleting them
//! (`project/ProjectService.ts`), `projects.mutate`, the folders the server
//! manages itself (`project/ManagedProjectFolders.ts`), and what the rest of
//! the server asks about them.

mod actions;
mod arrived;
mod clones;
mod delete;
mod discovery;
mod error;
mod feed;
mod folders;
mod history;
mod http;
mod identity;
mod input;
mod log;
mod managed;
mod monogram;
pub use monogram::count_graphemes as count_monogram_graphemes;
mod names;
mod one_scratch;
mod paths;
mod pictures;
mod plan;
mod rows;
mod rpc;
mod service;
mod welcome;
mod workspace;

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::Method;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, HookError, Phase, Registry, RpcError,
    RpcRequest, RpcSink, ServerOptions, Streaming, WelcomeTargets,
};
use talia_auth::SessionCheck;
use talia_contracts::{OrchestrationProjectShell, Project, RepositoryIdentity};
use talia_kernel::{
    Cause, DeletedContent, Dispatcher, Env, EventSink, ImportedWork, NativeHistory,
    OrchestrationRegistry, ProjectActions, ProjectClones, ProjectFolders, Reads, ScratchFolders,
    ServerLaunches, SettingsReader, SignInGate,
};
use talia_model::ProjectId;
use talia_provider::AdapterCatalog;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::Store;
use tokio::sync::broadcast::error::RecvError;

use clones::Clones;
use managed::{Managed, ManagedConfig};
use workspace::{AdoptFolder, Ports, Workspace};

pub use error::{Defect, Operation, ProjectError};
pub use feed::{Change, FeedError};
pub use managed::GitEnvironment;
pub use rows::{ProjectRow, RowError};
pub use service::{Bootstrapped, Parts, Projects};

#[async_trait]
impl ProjectFolders for Projects {
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause> {
        let row = self
            .row(project_id.as_str())
            .await
            .map_err(talia_kernel::cause)?;
        Ok(row
            .filter(|row| row.deleted_at.is_none())
            .map(|row| row.workspace_root))
    }

    async fn workspace_root_also_deleted(
        &self,
        project_id: &ProjectId,
    ) -> Result<Option<String>, Cause> {
        let row = self.row(project_id.as_str()).await;
        let row = row.map_err(talia_kernel::cause)?;
        Ok(row.map(|row| row.workspace_root))
    }

    async fn is_active_root(&self, root: &str) -> Result<bool, Cause> {
        let row = self.active_by_root(root).await;
        Ok(row.map_err(talia_kernel::cause)?.is_some())
    }

    async fn is_archived(&self, project_id: &ProjectId) -> Result<bool, Cause> {
        let row = self
            .row(project_id.as_str())
            .await
            .map_err(talia_kernel::cause)?;
        Ok(row.is_some_and(|row| row.archived_at.is_some()))
    }

    async fn page(
        &self,
        cursor: usize,
        limit: usize,
    ) -> Result<(Vec<Project>, Option<usize>), Cause> {
        self.page_of(cursor, limit)
            .await
            .map_err(talia_kernel::cause)
    }

    async fn repository_key(&self, folder: &str) -> Option<String> {
        let identity = self.identities.read(folder).await?;
        Some(identity.canonical_key.to_string())
    }

    async fn find_repository(&self, project_id: &ProjectId) {
        match self.workspace_root(project_id).await {
            Ok(Some(root)) => self.identities.find_missing(&root).await,
            Ok(None) => {}
            Err(error) => tracing::warn!(
                %project_id,
                %error,
                "failed to refresh repository identity after run completion"
            ),
        }
    }
}

/// The sidebar's projects.
#[async_trait]
impl ProjectShells for Projects {
    async fn list(&self) -> Result<Vec<OrchestrationProjectShell>, Cause> {
        self.shells().await
    }

    async fn enriched(&self) -> Result<(Vec<OrchestrationProjectShell>, Vec<String>), Cause> {
        self.resolved_shells().await
    }

    fn identify_known(&self, project: &mut OrchestrationProjectShell) {
        self.identify(project);
    }

    async fn identity(&self, workspace_root: &str) -> Option<RepositoryIdentity> {
        self.identities.resolve(workspace_root).await
    }

    async fn refresh_identity(&self, workspace_root: &str) {
        self.identities.invalidate(&[workspace_root]);
        self.identities.resolve(workspace_root).await;
    }

    fn resolutions(&self) -> BoxStream<'static, String> {
        let resolved = self.identities.subscribe();
        futures_util::stream::unfold(resolved, |mut resolved| async {
            loop {
                match resolved.recv().await {
                    Ok(root) => return Some((root, resolved)),
                    // A client that fell behind hears of the folders that come.
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return None,
                }
            }
        })
        .boxed()
    }

    fn changes(&self, after_sequence: i64) -> BoxStream<'static, Result<ProjectChange, Cause>> {
        let identities = Arc::clone(&self.identities);
        Projects::changes(self, after_sequence)
            .map(move |change| {
                change
                    .map(|change| ProjectChange {
                        sequence: change.sequence,
                        project_id: change.project_id,
                        project: change.project.map(|mut project| {
                            let known = identities.available(project.workspace_root.as_str());
                            project.repository_identity = Some(known.identity);
                            project
                        }),
                    })
                    .map_err(talia_kernel::cause)
            })
            .boxed()
    }
}

impl Projects {
    /// Every project event after `after_sequence`, in order and without end.
    pub fn changes(&self, after_sequence: i64) -> BoxStream<'static, Result<Change, FeedError>> {
        feed::follow(
            self.store().clone(),
            self.committed.subscribe(),
            after_sequence,
        )
    }
}

/// `projects.mutate`, `agentSessions.scan`, the first over HTTP as well with the
/// list of projects,
/// `ProjectFolders`, the sidebar's projects and the bootstrap project.
pub struct ProjectsFeature;

/// The folders the server manages: No project threads, new projects and the
/// promotion of a thread's folder.
fn register_managed(app: &mut Registry, projects: &Arc<Projects>) -> Arc<Managed> {
    let managed = Managed::new(
        Arc::clone(projects),
        app.needs::<ServerOptions>(),
        app.needs(),
        app.wants(),
    );
    app.provides::<dyn ScratchFolders>(Arc::clone(&managed) as Arc<dyn ScratchFolders>);
    app.slot::<ConfigParts>()
        .0
        .push(Arc::new(ManagedConfig(Arc::clone(&managed))));
    app.command(
        "thread.project.adopt-folder",
        Arc::new(AdoptFolder(Arc::clone(projects))),
    );
    let service = Arc::clone(&managed);
    app.unary("projects.ensureScratch", move |_| {
        rpc::ensure_scratch(Arc::clone(&service))
    });
    let service = Arc::clone(&managed);
    app.unary("projects.createNew", move |request| {
        rpc::create_new(Arc::clone(&service), request)
    });
    let ports = Ports {
        reads: app.wants(),
        dispatcher: app.wants(),
        tasks: app.wants(),
        imported: app.wants(),
    };
    let workspace = Arc::new(Workspace::new(Arc::clone(&managed), ports));
    let service = Arc::clone(&workspace);
    app.unary("threads.moveWorkspace", move |request| {
        rpc::move_workspace(Arc::clone(&service), request)
    });
    app.unary("projects.createFromThread", move |request| {
        rpc::create_from_thread(Arc::clone(&workspace), request)
    });
    // The first client's config names the folder.
    let first = Arc::clone(&managed);
    app.on_start(Phase::Configure, move |_stop| {
        let managed = Arc::clone(&first);
        async move {
            managed.scratch_root().await;
            Ok(())
        }
    });
    // After the runs are repaired, before anything works or a client reads.
    let service = Arc::clone(&managed);
    let imported = app.wants::<dyn ImportedWork>();
    let (reads, sink) = (app.wants::<dyn Reads>(), app.wants::<dyn EventSink>());
    app.on_start(Phase::RecoverDelegatedTasks, move |_stop| {
        let managed = Arc::clone(&service);
        let (imported, reads, sink) = (imported.clone(), reads.clone(), sink.clone());
        async move {
            let (Some(imported), Some(reads), Some(sink)) =
                (imported.get(), reads.get(), sink.get())
            else {
                return Ok(());
            };
            let merged = one_scratch::merge(&managed, &**imported, &**reads, &**sink).await;
            // Two of them are no reason not to start; the next start tries again.
            if let Err(error) = merged {
                tracing::warn!(%error, "could not merge the imported No project");
            }
            Ok(())
        }
    });
    managed
}

/// Projects cloned from a repository, with their progress.
fn register_clones(app: &mut Registry, projects: &Arc<Projects>) -> Arc<Clones> {
    let clones = Clones::new(Arc::clone(projects), app.wants(), app.wants(), app.needs());
    app.provides::<dyn ProjectClones>(Arc::clone(&clones) as Arc<dyn ProjectClones>);
    let service = Arc::clone(&clones);
    app.unary("projectClone.start", move |request| {
        clones::start(Arc::clone(&service), request)
    });
    let service = Arc::clone(&clones);
    app.unary("projectClone.cancel", move |request| {
        clones::cancel(Arc::clone(&service), request)
    });
    let service = Arc::clone(&clones);
    app.unary("projectClone.retry", move |request| {
        clones::retry(Arc::clone(&service), request)
    });
    app.stream(
        "subscribeProjectClones",
        clones::Subscribe(Arc::clone(&clones)),
    );
    let service = Arc::clone(&clones);
    app.on_stop(move || {
        let clones = Arc::clone(&service);
        async move {
            clones.shutdown().await;
            Ok(())
        }
    });
    clones
}

/// [`ImportWithProgress`] for the sessions a person chose.
struct ImportChosen(history::import::Ports);

#[async_trait]
impl Streaming for ImportChosen {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let import = history::import::stream_chosen(self.0.clone(), request.payload, sink);
        tokio::select! {
            done = import => done,
            () = request.cancelled.cancelled() => Err(RpcError::Interrupted),
        }
    }
}

/// Closing the stream stops the import.
struct ImportWithProgress(history::import::Ports);

#[async_trait]
impl Streaming for ImportWithProgress {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let import = history::import::stream(self.0.clone(), request.payload, sink);
        tokio::select! {
            done = import => done,
            () = request.cancelled.cancelled() => Err(RpcError::Interrupted),
        }
    }
}

impl Feature for ProjectsFeature {
    fn name(&self) -> &'static str {
        "projects"
    }

    fn register(&self, app: &mut Registry) {
        let options = app.needs::<ServerOptions>();
        let projects = Projects::new(Parts {
            store: app.needs::<Store>(),
            env: app.needs(),
            options: options.clone(),
            home: std::env::var("HOME").unwrap_or_default(),
            processes: std::env::vars_os().collect(),
            settings: app.wants(),
            dispatcher: app.wants(),
            forges: app.wants(),
            uploads: app.wants(),
        });
        app.provides::<dyn ProjectFolders>(Arc::clone(&projects) as Arc<dyn ProjectFolders>);
        app.provides::<dyn ProjectShells>(Arc::clone(&projects) as Arc<dyn ProjectShells>);
        app.provides::<Projects>(Arc::clone(&projects));
        let managed = register_managed(app, &projects);
        let clones = register_clones(app, &projects);
        app.provides::<dyn ProjectActions>(Arc::new(actions::Actions {
            projects: Arc::clone(&projects),
            clones: Arc::clone(&clones),
            managed,
        }));
        app.slot::<EnvironmentCapabilities>().announce(&[
            "agentSessionImportProgress",
            "agentSessionList",
            "projectCloneTracking",
            // talia's own: `faviconUpload` of `project.update`.
            "projectIconUploads",
            "projectOrganization",
            "threadProjectFromScratch",
            "threadWorkspaceMoves",
        ]);
        let services = http::Services {
            auth: app.needs::<dyn SessionCheck>(),
            env: app.needs(),
            projects: Arc::clone(&projects),
            clones: Arc::clone(&clones),
        };
        app.http(
            Method::GET,
            "/api/projects",
            http::list_route(services.clone()),
        );
        app.http(
            Method::POST,
            "/api/projects/mutate",
            http::mutate_route(services),
        );
        let (service, cloned) = (Arc::clone(&projects), clones);
        app.unary("projects.mutate", move |request| {
            rpc::mutate(Arc::clone(&service), Arc::clone(&cloned), request)
        });
        let (service, settings) = (Arc::clone(&projects), app.wants::<dyn SettingsReader>());
        app.unary("agentSessions.scan", move |_| {
            history::answer(Arc::clone(&service), settings.clone())
        });
        let import = history::import::Ports {
            projects: Arc::clone(&projects),
            settings: app.wants::<dyn SettingsReader>(),
            reads: app.wants::<dyn Reads>(),
            sink: app.wants::<dyn EventSink>(),
            dispatcher: app.wants::<dyn Dispatcher>(),
            purge: app.wants::<dyn DeletedContent>(),
        };
        let native = history::import::Native {
            env: app.needs::<Env>(),
            reads: app.wants::<dyn Reads>(),
            sink: app.wants::<dyn EventSink>(),
            dispatcher: app.wants::<dyn Dispatcher>(),
            adapters: app.wants::<dyn AdapterCatalog>(),
            sign_ins: app.wants::<dyn SignInGate>(),
        };
        app.provides::<dyn NativeHistory>(Arc::new(native));
        let list = history::list::Ports {
            projects: Arc::clone(&projects),
            settings: app.wants::<dyn SettingsReader>(),
            imported: app.wants::<dyn ImportedWork>(),
        };
        app.unary("agentSessions.list", move |_| {
            history::list::answer(list.clone())
        });
        app.stream("agentSessions.importChosen", ImportChosen(import.clone()));
        app.stream(
            "agentSessions.importWithProgress",
            ImportWithProgress(import.clone()),
        );
        app.unary(
            "agentSessions.import",
            move |request: talia_app::RpcRequest| {
                history::import::answer(import.clone(), request.payload)
            },
        );
        let welcome = Arc::new(welcome::Welcome::default());
        app.provides::<dyn WelcomeTargets>(Arc::clone(&welcome) as Arc<dyn WelcomeTargets>);
        let settings = app.wants::<dyn SettingsReader>();
        let launches = app.wants::<dyn ServerLaunches>();
        app.on_start(Phase::Welcome, move |_stop| {
            let (projects, options) = (Arc::clone(&projects), options.clone());
            let (welcome, settings, launches) =
                (Arc::clone(&welcome), settings.clone(), launches.clone());
            async move {
                if options.get().auto_bootstrap_project_from_cwd {
                    let done = projects
                        .bootstrap_cwd()
                        .await
                        .map_err(|error| HookError::from(Box::new(error)))?;
                    if let Some(done) = done {
                        welcome
                            .open(&projects, &done, settings.get(), launches.get())
                            .await;
                    }
                }
                // Upstream's startup counts its projects through `snapshot`,
                // which looks their repositories up, so that the first client
                // finds them (`recordStartupHeartbeat`).
                if let Err(error) = projects.active().await {
                    tracing::warn!(%error, "failed to read the projects at startup");
                }
                Ok(())
            }
        });
    }
}
