//! The sign-in a thread's card runs (`provider.mcpSignIn.*`): this server's own
//! for what the gateway serves, or else the agent's.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::Value;
use talia_app::{RpcError, RpcRequest};
use talia_contracts::McpServerTransport;
use talia_contracts_rpc::{
    ProviderMcpSignInCompleteInput, ProviderMcpSignInCompleteResult, ProviderMcpSignInStartInput,
    ProviderMcpSignInStartResult, SignInUrl,
};
use talia_kernel::RecordFilter;
use talia_model::{ProviderThread, RecordField};
use talia_prims::clock::timeout;
use talia_provider::{AdapterError, McpServer, McpSignInError, SessionRuntime};

use super::{Asked, SignIns, answer, payload, refused};
use crate::gateway;
use crate::outbound;

const ENDED: &str = "The agent session has ended. Send a message, then sign in again.";
/// How long a running session gets to connect a server again. Claude's own
/// request has no limit, and a sign-in in Settings asks one session after
/// another.
const RECONNECT: Duration = Duration::from_secs(120);

/// Who runs a sign-in, fixed when it starts, so that completion cannot switch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Owner {
    Server,
    Agent,
}

/// The live session of a card's provider thread.
struct Live {
    thread: ProviderThread,
    runtime: Arc<dyn SessionRuntime>,
}

pub(super) async fn start_rpc(
    sign_ins: Arc<SignIns>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input: ProviderMcpSignInStartInput = payload(request)?;
    let asked = (
        input.thread_id,
        input.provider_thread_id,
        input.server.to_string(),
    );
    let authorization_url = sign_ins.start_for(asked).await?;
    // No page to approve on: the agent holds a sign-in already.
    let signed_in_at = authorization_url
        .is_none()
        .then(|| sign_ins.env.get().now().to_string());
    answer(ProviderMcpSignInStartResult {
        authorization_url,
        signed_in_at,
    })
}

pub(super) async fn complete_rpc(
    sign_ins: Arc<SignIns>,
    request: RpcRequest,
) -> Result<Value, RpcError> {
    let input: ProviderMcpSignInCompleteInput = payload(request)?;
    if input.callback_url.encode_utf16().count() > 16_384 {
        return Err(RpcError::Die("Invalid MCP sign-in request.".to_owned()));
    }
    let asked = (
        input.thread_id,
        input.provider_thread_id,
        input.server.to_string(),
    );
    sign_ins.complete_for(asked, &input.callback_url).await?;
    answer(ProviderMcpSignInCompleteResult {
        signed_in_at: sign_ins.env.get().now().to_string(),
    })
}

/// What the person reads when the agent could not (`toSignInError`). `otherwise`
/// is for a failure whose own words can hold an address or a token, which are
/// neither shown nor logged.
fn failed(asked: &Asked, error: McpSignInError, otherwise: String) -> RpcError {
    let (thread_id, _, server) = asked;
    match error {
        McpSignInError::Refused(detail) => refused(server, detail),
        McpSignInError::Adapter(AdapterError::SessionStopped { .. }) => refused(server, ENDED),
        McpSignInError::Adapter(_) => {
            tracing::warn!(%thread_id, %server, "an agent could not sign an MCP server in");
            refused(server, otherwise)
        }
    }
}

impl SignIns {
    async fn provider_thread(&self, asked: &Asked) -> Option<ProviderThread> {
        let fields = [RecordField::ProviderThreads];
        let reads = self.reads.get();
        let records = reads.thread_records(&asked.0, &fields, RecordFilter::default());
        let threads = records.await.ok()?.provider_threads;
        threads.into_iter().find(|thread| thread.id == asked.1)
    }

