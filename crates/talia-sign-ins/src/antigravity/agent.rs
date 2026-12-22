//! The runs of `agy` that sign in and out: `codeLogin`, `makeDisposableRuntime`
//! and `publishCatalog` of `AntigravityDriver.ts`.
//!
//! `agy` keeps the login in the instance's own profile, and nothing here opens
//! it. The code goes from the person into the input of `agy acp --login`, and of
//! what that prints only Google's link is used.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use talia_acp::runtime::Runtime;
use talia_antigravity::catalog::Catalog;
use talia_antigravity::launch::Instance;
use talia_antigravity::managed::Lease;
use talia_antigravity::probe::{self, Look};
use talia_antigravity::{session_files, version};
use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::Connection;
use talia_claude_cli::{Command, Spawner};
use talia_prims::{Clock, js};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::flow::{Attempt, Driver, Failure};
use super::link::Redirect;
use crate::OnChanged;
use crate::flow::{Refused, refused};
use crate::process;

const GOOGLE: &str = "https://accounts.google.com/";
/// Before the link that the stand-in for a browser prints.
const MARKER: &str = "__TALIA_ANTIGRAVITY_AUTH_URL__";
/// Before the link that `agy` prints itself when it opens no browser.
const PRINTED: &str = "Open the following link to authenticate the ACP server: ";
/// Of a line of the agent's errors that may hold a link.
const MAX_LINE: usize = 16_384 + PRINTED.len() + 2;

/// How one instance's `agy` signs in and out.
pub struct Agy {
    pub instance: Arc<Instance>,
    pub catalog: Arc<Catalog>,
    /// Ends all that a launch started together with it.
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
    /// Checks the instance again.
    pub on_changed: OnChanged,
}

/// Where the links that the agent opens or prints go.
#[derive(Clone)]
struct LinkTo(mpsc::UnboundedSender<Printed>);

struct Printed {
    url: String,
    /// It is on the agent's own output, so it must be Google's sign-in.
    is_surely_one: bool,
}

/// Starts an agent and reads the links it prints. `agy` prints one among the
/// messages of its protocol, or, if it uses the stand-in for a browser, that
/// prints it as an error.
struct Heard {
    spawner: Arc<dyn Spawner>,
    link: LinkTo,
}

impl Spawner for Heard {
    fn spawn(
        &self,
        command: &Command,
        _stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let (links, link) = (Links::default(), self.link.clone());
        let errors = move |chunk: &str| {
            for url in links.read(chunk) {
                let is_surely_one = false;
                let _ = link.0.send(Printed { url, is_surely_one });
            }
        };
        let mut agent = self.spawner.spawn(command, Some(Arc::new(errors)))?;
        let (messages, rest) = tokio::io::duplex(64 * 1024);
        let output = std::mem::replace(&mut agent.stdout, Box::new(messages));
        tokio::spawn(without_links(output, rest, self.link.clone()));
        Ok(agent)
    }
}

/// Passes `output` on to `rest`, except for the lines with a link.
async fn without_links(output: impl AsyncRead + Unpin, mut rest: DuplexStream, link: LinkTo) {
    let mut output = BufReader::new(output);
    let mut line = Vec::new();
    let mut is_start = true;
    loop {
        line.clear();
        let mut read = (&mut output).take(MAX_LINE as u64);
        if !read
            .read_until(b'\n', &mut line)
            .await
            .is_ok_and(|read| read > 0)
        {
            return;
        }
        if is_start && line.starts_with(PRINTED.as_bytes()) {
            let url = String::from_utf8_lossy(&line[PRINTED.len()..]);
            let url = url.trim_end_matches(['\r', '\n']).to_owned();
            let is_surely_one = true;
            let _ = link.0.send(Printed { url, is_surely_one });
        } else if rest.write_all(&line).await.is_err() {
            return;
        }
        is_start = line.ends_with(b"\n");
    }
}

/// Finds the links among the errors.
#[derive(Default)]
struct Links(Mutex<String>);

impl Links {
    fn read(&self, chunk: &str) -> Vec<String> {
        let mut pending = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        pending.push_str(chunk);
        let mut found = Vec::new();
        while let Some(end) = pending.find('\n') {
            let line: String = pending.drain(..=end).collect();
            let url = line.trim_end();
            let url = url.strip_prefix(MARKER).or(url.strip_prefix(PRINTED));
            found.extend(url.map(str::to_owned));
        }
        if pending.len() > MAX_LINE {
            pending.clear();
        }
        found
    }
}

