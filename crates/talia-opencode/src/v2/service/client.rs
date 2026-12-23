//! The registered background service, as `@opencode/client` finds, stops and
//! starts it (`service.ts`, `service-probe.ts`, `service-contender.ts` of the
//! release upstream pins). With `process.rs` and `ledger.rs` this is all of
//! talia that signals an OpenCode process: the one the registration names, and
//! never its group.

use std::collections::VecDeque;
use std::io;
use std::os::unix::process::ExitStatusExt as _;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::AUTHORIZATION;
use hyper::{Method, Request};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use serde_json::Value;
use talia_prims::{Clock, UuidSource, timeout};
use tokio::io::AsyncReadExt as _;
use tokio::process::{Child, Command};
use tokio::sync::watch;

use super::handoff;
use crate::client::Http;
use crate::process::Env;

/// `defaultEnsureTiming`
const POLL: Duration = Duration::from_millis(25);
pub(super) const REQUEST: Duration = Duration::from_secs(2);
const SPAWN_DELAY: Duration = Duration::from_secs(5);
const MAX_SPAWN_DELAY: Duration = Duration::from_secs(30);
const START: Duration = Duration::from_secs(120);
const STOP_POLL: Duration = Duration::from_millis(50);
const STOP_POLLS: usize = 100;
/// `stderrLimit`
const KEPT_ERRORS: usize = 8 * 1024;

/// The registration file of a service.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Info {
    pub id: Option<String>,
    pub version: Option<String>,
    pub url: String,
    pub pid: i64,
    pub password: Option<String>,
}

impl Info {
    fn parse(value: &Value) -> Option<Self> {
        let text = |name: &str| match value.get(name) {
            None => Some(None),
            Some(found) => found.as_str().map(|text| Some(text.to_owned())),
        };
        let pid = value["pid"].as_f64().filter(|pid| pid.fract() == 0.0)?;
        // What no system gives a process is none.
        #[allow(clippy::cast_possible_truncation)]
        let pid = (pid > 0.0 && pid <= f64::from(i32::MAX)).then_some(pid as i64)?;
        Some(Self {
            id: text("id")?,
            version: text("version")?,
            url: value["url"].as_str()?.to_owned(),
            pid,
            password: text("password")?,
        })
    }

    pub fn authorization(&self) -> Option<String> {
        let password = self.password.as_ref()?;
        let pair = STANDARD.encode(format!("opencode:{password}"));
        Some(format!("Basic {pair}"))
    }

    fn process(&self) -> Option<Pid> {
        i32::try_from(self.pid).ok().and_then(Pid::from_raw)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Failed,
    Waiting,
}

/// A service that answered as the one registered.
struct Answered {
    info: Info,
    version: Option<String>,
    state: State,
    compatible: bool,
}

#[derive(Default)]
struct Probe {
    info: Option<Info>,
    service: Option<Answered>,
    timed_out: bool,
}

pub(super) struct Service {
    /// The registration file.
    pub file: PathBuf,
    pub http: Http,
    pub clock: Arc<dyn Clock>,
    pub uuids: Arc<dyn UuidSource>,
}

impl Service {
    async fn read(&self) -> Option<Info> {
        let text = tokio::fs::read(&self.file).await.ok()?;
        Info::parse(&serde_json::from_slice(&text).ok()?)
    }

    /// `probeResult`
    async fn probe(&self, info: Info) -> Probe {
        let url = url::Url::parse(&info.url).and_then(|url| url.join("/api/info"));
        let mut request = Request::builder().method(Method::GET);
        if let Some(authorization) = info.authorization() {
            request = request.header(AUTHORIZATION, authorization);
        }
        let request = url.ok().and_then(|url| {
            let request = request.uri(url.as_str());
            request.body(Full::new(Bytes::new())).ok()
        });
        let answer = match request {
            Some(request) => timeout(&*self.clock, REQUEST, self.http.fetch(request)).await,
            None => Some(None),
        };
        let mut probe = Probe {
            timed_out: answer.is_none(),
            info: Some(info.clone()),
            service: None,
        };
        let Some(Some((status, _, body))) = answer else {
            return probe;
        };
        if status == 404 {
            probe.service = Some(Answered {
                version: info.version.clone(),
                info,
                state: State::Ready,
                compatible: false,
            });
            return probe;
        }
        let Ok(body) = serde_json::from_slice::<Value>(&body) else {
            return probe;
        };
        let (Some(version), Some(pid)) = (body["version"].as_str(), body["pid"].as_f64()) else {
            return probe;
        };
        #[allow(clippy::cast_precision_loss)]
        let same_process = pid == info.pid as f64;
        if !same_process || info.version.as_deref().is_some_and(|it| it != version) {
            return probe;
        }
        probe.service = Some(Answered {
            version: Some(version.to_owned()),
            info,
            state: match status {
                200..300 => State::Ready,
                500 => State::Failed,
                _ => State::Waiting,
            },
            compatible: true,
        });
        probe
    }