    /// The live session of the card's provider thread, when its agent signs MCP
    /// servers in itself (`resolve`).
    async fn agent(&self, asked: &Asked) -> Result<Live, RpcError> {
        let ended = || refused(&asked.2, ENDED);
        let thread = self.provider_thread(asked).await.ok_or_else(ended)?;
        let session = thread.provider_session_id.clone().ok_or_else(ended)?;
        let sessions = self.sessions.get().ok_or_else(ended)?;
        let runtime = sessions.get(&session).await.ok_or_else(ended)?;
        if runtime.mcp_sign_in().is_none() {
            let detail = "This agent can't sign MCP servers in from T3 Code.";
            return Err(refused(&asked.2, detail));
        }
        Ok(Live { thread, runtime })
    }

    /// The server, when this one signs it in for the gateway rather than the
    /// agent (`gatewayTarget`): Labs on now, and the card's provider thread on
    /// the provider instance the gateway routed for.
    async fn gateway_target(&self, asked: &Asked) -> Option<McpServer> {
        let settings = self.settings.get()?.current();
        if !settings.mcp_gateway_enabled {
            return None;
        }
        let provider_thread = self.provider_thread(asked).await?;
        let (thread_id, name) = (&asked.0, asked.2.as_str());
        let instance = &provider_thread.provider_instance_id;
        let routed = self.gateway.get().sign_in_target(thread_id, instance, name);
        let thread = self.reads.get().find_thread(thread_id).await.ok()??;
        let switches = thread.tool_overrides.as_ref().and_then(Option::as_ref);
        let project = thread.project_id.as_str();
        let allows =
            |server: &McpServer| gateway::still_allows(&settings, project, switches, server);
        // A route holds the server as it was configured when the session was
        // prepared. One added since has none yet, and one configured
        // differently since gives way to the server as it is now.
        let server = match routed.filter(|routed| allows(routed)) {
            Some(routed) => routed,
            None => {
                let now = gateway::candidate(&settings, project, switches, name)?;
                if !allows(&now) {
                    return None;
                }
                let now = self.list.get().expanded(vec![now]).await.pop()?;
                now.expanded
            }
        };
        let McpServerTransport::McpHttpTransport(http) = &server.transport else {
            return None;
        };
        outbound::destination(&http.url)?;
        Some(server)
    }

    /// Whether the thread's recorded route to the server still matches what is
    /// configured (`routeCurrent`).
    async fn route_current(&self, asked: &Asked) -> bool {
        let Some(settings) = self.settings.get().map(|reader| reader.current()) else {
            return false;
        };
        let Some(provider_thread) = self.provider_thread(asked).await else {
            return false;
        };
        let instance = &provider_thread.provider_instance_id;
        let gateway = self.gateway.get();
        let Some(routed) = gateway.sign_in_target(&asked.0, instance, &asked.2) else {
            return false;
        };
        let Ok(Some(thread)) = self.reads.get().find_thread(&asked.0).await else {
            return false;
        };
        let switches = thread.tool_overrides.as_ref().and_then(Option::as_ref);
        gateway::still_allows(&settings, thread.project_id.as_str(), switches, &routed)
    }

    /// After a sign-in of this server's (`connectSignedIn`). A server already
    /// routed takes it with its next request, but an agent that failed it at
    /// startup has to connect it again, in the same session. One the agent still
    /// holds itself needs the session reopened through the gateway.
    #[expect(clippy::result_large_err, reason = "an adapter's own error")]
    pub(super) async fn connect_signed_in(&self, asked: &Asked) -> Result<(), McpSignInError> {
        let (thread_id, name) = (&asked.0, asked.2.as_str());
        // A route made for the server as it was configured then would reach
        // the old address.
        if self.gateway.get().routes(thread_id, name) && self.route_current(asked).await {
            // Without a session the next one opens with the sign-in.
            if let Ok(live) = self.agent(asked).await
                && let Some(sign_in) = live.runtime.mcp_sign_in()
            {
                let env = self.env.get();
                let reconnect = sign_in.reconnect(&live.thread, name);
                let done = timeout(&*env.clock, RECONNECT, reconnect).await;
                done.unwrap_or_else(|| {
                    Err(McpSignInError::Refused(format!(
                        "Signed in, but {name} didn't reconnect. Restart the agent session to \
                         use it."
                    )))
                })?;
            }
            return Ok(());
        }
        let thread = self.provider_thread(asked).await;
        if let Some(session) = thread.and_then(|thread| thread.provider_session_id) {
            self.reopen(thread_id, session, name).await;
        }
        Ok(())
    }

