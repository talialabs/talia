//! A CLI the test plays by hand.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::{Connection, ExitStatus, ProcessControl, Spawner};
use talia_claude_cli::{Command, Env, Messages, Options, Query, SequentialIds};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};
use tokio::sync::watch;

struct Control {
    exit: watch::Receiver<Option<ExitStatus>>,
    signals: Arc<Mutex<Vec<&'static str>>>,
}

#[async_trait]
impl ProcessControl for Control {
    fn pid(&self) -> Option<u32> {
        None
    }

    fn terminate(&self) {
        lock(&self.signals).push("SIGTERM");
    }

    fn kill(&self) {
        lock(&self.signals).push("SIGKILL");
    }

    async fn wait(&self) -> ExitStatus {
        let mut exit = self.exit.clone();
        let status = exit
            .wait_for(Option::is_some)
            .await
            .ok()
            .map(|status| *status);
        match status {
            Some(status) => status.unwrap_or(ExitStatus::SUCCESS),
            None => std::future::pending().await,
        }
    }

    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        let mut exit = self.exit.clone();
        Box::pin(async move {
            let _ = exit.wait_for(Option::is_some).await;
        })
    }

    async fn stderr_tail(&self) -> String {
        String::new()
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The CLI's side of the pipes.
pub struct Cli {
    pub command: Command,
    stdin: Lines<BufReader<DuplexStream>>,
    stdout: Option<DuplexStream>,
    exit: watch::Sender<Option<ExitStatus>>,
    pub signals: Arc<Mutex<Vec<&'static str>>>,
}

impl Cli {
    /// The next line the client wrote, `None` once it closed stdin.
    pub async fn line(&mut self) -> Option<String> {
        tokio::time::timeout(Duration::from_secs(20), self.stdin.next_line())
            .await
            .expect("the client wrote nothing")
            .expect("stdin is readable")
    }

    pub async fn json(&mut self) -> Value {
        serde_json::from_str(&self.line().await.expect("stdin is open")).expect("a JSON line")
    }

    pub async fn write_raw(&mut self, line: &str) {
        let stdout = self.stdout.as_mut().expect("stdout is open");
        stdout
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("stdout is writable");
    }

    pub async fn write(&mut self, message: &Value) {
        self.write_raw(&message.to_string()).await;
    }

    pub async fn succeed(&mut self, request: &Value, response: Option<Value>) {
        let mut body = json!({"subtype": "success", "request_id": request["request_id"]});
        if let Some(response) = response {
            body["response"] = response;
        }
        self.write(&json!({"type": "control_response", "response": body}))
            .await;
    }

    pub fn exit(&mut self, code: i32) {
        self.stdout = None;
        let _ = self.exit.send(Some(ExitStatus {
            code: Some(code),
            signal: None,
        }));
    }
}

#[derive(Default)]
pub struct ManualSpawner(Mutex<Option<Cli>>);

impl ManualSpawner {
    /// The CLI's side of the last spawn.
    pub fn take(&self) -> Cli {
        lock(&self.0).take().expect("a process was spawned")
    }
}

impl Spawner for ManualSpawner {
    fn spawn(
        &self,
        command: &Command,
        _stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let (stdin, cli_stdin) = tokio::io::duplex(1 << 20);
        let (cli_stdout, stdout) = tokio::io::duplex(1 << 20);
        let (exit, exit_receiver) = watch::channel(None);
        let signals = Arc::new(Mutex::new(Vec::new()));
        *lock(&self.0) = Some(Cli {
            command: command.clone(),
            stdin: BufReader::new(cli_stdin).lines(),
            stdout: Some(cli_stdout),
            exit,
            signals: Arc::clone(&signals),
        });
        Ok(Connection {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            control: Arc::new(Control {
                exit: exit_receiver,
                signals,
            }),
        })
    }
}

/// Starts a query and hands back the CLI's side of it.
pub fn start(options: Options) -> (Query, Messages, Cli) {
    let spawner = ManualSpawner::default();
    let (query, messages) = Query::start(options, &spawner, Arc::new(SequentialIds::default()))
        .expect("the query starts");
    let cli = spawner.take();
    (query, messages, cli)
}

pub fn options() -> Options {
    let mut options = Options::new("claude");
    options.env = Some(Env::from([("PATH".into(), "/usr/bin:/bin".into())]));
    options
}

/// Answers `initialize` and returns it.
pub async fn initialize(cli: &mut Cli) -> Value {
    let request = cli.json().await;
    assert_eq!(request["request"]["subtype"], "initialize");
    cli.succeed(
        &request,
        Some(talia_claude_cli::fake::default_initialize_response()),
    )
    .await;
    request
}

/// The rest of the message stream.
pub async fn drain(messages: &mut Messages) -> (Vec<Value>, Option<Error>) {
    let mut delivered = Vec::new();
    let mut failure = None;
    while let Some(item) = tokio::time::timeout(Duration::from_secs(20), messages.next())
        .await
        .expect("the stream did not end")
    {
        match item {
            Ok(message) => delivered.push(message.raw),
            Err(error) => failure = Some(error),
        }
    }
    (delivered, failure)
}
