//! Projects: their rows and events (`v2/ProjectStore.ts`,
//! `v2/ProjectCommands.ts`), creating, updating and deleting them
//! (`project/ProjectService.ts`), `projects.mutate`, and what the rest of the
//! server asks about them.

mod delete;
mod error;
mod feed;
mod folders;
mod history;
mod http;
mod identity;
mod log;
mod monogram;
mod paths;
mod plan;
mod rows;
mod rpc;
mod service;

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::Method;
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use talia_app::{EnvironmentCapabilities, Feature, HookError, Phase, Registry, ServerOptions};
use talia_auth::SessionCheck;
use talia_contracts::OrchestrationProjectShell;
use talia_kernel::{Cause, ProjectFolders, SettingsReader};
use talia_model::ProjectId;
use talia_shell::{ProjectChange, ProjectShells};
use talia_store::Store;
use tokio::sync::broadcast::error::RecvError;

pub use error::{Defect, Operation, ProjectError};
pub use feed::{Change, FeedError};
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
        });
        app.provides::<dyn ProjectFolders>(Arc::clone(&projects) as Arc<dyn ProjectFolders>);
        app.provides::<dyn ProjectShells>(Arc::clone(&projects) as Arc<dyn ProjectShells>);
        app.provides::<Projects>(Arc::clone(&projects));
        app.slot::<EnvironmentCapabilities>()
            .announce(&["projectOrganization"]);
        let services = http::Services {
            auth: app.needs::<dyn SessionCheck>(),
            env: app.needs(),
            projects: Arc::clone(&projects),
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
        let service = Arc::clone(&projects);
        app.unary("projects.mutate", move |request| {
            rpc::mutate(Arc::clone(&service), request)
        });
        let (service, settings) = (Arc::clone(&projects), app.wants::<dyn SettingsReader>());
        app.unary("agentSessions.scan", move |_| {
            history::answer(Arc::clone(&service), settings.clone())
        });
        app.on_start(Phase::Welcome, move |_stop| {
            let (projects, options) = (Arc::clone(&projects), options.clone());
            async move {
                if options.get().auto_bootstrap_project_from_cwd {
                    projects
                        .bootstrap_cwd()
                        .await
                        .map_err(|error| HookError::from(Box::new(error)))?;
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
