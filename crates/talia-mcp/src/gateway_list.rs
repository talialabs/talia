//! `mcpGateway.servers`: the environment's servers as the gateway sees them,
//! or one project's own, for Settings → Tools (`McpSignIn.gatewayServers`).
//! The answer holds no secrets.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use hyper::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use talia_app::{RpcError, RpcRequest};
use talia_contracts::{McpServerTransport, McpServerVariable, TrimmedNonEmptyString};
use talia_contracts_rpc::{
    McpGatewayServer, McpGatewayServerSignIn, McpGatewayServers, McpGatewayServersInput,
    McpGatewayUnavailableReason, McpServerIcons,
};
use talia_kernel::{Env, SettingsReader};
use talia_model::ServerSettings;
use talia_prims::collate::locale_compare;
use talia_prims::timeout;
use talia_provider::{McpServer, McpTools, Secret};
use url::Url;

use crate::agent_tools;
use crate::icons::Icons;
use crate::login_shell;
use crate::outbound::{self, Outbound, Reach};
use crate::sign_ins::McpSignIns;

/// How many servers are asked at once.
const AT_ONCE: usize = 4;
/// How long a server may take to say whether it takes a sign-in before the
/// page shows it as not reached.
const STATUS_WAIT: Duration = Duration::from_secs(10);

pub(crate) struct GatewayList {
    pub(crate) env: talia_app::Need<Env>,
    pub(crate) settings: talia_app::Want<dyn SettingsReader>,
    pub(crate) sign_ins: talia_app::Want<dyn McpSignIns>,
    pub(crate) variables: fn(&str) -> Option<String>,
    pub(crate) login_shell: fn() -> Option<PathBuf>,
    pub(crate) outbound: Outbound,
    pub(crate) icons: Icons,
}

/// What a server no grant is held for answers when it is asked about a sign-in.
pub(crate) enum Offer {
    SignIn,
    NoSignIn,
    /// It did not answer, or not in time; how, when that is known.
    Unanswered(Option<Reach>),
}

/// A server as the settings have it, and with what its `${NAME}` stand for.
pub(crate) struct Configured {
    pub(crate) saved: McpServer,
    pub(crate) expanded: McpServer,
}

/// Why the gateway can't serve a server (`unavailableReason`).
pub(crate) fn unavailable(
    server: &McpServer,
    switched_on: bool,
    enabled: bool,
) -> Option<McpGatewayUnavailableReason> {
    let url = match &server.transport {
        McpServerTransport::McpHttpTransport(http) => &http.url,
        McpServerTransport::McpStdioTransport(_) => {
            return Some(McpGatewayUnavailableReason::RunsLocally);
        }
    };
    if !switched_on {
        Some(McpGatewayUnavailableReason::TurnedOff)
    } else if outbound::destination(url).is_none() {
        Some(McpGatewayUnavailableReason::InsecureAddress)
    } else if enabled {
        None
    } else {
        Some(McpGatewayUnavailableReason::LabsOff)
    }
}

pub(crate) async fn rpc(list: Arc<GatewayList>, request: RpcRequest) -> Result<Value, RpcError> {
    let invalid = |_| RpcError::Die("Invalid MCP gateway request.".to_owned());
    let input: McpGatewayServersInput = serde_json::from_value(request.payload).map_err(invalid)?;
    let answer = list.servers(input).await;
    serde_json::to_value(answer).map_err(invalid)
}

/// The headers of an MCP request to a server a grant is held for: the
/// configured ones and the token.
fn signed_in(configured: &[McpServerVariable], token: &Secret) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    for variable in configured {
        if variable.value_redacted == Some(true) && variable.value.is_empty() {
            continue;
        }
        let name = HeaderName::from_bytes(variable.name.as_bytes());
        let value = HeaderValue::from_str(&variable.value);
        if let (Ok(name), Ok(value)) = (name, value) {
            headers.insert(name, value);
        }
    }
    let bearer = format!("Bearer {}", token.reveal());
    let mut authorization = HeaderValue::from_str(&bearer).ok()?;
    authorization.set_sensitive(true);
    headers.insert(AUTHORIZATION, authorization);
    Some(headers)
}