    async fn registered(&self) -> Probe {
        match self.read().await {
            Some(info) => self.probe(info).await,
            None => Probe::default(),
        }
    }

    /// The URL of the registered service that is ready, and of `version` when
    /// one is given.
    pub async fn discover(&self, version: Option<&str>) -> Option<String> {
        let found = self.registered().await.service?;
        if found.state != State::Ready || !found.compatible {
            return None;
        }
        if version.is_some_and(|version| found.version.as_deref() != Some(version)) {
            return None;
        }
        Some(found.info.url)
    }

    /// `stop({ pty: "handoff" })`
    pub async fn stop(&self) -> Result<(), String> {
        let info = self.read().await;
        let prepared = match &info {
            Some(info) => handoff::prepare(self, info).await,
            None => handoff::clear(&self.file).await,
        };
        if let Err(error) = prepared {
            tracing::warn!(%error, "Failed to prepare persistent terminals for replacement");
        }
        match info {
            Some(info) => self.terminate(&info).await,
            None => Ok(()),
        }
    }

    /// Ends the process `info` names, if the registration still names it.
    async fn terminate(&self, info: &Info) -> Result<(), String> {
        let same = |other: &Info| {
            (&other.id, &other.version, &other.url, other.pid)
                == (&info.id, &info.version, &info.url, info.pid)
        };
        if !self.read().await.is_some_and(|current| same(&current)) {
            return Ok(());
        }
        let Some(process) = info.process() else {
            return Ok(());
        };
        let _ = kill_process(process, Signal::TERM);
        if !self.gone(process).await {
            let _ = kill_process(process, Signal::KILL);
            if !self.gone(process).await {
                return Err(format!("Server process {} is still running", info.pid));
            }
        }
        if self.read().await.is_some_and(|latest| same(&latest)) {
            let _ = tokio::fs::remove_file(&self.file).await;
        }
        Ok(())
    }

    /// Looks for a while for the end of the process. One that may not be asked
    /// after is another user's, and counts as gone.
    async fn gone(&self, process: Pid) -> bool {
        for _ in 0..STOP_POLLS {
            if test_kill_process(process).is_err() {
                return true;
            }
            self.clock.sleep(STOP_POLL).await;
        }
        test_kill_process(process).is_err()
    }

    /// `ensure`, without a version: whatever registers and is ready serves.
    pub async fn ensure(&self, command: &[String], env: &Env) -> Result<(), String> {
        let mut pool = Pool::new(SPAWN_DELAY);
        let ensured = self.ensured(command, env, &mut pool);
        let ensured = timeout(&*self.clock, START, ensured).await;
        pool.release();
        ensured.unwrap_or_else(|| {
            Err(pool
                .failure
                .take()
                .unwrap_or_else(|| "Timed out waiting for the background service to start".into()))
        })
    }

    async fn ensured(&self, command: &[String], env: &Env, pool: &mut Pool) -> Result<(), String> {
        let mut timeouts: Option<(Info, usize)> = None;
        loop {
            let found = self.registered().await;
            match &found.info {
                Some(info) if found.timed_out => {
                    let count = timeouts
                        .as_ref()
                        .filter(|(before, _)| before == info)
                        .map_or(1, |(_, count)| count + 1);
                    timeouts = Some((info.clone(), count));
                    if count >= 3 {
                        tracing::warn!(
                            "Background service is unresponsive; recovery cannot preserve persistent terminals"
                        );
                        handoff::clear(&self.file).await?;
                        self.terminate(info).await?;
                        pool.evict(info.pid);
                        pool.recruit_now();
                        timeouts = None;
                    }
                }
                _ => timeouts = None,
            }
            if let Some(service) = found.service {
                pool.answered();
                if !service.compatible {
                    return Err("Background service uses an incompatible health protocol. Update this client or explicitly restart the service.".into());
                }
                match service.state {
                    State::Ready => return handoff::complete(&self.file, &service.info).await,
                    State::Failed => return Err("Background service failed to start".into()),
                    State::Waiting => {}
                }
            } else {
                if let Some(failed) = pool.reap() {
                    return Err(failed);
                }
                let now = self.clock.monotonic();
                if pool.should_recruit(found.info.is_some(), now) {
                    let env = handoff::environment(self, env).await;
                    pool.add(spawn(command, &env)?, now);
                }
            }
            self.clock.sleep(POLL).await;
        }
    }
}

/// A service that was started and may or may not become the registered one.
struct Contender {
    pid: i64,
    /// `Some` once it has exited.
    exit: watch::Receiver<Option<ExitStatus>>,
    /// Whether all it printed has been read.
    closed: watch::Receiver<bool>,
    /// The end of what it printed to stderr; none once nobody will ask.
    errors: Arc<Mutex<Option<VecDeque<u8>>>>,
}

impl Contender {
    fn finished(&self) -> bool {
        self.exit.borrow().is_some() && *self.closed.borrow()
    }

