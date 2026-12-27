//! Gives each thread's agent its credential and the tools of the user's
//! settings (`prepareMcpSession` and `agentAccessSettings`,
//! `ProviderSessionManager.ts:599-970`).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use async_trait::async_trait;
use talia_app::{Need, ServerOptions, Want};
use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
use talia_kernel::{
    Env, KeyedLocks, McpCredentials, McpLease, ProjectFolders, Reads, SettingsReader,
};
use talia_model::{ProviderInstanceId, ServerSettings, Thread, ThreadId};
use talia_prims::Random;
use talia_provider::{
    AdapterCatalog, ApprovalRequests, McpCapability, McpProject, McpSession, McpSessions, McpTools,
    Secret,
};

use crate::agent_tools;
use crate::gateway::{Gateway, Prepared};
use crate::login_shell;
use crate::registry::{Grant, Registry};
use crate::tool::Tools;

pub struct Deps {
    pub env: Need<Env>,
    pub options: Need<ServerOptions>,
    pub reads: Need<dyn Reads>,
    pub catalog: Need<dyn AdapterCatalog>,
    pub settings: Want<dyn SettingsReader>,
    pub projects: Want<dyn ProjectFolders>,
    pub random: Arc<dyn Random>,
    /// The variables `${NAME}` in the user's servers stands for.
    pub variables: fn(&str) -> Option<String>,
    /// The shell that is asked for those it does not have.
    pub login_shell: fn() -> Option<PathBuf>,
    /// The tools features brought, for the ones agents must not be told of.
    pub tools: Need<Tools>,
    /// What a session is pointed at here instead of at a server.
    pub gateway: Arc<Gateway>,
}

pub struct Credentials(Arc<Inner>);

struct Inner {
    deps: Deps,
    registry: OnceLock<Registry>,
    sessions: Arc<McpSessions>,
    preparing: KeyedLocks<ThreadId>,
    /// How many leases each credential has.
    held: Mutex<HashMap<String, usize>>,
}

/// What the settings give a thread's agent.
struct Access {
    browser: bool,
    device: bool,
    tools: McpTools,
    project: Option<McpProject>,
}

/// The address an agent on this machine reaches the endpoint at.
fn endpoint(options: &ServerOptions) -> String {
    let host = options.host.as_deref().unwrap_or_default();
    let host = match host.parse::<std::net::IpAddr>() {
        Ok(address) if address.is_unspecified() => "127.0.0.1".to_owned(),
        Ok(std::net::IpAddr::V6(address)) => format!("[{address}]"),
        Ok(address) => address.to_string(),
        Err(_) if host.is_empty() => "127.0.0.1".to_owned(),
        Err(_) => host.to_owned(),
    };
    format!("http://{host}:{}/mcp", options.port)
}

impl Credentials {
    /// Where the answers of the tools are kept for the adapters.
    pub(crate) fn sessions(&self) -> &McpSessions {
        &self.0.sessions
    }

    pub fn new(deps: Deps, sessions: Arc<McpSessions>) -> Self {
        Self(Arc::new(Inner {
            deps,
            registry: OnceLock::new(),
            sessions,
            preparing: KeyedLocks::default(),
            held: Mutex::default(),
        }))
    }

    /// What talia's own tools are asking the people behind the threads.
    pub(crate) fn approvals(&self) -> &ApprovalRequests {
        &self.0.sessions.approvals
    }

    pub fn registry(&self) -> &Registry {
        self.0.registry()
    }
}

impl Inner {
    fn registry(&self) -> &Registry {
        let deps = &self.deps;
        self.registry.get_or_init(|| {
            Registry::new(deps.env.get().as_ref().clone(), Arc::clone(&deps.random))
        })
    }

