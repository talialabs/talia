//! Starting the browser. Security-relevant: these arguments decide who can
//! drive it and what confines the pages in it.
//!
//! - There is **no debugging port**. `--remote-debugging-pipe` puts the
//!   DevTools protocol on fds 3 and 4, two pipes only this process holds.
//! - The sandbox is on. Only the operator's `T3CODE_SERVER_BROWSER_SANDBOX=0`
//!   turns it off; a failed start never does.
//! - The browser leads a process group of its own, which is killed with it. If
//!   this process dies, the pipe closes and the browser exits by itself.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use command_fds::{CommandFdExt, FdMapping};
use rustix::process::{Pid, Signal, kill_process_group};
use talia_agent_scope::AgentScopes;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;
use tokio::process::{Child, Command};

use crate::cdp::{BROWSER, Connection};
use crate::desktop::Drawn;

/// What upstream's Playwright and `ServerBrowserContexts.launchOptions` pass.
const ARGUMENTS: &[&str] = &[
    "--disable-field-trial-config",
    "--disable-background-networking",
    "--disable-background-timer-throttling",
    "--disable-backgrounding-occluded-windows",
    "--disable-back-forward-cache",
    "--disable-breakpad",
    "--disable-client-side-phishing-detection",
    "--disable-component-extensions-with-background-pages",
    "--disable-component-update",
    "--no-default-browser-check",
    "--disable-default-apps",
    "--disable-dev-shm-usage",
    "--disable-edgeupdater",
    "--disable-extensions",
    "--disable-features=AvoidUnnecessaryBeforeUnloadCheckSync,DestroyProfileOnBrowserClose,DialMediaRouteProvider,GlobalMediaControls,HttpsUpgrades,LensOverlay,MediaRouter,PaintHolding,ThirdPartyStoragePartitioning,BlockOriginHeaderModificationOnRedirect,AvoidCorsURLLoaderRestartOnRedirect,Translate,AutoDeElevate,OptimizationHints,NetworkTimeServiceQuerying,AimEnabled",
    "--enable-features=CDPScreenshotNewSurface",
    "--allow-pre-commit-input",
    "--disable-hang-monitor",
    "--disable-ipc-flooding-protection",
    "--disable-popup-blocking",
    "--disable-prompt-on-repost",
    "--disable-renderer-backgrounding",
    "--disable-updater-scheduler",
    "--force-color-profile=srgb",
    "--metrics-recording-only",
    "--no-first-run",
    "--password-store=basic",
    "--use-mock-keychain",
    "--no-service-autorun",
    "--export-tagged-pdf",
    "--disable-search-engine-choice-screen",
    "--disable-infobars",
    "--disable-sync",
    "--enable-unsafe-swiftshader",
    "--headless",
    "--hide-scrollbars",
    "--mute-audio",
    "--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4",
    "--disable-gpu",
    "--force-device-scale-factor=2",
    "--disable-blink-features=AutomationControlled",
    "--no-startup-window",
    "--remote-debugging-pipe",
];

/// How long a browser may take to answer its first call.
const START_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a closing browser may take to save its profile.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// How much of what the browser says on stderr is kept, to say why it died.
const STDERR_KEPT: usize = 16 * 1024;

/// Starts what follows without the address of the user's D-Bus. Not `env`, which
/// takes a program with `=` in its path for a variable.
const WITHOUT_BUS: [&str; 4] = [
    "/bin/sh",
    "-c",
    "export DBUS_SESSION_BUS_ADDRESS=disabled:; exec \"$@\"",
    "sh",
];

#[derive(Debug, Clone)]
pub struct Launch {
    pub executable: PathBuf,
    /// Cookies and storage of one profile.
    pub user_data_dir: PathBuf,
    pub sandbox: bool,
    pub environment: Vec<(OsString, OsString)>,
    /// `Chrome/<major>.0.0.0`, which is all a service worker ever sends.
    pub user_agent: Option<String>,
    /// Where it runs with a limit on its memory, if that is turned on.
    pub scopes: AgentScopes,
}

