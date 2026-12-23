//! A CLI that plays a script, for tests here and in other crates.
//!
//! [`ScriptedSpawner`] plays it in memory; the `talia-claude-fake-cli` binary
//! plays the same script as a real process.
//!
//! A script is `{"steps": [...]}`, each step one of:
//!
//! - `{"expect": {"pattern": {...}, "save": "name"}}`: waits for a line from the
//!   client containing the pattern, and remembers its `request_id`, or the
//!   `uuid` of a prompt, as `name`.
//!   Lines that do not match stay for a later `expect`.
//! - `{"reply": {"to": "name", "response": {...}}}` and
//!   `{"reply_error": {"to": "name", "error": "..."}}`: answer a saved request.
//! - `{"send": {...}}`: writes a line; `{{name}}` in a string becomes the saved
//!   request id. `{"send_raw": "..."}` writes the text as it is.
//! - `{"stderr": "..."}`, `{"wait": "gate"}`, `{"sleep_ms": 5}`,
//!   `{"spawn_sleeper": "pid-file"}`.
//! - `{"exit": 1}`, `{"crash": 9}` (dies by that signal; the binary cannot die of
//!   SIGSEGV or SIGBUS, which Rust's runtime catches), `"expect_eof"`.
//!
//! After the last step it reads until stdin closes and exits with 0. If stdin
//! closes while a step still expects something, it says so on stderr and exits
//! with [`EXPECTATION_FAILED`].

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines};
use tokio::sync::{Notify, watch};

use crate::command::Command;
use crate::error::Error;
use crate::handlers::StderrHandler;
use crate::transport::{Connection, ExitStatus, ProcessControl, Spawner, append_tail};

/// The exit code when stdin closed before the script got what it expected.
pub const EXPECTATION_FAILED: i32 = 70;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Script {
    pub steps: Vec<Step>,
    /// Requests answered whenever they come, by subtype: a script cannot say
    /// when.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<(String, Value)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Expect {
        pattern: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        save: Option<String>,
    },
    Reply {
        to: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response: Option<Value>,
    },
    ReplyError {
        to: String,
        error: String,
    },
    Send(Value),
    SendRaw(String),
    Stderr(String),
    Wait(String),
    SleepMs(u64),
    /// Starts a child that only sleeps, as a tool left in the background does,
    /// and writes its pid to the named file.
    SpawnSleeper(String),
    Exit(i32),
    Crash(i32),
    ExpectEof,
}

impl Script {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    #[must_use]
    pub fn step(mut self, step: Step) -> Self {
        self.steps.push(step);
        self
    }

    #[must_use]
    pub fn expect(self, pattern: Value) -> Self {
        self.step(Step::Expect {
            pattern,
            save: None,
        })
    }

    /// Answers every control request of this subtype with `response`, whenever
    /// it comes.
    #[must_use]
    pub fn answering(mut self, subtype: &str, response: Value) -> Self {
        self.answers.push((subtype.to_owned(), response));
        self
    }

    /// Expects a control request of this subtype and saves it under `name`.
    #[must_use]
    pub fn expect_request(self, subtype: &str, name: &str) -> Self {
        self.step(Step::Expect {
            pattern: json!({"type": "control_request", "request": {"subtype": subtype}}),
            save: Some(name.to_owned()),
        })
    }

    #[must_use]
    pub fn reply(self, to: &str, response: Value) -> Self {
        self.step(Step::Reply {
            to: to.to_owned(),
            response: Some(response),
        })
    }

    /// Expects `initialize` and answers it with an empty catalogue.
    #[must_use]
    pub fn initialize(self) -> Self {
        self.expect_request("initialize", "initialize")
            .reply("initialize", default_initialize_response())
    }

    #[must_use]
    pub fn send(self, message: Value) -> Self {
        self.step(Step::Send(message))
    }

    #[must_use]
    pub fn expect_user(self) -> Self {
        self.expect(json!({"type": "user"}))
    }

