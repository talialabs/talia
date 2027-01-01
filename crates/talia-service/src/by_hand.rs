//! SECURITY: a server that no service manager runs, and an update of it. It is
//! replaced only where it can be told that nothing else looks after it
//! ([`why_not`]): it has no terminal, whoever started it has gone, and no
//! container, unit or other program holds it. One that talia's app started over
//! SSH is such a one, by the app's own record of it.
//!
//! The steps are those of the service ([`Service::update_under`]). In the place
//! of systemd or launchd is [`Detached`]: it ends the server that runs and
//! starts the installed talia with the same arguments, in the same folder and
//! with the same environment, which the program that does it has inherited. It
//! runs in a session of its own, so that neither the server's end nor that of a
//! connection over SSH ends it.
//!
//! Two ways lead here:
//! - the server was asked, as the service is (`feature.rs`). The version before
//!   does the rest: `service finish-by-hand`.
//! - a server from before this could do nothing but say no. The app that started
//!   it over SSH has its machine run `talia update`, which checks and installs
//!   as ever and restarts nothing, and then the installed version:
//!   `service take-over` ([`take_over`]).
//!
//! When the program that does it is killed on the way, the app's script has the
//! rest done at its next connection: `service finish-left` ([`finish_left`]).

use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use serde::{Deserialize, Serialize};

use crate::command::{self, APPS};
use crate::journal::{self, Begun, Record, Status};
use crate::manager::{self, STOP, State};
use crate::release::{self, Channel};
use crate::update::unseen;
use crate::{Around, Install, Refused, Service, ahead, one_line, press, server};

/// What a talia is called with to finish an update of such a server.
pub(crate) const COMMAND: &str = "finish-by-hand";
/// These too put another version in the place of such a server.
const COMMANDS: [&str; 3] = [COMMAND, "take-over", "finish-left"];

/// Held by the program that is at an update.
const LOCK: &str = "self-update.lock";
/// Its number. The app's script starts no server while that program runs.
const MARK: &str = "self-update.pid";
/// Where the app's script notes each server it started, by the app.
const LAUNCHES: &str = "ssh-launch";
const LAUNCHED: &str = "server.pid";
const OUTPUT: &str = "server.log";
/// How an update that the app asked for over SSH ended, for its script.
const RESULT: &str = "update";

const LOOK: Duration = Duration::from_millis(500);
/// Half an hour: how long another update of the server is waited for.
const TURN: u32 = 30 * 60 * 2;
/// What an update adds to the arguments of a server that took any port, with the
/// one that it had: the last one counts, and the first one says that it was
/// free to choose.
const ANY_PORT: [&str; 3] = ["--port", "0", "--port"];

/// How a server was started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Start {
    /// After the program's name.
    pub arguments: Vec<String>,
    /// Where it was started.
    pub folder: PathBuf,
    /// Whether somebody chose its port. Else it took a free one.
    #[serde(default)]
    pub has_port: bool,
}

/// Where the options end: what follows is the project's folder.
fn end_of_options(arguments: &[String]) -> usize {
    let end = arguments.iter().position(|word| word == "--");
    end.unwrap_or(arguments.len())
}

impl Start {
    /// `arguments` are those of the process. `has_port`: they, or a variable,
    /// name one.
    #[must_use]
    pub fn new(mut arguments: Vec<String>, folder: PathBuf, has_port: bool) -> Self {
        let end = end_of_options(&arguments);
        let added = end.checked_sub(ANY_PORT.len() + 1);
        let added = added.filter(|from| arguments[*from..end - 1] == ANY_PORT);
        if let Some(from) = added {
            arguments.drain(from..end);
        }
        Self {
            arguments,
            folder,
            has_port: has_port && added.is_none(),
        }
    }

    /// With another option before what is no option.
    #[must_use]
    pub fn with(mut self, option: &str) -> Self {
        let end = end_of_options(&self.arguments);
        self.arguments.insert(end, option.to_owned());
        self
    }

    fn on(&self, port: u16) -> Vec<String> {
        let mut arguments = self.arguments.clone();
        let end = end_of_options(&arguments);
        let words = ANY_PORT.map(str::to_owned);
        arguments.splice(end..end, words.into_iter().chain([port.to_string()]));
        arguments
    }
}

