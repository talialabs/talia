//! Commands that an agent has its client run: `clientTerminals.ts`.
//!
//! Whether a command may run is decided before it comes here. Between that and
//! its start the user can press Stop, so a creation carries the [`Epoch`] it
//! was allowed in, and the command begins only if nothing was stopped since.

mod process;

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use rustix::process::Signal;
use serde_json::{Value, json};
use talia_claude_cli::options::Env;
use talia_prims::{Clock, Random, uuid};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::sync::watch;

use crate::error::{AcpError, INTERNAL_ERROR, INVALID_PARAMS};
use crate::js::{Object, object, text};
use process::{Exit, Process, What};

const MAX_LIVE: usize = 16;
const MAX_UNRELEASED: usize = 64;
const MAX_RETAINED: usize = 32;
const MAX_RETAINED_OUTPUT: usize = 16 * 1024 * 1024;
const DEFAULT_OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const MAX_OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
/// How long the output may stay open once the command has ended.
const OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(1);
const FORCE_KILL_AFTER: Duration = Duration::from_secs(5);

/// How the commands of an agent are run.
#[derive(Clone, Default)]
pub struct Options {
    /// The agent sends the source of a shell command instead of a program and
    /// its arguments.
    pub shell_commands: bool,
    /// What every command starts with. The names that would tell it of a
    /// thread are left out.
    pub environment: Env,
}

/// The variables are secrets.
impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Options")
            .field("shell_commands", &self.shell_commands)
            .field("environment", &self.environment.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Between two stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Epoch(u64);

/// Decodes one stream as it comes, a byte that belongs to nothing as U+FFFD.
#[derive(Default)]
struct Decoder(Vec<u8>);

impl Decoder {
    fn read(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let mut said = String::new();
        let mut at = 0;
        loop {
            let error = match std::str::from_utf8(&self.0[at..]) {
                Ok(rest) => {
                    said.push_str(rest);
                    at = self.0.len();
                    break;
                }
                Err(error) => error,
            };
            let end = at + error.valid_up_to();
            said.push_str(&String::from_utf8_lossy(&self.0[at..end]));
            at = end;
            // `None`: the character may go on in the next piece.
            let Some(wrong) = error.error_len() else {
                break;
            };
            said.push(char::REPLACEMENT_CHARACTER);
            at += wrong;
        }
        self.0.drain(..at);
        said
    }

    fn finish(self) -> &'static str {
        if self.0.is_empty() { "" } else { "\u{fffd}" }
    }
}

/// The end of what a command wrote, up to a limit.
struct Output {
    bytes: VecDeque<u8>,
    truncated: bool,
    limit: usize,
}

impl Output {
    fn drop_start(&mut self, count: usize) {
        let count = count.min(self.bytes.len());
        if count > 0 {
            self.bytes.drain(..count);
            self.truncated = true;
        }
    }

    fn push(&mut self, text: &str) {
        self.bytes.extend(text.as_bytes());
        self.drop_start(self.bytes.len().saturating_sub(self.limit));
    }

