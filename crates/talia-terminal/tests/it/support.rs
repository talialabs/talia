//! Real processes in real terminals, with `sh` and short scripts.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use serde_json::Value;
use talia_kernel::{Env, FolderLeases};
use talia_prims::{Clock, SeededRandom, SystemClock, Uuids};
use talia_terminal::pty::{self, Command, PtyEvent, PtyProcess};
use talia_terminal::shell::Environment;
use talia_terminal::{Config, OpenRequest, OutputStream, Terminals, WriteRequest};

/// Long enough for a loaded machine; nothing waits this long when all is well.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// What a test's processes see: no user, no startup files.
pub fn environment(home: &Path) -> Environment {
    [
        ("PATH", "/usr/bin:/bin"),
        ("HOME", home.to_str().unwrap_or("/")),
        ("LANG", "C.UTF-8"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

pub struct Running {
    pub process: PtyProcess,
    events: mpsc::Receiver<PtyEvent>,
    pub output: String,
    pub exit: Option<(i32, i32)>,
    pub home: tempfile::TempDir,
}

pub fn run(script: &str) -> anyhow::Result<Running> {
    let home = tempfile::tempdir()?;
    let (process, events) = pty::spawn(Command {
        program: &PathBuf::from("/bin/sh"),
        args: &["-c".to_owned(), script.to_owned()],
        cwd: home.path(),
        env: &environment(home.path()),
        cols: 90,
        rows: 20,
    })?;
    let (sender, receiver) = mpsc::channel();
    events.start(move |event| {
        let _ = sender.send(event);
    })?;
    Ok(Running {
        process,
        events: receiver,
        output: String::new(),
        exit: None,
        home,
    })
}

impl Running {
    fn next(&mut self) -> anyhow::Result<()> {
        match self.events.recv_timeout(PATIENCE) {
            Ok(PtyEvent::Output(text)) => self.output.push_str(&text),
            Ok(PtyEvent::Exit { code, signal }) => self.exit = Some((code, signal)),
            Err(error) => anyhow::bail!("{error}: output so far {:?}", self.output),
        }
        Ok(())
    }

    /// Waits until the output holds `text`.
    pub fn expect(&mut self, text: &str) -> anyhow::Result<()> {
        while !self.output.contains(text) {
            self.next()?;
        }
        Ok(())
    }

    /// Waits for the exit and gives its code and signal.
    pub fn wait(&mut self) -> anyhow::Result<(i32, i32)> {
        loop {
            if let Some(exit) = self.exit {
                return Ok(exit);
            }
            self.next()?;
        }
    }

    /// The number a script printed after `name=`.
    pub fn number(&mut self, name: &str) -> anyhow::Result<i32> {
        let start = format!("{name}=");
        loop {
            let after = self.output.split_once(&start).map(|(_, after)| after);
            if let Some((digits, _)) = after.and_then(|after| after.split_once('\r')) {
                return Ok(digits.parse()?);
            }
            self.next()?;
        }
    }
}

/// Whether a process still runs. A zombie does not.
pub fn alive(pid: i32) -> bool {
    let said = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps");
    let state = String::from_utf8_lossy(&said.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

/// Waits until the processes are gone, or fails.
pub fn gone(pids: &[i32]) -> anyhow::Result<()> {
    let start = std::time::Instant::now();
    while pids.iter().any(|pid| alive(*pid)) {
        anyhow::ensure!(start.elapsed() < PATIENCE, "still running: {pids:?}");
        std::thread::yield_now();
    }
    Ok(())
}

pub fn kill(pid: i32) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
}

/// Terminals over a temporary state folder, for `sh` alone.
pub struct Server {
    pub terminals: Terminals,
    pub home: tempfile::TempDir,
}

pub fn config(home: &Path) -> Config {
    let mut env = environment(home);
    env.insert("SHELL".into(), "/bin/sh".into());
    let mut config = Config::new(home.join("logs"), env);
    config.kill_grace = Duration::from_millis(200);
    config.subprocess_poll = Duration::from_millis(20);
    config
}

pub fn terminals(config: Config) -> Terminals {
    terminals_beside(config, None)
}

/// Terminals in folders that others change too.
pub fn terminals_beside(config: Config, leases: Option<Arc<dyn FolderLeases>>) -> Terminals {
    terminals_at(Arc::new(SystemClock::new()), config, leases)
}

pub fn terminals_at(
    clock: Arc<dyn Clock>,
    config: Config,
    leases: Option<Arc<dyn FolderLeases>>,
) -> Terminals {
    let random = Arc::new(SeededRandom::from_text("terminal"));
    let env = Env {
        clock: clock.clone(),
        uuids: Arc::new(Uuids::new(random, clock)),
    };
    Terminals::new(env, config, leases)
}

pub fn server() -> anyhow::Result<Server> {
    let home = tempfile::tempdir()?;
    Ok(Server {
        terminals: terminals(config(home.path())),
        home,
    })
}

impl Server {
    pub fn cwd(&self) -> String {
        self.home.path().display().to_string()
    }

    pub fn open(&self, thread: &str, terminal: &str) -> OpenRequest {
        OpenRequest {
            thread_id: thread.into(),
            terminal_id: terminal.into(),
            cwd: self.cwd(),
            ..OpenRequest::default()
        }
    }

    /// A terminal that runs a script instead of a shell.
    pub fn open_script(&self, thread: &str, script: &str) -> anyhow::Result<OpenRequest> {
        use std::os::unix::fs::PermissionsExt;

        let path = self.home.path().join(format!("{thread}.sh"));
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n"))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        let mut request = self.open(thread, "term-1");
        request
            .env
            .insert("T3CODE_TERMINAL_SHELL".into(), path.display().to_string());
        Ok(request)
    }

    pub async fn type_line(&self, thread: &str, data: &str) -> anyhow::Result<()> {
        let request = WriteRequest {
            thread_id: thread.into(),
            terminal_id: "term-1".into(),
            data: data.into(),
            ..WriteRequest::default()
        };
        self.terminals.write(request, None, None).await?;
        Ok(())
    }
}

/// Events as the client gets them, in JSON.
pub struct Follow {
    pub stream: OutputStream,
    /// Every event so far.
    pub events: Vec<Value>,
    /// All output and snapshot history so far.
    pub text: String,
}

impl Follow {
    pub fn new(stream: OutputStream) -> Self {
        Self {
            stream,
            events: Vec::new(),
            text: String::new(),
        }
    }

    /// Reads until an event matches, and gives it.
    pub async fn until(&mut self, matches: impl Fn(&Value) -> bool) -> anyhow::Result<Value> {
        let mut seen = 0;
        loop {
            if let Some(found) = self.events[seen..].iter().find(|event| matches(event)) {
                return Ok(found.clone());
            }
            seen = self.events.len();
            self.read().await?;
        }
    }

    async fn read(&mut self) -> anyhow::Result<()> {
        let batch = tokio::time::timeout(PATIENCE, self.stream.next_batch())
            .await
            .map_err(|_| anyhow::anyhow!("nothing came; got {:#?}", self.events))?;
        for event in batch {
            let event = serde_json::to_value(event)?;
            let text = event["data"].as_str();
            let text = text.or_else(|| event["snapshot"]["history"].as_str());
            self.text.push_str(text.unwrap_or_default());
            self.events.push(event);
        }
        Ok(())
    }

    /// Reads until all text so far holds `part`.
    pub async fn expect(&mut self, part: &str) -> anyhow::Result<()> {
        while !self.text.contains(part) {
            self.read().await?;
        }
        Ok(())
    }
}
