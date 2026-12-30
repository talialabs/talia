//! `cloudflared` as a child of talia (`cloud/ManagedEndpointRuntime.ts`):
//! started, watched, started again with growing pauses, and ended with talia;
//! one that a killed talia left behind is ended by the next.
//!
//! What it may reach is one host name that leads to this talia on 127.0.0.1,
//! and nothing else. That is the configuration talia writes at each start;
//! neither the user's `~/.cloudflared` nor a `TUNNEL_` variable is read. A
//! tunnel whose settings live at Cloudflare is given those once it connects.
//! They are looked at whenever they come and every half minute: if they lead
//! to anything but this talia, the program is killed and not started again,
//! for they could name any service of this machine.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use serde::Deserialize;
use talia_install::download::{Failed, Http};
use talia_opencode::ledger::Ledger;
use talia_prims::{Clock, timeout};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use crate::HostName;
use crate::files::FOLDER;
use crate::relay_client::{Found, InstallError, RelayClient, Status, Variables};
use crate::setting::{Setting, read_token};

const STABLE_UPTIME: Duration = Duration::from_secs(30);
const PAUSE_FIRST: Duration = Duration::from_secs(1);
const PAUSE_MOST: Duration = Duration::from_secs(60);
const REGISTRATION: Duration = Duration::from_secs(3 * 60);
const READINESS: Duration = Duration::from_secs(30);
const METRICS_TIMEOUT: Duration = Duration::from_secs(5);
const NOT_READY_CHECKS: u32 = 6;
const NOT_READY_CHECKS_MOST: u32 = 60;
/// A stuck connector can ignore `SIGTERM` for minutes. Longer than its
/// `--grace-period`, and short enough for a server that stops.
const KILL_AFTER: Duration = Duration::from_secs(3);
/// How long a server that stops waits for the end of the program: longer than
/// both signals take.
pub(crate) const GIVES_UP: Duration = Duration::from_secs(15);
const GROUP_POLL: Duration = Duration::from_millis(10);
/// How long Cloudflare's own settings may take to come after a connection. A
/// tunnel that has none there keeps talia's.
const SETTLES: Duration = Duration::from_secs(5);
const INSTALL_RETRY: Duration = Duration::from_secs(10 * 60);
/// How soon a corrected token file is noticed.
const TOKEN_RETRY: Duration = Duration::from_secs(30);
/// A new tunnel's token can be refused while Cloudflare makes it known.
const REFUSALS_BEFORE_WORD: u32 = 4;
const QUIC_STARTS_BEFORE_HTTP2: u32 = 3;
const QUIC_STALLS_BEFORE_HTTP2: usize = 30;
const QUIC_STALL_WINDOW: Duration = Duration::from_secs(5 * 60);

/// What the user may say about the way to Cloudflare. None of these names what
/// is served.
const TRANSPORT: &str = "TUNNEL_TRANSPORT_PROTOCOL";
const POST_QUANTUM: &str = "TUNNEL_POST_QUANTUM";
const HANDED_ON: &[&str] = &[
    TRANSPORT,
    "TUNNEL_EDGE_IP_VERSION",
    "TUNNEL_REGION",
    "PATH",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "TZ",
];

macro_rules! pattern {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<regex::Regex> =
            LazyLock::new(|| regex::Regex::new($pattern).expect("the pattern is a constant"));
    };
}
pattern!(
    METRICS,
    r"\bStarting metrics server on (127\.0\.0\.1:\d+)/metrics\b"
);
pattern!(REGISTERED, r"(?i)\bRegistered tunnel connection\b");
pattern!(UNREGISTERED, r"\bINF\b.*\bUnregistered tunnel connection\b");
pattern!(PROTOCOL, r"\bprotocol=(\w+)");
pattern!(WARNING, r"\b(?:ERR|WRN|FTL|PNC)\b");
pattern!(
    // A browser that closed its request; the tunnel is fine.
    ABRUPT,
    r#"\bERR\s+(?:Request failed\s+)?error="Incoming request ended abruptly: context canceled"(?:\s|$)"#
);
pattern!(REFUSED, r"(?i)\bRegister tunnel error from server side\b");
pattern!(
    REFUSAL,
    r#"(?i)error="(?:Unauthorized:[^"]*|Failed to get tunnel|Tunnel not found|Record for tunnel not found|Invalid tunnel secret)""#
);
// With post-quantum on, which talia asks for, cloudflared first asks Cloudflare
// over https, and tries a no there again without ever registering
// (`bootstrap/client.go` of its source).
pattern!(
    REFUSED_EARLY,
    r#"(?i)\bBootstrap request failed\b.*\berror="/v1/bootstrap returned HTTP 401""#
);
pattern!(
    QUIC_STALL,
    r"\btimeout: (?:no recent network activity|handshake did not complete in time)\b"
);