    /// It begins with a whole character.
    fn text(&self) -> String {
        let inside = |byte: &&u8| self.truncated && **byte & 0b1100_0000 == 0b1000_0000;
        let start = self.bytes.iter().take_while(inside).count();
        let bytes: Vec<u8> = self.bytes.iter().skip(start).copied().collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

struct Terminal {
    session: String,
    command_line: String,
    process: Arc<Process>,
    output: Output,
    released: bool,
    /// Set once its output is read too.
    exit: watch::Receiver<Option<Exit>>,
}

impl Terminal {
    fn status(&self) -> Option<Value> {
        self.exit.borrow().map(status_of)
    }
}

/// The names Node has for the signals that end a process.
fn signal_name(number: i32) -> Option<&'static str> {
    [
        (Signal::HUP, "SIGHUP"),
        (Signal::INT, "SIGINT"),
        (Signal::QUIT, "SIGQUIT"),
        (Signal::ILL, "SIGILL"),
        (Signal::TRAP, "SIGTRAP"),
        (Signal::ABORT, "SIGABRT"),
        (Signal::BUS, "SIGBUS"),
        (Signal::FPE, "SIGFPE"),
        (Signal::KILL, "SIGKILL"),
        (Signal::USR1, "SIGUSR1"),
        (Signal::SEGV, "SIGSEGV"),
        (Signal::USR2, "SIGUSR2"),
        (Signal::PIPE, "SIGPIPE"),
        (Signal::ALARM, "SIGALRM"),
        (Signal::TERM, "SIGTERM"),
        (Signal::XCPU, "SIGXCPU"),
        (Signal::XFSZ, "SIGXFSZ"),
        (Signal::VTALARM, "SIGVTALRM"),
        (Signal::PROF, "SIGPROF"),
        (Signal::SYS, "SIGSYS"),
    ]
    .into_iter()
    .find_map(|(signal, name)| (signal.as_raw() == number).then_some(name))
}

fn status_of(exit: Exit) -> Value {
    json!({"exitCode": exit.code, "signal": exit.signal.and_then(signal_name)})
}

struct Inner {
    all: IndexMap<String, Terminal>,
    next: u64,
    epoch: u64,
    closed: bool,
}

impl Inner {
    /// `requireTerminal`
    fn get(&mut self, params: &Object, operation: &str) -> Result<&mut Terminal, AcpError> {
        let id = required(params, "terminalId")?;
        let session = required(params, "sessionId")?;
        let known = self.all.get_mut(id);
        known
            .filter(|terminal| terminal.session == session && !terminal.released)
            .ok_or_else(|| {
                failed(format!(
                    "ACP {operation} received an unknown terminal ID '{id}'."
                ))
            })
    }

    /// `enforceTotalOutputLimit`
    fn trim(&mut self) {
        let total: usize = self.all.values().map(|it| it.output.bytes.len()).sum();
        let mut excess = total.saturating_sub(MAX_RETAINED_OUTPUT);
        for terminal in self.all.values_mut() {
            if excess == 0 {
                return;
            }
            let count = excess.min(terminal.output.bytes.len());
            terminal.output.drop_start(count);
            excess -= count;
        }
    }

    /// `pruneReleasedSnapshots`: the output of a released terminal is kept for
    /// the tool call that shows it, up to a limit.
    fn prune(&mut self) {
        let released = self.all.iter().filter(|(_, it)| it.released);
        let released: Vec<(String, usize)> = released
            .map(|(id, it)| (id.clone(), it.output.bytes.len()))
            .collect();
        let mut kept = released.len();
        let mut bytes: usize = released.iter().map(|(_, size)| size).sum();
        for (id, size) in released {
            if kept <= MAX_RETAINED && bytes <= MAX_RETAINED_OUTPUT {
                return;
            }
            kept -= 1;
            bytes -= size;
            self.all.shift_remove(&id);
        }
    }
}

fn failed(message: String) -> AcpError {
    AcpError::request(INTERNAL_ERROR, message)
}

fn invalid() -> AcpError {
    AcpError::request(INVALID_PARAMS, "Invalid params")
}

fn required<'a>(params: &'a Object, key: &str) -> Result<&'a str, AcpError> {
    text(params, key).ok_or_else(invalid)
}

/// What `terminal/create` asks for.
struct Request<'a> {
    session: &'a str,
    command: &'a str,
    args: Vec<String>,
    env: Vec<(&'a str, &'a str)>,
    cwd: Option<&'a str>,
    limit: usize,
}