fn setup_folder(what: &str) -> Result<tempfile::TempDir, Refused> {
    use std::os::unix::fs::PermissionsExt;

    tempfile::Builder::new()
        .prefix(&format!("talia-antigravity-{what}-"))
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| refused("start", "Could not create an Antigravity setup workspace."))
}

/// An agent for one sign-in or sign-out, in a folder of its own.
struct Disposable {
    runtime: Arc<Runtime>,
    folder: tempfile::TempDir,
}

impl Agy {
    /// How to run `agy acp` in `folder`.
    async fn command(&self, folder: &Path) -> Result<(Command, Option<Lease>), Refused> {
        // Which `agy` on PATH serves, before one is chosen.
        self.instance.probe_path(false).await;
        let (instance, folder) = (Arc::clone(&self.instance), folder.to_owned());
        let prepared = tokio::task::spawn_blocking(move || instance.command(&folder, &[], None));
        let prepared = prepared.await.unwrap_or_else(|_| {
            Err("The Antigravity profile directory could not be created.".to_owned())
        });
        prepared.map_err(|detail| refused("start", detail))
    }

    /// `agy acp --login`, for a Google account: it prints a link and reads the
    /// code that the page at its end shows.
    async fn login(&self, attempt: &Attempt) -> Result<(), Failure> {
        let folder = setup_folder("login")?;
        let (mut command, _lease) = self.command(folder.path()).await?;
        command.args.push("--login".to_owned());
        // Without a display it prints the link only, instead of opening a
        // browser on this machine.
        for name in ["DISPLAY", "WAYLAND_DISPLAY"] {
            command.env.remove(OsStr::new(name));
        }
        // The error may quote what was started.
        let agent = self.spawner.spawn(&command, None);
        let Connection {
            mut stdin,
            stdout,
            control,
        } = agent.map_err(|_| refused("start", "Could not start Antigravity sign-in."))?;
        let code = attempt.code();
        let submit = async {
            if let Ok(code) = code.await {
                // One that has closed its input is about to say so by ending.
                let _ = stdin.write_all(format!("{code}\n").as_bytes()).await;
                let _ = stdin.flush().await;
            }
            drop(stdin);
            std::future::pending::<()>().await;
        };
        let mut has_ended = false;
        let follow = async {
            let mut lines = BufReader::new(stdout);
            let mut line = Vec::new();
            while lines
                .read_until(b'\n', &mut line)
                .await
                .is_ok_and(|read| read > 0)
            {
                let text = String::from_utf8_lossy(&line);
                let text = js::trim(&text);
                if text.starts_with(GOOGLE) && attempt.show(text, Redirect::Code).is_err() {
                    return Err(refused(
                        "start",
                        "Antigravity returned an invalid Google sign-in link.",
                    ));
                }
                line.clear();
            }
            let exit = control.wait().await;
            has_ended = true;
            match exit.code {
                Some(0) => Ok(()),
                Some(_) => Err(refused(
                    "start",
                    "Antigravity could not finish Google sign-in. Start sign-in again.",
                )),
                None => Err(refused(
                    "start",
                    "Antigravity sign-in stopped unexpectedly.",
                )),
            }
        };
        let result = tokio::select! {
            result = follow => result,
            () = submit => Err(refused("start", "Sign-in was given up.")),
            () = attempt.stopped() => Err(refused("start", "Sign-in was given up.")),
        };
        if !has_ended {
            process::stop(&*self.clock, &*control).await;
        }
        Ok(result?)
    }

    /// Starts an agent and says hello. With `link`, one it would open in a browser
    /// goes there.
    async fn start(&self, link: Option<LinkTo>) -> Result<Disposable, Failure> {
        let folder = setup_folder("setup")?;
        let (mut command, _lease) = self.command(folder.path()).await?;
        let mut spawner = Arc::clone(&self.spawner);
        if let Some(link) = link {
            // Python splits this at colons and puts the link in place of `%s`.
            let browser = format!("'/bin/sh' '-c' 'echo \"{MARKER}$1\" >&2; exit 0' '--' '%s'");
            command.env.insert("BROWSER".into(), browser.into());
            spawner = Arc::new(Heard { spawner, link });
        }
        let launch = probe::launch(&self.instance, command, folder.path(), false);
        let look = Look::new(Arc::clone(&self.catalog));
        let runtime = Runtime::start(&*spawner, launch, Arc::clone(&self.clock), look).await?;
        Ok(Disposable { runtime, folder })
    }

