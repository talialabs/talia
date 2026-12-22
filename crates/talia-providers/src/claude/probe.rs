//! Asking the CLI: `claude --version`, and a session that is opened, asked what
//! it knows and closed without a prompt ever being sent.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_claude_cli::executable::{self, VersionError};
use talia_claude_cli::options::{Env, Options, Settings};
use talia_claude_cli::process::ProcessSpawner;
use talia_claude_cli::{Query, RandomIds};

use crate::host::Host;

/// What `claude --version` came to.
#[derive(Debug)]
pub enum Version {
    Ran(Option<String>),
    /// It exited with a failure. Upstream reads no version from that.
    Failed,
    TimedOut,
    NotFound,
    /// It could not be started for another reason.
    NotStarted,
}

pub async fn version(host: &Host, executable: &str, env: &Env) -> Version {
    let run = executable::version_in(executable, env, Some(&host.state_dir));
    match tokio::time::timeout(host.timeouts.version, run).await {
        Ok(Ok(version)) => Version::Ran(version),
        Ok(Err(VersionError::Failed { .. })) => Version::Failed,
        Ok(Err(VersionError::Spawn(error))) if error.kind() == std::io::ErrorKind::NotFound => {
            Version::NotFound
        }
        Ok(Err(VersionError::Spawn(_))) => Version::NotStarted,
        Ok(Err(VersionError::Timeout)) | Err(_) => Version::TimedOut,
    }
}

/// What the CLI said about the account and itself.
#[derive(Debug, Default)]
pub struct Answer {
    pub email: Option<String>,
    pub subscription_type: Option<String>,
    pub token_source: Option<String>,
    pub api_key_source: Option<String>,
    pub api_provider: Option<String>,
    /// Slash commands as sent.
    pub commands: Vec<Value>,
    /// Models as sent.
    pub models: Vec<Value>,
    /// The answer to `get_settings`; `None` if there was none.
    pub settings: Option<Value>,
    /// The answer to `get_usage`; `None` if there was none.
    pub usage: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    TimedOut,
    Failed,
}

/// Environment variables of a launch argument's settings that the probe passes
/// on, so that it signs in as chats do.
pub type AuthEnv = serde_json::Map<String, Value>;

/// What to ask after `initialize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Everything,
    /// For a reading of the limits alone.
    Usage,
    /// For what `initialize` itself says: the commands of a folder.
    Commands,
}

/// Asks a CLI that runs in `folder`, or in the server's own.
pub async fn ask(
    host: &Host,
    executable: &str,
    env: &Env,
    auth_env: AuthEnv,
    folder: Option<&Path>,
    wanted: Ask,
) -> Result<Answer, Failure> {
    let mut env = env.clone();
    for (name, value) in [
        ("MISE_OFFLINE", "1"),
        ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
        ("CLAUDE_CODE_AUTO_CONNECT_IDE", "0"),
        ("CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL", "1"),
    ] {
        env.insert(name.into(), value.into());
    }
    env.remove(std::ffi::OsStr::new("FORCE_CODE_TERMINAL"));

    let mut options = Options::new(executable);
    options.cwd = Some(folder.unwrap_or(&host.state_dir).to_owned());
    options.env = Some(env);
    options.persist_session = Some(false);
    options.setting_sources = Some(["user", "project", "local"].map(str::to_owned).to_vec());
    options.strict_mcp_config = !host.managed_dir.join("managed-mcp.json").exists();
    // Hooks stay off so that a health check runs nothing of the user's.
    let mut settings = json!({"disableAllHooks": true});
    // Credentials stay off the command line: they go into a private file that
    // lives as long as the probe.
    let file = if auth_env.is_empty() {
        options.settings = Some(Settings::Inline(settings));
        None
    } else {
        settings["env"] = Value::Object(auth_env);
        let file = write_private(&settings).map_err(|_| Failure::Failed)?;
        options.settings = Some(Settings::Path(file.path().display().to_string()));
        Some(file)
    };

    let answer = run(host, options, wanted).await;
    drop(file);
    answer
}

fn write_private(settings: &Value) -> std::io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix("talia-claude-probe-")
        .suffix(".json")
        .tempfile()?;
    std::io::Write::write_all(&mut file, talia_json::stringify(settings).as_bytes())?;
    Ok(file)
}

async fn run(host: &Host, options: Options, wanted: Ask) -> Result<Answer, Failure> {
    // Dropping the query, also when this future is dropped, ends the process.
    let (query, _messages) = Query::start(
        options,
        &ProcessSpawner::default(),
        Arc::new(RandomIds::default()),
    )
    .map_err(|_| Failure::Failed)?;
    let initialized =
        tokio::time::timeout(host.timeouts.initialize, query.initialization_result()).await;
    let initialized = match initialized {
        Ok(Ok(initialized)) => initialized,
        Ok(Err(error)) => {
            tracing::warn!(%error, "Claude capability probe failed");
            return Err(Failure::Failed);
        }
        Err(_) => {
            tracing::warn!("Claude capability probe timed out");
            return Err(Failure::TimedOut);
        }
    };
    // Each has its own deadline, so that a slow one costs nothing else. The
    // scan of transcripts behind `behaviors` is skipped: only limits are read.
    let settings = async {
        if wanted != Ask::Everything {
            return None;
        }
        tokio::time::timeout(host.timeouts.settings, query.get_settings())
            .await
            .ok()
            .and_then(Result::ok)
    };
    let usage = async {
        if wanted == Ask::Commands {
            return None;
        }
        tokio::time::timeout(host.timeouts.usage, query.get_usage(true))
            .await
            .ok()
            .and_then(Result::ok)
    };
    let (usage, settings) = tokio::join!(usage, settings);
    query.close();
    let account = |key: &str| {
        let value = initialized.account()?.get(key)?.as_str()?;
        Some(value.to_owned())
    };
    Ok(Answer {
        email: account("email"),
        subscription_type: account("subscriptionType"),
        token_source: account("tokenSource"),
        api_key_source: account("apiKeySource"),
        api_provider: account("apiProvider"),
        commands: initialized.commands().to_vec(),
        models: initialized.models().to_vec(),
        settings,
        usage,
    })
}
