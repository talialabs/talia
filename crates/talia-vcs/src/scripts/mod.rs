//! Types a project's script into a terminal of the thread and follows it
//! (`project/ProjectSetupScriptRunner.ts`).

mod screen;
mod wrap;

use std::collections::BTreeMap;
use std::sync::Arc;

use futures_util::StreamExt as _;
use futures_util::future::BoxFuture;
use talia_contracts::ProjectScript;
use talia_kernel::{Cause, Env, MayWrite, ScriptTerminal, ScriptTerminals};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub(crate) use screen::End;
pub use screen::OnLine;
use screen::{Screen, Shell};
use wrap::Dialect;

/// A random part per run, so that a script's output cannot pass for its end.
const SENTINEL: &str = "__T3_SETUP_DONE__";

#[derive(Debug, thiserror::Error)]
pub(crate) enum ScriptError {
    #[error(
        "Project setup script operation '{operation}' failed for thread '{thread}' in '{worktree}'."
    )]
    Operation {
        operation: &'static str,
        thread: String,
        worktree: String,
        source: Cause,
    },
    #[error(
        "Project was not found for setup script execution for thread '{thread}' in '{worktree}'."
    )]
    NoProject { thread: String, worktree: String },
    #[error("Project script completion is not supported in cmd.exe. Install PowerShell and retry.")]
    UnsupportedShell,
}

pub(crate) struct SetupScript<'a> {
    pub thread_id: &'a str,
    pub project_root: &'a str,
    pub worktree: &'a str,
    pub script: &'a ProjectScript,
    /// A terminal of that id is closed first.
    pub terminal_id: String,
    /// With this the script's lines and its end are followed.
    pub on_line: Option<OnLine>,
    /// Asked when the shell is ready: a question of its start files can wait
    /// for the user for a long time.
    pub may_write: MayWrite,
}

/// Upstream's id for the terminal of a setup script.
pub(crate) fn terminal_id(script: &ProjectScript) -> String {
    format!("setup-{}", script.id.as_str())
}

/// The terminal of a script.
struct Place {
    terminals: Arc<dyn ScriptTerminals>,
    env: Env,
    thread_id: String,
    terminal_id: String,
    /// `None` when the terminal has no shell.
    pid: Option<i32>,
}

/// A script that runs. Its lines are followed until this is dropped.
pub(crate) struct Completion {
    place: Arc<Place>,
    screen: Arc<Screen>,
    writer: JoinHandle<bool>,
    followed: CancellationToken,
}

impl Drop for Completion {
    fn drop(&mut self) {
        self.followed.cancel();
    }
}

impl Completion {
    /// Follows a settle script to its end: whether it was typed, and then,
    /// with the terminal of one that worked closed for good, that it ended.
    pub fn settling(mut self) -> (BoxFuture<'static, bool>, BoxFuture<'static, ()>) {
        let (written_to, written) = oneshot::channel();
        let (ended_to, ended) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let _ = written_to.send((&mut self.writer).await.unwrap_or(false));
            let Place {
                terminals,
                env,
                thread_id,
                terminal_id,
                pid,
            } = &*self.place;
            let end = self.screen.end(env.clock.as_ref()).await;
            // Nothing closes a settle shell later, so a prompt hook that still
            // runs must not leave it holding the worktree.
            if end.exit_code == Some(0)
                && pid.is_some()
                && let Err(error) = terminals.close(thread_id, terminal_id, *pid).await
            {
                tracing::warn!(%error, "could not close the terminal of a settle script");
            }
            let _ = ended_to.send(());
        });
        (
            Box::pin(async move { written.await.unwrap_or(false) }),
            Box::pin(async move {
                let _ = ended.await;
            }),
        )
    }

    /// Waits for the script to end and closes the terminal of one that worked.
    pub async fn end(&self) -> End {
        let Place {
            terminals,
            env,
            thread_id,
            terminal_id,
            pid,
        } = &*self.place;
        let end = self.screen.end(env.clock.as_ref()).await;
        if end.exit_code == Some(0) && pid.is_some() {
            terminals.close_idle(thread_id, terminal_id, *pid).await;
        }
        end
    }

    /// Ends the script with its terminal.
    pub async fn stop(&self) {
        self.writer.abort();
        let place = &self.place;
        if place.pid.is_some() {
            let closed = place
                .terminals
                .close(&place.thread_id, &place.terminal_id, place.pid);
            if let Err(error) = closed.await {
                tracing::debug!(%error, "could not close the terminal of a script");
            }
        }
    }
}

/// What runs in the shell and how it is typed.
struct Typed {
    line: String,
    dialect: Option<Dialect>,
}

impl Typed {
    fn data(&self, shell: Shell) -> String {
        match (shell, self.dialect) {
            (Shell::Reads, Some(Dialect::Posix)) => wrap::pasted(&self.line),
            _ => wrap::typed(&self.line),
        }
    }
}

/// Waits for the shell and types the script.
async fn write(place: &Place, screen: &Screen, typed: &Typed, may_write: MayWrite) -> bool {
    let shell = match typed.dialect {
        // They do not tell when they read.
        Some(Dialect::PowerShell) | None => Shell::Reads,
        Some(_) => {
            let shell = screen.shell(place.env.clock.as_ref()).await;
            if shell == Shell::Reads {
                screen.has_line_editor();
            }
            shell
        }
    };
    if shell == Shell::Exited || place.pid.is_none() {
        return false;
    }
    let written = place.terminals.write(
        &place.thread_id,
        &place.terminal_id,
        typed.data(shell),
        // A shell that is gone would swallow it.
        place.pid,
        Some(may_write),
    );
    match written.await {
        Ok(true) => return true,
        Ok(false) => screen.abandon(true),
        Err(error) => {
            let (thread, terminal) = (&place.thread_id, &place.terminal_id);
            tracing::warn!(%error, thread, terminal, "project script command was not written");
            screen.abandon(false);
        }
    }
    false
}

