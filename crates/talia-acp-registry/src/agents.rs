//! An agent of the registry: installing it, saying what an instance of it has,
//! and starting it (`prepare`, `inspect` and `resolve` of
//! `AcpRegistrySupport.ts`).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use serde_json::{Value, json};
use talia_app::{Need, ServerOptions, Want};
use talia_claude::settings::set;
use talia_claude_cli::executable::find_on_path;
use talia_claude_cli::{Command, Env, process_env};
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;
use talia_kernel::Env as Kernel;
use talia_kernel::ProviderSnapshots;
use talia_model::ProviderInstanceId;
use talia_prims::UuidSource;

use crate::binaries::Binaries;
use crate::catalog::{Catalog, REGISTRY};
use crate::fetch::{Fetch, Https};
use crate::index::{self, Agent, Binary, Distribution, Index, Kind};
use crate::packages::{Packages, with_first};
use crate::refusal::Refusal;
use crate::settings::{Instance, Source};
use crate::snapshot::Inspection;
use crate::spawner::{Marked, RUN_PREFIX, RUN_TEMP};
use crate::url_auth::UrlAuth;

/// Stands in for the registry, for a test on this computer.
const OTHER_REGISTRY: &str = "TALIA_ACP_REGISTRY_URL";

pub struct Agents {
    catalog: Catalog,
    packages: Packages,
    binaries: Binaries,
    /// This computer as the index names it.
    platform: Option<String>,
    /// By agent: one install, look or removal at a time (`withInstallPermit`).
    /// The lock file of a binary install is for other servers.
    permits: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Where an agent that unpacks itself at every launch does so.
    temp: Option<PathBuf>,
}

/// Agents that unpack some 140 MB into the temporary folder at every launch and
/// leave it there when they are killed.
const UNPACKING: [&str; 1] = ["antigravity-acp"];

/// A temporary folder for one launch of the agent, which is removed with its
/// process.
fn run_temp(root: &Path, env: &mut Env) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    let folder = tempfile::Builder::new()
        .prefix(RUN_PREFIX)
        .tempdir_in(root)?;
    let folder = folder.keep();
    let named = folder.display().to_string();
    set(env, "TMPDIR", named.as_str());
    set(env, RUN_TEMP, named);
    Ok(())
}

/// Where the launches of a server have their temporary folders.
fn run_root(base: &Path) -> PathBuf {
    base.join("caches").join("acp-registry").join("run")
}

fn find<'a>(index: &'a Index, id: &str) -> Result<&'a Agent, Refusal> {
    let id = id.trim();
    let agent = index.agents.iter().find(|agent| agent.id == id);
    agent.ok_or_else(|| {
        Refusal::new(
            Reason::AgentNotFound,
            format!("ACP Registry does not contain agent '{id}'."),
        )
    })
}

/// Upstream names the platform as Node does.
fn node_platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    format!("{os}-{arch}")
}

/// What tells one way of starting an agent from another.
fn identity(agent: &Agent, distribution: &Distribution<'_>, own_command: &str) -> String {
    let package = match distribution {
        Distribution::Binary(binary) => format!("{}\0{}", binary.archive, binary.command),
        Distribution::Npx(package) | Distribution::Uvx(package) => package.spec.clone(),
    };
    let version = if own_command.is_empty() {
        agent.version.as_str()
    } else {
        ""
    };
    format!(
        "{version}\0{}\0{own_command}\0{package}\0{:?}\0{:?}",
        distribution.kind().name(),
        distribution.args(),
        distribution.env()
    )
}

impl Agents {
    #[must_use]
    pub fn new(catalog: Catalog, packages: Packages, binaries: Binaries) -> Self {
        Self {
            catalog,
            packages,
            binaries,
            platform: index::platform(),
            permits: Mutex::default(),
            temp: None,
        }
    }

    /// Gives each launch of an agent that needs it a folder below `root`.
    #[must_use]
    pub fn with_temp(mut self, root: PathBuf) -> Self {
        self.temp = Some(root);
        self
    }