/// What a line of the program means.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Line {
    /// Where it tells about itself.
    Metrics(String),
    Registered {
        quic: bool,
    },
    Unregistered,
    /// Cloudflare sent settings of its own.
    Reconfigured,
    /// The token is not, or no longer, one of a tunnel.
    Refused,
    QuicStall,
    /// The first connection over QUIC did not come about; the program ends.
    QuicStart,
    Warning,
    Other,
}

fn read(line: &str) -> Line {
    if REGISTERED.is_match(line) {
        let protocol = PROTOCOL.captures(line);
        let quic = protocol.is_some_and(|found| &found[1] == "quic");
        return Line::Registered { quic };
    }
    if line.contains("Updated to new configuration") {
        return Line::Reconfigured;
    }
    if ABRUPT.is_match(line) {
        return Line::Other;
    }
    if WARNING.is_match(line) {
        let broken = ["context deadline exceeded", "rpc: connection closed"];
        return if QUIC_STALL.is_match(line) {
            Line::QuicStall
        } else if line.contains("initial tunnel connection failed")
            && broken.iter().any(|why| line.contains(why))
        {
            Line::QuicStart
        } else if REFUSED_EARLY.is_match(line) || (REFUSED.is_match(line) && REFUSAL.is_match(line))
        {
            Line::Refused
        } else {
            Line::Warning
        };
    }
    if UNREGISTERED.is_match(line) {
        return Line::Unregistered;
    }
    match METRICS.captures(line) {
        Some(found) => Line::Metrics(found[1].to_owned()),
        None => Line::Other,
    }
}

const NO_CONNECTION: &str = "cloudflared has no connection to Cloudflare, and talia goes \
    on trying. Is this machine online, and may it reach port 7844 (UDP or TCP) there? talia's log \
    has what cloudflared says.";
const REFUSED_TOKEN: &str = "Cloudflare does not accept the run token: the tunnel was deleted \
    there, or its token was replaced. Run `talia tunnel remove`, then `talia tunnel setup` with \
    the token that Cloudflare shows now.";

/// Why there is no tunnel, in words for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Token(String),
    Program(String),
    /// Its settings at Cloudflare lead to something that is not this talia.
    Elsewhere(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Token(why) | Self::Program(why) => to.write_str(why),
            Self::Elsewhere(where_to) => write!(
                to,
                "Its settings at Cloudflare lead {where_to}. talia ended it, as it may only lead \
                 to this talia. Correct them there, then run `talia tunnel remove` and \
                 `talia tunnel setup`, or restart talia."
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Starting,
    /// The program was started, and has not reached Cloudflare or lost it.
    NoConnection,
    /// Connected, but Cloudflare names nothing yet that the address leads to.
    Unrouted,
    Connected,
    Failed(Failure),
}

impl State {
    /// Why there is no tunnel, or not yet, when that is known.
    #[must_use]
    pub fn why(&self) -> Option<String> {
        match self {
            Self::Starting | Self::Unrouted | Self::Connected => None,
            Self::NoConnection => Some(NO_CONNECTION.to_owned()),
            Self::Failed(failure) => Some(failure.to_string()),
        }
    }
}

/// What is known of the `cloudflared` that runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub pid: u32,
    /// How many connections to Cloudflare it has.
    pub connections: u32,
    /// Whether it has had one.
    pub connected: bool,
    /// Of the last one: `quic` or `http2`.
    pub protocol: Option<&'static str>,
}

/// `/ready` of the program.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ready {
    ready_connections: u32,
}

/// `/config` of the program: what it hands requests to.
#[derive(Deserialize)]
struct Reported {
    config: ReportedConfig,
}

#[derive(Deserialize)]
struct ReportedConfig {
    ingress: Option<Vec<Rule>>,
}

#[derive(Deserialize)]
struct Rule {
    #[serde(default)]
    hostname: Option<String>,
    #[serde(default)]
    service: Option<String>,
    #[serde(default, rename = "originRequest")]
    request: RequestSettings,
}

/// `originRequest`, as far as it can change where a request goes or what it is
/// for.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RequestSettings {
    http_host_header: Option<String>,
    bastion_mode: Option<bool>,
    proxy_type: Option<String>,
}

impl RequestSettings {
    fn is_plain(&self) -> bool {
        let empty = |text: &Option<String>| text.as_deref().unwrap_or_default().is_empty();
        empty(&self.http_host_header)
            && empty(&self.proxy_type)
            && !self.bastion_mode.unwrap_or_default()
    }
}