    /// Adds a lease to a credential that still has one.
    fn hold(self: &Arc<Self>, thread_id: &ThreadId, credential_id: &str) -> Option<McpLease> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        *held.get_mut(credential_id)? += 1;
        Some(self.lease(thread_id, credential_id))
    }

    fn first_lease(self: &Arc<Self>, thread_id: &ThreadId, credential_id: &str) -> McpLease {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.insert(credential_id.to_owned(), 1);
        self.lease(thread_id, credential_id)
    }

    fn lease(self: &Arc<Self>, thread_id: &ThreadId, credential_id: &str) -> McpLease {
        let inner = Arc::clone(self);
        let (thread_id, credential_id) = (thread_id.clone(), credential_id.to_owned());
        let (left, left_id) = (Arc::clone(self), credential_id.clone());
        let end_routes = move || left.end_routes(&left_id);
        McpLease(
            Some(Box::new(move || inner.release(&thread_id, &credential_id))),
            Some(Box::new(end_routes)),
        )
    }

    /// Ends the gateway routes of a credential no other lease holds. Locked
    /// throughout, so that a session preparing for it routes afterwards.
    fn end_routes(&self, credential_id: &str) {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if held.get(credential_id) == Some(&1) {
            self.deps.gateway.revoke(credential_id);
        }
    }

    fn release(&self, thread_id: &ThreadId, credential_id: &str) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(leases) = held.get_mut(credential_id) else {
            return;
        };
        *leases -= 1;
        if *leases == 0 {
            held.remove(credential_id);
            self.registry().revoke(credential_id);
            self.deps.gateway.revoke(credential_id);
            self.sessions.clear(thread_id, credential_id);
        }
    }

    async fn access(&self, thread_id: &ThreadId, thread: Option<&Thread>) -> Access {
        let Some(settings) = self.deps.settings.get().map(|reader| reader.current()) else {
            return Access {
                browser: true,
                device: false,
                tools: McpTools::default(),
                project: None,
            };
        };
        let Some(thread) = thread else {
            tracing::warn!(
                %thread_id,
                "could not read the thread; its agent gets no browser, device or MCP servers"
            );
            return self.withheld(&settings, thread_id);
        };
        let project = thread.project_id.as_str();
        let overrides = settings.project_settings_overrides.values();
        let browser_overridden =
            (overrides.clone()).any(|entry| entry.enable_agent_browser_access.is_some());
        let device_overridden =
            (overrides.clone()).any(|entry| entry.enable_agent_device_access.is_some());
        let own = settings.project_settings_overrides.get(project);
        // A project that is not known may have said no.
        let unknown = (browser_overridden || device_overridden) && !self.is_known(thread).await;
        let browser = if unknown && browser_overridden {
            false
        } else {
            own.and_then(|own| own.enable_agent_browser_access)
                .unwrap_or(settings.enable_agent_browser_access)
        };
        let device = if unknown && device_overridden {
            false
        } else {
            own.and_then(|own| own.enable_agent_device_access)
                .unwrap_or(settings.enable_agent_device_access)
        };
        let switches = thread.tool_overrides.as_ref().and_then(Option::as_ref);
        let mut tools = agent_tools::resolve(&settings, Some(project), switches);
        let missing = self.expand_references(&mut tools).await;
        if !missing.is_empty() {
            tracing::warn!(
                %thread_id,
                ?missing,
                "left out MCP servers whose environment variables are not set"
            );
        }
        Access {
            browser,
            device: settings.enable_device_support && device,
            tools,
            project: Some(McpProject {
                id: thread.project_id.clone(),
                servers: agent_tools::project_servers(&settings, project),
            }),
        }
    }

    /// Fills in the `${NAME}`s of the servers, from the server's environment
    /// and then the login shell's. Returns what neither has.
    async fn expand_references(&self, tools: &mut McpTools) -> Vec<String> {
        let variables = self.deps.variables;
        let clock = Arc::clone(&self.deps.env.get().clock);
        let shell = login_shell::referenced(tools, variables, self.deps.login_shell, &*clock).await;
        agent_tools::expand_references(tools, &|name| {
            variables(name).or_else(|| shell.get(name).cloned())
        })
    }

    async fn is_known(&self, thread: &Thread) -> bool {
        let Some(projects) = self.deps.projects.get() else {
            return false;
        };
        let root = projects.workspace_root(&thread.project_id).await;
        root.is_ok_and(|root| root.is_some())
    }

    /// Without the thread its servers stay out, but what is known to be off
    /// stays off.
    fn withheld(&self, settings: &ServerSettings, thread_id: &ThreadId) -> Access {
        let last = self.sessions.read(thread_id);
        let machine = agent_tools::resolve(settings, None, None);
        Access {
            browser: false,
            device: false,
            tools: McpTools {
                servers: Vec::new(),
                disabled_skills: last
                    .map(|session| session.tools.disabled_skills.clone())
                    .unwrap_or_default(),
                disabled_agent_servers: machine.disabled_agent_servers,
            },
            project: None,
        }
    }

    /// Whether the provider can hold a turn for background work. `None` when
    /// it does not say.
    async fn background_wait(&self, instance: &ProviderInstanceId) -> Option<bool> {
        let adapter = self.deps.catalog.get().get(instance).await?;
        let capabilities = adapter.capabilities().await.ok()?;
        Some(capabilities.tools.supports_background_wait.flatten() == Some(true))
    }

    async fn prepare(
        self: &Arc<Self>,
        thread_id: &ThreadId,
        instance: &ProviderInstanceId,
    ) -> McpLease {
        // Two sessions of a thread that open at once share one credential.
        let _turn = self.preparing.lock(thread_id.clone()).await;
        let thread = self.deps.reads.get().find_thread(thread_id).await;
        let thread = thread.ok().flatten();
        let mut access = self.access(thread_id, thread.as_ref()).await;
        let background_wait = self.background_wait(instance).await;
        let subagent = thread.is_some_and(|thread| {
            thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        });
        let mut capabilities = BTreeSet::new();
        if access.browser {
            capabilities.insert(McpCapability::Preview);
        }
        if access.device {
            capabilities.insert(McpCapability::Device);
        }
        if background_wait == Some(true) {
            capabilities.insert(McpCapability::BackgroundWait);
        }

        if let Some(existing) = self.sessions.read(thread_id)
            && let Some(lease) = self.hold(thread_id, &existing.credential_id)
        {
            let token = existing
                .authorization
                .reveal()
                .trim_start_matches("Bearer ");
            let fits = self.registry().resolve(token).is_some_and(|grant| {
                let has = |capability| grant.capabilities.contains(&capability);
                grant.thread_id == *thread_id
                    && grant.instance_id == *instance
                    && has(McpCapability::Preview) == access.browser
                    && has(McpCapability::Device) == access.device
                    // A failed read cannot tell that the live credential is wrong.
                    && background_wait
                        .is_none_or(|can| has(McpCapability::BackgroundWait) == can)
                    && grant.subagent == subagent
            });
            if fits {
                let session = Prepared {
                    thread_id,
                    instance,
                    credential_id: &existing.credential_id,
                    endpoint: &existing.endpoint,
                    authorization: &existing.authorization,
                };
                access.tools = self.through_gateway(session, access.tools).await;
                // Read again, so that a reopened process sees an edit.
                self.sessions.set(McpSession {
                    tools: access.tools,
                    project: access.project,
                    ..existing.as_ref().clone()
                });
                return lease;
            }
        }

        self.registry().revoke_thread(thread_id);
        // The old credential's routes end with it, before the new one is routed.
        self.deps.gateway.forget(thread_id);
        let (grant, token) = self
            .registry()
            .issue(thread_id, instance, &capabilities, subagent);
        let lease = self.first_lease(thread_id, &grant.credential_id);
        let mut opened = self.session(&grant, &token, access);
        let session = Prepared {
            thread_id,
            instance,
            credential_id: &opened.credential_id,
            endpoint: &opened.endpoint,
            authorization: &opened.authorization,
        };
        let tools = std::mem::take(&mut opened.tools);
        opened.tools = self.through_gateway(session, tools).await;
        self.sessions.set(opened);
        lease
    }

    /// `routeThroughGateway`.
    async fn through_gateway(&self, session: Prepared<'_>, tools: McpTools) -> McpTools {
        let settings = self.deps.settings.get().map(|reader| reader.current());
        let enabled = settings.is_some_and(|settings| settings.mcp_gateway_enabled);
        let mut tools = self.deps.gateway.route(enabled, session, tools).await;
        agent_tools::rename_reserved(&mut tools);
        tools
    }

    fn session(&self, grant: &Grant, token: &Secret, access: Access) -> McpSession {
        McpSession {
            thread_id: grant.thread_id.clone(),
            instance_id: grant.instance_id.clone(),
            credential_id: grant.credential_id.clone(),
            endpoint: endpoint(self.deps.options.get()),
            authorization: Secret::new(format!("Bearer {}", token.reveal())),
            capabilities: grant.capabilities.clone(),
            subagent: grant.subagent,
            tools: access.tools,
            project: access.project,
            missing_tools: self.deps.tools.get().missing(),
        }
    }
}