/// Who runs the server that this process is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Serves {
    /// systemd or launchd, as talia's service.
    Service,
    /// Somebody who started it.
    ByHand(Start),
    /// It is no server, or one for a desktop app or for development.
    Nobody,
}

/// What an update has to know of the server that it replaces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ByHand {
    pub base_dir: PathBuf,
    pub start: Start,
    /// The process that ran when the update was asked for.
    pub pid: u32,
    pub host: String,
    pub lan: bool,
    pub port: u16,
    pub static_dir: Option<PathBuf>,
    /// The notes of the apps that started it over SSH.
    pub launched: Vec<PathBuf>,
    /// The file that its output goes to, if that is one.
    pub output: Option<PathBuf>,
}

impl ByHand {
    /// Of the server that this record is of.
    pub(crate) fn of(running: &server::Running, base_dir: &Path, start: Start) -> Self {
        let launched = launched(base_dir, running.pid);
        let output = launched.first().map(|file| file.with_file_name(OUTPUT));
        Self {
            base_dir: base_dir.to_owned(),
            start,
            pid: running.pid,
            host: running.host().to_owned(),
            lan: running.private_network_only,
            port: running.port,
            static_dir: None,
            launched,
            output,
        }
    }

    fn options(&self) -> Install {
        Install {
            base_dir: self.base_dir.clone(),
            host: self.host.clone(),
            lan: self.lan,
            // Any other is as good where nobody chose one.
            port: if self.start.has_port { self.port } else { 0 },
            tailscale_serve: None,
            static_dir: self.static_dir.clone(),
            log_level: None,
        }
    }

    /// The arguments of the next one. The clients know the server by its port, so
    /// it is on the same one again, unless another program has taken that
    /// meanwhile and it may have any.
    fn arguments(&self) -> Vec<String> {
        let is_taken = || {
            let bound = TcpListener::bind((self.host.as_str(), self.port));
            bound.is_err_and(|error| error.kind() == std::io::ErrorKind::AddrInUse)
        };
        if self.start.has_port || is_taken() {
            return self.start.arguments.clone();
        }
        self.start.on(self.port)
    }
}

/// The notes of apps that started the server with this process over SSH.
pub(crate) fn launched(base_dir: &Path, pid: u32) -> Vec<PathBuf> {
    let folders = std::fs::read_dir(base_dir.join(LAUNCHES));
    let notes = folders.into_iter().flatten().flatten();
    notes
        .map(|folder| folder.path().join(LAUNCHED))
        .filter(|file| noted(file) == Some(pid))
        .collect()
}

fn noted(file: &Path) -> Option<u32> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

/// Why the server with this process cannot be replaced by one that somebody
/// else starts, for the person who would press for it.
pub(crate) fn why_not(around: &Around, base_dir: &Path, pid: u32) -> Option<&'static str> {
    if manager::usual_unit(around).exists() {
        return Some(
            "talia was started by hand there, although its background service is installed. Stop \
             it and run `talia update` on that machine, which starts the service.",
        );
    }
    if !launched(base_dir, pid).is_empty() {
        return None;
    }
    if around.launchd {
        return Some(
            "talia was started by hand on that Mac, where it cannot be told whether something \
             else would start it again. Stop it, run `talia update` there, and start it again.",
        );
    }
    held(around, pid)
}