/// Opens a terminal for the script. It is typed as soon as the shell reads, so
/// the terminal is there to answer what the shell asks at its start. A caller
/// that drops this future leaves the terminal to be closed by its id. `None`
/// for a script that is not followed.
pub(crate) async fn start(
    terminals: &Arc<dyn ScriptTerminals>,
    env: &Env,
    input: SetupScript<'_>,
) -> Result<Option<Completion>, ScriptError> {
    let SetupScript {
        thread_id,
        project_root,
        worktree,
        script,
        terminal_id,
        on_line,
        may_write,
    } = input;
    let failed = |source: Cause| ScriptError::Operation {
        operation: "openTerminal",
        thread: thread_id.to_owned(),
        worktree: worktree.to_owned(),
        source,
    };
    // A shell of an earlier setup may still be in a folder that is gone.
    let closed = terminals.close(thread_id, &terminal_id, None).await;
    closed.map_err(failed)?;

    let sentinel = format!("{SENTINEL}_{}:", env.uuids.v4().replace('-', ""));
    let is_followed = on_line.is_some();
    let on_line = on_line.map(|on_line| (sentinel.clone(), on_line));
    let screen = Arc::new(Screen::new(on_line));
    let followed = CancellationToken::new();
    // Before the terminal opens, so that nothing of it is missed.
    let mut events = terminals.watch(thread_id, &terminal_id);
    let guard = followed.clone().drop_guard();
    tokio::spawn({
        let (screen, followed) = (Arc::clone(&screen), followed.clone());
        async move {
            while let Some(Some(event)) = followed.run_until_cancelled(events.next()).await {
                screen.event(&event);
            }
        }
    });
    let environment = [
        ("T3CODE_PROJECT_ROOT", project_root),
        ("T3CODE_WORKTREE_PATH", worktree),
        // Programs that ask the terminal for its colours would wait for a
        // client nobody has attached.
        ("COLORTERM", ""),
        // Scripts keep the default shell.
        ("T3CODE_TERMINAL_SHELL", ""),
        ("NO_COLOR", "1"),
        ("FORCE_COLOR", "0"),
    ];
    let terminal = ScriptTerminal {
        thread_id: thread_id.to_owned(),
        terminal_id: terminal_id.clone(),
        cwd: worktree.to_owned(),
        worktree_path: Some(worktree.to_owned()),
        env: BTreeMap::from(environment.map(|(name, value)| (name.to_owned(), value.to_owned()))),
        stop_on_settle: script.stop_on_settle.flatten() == Some(true),
    };
    let shell = terminals.open(terminal).await.map_err(failed)?;
    let place = Arc::new(Place {
        terminals: Arc::clone(terminals),
        env: env.clone(),
        thread_id: thread_id.to_owned(),
        terminal_id: terminal_id.clone(),
        pid: shell.as_ref().map(|shell| shell.pid),
    });
    let command = script.command.as_str();
    let typed = match &shell {
        None => {
            screen.abandon(false);
            None
        }
        Some(shell) => {
            let dialect = Dialect::of(&shell.shell);
            let line = match (is_followed, dialect) {
                (false, _) => command.to_owned(),
                (true, Some(dialect)) => wrap::wrapped(command, dialect, &sentinel),
                (true, None) => {
                    terminals.close_idle(thread_id, &terminal_id, None).await;
                    return Err(ScriptError::UnsupportedShell);
                }
            };
            let lines = line.split('\r').filter(|line| !line.is_empty());
            screen.typed(lines.map(str::to_owned).collect());
            Some(Typed { line, dialect })
        }
    };
    let writer = tokio::spawn({
        let (place, screen) = (Arc::clone(&place), Arc::clone(&screen));
        // Without a completion nobody else ends the reading of the terminal.
        let guard = (!is_followed).then(|| followed.clone().drop_guard());
        async move {
            let written = match typed {
                Some(typed) => write(&place, &screen, &typed, may_write).await,
                None => false,
            };
            drop(guard);
            written
        }
    });
    guard.disarm();
    Ok(is_followed.then_some(Completion {
        place,
        screen,
        writer,
        followed,
    }))
}

/// The terminal of a setup that was cancelled goes with what it showed.
pub(crate) async fn forget(terminals: &dyn ScriptTerminals, thread_id: &str, terminal_id: &str) {
    if let Err(error) = terminals.delete(thread_id, terminal_id).await {
        tracing::debug!(%error, "could not close the terminal of a cancelled setup");
    }
}

/// `settleProjectScript`
pub(crate) fn of_settle(scripts: &[ProjectScript]) -> Option<&ProjectScript> {
    scripts
        .iter()
        .find(|script| script.run_on_settle.flatten() == Some(true))
}

/// `setupProjectScript`
pub(crate) fn of_setup(scripts: &[ProjectScript]) -> Option<&ProjectScript> {
    scripts.iter().find(|script| script.run_on_worktree_create)
}

/// The script waits for nobody unless it says so.
pub(crate) fn is_async(script: &ProjectScript) -> bool {
    script.r#async.flatten() != Some(false)
}

pub(crate) fn failed(
    operation: &'static str,
    thread: &str,
    worktree: &str,
    source: Cause,
) -> ScriptError {
    ScriptError::Operation {
        operation,
        thread: thread.to_owned(),
        worktree: worktree.to_owned(),
        source,
    }
}
