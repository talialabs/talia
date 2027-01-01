//! The connection to the other machine: the system's `ssh`, signed in once, over which the
//! server there is started, asked for a pairing code and reached.
//!
//! - **The questions** of `ssh` (a password, a key's passphrase, a one-time code, a host key it
//!   does not know) come to the app through `SSH_ASKPASS`: a small script, in a folder only its
//!   owner can read, writes the words there and waits on a pipe for the answer. The answer goes
//!   through that pipe, so it is in no file and on no command line. Nothing is remembered.
//! - **One connection**: a second `ssh` goes over it (`-S`) and can sign in to nothing by
//!   itself (`ProxyCommand=false`).
//! - **The door**: the app itself listens on `127.0.0.1` and gives each connection to an
//!   `ssh -W`. So no port is picked first and taken by another in between, and it keeps its
//!   address when the connection behind it is made again.
//! - **The end**: what `ssh` runs there reads from this app; when the app ends, however it ends,
//!   the connection does.

use std::collections::HashSet;
use std::io::{self, BufRead as _, BufReader, Read, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::why::{End, end};
use super::{SshError, Target, quoted};
use crate::http::HttpError;
use crate::wire::Environment;

const SCRIPT: &str = include_str!("remote.sh");
const READY: &str = "talia-ready";
/// What runs there for as long as the connection is wanted.
const HOLD: &str = "sh -c 'echo talia-ready; exec cat >/dev/null'";
/// The most of what `ssh` or the other side says that is kept or shown.
const MOST: usize = 4000;
/// A socket's address has about a hundred bytes, and `ssh` adds its own letters to it.
const LONGEST_FOLDER: usize = 70;

/// Which `ssh`, and where its helpers go.
#[derive(Clone, Debug)]
pub struct Options {
    pub ssh: PathBuf,
    /// A settings file instead of the person's. A test's.
    pub config: Option<PathBuf>,
    /// The folder for temporary files.
    pub temp: PathBuf,
    /// The longest anything is waited for: the sign-in without a word, a question without an
    /// answer (upstream's three minutes) and each command there.
    pub patience: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ssh: PathBuf::from("ssh"),
            config: None,
            temp: std::env::temp_dir(),
            patience: Duration::from_secs(180),
        }
    }
}

/// What a question is for, from its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Password,
    Passphrase,
    /// Anything else the server asks, as a one-time code.
    Code,
    /// Whether to trust a key that is not known. Answered with "yes".
    HostKey,
    /// Nothing to answer: as "touch your security key".
    Notice,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub id: u32,
    pub kind: Kind,
    /// As `ssh` wrote them. Part of them may be the server's: shown, never acted on.
    pub words: String,
}

/// How an update of the server that this app started is, by the words of its machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Updating {
    Runs,
    Done,
    Failed(String),
    /// Nothing is at it any more, and nothing was said of its end.
    Lost,
}

/// What became of a server that is not reached though the connection to its machine is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Revived {
    /// It runs, at this port.
    Runs(u16),
    /// It had crashed and was started again. `before`: the last it had said.
    Started { port: u16, before: String },
    /// It ended in order, as when somebody stops it, so it stays so.
    Stopped,
    /// It crashed, and this app did not start it.
    NotOwn,
    /// It cannot be told whether it crashed.
    Unsure,
}

/// Where a connection that is being made stands.
pub enum Step {
    Waiting,
    Asks(Question),
    Ready(Link),
    Failed(SshError),
}

/// The folder of one connection, removed with it.
struct Folder(PathBuf);

impl Folder {
    fn new(temp: &Path) -> io::Result<Self> {
        let mut bytes = [0u8; 6];
        getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
        let name: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let name = format!("talia-ssh-{name}");
        let mut path = temp.join(&name);
        if path.as_os_str().len() > LONGEST_FOLDER {
            path = Path::new("/tmp").join(&name);
        }
        // Fails when it is there already: nobody else's folder is used.
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }

