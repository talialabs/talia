//! What the gateway and the servers' list ask of the sign-ins
//! (`McpClientOAuth`). `signin.rs` provides [`McpSignIns`]; tests put fakes in
//! its place.

use async_trait::async_trait;
use talia_contracts::{McpServerTransport, ServerSettings};
use talia_model::ThreadId;
use talia_provider::{McpServer, Secret};

/// A server of the environment about to be, or just, saved by an agent.
pub struct ServerChange<'a> {
    /// The settings before the save.
    pub settings: &'a ServerSettings,
    pub name: &'a str,
    pub previous: Option<&'a McpServerTransport>,
    /// `None` when the server is removed.
    pub next: Option<&'a McpServerTransport>,
    /// The thread of the agent that saves it.
    pub thread: Option<&'a ThreadId>,
}

/// What the sign-ins say of a server. The server has its secrets and
/// `${NAME}` references filled in.
#[async_trait]
pub trait McpSignIns: Send + Sync {
    /// Whether a sign-in is held for the server at its current URL; reads only
    /// the store.
    async fn holds_token(&self, server: &McpServer) -> bool;

    /// Whether a server no sign-in is held for asks for one.
    async fn offers_sign_in(&self, server: &McpServer) -> bool;

    /// The server did not answer the check that followed: ask it anew next
    /// time, in case it comes back with a sign-in.
    fn unanswered(&self, server: &McpServer) {
        let _ = server;
    }

    /// The token to reach the server with; `refused` is one it has just turned
    /// down, to be renewed. `None`: the user has to sign in again.
    ///
    /// Whoever builds this must hold to two things:
    /// - **Only a grant stored for this exact URL and OAuth client** is
    ///   returned. A server's name says nothing: settings can point it at
    ///   another address, which must not get the token.
    /// - **A refresh and the saving of what it gives run in a task of their
    ///   own.** The gateway drops this future when the agent hangs up or the
    ///   route ends, and a refresh token the server has already rotated would
    ///   be lost with it.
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

    /// Before an agent's save (`beforeServerSaved`): a sign-in left over at
    /// the new address is cleared, so that the server saved there does not get
    /// it. The error is what the agent reads.
    async fn before_server_saved(&self, change: &ServerChange<'_>) -> Result<(), String> {
        let _ = change;
        Ok(())
    }

    /// After it (`serverSaved`): the old address is signed out of.
    async fn server_saved(&self, change: &ServerChange<'_>) -> Result<(), String> {
        let _ = change;
        Ok(())
    }

    /// Then the thread hears that the new server wants a sign-in. Telling it
    /// takes the thread's lock, so the caller holds none.
    async fn announce_saved(&self, change: &ServerChange<'_>) {
        let _ = change;
    }
}
