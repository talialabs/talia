//! Codex with a ChatGPT account whose login the server keeps
//! (`CodexManagedRuntime.ts`, `CodexManagedHome.ts`): it runs with a program
//! that the server chooses, and asks the server for a token each time it needs
//! one. The token is neither in its arguments nor in its environment.

use std::path::Path;

use serde_json::json;
use talia_claude::settings::{Variable, set};
use talia_codex_client::Env;
use talia_model::ProviderInstanceId;

use crate::home::Layout;
use crate::settings::{CodexSettings, Instance, own_env};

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
    /// The instance `id` with the login that the server keeps for it and the
    /// Codex at `program`. The person's own arguments and program are not used.
    pub fn with_login(
        id: &ProviderInstanceId,
        settings: CodexSettings,
        variables: &[Variable],
        host: &Env,
        (user_home, state_dir): (&Path, &Path),
        program: &Path,
        login: &Login,
    ) -> Self {
        let home = layout(id, &settings, state_dir, user_home);
        let mut env = own_env(host, variables, user_home);
        home.apply(&mut env);
        let folder = home.effective().unwrap_or(&home.shared);
        set(&mut env, "CODEX_HOME", folder.display().to_string());
        for name in LEADS_ELSEWHERE {
            env.remove(std::ffi::OsStr::new(name));
        }
        let settings = CodexSettings {
            binary_path: program.display().to_string(),
            launch_args: launch_args(login),
            custom_models: Vec::new(),
            ..settings
        };
        Self::of(settings, env, home)
    }
}
