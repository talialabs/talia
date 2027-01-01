//! The methods and the route this crate adds to the server.

use std::sync::Arc;

use async_trait::async_trait;
use axum::http::Method;
use talia_app::{
    ConfigParts, EnvironmentCapabilities, Feature, FixedConfig, Need, Registry, RpcError,
    RpcRequest, RpcSink, Streaming, Want,
};
use talia_auth::SessionCheck;
use talia_kernel::{Cause, Env, EventSink, LogRuns, ThreadShells, cause};
use talia_model::{ThreadId, ThreadShell};
use talia_store::Store;

use crate::stream::SubscribeShell;
use crate::{ProjectShells, ShellReader, http, listings};

/// The services, which exist once every feature has registered.
#[derive(Clone)]
pub(crate) struct Services {
    pub store: Need<Store>,
    pub events: Need<dyn EventSink>,
    pub env: Need<Env>,
    pub auth: Need<dyn SessionCheck>,
    pub projects: Want<dyn ProjectShells>,
    pub runs: Want<LogRuns>,
}

impl Services {
    pub(crate) fn reader(&self) -> ShellReader {
        let reader = ShellReader::new(
            self.store.get().as_ref().clone(),
            self.projects.get().cloned(),
            self.env.get().clock.clone(),
        );
        reader.with_runs(self.runs.get().cloned())
    }
}

#[async_trait]
impl ThreadShells for Services {
    async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        let shells = self.reader().thread_shells(ids).await.map_err(cause)?;
        let shells = shells.into_iter();
        shells
            .map(|shell| serde_json::from_value(shell.into_value()).map_err(cause))
            .collect()
    }

    async fn listed_rows(&self, ids: &[ThreadId]) -> Result<(Vec<serde_json::Value>, i64), Cause> {
        self.reader().listed_rows(ids).await.map_err(cause)
    }
}

struct Subscribe(Services);

#[async_trait]
impl Streaming for Subscribe {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let subscription = SubscribeShell {
            reader: self.0.reader(),
            events: self.0.events.get().clone(),
        };
        subscription.run(request, sink).await
    }
}

/// The thread list: `subscribeShell`, the listings beside it and the HTTP
/// snapshot.
pub struct ShellFeature;

impl Feature for ShellFeature {
    fn name(&self) -> &'static str {
        "shell"
    }

    fn register(&self, app: &mut Registry) {
        let services = Services {
            store: app.needs::<Store>(),
            events: app.needs::<dyn EventSink>(),
            env: app.needs::<Env>(),
            auth: app.needs::<dyn SessionCheck>(),
            projects: app.wants::<dyn ProjectShells>(),
            runs: app.wants::<LogRuns>(),
        };
        app.provides::<dyn ThreadShells>(Arc::new(services.clone()));
        app.stream("orchestration.subscribeShell", Subscribe(services.clone()));
        listings::register(app, &services);
        app.http(
            Method::GET,
            "/api/orchestration/shell",
            http::route(services),
        );
        // The same names say it before the socket opens, and in the config.
        let flags = ["shellThreadFamilies", "shellOlderSettled"];
        app.slot::<EnvironmentCapabilities>().announce(&flags);
        let mut config = FixedConfig::flags(&["shellResumeCompletionMarker", "threadLinkMetadata"]);
        config.0.extend(FixedConfig::flags(&flags).0);
        app.slot::<ConfigParts>().0.push(Arc::new(config));
    }
}