    /// The CLI asks the client something.
    #[must_use]
    pub fn ask(self, request_id: &str, request: Value) -> Self {
        self.send(json!({"type": "control_request", "request_id": request_id, "request": request}))
    }

    /// Expects the client's answer to [`Self::ask`].
    #[must_use]
    pub fn expect_answer(self, request_id: &str) -> Self {
        self.expect(json!({"type": "control_response", "response": {"request_id": request_id}}))
    }
}

pub fn default_initialize_response() -> Value {
    json!({
        "commands": [],
        "agents": [],
        "output_style": "default",
        "available_output_styles": ["default"],
        "models": [],
        "account": {},
    })
}

fn success(request_id: &str, response: Option<Value>) -> Value {
    let mut body = Map::new();
    body.insert("subtype".into(), "success".into());
    body.insert("request_id".into(), request_id.into());
    if let Some(response) = response {
        body.insert("response".into(), response);
    }
    json!({"type": "control_response", "response": body})
}

/// Whether `value` contains `pattern`: objects by their keys, arrays element by
/// element, everything else by equality.
pub fn matches(pattern: &Value, value: &Value) -> bool {
    match (pattern, value) {
        (Value::Object(pattern), Value::Object(value)) => pattern
            .iter()
            .all(|(key, wanted)| value.get(key).is_some_and(|have| matches(wanted, have))),
        (Value::Array(pattern), Value::Array(value)) => {
            pattern.len() == value.len() && pattern.iter().zip(value).all(|(p, v)| matches(p, v))
        }
        _ => pattern == value,
    }
}

/// How the script ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Exit(i32),
    Signal(i32),
}

impl Outcome {
    pub fn status(self) -> ExitStatus {
        match self {
            Self::Exit(code) => ExitStatus {
                code: Some(code),
                signal: None,
            },
            Self::Signal(signal) => ExitStatus {
                code: None,
                signal: Some(signal),
            },
        }
    }
}

/// What a script needs from where it runs.
#[async_trait]
pub trait Host: Send {
    async fn stderr(&mut self, text: &str);
    async fn wait(&mut self, gate: &str);
    async fn spawn_sleeper(&mut self, pid_file: &str);
    /// A line the client wrote.
    fn received(&mut self, line: &str);
}

struct Player<R, W> {
    lines: Lines<BufReader<R>>,
    stdout: W,
    unmatched: VecDeque<Value>,
    saved: HashMap<String, String>,
    answers: Vec<(String, Value)>,
}

impl<R: AsyncRead + Unpin + Send, W: AsyncWrite + Unpin + Send> Player<R, W> {
    async fn line(&mut self, host: &mut dyn Host) -> Option<String> {
        let line = self.lines.next_line().await.ok().flatten()?;
        host.received(&line);
        Some(line)
    }

    async fn read(&mut self, host: &mut dyn Host) -> Option<Value> {
        loop {
            let line = self.line(host).await?;
            if let Some(value) = self.unanswered(&line).await {
                return Some(value);
            }
        }
    }

    /// What `line` says, unless it is a question [`Script::answering`] answers,
    /// which is answered here, or no JSON.
    async fn unanswered(&mut self, line: &str) -> Option<Value> {
        let value = talia_json::parse(line).ok()?;
        self.unless_answered(value).await
    }

    async fn unless_answered(&mut self, value: Value) -> Option<Value> {
        let asked = value["type"] == "control_request";
        let answer = asked
            .then(|| {
                let subtype = value["request"]["subtype"].as_str()?;
                let mut answers = self.answers.iter();
                answers.find(|(known, _)| known == subtype)
            })
            .flatten();
        let Some((_, response)) = answer else {
            return Some(value);
        };
        let id = value["request_id"].as_str().unwrap_or("");
        let reply = success(id, Some(response.clone()));
        self.write(&talia_json::stringify(&reply)).await;
        None
    }

