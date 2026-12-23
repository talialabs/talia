//! What to run for a `shell.openInEditor`, and running it
//! (`process/externalLauncher.ts`).

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use talia_contracts::EditorId;
use talia_contracts_rpc::{LaunchEditorInput, LaunchEditorInputPosition};
use tokio::process::Command;

use crate::discover::Editors;
use crate::find;
use crate::host::Platform;
use crate::lookup;
use crate::run::{Ran, run};
use crate::table::{EDITORS, Editor, Style};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub editor: EditorId,
    /// What was opened, for the error.
    pub target: String,
    pub command: String,
    pub args: Vec<String>,
    /// Waited for, and its exit status read: macOS says only that way that
    /// Finder cannot show a file.
    pub wait: bool,
}

#[derive(Debug)]
pub enum Error {
    CommandNotFound(EditorId, String),
    Unsupported(EditorId),
    RevealTargetMissing(EditorId, String),
    Spawn(Box<Launch>, SpawnFailure),
}

#[derive(Debug)]
pub enum SpawnFailure {
    Io(io::Error),
    Status(String),
}

/// What a `shell.openInEditor` has left to do.
#[derive(Debug)]
pub enum Plan {
    /// The file manager has shown the file already.
    Shown,
    Start(Launch),
}

/// `Schema.Defect` of what a failed start was caused by.
fn cause(launch: &Launch, failure: &SpawnFailure) -> Value {
    let error = |message: String| json!({ "name": "Error", "message": message });
    match failure {
        SpawnFailure::Status(status) => error(format!("{} exited with {status}", launch.command)),
        SpawnFailure::Io(failed) => {
            let (reason, code) = match failed.kind() {
                io::ErrorKind::NotFound => ("NotFound", "ENOENT"),
                io::ErrorKind::PermissionDenied => ("PermissionDenied", "EACCES"),
                _ => return error(failed.to_string()),
            };
            let line = std::iter::once(&launch.command).chain(&launch.args);
            let line: Vec<&str> = line.map(String::as_str).collect();
            json!({
                "name": "PlatformError",
                "message": format!("{reason}: ChildProcess.spawn ({})", line.join(" ")),
                "cause": error(format!("spawn {} {code}", launch.command)),
            })
        }
    }
}

impl Error {
    /// The `ExternalLauncherError` as upstream writes it.
    #[must_use]
    pub fn wire(&self) -> Value {
        match self {
            Self::CommandNotFound(editor, command) => json!({
                "_tag": "ExternalLauncherCommandNotFoundError",
                "editor": editor.as_str(),
                "command": command,
            }),
            Self::Unsupported(editor) => json!({
                "_tag": "ExternalLauncherUnsupportedEditorError",
                "editor": editor.as_str(),
            }),
            Self::RevealTargetMissing(editor, target) => json!({
                "_tag": "ExternalLauncherRevealTargetMissingError",
                "editor": editor.as_str(),
                "target": target,
            }),
            Self::Spawn(launch, failure) => json!({
                "_tag": "ExternalLauncherEditorSpawnError",
                "command": launch.command,
                "args": launch.args,
                "cause": cause(launch, failure),
                "editor": launch.editor.as_str(),
                "target": launch.target,
            }),
        }
    }
}

static POSITION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(.*?):([0-9]+)(?::([0-9]+))?$").ok());
static NUMBERED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r":[0-9]+(:|$)").ok());

struct At<'a> {
    path: &'a str,
    line: String,
    column: Option<String>,
}

/// `path:line:column` of a target that was not given a position.
fn parse_target(target: &str) -> Option<At<'_>> {
    let found = POSITION.as_ref()?.captures(target)?;
    let path = found.get(1).filter(|path| !path.is_empty())?.as_str();
    Some(At {
        path,
        line: found.get(2)?.as_str().to_owned(),
        column: found.get(3).map(|column| column.as_str().to_owned()),
    })
}

fn joined(path: &str, line: &str, column: Option<&str>) -> String {
    match column {
        Some(column) => format!("{path}:{line}:{column}"),
        None => format!("{path}:{line}"),
    }
}

/// Whether JavaScript's `Number` reads a number of `text`. Near enough for the
/// pieces of a path between colons.
fn is_number(text: &str) -> bool {
    let text = text.trim();
    text.is_empty() || text.parse::<f64>().is_ok_and(f64::is_finite)
}

/// The position a client gave, if it gave one at all.
type Position = Option<LaunchEditorInputPosition>;

fn line_of(position: &LaunchEditorInputPosition) -> Option<String> {
    position.line.flatten().map(|line| line.to_string())
}

