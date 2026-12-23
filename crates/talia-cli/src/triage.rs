//! `talia triage` (`cli/triage.ts`): writes the files of a triage session
//! (`talia-triage`), finds which of Claude Code, Codex and Antigravity are on
//! `PATH`, and hands the terminal to the chosen one with a prompt that names
//! the playbook. It asks which when several are there.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, IsTerminal as _, Write};
use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::Duration;

use rustix::termios::{OptionalActions, Termios, tcgetattr, tcgetpgrp, tcsetattr};
use serde::Deserialize;
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::oneshot;

use crate::Around;
use crate::failure::Failure;
use crate::paths;
use crate::server::{self, Stop};
use crate::spec::Line;

/// How long an agent gets to end after it was asked to.
const GRACE: Duration = Duration::from_secs(3);

struct Agent {
    id: &'static str,
    command: &'static str,
    label: &'static str,
    /// The variable that moves what it keeps, and the folder in the home
    /// without it.
    state_dir_variable: &'static str,
    state_dir: &'static str,
    /// The arguments before the prompt.
    prompt_arguments: &'static [&'static str],
}

const AGENTS: &[Agent] = &[
    Agent {
        id: "claude",
        command: "claude",
        label: "Claude Code",
        state_dir_variable: "CLAUDE_CONFIG_DIR",
        state_dir: ".claude",
        prompt_arguments: &[],
    },
    Agent {
        id: "codex",
        command: "codex",
        label: "Codex",
        state_dir_variable: "CODEX_HOME",
        state_dir: ".codex",
        prompt_arguments: &[],
    },
    Agent {
        id: "antigravity",
        command: "agy",
        label: "Antigravity",
        state_dir_variable: "GEMINI_HOME",
        state_dir: ".gemini",
        prompt_arguments: &["--prompt-interactive"],
    },
];

pub(crate) const AGENT_IDS: &[&str] = &["claude", "codex", "antigravity"];

type Variables = HashMap<OsString, OsString>;

/// What the command takes from this process: its variables, which the agent
/// inherits, and the terminal. Tests make their own.
pub(crate) struct Terminal {
    variables: Variables,
    /// The answers of a person, when both ends are a terminal.
    input: Option<Box<dyn BufRead + Send>>,
    out: Box<dyn Write + Send>,
    /// The terminal an agent is started on, when standard input is one.
    tty: Option<OwnedFd>,
}

impl Terminal {
    fn this() -> Self {
        let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        Self {
            variables: std::env::vars_os().collect(),
            input: interactive.then(|| {
                Box::new(std::io::BufReader::new(std::io::stdin())) as Box<dyn BufRead + Send>
            }),
            out: Box::new(std::io::stdout()),
            tty: std::io::stdin().as_fd().try_clone_to_owned().ok(),
        }
    }

    /// What `console.log` writes.
    fn say(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
        let _ = self.out.flush();
    }
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    triage(line, around, Terminal::this()).await
}