    /// Waits for a gate. As the CLI does, it still answers what
    /// [`Script::answering`] names; the rest is kept for the next step.
    async fn wait(&mut self, gate: &str, host: &mut dyn Host) {
        if self.answers.is_empty() {
            return host.wait(gate).await;
        }
        let mut read = Vec::new();
        {
            let mut opened = host.wait(gate);
            loop {
                tokio::select! {
                    () = &mut opened => break,
                    line = self.lines.next_line() => {
                        let Some(line) = line.ok().flatten() else {
                            opened.await;
                            break;
                        };
                        if let Some(value) = self.unanswered(&line).await {
                            self.unmatched.push_back(value);
                        }
                        read.push(line);
                    }
                }
            }
        }
        for line in read {
            host.received(&line);
        }
    }

    async fn expect(&mut self, pattern: &Value, host: &mut dyn Host) -> Option<Value> {
        if let Some(at) = self.unmatched.iter().position(|v| matches(pattern, v)) {
            return self.unmatched.remove(at);
        }
        loop {
            let line = self.line(host).await?;
            let Ok(value) = talia_json::parse(&line) else {
                continue;
            };
            // A question the step expects is the script's to answer.
            if matches(pattern, &value) {
                return Some(value);
            }
            if let Some(value) = self.unless_answered(value).await {
                self.unmatched.push_back(value);
            }
        }
    }

    async fn write(&mut self, text: &str) {
        // The client may be gone; the script carries on to its exit.
        let _ = self.stdout.write_all(text.as_bytes()).await;
        let _ = self.stdout.write_all(b"\n").await;
        let _ = self.stdout.flush().await;
    }

    async fn send(&mut self, value: &Value) {
        let mut value = value.clone();
        fill(&mut value, &self.saved);
        self.write(&talia_json::stringify(&value)).await;
    }

    fn saved_id(&self, name: &str) -> String {
        self.saved.get(name).cloned().unwrap_or_default()
    }
}

fn fill(value: &mut Value, saved: &HashMap<String, String>) {
    match value {
        Value::String(text) if text.contains("{{") => {
            for (name, id) in saved {
                *text = text.replace(&format!("{{{{{name}}}}}"), id);
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|item| fill(item, saved)),
        Value::Object(map) => map.values_mut().for_each(|item| fill(item, saved)),
        _ => {}
    }
}

/// Plays a script over the given pipes.
pub async fn play<R, W>(script: &Script, stdin: R, stdout: W, host: &mut dyn Host) -> Outcome
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    let mut player = Player {
        lines: BufReader::new(stdin).lines(),
        stdout,
        unmatched: VecDeque::new(),
        saved: HashMap::new(),
        answers: script.answers.clone(),
    };
    for step in &script.steps {
        match step {
            Step::Expect { pattern, save } => {
                let Some(found) = player.expect(pattern, host).await else {
                    let text = format!("fake claude: stdin closed while expecting {pattern}\n");
                    host.stderr(&text).await;
                    return Outcome::Exit(EXPECTATION_FAILED);
                };
                if let Some(name) = save
                    && let Some(id) = found.get("request_id").or(found.get("uuid"))
                    && let Some(id) = id.as_str()
                {
                    player.saved.insert(name.clone(), id.to_owned());
                }
            }
            Step::Reply { to, response } => {
                let reply = success(&player.saved_id(to), response.clone());
                player.write(&talia_json::stringify(&reply)).await;
            }
            Step::ReplyError { to, error } => {
                let reply = json!({"type": "control_response", "response": {
                    "subtype": "error", "request_id": player.saved_id(to), "error": error,
                }});
                player.write(&talia_json::stringify(&reply)).await;
            }
            Step::Send(value) => player.send(value).await,
            Step::SendRaw(text) => player.write(text).await,
            Step::Stderr(text) => host.stderr(text).await,
            Step::Wait(gate) => player.wait(gate, host).await,
            Step::SleepMs(ms) => tokio::time::sleep(std::time::Duration::from_millis(*ms)).await,
            Step::SpawnSleeper(pid_file) => host.spawn_sleeper(pid_file).await,
            Step::Exit(code) => return Outcome::Exit(*code),
            Step::Crash(signal) => return Outcome::Signal(*signal),
            Step::ExpectEof => while player.read(host).await.is_some() {},
        }
    }
    while player.read(host).await.is_some() {}
    Outcome::Exit(0)
}

