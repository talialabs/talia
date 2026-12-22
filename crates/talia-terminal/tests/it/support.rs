//! Real processes in real terminals, with `sh` and short scripts.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use talia_terminal::pty::{self, Command, PtyEvent, PtyProcess};
use talia_terminal::shell::Environment;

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
        args: &["-c", script],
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
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|line| {
            line.rsplit_once(") ")
                .map(|(_, rest)| !rest.starts_with('Z'))
        })
        .unwrap_or(false)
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