/// `mcpGateway.serverIcons`: the icons of the environment's servers, without the
/// status checks the list makes.
pub(crate) async fn icons_rpc(
    list: Arc<GatewayList>,
    _request: RpcRequest,
) -> Result<Value, RpcError> {
    let answer = list.server_icons().await;
    serde_json::to_value(answer).map_err(|_| RpcError::Die("Invalid server icons.".to_owned()))
}

impl GatewayList {
    async fn server_icons(&self) -> McpServerIcons {
        let configured = match self.settings.get() {
            Some(reader) => self.configured(&reader.current(), None).await,
            None => Vec::new(),
        };
        let found = stream::iter(configured.into_iter().map(|server| async move {
            let token = match server.expanded.transport {
                McpServerTransport::McpHttpTransport(_) => self.kept(&server.expanded).await.2,
                McpServerTransport::McpStdioTransport(_) => None,
            };
            let icon = self.icon(&server.expanded, token).await?;
            let name = TrimmedNonEmptyString::try_from(server.saved.name).ok()?;
            Some((name, icon))
        }))
        .buffered(AT_ONCE)
        .filter_map(|icon| async { icon })
        .collect()
        .await;
        McpServerIcons { icons: found }
    }

    /// Whether a sign-in was held for the server, and whether it still is. One
    /// that is held is asked for its token, which renews it when due and keeps
    /// it renewed from then on: after a restart nothing else does until an agent
    /// calls the server (`iconOf`).
    async fn kept(&self, server: &McpServer) -> (bool, bool, Option<Secret>) {
        let Some(sign_ins) = self.sign_ins.get() else {
            return (false, false, None);
        };
        if !sign_ins.holds_token(server).await {
            return (false, false, None);
        }
        let token = sign_ins.access_token(server, None).await;
        // The server can turn out to have revoked it.
        let holds = sign_ins.holds_token(server).await;
        (true, holds, token.filter(|_| holds))
    }

    /// Asks a server no grant is held for what sign-in it takes. One that does
    /// not answer is asked for a sign-in anew the next time, in case it comes
    /// back with one (`McpClientOAuth.status`).
    pub(crate) async fn offer(&self, server: &McpServer, destination: &Url) -> Offer {
        let sign_ins = self.sign_ins.get();
        let clock = Arc::clone(&self.env.get().clock);
        let asked = async {
            if let Some(sign_ins) = sign_ins
                && sign_ins.offers_sign_in(server).await
            {
                return None;
            }
            Some(self.outbound.reach(destination, &clock).await)
        };
        // Too slow to answer reads the same as no answer.
        let how = match timeout(&*clock, STATUS_WAIT, asked).await {
            Some(None) => return Offer::SignIn,
            Some(Some(Reach::Answered)) => return Offer::NoSignIn,
            unanswered => unanswered.flatten(),
        };
        if let Some(sign_ins) = sign_ins {
            sign_ins.unanswered(server);
        }
        Offer::Unanswered(how)
    }

    /// `token` is the one of the grant held for the server, if one is: with it
    /// the server is asked for the icon it advertises (`iconOf`).
    async fn icon(&self, server: &McpServer, token: Option<Secret>) -> Option<String> {
        let McpServerTransport::McpHttpTransport(http) = &server.transport else {
            return None;
        };
        let clock = Arc::clone(&self.env.get().clock);
        let url = http.url.to_string();
        let signed_in = token.and_then(|token| signed_in(&http.headers, &token));
        self.icons.of(&url, signed_in, &self.outbound, &clock).await
    }

    async fn servers(&self, input: McpGatewayServersInput) -> McpGatewayServers {
        let project = input.project_id.as_ref().map(|id| id.to_string());
        let Some(reader) = self.settings.get() else {
            return McpGatewayServers {
                enabled: false,
                servers: Vec::new(),
                project_id: input.project_id,
            };
        };
        let settings = reader.current();
        // Every configured server, switched off ones included, so a sign-in
        // they hold can go.
        let switched_on = agent_tools::resolve(&settings, project.as_deref(), None);
        let configured = self.configured(&settings, project.as_deref()).await;
        let enabled = settings.mcp_gateway_enabled;
        let listed = stream::iter(configured.into_iter().map(|server| {
            let on = switched_on
                .servers
                .iter()
                .any(|other| other.name == server.saved.name);
            self.listed(server, on, enabled)
        }))
        .buffered(AT_ONCE)
        .filter_map(|server| async { server })
        .collect()
        .await;
        McpGatewayServers {
            enabled,
            servers: listed,
            project_id: input.project_id,
        }
    }

