//! `GET /ws`: upstream's `makeWsRoute`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, FromRequestParts, Request};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use talia_auth::{SessionCheck, TicketUse};
use talia_kernel::Env;
use talia_rpc::{ConnectionContext, Router, RpcUpgrade, close_code};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

pub struct Socket {
    pub methods: Arc<Router>,
    pub sessions: Arc<dyn SessionCheck>,
    pub env: Env,
    /// Cancelled when the server stops.
    pub stopping: CancellationToken,
    /// The sockets that are open.
    pub open: TaskTracker,
}

pub fn route(socket: Socket) -> MethodRouter {
    let socket = Arc::new(socket);
    get(move |request: Request| connect(Arc::clone(&socket), request))
}

async fn connect(server: Arc<Socket>, request: Request) -> Response {
    let (mut parts, _) = request.into_parts();
    let upgrade = match RpcUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade,
        Err(incompatible) => return incompatible.into_response(),
    };
    let mut session = match server
        .sessions
        .authenticate_upgrade(&parts, TicketUse::Rpc)
        .await
    {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    session.client_id = server.env.uuids.v4();
    let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>();
    tracing::debug!(client = %session.client_id, peer = ?peer.map(|peer| peer.0), "socket opens");

    let connection = server.sessions.connected(&session).await;
    let session = Arc::new(session);
    let task = Arc::clone(&server);
    upgrade.on_upgrade(move |socket| {
        let open = task.open.clone();
        open.track_future(async move {
            let ended = connection.ended.clone();
            let stopping = task.stopping.clone();
            let close = async move {
                tokio::select! {
                    () = ended.cancelled() => close_code::NORMAL,
                    () = stopping.cancelled() => close_code::GOING_AWAY,
                }
            };
            let context = ConnectionContext::new().with(Arc::clone(&session));
            socket
                .serve(
                    Arc::clone(&task.methods),
                    context,
                    Arc::clone(&task.env.clock),
                    close,
                )
                .await;
            tracing::debug!(client = %session.client_id, "socket closed");
            drop(connection);
        })
    })
}
