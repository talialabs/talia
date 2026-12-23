//! A way of signing in of type `terminal`: the agent's own login command, run
//! in a terminal that the client sees and types into (`runTerminal` of
//! upstream's `provider-acp-registry/src/server/auth.ts`).
//!
//! What a person types is a password or a code. It goes into the terminal and
//! nowhere else, and what the command prints stays in memory, for as long as
//! the attempt: nothing of either is logged, and no type here has a `Debug`.

use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use regex::Regex;
use rustix::process::{Pid, Signal, kill_process};
use talia_prims::Clock;
use talia_prims::js::{trim, trim_end, utf16_len};
use talia_terminal::process::{ProcessInfo, table, terminate};
use talia_terminal::pty::{self, PtyEvent, PtyProcess};
use talia_terminal::shell::Environment;
use tokio::sync::watch;

use crate::flow::{Attempt, Given, Interaction, Refused, refused};

const COLS: u16 = 80;
const ROWS: u16 = 24;
/// Of what the command printed, in UTF-16 units: what the client is shown, and
/// what the refusal is read from.
const SHOWN: usize = 16_384;
const PRINTED: usize = 4_096;
const LINES: usize = 5;
const MOST_MESSAGE: usize = 500;
/// How long the command has to end after it was asked to.
const GRACE: Duration = Duration::from_secs(1);
const UNAVAILABLE: &str = "The provider sign-in terminal is no longer available.";

/// The command to run.
pub struct Command<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a Environment,
}

/// The last `units` UTF-16 units. Half a character is left out.
fn tail(text: &str, units: usize) -> &str {
    let mut kept = 0;
    let start = text.char_indices().rev().find_map(|(at, c)| {
        kept += c.len_utf16();
        (kept > units).then_some(at + c.len_utf8())
    });
    &text[start.unwrap_or(0)..]
}

/// What the command printed, as much of it as is kept.
#[derive(Default)]
struct Screen {
    printed: String,
    shown: String,
    /// How much was ever shown, in UTF-16 units: with it the client knows what
    /// is new.
    offset: u64,
}

impl Screen {
    fn push(&mut self, data: &str) {
        self.printed.push_str(data);
        let cut = self.printed.len() - tail(&self.printed, PRINTED).len();
        self.printed.drain(..cut);
        let data = tail(data, SHOWN);
        self.offset += u64::try_from(utf16_len(data)).unwrap_or(u64::MAX);
        self.shown.push_str(data);
        let cut = self.shown.len() - tail(&self.shown, SHOWN).len();
        self.shown.drain(..cut);
    }

    fn interaction(&self) -> Interaction {
        Interaction::Terminal {
            id: "terminal".to_owned(),
            output: self.shown.clone(),
            output_offset: self.offset,
        }
    }
}

#[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
static CONTROLS: LazyLock<Regex> = LazyLock::new(|| {
    // Node's `stripVTControlCharacters`.
    Regex::new(concat!(
        r"(?:\x1B\][\s\S]*?(?:\x07|\x1B\\|\x{9C}))",
        r"|[\x1B\x{9B}][\[\]()#;?]*(?:[0-9]{1,4}(?:[;:][0-9]{0,4})*)?[0-9A-PR-TZcf-nq-uy=><~]",
    ))
    .unwrap()
});

/// The last lines a person would see of what was printed (`lastPrintedLines`).
fn last_printed_lines(output: &str) -> String {
    let plain = CONTROLS.replace_all(output, "");
    let lines: Vec<&str> = plain
        .split('\n')
        .map(|line| {
            let line = trim_end(line);
            // A carriage return inside a line redraws it.
            trim(line.rsplit('\r').next().unwrap_or(line))
        })
        .filter(|line| !line.is_empty())
        .collect();
    let lines = lines[lines.len().saturating_sub(LINES)..].join(" ");
    if utf16_len(&lines) <= MOST_MESSAGE {
        return lines;
    }
    format!("…{}", trim(tail(&lines, MOST_MESSAGE - 1)))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every process in the session that the command leads, also one that asked to
/// outlive its terminal. Reads files: not for an async worker.
fn kill_session(leader: i32, strays: &[ProcessInfo]) {
    let processes = table().unwrap_or_default();
    let left = processes.iter().filter(|process| {
        let stray = |one: &ProcessInfo| one.pid == process.pid && one.name == process.name;
        !process.zombie && (process.session == leader || strays.iter().any(stray))
    });
    for pid in left.filter_map(|process| Pid::from_raw(process.pid)) {
        let _ = kill_process(pid, Signal::KILL);
    }
}

/// Those the command started that have a session of their own, while they can
/// still be told by their parents. Reads files: not for an async worker.
fn strays(leader: i32) -> Vec<ProcessInfo> {
    let processes = table().unwrap_or_default();
    let mut found = vec![leader];
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        let children = processes.iter().filter(|process| process.parent == parent);
        found.extend(children.map(|process| process.pid));
    }
    let mut strays = processes;
    strays.retain(|process| {
        process.pid != leader && process.session != leader && found.contains(&process.pid)
    });
    strays
}

/// The running command. It and all it started end with this.
struct Running {
    process: PtyProcess,
    ended: bool,
}