    /// Takes back what the missing sign-in left behind for this card
    /// (`signedIn`).
    async fn signed_in_here(&self, asked: &Asked) {
        self.mcp.get().clear_startup_failures(|failure| {
            failure.name == asked.2
                && failure.sign_in.as_ref().is_some_and(|sign_in| {
                    sign_in.thread_id == asked.0 && sign_in.provider_thread_id == asked.1
                })
        });
        self.shown_again(&asked.2).await;
    }

    fn run_by(&self, asked: Asked, owner: Owner) {
        let number = self.starts.fetch_add(1, Ordering::Relaxed);
        self.started().insert(asked, (number, owner));
    }

    /// `provider.mcpSignIn.start`: the page to approve on, or none when the
    /// agent is signed in already.
    async fn start_for(&self, asked: Asked) -> Result<Option<SignInUrl>, RpcError> {
        let _one = self.starting.lock(asked.clone()).await;
        let name = asked.2.clone();
        let unstarted = || format!("Couldn't start the sign-in to {name}.");
        let page = |url: String| SignInUrl::try_from(url).map_err(|_| refused(&name, unstarted()));
        if let Some(server) = self.gateway_target(&asked).await {
            match self.oauth.start(&server).await {
                Ok(url) => {
                    let url = page(url)?;
                    self.run_by(asked, Owner::Server);
                    return Ok(Some(url));
                }
                // Refused where the server sends its sign-in: nothing else may
                // sign it in either.
                Err(failure) if failure.untrusted => {
                    return Err(refused(&name, failure.detail));
                }
                // This server cannot sign it in. The agent's own sign-in still
                // may, and the server then stays the agent's.
                Err(failure) => {
                    if self.agent(&asked).await.is_err() {
                        return Err(refused(&name, failure.detail));
                    }
                }
            }
        }
        let live = self.agent(&asked).await?;
        let Some(sign_in) = live.runtime.mcp_sign_in() else {
            return Err(refused(&name, unstarted()));
        };
        let url = sign_in.start(&live.thread, &name).await;
        let url = url.map_err(|error| failed(&asked, error, unstarted()))?;
        let url = url.map(page).transpose()?;
        self.run_by(asked.clone(), Owner::Agent);
        if url.is_none() {
            self.signed_in_here(&asked).await;
        }
        Ok(url)
    }

    /// `provider.mcpSignIn.complete`.
    async fn complete_for(&self, asked: Asked, callback_url: &str) -> Result<(), RpcError> {
        let name = asked.2.as_str();
        let again = || refused(name, format!("Start the sign-in to {name} again."));
        let unfinished = || format!("Couldn't finish the sign-in to {name}.");
        let attempt = self.started().get(&asked).copied().ok_or_else(again)?;
        if attempt.1 == Owner::Agent {
            let live = self.agent(&asked).await?;
            let sign_in = live.runtime.mcp_sign_in().ok_or_else(again)?;
            let done = sign_in.complete(&live.thread, name, callback_url).await;
            done.map_err(|error| failed(&asked, error, unfinished()))?;
            self.signed_in_here(&asked).await;
            return Ok(());
        }
        let forget = || {
            let mut started = self.started();
            if started.get(&asked).is_some_and(|now| now.0 == attempt.0) {
                started.remove(&asked);
            }
        };
        // Labs, the provider instance and the server must all still route
        // through here.
        let Some(server) = self.gateway_target(&asked).await else {
            forget();
            return Err(again());
        };
        (self.oauth.complete(&server, callback_url).await)
            .map_err(|failure| refused(name, failure.detail))?;
        forget();
        self.signed_in_here(&asked).await;
        let connected = self.connect_signed_in(&asked).await;
        connected.map_err(|error| failed(&asked, error, unfinished()))
    }
}