    /// Waits for whatever is being done with the agent, however long it takes.
    async fn permit(&self, agent: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let permit = {
            let mut permits = self.permits.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(permits.entry(agent.to_owned()).or_default())
        };
        permit.lock_owned().await
    }

    /// The platforms whose downloads run here, the own one first.
    fn platforms(&self) -> Vec<&str> {
        let own = self.platform.as_deref();
        let emulated = (own == Some("windows-aarch64")).then_some("windows-x86_64");
        own.into_iter().chain(emulated).collect()
    }

    /// The key of the index's download that `binary` is.
    fn platform_of<'a>(&'a self, agent: &Agent, binary: &Binary) -> &'a str {
        let found = self.platforms().into_iter().find(|platform| {
            agent
                .binary
                .get(*platform)
                .is_some_and(|it| std::ptr::eq(it, binary))
        });
        found.or(self.platform.as_deref()).unwrap_or_default()
    }

    #[must_use]
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    fn compatible<'a>(
        &self,
        agent: &'a Agent,
        only: Option<Kind>,
        own_command: bool,
    ) -> Result<Distribution<'a>, Refusal> {
        let platform = self.platform.as_deref();
        index::distribution(agent, only, platform, own_command).ok_or_else(|| {
            let reason = match platform {
                Some(_) => Reason::UnsupportedDistribution,
                None => Reason::UnsupportedPlatform,
            };
            Refusal::new(
                reason,
                format!(
                    "ACP Registry agent {} has no {} distribution for {}.",
                    agent.id,
                    only.map_or("compatible", Kind::name),
                    node_platform()
                ),
            )
        })
    }

    /// Installs the agent as the registry has it now (`AcpRegistryPrepareResult`).
    pub async fn prepare(&self, id: &str, env: &Env) -> Result<Value, Refusal> {
        let index = self.catalog.latest().await?;
        let agent = find(&index, id)?;
        let distribution = self.compatible(agent, None, false)?;
        let _permit = self.permit(&agent.id).await;
        match distribution {
            Distribution::Npx(package) | Distribution::Uvx(package) => {
                let kind = distribution.kind();
                self.packages.ensure(agent, kind, package, env).await?;
            }
            // Only a command of the user's own may take a program of the PATH,
            // which may be another build.
            Distribution::Binary(binary) => {
                let platform = self.platform_of(agent, binary);
                self.binaries.install(agent, binary, platform, env).await?;
                self.binaries.reserve(&agent.id);
            }
        }
        Ok(json!({
            "agentId": agent.id,
            "version": agent.version,
            "distribution": distribution.kind().name(),
            "prepared": true,
        }))
    }

    /// Removes the binaries installed for an agent no instance names
    /// (`AcpRegistryManagedBinaryUninstallResult`).
    pub async fn uninstall(&self, id: &str, referenced: bool) -> Result<Value, Refusal> {
        let _permit = self.permit(id).await;
        let removed = self.binaries.uninstall(id, referenced).await?;
        Ok(json!({"agentId": id, "removed": removed}))
    }

    /// What an instance of the registry agent `id` has, without installing.
    pub async fn inspect(&self, instance: &Instance, id: &str) -> Inspection {
        if id.is_empty() {
            return Inspection::Unconfigured;
        }
        let index = match self.catalog.loaded().await {
            Ok(index) => index,
            Err(refusal) => {
                return Inspection::Failed(format!(
                    "Could not inspect ACP Registry agent: {refusal}"
                ));
            }
        };
        let Ok(agent) = find(&index, id) else {
            return Inspection::NotFound(id.to_owned());
        };
        let own = instance.expanded(&instance.command_path);
        let Ok(distribution) = self.compatible(agent, instance.distribution, !own.is_empty())
        else {
            return Inspection::Incompatible {
                agent: agent.id.clone(),
                version: agent.version.clone(),
            };
        };
        let ready = |version: Option<String>| Inspection::Registry {
            version,
            documentation: agent.website.clone().or_else(|| agent.repository.clone()),
            identity: identity(agent, &distribution, &own),
        };
        let no_runner = |runner: &str| Inspection::NoRunner {
            runner: runner.to_owned(),
            version: agent.version.clone(),
        };
        if !own.is_empty() {
            return match find_on_path(&own, &instance.env) {
                Some(_) => ready(None),
                None => no_runner(&own),
            };
        }
        let Distribution::Binary(binary) = distribution else {
            return match distribution.kind().manager() {
                Some(manager) if find_on_path(manager, &instance.env).is_none() => {
                    no_runner(manager)
                }
                _ => ready(Some(agent.version.clone())),
            };
        };
        let _permit = self.permit(&agent.id).await;
        self.binaries.unreserve(&agent.id);
        let has = self
            .binaries
            .has(agent, binary, self.platform_of(agent, binary));
        match has {
            // Any version keeps the agent ready; a start installs the current
            // one.
            Ok(false) if !self.binaries.has_any(&agent.id, &self.platforms()) => {
                Inspection::Unprepared {
                    agent: agent.id.clone(),
                    version: agent.version.clone(),
                }
            }
            Ok(_) => ready(Some(agent.version.clone())),
            Err(refusal) => {
                Inspection::Failed(format!("Could not inspect ACP Registry agent: {refusal}"))
            }
        }
    }

    /// The process of the registry agent `id` in `cwd`, which is installed
    /// first if need be. `extra` is set over the instance's environment.
    pub async fn command(
        &self,
        instance: &Instance,
        id: &str,
        cwd: &Path,
        extra: &[(String, String)],
    ) -> Result<Command, Refusal> {
        if id.is_empty() {
            return Err(Refusal::new(
                Reason::AgentNotConfigured,
                "ACP Registry provider requires a registry agent ID.",
            ));
        }
        let index = self.catalog.loaded().await?;
        let refusal = match self.command_from(&index, instance, id, cwd, extra).await {
            Err(refusal) if refusal.reason == Reason::DownloadFailed => refusal,
            done => return done,
        };
        // An index held for long can name an archive that is gone.
        let Ok(latest) = self.catalog.latest().await else {
            return Err(refusal);
        };
        let listed = |index: &Index| {
            let agent = find(index, id).ok()?;
            let distribution = self.compatible(agent, instance.distribution, false).ok()?;
            Some(identity(agent, &distribution, ""))
        };
        if listed(&latest) == listed(&index) {
            return Err(refusal);
        }
        self.command_from(&latest, instance, id, cwd, extra).await
    }

    async fn command_from(
        &self,
        index: &Index,
        instance: &Instance,
        id: &str,
        cwd: &Path,
        extra: &[(String, String)],
    ) -> Result<Command, Refusal> {
        let agent = find(index, id)?;
        let own = instance.expanded(&instance.command_path);
        let distribution = self.compatible(agent, instance.distribution, !own.is_empty())?;
        let mut env = instance.env.clone();
        for (name, value) in distribution.env() {
            set(&mut env, name, value.as_str());
        }
        let program = if !own.is_empty() {
            find_on_path(&own, &instance.env).ok_or_else(|| {
                Refusal::new(
                    Reason::RunnerUnavailable,
                    format!(
                        "ACP Registry agent {} requires '{own}', but it is not available on this provider instance's PATH.",
                        agent.id
                    ),
                )
            })?
        } else {
            let _permit = self.permit(&agent.id).await;
            match distribution {
                Distribution::Npx(package) | Distribution::Uvx(package) => {
                    let kind = distribution.kind();
                    let installed = self
                        .packages
                        .ensure(agent, kind, package, &instance.env)
                        .await?;
                    env = with_first(&env, &installed.bin_directory);
                    installed.executable
                }
                Distribution::Binary(binary) => {
                    let platform = self.platform_of(agent, binary);
                    let program = self
                        .binaries
                        .install(agent, binary, platform, &process_env())
                        .await?;
                    self.binaries.unreserve(&agent.id);
                    program
                }
            }
        };
        for (name, value) in extra {
            set(&mut env, name, value.as_str());
        }
        env.remove(OsStr::new(RUN_TEMP));
        if let Some(root) = &self.temp
            && UNPACKING.contains(&agent.id.as_str())
        {
            run_temp(root, &mut env).map_err(|_| {
                Refusal::new(
                    Reason::InstallFailed,
                    "Could not create a temp directory for the ACP agent.",
                )
            })?;
        }
        Ok(Command {
            program: program.display().to_string(),
            args: distribution.args().to_vec(),
            env,
            cwd: Some(cwd.to_owned()),
        })
    }
}

