//! The MCP servers `agy` loads from its profile's own files
//! (`readAntigravityProfileMcpNames`). A session that is given one of these
//! names again keeps a second copy of the server, so it is left out. Only names
//! are read.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{CONTENT_TYPE, HOST};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use talia_acp::js::{Object, object, text};
use talia_acp::regex;
use talia_acp::runtime::Startup;
use talia_prims::Clock;
use tokio::net::TcpStream;

/// Where a plugin says what it is, first found counts.
const MANIFESTS: [&[&str]; 3] = [
    &[".antigravity-plugin", "plugin.json"],
    &[".gemini-plugin", "plugin.json"],
    &["plugin.json"],
];

#[derive(Deserialize)]
struct Server {
    #[serde(default, deserialize_with = "present")]
    disabled: Option<bool>,
}

#[derive(Deserialize)]
struct Config {
    #[serde(rename = "mcpServers")]
    servers: BTreeMap<String, Server>,
}

#[derive(Deserialize)]
struct Preferences {
    #[serde(default, deserialize_with = "present")]
    plugins: Option<BTreeMap<String, Preference>>,
}

#[derive(Deserialize)]
struct Preference {
    #[serde(default, deserialize_with = "present")]
    enabled: Option<bool>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default, deserialize_with = "present")]
    disabled: Option<bool>,
}

/// A key that is there has to hold a value: `null` does not fit upstream's
/// schema.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn enabled(config: &Path) -> Vec<String> {
    let Some(config) = read::<Config>(config) else {
        return Vec::new();
    };
    let on = config.servers.into_iter();
    on.filter(|(_, server)| server.disabled != Some(true))
        .map(|(name, _)| name)
        .collect()
}

/// Whether `agy` loads the plugin: not without a manifest, with one that does
/// not parse, or with `"disabled": true` unless the preferences enable it.
fn loaded(plugin: &Path, preferred: Option<bool>) -> bool {
    if preferred == Some(false) {
        return false;
    }
    for manifest in MANIFESTS {
        let path = manifest
            .iter()
            .fold(plugin.to_owned(), |path, part| path.join(part));
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let manifest = serde_json::from_str::<Manifest>(text);
        return manifest
            .is_ok_and(|manifest| manifest.disabled != Some(true) || preferred == Some(true));
    }
    false
}

pub(crate) fn names(profile: &Path) -> BTreeSet<String> {
    let config = profile.join("config");
    let mut names: BTreeSet<String> = enabled(&config.join("mcp_config.json"))
        .into_iter()
        .collect();
    let folder = config.join("plugins");
    let Ok(entries) = fs::read_dir(&folder) else {
        return names;
    };
    let preferences = read::<Preferences>(&config.join("config.json"));
    let preferences = preferences.and_then(|preferences| preferences.plugins);
    for entry in entries.flatten() {
        let may_be_folder = entry
            .file_type()
            .is_ok_and(|kind| kind.is_dir() || kind.is_symlink());
        let Ok(plugin) = entry.file_name().into_string() else {
            continue;
        };
        let preferred = preferences
            .as_ref()
            .and_then(|preferences| preferences.get(&plugin))
            .and_then(|preference| preference.enabled);
        if !may_be_folder || !loaded(&entry.path(), preferred) {
            continue;
        }
        // `agy` names a plugin's server `<plugin>_<server>`.
        let theirs = enabled(&entry.path().join("mcp_config.json"));
        names.extend(theirs.into_iter().map(|name| format!("{plugin}_{name}")));
    }
    names
}

regex!(
    LISTENS,
    r"(?m)^I.* server\.go:\d+\] Language server listening on random port at (\d+) for HTTP\r?$"
);

/// How long the servers have before the prompt goes without them.
const LIMIT: Duration = Duration::from_secs(10);
/// The first looks, so that a fast server does not sit out a whole step.
const EARLY: [u64; 6] = [25, 50, 75, 100, 125, 125];
const STEADY: u64 = 250;
const SETTLED: [&str; 3] = [
    "MCP_SERVER_STATUS_READY",
    "MCP_SERVER_STATUS_ERROR",
    "MCP_SERVER_STATUS_DISABLED_BY_ADMIN",
];
/// The most read of an answer.
const ANSWER: usize = 1024 * 1024;

#[derive(Deserialize)]
struct States {
    #[serde(default)]
    states: Vec<State>,
}

