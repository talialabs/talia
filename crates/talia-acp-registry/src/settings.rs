//! One instance as the settings describe it (`AcpRegistrySettings`), with the
//! environment its agent gets (`mergeProviderInstanceEnvironment`).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use talia_claude::launch::expand_home;
use talia_claude::settings::{Variable, set, var};
use talia_claude_cli::Env;
use talia_prims::js::trim;

use crate::index::Kind;

/// Variables whose `~/` stands for the home folder (`expandHomeVariable`).
const HOME_VARIABLES: [&str; 3] = ["CODEX_HOME", "CLAUDE_CONFIG_DIR", "GROK_HOME"];

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    source: Option<String>,
    enabled: Option<bool>,
    agent_id: String,
    command_path: String,
    command_args: Vec<String>,
    auth_method_id: String,
    custom_models: Vec<Value>,
    /// `auto`, or the one kind of download to take.
    distribution: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    enabled: Option<bool>,
    environment: Option<Vec<Variable>>,
    config: Option<Config>,
}

/// Where the agent's program comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// An agent of the public registry, by its id there.
    Registry(String),
    /// A command of the user's own.
    Local,
}

/// One instance: its settings and the environment of its agent.
#[derive(Clone)]
pub struct Instance {
    pub enabled: bool,
    pub source: Source,
    /// The command, or the program that replaces a registry agent's own.
    pub command_path: String,
    pub command_args: Vec<String>,
    /// How to sign in when the agent asks for it; empty takes its first way.
    pub auth_method_id: String,
    pub custom_models: Vec<Value>,
    /// The one kind of download a registry agent is taken as; `None` for the
    /// first it has.
    pub distribution: Option<Kind>,
    pub env: Env,
    pub home: PathBuf,
    /// What the instance itself sets in `env`, by name.
    pub variables: std::collections::BTreeMap<String, Option<String>>,
}

impl Instance {
    pub fn read(entry: &Value, host: &Env, home: &Path) -> Result<Self, serde_json::Error> {
        let entry = if entry.is_null() {
            Entry::default()
        } else {
            Entry::deserialize(entry)?
        };
        let config = entry.config.unwrap_or_default();
        let trimmed = |text: &str| trim(text).to_owned();
        let set_here = entry.environment.unwrap_or_default();
        let variables = set_here
            .iter()
            .map(|it| (it.name.clone(), it.value.clone()))
            .collect();
        let env = environment(host, set_here, home);
        let home = var(&env, "HOME")
            .filter(|home| !home.is_empty())
            .map_or(home.into(), PathBuf::from);
        let source = if config.source.as_deref() == Some("local") {
            Source::Local
        } else {
            Source::Registry(trimmed(&config.agent_id))
        };
        Ok(Self {
            enabled: entry.enabled != Some(false) && config.enabled != Some(false),
            source,
            command_path: trimmed(&config.command_path),
            command_args: config.command_args,
            auth_method_id: trimmed(&config.auth_method_id),
            custom_models: config.custom_models,
            distribution: match config.distribution.as_str() {
                "binary" => Some(Kind::Binary),
                "npx" => Some(Kind::Npx),
                "uvx" => Some(Kind::Uvx),
                _ => None,
            },
            env,
            home,
            variables,
        })
    }

    /// The file name of a local agent's command, which says whose it is.
    #[must_use]
    pub fn local_program(&self) -> Option<&str> {
        let local = self.source == Source::Local;
        local
            .then(|| self.command_path.rsplit(['/', '\\']).next())
            .flatten()
    }

    /// Whether this is the agent with the registry id `id`, or a local command
    /// whose file has one of the names `programs`.
    #[must_use]
    pub fn is_agent(&self, id: &str, programs: &[&str]) -> bool {
        match &self.source {
            Source::Registry(agent) => agent == id,
            Source::Local => self
                .local_program()
                .is_some_and(|program| programs.iter().any(|it| program.eq_ignore_ascii_case(it))),
        }
    }

    /// Whether the agent is to reach the server's tools over HTTP where others
    /// get a stdio bridge (`useHttpMcpServers`): Copilot rejects stdio servers
    /// from its client, and Command Code cannot start the bridge on Windows.
    #[must_use]
    pub fn wants_http_mcp(&self) -> bool {
        self.is_copilot() || self.is_command_code()
    }