/// The [`Agents`], built on first use: the server's folders are known only once
/// every feature has registered.
pub struct Shared {
    /// Absent for one already made.
    server: Option<(Need<Kernel>, Need<ServerOptions>)>,
    agents: OnceLock<Agents>,
    /// The pages the agents ask a person to open.
    pub(crate) url_auth: Arc<UrlAuth>,
}

impl Shared {
    #[must_use]
    pub fn new(
        env: Need<Kernel>,
        options: Need<ServerOptions>,
        snapshots: Want<dyn ProviderSnapshots>,
    ) -> Arc<Self> {
        let url_auth = UrlAuth::new(move |instance| {
            if let Some(snapshots) = snapshots.get()
                && let Ok(instance) = ProviderInstanceId::new(instance)
            {
                snapshots.restate(&instance);
            }
        });
        Arc::new(Self {
            server: Some((env, options)),
            agents: OnceLock::new(),
            url_auth,
        })
    }

    /// `server.acceptAcpRegistryUrlAuth`: a person continued the page an agent
    /// asked for. False when that request no longer stands.
    #[must_use]
    pub fn accept_page(&self, instance: &str, elicitation: &str, now: i64) -> bool {
        self.url_auth.accept(instance, elicitation, now)
    }

    /// For a test of agents of the user's own.
    #[must_use]
    pub fn absent() -> Arc<Self> {
        Arc::new(Self {
            server: None,
            agents: OnceLock::new(),
            url_auth: UrlAuth::new(|_| {}),
        })
    }