/// Without a script: answers every request with success and every prompt with
/// one short turn.
pub async fn play_default<R, W>(stdin: R, stdout: W, host: &mut dyn Host) -> Outcome
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    const SESSION: &str = "00000000-0000-4000-8000-00000000fa4e";
    let mut player = Player {
        lines: BufReader::new(stdin).lines(),
        stdout,
        unmatched: VecDeque::new(),
        saved: HashMap::new(),
        answers: Vec::new(),
    };
    let mut turn = 0;
    while let Some(line) = player.read(host).await {
        match line.get("type").and_then(Value::as_str) {
            Some("control_request") => {
                let id = line.get("request_id").and_then(Value::as_str).unwrap_or("");
                let request = line.get("request").unwrap_or(&Value::Null);
                let response = match request.get("subtype").and_then(Value::as_str) {
                    Some("initialize") => default_initialize_response(),
                    Some("mcp_set_servers") => {
                        let added: Vec<&String> = request
                            .get("servers")
                            .and_then(Value::as_object)
                            .map(|servers| servers.keys().collect())
                            .unwrap_or_default();
                        json!({"added": added, "removed": [], "errors": {}})
                    }
                    Some("mcp_status") => json!({"mcpServers": []}),
                    Some("interrupt") => json!({"still_queued": []}),
                    _ => json!({}),
                };
                player.send(&success(id, Some(response))).await;
            }
            Some("user") => {
                turn += 1;
                let uuid = |n: u32| format!("00000000-0000-4000-8000-{:012}", turn * 10 + n);
                for message in [
                    json!({"type": "system", "subtype": "init", "session_id": SESSION,
                           "uuid": uuid(1), "tools": [], "mcp_servers": [],
                           "model": "fake", "permissionMode": "default"}),
                    json!({"type": "assistant", "message": {
                               "id": format!("msg_{turn}"), "type": "message",
                               "role": "assistant", "model": "fake",
                               "content": [{"type": "text", "text": "ok"}]},
                           "parent_tool_use_id": null, "session_id": SESSION, "uuid": uuid(2)}),
                    json!({"type": "result", "subtype": "success", "is_error": false,
                           "num_turns": 1, "result": "ok", "session_id": SESSION,
                           "uuid": uuid(3)}),
                ] {
                    player.send(&message).await;
                }
            }
            _ => {}
        }
    }
    Outcome::Exit(0)
}

/// Opens the gates that `wait` steps stop at.
#[derive(Debug, Clone, Default)]
pub struct Gates(Arc<Mutex<HashMap<String, Arc<Notify>>>>);

impl Gates {
    fn gate(&self, name: &str) -> Arc<Notify> {
        Arc::clone(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(name.to_owned())
                .or_default(),
        )
    }

    /// Lets one `wait` on this gate pass, now or when it gets there.
    pub fn open(&self, name: &str) {
        self.gate(name).notify_one();
    }
}

/// What the spawned scripts saw.
#[derive(Debug, Default)]
struct Record {
    commands: Vec<Command>,
    lines: Vec<String>,
    /// Signals the client sent.
    signals: Vec<i32>,
}

/// Plays one script per spawn, without processes.
#[derive(Debug, Clone, Default)]
pub struct ScriptedSpawner {
    /// With none left, a spawn plays [`play_default`].
    scripts: Arc<Mutex<VecDeque<Script>>>,
    record: Arc<Mutex<Record>>,
    pub gates: Gates,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ScriptedSpawner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues the script of the next spawn.
    pub fn push(&self, script: Script) {
        lock(&self.scripts).push_back(script);
    }

    /// The commands spawned so far.
    pub fn commands(&self) -> Vec<Command> {
        lock(&self.record).commands.clone()
    }