impl Launch {
    /// The browser without its arguments. In a scope it keeps the process id,
    /// the group and the two pipes of what is started. The group is killed as
    /// always, and with that the scope is gone.
    async fn command(&self) -> Command {
        let Some(executable) = self.executable.to_str() else {
            return Command::new(&self.executable);
        };
        let environment = self.environment.iter().cloned().collect();
        let wrapped = self.scopes.wrap(talia_agent_scope::Launch {
            command: executable,
            args: &[],
            name: "preview-browser",
            thread: None,
            env: &environment,
            survives_restart: false,
            shared: false,
        });
        let mut wrapped = wrapped.await;
        if wrapped.unit.is_some() {
            // Chrome asks the user's systemd over D-Bus for a scope of its own,
            // `app-org.chromium.Chromium-….scope`, and would leave this one and
            // its limit a moment after the start. Upstream's does.
            let last = wrapped.args.len().saturating_sub(1);
            let without_bus = WITHOUT_BUS.map(str::to_owned);
            wrapped.args.splice(last..last, without_bus);
        }
        let mut command = Command::new(wrapped.command);
        command.args(wrapped.args);
        command
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("could not start the browser: {0}")]
    Spawn(#[from] io::Error),
    /// The browser ended or stayed silent; `output` is what it printed.
    #[error("the browser did not start: {output}")]
    Died { output: String },
}

/// A running browser and the pipes to it.
pub struct Running {
    pub connection: Connection,
    /// `Browser.getVersion`'s product, such as `HeadlessChrome/153.0.1.2`.
    pub product: String,
    pub user_agent: String,
    group: Option<Pid>,
    /// The group is killed once: its id may be another's afterwards.
    killed: AtomicBool,
    child: Option<tokio::sync::Mutex<Child>>,
    /// Set for a page of the app's engine, which is no browser of ours.
    drawn: Option<Drawn>,
}

impl Running {
    /// The page of one tab that the app on this computer draws.
    #[must_use]
    pub fn of_the_app(connection: Connection, drawn: Drawn) -> Self {
        Self {
            connection,
            product: String::new(),
            user_agent: String::new(),
            group: None,
            killed: AtomicBool::new(false),
            child: None,
            drawn: Some(drawn),
        }
    }

    /// The tab's place in the app, if the app draws it.
    #[must_use]
    pub fn drawn(&self) -> Option<&Drawn> {
        self.drawn.as_ref()
    }

    /// Asks the browser to close, so it can save the profile, then kills it.
    pub async fn close(&self) {
        self.close_within(CLOSE_TIMEOUT).await;
    }

    /// [`Running::close`] for a browser with less to save.
    pub(crate) async fn close_within(&self, limit: Duration) {
        let Some(child) = &self.child else {
            // The page stays the app's.
            self.connection.close();
            if let Some(drawn) = &self.drawn {
                drawn.release();
            }
            return;
        };
        let ask = self
            .connection
            .send(BROWSER, "Browser.close", serde_json::json!({}));
        let mut child = child.lock().await;
        let gone = tokio::time::timeout(limit, async {
            let _ = ask.await;
            let _ = child.wait().await;
        })
        .await;
        self.connection.close();
        self.kill_group();
        if gone.is_err() {
            let _ = child.kill().await;
        }
    }