/// Where the rules of the program lead.
#[derive(Debug, PartialEq, Eq)]
enum Leads {
    Here,
    Nowhere,
    /// In words, such as `a.example.org to ssh://127.0.0.1:22`.
    Elsewhere(String),
}

/// The start of a service that answers by itself, with a status.
const NOTHING: &str = "http_status:";

/// Where requests may go: to this talia.
struct Ingress {
    host: HostName,
    service: String,
}

impl Ingress {
    fn configuration(&self) -> String {
        format!(
            "# Written by talia whenever it starts cloudflared.\n\
             ingress:\n  - hostname: \"{}\"\n    service: {}\n  - service: {NOTHING}404\n",
            self.host, self.service
        )
    }

    /// Every rule has to lead here, or nowhere.
    fn leads(&self, reported: &Reported) -> Leads {
        let mut leads = Leads::Nowhere;
        for rule in reported.config.ingress.as_deref().unwrap_or_default() {
            let host = rule.hostname.as_deref().unwrap_or_default();
            let service = rule.service.as_deref().unwrap_or_default();
            if service.starts_with(NOTHING) && rule.request.is_plain() {
                continue;
            }
            let ours = host.eq_ignore_ascii_case(self.host.as_str())
                && service.trim_end_matches('/') == self.service
                && rule.request.is_plain();
            if !ours {
                let host = if host.is_empty() { "every name" } else { host };
                return Leads::Elsewhere(format!(
                    "{host} to {service}, not {} to {}",
                    self.host, self.service
                ));
            }
            leads = Leads::Here;
        }
        leads
    }
}

/// Carried from one start of the program to the next.
#[derive(Default)]
struct Life {
    http2: bool,
    quic_starts: u32,
    quic_stalls: Vec<Duration>,
    refusals: u32,
    /// It was tried since there was a connection, and none came.
    in_vain: bool,
    not_ready_checks: Option<u32>,
}

/// How one run of the program ended.
enum Ended {
    Stopped,
    Elsewhere(String),
    /// By itself, or because it had to start anew.
    Exited {
        registered: bool,
    },
}

/// What the watching of a run decides.
enum Verdict {
    GoOn,
    Restart(&'static str),
    Elsewhere(String),
}

struct Run<'a> {
    ingress: &'a Ingress,
    metrics: Option<String>,
    registered: bool,
    /// Its rules are those it stays with: Cloudflare's own came, or none did.
    settled: bool,
    http2: bool,
    not_ready: u32,
}

impl Run<'_> {
    /// It is connected, and Cloudflare's settings may still come.
    fn settles(&self) -> bool {
        self.registered && !self.settled
    }
}

pub struct Connector {
    setting: Setting,
    ingress: Ingress,
    /// `<state>/tunnel`.
    folder: PathBuf,
    client: Arc<RelayClient>,
    variables: Variables,
    ledger: Ledger,
    clock: Arc<dyn Clock>,
    metrics: Option<Http>,
    state: watch::Sender<State>,
    program: watch::Sender<Option<Program>>,
    /// Of a lent tunnel: which program its lender wants to start again.
    lent: Option<watch::Receiver<Option<u32>>>,
}

/// The programs that ran for this state directory, and no others.
pub(crate) fn ledger(state_dir: &Path, clock: Arc<dyn Clock>) -> Ledger {
    Ledger::of(state_dir, "relay-clients", "a relay client", clock)
}

