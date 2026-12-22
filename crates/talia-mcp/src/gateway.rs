//! The gateway for the user's MCP servers (`McpGateway.ts`,
//! `mcpGatewayPolicy.ts`): a server a sign-in is held for is given to agents as
//! an address of this server, which adds the token itself (`relay.rs`), so no
//! agent holds it. This file decides what a session is pointed at and whether a
//! route still holds.
//!
//! A route is a thread's, for the credential it was made with. It ends when it
//! is replaced or revoked, when settings change, and when its server's sign-in
//! does.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts::{McpServerTransport, ThreadToolOverrides};
use talia_model::{ProviderInstanceId, ServerSettings, ThreadId};
use talia_provider::{McpServer, McpTools, Secret};
use tokio_util::sync::CancellationToken;

use crate::agent_tools;
use crate::outbound;
use crate::sign_ins::McpSignIns;

/// `MCP_GATEWAY_PATH_PREFIX`.
pub(crate) const PATH_PREFIX: &str = "/mcp/up/";

/// What whoever changes a sign-in tells the gateway (`serverChanged`).
pub trait McpGatewayRoutes: Send + Sync {
    /// Ends the open relays to one server, such as after signing out of it.
    fn server_changed(&self, name: &str);
}

/// The upstream MCP sessions one routed server has issued to a credential.
type Sessions = Arc<Mutex<HashSet<String>>>;

struct Binding {
    /// The credential the routed addresses were handed out with.
    credential_id: String,
    instance: ProviderInstanceId,
    /// The HTTP servers that may be signed in to, as configured, secrets and
    /// all.
    candidates: IndexMap<String, McpServer>,
    /// Those the session was pointed here for.
    routed: BTreeSet<String>,
    sessions: HashMap<String, Sessions>,
    revoked: CancellationToken,
}

#[derive(Default)]
struct State {
    bindings: HashMap<ThreadId, Binding>,
    /// Cancelled, and made anew, when settings change.
    policy: CancellationToken,
    servers: HashMap<String, CancellationToken>,
}

pub(crate) struct Gateway {
    sign_ins: Want<dyn McpSignIns>,
    state: Mutex<State>,
}

/// What a session prepared for a thread is pointed at.
pub(crate) struct Prepared<'a> {
    pub(crate) thread_id: &'a ThreadId,
    pub(crate) instance: &'a ProviderInstanceId,
    pub(crate) credential_id: &'a str,
    /// The server's own `/mcp`, as the session reaches it.
    pub(crate) endpoint: &'a str,
    pub(crate) authorization: &'a Secret,
}

/// A route a credential holds to a server.
pub(crate) struct Route {
    pub(crate) server: McpServer,
    ends: [CancellationToken; 3],
    sessions: Sessions,
}

impl Route {
    pub(crate) fn is_active(&self) -> bool {
        !self.ends.iter().any(CancellationToken::is_cancelled)
    }

    /// Done once the route stops being allowed.
    pub(crate) fn ended(&self) -> impl Future<Output = ()> + Send + use<> {
        let [revoked, policy, server] = self.ends.clone();
        async move {
            tokio::select! {
                () = revoked.cancelled() => {}
                () = policy.cancelled() => {}
                () = server.cancelled() => {}
            }
        }
    }

    pub(crate) fn owns(&self, session: &str) -> bool {
        lock(&self.sessions).contains(session)
    }

    pub(crate) fn claim(&self, session: &str) {
        lock(&self.sessions).insert(session.to_owned());
    }

