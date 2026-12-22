//! The seam for signing in to a server (`McpClientOAuth`, `McpSignIn`), which
//! is not built here: whoever builds it provides [`McpSignIns`], and until then
//! no sign-in is held and no server offers one.

use async_trait::async_trait;
use talia_provider::McpServer;

/// What the sign-ins say of a server. The server has its secrets and
/// `${NAME}` references filled in.
#[async_trait]
pub trait McpSignIns: Send + Sync {
    /// Whether a sign-in is held for the server at its current URL; reads only
    /// the store.
    async fn holds_token(&self, server: &McpServer) -> bool;

    /// Whether a server no sign-in is held for asks for one.
    async fn offers_sign_in(&self, server: &McpServer) -> bool;
}
