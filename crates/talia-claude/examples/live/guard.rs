//! Keeps a live run away from the setup of the person whose login it uses.
//!
//! [`Bare`] starts every `claude` with that login but without the hooks,
//! plugins and MCP servers of its settings; [`Bare::check`] proves it on a first
//! process before anything is asked of the model. The driver itself never sees
//! the real configuration directory, so it reads none of its files.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use talia_claude_cli::transport::{Connection, ProcessControl};
use talia_claude_cli::{
    Command, Env, Error, Options, ProcessSpawner, Query, RandomIds, Spawner, StderrHandler,
    UserMessage,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};

use crate::Failure;

/// Flags that would load something, with a value after `=` or as the next word.
const REPLACED: [&str; 3] = ["--setting-sources", "--plugin-dir", "--mcp-config"];

/// The folders of one run and the login it uses.
#[derive(Clone)]
pub struct Bare {
    login: PathBuf,
    /// Where the turns run. Claude keeps their transcripts in a folder named
    /// after it.
    pub work: PathBuf,
    home: PathBuf,
    /// What the driver marks its processes with, to end what they leave behind.
    marker: Option<String>,
}

impl Bare {
    /// Fails without a `CLAUDE_CONFIG_DIR`, and in a folder that is not empty.
    pub fn new(folder: &Path) -> Result<Self, Failure> {
        let login = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty());
        let login = login.ok_or("set CLAUDE_CONFIG_DIR to the configuration with the login")?;
        let folder = folder.canonicalize()?;
        if std::fs::read_dir(&folder)?.next().is_some() {
            return Err(format!("{} is not empty", folder.display()).into());
        }
        let bare = Self {
            login: PathBuf::from(login).canonicalize()?,
            work: folder.join("work"),
            home: folder.join("home"),
            marker: None,
        };
        if bare.transcripts().exists() {
            return Err(format!("{} was used before", folder.display()).into());
        }
        std::fs::create_dir(&bare.work)?;
        // The driver has to find the transcripts of this run, and only those.
        let projects = bare.config().join("projects");
        std::fs::create_dir_all(&projects)?;
        std::os::unix::fs::symlink(bare.transcripts(), projects.join(bare.name()))?;
        Ok(bare)
    }

    pub fn marked(&self, marker: String) -> Self {
        Self {
            marker: Some(marker),
            ..self.clone()
        }
    }

    /// The name Claude gives the folder of the transcripts.
    fn name(&self) -> String {
        let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
        self.work.display().to_string().chars().map(plain).collect()
    }

    fn transcripts(&self) -> PathBuf {
        self.login.join("projects").join(self.name())
    }

    /// The configuration directory the driver believes in.
    fn config(&self) -> PathBuf {
        self.home.join(".claude")
    }

    /// The environment of the server that is played here.
    pub fn env(&self) -> Env {
        let kept = ["PATH", "USER", "LOGNAME", "SHELL", "LANG", "TERM"];
        let mut env: Env = kept
            .iter()
            .filter_map(|name| Some((OsString::from(name), std::env::var_os(name)?)))
            .collect();
        env.insert("HOME".into(), self.home.clone().into());
        env.insert("CLAUDE_CONFIG_DIR".into(), self.config().into());
        env
    }

    /// Starts a `claude` as the driver's are started and stops unless it says
    /// that it has no hooks, no MCP servers and only the plugins it ships with.
    ///
    /// Claude writes `init` only when it is sent something, so it is sent
    /// `/cost`, which it answers itself: no request goes to the API.
    pub async fn check(&self, model: &str) -> Result<(), Failure> {
        let ids: Arc<RandomIds> = Arc::default();
        let options = Options {
            env: Some(self.env()),
            cwd: Some(self.work.clone()),
            model: Some(model.to_owned()),
            persist_session: Some(false),
            ..Options::new("claude")
        };
        let (query, mut messages) = Query::start(options, self, ids)?;
        query.initialization_result().await?;
        let servers = query.mcp_server_status().await?;
        let settings = query.get_settings().await?;
        for name in ["hooks", "enabledPlugins", "mcpServers"] {
            if settings["effective"].get(name).is_some() {
                return Err(format!("the settings of this run still have {name}").into());
            }
        }
        if !servers.is_empty() {
            return Err(format!("{} MCP servers are still there", servers.len()).into());
        }
        query.send(UserMessage::text("/cost"))?;
        let mut checked = false;
        while let Some(message) = messages.next().await {
            let message = message?;
            if message.subtype() == Some("init") {
                refuse_init(&message.raw)?;
                checked = true;
            }
            if message.kind() == "result" {
                break;
            }
        }
        query.close();
        query.wait_exit().await;
        if !checked {
            return Err("claude wrote no init message to check".into());
        }
        println!("checked: no hooks, no MCP servers, only built-in plugins");
        Ok(())
    }

    /// Deletes the transcripts of this run.
    pub fn clean(&self) -> Result<(), Failure> {
        match std::fs::remove_dir_all(self.transcripts()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}

/// An error unless this `system/init` has no MCP servers and no plugins but
/// those that are part of Claude Code.
fn refuse_init(init: &Value) -> Result<(), String> {
    let list = |name: &str| {
        let list = init[name].as_array();
        list.ok_or(format!("init does not say which {name} there are"))
    };
    let servers = list("mcp_servers")?.len();
    let builtin = |plugin: &&Value| {
        let source = plugin["source"].as_str().unwrap_or_default();
        plugin["path"] == "builtin" && source.ends_with("@builtin")
    };
    let plugins = list("plugins")?;
    let foreign = plugins.len() - plugins.iter().filter(builtin).count();
    if servers + foreign > 0 {
        return Err(format!(
            "claude loaded {servers} MCP servers and {foreign} plugins of the user"
        ));
    }
    Ok(())
}

impl Spawner for Bare {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let mut command = command.clone();
        command.args = own_flags(command.args);
        command
            .env
            .insert("CLAUDE_CONFIG_DIR".into(), self.login.clone().into());
        let mut connection = ProcessSpawner {
            marker: self.marker.clone(),
            ..ProcessSpawner::default()
        }
        .spawn(&command, stderr)?;
        let control = Arc::clone(&connection.control);
        connection.stdout = watched(connection.stdout, control);
        Ok(connection)
    }
}