impl<'a> Request<'a> {
    fn read(params: &'a Object) -> Result<Self, AcpError> {
        let given = |key: &str| params.get(key).filter(|value| !value.is_null());
        let list = |key: &str| match given(key) {
            Some(value) => value.as_array().map(Vec::as_slice).ok_or_else(invalid),
            None => Ok(&[][..]),
        };
        let args = list("args")?.iter().map(|it| it.as_str());
        let args: Option<Vec<String>> = args.map(|it| it.map(str::to_owned)).collect();
        let env = list("env")?.iter().map(|it| {
            let pair = object(Some(it))?;
            Some((text(pair, "name")?, text(pair, "value")?))
        });
        let env: Option<Vec<_>> = env.collect();
        let limit = match given("outputByteLimit") {
            Some(limit) => usize::try_from(limit.as_u64().ok_or_else(invalid)?)
                .unwrap_or(MAX_OUTPUT_LIMIT)
                .min(MAX_OUTPUT_LIMIT),
            None => DEFAULT_OUTPUT_LIMIT,
        };
        Ok(Self {
            session: required(params, "sessionId")?,
            command: required(params, "command")?,
            args: args.ok_or_else(invalid)?,
            env: env.ok_or_else(invalid)?,
            cwd: match given("cwd") {
                Some(cwd) => Some(cwd.as_str().ok_or_else(invalid)?),
                None => None,
            },
            limit,
        })
    }
}

/// Whether the variable speaks of the thread the agent was started for, which
/// need not be the one a command is run for.
fn is_of_a_thread(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_uppercase();
    name.starts_with("T3_ACP_MCP_") || name == "T3CODE_THREAD_ID"
}

pub struct Terminals {
    options: Options,
    cwd: PathBuf,
    clock: Arc<dyn Clock>,
    random: Arc<dyn Random>,
    inner: Mutex<Inner>,
    /// One creation at a time.
    creating: tokio::sync::Mutex<()>,
}

