use std::any::Any;

use async_trait::async_trait;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_app::{ClientSession, RpcError};
use talia_contracts::AuthEnvironmentScope as Scope;
use tokio_util::sync::CancellationToken;

/// The route a socket ticket is minted for and shown to (`AuthWebSocketTicketUse`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TicketUse {
    /// The RPC socket, `/ws`.
    Rpc,
    /// Routes that `<img>` and `EventSource` open: they cannot set headers either.
    Media,
}

/// Decides who a request comes from and what they may do. `talia-auth`
/// provides it (`app.needs::<dyn SessionCheck>()`).
///
/// The peer's address is read from the request's extensions as
/// `axum::extract::ConnectInfo<SocketAddr>`, so the listener is served with
/// `into_make_service_with_connect_info::<SocketAddr>()`. Without it a client
/// counts as one with an unknown address.
///
/// A returned [`ClientSession`] has an empty `client_id` (the caller names its
/// connections) and the query of the request without the credentials in it.
/// A returned [`Response`] is complete: status, headers and upstream's error
/// body. Send it as it is.
#[async_trait]
pub trait SessionCheck: Send + Sync {
    /// A protected HTTP route. Reads the cookie or the `Authorization` header.
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response>;

    /// [`authenticate`](Self::authenticate), then the scope the route needs
    /// (`authenticateRawRouteWithScope`).
    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: Scope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        match session.has_scope(scope.as_str()) {
            true => Ok(session),
            false => Err(StatusCode::FORBIDDEN.into_response()),
        }
    }

    /// `/ws` and the media routes: a `wsTicket` in the query, and without one
    /// the same as [`authenticate`](Self::authenticate). Check
    /// `orchestrationProtocol=2` before this, as upstream does (`ws.ts:5092`).
    async fn authenticate_upgrade(
        &self,
        parts: &Parts,
        route: TicketUse,
    ) -> Result<ClientSession, Response>;

    /// Whether `session` may call `method` with `payload`. Call it for every
    /// request before the handler; the error is the method's encoded failure.
    /// A method without a rule is refused.
    fn authorize(
        &self,
        session: &ClientSession,
        method: &str,
        payload: &Value,
    ) -> Result<(), RpcError>;

    /// Marks a socket as open. Call it after `authenticate_upgrade` and before
    /// the upgrade is answered; keep the result as long as the socket lives.
    async fn connected(&self, session: &ClientSession) -> Connection;

    /// As [`connected`](Self::connected) for what is not the client's socket,
    /// such as a request answered at length: its end is watched, and the client
    /// is not marked as connected. Upstream marks only `/ws`.
    async fn watched(&self, session: &ClientSession) -> Connection {
        self.connected(session).await
    }
}

/// An open socket of a session. Dropping it marks the socket as closed.
pub struct Connection {
    /// Cancelled when the session is revoked or expires. Close the socket then:
    /// nothing else ends a socket that is already open.
    pub ended: CancellationToken,
    _open: Box<dyn Any + Send + Sync>,
}

impl Connection {
    /// `open` is dropped with the connection.
    pub fn new(ended: CancellationToken, open: impl Any + Send + Sync) -> Self {
        Self {
            ended,
            _open: Box::new(open),
        }
    }
}
