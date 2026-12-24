//! Moving a thread to a linked environment: `apps/server/src/peer/handoff` of
//! upstream, both sides of it.
//!
//! Where to look: `source` is what the user and the agent ask for, `depart` the
//! move itself, `receive` the other side; `git` and `scratch` carry the files;
//! `commands` is how the move is written on the thread.

mod commands;
mod conversation;
mod depart;
mod follow;
mod git;
mod receive;
mod refusal;
mod remote;
mod scratch;
mod service;
mod source;

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{EnvironmentCapabilities, Feature, Phase, Registry, RpcError, RpcRequest};
use talia_contracts_rpc::{
    ThreadHandoffAdoptPayload, ThreadHandoffCancelPayload, ThreadHandoffOptionsPayload,
    ThreadHandoffStartPayload,
};
use talia_kernel::{OrchestrationRegistry, ThreadMoves};

use crate::service::{Moves, Services};

pub struct HandoffFeature;

/// The decoded payload. The server has checked it against the contract.
fn input<T: DeserializeOwned>(request: RpcRequest) -> Result<T, RpcError> {
    serde_json::from_value(request.payload).map_err(|error| RpcError::Die(error.to_string()))
}

fn methods(app: &mut Registry, moves: &Moves) {
    let service = moves.clone();
    app.unary("threadHandoff.options", move |request| {
        let moves = service.clone();
        async move {
            let input: ThreadHandoffOptionsPayload = input(request)?;
            let options = moves.options(&input.thread_id).await;
            options.map_err(|refusal| refusal.rpc())
        }
    });
    let service = moves.clone();
    app.unary("threadHandoff.start", move |request| {
        let moves = service.clone();
        async move {
            let input: ThreadHandoffStartPayload = input(request)?;
            let handoff = moves.start(input).await.map_err(|refusal| refusal.rpc())?;
            serde_json::to_value(handoff).map_err(|error| RpcError::Die(error.to_string()))
        }
    });
    let service = moves.clone();
    app.unary("threadHandoff.cancel", move |request| {
        let moves = service.clone();
        async move {
            let input: ThreadHandoffCancelPayload = input(request)?;
            moves.cancel(input).await.map_err(|refusal| refusal.rpc())?;
            Ok::<Value, RpcError>(json!({}))
        }
    });
    let service = moves.clone();
    app.unary("threadHandoff.adopt", move |request| {
        let moves = service.clone();
        async move {
            let input: ThreadHandoffAdoptPayload = input(request)?;
            moves.adopt(input).await.map_err(|refusal| refusal.rpc())?;
            Ok::<Value, RpcError>(json!({}))
        }
    });
}

impl Feature for HandoffFeature {
    fn name(&self) -> &'static str {
        "handoff"
    }

    fn register(&self, app: &mut Registry) {
        let moves = Moves::new(Services {
            options: app.needs(),
            env: app.needs(),
            store: app.needs(),
            environment: app.needs(),
            reads: app.needs(),
            shells: app.needs(),
            dispatcher: app.needs(),
            sink: app.needs(),
            projects: app.needs(),
            uploads: app.needs(),
            scratch: app.wants(),
            settings: app.wants(),
            linked: app.wants(),
            restores: app.wants(),
            imported: app.wants(),
        });
        app.command(commands::UPDATE, Arc::new(commands::Update));
        app.command(commands::RECORD, Arc::new(commands::Record));
        app.command(commands::ADOPT, Arc::new(commands::Adopt));
        app.provides::<dyn ThreadMoves>(Arc::new(moves.clone()));
        app.reactor(Arc::new(follow::Follow(moves.clone())));
        methods(app, &moves);
        let arriving = moves.clone();
        app.on_stop(move || {
            let moves = arriving.clone();
            async move {
                moves.stop_arriving().await;
                Ok(())
            }
        });
        app.on_start(Phase::StartWorkers, move |stop| {
            tokio::spawn(moves.clone().follow(stop));
            async { Ok(()) }
        });
        app.slot::<EnvironmentCapabilities>()
            .announce(&["threadImport", "threadHandoffBlocked"]);
    }
}

#[cfg(test)]
mod depart_tests;