fn own_flags(args: Vec<String>) -> Vec<String> {
    let mut kept = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if REPLACED.contains(&arg.as_str()) {
            args.next();
            continue;
        }
        let name = arg.split('=').next().unwrap_or_default();
        if !REPLACED.contains(&name) {
            kept.push(arg);
        }
    }
    let own = ["--strict-mcp-config", "--setting-sources=project"];
    kept.extend(own.map(str::to_owned));
    kept
}

/// Passes the lines on, and kills a `claude` whose `init` shows more than the
/// first process did.
fn watched(
    stdout: Box<dyn AsyncRead + Send + Unpin>,
    control: Arc<dyn ProcessControl>,
) -> Box<dyn AsyncRead + Send + Unpin> {
    let (mut sender, receiver) = tokio::io::duplex(1 << 20);
    let raw = std::env::var_os("TALIA_LIVE_RAW").is_some();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).split(b'\n');
        while let Ok(Some(mut line)) = lines.next_segment().await {
            let message = serde_json::from_slice::<Value>(&line).unwrap_or_default();
            let init = message["subtype"] == "init";
            if init && let Err(why) = refuse_init(&message) {
                eprintln!("stopped: {why}");
                control.kill();
                return;
            }
            // An init, limits and answers to requests tell about the login.
            let kind = message["type"].as_str().unwrap_or_default();
            if raw
                && !init
                && !matches!(
                    kind,
                    "stream_event" | "control_response" | "rate_limit_event"
                )
            {
                println!("raw: {message}");
            }
            line.push(b'\n');
            if sender.write_all(&line).await.is_err() {
                return;
            }
        }
    });
    Box::new(receiver)
}