    /// Already made, for a test.
    #[must_use]
    pub fn of(agents: Agents) -> Arc<Self> {
        Arc::new(Self {
            server: None,
            agents: OnceLock::from(agents),
            url_auth: UrlAuth::new(|_| {}),
        })
    }

    /// The agents, or `None` for a test that has none.
    pub fn agents(&self) -> Option<&Agents> {
        if let Some((env, options)) = &self.server {
            return Some(self.agents.get_or_init(|| {
                let url = std::env::var(OTHER_REGISTRY).unwrap_or_else(|_| REGISTRY.to_owned());
                let base = &options.get().base_dir;
                let clock = &env.get().clock;
                let fetch: Arc<dyn Fetch> = Arc::new(Https::default());
                let catalog = Catalog::new(
                    url,
                    &base.join("caches"),
                    Arc::clone(&fetch),
                    Arc::clone(clock),
                );
                let agents = Agents::new(
                    catalog,
                    Packages::new(base, Arc::clone(clock)),
                    Binaries::new(base, fetch, Arc::clone(clock)),
                );
                agents.with_temp(run_root(base))
            }));
        }
        self.agents.get()
    }

    /// What starts an instance's agent.
    #[must_use]
    pub fn spawner(&self, uuids: Arc<dyn UuidSource>) -> Marked {
        let marked = Marked::new(uuids);
        match &self.server {
            Some((_, options)) => marked.sweeping(run_root(&options.get().base_dir)),
            None => marked,
        }
    }

    /// The agent's id, for an instance of a registry agent.
    #[must_use]
    pub fn registry_id(instance: &Instance) -> Option<&str> {
        match &instance.source {
            Source::Registry(id) => Some(id),
            Source::Local => None,
        }
    }
}