    pub(crate) fn drop_session(&self, session: &str) {
        lock(&self.sessions).remove(session);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Gateway {
    pub(crate) fn new(sign_ins: Want<dyn McpSignIns>) -> Self {
        Self {
            sign_ins,
            state: Mutex::default(),
        }
    }

    /// `route`: records the thread's upstreams and returns its tools with every
    /// server a sign-in is held for pointed here. Off, they come back as they
    /// are.
    pub(crate) async fn route(
        &self,
        enabled: bool,
        session: Prepared<'_>,
        mut tools: McpTools,
    ) -> McpTools {
        if !enabled {
            self.forget(session.thread_id);
            return tools;
        }
        let mut candidates = IndexMap::new();
        let mut routed = BTreeSet::new();
        for server in &mut tools.servers {
            if is_upstream(server) {
                candidates.insert(server.name.clone(), server.clone());
                let holds = match self.sign_ins.get() {
                    Some(sign_ins) => sign_ins.holds_token(server).await,
                    None => false,
                };
                if holds && let Some(here) = routed_transport(&session, &server.name) {
                    routed.insert(server.name.clone());
                    server.transport = here;
                    continue;
                }
            }
            // The client's secret is the gateway's to use, not an agent's.
            if let McpServerTransport::McpHttpTransport(http) = &mut server.transport
                && let Some(oauth) = &mut http.oauth
            {
                oauth.client_secret = None;
            }
        }
        let mut state = lock(&self.state);
        let same = state.bindings.get(session.thread_id).is_some_and(|known| {
            known.credential_id == session.credential_id
                && known.instance == *session.instance
                && known.routed == routed
                && known.candidates == candidates
        });
        if !same {
            let binding = Binding {
                credential_id: session.credential_id.to_owned(),
                instance: session.instance.clone(),
                candidates,
                routed,
                sessions: HashMap::new(),
                revoked: CancellationToken::new(),
            };
            let displaced = state.bindings.insert(session.thread_id.clone(), binding);
            if let Some(displaced) = displaced {
                displaced.revoked.cancel();
            }
        }
        tools
    }

    /// `upstream`: `None` refuses the request.
    pub(crate) fn upstream(
        &self,
        thread_id: &ThreadId,
        credential_id: &str,
        name: &str,
    ) -> Option<Route> {
        let mut state = lock(&self.state);
        let State {
            bindings,
            policy,
            servers,
        } = &mut *state;
        let binding = bindings.get_mut(thread_id)?;
        if binding.credential_id != credential_id || !binding.routed.contains(name) {
            return None;
        }
        let server = binding.candidates.get(name)?.clone();
        let ends = [
            binding.revoked.clone(),
            policy.clone(),
            servers.entry(name.to_owned()).or_default().clone(),
        ];
        let sessions = binding.sessions.entry(name.to_owned()).or_default();
        Some(Route {
            server,
            ends,
            sessions: Arc::clone(sessions),
        })
    }

    /// `signInTarget`: a server this server may sign in to for the thread's
    /// sessions on this provider, as configured.
    pub(crate) fn sign_in_target(
        &self,
        thread_id: &ThreadId,
        instance: &ProviderInstanceId,
        name: &str,
    ) -> Option<McpServer> {
        let state = lock(&self.state);
        let binding = state.bindings.get(thread_id)?;
        if binding.instance != *instance {
            return None;
        }
        binding.candidates.get(name).cloned()
    }

    /// Whether the thread's agent was pointed here for the server.
    pub(crate) fn routes(&self, thread_id: &ThreadId, name: &str) -> bool {
        let state = lock(&self.state);
        let binding = state.bindings.get(thread_id);
        binding.is_some_and(|binding| binding.routed.contains(name))
    }

    /// Threads whose current route offers this server, routed or not yet.
    pub(crate) fn threads_offering(&self, name: &str) -> Vec<ThreadId> {
        let state = lock(&self.state);
        (state.bindings.iter())
            .filter(|(_, binding)| binding.candidates.contains_key(name))
            .map(|(thread_id, _)| thread_id.clone())
            .collect()
    }

    pub(crate) fn forget(&self, thread_id: &ThreadId) {
        if let Some(binding) = lock(&self.state).bindings.remove(thread_id) {
            binding.revoked.cancel();
        }
    }

    pub(crate) fn revoke(&self, credential_id: &str) {
        lock(&self.state).bindings.retain(|_, binding| {
            let revoked = binding.credential_id == credential_id;
            if revoked {
                binding.revoked.cancel();
            }
            !revoked
        });
    }

    /// Ends every open relay, so that the next request is checked against the
    /// settings as they are.
    pub(crate) fn policy_changed(&self) {
        std::mem::take(&mut lock(&self.state).policy).cancel();
    }
}

impl McpGatewayRoutes for Gateway {
    fn server_changed(&self, name: &str) {
        if let Some(ended) = lock(&self.state).servers.remove(name) {
            ended.cancel();
        }
    }
}

/// An HTTP server at an address a token may go to.
fn is_upstream(server: &McpServer) -> bool {
    match &server.transport {
        McpServerTransport::McpHttpTransport(http) => outbound::destination(&http.url).is_some(),
        McpServerTransport::McpStdioTransport(_) => false,
    }
}

/// The server at this server's address, with the session's own credential.
fn routed_transport(session: &Prepared<'_>, name: &str) -> Option<McpServerTransport> {
    serde_json::from_value(json!({
        "type": "http",
        "url": format!("{}/up/{name}", session.endpoint),
        "headers": [{
            "name": "Authorization",
            "value": session.authorization.reveal(),
            "sensitive": true,
        }],
    }))
    .ok()
}

/// `gatewayCandidate`: the HTTP server of this name that settings give a
/// thread of this project, with these switches, as it is configured now.
pub(crate) fn candidate(
    settings: &ServerSettings,
    project_id: &str,
    switches: Option<&ThreadToolOverrides>,
    name: &str,
) -> Option<McpServer> {
    if !settings.mcp_gateway_enabled {
        return None;
    }
    let tools = agent_tools::resolve(settings, Some(project_id), switches);
    let http = |server: &McpServer| {
        server.name == name && matches!(server.transport, McpServerTransport::McpHttpTransport(_))
    };
    tools.servers.into_iter().find(http)
}

/// `gatewayStillAllows`: whether settings still give a thread of this project,
/// with these switches, the server that was routed. A rotated header or client
/// secret ends a route as a new address does.
pub(crate) fn still_allows(
    settings: &ServerSettings,
    project_id: &str,
    switches: Option<&ThreadToolOverrides>,
    server: &McpServer,
) -> bool {
    if !settings.mcp_gateway_enabled {
        return false;
    }
    let tools = agent_tools::resolve(settings, Some(project_id), switches);
    let found = tools.servers.iter().find(|other| other.name == server.name);
    // Routes hold the expanded values; settings keep the `${NAME}`s.
    found.is_some_and(|configured| {
        matches!(
            configured.transport,
            McpServerTransport::McpHttpTransport(_)
        ) && match (
            serde_json::to_value(&configured.transport),
            serde_json::to_value(&server.transport),
        ) {
            (Ok(configured), Ok(routed)) => expands_to(&configured, &routed),
            _ => false,
        }
    })
}

fn expands_to(configured: &Value, routed: &Value) -> bool {
    match (configured, routed) {
        (Value::String(template), Value::String(value)) => fills_template(template, value),
        (Value::Array(configured), Value::Array(routed)) => {
            configured.len() == routed.len()
                && (configured.iter().zip(routed)).all(|(left, right)| expands_to(left, right))
        }
        (Value::Object(configured), Value::Object(routed)) => {
            configured.len() == routed.len()
                && configured
                    .iter()
                    .all(|(key, left)| routed.get(key).is_some_and(|right| expands_to(left, right)))
        }
        _ => configured == routed,
    }
}

/// How many variables with a default are tried as empty and as not.
const MAX_DEFAULTED: usize = 8;

/// A `${NAME}` in a text: where it stands, its name and its default.
struct Reference<'a> {
    at: std::ops::Range<usize>,
    name: &'a str,
    default: Option<&'a str>,
}

/// Whether `value` is what `template` becomes with some values for its
/// references; one name has one value wherever it stands.
fn fills_template(template: &str, value: &str) -> bool {
    let Ok(reference) =
        regress::Regex::new(r"\$\{(?:env:)?([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}")
    else {
        return false;
    };
    let references: Vec<Reference<'_>> = reference
        .find_iter(template)
        .filter_map(|found| {
            Some(Reference {
                at: found.range(),
                name: &template[found.group(1)?],
                default: found.group(2).map(|default| &template[default]),
            })
        })
        .collect();
    if references.is_empty() {
        return template == value;
    }
    let mut defaulted: Vec<&str> = Vec::new();
    for reference in &references {
        if reference.default.is_some() && !defaulted.contains(&reference.name) {
            defaulted.push(reference.name);
        }
    }
    let tried = match defaulted.len() > MAX_DEFAULTED {
        true => 1,
        false => 1usize << defaulted.len(),
    };
    (0..tried).any(|mask| {
        let empty = |name: &str| {
            let at = defaulted.iter().position(|other| *other == name);
            at.is_some_and(|bit| mask & (1 << bit) != 0)
        };
        fits(template, &references, &defaulted, &empty, value)
    })
}

/// Whether the value fits with the names `empty` says standing for their
/// default.
fn fits(
    template: &str,
    references: &[Reference<'_>],
    defaulted: &[&str],
    empty: &dyn Fn(&str) -> bool,
    value: &str,
) -> bool {
    let mut names: Vec<&str> = Vec::new();
    let mut pattern = String::from("^");
    let mut last = 0;
    for reference in references {
        pattern.push_str(&regress::escape(&template[last..reference.at.start]));
        if empty(reference.name) {
            pattern.push_str(&regress::escape(reference.default.unwrap_or_default()));
        } else if let Some(seen) = names.iter().position(|name| *name == reference.name) {
            pattern.push_str(&format!("(?:\\{})", seen + 1));
        } else {
            names.push(reference.name);
            // One that would have taken its default if empty is not empty.
            pattern.push_str(match defaulted.contains(&reference.name) {
                true => r"([\s\S]+?)",
                false => r"([\s\S]*?)",
            });
        }
        last = reference.at.end;
    }
    pattern.push_str(&regress::escape(&template[last..]));
    pattern.push('$');
    regress::Regex::new(&pattern).is_ok_and(|pattern| pattern.find(value).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every case `gatewayStillAllows` was recorded on.
    #[test]
    fn a_route_holds_while_upstream_would_hold_it() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/fixtures/gateway.json")).unwrap();
        let cases = recorded["policy"].as_array().unwrap();
        assert!(cases.len() > 20);
        for case in cases {
            let settings = serde_json::from_value(case["settings"].clone()).unwrap();
            let switches: Option<ThreadToolOverrides> =
                serde_json::from_value(case["overrides"].clone()).unwrap();
            let server = McpServer {
                name: "s".to_owned(),
                transport: serde_json::from_value(case["routed"].clone()).unwrap(),
            };
            let allowed = still_allows(&settings, "project:1", switches.as_ref(), &server);
            assert_eq!(Value::Bool(allowed), case["allowed"], "{case}");
        }
    }
}