async fn triage(line: &Line, around: &Around, mut terminal: Terminal) -> Result<(), Failure> {
    // Always the data of an installed server, never a development one.
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let state_dir = server::options(around, &base_dir).state_dir;
    let unwritten = |error: &dyn std::fmt::Display| {
        Failure::new(format!("Could not write the triage session: {error}"))
    };
    // As private as a server makes it, should none have run here yet.
    talia_store::StateDir::new(&state_dir)
        .create()
        .map_err(|error| unwritten(&error))?;
    let session = talia_triage::write_terminal_session(
        &base_dir,
        &state_dir,
        &describe_server(&state_dir),
        around.env.clock.as_ref(),
    )
    .await
    .map_err(|error| unwritten(&error))?;
    let files = [
        "The triage prompt and machine context were written to:".to_owned(),
        format!("  {}", session.prompt_file.display()),
        format!("  {}", session.context_file.display()),
    ]
    .join("\n");

    let installed: Vec<(&Agent, PathBuf)> = AGENTS
        .iter()
        .filter_map(|agent| {
            let program = find(agent.command, &terminal.variables, &around.cwd)?;
            Some((agent, program))
        })
        .collect();

    // Watched from the question on: an agent that runs must be ended with us.
    let mut stop = None;
    let selected = if let Some(requested) = line.get("agent") {
        let found = installed.iter().find(|(agent, _)| agent.id == requested);
        let Some(found) = found else {
            let command = AGENTS
                .iter()
                .find(|agent| agent.id == requested)
                .map_or(requested, |agent| agent.command);
            return Err(Failure::new(format!(
                "`{command}` is not installed or was not found on PATH."
            )));
        };
        Some(found)
    } else if installed.len() > 1 {
        let Some(input) = terminal.input.take() else {
            return Err(Failure::new(format!(
                "Multiple supported agent CLIs are installed and there is no terminal to ask which to use. Re-run with {}.",
                choices()
            )));
        };
        let stop = stop.insert(Stop::watch()?);
        let agents: Vec<&Agent> = installed.iter().map(|(agent, _)| *agent).collect();
        match pick(&agents, input, &mut terminal.out, stop).await? {
            Some(place) => installed.get(place),
            None => {
                terminal.say("\nNo agent started.");
                return Ok(());
            }
        }
    } else {
        installed.first()
    };

    let Some((agent, program)) = selected else {
        let looked_for: Vec<&str> = AGENTS.iter().map(|agent| agent.command).collect();
        terminal.say(&format!(
            "No supported agent CLI ({}) was found on this machine.\n\n{files}\n\nPaste the prompt file into any coding agent to run triage by hand.",
            looked_for.join(", ")
        ));
        return Ok(());
    };

    let prompt = talia_triage::launch_prompt(&session.prompt_file);
    let mut arguments = Vec::new();
    if let Some(model) = line.get("model") {
        arguments.extend(["--model", model]);
    }
    arguments.extend(agent.prompt_arguments);
    arguments.push(&prompt);
    terminal.say(&format!(
        "Starting {}. It will ask what went wrong.\n",
        agent.label
    ));
    let mut stop = match stop {
        Some(stop) => stop,
        None => Stop::watch()?,
    };
    // In this process group, with this terminal, as a shell would start it.
    let mut command = Command::new(program);
    command
        .args(&arguments)
        .current_dir(&session.directory)
        .env_clear()
        .envs(&terminal.variables);
    let tty = terminal.tty.as_ref().map(OwnedFd::as_fd);
    let status = attend(&mut command, program, tty, &mut stop, GRACE).await?;
    let code = exit_code(status);
    if code == 0 {
        return Ok(());
    }
    let kept = state_dir_of(agent, &terminal.variables, around.home.as_deref());
    terminal.say(&format!(
        "\n{label} exited with code {code}.\n\n{label} keeps its state in {kept}.\nIf that drive is out of space, free some up or set {variable} to a folder on another drive.\n\n{files}\n\nTo retry, start `{command}` yourself with any flags it suggested, or use any coding agent, and give it this prompt:\n{prompt}",
        label = agent.label,
        kept = kept.display(),
        variable = agent.state_dir_variable,
        command = agent.command,
    ));
    Err(Failure {
        message: String::new(),
        code,
    })
}

/// `--agent claude, --agent codex, or --agent antigravity`.
fn choices() -> String {
    let flags: Vec<String> = AGENT_IDS.iter().map(|id| format!("--agent {id}")).collect();
    match flags.split_last() {
        Some((last, rest)) => format!("{}, or {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// `resolveCommandPath`: the first program of this name on `PATH`, absolute,
/// as the agent starts in another folder.
fn find(command: &str, variables: &Variables, cwd: &Path) -> Option<PathBuf> {
    let path = variables.get(&OsString::from("PATH"))?;
    if path.is_empty() {
        return None;
    }
    std::env::split_paths(path)
        .map(|folder| paths::resolve(cwd, &folder.join(command)))
        .find(|program| {
            program.is_file() && rustix::fs::access(program, rustix::fs::Access::EXEC_OK).is_ok()
        })
}

/// `matchAgentAnswer`: the number in the menu, or the name.
fn matching(agents: &[&Agent], answer: &str) -> Option<usize> {
    let answer = talia_prims::js::trim(answer);
    let numbered = (0..agents.len()).find(|place| (place + 1).to_string() == answer);
    numbered.or_else(|| {
        let name = answer.to_lowercase();
        agents.iter().position(|agent| agent.id == name)
    })
}

/// `pickAgent`: asks until an answer names one. `None` when the input ends or
/// the person presses Ctrl+C.
async fn pick(
    agents: &[&Agent],
    mut input: Box<dyn BufRead + Send>,
    out: &mut Box<dyn Write + Send>,
    stop: &mut Stop,
) -> Result<Option<usize>, Failure> {
    let menu: Vec<String> = agents
        .iter()
        .enumerate()
        .map(|(place, agent)| format!("  [{}] {}", place + 1, agent.label))
        .collect();
    let mut interrupt = signal(SignalKind::interrupt())
        .map_err(|error| Failure::new(format!("Could not watch for signals: {error}")))?;
    loop {
        let _ = write!(out, "Run triage with:\n{}\n> ", menu.join("\n"));
        let _ = out.flush();
        // On a thread of its own: a read of a terminal cannot be given up, and
        // the runtime would wait for one of its own threads.
        let (answered, answer) = oneshot::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let read = input.read_line(&mut line);
            let _ = answered.send((input, read.ok().filter(|read| *read > 0).map(|_| line)));
        });
        let read = tokio::select! {
            biased;
            // Upstream's readline takes Ctrl+C as the end of the question.
            _ = interrupt.recv() => None,
            read = stop.or(async { Ok(answer.await.ok()) }) => read?,
        };
        let Some((back, Some(line))) = read else {
            // Readline ends the line of the question as it closes.
            let _ = write!(out, "\r\n");
            return Ok(None);
        };
        input = back;
        if let Some(place) = matching(agents, &line) {
            return Ok(Some(place));
        }
    }
}

/// A terminal's settings as they were. An agent that is killed or crashes
/// leaves it raw and without echo, and nothing else would put it back.
struct Settings<'a> {
    terminal: BorrowedFd<'a>,
    saved: Termios,
}

