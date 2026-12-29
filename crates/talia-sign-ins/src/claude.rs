//! Signing in to Claude: upstream's `ClaudeAuth.ts`.
//!
//! This runs the unmodified `claude auth login` and passes the code from
//! claude.ai to its input. It never reads or keeps Claude's credentials: that a
//! sign-in worked is the CLI's exit code and `claude auth status`. The code goes
//! nowhere but into that pipe, and what the CLI prints is only searched for the
//! link.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use notify::{RecursiveMode, Watcher as _};
use regex::Regex;
use talia_claude_cli::Env;
use talia_claude_cli::command::Command;
use talia_claude_cli::process::ProcessSpawner;
use talia_claude_cli::transport::{Connection, Spawner};
use talia_prims::{Clock, js};
use talia_watch::WatchThread;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use url::Url;

use crate::OnChanged;
use crate::flow::{
    Attempt, CallbackKind, CallbackMode, Interaction, Method, Refused, SignIn, refused,
};
use crate::process::stop;

/// For `claude auth status` and `claude auth logout`.
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the link the CLI opens may come after the one it prints.
const OPENED_GRACE: Duration = Duration::from_secs(1);
/// How often the link the CLI opens is looked for when it cannot be watched for.
const LOOK_AGAIN: Duration = Duration::from_millis(200);
const MAX_URL: usize = 16_384;
const MAX_CODE: usize = 4_096;
/// Of what `claude auth status` prints.
const MAX_STATUS: u64 = 64 * 1024;

pub struct ClaudeSignIn {
    pub binary: String,
    /// The environment of the instance's processes, with its config directory.
    pub env: Env,
    pub home: PathBuf,
    pub clock: Arc<dyn Clock>,
    /// Checks the instance again.
    pub on_changed: OnChanged,
    /// [`system_watcher`]; a test gives one that fails.
    pub watcher: NewWatcher,
}

/// Makes a watcher of the system that tells of each change it sees.
pub type NewWatcher = fn(mpsc::Sender<()>) -> notify::Result<notify::RecommendedWatcher>;

/// The system gives all of a user's programs together only so many watchers.
pub fn system_watcher(tell: mpsc::Sender<()>) -> notify::Result<notify::RecommendedWatcher> {
    notify::recommended_watcher(move |_| {
        // One that waits already is enough.
        let _ = tell.try_send(());
    })
}

/// How a change of the browser's directory is noticed.
enum Changes {
    /// The system tells of each.
    Told(mpsc::Receiver<()>),
    /// It could not be watched, so it is looked at, at intervals.
    Looked,
}

/// A link to one of Claude's own sign-in pages, and nothing else.
pub fn sign_in_url(text: &str) -> Option<&str> {
    let text = js::trim(text);
    if text.encode_utf16().count() > MAX_URL || text.chars().any(js::is_js_whitespace) {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let host = url.host_str()?;
    let ours = ["claude.ai", "claude.com", "anthropic.com"]
        .iter()
        .any(|ours| {
            let front = host.strip_suffix(ours);
            front.is_some_and(|front| front.is_empty() || front.ends_with('.'))
        });
    let plain = url.username().is_empty() && url.password().is_none_or(str::is_empty);
    (url.scheme() == "https" && plain && ours).then_some(text)
}

/// The first sign-in link in a line for a terminal.
pub fn printed_url(line: &str) -> Option<String> {
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b(?:\][^\x07\x1b]*(?:\x07|\x1b\\)|\[[0-9;?]*[ -/]*[@-~])")
            .expect("the pattern is valid")
    });
    let line = ESCAPE.replace_all(line, "");
    line.split(js::is_js_whitespace)
        .filter_map(|word| word.find("https://").map(|at| &word[at..]))
        .find_map(|link| {
            let link =
                link.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', '>', ']', '"', '\'']);
            sign_in_url(link).map(str::to_owned)
        })
}

/// Whether the page sends the browser back to a CLI that listens on its own
/// machine, rather than showing a code to paste.
pub fn returns_to_cli(url: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    let target = url.query_pairs().find(|(name, _)| name == "redirect_uri");
    let Some(target) = target.and_then(|(_, target)| Url::parse(&target).ok()) else {
        return false;
    };
    let host = target.host_str().unwrap_or_default().to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    target.scheme() == "http"
        && target.username().is_empty()
        && target.password().is_none_or(str::is_empty)
        && target.port() != Some(0)
        && matches!(host, "localhost" | "127.0.0.1" | "[::1]")
}

fn method(id: &str, name: &str, description: &str) -> Method {
    Method {
        id: id.to_owned(),
        account_email: None,
        can_remove: None,
        name: name.to_owned(),
        description: Some(description.to_owned()),
        kind: "agent",
    }
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r#"'"'"'"#))
}

