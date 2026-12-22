//! Codex with a ChatGPT account whose login the server keeps
//! (`CodexManagedRuntime.ts`, `CodexManagedHome.ts`): it runs with a program
//! that the server chooses, and asks the server for a token each time it needs
//! one. The token is neither in its arguments nor in its environment.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude::settings::{Variable, set};
use talia_codex_client::Env;
use talia_kernel::SignInPass;
use talia_model::ProviderInstanceId;

use crate::home::Layout;
use crate::host::Host;
use crate::settings::{CodexSettings, Instance, NOT_YET, own_env};

/// The Codex that the server has for these accounts.
#[derive(Clone)]
pub struct Program {
    pub path: PathBuf,
    pub version: String,
    /// The program is not removed while somebody has this.
    pub held: Arc<dyn Any + Send + Sync>,
}

/// Who installs that Codex. Without one, no such account can be used.
#[async_trait]
pub trait Programs: Send + Sync {
    /// `None` while none is installed.
    async fn acquire(&self) -> Option<Program>;

    /// The version that is offered for `program`, if the server installed it
    /// and looks for updates: what the list of providers says of an update.
    fn offered(&self, _program: &Program) -> Option<String> {
        None
    }
}

/// Whether this server runs that Codex version (`providerCompatibility`).
#[must_use]
pub fn is_supported_version(version: &str) -> bool {
    let bundled = talia_claude::ClaudeModels::bundled();
    let rated = bundled.compatibility(crate::adapter::DRIVER, Some(version));
    rated.is_some_and(|rated| rated["status"] == "supported")
}

/// Who is signed in.
pub struct Account {
    /// See [`Login::key`].
    pub key: String,
    pub client_id: String,
    pub email: Option<String>,
    /// Whether that person lets Codex use the subscription.
    pub shares: bool,
}

/// Who keeps the logins: `talia-sign-ins`.
#[async_trait]
pub trait Logins: Send + Sync {
    /// `None` also for a login that cannot be read.
    async fn account(&self, instance: &ProviderInstanceId) -> Option<Account>;
    /// For a Codex that starts now, until the pass is withdrawn. An error is a
    /// sentence for the person.
    async fn login(&self, instance: &ProviderInstanceId) -> Result<(Login, SignInPass), String>;
    /// OpenAI's list of models for the sign-in `key`, if that is still who is
    /// signed in.
    async fn catalog(&self, instance: &ProviderInstanceId, key: &str) -> Option<Value>;
}

/// What it takes to run these accounts.
#[derive(Clone)]
pub struct Managed {
    pub programs: Arc<dyn Programs>,
    pub logins: Arc<dyn Logins>,
}

/// An instance that can run now.
pub(crate) struct Ready {
    pub instance: Instance,
    /// See [`Login::key`]. Empty for an account of Codex itself.
    pub key: String,
    /// The program is not removed while somebody has this.
    pub held: Arc<dyn Any + Send + Sync>,
    /// Withdrawn when the person signs in or out.
    pub pass: SignInPass,
}

impl Host {
    /// `instance` as a `codex` may be started for it now. Whatever starts one
    /// asks here first: an account whose login the server keeps would else run
    /// with the login that Codex has by itself, which is another account's
    /// (`resolve` of `makeCodexManagedRuntime`).
    pub(crate) async fn ready(
        &self,
        id: &ProviderInstanceId,
        instance: &Instance,
    ) -> Result<Ready, String> {
        if !instance.settings.managed {
            return Ok(Ready {
                instance: instance.clone(),
                key: String::new(),
                held: Arc::new(()),
                pass: SignInPass::default(),
            });
        }
        let managed = self.managed.as_ref().ok_or(NOT_YET)?;
        let program = managed.programs.acquire().await;
        let program = program.ok_or("Set up managed Codex before starting a session.")?;
        let (login, pass) = managed.logins.login(id).await?;
        Ok(Ready {
            instance: instance.with_login(&program.path, &login),
            key: login.key,
            held: program.held,
            pass,
        })
    }
}

/// The command that prints the token, and for which sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub command: String,
    pub args: Vec<String>,
    /// Names the sign-in. With another one, a running Codex gets no token.
    pub key: String,
    /// How long the command can take.
    pub timeout_ms: u64,
}

/// `TOKEN_REFRESH_INTERVAL_MS`. With 0 Codex would keep its first token for
/// ever.
const REFRESH_INTERVAL_MS: u32 = 30_000;
/// They would lead Codex past the provider that is set up here.
const LEADS_ELSEWHERE: [&str; 4] = [
    "ACCESS_TOKEN",
    "T3CODE_CODEX_LAUNCH_ARGS",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
];

/// `managedCodexLaunchArgs`
fn launch_args(login: &Login) -> String {
    let quote = |text: &str| talia_json::stringify(&json!(text));
    let provider = format!(
        r#"model_providers.openai_token_sharing={{name="OpenAI Token Sharing",base_url="https://api.openai.com/v1",model_catalog_url="https://api.openai.com/v1/models",wire_api="responses",requires_openai_auth=false,supports_websockets=false,auth={{command={},args={},timeout_ms={},refresh_interval_ms={REFRESH_INTERVAL_MS}}}}}"#,
        quote(&login.command),
        talia_json::stringify(&json!(login.args)),
        login.timeout_ms,
    );
    let settings = [
        // Codex writes this name into its threads, and needs the same to go on.
        r#"model_provider="openai_token_sharing""#,
        &provider,
        "features.api_key_model_discovery=true",
        "features.multi_agent=false",
        "features.multi_agent_v2=false",
        // Some models would get the tools of agents without this.
        "agents.enabled=false",
    ];
    settings
        .map(|setting| format!("-c {}", quote(setting)))
        .join(" ")
}

/// `resolveManagedCodexHomeLayout`: each account but the first has a home of its
/// own in the server's folder.
fn layout(
    id: &ProviderInstanceId,
    settings: &CodexSettings,
    state_dir: &Path,
    user_home: &Path,
) -> Layout {
    let shadow = if !settings.shadow_home_path.is_empty() || id.as_str() == "codex" {
        settings.shadow_home_path.clone()
    } else {
        let folder = state_dir.join("providers/codex").join(id.as_str());
        folder.join("shadow").display().to_string()
    };
    Layout::new(&settings.home_path, &shadow, user_home)
}

impl Instance {
    /// The instance `id` with a login that the server keeps. It runs only
    /// [`with_login`](Self::with_login).
    pub fn managed(
        id: &ProviderInstanceId,
        settings: CodexSettings,
        variables: &[Variable],
        host: &Env,
        user_home: &Path,
        state_dir: &Path,
    ) -> Self {
        let home = layout(id, &settings, state_dir, user_home);
        let mut env = own_env(host, variables, user_home);
        home.apply(&mut env);
        let folder = home.effective().unwrap_or(&home.shared);
        set(&mut env, "CODEX_HOME", folder.display().to_string());
        for name in LEADS_ELSEWHERE {
            env.remove(std::ffi::OsStr::new(name));
        }
        Self::of(settings, env, home)
    }

    /// With the Codex at `program`. The person's own arguments and program are
    /// not used.
    #[must_use]
    pub fn with_login(&self, program: &Path, login: &Login) -> Self {
        let mut ready = self.clone();
        ready.settings.binary_path = program.display().to_string();
        ready.settings.launch_args = launch_args(login);
        ready
    }
}