impl Connector {
    /// `port` is where talia listens on 127.0.0.1.
    #[must_use]
    pub fn new(
        setting: Setting,
        port: u16,
        state_dir: &Path,
        client: Arc<RelayClient>,
        variables: Variables,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            ingress: Ingress {
                host: setting.host.clone(),
                service: format!("http://127.0.0.1:{port}"),
            },
            setting,
            folder: state_dir.join(FOLDER),
            client,
            variables,
            ledger: ledger(state_dir, Arc::clone(&clock)),
            clock,
            metrics: Http::new(true),
            state: watch::channel(State::Starting).0,
            program: watch::channel(None).0,
            lent: None,
        }
    }

    /// For a tunnel that the user did not make: whoever lent it repairs it, so
    /// the log does not say how the user would. `restarts` is
    /// [`Lent::restarts`](crate::Lent::restarts).
    #[must_use]
    pub(crate) fn lent(mut self, restarts: watch::Receiver<Option<u32>>) -> Self {
        self.lent = Some(restarts);
        self
    }

    #[must_use]
    pub fn host(&self) -> &HostName {
        &self.setting.host
    }

    #[must_use]
    pub fn state(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }

    /// The program, while it runs.
    #[must_use]
    pub fn running(&self) -> watch::Receiver<Option<Program>> {
        self.program.subscribe()
    }

    /// Something was heard of the program that runs.
    fn learn(&self, learned: impl FnOnce(&mut Program)) {
        self.program.send_if_modified(|now| {
            let was = now.clone();
            if let Some(now) = now {
                learned(now);
            }
            *now != was
        });
    }

    fn set(&self, state: State) {
        self.state.send_if_modified(|now| {
            let changed = *now != state;
            *now = state;
            changed
        });
    }

    fn failed(&self, failure: Failure) {
        // Once for each reason, not at each try.
        if *self.state.borrow() != State::Failed(failure.clone()) {
            match &failure {
                Failure::Token(_) if self.lent.is_some() => {
                    tracing::warn!("Cloudflare does not accept the run token of the lent tunnel");
                }
                Failure::Elsewhere(where_to) if self.lent.is_some() => {
                    tracing::warn!("The settings of the lent tunnel lead {where_to}; it is ended");
                }
                failure => tracing::error!("There is no tunnel. {failure}"),
            }
        }
        self.set(State::Failed(failure));
    }

    /// The state while there is no connection.
    fn unconnected(&self, life: &Life) {
        if life.refusals >= REFUSALS_BEFORE_WORD {
            self.failed(Failure::Token(REFUSED_TOKEN.to_owned()));
        } else if life.in_vain {
            self.set(State::NoConnection);
        } else {
            self.set(State::Starting);
        }
    }

    /// Says that talia is not where the program would look for it.
    pub(crate) fn cannot_be_reached(&self) {
        self.failed(Failure::Program(format!(
            "talia does not listen on {}, the only place a tunnel may lead to. Start it without \
             --host, or with 127.0.0.1 or 0.0.0.0.",
            self.ingress.service
        )));
    }

    /// Keeps the tunnel open until `stop`, and returns when the program is gone.
    pub async fn run(&self, stop: CancellationToken) {
        // Before the first start: never two of them for one tunnel.
        self.ledger.reap().await;
        let mut life = Life::default();
        let mut pause = Duration::ZERO;
        while !stop.is_cancelled() {
            let token = match read_token(&self.setting.token_file) {
                Ok(token) => token,
                Err(problem) => {
                    self.failed(Failure::Token(problem.to_string()));
                    self.wait(TOKEN_RETRY, &stop).await;
                    continue;
                }
            };
            let found = tokio::select! {
                found = self.program() => found,
                () = stop.cancelled() => return,
            };
            let found = match found {
                Ok(found) => found,
                Err(error) => {
                    if let Some(cause) = &error.cause {
                        tracing::warn!(cause, "Could not install the pinned relay client");
                    }
                    self.failed(Failure::Program(error.message));
                    self.wait(INSTALL_RETRY, &stop).await;
                    continue;
                }
            };
            self.unconnected(&life);
            let started = self.clock.monotonic();
            let ended = match self.start(&found, life.http2).await {
                Ok(child) => self.watch(child, &found, &token, &mut life, &stop).await,
                Err(error) => {
                    self.failed(Failure::Program(format!(
                        "{} does not start: {error}",
                        found.path.display()
                    )));
                    Ended::Exited { registered: false }
                }
            };
            let registered = match ended {
                Ended::Stopped => return,
                Ended::Elsewhere(where_to) => {
                    self.failed(Failure::Elsewhere(where_to));
                    stop.cancelled().await;
                    return;
                }
                Ended::Exited { registered } => registered,
            };
            if !matches!(*self.state.borrow(), State::Failed(_)) {
                self.unconnected(&life);
            }
            if registered && self.clock.monotonic() - started >= STABLE_UPTIME {
                pause = Duration::ZERO;
            }
            if !pause.is_zero() {
                tracing::warn!(
                    seconds = pause.as_secs(),
                    "Relay client is crash-looping; delaying restart"
                );
                self.wait(pause, &stop).await;
            }
            pause = (pause * 2).clamp(PAUSE_FIRST, PAUSE_MOST);
        }
    }

    async fn wait(&self, pause: Duration, stop: &CancellationToken) {
        tokio::select! {
            () = self.clock.sleep(pause) => {}
            () = stop.cancelled() => {}
        }
    }

    /// The program to run. Whoever set up a tunnel wants it, so a missing one
    /// is installed without another question.
    async fn program(&self) -> Result<Found, InstallError> {
        if let Status::Available(found) = self.client.resolve().await {
            return Ok(found);
        }
        tracing::info!("Installing cloudflared for the tunnel");
        self.client.install(&|_| {}).await
    }

    /// Writes the configuration into talia's own folder, for the owner only.
    fn configure(&self) -> io::Result<PathBuf> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.folder)?;
        let path = self.folder.join("cloudflared.yml");
        let partial = self.folder.join("cloudflared.yml.partial");
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&partial)?;
        io::Write::write_all(&mut file, self.ingress.configuration().as_bytes())?;
        std::fs::rename(&partial, &path)?;
        Ok(path)
    }

    fn arguments(&self, configuration: &Path, http2: bool) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec!["tunnel".into(), "--config".into()];
        arguments.push(configuration.into());
        arguments.extend(
            [
                "--no-autoupdate",
                "--loglevel",
                "info",
                "--output",
                "default",
                "--metrics",
                "127.0.0.1:0",
                "--management-diagnostics=false",
                "--grace-period",
                "2s",
            ]
            .map(OsString::from),
        );
        if http2 {
            arguments.extend(["--protocol", "http2"].map(OsString::from));
        }
        arguments.extend(["run", "--token-file"].map(OsString::from));
        arguments.push(self.setting.token_file.clone().into());
        arguments
    }

    fn environment(&self) -> Vec<(&'static str, String)> {
        let given = |name: &str| (self.variables)(name).filter(|value| !value.trim().is_empty());
        let mut environment: Vec<_> = HANDED_ON
            .iter()
            .filter_map(|name| Some((*name, given(name)?)))
            .collect();
        // Otherwise cloudflared still offers Cloudflare a classical key exchange.
        let post_quantum = given(POST_QUANTUM).unwrap_or_else(|| "true".to_owned());
        environment.push((POST_QUANTUM, post_quantum));
        // Not the user's: `~/.cloudflared` belongs to tunnels that are not talia's.
        environment.push(("HOME", self.folder.display().to_string()));
        environment
    }

    async fn start(&self, found: &Found, http2: bool) -> io::Result<Started> {
        let arguments = self.arguments(&self.configure()?, http2);
        let mut child = Command::new(&found.path)
            .args(&arguments)
            .env_clear()
            .envs(self.environment())
            .current_dir(&self.folder)
            .process_group(0)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("it ended at once"))?;
        let group = i32::try_from(pid).ok().and_then(Pid::from_raw);
        let (lines, said) = mpsc::channel(256);
        if let Some(out) = child.stdout.take() {
            tokio::spawn(forward(out, lines.clone()));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(forward(err, lines));
        }
        let arguments: Vec<String> = arguments
            .iter()
            .map(|it| it.to_string_lossy().into_owned())
            .collect();
        let entry = self.ledger.track(pid, 0, &arguments).await;
        tracing::info!(
            pid,
            source = found.source,
            version = found.version,
            protocol = if http2 { "http2" } else { "auto" },
            "Relay client process started; waiting for tunnel connection"
        );
        Ok(Started {
            child,
            pid,
            group,
            said,
            entry,
        })
    }

    async fn watch(
        &self,
        mut started: Started,
        found: &Found,
        token: &str,
        life: &mut Life,
        stop: &CancellationToken,
    ) -> Ended {
        let pid = started.pid;
        let mut restarts = self.lent.clone();
        if let Some(restarts) = &mut restarts {
            // What was asked before was about another program.
            restarts.mark_unchanged();
        }
        self.program.send_replace(Some(Program {
            pid,
            connections: 0,
            connected: false,
            protocol: None,
        }));
        let mut run = Run {
            ingress: &self.ingress,
            metrics: None,
            registered: false,
            settled: false,
            http2: life.http2,
            not_ready: 0,
        };
        let mut registration = self.clock.sleep(REGISTRATION);
        let mut readiness = self.clock.sleep(READINESS);
        // Begins with the first connection.
        let mut settling: Pin<Box<dyn Future<Output = ()> + Send>> =
            Box::pin(std::future::pending());
        let mut talks = true;
        let ended = loop {
            let verdict = tokio::select! {
                biased;
                () = stop.cancelled() => break Ended::Stopped,
                line = started.said.recv(), if talks => match line {
                    Some(line) => {
                        let before = run.settles();
                        let verdict = self.heard(pid, &line, token, found, &mut run, life).await;
                        if run.settles() != before {
                            settling = if before {
                                Box::pin(std::future::pending())
                            } else {
                                self.clock.sleep(SETTLES)
                            };
                        }
                        verdict
                    }
                    None => {
                        talks = false;
                        Verdict::GoOn
                    }
                },
                status = started.child.wait() => {
                    let status = status.map_or_else(|error| error.to_string(), |it| it.to_string());
                    tracing::warn!(pid, status, "Relay client exited; restarting");
                    break Ended::Exited { registered: run.registered };
                }
                () = is_to_restart(&mut restarts, pid) => Verdict::Restart(
                    "Cloudflare has no live connection from the relay client; restarting it"
                ),
                () = &mut settling => {
                    settling = Box::pin(std::future::pending());
                    run.settled = true;
                    self.look(&run, false).await
                }
                () = &mut readiness => {
                    readiness = self.clock.sleep(READINESS);
                    self.check_readiness(&mut run, life).await
                }
                () = &mut registration => {
                    registration = self.clock.sleep(REGISTRATION);
                    match (run.registered, run.http2) {
                        (true, _) => Verdict::GoOn,
                        (false, true) => Verdict::Restart(
                            "Relay client has not registered over HTTP/2; restarting it"
                        ),
                        (false, false) => {
                            tracing::warn!(pid, "Relay client has not registered a tunnel connection");
                            Verdict::GoOn
                        }
                    }
                }
            };
            match verdict {
                Verdict::GoOn => {}
                Verdict::Restart(why) => {
                    tracing::warn!(pid, "{why}");
                    break Ended::Exited {
                        registered: run.registered,
                    };
                }
                Verdict::Elsewhere(where_to) => {
                    started.signal(Signal::KILL);
                    break Ended::Elsewhere(where_to);
                }
            }
        };
        let mut gone = started.end(&*self.clock).await;
        if !gone && self.lent.is_some() {
            tracing::error!(pid, "The relay client of the lent tunnel does not end");
            // Whoever lent it says that it is closed once it is.
            while !gone {
                gone = started.end(&*self.clock).await;
            }
        }
        self.program.send_replace(None);
        if gone {
            if let Some(entry) = &started.entry {
                self.ledger.forget(entry).await;
            }
            tracing::info!(pid, "Relay client stopped");
        } else {
            // It stays written down for the next start of talia.
            tracing::error!(
                pid,
                "The relay client cannot be ended; the tunnel may still be open"
            );
        }
        if !run.registered {
            life.in_vain = true;
        }
        if run.http2 && !run.registered {
            // HTTP/2 was no better: the next one chooses for itself again.
            life.http2 = false;
            life.quic_starts = 0;
            life.quic_stalls.clear();
        }
        ended
    }

    async fn heard(
        &self,
        pid: u32,
        line: &str,
        token: &str,
        found: &Found,
        run: &mut Run<'_>,
        life: &mut Life,
    ) -> Verdict {
        let output = line.replace(token, "<redacted>");
        let may_choose = !run.http2 && (self.variables)(TRANSPORT).is_none();
        match read(line) {
            Line::Metrics(address) => {
                tracing::debug!(pid, output, "Relay client output");
                run.metrics = Some(address);
            }
            Line::Registered { quic } => {
                tracing::info!(pid, output, "Relay client tunnel connection registered");
                self.learn(|program| {
                    program.connections += 1;
                    program.connected = true;
                    program.protocol = Some(if quic { "quic" } else { "http2" });
                });
                run.registered = true;
                life.refusals = 0;
                life.in_vain = false;
                if quic {
                    life.quic_starts = 0;
                }
                if found.is_pinned() {
                    self.client.prune();
                }
                return self.look(run, false).await;
            }
            Line::Reconfigured => {
                tracing::warn!(pid, output, "Relay client was given other settings");
                run.settled = true;
                return self.look(run, true).await;
            }
            Line::Unregistered => {
                tracing::info!(pid, output, "Relay client tunnel connection unregistered");
                self.learn(|program| {
                    program.connections = program.connections.saturating_sub(1);
                });
            }
            Line::Refused => {
                tracing::warn!(pid, output, "Relay client reported a transport warning");
                life.refusals += 1;
                // Of one that was connected, the next check tells.
                if !run.registered {
                    self.unconnected(life);
                }
            }
            Line::QuicStall => {
                tracing::warn!(pid, output, "Relay client reported a transport warning");
                let now = self.clock.monotonic();
                life.quic_stalls
                    .retain(|at| now.saturating_sub(*at) < QUIC_STALL_WINDOW);
                life.quic_stalls.push(now);
                if may_choose && life.quic_stalls.len() >= QUIC_STALLS_BEFORE_HTTP2 {
                    life.quic_stalls.clear();
                    life.http2 = true;
                    return Verdict::Restart(
                        "Relay client keeps losing QUIC connections; switching to HTTP/2",
                    );
                }
            }
            Line::QuicStart => {
                tracing::warn!(pid, output, "Relay client reported a transport warning");
                life.quic_starts += 1;
                if may_choose && life.quic_starts >= QUIC_STARTS_BEFORE_HTTP2 {
                    // The program is about to end; the next one takes HTTP/2.
                    life.quic_starts = 0;
                    life.http2 = true;
                    tracing::warn!(
                        "Relay client keeps failing QUIC registration; switching to HTTP/2"
                    );
                }
            }
            Line::Warning => {
                tracing::warn!(pid, output, "Relay client reported a transport warning");
            }
            Line::Other => tracing::debug!(pid, output, "Relay client output"),
        }
        Verdict::GoOn
    }

    async fn ask(&self, run: &Run<'_>, path: &str) -> Option<Result<serde_json::Value, Failed>> {
        let url = format!("http://{}{path}", run.metrics.as_ref()?);
        let http = self.metrics.as_ref()?;
        timeout(&*self.clock, METRICS_TIMEOUT, http.json(&url, 1024 * 1024)).await
    }

    /// Asks the program where it hands requests to, and says so in the state.
    /// With `changed`, one that does not answer is ended. It is not said to be
    /// open before its rules are the ones it stays with.
    async fn look(&self, run: &Run<'_>, changed: bool) -> Verdict {
        let leads = match self.ask(run, "/config").await {
            Some(Ok(config)) => match serde_json::from_value(config) {
                Ok(config) => run.ingress.leads(&config),
                Err(_) => Leads::Elsewhere("somewhere it does not say".to_owned()),
            },
            _ if changed => Leads::Elsewhere("somewhere it does not say".to_owned()),
            // The next look comes in half a minute.
            _ => return Verdict::GoOn,
        };
        match leads {
            Leads::Elsewhere(where_to) => return Verdict::Elsewhere(where_to),
            Leads::Here if run.registered && run.settled => self.set(State::Connected),
            Leads::Nowhere if run.registered && run.settled => self.set(State::Unrouted),
            _ => {}
        }
        Verdict::GoOn
    }

    /// cloudflared looks up Cloudflare's addresses only when it starts, and can
    /// go on dialling old ones after the network has changed.
    async fn check_readiness(&self, run: &mut Run<'_>, life: &mut Life) -> Verdict {
        match self.ask(run, "/ready").await {
            Some(Ok(ready)) => {
                if let Ok(Ready { ready_connections }) = serde_json::from_value(ready) {
                    self.learn(|program| program.connections = ready_connections);
                }
                run.not_ready = 0;
                life.not_ready_checks = None;
                return self.look(run, false).await;
            }
            Some(Err(Failed::Status(503))) => {
                self.learn(|program| program.connections = 0);
                life.in_vain = true;
                self.unconnected(life);
                run.not_ready += 1;
                let limit = life.not_ready_checks.unwrap_or(NOT_READY_CHECKS);
                if run.not_ready >= limit {
                    life.not_ready_checks = Some((limit * 2).min(NOT_READY_CHECKS_MOST));
                    return Verdict::Restart(
                        "Relay client has no tunnel connection; restarting it",
                    );
                }
            }
            // A request that fails says nothing about the tunnel.
            _ => {}
        }
        Verdict::GoOn
    }
}