impl<'a> Settings<'a> {
    /// `None` when it is no terminal.
    fn of(terminal: BorrowedFd<'a>) -> Option<Self> {
        let saved = tcgetattr(terminal).ok()?;
        Some(Self { terminal, saved })
    }

    /// Only from the terminal's foreground: from the background the call would
    /// stop this command (SIGTTOU).
    fn restore(&self) {
        let ours = rustix::process::getpgrp();
        if tcgetpgrp(self.terminal).is_ok_and(|foreground| foreground == ours) {
            let _ = tcsetattr(self.terminal, OptionalActions::Now, &self.saved);
        }
    }
}

/// Starts the agent and waits for it; it is ended when this command is told to
/// end first. Either way the terminal is then as it was.
async fn attend(
    command: &mut Command,
    program: &Path,
    tty: Option<BorrowedFd<'_>>,
    stop: &mut Stop,
    grace: Duration,
) -> Result<ExitStatus, Failure> {
    let unstarted = || Failure::new(format!("Could not start `{}`.", program.display()));
    let settings = tty.and_then(Settings::of);
    let mut child = command.spawn().map_err(|_| unstarted())?;
    let ended = stop
        .or(async { child.wait().await.map_err(|_| unstarted()) })
        .await;
    if ended.is_err() {
        end(&mut child, grace).await;
    }
    if let Some(settings) = settings {
        settings.restore();
    }
    ended
}

/// What a shell would call the way an agent ended; a signal is 1, as upstream's.
fn exit_code(status: ExitStatus) -> u8 {
    status
        .code()
        .map_or(1, |code| u8::try_from(code).unwrap_or(1))
}

/// Asks the agent to end, and ends it when it has not within `grace`.
async fn end(child: &mut Child, grace: Duration) {
    let pid = child
        .id()
        .and_then(|pid| i32::try_from(pid).ok())
        .and_then(rustix::process::Pid::from_raw);
    if let Some(pid) = pid {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    }
    if tokio::time::timeout(grace, child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
}

fn state_dir_of(agent: &Agent, variables: &Variables, home: Option<&Path>) -> PathBuf {
    let named = variables
        .get(&OsString::from(agent.state_dir_variable))
        .map(|value| value.to_string_lossy())
        .filter(|value| !talia_prims::js::trim(value).is_empty());
    match named {
        Some(named) => PathBuf::from(talia_prims::js::trim(&named)),
        None => home.unwrap_or(Path::new("/")).join(agent.state_dir),
    }
}

/// The part of `server-runtime.json` upstream requires, and talia's build.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerState {
    version: u8,
    pid: i32,
    #[expect(dead_code, reason = "a file without it is no server's")]
    port: u16,
    origin: String,
    #[expect(dead_code, reason = "a file without it is no server's")]
    started_at: String,
    /// Not `serverVersion`: that is the version of the web app.
    #[serde(default)]
    talia_commit: Option<String>,
}

/// `describeServerProcess`: what became of the server on this data.
fn describe_server(state_dir: &Path) -> String {
    let state = std::fs::read_to_string(state_dir.join("server-runtime.json"))
        .ok()
        .and_then(|text| talia_json::from_str::<ServerState>(text.trim()).ok())
        .filter(|state| state.version == 1);
    let Some(state) = state else {
        return "not running (no server-runtime.json; the server may never have started here)"
            .to_owned();
    };
    let build = match &state.talia_commit {
        Some(commit) => format!("talia {commit}"),
        None => "talia build not recorded".to_owned(),
    };
    if !server::alive(state.pid) {
        return format!(
            "not running (state file is stale: pid {} is dead; last origin {}, {build})",
            state.pid, state.origin
        );
    }
    format!("running (pid {}, {}, {build})", state.pid, state.origin)
}

#[cfg(test)]
mod tests;