    /// How the server's tools are listed for this agent (`deferMcpTools`).
    /// Claude finds tools on demand by itself, Copilot hears
    /// `tools/list_changed`, and the others go through `tool_call`.
    #[must_use]
    pub fn tool_exposure(&self) -> Option<&'static str> {
        if self.is_copilot() {
            return Some("deferred");
        }
        let claude = self.is_agent("claude-acp", &["claude-agent-acp"]);
        (!claude).then_some("deferred-proxy")
    }

    /// Mistral Vibe, under one of the names of its command.
    #[must_use]
    pub(crate) fn is_vibe(&self) -> bool {
        let names = ["vibe", "vibe-acp", "mistral-vibe", "mistral-vibe-acp"];
        self.is_one_of(&["mistral-vibe"], &names)
    }

    /// Claude over ACP.
    pub(crate) fn is_claude(&self) -> bool {
        self.is_one_of(&["claude-acp"], &["claude-agent-acp"])
    }

    pub(crate) fn is_droid(&self) -> bool {
        self.is_one_of(&["factory-droid"], &["droid", "factory-droid"])
    }

    /// OMP, which only a local command is.
    pub(crate) fn is_omp(&self) -> bool {
        self.is_one_of(&[], &["omp"])
    }

    pub(crate) fn is_opencode(&self) -> bool {
        let ids = ["opencode", "opencode-v2"];
        self.is_one_of(&ids, &["opencode", "opencode-v2"])
    }

    /// Whether this is one of the registry's agents `ids`, or a local command
    /// with one of the names `programs`, with `.exe`, `.cmd` or neither.
    fn is_one_of(&self, ids: &[&str], programs: &[&str]) -> bool {
        match (&self.source, self.local_program()) {
            (Source::Registry(agent), _) => ids.contains(&agent.as_str()),
            (Source::Local, Some(program)) => {
                let program = program.to_ascii_lowercase();
                let bare = program.strip_suffix(".exe");
                let bare = bare.or_else(|| program.strip_suffix(".cmd"));
                programs.contains(&bare.unwrap_or(&program))
            }
            (Source::Local, None) => false,
        }
    }

    pub(crate) fn is_copilot(&self) -> bool {
        let programs = ["copilot", "copilot.exe", "copilot.cmd"];
        self.is_agent("github-copilot-cli", &programs)
    }

    /// A local command that is Command Code, by its name or its entry point.
    fn is_command_code(&self) -> bool {
        let Some(program) = self.local_program() else {
            return false;
        };
        let program = program.to_ascii_lowercase();
        let program = program.strip_suffix(".exe").unwrap_or(&program);
        ["cmdc", "command-code", "commandcode"].contains(&program)
            || self.command_args.iter().any(|argument| {
                let path = format!("/{}", argument.replace('\\', "/").to_ascii_lowercase());
                path.contains("/node_modules/command-code/")
                    || path.ends_with("/command-code/dist/index.mjs")
                    || path.ends_with("/command-code/dist/cli.mjs")
            })
    }

    pub fn expanded(&self, path: &str) -> String {
        expand_home(path, &self.home)
    }
}

/// The environment an instance's agent gets: the server's with what the
/// instance sets (`mergeProviderInstanceEnvironment`).
#[must_use]
pub fn environment(host: &Env, variables: Vec<Variable>, home: &Path) -> Env {
    let mut env = host.clone();
    let switch = OsStr::new(talia_agent_scope::SWITCH);
    if env
        .get(switch)
        .is_some_and(|it| !talia_agent_scope::is_passed_on(it.as_ref()))
    {
        env.remove(switch);
    }
    for Variable { name, value } in variables {
        match value {
            Some(value) if HOME_VARIABLES.contains(&name.as_str()) => {
                set(&mut env, &name, expand_home(&value, home));
            }
            Some(value) => set(&mut env, &name, value),
            // A secret nobody resolved must not be replaced by the server's own.
            None => {
                env.remove(OsStr::new(&name));
            }
        }
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_get_the_switch_of_the_scopes_only_where_it_turns_them_off() {
        for (switch, kept) in [
            ("1", &["KEPT"][..]),
            ("0", &["KEPT", "TALIA_AGENT_SCOPES"]),
            ("", &["KEPT", "TALIA_AGENT_SCOPES"]),
        ] {
            let mut host = Env::new();
            set(&mut host, talia_agent_scope::SWITCH, switch);
            set(&mut host, "KEPT", "1");
            // Also fx and Kiro.
            let env = environment(&host, Vec::new(), Path::new("/home/someone"));
            assert_eq!(env.into_keys().collect::<Vec<_>>(), kept, "{switch:?}");
        }
    }
}