/// Returns when the lender of the tunnel wants `pid` to start again.
async fn is_to_restart(restarts: &mut Option<watch::Receiver<Option<u32>>>, pid: u32) {
    if let Some(restarts) = restarts {
        while restarts.changed().await.is_ok() {
            if *restarts.borrow_and_update() == Some(pid) {
                return;
            }
        }
    }
    std::future::pending().await
}

struct Started {
    child: Child,
    pid: u32,
    /// It leads one of its own, for what is named as the program can be a
    /// script that starts the real one.
    group: Option<Pid>,
    said: mpsc::Receiver<String>,
    /// Its place in the ledger.
    entry: Option<PathBuf>,
}

impl Started {
    fn signal(&self, signal: Signal) {
        if let Some(group) = self.group {
            let _ = kill_process_group(group, signal);
        }
    }

    /// Until nothing of the group is left. While anything is, its number is
    /// not given to another.
    async fn gone(&mut self) {
        let _ = self.child.wait().await;
        while let Some(group) = self.group
            && test_kill_process_group(group) != Err(Errno::SRCH)
        {
            // An event outside talia, as the end of the child is.
            tokio::time::sleep(GROUP_POLL).await;
        }
    }

    /// Ends whatever still runs of it. Whether that is gone.
    async fn end(&mut self, clock: &dyn Clock) -> bool {
        self.said.close();
        for signal in [Signal::TERM, Signal::KILL] {
            self.signal(signal);
            if timeout(clock, KILL_AFTER, self.gone()).await.is_some() {
                return true;
            }
        }
        false
    }
}