impl Running {
    async fn end(&mut self, clock: &Arc<dyn Clock>) {
        let leader = self.process.pid();
        let looked = tokio::task::spawn_blocking(move || strays(leader));
        let strays = looked.await.unwrap_or_default();
        terminate(&self.process, clock, GRACE).await;
        let killed = tokio::task::spawn_blocking(move || kill_session(leader, &strays));
        let _ = killed.await;
        self.ended = true;
    }
}

impl Drop for Running {
    /// Of an attempt that was dropped half-way: there is nobody to wait.
    fn drop(&mut self) {
        if !self.ended {
            kill_session(self.process.pid(), &[]);
            self.process.signal(Signal::KILL);
        }
    }
}

#[derive(Default)]
struct Heard {
    screen: Screen,
    exit: Option<i32>,
}

/// Starts the command in a terminal of its own and hears it.
async fn start(
    command: Command<'_>,
    heard: Arc<Mutex<Heard>>,
    changed: watch::Sender<()>,
) -> std::io::Result<Running> {
    let program = command.program.to_owned();
    let args = command.args.to_vec();
    let cwd = command.cwd.to_owned();
    let env = command.env.clone();
    let started = tokio::task::spawn_blocking(move || {
        let (process, events) = pty::spawn(pty::Command {
            program: &program,
            args: &args,
            cwd: &cwd,
            env: &env,
            cols: COLS,
            rows: ROWS,
        })?;
        // From here on it is ended, also if nobody takes it over.
        let running = Running {
            process,
            ended: false,
        };
        events.start(move |event| {
            let mut heard = lock(&heard);
            match event {
                PtyEvent::Output(data) => heard.screen.push(&data),
                PtyEvent::Exit { code, .. } => heard.exit = Some(code),
            }
            drop(heard);
            changed.send_replace(());
        })?;
        Ok(running)
    });
    started.await.map_err(std::io::Error::other)?
}

/// What the client typed, and the size of its view.
fn typed(process: &PtyProcess, given: &Given) -> Result<(), Refused> {
    let gone = |_| refused("respond", UNAVAILABLE);
    let Given::Terminal { data, binary, size } = given else {
        return Ok(());
    };
    if let &Some((cols, rows)) = size {
        process.resize(cols, rows).map_err(gone)?;
    }
    if !data.is_empty() {
        let bytes = match *binary {
            // One byte in each UTF-16 unit, as Node's `latin1` reads it.
            true => data
                .encode_utf16()
                .map(|unit| unit.to_le_bytes()[0])
                .collect(),
            false => data.as_bytes().to_vec(),
        };
        process.write(bytes).map_err(gone)?;
    }
    Ok(())
}

/// Runs the command until it ends, with the client's hands on it. Nothing of it
/// runs any more when this returns.
pub async fn log_in(
    command: Command<'_>,
    attempt: &Attempt,
    clock: &Arc<dyn Clock>,
) -> Result<(), Refused> {
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (changed, mut changes) = watch::channel(());
    let started = start(command, Arc::clone(&heard), changed).await;
    let mut running =
        started.map_err(|_| refused("start", "Could not open the provider sign-in terminal."))?;

    let mut replies = attempt.ask(Screen::default().interaction());
    let mut shown = 0;
    let code = loop {
        tokio::select! {
            () = attempt.stopped() => break None,
            reply = replies.next() => {
                let result = typed(&running.process, &reply.given);
                reply.answer(result);
            }
            // An error: nothing will be heard of it any more.
            heard_more = changes.changed() => {
                let heard = lock(&heard);
                if heard.screen.offset != shown {
                    shown = heard.screen.offset;
                    attempt.show(heard.screen.interaction());
                }
                if heard_more.is_err() || heard.exit.is_some() {
                    break heard.exit;
                }
            }
        }
    };
    running.end(clock).await;
    if code == Some(0) {
        return Ok(());
    }
    let printed = last_printed_lines(&lock(&heard).screen.printed);
    Err(refused(
        "start",
        crate::acp::append(
            "The provider login command did not finish successfully.",
            &printed,
        ),
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// What upstream's own `runTerminal` shows and says of the same output
    /// (`tests/upstream/terminal.mjs`).
    #[test]
    fn output_is_kept_and_told_as_upstream_does() {
        let cases: Value = serde_json::from_str(include_str!("../tests/terminal.json")).unwrap();
        for case in cases["screens"].as_array().unwrap() {
            let mut screen = Screen::default();
            let name = case["name"].as_str().unwrap();
            let chunks = case["chunks"].as_array().unwrap();
            for (chunk, shown) in chunks.iter().zip(case["shown"].as_array().unwrap()) {
                let repeat = usize::try_from(chunk[1].as_u64().unwrap()).unwrap();
                screen.push(&chunk[0].as_str().unwrap().repeat(repeat));
                assert_eq!(screen.offset, shown["outputOffset"], "{name}");
                assert_eq!(utf16_len(&screen.shown), shown["length"], "{name}");
                assert_eq!(tail(&screen.shown, 100), shown["end"], "{name}");
            }
            let told = crate::acp::append(
                "The provider login command did not finish successfully.",
                &last_printed_lines(&screen.printed),
            );
            assert_eq!(told, case["detail"], "{name}");
        }
    }
}
