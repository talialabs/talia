//! The MCP servers of a thread as the protocol lists them: this server's own
//! and the user's (`acpMcpContext` and `acpUserMcpServers`, `adapter.ts`).
//!
//! The values of `env` and `headers` are the user's secrets. They go to the
//! agent over its standard input, never on a command line, and nowhere else.

use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use talia_claude::mcp::variables;
use talia_contracts::{McpServerTransport, McpServerVariable};
use talia_provider::{McpServer, McpSession};

/// What the server lists them with.
#[derive(Debug, Default)]
pub(crate) struct Given<'a> {
    /// How the agent is told to list the server's own tools.
    pub exposure: Option<&'a str>,
    /// Names the agent loads from its own configuration: the session is not
    /// given those again, or the agent keeps a second copy of them.
    pub loaded_already: BTreeSet<String>,
    /// The server's `PATH`, where the commands of stdio servers are found.
    pub path: Option<String>,
}

/// Looks for the commands on disk, so not for an async worker.
pub(crate) fn list(session: Option<&McpSession>, given: &Given<'_>) -> Vec<Value> {
    let Some(session) = session else {
        return Vec::new();
    };
    let mut headers =
        vec![json!({"name": "Authorization", "value": session.authorization.reveal()})];
    headers.extend(
        given
            .exposure
            .map(|mode| json!({"name": "t3-tool-exposure", "value": mode})),
    );
    let own = (
        talia_provider::MCP_SERVER,
        json!({
            "type": "http",
            "name": talia_provider::MCP_SERVER,
            "url": session.endpoint,
            "headers": headers,
        }),
    );
    let users = session.tools.servers.iter();
    let users = users.map(|server| (server.name.as_str(), users_own(server, given)));
    [own]
        .into_iter()
        .chain(users)
        .filter(|(name, _)| !given.loaded_already.contains(*name))
        .map(|(_, server)| server)
        .collect()
}

/// `mcpServerVariableRecord` as a list of names and values.
fn pairs(list: &[McpServerVariable]) -> Value {
    let Value::Object(record) = variables(list) else {
        return Value::Array(Vec::new());
    };
    let pairs = record
        .into_iter()
        .map(|(name, value)| json!({"name": name, "value": value}));
    Value::Array(pairs.collect())
}

fn users_own(server: &McpServer, given: &Given<'_>) -> Value {
    let name = &server.name;
    match &server.transport {
        McpServerTransport::McpStdioTransport(stdio) => {
            let Value::Object(env) = variables(&stdio.env) else {
                return Value::Null;
            };
            json!({
                "name": name,
                "command": resolved(stdio.command.as_str(), &env, given.path.as_deref()),
                "args": stdio.args,
                "env": pairs(&stdio.env),
            })
        }
        McpServerTransport::McpHttpTransport(http) => json!({
            "type": "http",
            "name": name,
            "url": http.url,
            "headers": pairs(&http.headers),
        }),
    }
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

/// The whole path of a command, for an agent whose `PATH` differs. One that is
/// not found, or already is a path, stays as typed. The server's own `PATH`
/// counts, unless the entry's `env` names one.
fn resolved(command: &str, env: &Map<String, Value>, inherited: Option<&str>) -> String {
    if command.contains('/') {
        return command.to_owned();
    }
    let path = env.get("PATH").and_then(Value::as_str).or(inherited);
    let path = path.unwrap_or_default();
    if path.is_empty() {
        return command.to_owned();
    }
    let found = path.split(':').find_map(|folder| {
        let candidate = match folder {
            // An empty part is the current folder.
            "" => std::env::current_dir().ok()?.join(command),
            "." => PathBuf::from(command),
            folder => Path::new(folder).join(command),
        };
        is_executable(&candidate).then_some(candidate)
    });
    found.map_or_else(|| command.to_owned(), |found| found.display().to_string())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn executable(folder: &Path, name: &str) -> String {
        let path = folder.join(name);
        fs::write(&path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.display().to_string()
    }

    #[test]
    fn a_command_is_found_on_the_path_of_the_server_or_of_the_entry() {
        let (ours, theirs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let found = executable(ours.path(), "notes-mcp");
        let other = executable(theirs.path(), "notes-mcp");
        fs::write(ours.path().join("plain"), "not executable").unwrap();
        let inherited = format!("/nowhere:{}", ours.path().display());
        let inherited = Some(inherited.as_str());
        let none = Map::new();
        assert_eq!(resolved("notes-mcp", &none, inherited), found);
        assert_eq!(resolved("plain", &none, inherited), "plain");
        assert_eq!(resolved("absent", &none, inherited), "absent");
        assert_eq!(resolved("./notes-mcp", &none, inherited), "./notes-mcp");
        assert_eq!(resolved("notes-mcp", &none, None), "notes-mcp");
        let mut env = Map::new();
        env.insert("PATH".into(), json!(theirs.path().display().to_string()));
        assert_eq!(resolved("notes-mcp", &env, inherited), other);
    }
}