/// Hands on whole lines and reads to the end, so that nothing fills the pipe.
async fn forward(pipe: impl AsyncRead + Unpin, lines: mpsc::Sender<String>) {
    let mut reader = BufReader::new(pipe);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buffer).trim().to_owned();
                if !line.is_empty() {
                    let _ = lines.send(line).await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn lines_of_cloudflared_are_read_as_upstream_reads_them() {
        let at = "2026-12-22T10:00:00Z";
        for (line, meaning) in [
            (
                "INF Starting metrics server on 127.0.0.1:41235/metrics",
                Line::Metrics("127.0.0.1:41235".to_owned()),
            ),
            (
                "INF Starting metrics server on 0.0.0.0:41235/metrics",
                Line::Other,
            ),
            (
                "INF Registered tunnel connection connIndex=0 connection=x location=fra08 protocol=quic",
                Line::Registered { quic: true },
            ),
            (
                "INF Registered tunnel connection connIndex=0 protocol=http2",
                Line::Registered { quic: false },
            ),
            (
                "INF Unregistered tunnel connection connIndex=0",
                Line::Unregistered,
            ),
            (
                r#"INF Updated to new configuration config="{\"ingress\":[]}" version=1"#,
                Line::Reconfigured,
            ),
            (
                r#"ERR Register tunnel error from server side error="Unauthorized: Invalid tunnel secret" connIndex=0"#,
                Line::Refused,
            ),
            (
                r#"ERR Register tunnel error from server side error="try later""#,
                Line::Warning,
            ),
            // cloudflared 2026.12.2 with post-quantum on.
            (
                r#"WRN Bootstrap request failed; retrying error="/v1/bootstrap returned HTTP 401""#,
                Line::Refused,
            ),
            // Cloudflare that is down, or a network in the way, says nothing of the token.
            (
                r#"WRN Bootstrap request failed; retrying error="/v1/bootstrap returned HTTP 503""#,
                Line::Warning,
            ),
            (
                r#"WRN Bootstrap request failed; retrying error="fetch /v1/bootstrap: context deadline exceeded""#,
                Line::Warning,
            ),
            (
                r#"ERR Request failed error="Incoming request ended abruptly: context canceled" connIndex=1"#,
                Line::Other,
            ),
            (
                r#"ERR Failed to dial a quic connection error="failed to dial to edge with quic: timeout: no recent network activity""#,
                Line::QuicStall,
            ),
            (
                r#"ERR initial tunnel connection failed error="context deadline exceeded""#,
                Line::QuicStart,
            ),
            ("WRN something else", Line::Warning),
        ] {
            assert_eq!(read(&format!("{at} {line}")), meaning, "{line}");
        }
    }

    #[test]
    fn only_this_talia_is_accepted() {
        let ingress = Ingress {
            host: "talia.example.org".parse().unwrap(),
            service: "http://127.0.0.1:4773".to_owned(),
        };
        let leads = |rules: serde_json::Value| {
            let reported = json!({"version": 1, "config": {"ingress": rules}});
            ingress.leads(&serde_json::from_value(reported).unwrap())
        };
        let ours = json!({"hostname": "talia.example.org", "service": "http://127.0.0.1:4773"});
        let rest = json!({"service": "http_status:404"});
        assert_eq!(leads(json!([ours, rest])), Leads::Here);
        for rules in [
            json!(null),
            json!([]),
            json!([rest]),
            json!([{"service": "http_status:503"}]),
        ] {
            assert_eq!(leads(rules), Leads::Nowhere);
        }
        let with = |request: serde_json::Value| {
            json!([{"hostname": "talia.example.org", "service": "http://127.0.0.1:4773",
                    "originRequest": request}, rest])
        };
        assert_eq!(
            leads(with(json!({"connectTimeout": 30, "httpHostHeader": ""}))),
            Leads::Here
        );
        for rules in [
            with(json!({"httpHostHeader": "localhost"})),
            with(json!({"bastionMode": true})),
            with(json!({"proxyType": "socks"})),
            json!([ours, {"service": "http://127.0.0.1:4773"}]),
            json!([ours, {"service": "hello_world"}, rest]),
            json!([{"hostname": "*.example.org", "service": "http://127.0.0.1:4773"}, rest]),
            json!([{"hostname": "talia.example.org", "service": "http://localhost:4773"}, rest]),
            json!([{"hostname": "talia.example.org", "service": "https://127.0.0.1:4773"}, rest]),
            json!([ours, {"service": "ssh://127.0.0.1:22"}]),
            json!([ours, {"hostname": "b.example.org", "service": "ssh://127.0.0.1:22"}, rest]),
            json!([{"hostname": "talia.example.org", "service": "http://127.0.0.1:4774"}, rest]),
            json!([{"hostname": "other.example.org", "service": "http://127.0.0.1:4773"}, rest]),
        ] {
            assert!(
                matches!(leads(rules.clone()), Leads::Elsewhere(_)),
                "{rules}"
            );
        }
    }
}