/// What else holds a process on Linux. What cannot be read counts as something.
fn held(around: &Around, pid: u32) -> Option<&'static str> {
    const TERMINAL: &str = "talia was started by hand in a terminal there. Stop it with Ctrl+C, \
                            run `talia update` on that machine, and start it again.";
    const CONTAINER: &str = "talia runs in a container there, which would lose the new version \
                             with its next start. Update what the container is made from.";
    const SOMEBODY: &str = "Something else on that machine started talia and may start it again \
                            by itself, so it is not replaced from here. Run `talia update` there \
                            and restart talia the way it was started.";
    let read = |path: String| std::fs::read_to_string(around.root.join(path)).ok();
    let is_there = |path: &str| around.root.join(path).exists();
    if is_there(".dockerenv") || is_there("run/.containerenv") {
        return Some(CONTAINER);
    }
    // After the name, which can have anything in it: the state, the parent, the
    // group, the session and the terminal.
    let stat = read(format!("proc/{pid}/stat")).unwrap_or_default();
    let fields: Vec<&str> = { stat.rsplit_once(')') }
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default();
    let (Some(parent), Some(terminal)) = (fields.get(1), fields.get(4)) else {
        return Some(SOMEBODY);
    };
    if *terminal != "0" {
        return Some(TERMINAL);
    }
    // Whoever started it has gone: it is init's, or the user's manager's. Or it
    // was the program of an update, which ends as soon as it has seen it. That
    // is told by its words: its mark goes a moment before it does.
    let name = read(format!("proc/{parent}/comm")).unwrap_or_default();
    let is_updater = || {
        let words = read(format!("proc/{parent}/cmdline")).unwrap_or_default();
        let mut words = words.split('\0').skip(1);
        words.next() == Some("service") && words.next().is_some_and(|it| COMMANDS.contains(&it))
    };
    let is_left = match name.trim() {
        "systemd" => true,
        "init" => !is_in_inittab(&read("etc/inittab".to_owned()).unwrap_or_default()),
        _ => is_updater(),
    };
    if !is_left {
        return Some(SOMEBODY);
    }
    // A group of a sign-in or of a terminal's window, and of no unit. A machine
    // without systemd has none.
    let groups = read(format!("proc/{pid}/cgroup")).unwrap_or_default();
    let group = groups.lines().find_map(|line| {
        let (controllers, path) = line.split_once(':')?.1.split_once(':')?;
        ["", "name=systemd"].contains(&controllers).then_some(path)
    });
    let name = group.and_then(|group| group.rsplit('/').next());
    let of_sign_in = |name: &str| {
        let kinds = ["session-", "vte-spawn-", "tmux-spawn-", "app-", "run-"];
        name.ends_with(".scope") && kinds.iter().any(|kind| name.starts_with(kind))
    };
    (!name.is_some_and(|name| name.is_empty() || of_sign_in(name))).then_some(SOMEBODY)
}

/// Whether init itself starts talia again when it ends: a line is
/// `id:runlevels:action:process`. What a script of another name starts is not
/// seen.
fn is_in_inittab(text: &str) -> bool {
    text.lines().any(|line| {
        let mut fields = line.trim_start().splitn(4, ':');
        let is_off = line.trim_start().starts_with('#');
        !is_off
            && fields.nth(2) == Some("respawn")
            && fields
                .next()
                .is_some_and(|process| process.contains("talia"))
    })
}

struct Live {
    /// The process, while there is one.
    pid: Option<u32>,
    /// The same, when it was started here.
    child: Option<Child>,
    /// The last one there was, which the apps have noted.
    last: u32,
    /// How long the file of the output was before it.
    said_before: u64,
}

/// The server that is replaced, through all tries of one update.
pub struct Process {
    about: ByHand,
    live: Mutex<Live>,
}

impl Process {
    pub(crate) fn new(about: ByHand) -> Self {
        let pid = about.pid;
        Self::that(about, Some(pid))
    }

    /// `pid`: the one that runs now, if any does.
    fn that(about: ByHand, pid: Option<u32>) -> Self {
        let live = Live {
            pid,
            child: None,
            last: about.pid,
            said_before: 0,
        };
        Self {
            about,
            live: Mutex::new(live),
        }
    }

    pub(crate) fn about(&self) -> &ByHand {
        &self.about
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pid(&self) -> Option<u32> {
        let mut live = self.live();
        let runs = match &mut live.child {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => live.pid.is_some_and(runs),
        };
        if !runs {
            live.child = None;
            live.pid = None;
        }
        live.pid
    }

    /// Somebody who removes the machine from the app takes the app's note away.
    fn is_wanted(&self) -> bool {
        let notes = &self.about.launched;
        notes.is_empty() || notes.iter().any(|note| note.exists())
    }
}

/// Whether the process is there and has not ended.
fn runs(pid: u32) -> bool {
    // One that ended and that nobody has asked about has no program.
    server::lives(pid) && (cfg!(target_os = "macos") || server::program_of(pid).is_some())
}

/// The number of one that ended can be another program's by now.
fn is_talia(around: &Around, pid: u32) -> bool {
    let apps = around.home.join(APPS).canonicalize().ok();
    { server::program_of(pid).zip(apps) }.is_some_and(|(it, apps)| it.starts_with(apps))
}

/// In the place of a service manager, for one server.
pub struct Detached<'a> {
    around: &'a Around,
    process: Arc<Process>,
}