    /// Everything the browser started is in its group.
    fn kill_group(&self) {
        if let Some(group) = self.group
            && !self.killed.swap(true, Ordering::SeqCst)
        {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.connection.close();
        self.kill_group();
    }
}

fn pipe_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let (reader, writer) = io::pipe()?;
    Ok((reader.into(), writer.into()))
}

fn keep_tail(tail: &Mutex<String>, chunk: &[u8]) {
    let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
    tail.push_str(&String::from_utf8_lossy(chunk));
    if tail.len() > STDERR_KEPT {
        let cut = tail.ceil_char_boundary(tail.len() - STDERR_KEPT);
        tail.drain(..cut);
    }
}

pub async fn launch(launch: &Launch) -> Result<Running, LaunchError> {
    launch_with(launch, ARGUMENTS, u64::MAX).await
}

/// [`launch`] with other arguments, for a browser that is no one's profile.
/// `longest` bounds what one message of the browser may hold.
pub(crate) async fn launch_with(
    launch: &Launch,
    arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
    longest: u64,
) -> Result<Running, LaunchError> {
    let (their_input, our_output) = pipe_pair()?;
    let (our_input, their_output) = pipe_pair()?;
    let mut command = launch.command().await;
    command.args(arguments);
    let mut profile = OsString::from("--user-data-dir=");
    profile.push(&launch.user_data_dir);
    command.arg(profile);
    if let Some(agent) = &launch.user_agent {
        command.arg(format!("--user-agent={agent}"));
    }
    if !launch.sandbox {
        command.arg("--no-sandbox");
    }
    command
        .env_clear()
        .envs(launch.environment.iter().cloned())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    command
        .fd_mappings(vec![
            FdMapping {
                parent_fd: their_input,
                child_fd: 3,
            },
            FdMapping {
                parent_fd: their_output,
                child_fd: 4,
            },
        ])
        .map_err(io::Error::other)?;
    let mut child = command.spawn()?;
    // The one that draws a picture has no scope, and one that got none leaves.
    if let Some(id) = child.id() {
        talia_agent_scope::not_spared(id);
    }
    // The command keeps the child's ends; without them gone there is no end of file.
    drop(command);
    let group = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(Pid::from_raw);
    let output = Arc::new(Mutex::new(String::new()));
    let drained = child.stderr.take().map(|mut stderr| {
        let output = Arc::clone(&output);
        tokio::spawn(async move {
            let mut chunk = [0; 4096];
            while let Ok(read @ 1..) = stderr.read(&mut chunk).await {
                keep_tail(&output, &chunk[..read]);
            }
        })
    });
    let connection = Connection::start_limited(
        pipe::Receiver::from_owned_fd(our_input)?,
        pipe::Sender::from_owned_fd(our_output)?,
        longest,
    );
    let version = connection.send(BROWSER, "Browser.getVersion", serde_json::json!({}));
    // Held from here on, so that a caller that gives up takes the group along.
    let mut running = Running {
        connection,
        product: String::new(),
        user_agent: String::new(),
        group,
        killed: AtomicBool::new(false),
        child: Some(tokio::sync::Mutex::new(child)),
        drawn: None,
    };
    let answered = tokio::time::timeout(START_TIMEOUT, version).await;
    match answered {
        Ok(Ok(version)) => {
            running.product = version["product"].as_str().unwrap_or_default().to_owned();
            running.user_agent = version["userAgent"].as_str().unwrap_or_default().to_owned();
            Ok(running)
        }
        _ => {
            running.kill_group();
            if let Some(drained) = drained {
                let _ = tokio::time::timeout(Duration::from_secs(1), drained).await;
            }
            let output = output
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            Err(LaunchError::Died { output })
        }
    }
}

/// Whether the operator opted out of the sandbox.
#[must_use]
pub fn sandbox_wanted(environment: &[(OsString, OsString)]) -> bool {
    !environment
        .iter()
        .any(|(name, value)| name == "T3CODE_SERVER_BROWSER_SANDBOX" && value == "0")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use talia_agent_scope::scripted::Scripted;
    use talia_prims::{SystemClock, SystemRandom, Uuids};

    use super::*;

    /// Answers the first question on the pipes it was given, then waits.
    const BROWSER: &str = r#"#!/bin/sh
printf '{"id":1,"result":{"product":"%s","userAgent":"%s"}}\000' "$1" "$$" >&4
while read -r _ <&3; do :; done
"#;

    fn asked(systemd: &Scripted, scopes: AgentScopes) -> Launch {
        Launch {
            executable: systemd.program("browser", BROWSER).expect("a program"),
            user_data_dir: systemd.dir().join("profile"),
            sandbox: true,
            environment: systemd.env().into_iter().collect(),
            user_agent: None,
            scopes,
        }
    }

    #[tokio::test]
    async fn a_browser_in_a_scope_keeps_its_pipes_and_its_id() {
        let folder = tempfile::tempdir().expect("a folder");
        let systemd = Scripted::new(folder.path()).expect("the scripts");
        let clock = Arc::new(SystemClock::new());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
        let host = systemd.host(clock, uuids);
        let asked = asked(&systemd, AgentScopes::on(move || host.clone()));
        let running = launch(&asked).await.expect("a browser");
        assert_eq!(running.product, ARGUMENTS[0]);
        let group = running.group.expect("a group").as_raw_nonzero();
        assert_eq!(running.user_agent, group.to_string());
        let calls = systemd.calls().expect("the calls");
        let browsers = calls.iter().flatten().filter(|word| {
            word.starts_with("--unit=talia-preview-browser-") && word.ends_with(".scope")
        });
        assert_eq!(browsers.count(), 1);
        let program = asked.executable.display().to_string();
        let started = [&WITHOUT_BUS[..], &[&program]].concat();
        let starts = |call: &Vec<String>| call.windows(5).any(|words| words == started);
        assert!(calls.iter().any(starts), "{calls:?}");
        running.close_within(Duration::ZERO).await;
        // It is ended by its group as always. systemd is asked for nothing.
        let calls = systemd.calls().expect("the calls");
        let ends = |call: &&Vec<String>| ["stop", "kill"].contains(&&*call[2]);
        assert_eq!(calls.iter().find(ends), None);
    }

    #[tokio::test]
    async fn turned_off_the_browser_itself_is_started() {
        let folder = tempfile::tempdir().expect("a folder");
        let systemd = Scripted::new(folder.path()).expect("the scripts");
        let asked = asked(&systemd, AgentScopes::default());
        let running = launch(&asked).await.expect("a browser");
        let id = &running.user_agent;
        let line = std::fs::read_to_string(format!("/proc/{id}/cmdline")).expect("its command");
        let profile = format!("--user-data-dir={}", asked.user_data_dir.display());
        let executable = asked.executable.display().to_string();
        let expected = ["/bin/sh", &executable].into_iter();
        let expected: Vec<_> = expected
            .chain(ARGUMENTS.iter().copied())
            .chain([&*profile])
            .collect();
        let words: Vec<_> = line.trim_end_matches('\0').split('\0').collect();
        assert_eq!(words, expected);
        running.close_within(Duration::ZERO).await;
        assert_eq!(
            systemd.calls().expect("the calls"),
            Vec::<Vec<String>>::new()
        );
    }
}
