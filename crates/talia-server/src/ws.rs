//! `GET /ws`: upstream's `makeWsRoute`.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, FromRequestParts, Request};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use talia_app::SocketClosedHook;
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
    /// What the features do when one closed.
    pub closed: Vec<SocketClosedHook>,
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
            for closed in &task.closed {
                closed(&session);
            }
            drop(connection);
        })
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use talia_app::{Feature as _, Registry};
    use talia_prims::{Clock, SystemClock, SystemRandom, Uuids};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

    use super::*;
    use crate::test_session::TestSession;

    #[tokio::test]
    async fn a_closed_socket_is_told_with_its_session() -> anyhow::Result<()> {
        let mut registry = Registry::new();
        TestSession("secret".to_owned()).register(&mut registry);
        let sessions = Arc::new(std::sync::OnceLock::new());
        struct Probe(Arc<std::sync::OnceLock<talia_app::Need<dyn SessionCheck>>>);
        impl talia_app::Feature for Probe {
            fn name(&self) -> &'static str {
                "probe"
            }
            fn register(&self, app: &mut Registry) {
                let _ = self.0.set(app.needs::<dyn SessionCheck>());
            }
        }
        registry.add(&Probe(Arc::clone(&sessions)));
        registry.finish()?;
        let sessions = sessions.get().map(|need| Arc::clone(need.get()));

        let clock: Arc<dyn Clock> = Arc::new(SystemClock::new());
        let (told, mut closed) = mpsc::unbounded_channel();
        let hook: SocketClosedHook = Arc::new(move |session| {
            let _ = told.send((session.session_id.clone(), session.client_id.clone()));
        });
        let socket = Socket {
            methods: Arc::new(Router::new()),
            sessions: sessions.ok_or_else(|| anyhow::anyhow!("no sessions"))?,
            env: Env {
                uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), Arc::clone(&clock))),
                clock,
            },
            stopping: CancellationToken::new(),
            open: TaskTracker::new(),
            closed: vec![hook],
        };
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("ws://{}/ws?orchestrationProtocol=2", listener.local_addr()?);
        let app = axum::Router::new().route("/ws", route(socket));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let mut request = url.into_client_request()?;
        request
            .headers_mut()
            .insert("authorization", "Bearer secret".parse()?);
        let (client, _) = tokio_tungstenite::connect_async(request).await?;
        assert!(closed.try_recv().is_err());

        drop(client);
        let (session, connection) = tokio::time::timeout(Duration::from_secs(20), closed.recv())
            .await?
            .ok_or_else(|| anyhow::anyhow!("never told"))?;
        assert_eq!(session, "test-session");
        assert!(!connection.is_empty());
        Ok(())
    }
}