impl<'a> Detached<'a> {
    pub(crate) fn new(around: &'a Around, process: Arc<Process>) -> Self {
        Self { around, process }
    }

    pub fn options(&self) -> Install {
        self.process.about.options()
    }

    /// It has no file. What an update notes is nearest to one.
    pub fn unit(&self) -> PathBuf {
        journal::path(&self.process.about.base_dir)
    }

    /// The words that somebody would start it with.
    pub fn command(&self) -> String {
        let quoted = |word: &String| match word
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/._-+:@=".contains(&byte))
        {
            true => word.clone(),
            false => format!("'{}'", word.replace('\'', "'\\''")),
        };
        let words: Vec<String> = self
            .process
            .about
            .start
            .arguments
            .iter()
            .map(quoted)
            .collect();
        words.join(" ")
    }

    pub async fn state(&self) -> Result<State, Refused> {
        let pid = self.process.pid();
        let active = if pid.is_some() { "active" } else { "inactive" };
        Ok(State {
            active: active.to_owned(),
            pid,
            ..State::default()
        })
    }

    /// Ends it as systemd ends the service: it is asked, and killed when it has
    /// not ended in two minutes.
    pub async fn stop(&self) -> Result<(), Refused> {
        let is_child = self.process.live().child.is_some();
        let Some(pid) = self.process.pid() else {
            return Ok(());
        };
        if !is_child && !is_talia(self.around, pid) {
            return Err(Refused(format!(
                "Process {pid} is not the talia that ran here before."
            )));
        }
        let tell = |signal| {
            let pid = i32::try_from(pid).ok().and_then(Pid::from_raw);
            let _ = pid.map(|pid| kill_process(pid, signal));
        };
        tell(Signal::TERM);
        let looks = STOP.as_millis() / LOOK.as_millis();
        for look in 0..looks + 20 {
            if self.process.pid().is_none() {
                return Ok(());
            }
            if look == looks {
                tell(Signal::KILL);
            }
            self.around.clock.sleep(LOOK).await;
        }
        Err(Refused(format!("Process {pid} does not end.")))
    }

    pub async fn restart(&self) -> Result<(), Refused> {
        self.stop().await?;
        let ByHand {
            start,
            launched,
            output,
            ..
        } = &self.process.about;
        if !self.process.is_wanted() {
            return Err(Refused(
                "The app has stopped talia there meanwhile, so it was not started again."
                    .to_owned(),
            ));
        }
        let size = |file: &PathBuf| file.metadata().map_or(0, |about| about.len());
        let said_before = output.as_ref().map_or(0, size);
        let program = self.around.program();
        let folder = match start.folder.is_dir() {
            true => &start.folder,
            false => &self.around.home,
        };
        // Its output goes where this one's goes: to where the server's went.
        let mut command = std::process::Command::new(&program);
        command
            .args(self.process.about.arguments())
            .current_dir(folder)
            .stdin(Stdio::null());
        if let Some(path) = &self.around.path {
            command.env("PATH", path);
        }
        let child = command
            .spawn()
            .map_err(|error| Refused(format!("Could not start {}: {error}", program.display())))?;
        let mut live = self.process.live();
        let (before, now) = (live.last, child.id());
        *live = Live {
            pid: Some(now),
            child: Some(child),
            last: now,
            said_before,
        };
        for note in launched.iter().filter(|note| noted(note) == Some(before)) {
            if let Err(error) = std::fs::write(note, format!("{now}\n")) {
                (self.around.progress)(&format!("Could not write {}: {error}", note.display()));
            }
        }
        Ok(())
    }

    fn lock_file(&self) -> Result<Option<std::fs::File>, Refused> {
        lock(&self.process.about.base_dir)
    }