/// Stands in for the browser: a program that writes down the link the CLI wants
/// to open, so that none ever opens on this machine.
struct Browser {
    /// Only the server's user can enter it.
    directory: tempfile::TempDir,
}

impl Browser {
    fn new() -> std::io::Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let directory = tempfile::Builder::new()
            .prefix("talia-claude-login-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let browser = Self { directory };
        let (whole, partial) = (
            quoted(&browser.link()),
            quoted(&browser.path("url.partial")),
        );
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(browser.program())?;
        write!(
            file,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {partial} && mv {partial} {whole}\n"
        )?;
        Ok(browser)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn program(&self) -> PathBuf {
        self.path("browser")
    }

    fn link(&self) -> PathBuf {
        self.path("url")
    }

    /// The link the CLI has opened.
    fn opened(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.link()).ok()?;
        text.lines().find_map(sign_in_url).map(str::to_owned)
    }

    /// Tells each time something changes in the directory, as long as `keeper`
    /// is there.
    async fn watch(
        &self,
        new: NewWatcher,
        keeper: &WatchThread<Option<notify::RecommendedWatcher>>,
    ) -> notify::Result<mpsc::Receiver<()>> {
        let (sender, receiver) = mpsc::channel(1);
        let directory = self.directory.path().to_owned();
        let made = keeper.put(move || {
            let mut watcher = new(sender)?;
            watcher.watch(&directory, RecursiveMode::NonRecursive)?;
            Ok(watcher)
        });
        made.await?;
        Ok(receiver)
    }
}

/// Reads what the CLI prints to its end and tells the first link in it.
async fn read_output(output: impl AsyncRead + Unpin, found: oneshot::Sender<String>) {
    let mut found = Some(found);
    let mut output = BufReader::new(output);
    let mut line = Vec::new();
    while output
        .read_until(b'\n', &mut line)
        .await
        .is_ok_and(|read| read > 0)
    {
        if let Some(url) = printed_url(&String::from_utf8_lossy(&line))
            && let Some(found) = found.take()
        {
            let _ = found.send(url);
        }
        line.clear();
    }
}

impl ClaudeSignIn {
    fn spawn(&self, args: &[&str], env: Env, cwd: &Path) -> Option<Connection> {
        let command = Command {
            program: self.binary.clone(),
            args: args.iter().map(|&arg| arg.to_owned()).collect(),
            env,
            cwd: Some(cwd.to_owned()),
        };
        // The error may quote what was started; the caller has its own words.
        ProcessSpawner::default().spawn(&command, None).ok()
    }

    /// Runs a short command to its end: whether it worked and what it printed.
    async fn run(&self, args: &[&str]) -> Option<(bool, Vec<u8>)> {
        let cli = self.spawn(args, self.env.clone(), &self.home)?;
        let Connection {
            stdin,
            stdout,
            control,
        } = cli;
        drop(stdin);
        let work = async {
            let mut kept = Vec::new();
            let mut stdout = stdout;
            let _ = (&mut stdout).take(MAX_STATUS).read_to_end(&mut kept).await;
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
            (control.wait().await.success(), kept)
        };
        // Dropping `control` ends one that takes too long.
        tokio::select! {
            result = work => Some(result),
            () = self.clock.sleep(STATUS_TIMEOUT) => None,
        }
    }

    async fn is_signed_in(&self) -> bool {
        let Some((true, status)) = self.run(&["auth", "status", "--json"]).await else {
            return false;
        };
        let status = serde_json::from_slice::<serde_json::Value>(&status);
        status.is_ok_and(|status| status["loggedIn"] == true)
    }

    /// The link to show, and whether the CLI opened it rather than printed it.
    /// `changes` of the browser's directory, if the link it opens is wanted.
    async fn link(
        &self,
        browser: &Browser,
        printed: oneshot::Receiver<String>,
        changes: Option<&mut Changes>,
    ) -> (String, bool) {
        let printed = async {
            match printed.await {
                Ok(url) => url,
                // The CLI is about to end.
                Err(_) => std::future::pending().await,
            }
        };
        let Some(changes) = changes else {
            return (printed.await, false);
        };
        let opened = async {
            loop {
                if let Some(url) = browser.opened() {
                    return url;
                }
                match changes {
                    Changes::Told(told) => {
                        if told.recv().await.is_none() {
                            std::future::pending::<()>().await;
                        }
                    }
                    Changes::Looked => self.clock.sleep(LOOK_AGAIN).await,
                }
            }
        };
        tokio::select! {
            url = opened => (url, true),
            // A CLI without a display may skip the browser.
            url = async {
                let url = printed.await;
                self.clock.sleep(OPENED_GRACE).await;
                url
            } => match browser.opened() {
                Some(opened) => (opened, true),
                None => (url, false),
            },
        }
    }

