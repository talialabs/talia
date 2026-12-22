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
use tokio::signal::unix::{SignalKind, signal};

use crate::Around;
use crate::failure::Failure;

/// The part of `server-runtime.json` a command reads.
#[derive(Deserialize)]
pub(crate) struct Running {
    version: u8,
    pid: i32,
    pub origin: String,
}

/// Signal 0 only asks whether the process is there; a refusal means it is.
fn alive(pid: i32) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid).filter(|_| pid > 0) else {
        return false;
    };
    matches!(
        rustix::process::test_kill_process(pid),
        Ok(()) | Err(rustix::io::Errno::PERM)
    )
}

/// The server that runs on this data, if one does. Read it before any
/// credential is sent: a server that was killed leaves its file, and another
/// program may have its port by now.
pub(crate) fn running(base_dir: &Path) -> Option<Running> {
    let text = std::fs::read_to_string(base_dir.join("userdata/server-runtime.json")).ok()?;
    let state: Running = talia_json::from_str(text.trim()).ok()?;
    (state.version == 1 && alive(state.pid)).then_some(state)
}

pub(crate) fn data_dir(around: &Around, named: Option<&str>) -> Result<PathBuf, Failure> {
    (around.data_dir)(named).map_err(Failure::new)
}

async fn sessions(around: &Around, base_dir: &Path) -> Result<CommandSessions, Failure> {
    let options = ServerOptions {
        host: None,
        port: 0,
        state_dir: base_dir.join("userdata"),
        base_dir: base_dir.to_owned(),
        cwd: around.cwd.clone(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    CommandSessions::open(around.env.clone(), around.random.clone(), &options)
        .await
        .map_err(|error| failed(&error))
}

fn failed(error: &CommandError) -> Failure {
    Failure::new(format!("Could not sign in to the server's data: {error}"))
}

/// What a session is for.
#[derive(Clone, Copy)]
#[expect(dead_code, reason = "`project` and `browser open` use `Client`")]
pub(crate) enum Purpose<'a> {
    /// Calling `/mcp`, under this name in the list of clients.
    Agent(&'a str),
    /// Calling the HTTP API with these scopes, under this name.
    Client(&'a str, &'a [Scope]),
}

/// Runs `work` with a session, and ends it afterwards: also when the command is
/// interrupted.
pub(crate) async fn signed_in<T, F>(
    around: &Around,
    base_dir: &Path,
    purpose: Purpose<'_>,
    work: impl FnOnce(String) -> F,
) -> Result<T, Failure>
where
    F: Future<Output = Result<T, Failure>>,
{
    let sessions = sessions(around, base_dir).await?;
    let stop = || Failure::new("Could not watch for signals.");
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| stop())?;
    let mut terminate = signal(SignalKind::terminate()).map_err(|_| stop())?;
    let CommandSession { id, token } = match purpose {
        Purpose::Agent(label) => sessions.agent(label).await,
        Purpose::Client(label, scopes) => sessions.client(label, scopes).await,
    }
    .map_err(|error| failed(&error))?;
    let outcome = tokio::select! {
        outcome = work(token) => outcome,
        _ = interrupt.recv() => Err(Failure { message: String::new(), code: 130 }),
        _ = terminate.recv() => Err(Failure { message: String::new(), code: 143 }),
    };
    if let Err(error) = sessions.end(id).await {
        crate::complain(&format!("Could not end the command's session: {error}"));
    }
    outcome
}