    /// Runs `program` in a session of its own, which that program makes. It has
    /// the lock from the beginning, by its standard input.
    pub fn hand_over(&self, program: &str, words: &[&str]) -> Result<(), Refused> {
        let lock = self
            .lock_file()?
            .ok_or_else(|| Refused("Another update of this server is at work.".to_owned()))?;
        let mut command = tokio::process::Command::new(program);
        command
            .args(words)
            .arg(&self.process.about.base_dir)
            .current_dir(&self.around.home)
            .stdin(Stdio::from(lock));
        if let Some(path) = &self.around.path {
            command.env("PATH", path);
        }
        // tokio hears of its end, whoever still wants to know it.
        command
            .spawn()
            .map(drop)
            .map_err(|error| Refused(format!("Could not run {program}: {error}")))
    }

    pub fn has_handed_over(&self) -> Result<bool, Refused> {
        Ok(self.lock_file()?.map(Turn).is_none())
    }

    /// What it has written to its output since it was started.
    pub fn last_words(&self) -> Vec<String> {
        let from = self.process.live().said_before;
        let read = || -> std::io::Result<String> {
            let Some(file) = &self.process.about.output else {
                return Ok(String::new());
            };
            let mut file = std::fs::File::open(file)?;
            let length = file.metadata()?.len();
            file.seek(SeekFrom::Start(
                from.max(length.saturating_sub(16 << 10)).min(length),
            ))?;
            let mut said = Vec::new();
            file.read_to_end(&mut said)?;
            Ok(String::from_utf8_lossy(&said).into_owned())
        };
        manager::last_sentences(&read().unwrap_or_default())
    }

    /// Where somebody can look.
    pub fn log(&self) -> PathBuf {
        let output = self.process.about.output.clone();
        output.unwrap_or_else(|| server::log_file(&self.process.about.base_dir))
    }
}

/// The lock of whoever is at an update of this server. None: somebody else is.
fn lock(base_dir: &Path) -> Result<Option<std::fs::File>, Refused> {
    let path = server::state(base_dir).path().join(LOCK);
    let failed =
        |error: std::io::Error| Refused(format!("Could not lock {}: {error}", path.display()));
    let mut file = std::fs::OpenOptions::new();
    let file = file.append(true).create(true).open(&path).map_err(failed)?;
    let operation = rustix::fs::FlockOperation::NonBlockingLockExclusive;
    match rustix::fs::flock(&file, operation) {
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        locked => locked
            .map(|()| Some(file))
            .map_err(|error| failed(error.into())),
    }
}

/// The [`lock`] of one that hands it to nobody. It lets go by hand: a program that
/// is started just now has a copy of the file for a moment, and with it the lock,
/// and the next one would be told that another update is at work.
struct Turn(std::fs::File);