fn column_of(position: &LaunchEditorInputPosition) -> Option<String> {
    position.column.flatten().map(|column| column.to_string())
}

/// `resolveCommandEditorArgs`.
fn editor_args(
    editor: &Editor,
    target: &str,
    is_folder: bool,
    project_root: Option<&str>,
    position: &Position,
) -> Vec<String> {
    let at = match position {
        None => parse_target(target),
        Some(position) => line_of(position).map(|line| At {
            path: target,
            line,
            column: column_of(position),
        }),
    };
    let positioned = match &at {
        Some(at) => joined(at.path, &at.line, at.column.as_deref()),
        None => target.to_owned(),
    };
    let owned = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect();
    match editor.style {
        Style::DirectPath => vec![positioned],
        Style::Goto => {
            // A folder wins over a position: `build:2026` is a folder's name.
            // Without a window flag VS Code may replace the last window.
            if is_folder {
                return owned(&["--new-window", target]);
            }
            // VS Code splits every numeric colon segment, the file name's too.
            if position.is_some() && target.split(':').any(is_number) {
                return owned(&[target]);
            }
            match at {
                Some(_) => owned(&["--goto", &positioned]),
                None => owned(&[target]),
            }
        }
        Style::LineColumn => {
            let Some(at) = at else {
                return owned(&[target]);
            };
            // Only a positioned target gets the root: a folder would open as a
            // second project.
            let mut args: Vec<String> = project_root.map(str::to_owned).into_iter().collect();
            args.extend(["--line".to_owned(), at.line]);
            // JetBrains count `--column` from 0.
            if let Some(column) = at.column {
                let column = column.parse::<u64>().unwrap_or_default();
                args.extend(["--column".to_owned(), column.saturating_sub(1).to_string()]);
            }
            args.push(at.path.to_owned());
            args
        }
    }
}

/// `pathToFileURL(path).href`.
fn file_url(path: &str) -> String {
    let path = std::path::absolute(path).map_or_else(
        |_| path.to_owned(),
        |path| path.to_string_lossy().into_owned(),
    );
    let mut url = "file://".to_owned();
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => url.push(char::from(byte)),
            b'-' | b'.' | b'_' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b','
            | b';' | b'=' | b':' | b'@' | b'/' => url.push(char::from(byte)),
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

fn folder_of(path: &str) -> String {
    match Path::new(path).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_string_lossy().into_owned(),
        _ => ".".to_owned(),
    }
}

impl Editors {
    /// `resolveEditorLaunch`. `cwd` and `project_root` have `~` expanded.
    async fn resolve(
        &self,
        input: &LaunchEditorInput,
        cwd: &str,
        project_root: Option<&str>,
    ) -> Result<Launch, Error> {
        let host = self.editor_host().await;
        let id = input.editor;
        let editor = EDITORS.iter().find(|editor| editor.id == id);
        let editor = editor.ok_or(Error::Unsupported(id))?;
        let mut position: Position = input.position.clone().flatten();
        let line = position.as_ref().and_then(line_of);
        if id == EditorId::Zed
            && let (Some(line), Some(given)) = (line, &position)
        {
            // Zed takes an existing path before a position.
            let numbered = NUMBERED.as_ref().is_some_and(|n| n.is_match(cwd));
            let spelled = joined(cwd, &line, column_of(given).as_deref());
            if numbered || Path::new(&spelled).exists() {
                position = Some(LaunchEditorInputPosition {
                    line: None,
                    column: None,
                });
            }
        }
        let launch = |command: String, args: Vec<String>, target: &str| Launch {
            editor: id,
            target: target.to_owned(),
            command,
            args,
            wait: false,
        };
        if let Some(first) = editor.commands.first() {
            let found = find::find(self.env(), &host, editor).await;
            let found = found.ok_or_else(|| Error::CommandNotFound(id, (*first).to_owned()))?;
            let is_folder = editor.style == Style::Goto && Path::new(cwd).is_dir();
            let mut args: Vec<String> = found
                .base_args
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect();
            args.extend(editor_args(editor, cwd, is_folder, project_root, &position));
            return Ok(launch(found.command, args, cwd));
        }

        let command = self.file_manager(&host).await;
        let command = command.ok_or(Error::Unsupported(id))?;
        // Without a position, `a.js:12` is a diagnostic's suffix unless a file
        // of that name is there.
        let at = position.is_none().then(|| parse_target(cwd)).flatten();
        let target = match at {
            Some(at) if !Path::new(cwd).exists() => at.path,
            _ => cwd,
        };
        if input.reveal.flatten() == Some(true) {
            if !Path::new(target).exists() {
                return Err(Error::RevealTargetMissing(id, cwd.to_owned()));
            }
            return Ok(match host.platform {
                Platform::Mac => Launch {
                    wait: true,
                    ..launch(
                        "open".to_owned(),
                        vec!["-R".to_owned(), target.to_owned()],
                        target,
                    )
                },
                Platform::Linux => launch(command.to_owned(), vec![folder_of(target)], target),
            });
        }
        Ok(launch(command.to_owned(), vec![target.to_owned()], target))
    }