    fn socket(&self) -> PathBuf {
        self.0.join("c")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn askpass(folder: &Path, app: u32) -> Option<String> {
    let folder = quoted(folder.to_str()?);
    Some(format!(
        r#"#!/bin/sh
q={folder}/q.$$
ssh=$PPID
# ssh reads the answer until nobody holds its pipe, and hands this script a second end of that
# pipe under a number of its own: nothing started here may keep one.
exec 4>&- 5>&- 6>&- 7>&- 8>&- 9>&-
# No trap: ssh ends this script by a signal once a security key was touched, and waits for it. One
# that comes just before `read` waits would be taken by the shell and its trap never run. So the
# signal ends the shell itself, which then says nothing either, and the guard clears up.
mkdir -m 700 "$q" || exit 1
mkfifo -m 600 "$q/answer" || exit 1
# Open for both before the question is seen, so the answer cannot be lost or waited for.
exec 3<>"$q/answer" || exit 1
printf '%s' "${{SSH_ASKPASS_PROMPT:-}}" >"$q/kind"
# Nobody waits for the answer when the app or ssh has ended. The script's number is only signalled
# while it is still this guard's parent: it may be another program's later. It starts before the
# question is seen: whatever ends the script after that, the question goes too.
(
  me=$(exec sh -c 'echo "$PPID"')
  while kill -0 {app} 2>/dev/null && kill -0 "$ssh" 2>/dev/null &&
    kill -0 $$ 2>/dev/null; do sleep 1; done
  [ "$(ps -o ppid= -p "$me" | tr -d ' ')" = "$$" ] && kill $$
  rm -rf "$q"
) >/dev/null 2>&1 3>&- &
guard=$!
printf '%s' "$1" >"$q/words.part" && mv "$q/words.part" "$q/words" || exit 1
IFS= read -r answer <&3 || answer=
# A guard just started can lose any signal but this one. Until it has ended: one that had no
# processor yet still holds the answer's pipe. Bash, which is a Mac's sh, writes "Killed" as soon as
# it sees that end, in the wait or before it: so both are kept from ssh's own words, not each.
{{
  kill -9 "$guard"
  wait "$guard"
}} 2>/dev/null
rm -rf "$q"
printf '%s\n' "$answer"
"#
    ))
}

/// What the words ask for.
fn kind(prompt: &str, words: &str) -> Kind {
    let lower = words.to_lowercase();
    if prompt == "none" {
        Kind::Notice
    } else if words.contains("(yes/no") || lower.contains("'yes', 'no'") {
        Kind::HostKey
    } else if lower.contains("passphrase") {
        Kind::Passphrase
    } else if lower.contains("password") {
        Kind::Password
    } else {
        Kind::Code
    }
}

/// Words from elsewhere, safe to show: no control characters but the line's end, and not long.
fn shown(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let keep = |c: &char| *c == '\n' || !c.is_control();
    text.chars()
        .filter(keep)
        .take(MOST)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Why `ssh` ended with this `code`, in words (upstream's `describeSshHostKeyVerificationFailure`).
fn trouble(target: &Target, said: &str, code: Option<i32>) -> SshError {
    // The whole of it: what is shown is cut at its end, where the reason stands.
    let why = end(said, code);
    let said = shown(said);
    if why == End::HostKey {
        let destination = target.destination();
        let port = target
            .port
            .map(|port| format!("-p {port} "))
            .unwrap_or_default();
        let command = format!("ssh {port}{destination}");
        let guidance = if said.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
            format!(
                "The host key for {destination} has changed since it was trusted. Only if you \
                 expect this change, remove the old key with the `ssh-keygen -R` command in the \
                 output below, run `{command}` in a terminal, check that the new host key \
                 fingerprint is the one you expect, then try again."
            )
        } else {
            format!(
                "SSH could not verify the host key for {destination}. Run `{command}` in a \
                 terminal, check that the host key fingerprint is the one you expect, then try \
                 again."
            )
        };
        return SshError::HostKey(format!("{guidance}\n\n{said}"));
    }
    let words = or_silent(said);
    match why {
        End::SignIn => SshError::SignIn(words),
        End::Away => SshError::Away(words),
        End::HostKey | End::Unknown => SshError::Failed(words),
    }
}

fn or_silent(said: String) -> String {
    if said.is_empty() {
        "SSH ended without saying why.".to_owned()
    } else {
        said
    }
}

fn failed(error: impl std::fmt::Display) -> SshError {
    SshError::Failed(format!("Could not run ssh: {error}"))
}

/// What one end said so far, and the thread that reads it.
type Collected = (Arc<Mutex<Vec<u8>>>, JoinHandle<()>);

/// Everything one end says, up to a measure; the rest is read and left.
fn collect(from: impl Read + Send + 'static) -> Collected {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&kept);
    let reading = std::thread::spawn(move || {
        let mut from = from;
        let mut piece = [0u8; 1024];
        while let Ok(length @ 1..) = from.read(&mut piece) {
            let mut kept = into.lock().unwrap_or_else(PoisonError::into_inner);
            kept.extend_from_slice(&piece[..length]);
            // The end says why.
            let over = kept.len().saturating_sub(MOST * 2);
            kept.drain(..over);
        }
    });
    (kept, reading)
}

/// A connection that is being made. Dropped, it is given up.
pub struct Opening {
    link: Option<Link>,
    ready: Receiver<()>,
    said: Arc<Mutex<Vec<u8>>>,
    reading: Option<JoinHandle<()>>,
    asked: HashSet<u32>,
    /// A question was given out and not answered yet.
    waits: bool,
    /// When something last happened: the start, a question, an answer.
    since: Instant,
}

/// What the person's settings say of a machine, as far as the app goes by it.
#[derive(Clone, Copy, Default)]
struct Settings {
    /// They refuse a key that is not known, which asking would weaken.
    strict: bool,
    /// Another program makes the connection, as where there is a machine on the way (`ProxyJump`).
    by_proxy: bool,
}

impl Settings {
    /// As `ssh -G` lists them.
    fn of(said: &str) -> Self {
        let mut settings = Self::default();
        for line in said.lines() {
            match line.trim().split_once(' ') {
                Some(("stricthostkeychecking", "yes" | "true")) => settings.strict = true,
                Some(("proxyjump" | "proxycommand", how)) if how != "none" => {
                    settings.by_proxy = true;
                }
                _ => {}
            }
        }
        settings
    }

    /// How long `ssh` waits for the connection and the other side's first line: upstream's time. No
    /// question of its own counts, but behind a program, that includes the questions for the machine on
    /// the way, and somebody needs time to answer them.
    fn connect_timeout(self) -> &'static str {
        if self.by_proxy {
            "ConnectTimeout=20"
        } else {
            "ConnectTimeout=10"
        }
    }
}

/// Where `ssh -G` fails or takes too long, a key that is not known is asked about. `None` when it was
/// given up.
fn settings(
    options: &Options,
    target: &Target,
    folder: &Path,
    mut given_up: impl FnMut() -> bool,
) -> Option<Settings> {
    let mut command = Command::new(&options.ssh);
    if let Some(config) = &options.config {
        command.arg("-F").arg(config);
    }
    command.arg("-G");
    if let Some(port) = target.port {
        command.arg("-p").arg(port.to_string());
    }
    command.arg("--").arg(target.destination());
    // Into a file: nothing waits on a pipe that something else may hold open.
    let file = folder.join("settings");
    let Ok(out) = std::fs::File::create(&file) else {
        return Some(Settings::default());
    };
    command
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return Some(Settings::default());
    };
    let started = Instant::now();
    let longest = options.patience.min(Duration::from_secs(20));
    loop {
        match child.try_wait() {
            Ok(None) => {}
            Ok(Some(_)) => break,
            Err(_) => return Some(Settings::default()),
        }
        let over = given_up();
        if over || started.elapsed() > longest {
            let _ = child.kill();
            let _ = child.wait();
            return (!over).then(Settings::default);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let said = std::fs::read_to_string(&file).unwrap_or_default();
    Some(Settings::of(&said))
}

impl Opening {
    /// Starts `ssh`. [`Opening::step`] says how it goes.
    ///
    /// # Errors
    /// When the program cannot be started.
    pub fn start(options: &Options, target: &Target) -> Result<Self, SshError> {
        Self::start_unless(options, target, || false)?.ok_or(SshError::Cancelled)
    }

    /// [`Opening::start`], which reads the person's settings first and waits for that: `None`
    /// when `given_up` says meanwhile that nobody wants it any more.
    ///
    /// # Errors
    /// When the program cannot be started.
    pub fn start_unless(
        options: &Options,
        target: &Target,
        given_up: impl FnMut() -> bool,
    ) -> Result<Option<Self>, SshError> {
        let folder = Folder::new(&options.temp).map_err(failed)?;
        let script = folder.0.join("askpass");
        let words = askpass(&folder.0, std::process::id())
            .ok_or_else(|| failed("the temporary folder's name is not text"))?;
        let mut file = std::fs::File::options();
        file.write(true).create_new(true).mode(0o700);
        file.open(&script)
            .and_then(|mut file| file.write_all(words.as_bytes()))
            .map_err(failed)?;

        let Some(settings) = settings(options, target, &folder.0, given_up) else {
            return Ok(None);
        };
        let mut command = Command::new(&options.ssh);
        if let Some(config) = &options.config {
            command.arg("-F").arg(config);
        }
        command.arg("-M").arg("-S").arg(folder.socket());
        for option in [
            "ControlPersist=no",
            "BatchMode=no",
            // An unknown key is asked about, or refused where the person's settings say so;
            // never taken by itself.
            if settings.strict {
                "StrictHostKeyChecking=yes"
            } else {
                "StrictHostKeyChecking=ask"
            },
            "ClearAllForwardings=yes",
            "RemoteCommand=none",
            "RequestTTY=no",
            "PermitLocalCommand=no",
            settings.connect_timeout(),
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
        ] {
            command.arg("-o").arg(option);
        }
        command.arg("-T");
        if let Some(port) = target.port {
            command.arg("-p").arg(port.to_string());
        }
        command.arg("--").arg(target.destination()).arg(HOLD);
        command
            .env("SSH_ASKPASS", &script)
            .env("SSH_ASKPASS_REQUIRE", "force")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // An older ssh asks the program only where there is a display.
        if std::env::var_os("DISPLAY").is_none() {
            command.env("DISPLAY", "talia");
        }
        let mut child = command.spawn().map_err(failed)?;
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let (Some(out), Some(err)) = (out, err) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed("it gave no pipes"));
        };
        let (tell, ready) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if line.trim() == READY {
                    let _ = tell.send(());
                }
            }
        });
        let (said, reading) = collect(err);
        Ok(Some(Self {
            link: Some(Link {
                ssh: options.ssh.clone(),
                target: target.clone(),
                folder,
                master: Mutex::new(child),
                patience: options.patience,
                owns: AtomicBool::new(false),
            }),
            ready,
            said,
            reading: Some(reading),
            asked: HashSet::new(),
            waits: false,
            since: Instant::now(),
        }))
    }

    /// Its question waits where nobody can see it yet: the time for an answer starts anew.
    pub fn wait_on(&mut self) {
        self.since = Instant::now();
    }

    /// Without waiting: connected, a question, the end, or nothing new. After `Ready` or
    /// `Failed` it is over.
    pub fn step(&mut self) -> Step {
        let Some(link) = &self.link else {
            return Step::Waiting;
        };
        let ready = self.ready.try_recv();
        if ready.is_ok() {
            return self.link.take().map_or(Step::Waiting, Step::Ready);
        }
        let folder = link.folder.0.clone();
        if let Some(question) = self.question(&folder) {
            self.since = Instant::now();
            self.waits = true;
            return Step::Asks(question);
        }
        let Some(link) = &self.link else {
            return Step::Waiting;
        };
        let ended = !link.alive();
        // The pipe's end without the line: it is ending.
        if ended && matches!(ready, Err(TryRecvError::Disconnected | TryRecvError::Empty)) {
            if let Some(reading) = self.reading.take() {
                let _ = reading.join();
            }
            let said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
            let error = trouble(
                &link.target,
                &String::from_utf8_lossy(&said),
                link.ended_with(),
            );
            drop(said);
            self.link = None;
            return Step::Failed(error);
        }
        if self.since.elapsed() > link.patience {
            // Dropped, ssh is ended and its folder removed.
            self.link = None;
            let words = "SSH waited too long, for an answer or for the other machine. Try \
                         connecting again."
                .to_owned();
            return Step::Failed(match self.waits {
                true => SshError::Unanswered(words),
                false => SshError::Away(words),
            });
        }
        Step::Waiting
    }

    /// A question that was not given out yet.
    fn question(&mut self, folder: &Path) -> Option<Question> {
        for entry in std::fs::read_dir(folder).ok()?.flatten() {
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_prefix("q.")) else {
                continue;
            };
            let Ok(id) = id.parse::<u32>() else {
                continue;
            };
            if self.asked.contains(&id) {
                continue;
            }
            let Ok(words) = std::fs::read(entry.path().join("words")) else {
                continue;
            };
            let prompt = std::fs::read_to_string(entry.path().join("kind")).unwrap_or_default();
            self.asked.insert(id);
            let words = shown(&String::from_utf8_lossy(&words));
            return Some(Question {
                id,
                kind: kind(&prompt, &words),
                words,
            });
        }
        None
    }

    /// Gives `ssh` the answer to a question. It is kept nowhere here.
    ///
    /// # Errors
    /// When the question is over.
    pub fn answer(&mut self, id: u32, answer: &str) -> Result<(), SshError> {
        let over = || SshError::Failed("That question is over. Try connecting again.".to_owned());
        let link = self.link.as_ref().ok_or_else(over)?;
        let pipe = link.folder.0.join(format!("q.{id}/answer"));
        // Both ways, which does not wait for the other end.
        let mut pipe = std::fs::File::options()
            .read(true)
            .write(true)
            .open(pipe)
            .map_err(|_| over())?;
        self.since = Instant::now();
        self.waits = false;
        let line = answer.split(['\n', '\r']).next().unwrap_or("");
        pipe.write_all(format!("{line}\n").as_bytes())
            .map_err(|_| over())
    }
}

