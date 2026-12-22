//! What a sign-in has to do with a server an agent saves (`saveServer` of
//! `McpSignIn.ts`). A grant is of a name and an address: one left at an address
//! a server moves to or from must not end up with the wrong server.

use std::sync::Arc;
use std::time::Duration;

use talia_contracts::McpServerTransport;
use talia_provider::McpServer;

use super::SignIns;
use crate::gateway::{self, McpGatewayRoutes};
use crate::outbound;
use crate::sign_ins::ServerChange;

/// How long the check whether a saved server wants a sign-in may take.
const STATUS_WAIT: Duration = Duration::from_secs(10);

fn url(transport: &McpServerTransport) -> Option<&str> {
    match transport {
        McpServerTransport::McpHttpTransport(http) => Some(&http.url),
        McpServerTransport::McpStdioTransport(_) => None,
    }
}

impl SignIns {
    /// The server with its `${NAME}` references filled in.
    async fn filled(&self, name: &str, transport: &McpServerTransport) -> Option<McpServer> {
        let server = McpServer {
            name: name.to_owned(),
            transport: transport.clone(),
        };
        let filled = self.list.get().expanded(vec![server]).await.pop();
        filled.map(|server| server.expanded)
    }

    /// `sameAddress`
    async fn same_address(
        &self,
        name: &str,
        left: &McpServerTransport,
        right: &McpServerTransport,
    ) -> bool {
        let (Some(left_url), Some(right_url)) = (url(left), url(right)) else {
            return false;
        };
        if left_url == right_url {
            return true;
        }
        let (left, right) = (
            self.filled(name, left).await,
            self.filled(name, right).await,
        );
        match (left, right) {
            (Some(left), Some(right)) => url(&left.transport) == url(&right.transport),
            _ => false,
        }
    }

    pub(super) async fn clear_left_over(&self, change: &ServerChange<'_>) -> Result<(), String> {
        let ServerChange {
            settings,
            name,
            previous,
            next,
            ..
        } = *change;
        let Some(next) = next.filter(|next| url(next).is_some()) else {
            return Ok(());
        };
        if let Some(previous) = previous
            && self.same_address(name, previous, next).await
        {
            return Ok(());
        }
        // A project's own server there shares the grant, which is then in use.
        if self.used_elsewhere(settings, name, next, None).await {
            return Ok(());
        }
        let Some(added) = self.filled(name, next).await else {
            return Ok(());
        };
        if !self.oauth.holds_token(&added).await {
            return Ok(());
        }
        self.oauth.sign_out(&added, || {}).await.map_err(|failure| {
            format!(
                "Couldn't clear an old sign-in for this address: {}",
                failure.detail
            )
        })
    }

    pub(super) async fn leave_old_address(&self, change: &ServerChange<'_>) -> Result<(), String> {
        let ServerChange {
            settings,
            name,
            previous,
            next,
            ..
        } = *change;
        let Some(previous) = previous.filter(|previous| url(previous).is_some()) else {
            return Ok(());
        };
        if let Some(next) = next
            && self.same_address(name, previous, next).await
        {
            return Ok(());
        }
        let gateway = Arc::clone(self.gateway.get());
        let changed = name.to_owned();
        let ended = move || gateway.server_changed(&changed);
        // A project's own server at the old address still uses the grant.
        match self.filled(name, previous).await {
            Some(server) if !self.used_elsewhere(settings, name, previous, None).await => self
                .oauth
                .sign_out(&server, ended)
                .await
                .map_err(|failure| {
                    format!(
                        "Saved, but T3 Code couldn't sign out of the old address: {}",
                        failure.detail
                    )
                }),
            _ => {
                ended();
                Ok(())
            }
        }
    }

    /// Tells the thread of the agent that the server it saved wants a sign-in.
    pub(super) async fn announce_saved(&self, change: &ServerChange<'_>) {
        let ServerChange {
            name, next, thread, ..
        } = *change;
        let (Some(thread_id), Some(saved)) = (thread, next.and_then(url)) else {
            return;
        };
        let Some(settings) = self.settings.get().map(|reader| reader.current()) else {
            return;
        };
        let Ok(Some(thread)) = self.reads.get().find_thread(thread_id).await else {
            return;
        };
        let switches = thread.tool_overrides.as_ref().and_then(Option::as_ref);
        // The server this thread reaches under that name, a project's own one
        // included: only the one just saved is announced.
        let project = thread.project_id.as_str();
        let Some(candidate) = gateway::candidate(&settings, project, switches, name) else {
            return;
        };
        if url(&candidate.transport) != Some(saved) {
            return;
        }
        let Some(server) = self.filled(name, &candidate.transport).await else {
            return;
        };
        let reachable = url(&server.transport).and_then(outbound::destination);
        if reachable.is_none() || self.oauth.holds_token(&server).await {
            return;
        }
        let wants = tokio::select! {
            wants = self.oauth.offers_sign_in(&server) => wants,
            () = self.env.get().clock.sleep(STATUS_WAIT) => false,
        };
        if wants {
            self.notices.announce(thread_id, name, true).await;
        }
    }
}
