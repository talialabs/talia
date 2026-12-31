//! The server's HTTP API over data that no server runs on, for a command of
//! `talia-cli` to use in its own process. It takes the data's owner lock, opens
//! and migrates the database as a start does, connects the features and runs
//! only their first start hooks: nothing listens, and no worker, provider or
//! sweep starts. What a change leaves to do is done by the next server.

use std::sync::Arc;

use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
use talia_app::{Phase, ServerOptions};
use talia_cli::{Local, LocalError};
use talia_store::Store;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::core::Core;
use crate::features::features;
use crate::front::{self, Stage};
use crate::home::Home;
use crate::options::create_folders;
use crate::run::{Assembled, Owner, assemble, open_store, system_env};

fn failed(error: &dyn std::fmt::Display) -> LocalError {
    LocalError::Failed(error.to_string())
}

/// The database alone, for a command that changes rows and needs no API.
pub(crate) async fn data(options: ServerOptions) -> Result<Store, LocalError> {
    create_folders(&options).map_err(|error| failed(&error))?;
    let (stage, _) = watch::channel(Stage::Opening(None));
    open_store(options, Arc::new(stage), Owner::Command)
        .await
        .map_err(|error| match error {
            talia_store::Error::ServerAlreadyRunning(_) => LocalError::Running(error.to_string()),
            _ => failed(&error),
        })
}

pub(crate) async fn open(options: ServerOptions) -> Result<Local, LocalError> {
    let store = data(options.clone()).await?;
    let core = Core {
        options: Arc::new(options),
        dev: None,
        desktop: None,
        store: store.clone(),
        env: system_env(),
        home: Arc::new(Home::new(false)),
    };
    let mut features = features(false, talia_service::Serves::Nobody);
    // A command starts no agent. With scopes it would do what a server's start
    // does: ask systemd for units and stop what a killed server left. Upstream's
    // command line has no scopes either.
    features.retain(|feature| feature.name() != "agent-scope");
    features.insert(0, Box::new(core));
    let Assembled {
        mut app,
        sessions,
        public,
        ..
    } = assemble(&features, false).map_err(|error| failed(&error))?;
    let stop = CancellationToken::new();
    for (phase, feature, hook) in std::mem::take(&mut app.start) {
        if phase == Phase::Configure {
            hook(stop.clone())
                .await
                .map_err(|error| failed(&format!("Starting {feature} failed: {error}")))?;
        }
    }
    let socket = get(|| async { StatusCode::NOT_FOUND });
    let routes = front::routes(&mut app, socket, &sessions, public);
    Ok(Local {
        routes: Router::new().fallback_service(routes),
        close: Box::pin(async move {
            stop.cancel();
            drop((app, features));
            store.close().await;
        }),
    })
}