#[derive(Deserialize)]
struct State {
    spec: Spec,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Spec {
    server_name: String,
}

/// Asks the language server of this process how its MCP servers are. `None`:
/// it gave no answer to go by.
async fn ask(port: u16) -> Option<States> {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let io = TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await.ok()?;
    let connection = tokio::spawn(connection);
    let request =
        hyper::Request::post("/exa.language_server_pb.LanguageServerService/GetMcpServerStates")
            .header(HOST, format!("127.0.0.1:{port}"))
            .header(CONTENT_TYPE, "application/json")
            .header("Connect-Protocol-Version", "1")
            .body(Full::new(Bytes::from_static(b"{}")))
            .ok()?;
    let states = async {
        let response = sender.send_request(request).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = Limited::new(response.into_body(), ANSWER);
        let body = body.collect().await.ok()?.to_bytes();
        serde_json::from_slice(&body).ok()
    }
    .await;
    connection.abort();
    states
}

/// `waitForAntigravityProfileMcpServers`: `agy` registers the tools of its
/// profile's servers while it starts, and `log`, its own, says where to ask.
async fn settle(profile: PathBuf, log: PathBuf, clock: &dyn Clock) {
    let read = tokio::task::spawn_blocking(move || {
        let names = names(&profile);
        let log = (!names.is_empty()).then(|| fs::read(log).ok());
        (names, log.flatten())
    });
    let Ok((names, Some(log))) = read.await else {
        return;
    };
    let log = String::from_utf8_lossy(&log);
    let port = LISTENS
        .captures(&log)
        .and_then(|found| found[1].parse::<u16>().ok());
    let Some(port) = port.filter(|port| *port > 0) else {
        return;
    };
    let settled = async {
        let mut looks = EARLY.into_iter().chain(std::iter::repeat(STEADY));
        while let Some(states) = ask(port).await {
            let done: BTreeSet<&str> = states
                .states
                .iter()
                .filter(|state| SETTLED.contains(&state.status.as_str()))
                .map(|state| state.spec.server_name.as_str())
                .collect();
            if names.iter().all(|name| done.contains(name.as_str())) {
                break;
            }
            let wait = looks.next().unwrap_or(STEADY);
            clock.sleep(Duration::from_millis(wait)).await;
        }
    };
    let _ = talia_prims::clock::timeout(clock, LIMIT, settled).await;
}

/// The start of a process of `agy` that writes its own log to `log`.
pub(crate) struct ProfileServers {
    pub profile: PathBuf,
    pub log: PathBuf,
}

/// The updates that show `agy` at work on a prompt.
const AT_WORK: [&str; 6] = [
    "user_message_chunk",
    "agent_message_chunk",
    "agent_thought_chunk",
    "tool_call",
    "tool_call_update",
    "plan",
];

#[async_trait]
impl Startup for ProfileServers {
    async fn ready(&self, clock: &dyn Clock) {
        settle(self.profile.clone(), self.log.clone(), clock).await;
    }

    fn took_up(&self, params: &Object) -> bool {
        let update = object(params.get("update"));
        update
            .and_then(|update| text(update, "sessionUpdate"))
            .is_some_and(|kind| AT_WORK.contains(&kind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_profiles_servers_and_those_of_its_loaded_plugins_are_named() {
        let profile = tempfile::tempdir().unwrap();
        let root = profile.path();
        assert!(names(root).is_empty());
        write(
            root,
            "config/mcp_config.json",
            r#"{"mcpServers": {"own": {"command": "x"}, "off": {"disabled": true}}}"#,
        );
        let servers = r#"{"mcpServers": {"tool": {}}}"#;
        for (plugin, manifest) in [
            ("on", "{}"),
            ("off", r#"{"disabled": true}"#),
            ("forced", r#"{"disabled": true}"#),
            ("broken", "{"),
            ("refused", "{}"),
        ] {
            write(
                root,
                &format!("config/plugins/{plugin}/plugin.json"),
                manifest,
            );
            write(
                root,
                &format!("config/plugins/{plugin}/mcp_config.json"),
                servers,
            );
        }
        write(root, "config/plugins/bare/mcp_config.json", servers);
        write(
            root,
            "config/config.json",
            r#"{"plugins": {"forced": {"enabled": true}, "refused": {"enabled": false}}}"#,
        );
        let found: Vec<String> = names(root).into_iter().collect();
        assert_eq!(found, ["forced_tool", "on_tool", "own"]);
    }
}