    /// The servers this scope defines itself, by name. One whose variable is
    /// not set keeps its references.
    pub(crate) async fn configured(
        &self,
        settings: &ServerSettings,
        project: Option<&str>,
    ) -> Vec<Configured> {
        let mut saved: Vec<McpServer> = match project {
            None => settings
                .mcp_servers
                .iter()
                .map(|(name, server)| McpServer {
                    name: name.as_str().to_owned(),
                    transport: server.transport.clone(),
                })
                .collect(),
            Some(id) => settings
                .project_settings_overrides
                .get(id)
                .and_then(|project| project.mcp_servers.as_ref())
                .into_iter()
                .flatten()
                .filter_map(|(name, entry)| {
                    Some(McpServer {
                        name: name.as_str().to_owned(),
                        transport: entry.transport.clone()?,
                    })
                })
                .collect(),
        };
        saved.sort_by(|left, right| locale_compare(&left.name, &right.name));
        self.expanded(saved).await
    }

    /// The servers with their `${NAME}` references filled in as a session
    /// would, so that a sign-in is for the address agents reach.
    pub(crate) async fn expanded(&self, saved: Vec<McpServer>) -> Vec<Configured> {
        let tools = McpTools {
            servers: saved,
            disabled_skills: Vec::new(),
            disabled_agent_servers: Vec::new(),
        };
        let clock = Arc::clone(&self.env.get().clock);
        let values =
            login_shell::referenced(&tools, self.variables, self.login_shell, &*clock).await;
        let lookup = |name: &str| (self.variables)(name).or_else(|| values.get(name).cloned());
        tools
            .servers
            .into_iter()
            .map(|saved| {
                let mut one = McpTools {
                    servers: vec![saved.clone()],
                    disabled_skills: Vec::new(),
                    disabled_agent_servers: Vec::new(),
                };
                agent_tools::expand_references(&mut one, &lookup);
                let expanded = one.servers.pop().unwrap_or_else(|| saved.clone());
                Configured { saved, expanded }
            })
            .collect()
    }

    /// `None` when the name is one the contract refuses, which settings cannot
    /// hold.
    async fn listed(
        &self,
        server: Configured,
        switched_on: bool,
        enabled: bool,
    ) -> Option<McpGatewayServer> {
        let name = TrimmedNonEmptyString::try_from(server.saved.name.clone()).ok()?;
        let url = match &server.expanded.transport {
            McpServerTransport::McpHttpTransport(http) => Some(http.url.to_string()),
            McpServerTransport::McpStdioTransport(_) => None,
        };
        let destination = url.as_deref().and_then(outbound::destination);
        let unavailable = unavailable(&server.expanded, switched_on, enabled);
        // A grant that is held is a sign-in, through any outage; only without
        // one is the server asked.
        let (held, holds, token) = match &url {
            Some(_) => self.kept(&server.expanded).await,
            None => (false, false, None),
        };
        let mut reach = None;
        let sign_in = if holds {
            McpGatewayServerSignIn::SignedIn
        } else if held {
            McpGatewayServerSignIn::SignedOut
        } else if let Some(destination) = &destination {
            match self.offer(&server.expanded, destination).await {
                Offer::SignIn => McpGatewayServerSignIn::SignedOut,
                Offer::NoSignIn => McpGatewayServerSignIn::NoSignIn,
                Offer::Unanswered(how) => {
                    reach = how;
                    McpGatewayServerSignIn::Unreachable
                }
            }
        } else {
            McpGatewayServerSignIn::NoSignIn
        };
        let icon = self.icon(&server.expanded, token).await;
        Some(McpGatewayServer {
            name,
            summary: agent_tools::summary(&server.saved.transport),
            unavailable,
            icon,
            sign_in,
            unreachable_reason: (reach == Some(Reach::UntrustedCertificate)).then(Default::default),
        })
    }
}