/// A signed-in connection. Dropped, it ends, and with it every door through it.
pub struct Link {
    ssh: PathBuf,
    target: Target,
    folder: Folder,
    master: Mutex<Child>,
    patience: Duration,
    /// The server that was found there last is one that this app started.
    owns: AtomicBool,
}

impl Drop for Link {
    fn drop(&mut self) {
        let master = self
            .master
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        let _ = master.kill();
        let _ = master.wait();
    }
}

/// The end of a command there and what it said, or none within `patience`.
fn waited(mut child: Child, patience: Duration) -> Result<std::process::Output, SshError> {
    let out = child.stdout.take().map(collect);
    let err = child.stderr.take().map(collect);
    let started = Instant::now();
    let status = loop {
        match child.try_wait().map_err(failed)? {
            Some(status) => break status,
            None if started.elapsed() > patience => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SshError::Away(
                    "The other machine did not answer in time.".to_owned(),
                ));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let said = |end: Option<Collected>| {
        end.map(|(kept, reading)| {
            // Something started there may hold the pipe: not waited for past the limit.
            while !reading.is_finished() && started.elapsed() <= patience {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::mem::take(&mut *kept.lock().unwrap_or_else(PoisonError::into_inner))
        })
        .unwrap_or_default()
    };
    Ok(std::process::Output {
        status,
        stdout: said(out),
        stderr: said(err),
    })
}

/// The id of an update and the release it goes to, as words of a command: no others get there. The
/// release is from the list of releases, so not of this app.
fn update_words(id: &str, goal: &str) -> Result<String, SshError> {
    let is_word = |text: &str| {
        let good = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-';
        text.starts_with(|c: char| c.is_ascii_alphanumeric())
            && text.len() <= 64
            && text.bytes().all(good)
    };
    if !is_word(id) || !is_word(goal) {
        return Err(SshError::Refused("That is no release of talia.".to_owned()));
    }
    Ok(format!("{id} {goal}"))
}

/// An `ssh` over a connection that is there. It reads no settings and cannot make one of its own.
fn over(ssh: &Path, socket: &Path) -> Command {
    let mut command = Command::new(ssh);
    command.args(["-F", "none", "-S"]).arg(socket);
    for option in ["BatchMode=yes", "ProxyCommand=false"] {
        command.arg("-o").arg(option);
    }
    command.arg("-T");
    command
}

impl Link {
    #[must_use]
    pub fn target(&self) -> &Target {
        &self.target
    }

    /// Whether the connection is still there.
    #[must_use]
    pub fn alive(&self) -> bool {
        let mut master = self.master.lock().unwrap_or_else(PoisonError::into_inner);
        matches!(master.try_wait(), Ok(None))
    }

    /// The code `ssh` ended with. None while it runs, or when a signal ended it.
    fn ended_with(&self) -> Option<i32> {
        let mut master = self.master.lock().unwrap_or_else(PoisonError::into_inner);
        master.try_wait().ok().flatten()?.code()
    }

    /// Whether the server that [`Link::server`] found last is one that this app started.
    #[must_use]
    pub fn owns(&self) -> bool {
        self.owns.load(Ordering::Relaxed)
    }

    /// Runs the script there. `launcher` and `mode` are words of this app's: nothing from the
    /// other side is ever part of a command.
    fn run(&self, launcher: &str, mode: &str) -> Result<String, SshError> {
        if launcher.is_empty() || !launcher.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(SshError::Failed("This app has no name yet.".to_owned()));
        }
        // `mode` has the parts of an update, which are checked before ([`update_words`]).
        // Through the shell the person signs in with, where `talia` may be on the path only.
        let args = format!("{launcher} {mode}");
        let command = format!(
            "sh -c 'case \"${{SHELL##*/}}\" in bash|zsh|ksh|fish|nu) exec \"$SHELL\" -l -c \
             \"exec sh -s -- {args}\" ;; *) exec sh -l -s -- {args} ;; esac'"
        );
        let mut child = over(&self.ssh, &self.folder.socket())
            .arg("--")
            .arg(self.target.destination())
            .arg(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        if let Some(mut input) = child.stdin.take() {
            // A shell that ended early says why below.
            let _ = input.write_all(SCRIPT.as_bytes());
        }
        let output = waited(child, self.patience)?;
        let printed = String::from_utf8_lossy(&output.stdout).into_owned();
        if printed.lines().any(|line| line == "talia-missing") {
            return Err(SshError::NoProgram(self.target.destination()));
        }
        if !output.status.success() {
            let words = or_silent(shown(&String::from_utf8_lossy(&output.stderr)));
            // The connection under it has gone: it signs in to nothing itself.
            return Err(match output.status.code() == Some(255) || !self.alive() {
                true => SshError::Away(words),
                false => SshError::Failed(words),
            });
        }
        Ok(printed)
    }

    /// The port of the server there, which is started when none runs. `fresh`: the one on
    /// record did not answer.
    ///
    /// # Errors
    /// When talia is not installed there or its server does not start.
    pub fn server(&self, launcher: &str, fresh: bool) -> Result<u16, SshError> {
        let printed = self.run(launcher, if fresh { "fresh" } else { "keep" })?;
        self.port_in(&printed)
    }

    /// What became of the server there, which is not reached any more. One that this app started and
    /// that surely crashed is started again.
    ///
    /// # Errors
    /// When the other side cannot be asked, or its server does not start.
    pub fn revive(&self, launcher: &str) -> Result<Revived, SshError> {
        let printed = self.run(launcher, "revive")?;
        let says = |word: &str| printed.lines().any(|line| line == word);
        if says("talia-was-stopped") {
            return Ok(Revived::Stopped);
        }
        if says("talia-not-own") {
            return Ok(Revived::NotOwn);
        }
        if says("talia-unsure") {
            return Ok(Revived::Unsure);
        }
        let port = self.port_in(&printed)?;
        if !says("talia-started") {
            return Ok(Revived::Runs(port));
        }
        let before = printed
            .lines()
            .filter_map(|line| line.strip_prefix("talia-before "));
        let before = shown(&crate::first_run::shown_lines(before).join("\n"));
        Ok(Revived::Started { port, before })
    }

    /// The port in what the script said.
    fn port_in(&self, printed: &str) -> Result<u16, SshError> {
        let says = |word: &str| printed.lines().any(|line| line == word);
        if says("talia-updating") {
            return Err(SshError::Updating(self.target.destination()));
        }
        self.owns.store(says("talia-own"), Ordering::Relaxed);
        let port = printed
            .lines()
            .find_map(|line| line.strip_prefix("talia-port "))
            .and_then(|port| port.trim().parse::<u16>().ok())
            .filter(|port| *port > 0);
        port.ok_or_else(|| {
            let log = printed
                .lines()
                .filter_map(|line| line.strip_prefix("talia-log "));
            let log = crate::first_run::shown_lines(log).join("\n");
            SshError::Failed(shown(&format!(
                "talia's server did not start on {}.\n{log}",
                self.target.destination()
            )))
        })
    }

    /// A new pairing code of the server there. It works once and is a secret.
    ///
    /// # Errors
    /// When the server there makes none.
    pub fn code(&self, launcher: &str) -> Result<String, SshError> {
        let printed = self.run(launcher, "pair")?;
        let code = printed
            .lines()
            .find_map(|line| line.strip_prefix("talia-code "))
            .map(str::trim)
            .filter(|code| !code.is_empty() && code.bytes().all(|byte| byte.is_ascii_graphic()));
        code.map(str::to_owned).ok_or_else(|| {
            SshError::Failed(format!(
                "talia on {} gave no pairing code.",
                self.target.destination()
            ))
        })
    }

    /// Has the machine bring the server that this app started there to the release `goal`, or to
    /// a newer one, by its own `talia update`. It goes on there without this connection, and
    /// [`Link::look`] says how it is. Asked again with the same `id`, it begins nothing new.
    ///
    /// # Errors
    /// [`SshError::Refused`] when it is not done there. After any other it is not known whether
    /// the machine has heard it.
    pub fn update(&self, launcher: &str, id: &str, goal: &str) -> Result<(), SshError> {
        let printed = self.run(launcher, &format!("update {}", update_words(id, goal)?))?;
        let why = { printed.lines() }.find_map(|line| line.strip_prefix("talia-cannot "));
        if let Some(why) = why {
            return Err(SshError::Refused(shown(why)));
        }
        if printed.lines().any(|line| line == "talia-updating") {
            return Ok(());
        }
        Err(SshError::Failed(format!(
            "{} gave no answer to the update.",
            self.target.destination()
        )))
    }

    /// How the update is that was asked for with this `id`.
    ///
    /// # Errors
    /// When the other side cannot be asked.
    pub fn look(&self, launcher: &str, id: &str, goal: &str) -> Result<Updating, SshError> {
        let printed = self.run(launcher, &format!("look {}", update_words(id, goal)?))?;
        let failed = || {
            let said = { printed.lines() }.filter_map(|line| line.strip_prefix("talia-log "));
            Updating::Failed(shown(&crate::first_run::shown_lines(said).join("\n")))
        };
        let how = printed.lines().find_map(|line| match line {
            "talia-updating" => Some(Updating::Runs),
            "talia-update done" => Some(Updating::Done),
            "talia-update lost" => Some(Updating::Lost),
            "talia-update failed" => Some(failed()),
            _ => None,
        });
        how.ok_or_else(|| {
            SshError::Failed(format!(
                "{} does not say how the update is.",
                self.target.destination()
            ))
        })
    }

    /// Stops the server there, when this app started it.
    ///
    /// # Errors
    /// When the other side cannot be told.
    pub fn stop_server(&self, launcher: &str) -> Result<(), SshError> {
        let printed = self.run(launcher, "stop")?;
        if printed.lines().any(|line| line == "talia-left") {
            return Err(SshError::Failed(
                "It could not be told there that the process on record is talia's server, so it \
                 was left running."
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// Starts the server there when none runs, and asks it through a door who it is. Its port
    /// there, and that. Waits: not for the window's thread.
    ///
    /// # Errors
    /// When it does not start or does not answer through the door.
    pub fn reach(&self, launcher: &str) -> Result<(u16, Environment), SshError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(failed)?;
        let try_it = |fresh| {
            let port = self.server(launcher, fresh)?;
            let door = self.door(port)?;
            let answered = runtime.block_on(crate::http::environment(&door.origin()));
            answered
                .map(|environment| (port, environment))
                .map_err(|error| match error {
                    HttpError::Unreachable(..) | HttpError::Silent => {
                        SshError::Away(error.to_string())
                    }
                    _ => SshError::Failed(error.to_string()),
                })
        };
        // A server on record that does not answer is none: one is started.
        match try_it(false) {
            Err(SshError::Failed(_) | SshError::Away(_)) if self.alive() => try_it(true),
            other => other,
        }
    }

    /// A new door of this computer that leads to `port` there.
    ///
    /// # Errors
    /// When no port can be listened on.
    pub fn door(&self, port: u16) -> Result<Door, SshError> {
        let door = Door::open()?;
        self.lead(&door, port);
        Ok(door)
    }

    /// Makes a door that is open lead here, so that its address stays over a new connection.
    pub fn lead(&self, door: &Door, port: u16) {
        let way = Way {
            ssh: self.ssh.clone(),
            socket: self.folder.socket(),
            destination: self.target.destination(),
            port,
        };
        *door.way.lock().unwrap_or_else(PoisonError::into_inner) = Some(way);
    }
}

/// Whether nothing at all comes back through the door at `origin` for so long. An `ssh` that still
/// reaches the machine closes at once where no server listens there, which is an answer, too. Waits:
/// not for the window's thread.
#[must_use]
pub fn is_silent(origin: &str, patience: Duration) -> bool {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    // Not known: it stays.
    let Ok(runtime) = runtime else {
        return false;
    };
    runtime.block_on(async {
        let asked = tokio::time::timeout(patience, crate::http::environment(origin)).await;
        matches!(asked, Err(_) | Ok(Err(HttpError::Silent)))
    })
}

/// Where a door leads.
struct Way {
    ssh: PathBuf,
    socket: PathBuf,
    destination: String,
    port: u16,
}

impl Way {
    /// ssh reads and writes the connection itself. When the connection to the machine has ended,
    /// this cannot make one and ends at once.
    fn take(&self, connection: TcpStream) -> Option<Child> {
        let other = connection.try_clone().ok()?;
        over(&self.ssh, &self.socket)
            .arg("-W")
            .arg(format!("127.0.0.1:{}", self.port))
            .arg("--")
            .arg(&self.destination)
            .stdin(Stdio::from(OwnedFd::from(connection)))
            .stdout(Stdio::from(OwnedFd::from(other)))
            .stderr(Stdio::null())
            .spawn()
            .ok()
    }
}

/// A listener on `127.0.0.1` that leads to the other machine, while it leads anywhere: else a
/// connection is closed at once. Dropped, it is shut.
pub struct Door {
    address: SocketAddr,
    way: Arc<Mutex<Option<Way>>>,
    closed: Arc<AtomicBool>,
    serving: Option<JoinHandle<()>>,
}

impl Door {
    /// A door that leads nowhere yet.
    ///
    /// # Errors
    /// When no port can be listened on.
    pub fn open() -> Result<Self, SshError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(failed)?;
        let address = listener.local_addr().map_err(failed)?;
        let way: Arc<Mutex<Option<Way>>> = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (leads, stop) = (Arc::clone(&way), Arc::clone(&closed));
        let serving = std::thread::spawn(move || {
            let mut open: Vec<Child> = Vec::new();
            for connection in listener.incoming() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                open.retain_mut(|child| matches!(child.try_wait(), Ok(None)));
                let Ok(connection) = connection else {
                    continue;
                };
                let leads = leads.lock().unwrap_or_else(PoisonError::into_inner);
                open.extend(leads.as_ref().and_then(|way| way.take(connection)));
            }
            for mut child in open {
                let _ = child.kill();
                let _ = child.wait();
            }
        });
        Ok(Self {
            address,
            way,
            closed,
            serving: Some(serving),
        })
    }

    #[must_use]
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The port there that it leads to.
    #[must_use]
    pub fn leads_to(&self) -> Option<u16> {
        let way = self.way.lock().unwrap_or_else(PoisonError::into_inner);
        way.as_ref().map(|way| way.port)
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        // Wakes the wait for the next connection.
        if TcpStream::connect(self.address).is_ok()
            && let Some(serving) = self.serving.take()
        {
            let _ = serving.join();
        }
    }
}