impl Terminals {
    #[must_use]
    pub fn new(
        mut options: Options,
        cwd: PathBuf,
        clock: Arc<dyn Clock>,
        random: Arc<dyn Random>,
    ) -> Self {
        options.environment.retain(|name, _| !is_of_a_thread(name));
        Self {
            options,
            cwd,
            clock,
            random,
            inner: Mutex::new(Inner {
                all: IndexMap::new(),
                next: 1,
                epoch: 0,
                closed: false,
            }),
            creating: tokio::sync::Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// To be taken together with the decision that a command may run.
    #[must_use]
    pub fn epoch(&self) -> Epoch {
        Epoch(self.lock().epoch)
    }

    /// `terminal/create`. `own` are the variables of the thread the native
    /// session belongs to.
    pub async fn create(
        self: &Arc<Self>,
        params: &Object,
        own: Vec<(OsString, OsString)>,
        allowed: Epoch,
    ) -> Result<Value, AcpError> {
        let request = Request::read(params)?;
        let _one = self.creating.lock().await;
        {
            let inner = self.lock();
            let unreleased = inner.all.values().filter(|it| !it.released);
            let live = unreleased.clone().filter(|it| it.exit.borrow().is_none());
            if unreleased.count() >= MAX_UNRELEASED {
                return Err(failed(format!(
                    "ACP terminal/create exceeded the limit of {MAX_UNRELEASED} unreleased terminals."
                )));
            }
            if live.count() >= MAX_LIVE {
                return Err(failed(format!(
                    "ACP terminal/create exceeded the limit of {MAX_LIVE} concurrent terminals."
                )));
            }
        }
        let refused = |error: std::io::Error| {
            tracing::warn!(%error, "a command of an ACP agent did not start");
            failed(format!(
                "Could not start terminal command '{}'.",
                request.command
            ))
        };
        let mut env = self.options.environment.clone();
        env.extend(own);
        env.extend(
            request
                .env
                .iter()
                .map(|(name, value)| ((*name).into(), (*value).into())),
        );
        let is_source = self.options.shell_commands && request.args.is_empty();
        if request.command.is_empty() {
            return Err(refused(std::io::ErrorKind::InvalidInput.into()));
        }
        let source = ["-c".to_owned(), request.command.to_owned()];
        let (program, args) = match is_source {
            true => ("/bin/sh", &source[..]),
            false => (request.command, &request.args[..]),
        };
        let cwd = match request.cwd {
            Some(cwd) => Path::new(cwd),
            None => &self.cwd,
        };
        let what = What {
            program,
            args,
            cwd,
            env: &env,
            mark: uuid::v4(&*self.random),
        };
        let started = process::start(what).map_err(refused)?;
        let process = Arc::new(started.process);
        let (ended, exit) = watch::channel(None);
        let id = {
            // Under the lock of a stop: one that came meanwhile is seen here,
            // and one that comes later finds the terminal.
            let mut inner = self.lock();
            if inner.closed || inner.epoch != allowed.0 {
                return Err(not_allowed());
            }
            process.open_gate().map_err(refused)?;
            let id = format!("t3-term-{}", inner.next);
            inner.next += 1;
            let mut line = vec![request.command];
            line.extend(request.args.iter().map(String::as_str));
            let terminal = Terminal {
                session: request.session.to_owned(),
                command_line: line.join(" "),
                process: Arc::clone(&process),
                output: Output {
                    bytes: VecDeque::new(),
                    truncated: false,
                    limit: request.limit,
                },
                released: false,
                exit,
            };
            inner.all.insert(id.clone(), terminal);
            id
        };
        let stdout = tokio::spawn(pump(Arc::downgrade(self), id.clone(), started.stdout));
        let stderr = tokio::spawn(pump(Arc::downgrade(self), id.clone(), started.stderr));
        let clock = Arc::clone(&self.clock);
        tokio::spawn(async move {
            let status = process.exit().await;
            drop(process);
            let read = async { (stdout.await, stderr.await) };
            // Something in the background can hold the output open for good.
            let _ = talia_prims::clock::timeout(&*clock, OUTPUT_DRAIN_GRACE, read).await;
            let _ = ended.send(Some(status));
        });
        Ok(json!({"terminalId": id}))
    }

    /// `terminal/output`
    pub fn output(&self, params: &Object) -> Result<Value, AcpError> {
        let mut inner = self.lock();
        let terminal = inner.get(params, "terminal/output")?;
        let mut answer = json!({
            "output": terminal.output.text(),
            "truncated": terminal.output.truncated,
        });
        if let Some(status) = terminal.status() {
            answer["exitStatus"] = status;
        }
        Ok(answer)
    }

    /// `terminal/wait_for_exit`
    pub async fn wait_for_exit(&self, params: &Object) -> Result<Value, AcpError> {
        let exit = {
            let mut inner = self.lock();
            inner.get(params, "terminal/wait_for_exit")?.exit.clone()
        };
        Ok(status_of(ended(exit).await))
    }

    /// `terminal/kill`
    pub async fn kill(&self, params: &Object) -> Result<Value, AcpError> {
        let process = {
            let mut inner = self.lock();
            Arc::clone(&inner.get(params, "terminal/kill")?.process)
        };
        process.end(&*self.clock, FORCE_KILL_AFTER).await;
        Ok(json!({}))
    }

    /// `terminal/release`
    pub async fn release(&self, params: &Object) -> Result<Value, AcpError> {
        let (process, exit) = {
            let mut inner = self.lock();
            let terminal = inner.get(params, "terminal/release")?;
            terminal.released = true;
            (Arc::clone(&terminal.process), terminal.exit.clone())
        };
        process.release(&*self.clock, FORCE_KILL_AFTER).await;
        ended(exit).await;
        self.lock().prune();
        Ok(json!({}))
    }

    /// What a terminal wrote, also after its release (`readOutputSnapshot`).
    #[must_use]
    pub fn snapshot(&self, session: &str, id: &str) -> Option<String> {
        let inner = self.lock();
        let terminal = inner.all.get(id).filter(|it| it.session == session)?;
        Some(terminal.output.text())
    }

    /// `readCommandLine`
    #[must_use]
    pub fn command_line(&self, session: &str, id: &str) -> Option<String> {
        let inner = self.lock();
        let terminal = inner.all.get(id).filter(|it| it.session == session)?;
        Some(terminal.command_line.clone())
    }

    /// Ends what runs, and what was allowed and has not begun does not begin.
    /// The agent can still read, kill and release its terminals.
    pub fn stop(&self) {
        let running: Vec<Arc<Process>> = {
            let mut inner = self.lock();
            inner.epoch += 1;
            let unreleased = inner.all.values().filter(|it| !it.released);
            unreleased.map(|it| Arc::clone(&it.process)).collect()
        };
        for process in running {
            let clock = Arc::clone(&self.clock);
            tokio::spawn(async move { process.end(&*clock, FORCE_KILL_AFTER).await });
        }
    }

    /// Ends and releases all of them (`disposeAll`), and with `for_good` takes
    /// no more. It begins with the call; the future waits for its end.
    pub fn dispose(self: &Arc<Self>, for_good: bool) -> impl Future<Output = ()> + Send + use<> {
        let all: Vec<_> = {
            let mut inner = self.lock();
            inner.epoch += 1;
            inner.closed |= for_good;
            let all = inner.all.values_mut().map(|terminal| {
                terminal.released = true;
                (Arc::clone(&terminal.process), terminal.exit.clone())
            });
            all.collect()
        };
        let ending = all.into_iter().map(|(process, exit)| {
            let clock = Arc::clone(&self.clock);
            tokio::spawn(async move {
                process.end(&*clock, FORCE_KILL_AFTER).await;
                ended(exit).await;
            })
        });
        let ending: Vec<_> = ending.collect();
        let terminals = Arc::clone(self);
        async move {
            for ending in ending {
                let _ = ending.await;
            }
            terminals.lock().prune();
        }
    }

    /// Ends all of them without waiting, for a session that is dropped.
    pub fn end_now(&self) {
        let mut inner = self.lock();
        inner.epoch += 1;
        inner.closed = true;
        for terminal in inner.all.values_mut() {
            terminal.released = true;
            terminal.process.end_now();
        }
    }
}

impl Drop for Terminals {
    fn drop(&mut self) {
        self.end_now();
    }
}

/// The answer to a command that the thread does not allow.
#[must_use]
pub fn not_allowed() -> AcpError {
    failed("The active talia runtime policy does not allow terminal/create.".to_owned())
}

/// The answer to one that the user was not asked for.
#[must_use]
pub fn needs_approval() -> AcpError {
    failed(
        "The active talia runtime policy requires approval for terminal/create. Request permission with session/request_permission before retrying."
            .to_owned(),
    )
}

async fn ended(mut exit: watch::Receiver<Option<Exit>>) -> Exit {
    let exit = exit.wait_for(Option::is_some).await;
    exit.ok().and_then(|exit| *exit).unwrap_or(Exit {
        code: None,
        signal: None,
    })
}

async fn pump(
    terminals: std::sync::Weak<Terminals>,
    id: String,
    mut stream: impl AsyncRead + Unpin,
) {
    let mut decoder = Decoder::default();
    let mut buffer = vec![0u8; 16 * 1024];
    let keep = |said: &str| {
        let Some(terminals) = terminals.upgrade() else {
            return false;
        };
        let mut inner = terminals.lock();
        if let Some(terminal) = inner.all.get_mut(&id) {
            terminal.output.push(said);
            inner.trim();
        }
        true
    };
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                if !keep(&decoder.read(&buffer[..count])) {
                    return;
                }
            }
        }
    }
    keep(decoder.finish());
}

/// Puts what the terminals wrote where a tool call shows them
/// (`resolveEmbeddedTerminalContent`). Returns the call and the command lines
/// of its terminals.
pub fn resolve_embedded(params: &mut Object, terminals: &Terminals) -> Option<Vec<String>> {
    let session = text(params, "sessionId")?.to_owned();
    let update = params.get_mut("update")?.as_object_mut()?;
    let kind = text(update, "sessionUpdate");
    if !matches!(kind, Some("tool_call" | "tool_call_update")) {
        return None;
    }
    let content = update.get_mut("content")?.as_array_mut()?;
    let mut lines = Vec::new();
    let mut found = false;
    for entry in content {
        if entry["type"] != "terminal" {
            continue;
        }
        found = true;
        let id = entry["terminalId"].as_str().unwrap_or("").to_owned();
        lines.extend(terminals.command_line(&session, &id));
        let shown = terminals.snapshot(&session, &id);
        let shown = shown.unwrap_or_else(|| format!("[terminal {id}]"));
        *entry = json!({"type": "content", "content": {"type": "text", "text": shown}});
    }
    found.then_some(lines)
}
