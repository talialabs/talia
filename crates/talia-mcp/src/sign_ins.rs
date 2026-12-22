//! The seam for signing in to a server (`McpClientOAuth`, `McpSignIn`), which
//! is not built here: whoever builds it provides [`McpSignIns`], and until then
//! no sign-in is held and no server offers one.

use async_trait::async_trait;
use talia_model::ThreadId;
use talia_provider::{McpServer, Secret};

/// What the sign-ins say of a server. The server has its secrets and
/// `${NAME}` references filled in.
#[async_trait]
pub trait McpSignIns: Send + Sync {
    /// Whether a sign-in is held for the server at its current URL; reads only
    /// the store.
    async fn holds_token(&self, server: &McpServer) -> bool;

    /// Whether a server no sign-in is held for asks for one.
    async fn offers_sign_in(&self, server: &McpServer) -> bool;

    /// The token to reach the server with; `refused` is one it has just turned
    /// down, to be renewed. `None`: the user has to sign in again.
    async fn access_token(&self, server: &McpServer, refused: Option<&Secret>) -> Option<Secret> {
        let _ = (server, refused);
        None
    }

    /// The gateway could not sign a request of the thread in (`handshake`: one
    /// that only says hello, which is not worth a notice in the thread).
    async fn sign_in_required(&self, thread_id: &ThreadId, server: &str, handshake: bool) {
        let _ = (thread_id, server, handshake);
    }

    /// The gateway reached the server for the thread, signed in.
    async fn signed_in(&self, thread_id: &ThreadId, server: &str) {
        let _ = (thread_id, server);
    }
}