    /// Every line the client has written that the script has read.
    pub fn lines(&self) -> Vec<String> {
        lock(&self.record).lines.clone()
    }

    /// The signals the client sent: 15 to terminate, 9 to kill.
    pub fn signals(&self) -> Vec<i32> {
        lock(&self.record).signals.clone()
    }
}

struct MemoryHost {
    record: Arc<Mutex<Record>>,
    gates: Gates,
    tail: Arc<Mutex<String>>,
    handler: Option<Arc<dyn StderrHandler>>,
}

#[async_trait]
impl Host for MemoryHost {
    async fn stderr(&mut self, text: &str) {
        append_tail(&mut lock(&self.tail), text);
        if let Some(handler) = &self.handler {
            handler.stderr(text);
        }
    }

    async fn wait(&mut self, gate: &str) {
        self.gates.gate(gate).notified().await;
    }

    async fn spawn_sleeper(&mut self, _pid_file: &str) {}

    fn received(&mut self, line: &str) {
        lock(&self.record).lines.push(line.to_owned());
    }
}

struct MemoryProcess {
    record: Arc<Mutex<Record>>,
    tail: Arc<Mutex<String>>,
    kill: watch::Sender<Option<i32>>,
    exit: watch::Receiver<Option<ExitStatus>>,
}

impl MemoryProcess {
    fn signal(&self, signal: i32) {
        if self.exit.borrow().is_some() {
            return;
        }
        lock(&self.record).signals.push(signal);
        self.kill.send_if_modified(|sent| {
            let first = sent.is_none();
            if first {
                *sent = Some(signal);
            }
            first
        });
    }
}

#[async_trait]
impl ProcessControl for MemoryProcess {
    fn pid(&self) -> Option<u32> {
        None
    }

    fn terminate(&self) {
        self.signal(15);
    }

    fn kill(&self) {
        self.signal(9);
    }

    async fn wait(&self) -> ExitStatus {
        let mut exit = self.exit.clone();
        let status = exit.wait_for(Option::is_some).await;
        status
            .ok()
            .and_then(|status| *status)
            .unwrap_or_else(|| Outcome::Signal(9).status())
    }

    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        let mut exit = self.exit.clone();
        Box::pin(async move {
            let _ = exit.wait_for(Option::is_some).await;
        })
    }

    async fn stderr_tail(&self) -> String {
        lock(&self.tail).clone()
    }
}

type Playing = Pin<Box<dyn Future<Output = Outcome> + Send>>;

impl Spawner for ScriptedSpawner {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        lock(&self.record).commands.push(command.clone());
        let script = lock(&self.scripts).pop_front();
        let (stdin, fake_stdin) = tokio::io::duplex(64 * 1024);
        let (fake_stdout, stdout) = tokio::io::duplex(64 * 1024);
        let tail = Arc::new(Mutex::new(String::new()));
        let (kill, mut killed) = watch::channel(None);
        let (exit_tx, exit) = watch::channel(None);
        let mut host = MemoryHost {
            record: Arc::clone(&self.record),
            gates: self.gates.clone(),
            tail: Arc::clone(&tail),
            handler: stderr,
        };
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|error| Error::Spawn(Arc::new(io::Error::other(error))))?;
        runtime.spawn(async move {
            let playing: Playing = Box::pin(async move {
                match script {
                    Some(script) => play(&script, fake_stdin, fake_stdout, &mut host).await,
                    None => play_default(fake_stdin, fake_stdout, &mut host).await,
                }
            });
            let outcome = tokio::select! {
                outcome = playing => outcome,
                signal = killed.wait_for(Option::is_some) => {
                    Outcome::Signal(signal.ok().and_then(|s| *s).unwrap_or(9))
                }
            };
            let _ = exit_tx.send(Some(outcome.status()));
        });
        Ok(Connection {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            control: Arc::new(MemoryProcess {
                record: Arc::clone(&self.record),
                tail,
                kill,
                exit,
            }),
        })
    }
}
