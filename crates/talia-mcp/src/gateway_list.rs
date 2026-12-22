//! `mcpGateway.servers`: the environment's servers as the gateway sees them,
//! or one project's own, for Settings → Tools (`McpSignIn.gatewayServers`).
//! The answer holds no secrets.

use std::path::PathBuf;
use std::sync::Arc;

use futures_util::stream::{self, StreamExt};
use serde_json::Value;
use talia_app::{RpcError, RpcRequest};
use talia_contracts::{McpServerTransport, TrimmedNonEmptyString};
use talia_contracts_rpc::{
    McpGatewayServer, McpGatewayServerSignIn, McpGatewayServers, McpGatewayServersInput,
    McpGatewayUnavailableReason,
};
use talia_kernel::{Env, SettingsReader};
use talia_model::ServerSettings;
use talia_prims::collate::locale_compare;
use talia_provider::{McpServer, McpTools};

use crate::agent_tools;
use crate::login_shell;
use crate::outbound::{self, Outbound, Reach};
use crate::sign_ins::McpSignIns;

/// How many servers are asked at once.
const AT_ONCE: usize = 4;

pub(crate) struct GatewayList {
    pub(crate) env: talia_app::Need<Env>,
    pub(crate) settings: talia_app::Want<dyn SettingsReader>,
    pub(crate) sign_ins: talia_app::Want<dyn McpSignIns>,
    pub(crate) variables: fn(&str) -> Option<String>,
    pub(crate) login_shell: fn() -> Option<PathBuf>,
    pub(crate) outbound: Outbound,
}

/// A server as the settings have it, and with what its `${NAME}` stand for.
struct Configured {
    saved: McpServer,
    expanded: McpServer,
}

pub(crate) async fn rpc(list: Arc<GatewayList>, request: RpcRequest) -> Result<Value, RpcError> {
    let invalid = |_| RpcError::Die("Invalid MCP gateway request.".to_owned());
    let input: McpGatewayServersInput = serde_json::from_value(request.payload).map_err(invalid)?;
    let answer = list.servers(input).await;
    serde_json::to_value(answer).map_err(invalid)
}

impl GatewayList {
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
    async fn configured(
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
        let unavailable = match (&url, &destination) {
            (None, _) => Some(McpGatewayUnavailableReason::RunsLocally),
            _ if !switched_on => Some(McpGatewayUnavailableReason::TurnedOff),
            (_, None) => Some(McpGatewayUnavailableReason::InsecureAddress),
            _ if enabled => None,
            _ => Some(McpGatewayUnavailableReason::LabsOff),
        };
        let sign_ins = self.sign_ins.get();
        // A grant that is held is a sign-in, through any outage; only without
        // one is the server asked.
        let holds = match (sign_ins, &url) {
            (Some(sign_ins), Some(_)) => sign_ins.holds_token(&server.expanded).await,
            _ => false,
        };
        let mut reach = None;
        let sign_in = if holds {
            McpGatewayServerSignIn::SignedIn
        } else if let Some(destination) = &destination {
            let offered = match sign_ins {
                Some(sign_ins) => sign_ins.offers_sign_in(&server.expanded).await,
                None => false,
            };
            if offered {
                McpGatewayServerSignIn::SignedOut
            } else {
                let clock = Arc::clone(&self.env.get().clock);
                reach = Some(self.outbound.reach(destination, &*clock).await);
                match reach {
                    Some(Reach::Answered) => McpGatewayServerSignIn::NoSignIn,
                    _ => McpGatewayServerSignIn::Unreachable,
                }
            }
        } else {
            McpGatewayServerSignIn::NoSignIn
        };
        Some(McpGatewayServer {
            name,
            summary: summary(&server.saved.transport),
            unavailable,
            icon: None,
            sign_in,
            unreachable_reason: (reach == Some(Reach::UntrustedCertificate)).then(Default::default),
        })
    }
}

/// `mcpServerTransportSummary`, of the saved server: a variable's value can be
/// a secret.
fn summary(transport: &McpServerTransport) -> String {
    match transport {
        McpServerTransport::McpStdioTransport(stdio) => {
            let words = std::iter::once(stdio.command.to_string())
                .chain(stdio.args.iter().map(ToString::to_string));
            words.collect::<Vec<_>>().join(" ")
        }
        McpServerTransport::McpHttpTransport(http) => http.url.to_string(),
    }
}