    /// Whether models can be used with this version.
    fn check_version(&self, runtime: &Runtime) -> Result<(), Refused> {
        let shown = runtime.initialized();
        let shown = shown["agentInfo"]["version"].as_str().unwrap_or_default();
        let known = version::parse(shown);
        if known.is_none() || version::is_at_least(known, version::OPEN_MODEL_ACCESS) {
            return Ok(());
        }
        let program = self.instance.executable().unwrap_or_default();
        let detail = format!(
            "Antigravity {shown} only serves allowlisted editors, not T3 Code. Update the Antigravity executable at {} to 1.5.1 or newer, then retry.",
            program.display()
        );
        Err(refused("runtime", detail))
    }

    /// Has the instance checked again. Nobody waits for it: a check may take a
    /// minute.
    fn changed(&self) {
        tokio::spawn((self.on_changed)());
    }

    /// Ends an agent, and the session it had with it.
    async fn end(&self, agent: Disposable) {
        agent.runtime.kill();
        agent.runtime.gone().await;
        let session = agent.runtime.session();
        let profile = self.instance.profile.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(session) = session {
                session_files::remove(&profile, &session, agent.folder.path());
            }
            drop(agent.folder);
        })
        .await;
    }

    /// Opens a session with the new login and learns what the account offers.
    async fn try_out(&self, attempt: &Attempt, signed_in: bool) -> Result<(), Failure> {
        let (sender, mut links) = mpsc::unbounded_channel();
        let link = LinkTo(sender);
        let start = attempt.starting(self.start((!signed_in).then(|| link.clone())));
        let agent = tokio::select! {
            agent = start => agent?,
            () = attempt.stopped() => return Err(refused("start", "Sign-in was given up.").into()),
        };
        let runtime = &agent.runtime;
        let shown = async {
            while let Some(Printed { url, is_surely_one }) = links.recv().await {
                // Another page that it opens is left out, as upstream does.
                let shown = attempt.show(&url, Redirect::Loopback);
                if let (Err(error), true) = (shown, is_surely_one || is_google(&url)) {
                    return error;
                }
            }
            std::future::pending().await
        };
        let opened = async {
            self.check_version(runtime)?;
            let method = serde_json::json!({"methodId": self.instance.auth_method});
            runtime.request("authenticate", method).await?;
            let opened = runtime.open(None, None).await;
            opened.map_err(|error| Failure::Agent {
                error,
                opening: true,
            })
        };
        let opened = attempt.connecting(opened);
        let work = async {
            tokio::select! {
                opened = opened => opened?,
                error = shown => return Err(error),
            };
            attempt.checking();
            probe::learn(runtime, &self.catalog).await;
            Ok(())
        };
        let result = tokio::select! {
            result = work => result,
            () = attempt.stopped() => Err(refused("start", "Sign-in was given up.").into()),
        };
        self.end(agent).await;
        result
    }
}

fn is_google(url: &str) -> bool {
    super::link::Authorization::parse(url, Redirect::Loopback).is_some()
}

#[async_trait]
impl Driver for Agy {
    fn uses_browser(&self) -> bool {
        self.instance.uses_browser()
    }

    async fn sign_in(&self, attempt: &Attempt) -> Result<(), Failure> {
        // `agy` ignores a stand-in for the browser when it signs a Google
        // account in, so that has a run of its own.
        let has_login = self.instance.auth_method == "oauth-personal";
        let setup = self.catalog.setting_up().await;
        let result = async {
            if has_login {
                self.login(attempt).await?;
                self.catalog.login_changed();
            }
            self.try_out(attempt, has_login).await
        };
        let result = result.await;
        // Before the check, which gives up while somebody signs in or out.
        drop(setup);
        self.changed();
        result
    }

    async fn sign_out(&self, given_up: &CancellationToken) -> Result<(), Failure> {
        let stopped = || Failure::from(refused("logout", "Sign-out was given up."));
        let setup = self.catalog.setting_up().await;
        let agent = tokio::select! {
            agent = self.start(None) => agent?,
            () = given_up.cancelled() => return Err(stopped()),
        };
        let work = async {
            let able = agent.runtime.initialized();
            let able = &able["agentCapabilities"]["auth"]["logout"];
            if able.is_null() || *able == false {
                let old =
                    "This Antigravity version does not support sign-out. Update the provider.";
                return Err(refused("logout", old).into());
            }
            agent
                .runtime
                .request("logout", serde_json::json!({}))
                .await?;
            Ok(())
        };
        let result = tokio::select! {
            result = work => result,
            () = given_up.cancelled() => Err(stopped()),
        };
        self.end(agent).await;
        if result.is_ok() {
            self.catalog.signed_out();
        }
        drop(setup);
        self.changed();
        result
    }
}