    /// Asks the file manager over D-Bus to show the file selected.
    async fn revealed(&self, target: &str) -> bool {
        let host = self.host();
        if !lookup::available(host, "gdbus") {
            return false;
        }
        let mut gdbus = Command::new("gdbus");
        gdbus.env_clear().envs(&host.env).args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
            // A file URL encodes the quotes and backslashes GVariant would read.
            &format!("[\"{}\"]", file_url(target)),
            "",
        ]);
        matches!(run(self.env(), gdbus).await, Ran::Ended(true, _))
    }

    /// The environment of what is started.
    pub async fn environment(&self) -> BTreeMap<OsString, OsString> {
        let host = self.host();
        let mut env = host.env.clone();
        talia_prims::app_image::strip(&mut env);
        // An Electron app would start as Node with it, and end.
        env.remove(&OsString::from("ELECTRON_RUN_AS_NODE"));
        for (name, value) in self.session_env(host).await {
            env.insert(name.into(), value.into());
        }
        env
    }

    /// Starts it on its own: it outlives the call and the server.
    ///
    /// # Errors
    ///
    /// When the command is not there or cannot be started.
    pub async fn start(&self, launch: Launch) -> Result<(), Error> {
        if !lookup::available(self.host(), &launch.command) {
            return Err(Error::CommandNotFound(launch.editor, launch.command));
        }
        let env = self.environment().await;
        let mut command = Command::new(&launch.command);
        command
            .args(&launch.args)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        let failed = |launch: Launch, failure| Error::Spawn(Box::new(launch), failure);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => return Err(failed(launch, SpawnFailure::Io(error))),
        };
        talia_prims::descriptors::give_back(child.id());
        // It outlives the server, and one from a snap leaves its group at once.
        if let Some(id) = child.id() {
            talia_agent_scope::not_spared(id);
        }
        if !launch.wait {
            // Collected when it ends, so that it leaves nothing behind.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            return Ok(());
        }
        match child.wait().await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => {
                let status = status
                    .code()
                    .map_or_else(|| status.to_string(), |code| format!("status {code}"));
                Err(failed(launch, SpawnFailure::Status(status)))
            }
            Err(error) => Err(failed(launch, SpawnFailure::Io(error))),
        }
    }

    /// `launchEditor` up to the start.
    ///
    /// # Errors
    ///
    /// When the editor is not there or cannot open the target.
    pub async fn plan(&self, input: &LaunchEditorInput) -> Result<Plan, Error> {
        let home = &self.host().home;
        let expanded = |path: &str| expand_home(path, home);
        let cwd = expanded(&input.cwd);
        let root = input.project_root.clone().flatten();
        let root = root.map(|root| expanded(root.as_str()));
        let launch = self.resolve(input, &cwd, root.as_deref()).await?;
        if launch.editor == EditorId::FileManager
            && input.reveal.flatten() == Some(true)
            && launch.command == "xdg-open"
            && self.revealed(&launch.target).await
        {
            return Ok(Plan::Shown);
        }
        Ok(Plan::Start(launch))
    }

    /// `shell.openInEditor`.
    ///
    /// # Errors
    ///
    /// When the editor is not there or cannot be started.
    pub async fn open(&self, input: &LaunchEditorInput) -> Result<(), Error> {
        match self.plan(input).await? {
            Plan::Shown => Ok(()),
            Plan::Start(launch) => self.start(launch).await,
        }
    }
}

/// `expandHomePath`: clients send `~/` paths as written, and no shell runs.
fn expand_home(path: &str, home: &str) -> String {
    let rest = match path {
        "~" => "",
        _ => match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
            Some(rest) => rest,
            None => return path.to_owned(),
        },
    };
    let joined = Path::new(home).join(rest);
    let joined = joined.to_string_lossy();
    match joined.strip_suffix('/') {
        Some(trimmed) if !trimmed.is_empty() => trimmed.to_owned(),
        _ => joined.into_owned(),
    }
}
