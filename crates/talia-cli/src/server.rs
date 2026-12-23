//! How a command finds the running server and gets in, as upstream's does: the
//! server writes `server-runtime.json` beside its data, and the command makes
//! itself a session in that data (`talia_auth::CommandSessions`), which it ends
//! when it is done.

use std::future::Future;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use talia_app::ServerOptions;
use talia_auth::{CommandError, CommandSession, CommandSessions};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_store::{StateDir, is_owner_lock_held};
use tokio::signal::unix::{Signal, SignalKind, signal};

use crate::Around;
use crate::failure::Failure;

/// The part of `server-runtime.json` a command reads.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Running {
    version: u8,
    pub pid: i32,
    pub origin: String,
    /// `--dev-url`: the app is there.
    #[serde(default)]
    pub dev_url: Option<String>,
    // What `pair` tells another device. A server writes all three; a command
    // that only needs the origin does without them.
    pub host: Option<String>,
    #[serde(default)]
    pub port: u16,
    /// `--lan`.
    #[serde(default)]
    pub private_network_only: bool,
    /// `--tailscale-serve`: the https port the server publishes itself on.
    #[serde(default)]
    pub tailscale_serve_port: Option<u16>,
    /// `TALIA_TEST_SESSION`: one secret instead of sign-in.
    #[serde(default)]
    pub test_session: bool,
}

/// Signal 0 only asks whether the process is there; a refusal means it is.
pub(crate) fn alive(pid: i32) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid).filter(|_| pid > 0) else {
        return false;
    };
    matches!(
        rustix::process::test_kill_process(pid),
        Ok(()) | Err(rustix::io::Errno::PERM)
    )
}

/// The server that runs on this data, if one does. Ask before any credential is
/// sent: a server that was killed leaves its file, and another program may have
/// its pid and its port by now. A server holds the data's owner lock, and so
/// does a command that changes the data without one, which removes any file as
/// soon as it has the lock and the database is open.
pub(crate) fn running(base_dir: &Path) -> Option<Running> {
    let state_dir = StateDir::new(base_dir.join("userdata"));
    if !is_owner_lock_held(&state_dir).unwrap_or(false) {
        return None;
    }
    let text = std::fs::read_to_string(base_dir.join("userdata/server-runtime.json")).ok()?;
    let state: Running = talia_json::from_str(text.trim()).ok()?;
    (state.version == 1 && alive(state.pid)).then_some(state)
}

pub(crate) fn data_dir(around: &Around, named: Option<&str>) -> Result<PathBuf, Failure> {
    (around.data_dir)(named).map_err(Failure::new)
}

/// The options of a server on `base_dir`, for what reads or changes its data.
pub(crate) fn options(around: &Around, base_dir: &Path) -> ServerOptions {
    ServerOptions {
        host: None,
        port: 0,
        state_dir: base_dir.join("userdata"),
        base_dir: base_dir.to_owned(),
        cwd: around.cwd.clone(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    }
}

pub(crate) async fn sessions(around: &Around, base_dir: &Path) -> Result<CommandSessions, Failure> {
    let options = options(around, base_dir);
    CommandSessions::open(around.env.clone(), around.random.clone(), &options)
        .await
        .map_err(|error| failed(&error))
}

pub(crate) fn failed(error: &CommandError) -> Failure {
    Failure::new(format!("Could not sign in to the server's data: {error}"))
}

/// What a session is for.
#[derive(Clone, Copy)]
pub(crate) enum Purpose<'a> {
    /// Calling `/mcp`, under this name in the list of clients.
    Agent(&'a str),
    /// Calling the HTTP API with these scopes, under this name.
    Client(&'a str, &'a [Scope]),
}

/// Ctrl+C, a `kill` or a closed terminal. Once watched for, they no longer end
/// the process: whoever holds this has to.
pub(crate) struct Stop {
    interrupt: Signal,
    terminate: Signal,
    hangup: Signal,
}

impl Stop {
    pub(crate) fn watch() -> Result<Self, Failure> {
        Self::of(
            SignalKind::interrupt(),
            SignalKind::terminate(),
            SignalKind::hangup(),
        )
    }

    /// [`Self::watch`] with the signals named: a test sends its own.
    pub(crate) fn of(
        interrupt: SignalKind,
        terminate: SignalKind,
        hangup: SignalKind,
    ) -> Result<Self, Failure> {
        let watched = |kind| {
            signal(kind)
                .map_err(|error| Failure::new(format!("Could not watch for signals: {error}")))
        };
        Ok(Self {
            interrupt: watched(interrupt)?,
            terminate: watched(terminate)?,
            hangup: watched(hangup)?,
        })
    }

    /// `work`, unless the command is told to end first.
    pub(crate) async fn or<T>(
        &mut self,
        work: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        let code = tokio::select! {
            biased;
            _ = self.interrupt.recv() => 130,
            _ = self.terminate.recv() => 130,
            _ = self.hangup.recv() => 129,
            done = work => return done,
        };
        Err(Failure {
            message: String::new(),
            code,
        })
    }
}

/// Runs `work` with a session, and ends it afterwards. `work` gets the
/// [`Stop`] and returns when it says so, after its own goodbyes.
pub(crate) async fn signed_in<T, F>(
    around: &Around,
    base_dir: &Path,
    purpose: Purpose<'_>,
    work: impl FnOnce(String, Stop) -> F,
) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let stop = Stop::watch()?;
    signed_in_watched(around, base_dir, purpose, stop, work).await
}

/// [`signed_in`] for a caller that watches for signals already.
pub(crate) async fn signed_in_watched<T, F>(
    around: &Around,
    base_dir: &Path,
    purpose: Purpose<'_>,
    stop: Stop,
    work: impl FnOnce(String, Stop) -> F,
) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let sessions = sessions(around, base_dir).await?;
    let CommandSession { id, token } = match purpose {
        Purpose::Agent(label) => sessions.agent(label).await,
        Purpose::Client(label, scopes) => sessions.client(label, scopes).await,
    }
    .map_err(|error| failed(&error))?;
    let outcome = work(token, stop).await;
    if let Err(error) = sessions.end(id).await {
        crate::complain(&format!("Could not end the command's session: {error}"));
    }
    outcome
}