    fn failure(&self) -> Option<String> {
        let status = (*self.exit.borrow())?;
        let how = match (status.code(), status.signal()) {
            (Some(0), _) => return None,
            (Some(code), _) => format!("Server process exited with code {code}"),
            (None, signal) => format!(
                "Server process terminated by signal {}",
                signal.unwrap_or_default()
            ),
        };
        let errors = self.errors.lock().unwrap_or_else(PoisonError::into_inner);
        let errors = errors.iter().flatten().copied().collect::<Vec<_>>();
        let errors = String::from_utf8_lossy(&errors);
        match errors.trim() {
            "" => Some(how),
            errors => Some(format!("{how}\n{errors}")),
        }
    }

    /// Goes on reading what it prints, so that it can go on printing.
    fn release(&self) {
        *self.errors.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

/// Starts the service apart from this process: in a group of its own, and not
/// killed with what started it.
fn spawn(command: &[String], env: &Env) -> Result<Contender, String> {
    let (program, args) = command.split_first().ok_or("Missing service command")?;
    let child: io::Result<Child> = Command::new(program)
        .args(args)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = child.map_err(|error| format!("Failed to start server: {error}"))?;
    talia_prims::descriptors::give_back(child.id());
    let errors = Arc::new(Mutex::new(Some(VecDeque::new())));
    let (closing, closed) = watch::channel(false);
    let pipe = child.stderr.take();
    let kept = Arc::clone(&errors);
    tokio::spawn(async move {
        if let Some(mut pipe) = pipe {
            let mut buffer = [0_u8; 4096];
            while let Ok(read @ 1..) = pipe.read(&mut buffer).await {
                let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(kept) = kept.as_mut() {
                    kept.extend(&buffer[..read]);
                    let over = kept.len().saturating_sub(KEPT_ERRORS);
                    kept.drain(..over);
                }
            }
        }
        let _ = closing.send(true);
    });
    let pid = child.id().map_or(0, i64::from);
    let (exiting, exit) = watch::channel(None);
    // Reaped here, or its end would not be seen when it is stopped later.
    tokio::spawn(async move {
        let _ = exiting.send(child.wait().await.ok());
    });
    Ok(Contender {
        pid,
        exit,
        closed,
        errors,
    })
}

/// When the next start is due.
#[derive(Clone, Copy)]
enum Last {
    Never,
    At(Duration),
    Now,
}

/// `contenderPool`
struct Pool {
    contenders: Vec<Contender>,
    failure: Option<String>,
    first_delay: Duration,
    delay: Duration,
    last: Last,
}

impl Pool {
    fn new(delay: Duration) -> Self {
        Self {
            contenders: Vec::new(),
            failure: None,
            first_delay: delay,
            delay,
            last: Last::Never,
        }
    }

    fn answered(&mut self) {
        self.delay = self.first_delay;
    }

    fn evict(&mut self, pid: i64) {
        self.contenders.retain(|it| {
            let out = it.pid == pid || it.finished();
            if out {
                it.release();
            }
            !out
        });
        self.failure = None;
        self.last = Last::Never;
    }

    fn recruit_now(&mut self) {
        self.last = Last::Now;
    }

    fn reap(&mut self) -> Option<String> {
        let mut clean = false;
        for it in self.contenders.iter().filter(|it| it.finished()) {
            if self.failure.is_none() {
                self.failure = it.failure();
            }
            clean |= it.exit.borrow().is_some_and(|status| status.success());
        }
        if clean {
            self.delay = (self.delay * 2).min(MAX_SPAWN_DELAY);
        }
        self.contenders.retain(|it| !it.finished());
        self.failure.clone().filter(|_| self.contenders.is_empty())
    }

    fn should_recruit(&mut self, registered: bool, now: Duration) -> bool {
        if registered && matches!(self.last, Last::Never) {
            self.last = Last::At(now);
        }
        let due = match self.last {
            Last::Never | Last::Now => true,
            Last::At(at) => now.saturating_sub(at) >= self.delay,
        };
        self.failure.is_none() && self.contenders.len() < 2 && due
    }

    fn add(&mut self, contender: Contender, now: Duration) {
        self.contenders.push(contender);
        self.last = Last::At(now);
    }

    fn release(&self) {
        for it in &self.contenders {
            it.release();
        }
    }
}