#[async_trait]
impl McpCredentials for Credentials {
    async fn prepare(&self, thread_id: &ThreadId, instance: &ProviderInstanceId) -> McpLease {
        self.0.prepare(thread_id, instance).await
    }

    fn touch(&self, thread_id: &ThreadId) {
        self.0.registry().touch(thread_id);
    }

    async fn revoke_thread(&self, thread_id: &ThreadId) {
        let _turn = self.0.preparing.lock(thread_id.clone()).await;
        self.0.registry().revoke_thread(thread_id);
        self.0.deps.gateway.forget(thread_id);
        if let Some(session) = self.0.sessions.read(thread_id) {
            self.0.sessions.clear(thread_id, &session.credential_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_endpoint_is_an_address_of_this_machine() {
        let cases = [
            (None, "http://127.0.0.1:3773/mcp"),
            (Some("0.0.0.0"), "http://127.0.0.1:3773/mcp"),
            (Some("::"), "http://127.0.0.1:3773/mcp"),
            (Some("::1"), "http://[::1]:3773/mcp"),
            (Some("192.168.1.4"), "http://192.168.1.4:3773/mcp"),
            (Some("localhost"), "http://localhost:3773/mcp"),
        ];
        for (host, expected) in cases {
            let options = ServerOptions {
                host: host.map(str::to_owned),
                port: 3773,
                base_dir: "/".into(),
                state_dir: "/".into(),
                cwd: "/".into(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            };
            assert_eq!(endpoint(&options), expected);
        }
    }
}