    /// Leads the person through a login that runs, until the CLI has ended.
    async fn follow(
        &self,
        cli: &mut Connection,
        browser: &Browser,
        attempt: &Attempt,
    ) -> Result<(), Refused> {
        // The person's browser runs here, so the page can send it back to the
        // CLI. Others are shown the page with a code.
        let on_this_machine = attempt.callback.mode == Some(CallbackMode::Server);
        let keeper = WatchThread::new(self.clock.clone());
        let mut changes = None;
        if on_this_machine {
            changes = Some(match browser.watch(self.watcher, &keeper).await {
                Ok(told) => Changes::Told(told),
                Err(error) => {
                    tracing::warn!(%error, "a sign-in link is looked for at intervals, as it cannot be watched for");
                    Changes::Looked
                }
            });
        }
        let (sender, printed) = oneshot::channel();
        let output = std::mem::replace(&mut cli.stdout, Box::new(tokio::io::empty()));
        let reading = tokio::spawn(read_output(output, sender));
        let _reading = tokio_util::task::AbortOnDropHandle::new(reading);

        let (url, opened) = tokio::select! {
            link = self.link(browser, printed, changes.as_mut()) => link,
            _ = cli.control.wait() => {
                return Err(refused("start", "Claude Code stopped before it showed a sign-in link."));
            }
        };
        let takes_code = !opened || !returns_to_cli(&url);
        let mut replies = attempt.ask(Interaction::Browser {
            id: attempt.id.clone(),
            url,
            requires_consent: false,
            accepts_callback: Some(takes_code),
            callback_kind: Some(CallbackKind::Code),
        });
        let exit = loop {
            let reply = tokio::select! {
                exit = cli.control.wait() => break exit,
                reply = replies.next() => reply,
            };
            let code = js::trim(reply.pasted());
            if code.is_empty()
                || code.encode_utf16().count() > MAX_CODE
                || code.chars().any(js::is_js_whitespace)
            {
                reply.answer(Err(refused(
                    "complete",
                    "Paste the code that claude.ai shows, then try again.",
                )));
                continue;
            }
            // A CLI that has closed its input is about to say so by ending.
            let _ = cli.stdin.write_all(format!("{code}\n").as_bytes()).await;
            let _ = cli.stdin.flush().await;
            attempt.verifying();
            reply.answer(Ok(()));
            break cli.control.wait().await;
        };
        attempt.verifying();
        if exit.success() {
            Ok(())
        } else {
            Err(refused(
                "start",
                "Claude Code could not finish sign-in. Start sign-in again.",
            ))
        }
    }
}

#[async_trait]
impl SignIn for ClaudeSignIn {
    async fn methods(&self) -> Result<Vec<Method>, Refused> {
        Ok(vec![
            method(
                "claudeai",
                "Claude subscription",
                "Use a Claude Pro, Max, Team, or Enterprise plan.",
            ),
            method(
                "console",
                "Anthropic Console",
                "Use API usage billing from an Anthropic Console account.",
            ),
            method("sso", "Single sign-on", "Use your organization's SSO."),
        ])
    }

    fn default_method(&self) -> Option<&str> {
        Some("claudeai")
    }

    async fn authenticate(&self, method: &str, attempt: &Attempt) -> Result<(), Refused> {
        let browser = Browser::new()
            .map_err(|_| refused("start", "Could not prepare Claude Code sign-in."))?;
        let mut env = self.env.clone();
        env.insert("BROWSER".into(), browser.program().into());
        let flag = format!("--{method}");
        let mut cli = self
            .spawn(&["auth", "login", &flag], env, browser.directory.path())
            .ok_or_else(|| refused("start", "Could not start Claude Code sign-in."))?;
        let result = tokio::select! {
            result = self.follow(&mut cli, &browser, attempt) => result,
            () = attempt.stopped() => {
                stop(&*self.clock, &*cli.control).await;
                Err(refused("start", "Sign-in was given up."))
            }
        };
        // However it ended, the CLI may have saved another account.
        (self.on_changed)().await;
        result?;
        let signed_in = tokio::select! {
            signed_in = self.is_signed_in() => signed_in,
            () = attempt.stopped() => false,
        };
        if signed_in {
            Ok(())
        } else {
            Err(refused(
                "start",
                "Claude Code did not report a signed-in account. Start sign-in again.",
            ))
        }
    }

    async fn logout(&self) -> Result<Option<String>, Refused> {
        let result = self.run(&["auth", "logout"]).await;
        (self.on_changed)().await;
        match result {
            Some((true, _)) => Ok(Some("Signed out of Claude Code.".to_owned())),
            _ => Err(refused("logout", "Could not sign out of Claude Code.")),
        }
    }
}