impl Drop for Turn {
    fn drop(&mut self) {
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

fn mark(base_dir: &Path) -> PathBuf {
    server::state(base_dir).path().join(MARK)
}

/// The number of this process where the app's script looks, until this ends.
struct Mark(PathBuf);

impl Mark {
    fn new(base_dir: &Path) -> Result<Self, Refused> {
        let path = mark(base_dir);
        std::fs::write(&path, format!("{}\n", std::process::id()))
            .map_err(|error| Refused(format!("Could not write {}: {error}.", path.display())))?;
        Ok(Self(path))
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `talia service finish-by-hand <id> <data folder>`: [`press::finish`] for such
/// a server. There is nobody who would start this again, so it tries again
/// itself.
pub(crate) async fn finish(id: &str, base_dir: &Path, around: &Around) -> Result<String, Refused> {
    let record = journal::read(&journal::path(base_dir));
    let record = record.filter(|record| record.id == id && record.status.is_open());
    let Some(hand) = record.and_then(|record| record.by_hand) else {
        return Ok("There is nothing to finish.\n".to_owned());
    };
    let _mark = Mark::new(base_dir)?;
    finish_with(id, Process::new(hand), around).await
}

async fn finish_with(id: &str, process: Process, around: &Around) -> Result<String, Refused> {
    let process = Arc::new(process);
    let around = Around {
        by_hand: Some(Arc::clone(&process)),
        inside: false,
        ..around.clone()
    };
    let mut left = journal::TRIES;
    let done = loop {
        left -= 1;
        match press::finish(id, &around).await {
            Err(_) if left > 0 => around.clock.sleep(LOOK).await,
            done => break done,
        }
    };
    if !process.is_wanted() {
        Detached::new(&around, process).stop().await?;
    }
    done
}

/// Nobody goes on with this one.
fn close(base_dir: &Path, mut record: Record, why: &str) -> Result<(), Refused> {
    record.status = Status::Failed;
    record.reason = Some(why.to_owned());
    let path = journal::path(base_dir);
    journal::write(&path, &record)
        .map_err(|error| Refused(format!("Could not write {}: {error}", path.display())))
}

/// `talia service finish-left <data folder>`, by the app's script, which found no
/// server and the journal of an update that is not over: the program that was at
/// it is gone, killed for example. This goes on where that one was, so that a new
/// version that does not start still makes room for the one before. The script
/// starts what is installed when no server runs after this.
pub(crate) async fn finish_left(base_dir: &Path, around: &Around) -> Result<String, Refused> {
    const NOTHING: &str = "There is nothing to finish.\n";
    // Until the end of this program.
    let Some(_lock) = lock(base_dir)?.map(Turn) else {
        return Ok(NOTHING.to_owned());
    };
    let record = journal::read(&journal::path(base_dir));
    let Some(record) = record.filter(|record| record.status.is_open()) else {
        return Ok(NOTHING.to_owned());
    };
    let Some(mut hand) = record.by_hand.clone() else {
        return Ok(NOTHING.to_owned());
    };
    // Nothing was changed then, or a server was ready since: somebody can have
    // used it, and going back would take that away.
    let is_over = { record.begun.as_ref() }
        .is_none_or(|begun| server::was_ready(base_dir, &begun.last_ready));
    if is_over {
        let why = "The program that installs the update ended before it was done.";
        close(base_dir, record, why)?;
        return Ok(format!("{why}\n"));
    }
    // The last one that it started. One that no app started is somebody's own.
    let Some(last) = hand.launched.iter().find_map(|note| noted(note)) else {
        return Ok(NOTHING.to_owned());
    };
    hand.pid = last;
    let is_ours = runs(last) && is_talia(around, last) && server::serves(last, base_dir);
    let pid = is_ours.then_some(last);
    if pid.is_none() && server::has_owner(base_dir)? {
        return Err(Refused("Another talia has the data there.".to_owned()));
    }
    let _mark = Mark::new(base_dir)?;
    finish_with(&record.id, Process::that(hand, pid), around).await
}

/// What somebody who goes on finds when the next version, in `now`, is the
/// installed one already, and `before` still runs: as if a program that did the
/// first steps had been killed. Refuses what would only be seen after them.
pub(crate) async fn begun(
    around: &Around,
    base_dir: &Path,
    before: PathBuf,
    now: &Path,
) -> Result<Begun, Refused> {
    around.check_runs(now).await?;
    let checked = around.check_database(base_dir, now).await;
    let migration = checked.map_err(|unfit| unfit.why)?;
    // Without it there is no way back.
    around.installer().await?;
    let kept = talia_store::kept(&server::state(base_dir)).map_err(|error| unseen(&error))?;
    Ok(Begun {
        before,
        migration,
        copies: kept.into_iter().map(|copy| copy.path).collect(),
        last_ready: server::last_ready(base_dir),
    })
}

/// What the app asks for over SSH.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TakeOver {
    /// The app, as its script has noted it.
    pub launcher: String,
    /// The release that the server has to be of at the end, or of a newer one.
    pub goal: String,
    /// Of the update, by which the app knows how it ended.
    pub id: String,
    /// The name of the version's folder that was the installed one before
    /// `talia update`. It can be newer than the one that runs.
    pub installed: String,
}

/// `talia service take-over <launcher> <release> <id> <installed>`, by the version that
/// `talia update` has just installed: the server that the app started over SSH,
/// which runs the version before, is replaced, or what was installed is that
/// again: the new one would start by itself with the next connection, and nobody
/// would look after it.
pub(crate) async fn take_over(ask: &TakeOver, around: &Around) -> Result<String, Refused> {
    let base_dir = around.home.join(".talia");
    let done = take(ask, &base_dir, around).await;
    // Beside the app's note of the server.
    let own = base_dir.join(LAUNCHES).join(&ask.launcher);
    let text = match &done {
        Ok(_) => format!("{} done\n", ask.id),
        Err(why) => format!("{} failed\n{}\n", ask.id, why.0.trim()),
    };
    let write = || -> std::io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&own)?;
        file.write_all(text.as_bytes())?;
        file.persist(own.join(RESULT))?;
        Ok(())
    };
    if let Err(error) = write() {
        (around.progress)(&format!("Could not note how the update ended: {error}"));
    }
    done
}

async fn take(ask: &TakeOver, base_dir: &Path, around: &Around) -> Result<String, Refused> {
    let mut left = TURN;
    // Until the end of this program.
    let _lock = loop {
        match lock(base_dir) {
            Ok(Some(lock)) => break Turn(lock),
            Ok(None) if left > 0 => left -= 1,
            // What is installed may be what that one looks after.
            Ok(None) => {
                return Err(Refused(
                    "Another update of this server is at work and does not end. What was fetched \
                     is installed there, and starts when talia is started there the next time."
                        .to_owned(),
                ));
            }
            Err(why) => return Err(undone(why, ask, around).await),
        }
        around.clock.sleep(LOOK).await;
    };
    let (_mark, record) = match prepared(ask, base_dir, around).await {
        Ok(Some(prepared)) => prepared,
        Ok(None) => {
            let now = around.installed_folder();
            let release = now.and_then(|now| around.release_in(&now));
            return Ok(format!(
                "talia {} runs already.\n",
                release.unwrap_or_default()
            ));
        }
        Err(why) => return Err(undone(why, ask, around).await),
    };
    let Some(hand) = record.by_hand.clone() else {
        return Ok(String::new());
    };
    let (old, release) = (hand.pid, record.release);
    let said = finish_with(&ask.id, Process::new(hand), around).await;
    let record = journal::read(&journal::path(base_dir)).filter(|record| record.id == ask.id);
    let Some(record) = record else {
        return said;
    };
    if record.status == Status::Committed {
        return said;
    }
    let why = record.reason.clone().unwrap_or_else(|| match &said {
        Ok(said) => one_line(said),
        Err(why) => why.0.clone(),
    });
    // It was never stopped, and serves on.
    if server::record(base_dir).is_some_and(|running| running.pid == old) {
        if record.status.is_open() {
            close(base_dir, record, &why)?;
        }
        let installed = around.installed_folder();
        let is_ours = installed.and_then(|now| around.release_in(&now)) == Some(release);
        return Err(match is_ours {
            true => undone(Refused(why), ask, around).await,
            false => Refused(why),
        });
    }
    match record.status {
        Status::RolledBack => Err(Refused(format!("{why}\nThe version before runs again."))),
        _ => Err(Refused(why)),
    }
}

/// After an error with the server as it was: what was installed before `talia
/// update` is that again. Gives what to tell.
async fn undone(why: Refused, ask: &TakeOver, around: &Around) -> Refused {
    const NOTHING: &str = "Nothing was changed.";
    let why = why.0.trim().trim_end_matches(NOTHING).trim_end();
    let before = around.home.join(APPS).join(&ask.installed).canonicalize();
    let now = around.installed_folder();
    let back = async {
        let gone =
            |error: std::io::Error| Refused(format!("{} is not there: {error}.", ask.installed));
        let before = before.map_err(gone)?;
        if now.as_ref() == Some(&before) {
            return Ok(());
        }
        let lock = command::lock(around)?;
        let installer = around.installer().await?;
        installer.take(&before, &lock, true).await.map(drop)
    };
    let error = match back.await {
        Ok(()) => return Refused(format!("{why} {NOTHING}")),
        Err(error) => error,
    };
    let release = now.as_ref().and_then(|now| around.release_in(now));
    Refused(format!(
        "{why}\ntalia {} is installed there now, and the version before could not be put back: \
         {error}\nIt starts when talia is started there the next time.",
        release.unwrap_or_default()
    ))
}

/// Everything before the server is touched, up to the journal. None: it is of the
/// installed version already.
async fn prepared(
    ask: &TakeOver,
    base_dir: &Path,
    around: &Around,
) -> Result<Option<(Mark, Record)>, Refused> {
    let refused = |why: &str| Refused(why.to_owned());
    if !release::is_exact(&ask.goal) {
        return Err(refused("That is no release of talia."));
    }
    let running = server::record(base_dir);
    let running = running.ok_or_else(|| refused("talia does not run there any more."))?;
    let note = base_dir.join(LAUNCHES).join(&ask.launcher).join(LAUNCHED);
    let state = State {
        pid: Some(running.pid),
        ..State::default()
    };
    let before = Service::running_folder(&state);
    let apps = around.home.join(APPS).canonicalize().ok();
    let before = before.filter(|before| before.parent() == apps.as_deref());
    let (Some(before), Some(now)) = (before, around.installed_folder()) else {
        return Err(refused(
            "The talia that runs there is not the installed one. Run `talia update` on that \
             machine and start it again.",
        ));
    };
    let release = around.release_in(&now).unwrap_or_default();
    if noted(&note) != Some(running.pid) {
        return Err(refused(
            "The talia that runs there was not started by this app.",
        ));
    }
    if let Some(why) = why_not(around, base_dir, running.pid) {
        return Err(refused(why));
    }
    if let Some(why) = ahead::forbidden(around, Channel::of(&release)) {
        return Err(Refused(why));
    }
    if Channel::of(&release) != Channel::of(&ask.goal)
        || release::compare(&release, &ask.goal).is_lt()
    {
        return Err(Refused(format!(
            "talia {} is not among the releases yet: the newest one for that machine is {release}.",
            ask.goal
        )));
    }
    if before == now {
        return Ok(None);
    }

    // What the app's script starts it with.
    let text = |path: &Path| path.to_str().map(str::to_owned);
    let folder = text(base_dir).ok_or_else(|| refused("The home folder's name is no text."))?;
    let arguments = [
        "serve",
        "--base-dir",
        &folder,
        "--host",
        "127.0.0.1",
        "--no-browser",
    ];
    let start = Start {
        arguments: arguments.map(str::to_owned).to_vec(),
        folder: std::fs::read_link(format!("/proc/{}/cwd", running.pid))
            .unwrap_or_else(|_| around.home.clone()),
        has_port: false,
    };
    // The script starts no second server from here on.
    let mark = Mark::new(base_dir)?;
    let begun = begun(around, base_dir, before.clone(), &now).await?;
    let record = Record {
        id: ask.id.clone(),
        from_version: ahead::says(around, &before).await.unwrap_or_default(),
        target_version: ahead::says(around, &now).await.unwrap_or_default(),
        from_release: around.release_in(&before).unwrap_or_default(),
        release,
        status: Status::Begun,
        tries: 0,
        reason: None,
        begun: Some(begun),
        by_hand: Some(ByHand::of(&running, base_dir, start)),
    };
    let path = journal::path(base_dir);
    journal::write(&path, &record)
        .map_err(|error| Refused(format!("Could not write {}: {error}.", path.display())))?;
    Ok(Some((mark, record)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_the_lock_keeps_nobody_out_once_it_is_let_go() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(server::state(data.path()).path()).unwrap();
        let turn = Turn(lock(data.path()).unwrap().unwrap());
        // As a program has it that is started meanwhile.
        let _copy = turn.0.try_clone().unwrap();
        assert!(lock(data.path()).unwrap().is_none());
        drop(turn);
        assert!(lock(data.path()).unwrap().is_some());
    }

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_server_that_took_any_port_keeps_it_and_may_still_have_another() {
        for (first, next) in [
            ("serve", "serve --port 0 --port 4774"),
            ("serve --port 0", "serve --port 0 --port 0 --port 4774"),
            ("--lan -- serve", "--lan --port 0 --port 4774 -- serve"),
        ] {
            let start = Start::new(words(first), "/".into(), false);
            assert_eq!(start.on(4774), words(next));
            // The next one reads its own arguments, and they do not grow.
            let again = Start::new(words(next), "/".into(), true);
            assert_eq!(again, start, "{first}");
        }
        let chosen = Start::new(words("serve --port 4774"), "/".into(), true);
        assert!(chosen.has_port);
        assert_eq!(chosen.arguments, words("serve --port 4774"));
        let quiet = Start::new(words("-- here"), "/".into(), false).with("--no-browser");
        assert_eq!(quiet.arguments, words("--no-browser -- here"));
    }
}
