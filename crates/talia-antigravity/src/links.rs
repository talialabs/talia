//! Google's sign-in links in what `agy` prints
//! (`makeAntigravityStdoutTransform`, `makeAntigravityStderrHandler`).

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::authorization::{Authorization, Redirect};
use async_trait::async_trait;
use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::{Connection, ExitStatus, ProcessControl};
use talia_claude_cli::{Command, Spawner};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};

pub const GOOGLE: &str = "https://accounts.google.com/";
pub(crate) const SIGN_IN: &str = "Sign in to Antigravity in Settings before you continue.";
/// Before the link that the stand-in for a browser prints.
const MARKER: &str = "__TALIA_ANTIGRAVITY_AUTH_URL__";
/// Before the link that `agy` prints itself when it opens no browser.
const PRINTED: &str = "Open the following link to authenticate the ACP server: ";
/// Of a line of the agent's errors that may hold a link.
const MAX_LINE: usize = 16_384 + PRINTED.len() + 2;

/// The value of `BROWSER`: no browser opens on the server's machine, and the
/// link is printed among the agent's errors. Python splits this at colons and
/// puts the link in place of `%s`.
pub fn browser() -> String {
    format!("'/bin/sh' '-c' 'echo \"{MARKER}$1\" >&2; exit 0' '--' '%s'")
}

pub struct Printed {
    pub url: String,
    /// It is on the agent's own output, so it must be Google's sign-in.
    pub is_surely_one: bool,
}

/// Starts an agent and reads the links it prints. `agy` prints one among the
/// messages of its protocol, or, if it uses the stand-in for a browser, that
/// prints it as an error.
pub struct Heard {
    pub spawner: Arc<dyn Spawner>,
    pub link: Arc<dyn Fn(Printed) + Send + Sync>,
}

impl Spawner for Heard {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let (links, link) = (Links::default(), Arc::clone(&self.link));
        let errors = move |chunk: &str| {
            for url in links.read(chunk) {
                let is_surely_one = false;
                link(Printed { url, is_surely_one });
            }
            if let Some(stderr) = &stderr {
                stderr.stderr(chunk);
            }
        };
        let mut agent = self.spawner.spawn(command, Some(Arc::new(errors)))?;
        let (messages, rest) = tokio::io::duplex(64 * 1024);
        let output = std::mem::replace(&mut agent.stdout, Box::new(messages));
        tokio::spawn(without_links(output, rest, Arc::clone(&self.link)));
        Ok(agent)
    }
}

/// Passes `output` on to `rest`, except for the lines with a link.
async fn without_links(
    output: impl AsyncRead + Unpin,
    mut rest: DuplexStream,
    link: Arc<dyn Fn(Printed) + Send + Sync>,
) {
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
            link(Printed { url, is_surely_one });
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

/// Ends an agent that asks for a sign-in where nobody is there to see it. It
/// would wait for the browser. The error of its end then says [`SIGN_IN`].
pub struct SignedIn(pub Arc<dyn Spawner>);

struct Watched {
    control: Arc<dyn ProcessControl>,
    asked: Arc<OnceLock<()>>,
}

#[async_trait]
impl ProcessControl for Watched {
    fn pid(&self) -> Option<u32> {
        self.control.pid()
    }

    fn terminate(&self) {
        self.control.terminate();
    }

    fn kill(&self) {
        self.control.kill();
    }

    async fn wait(&self) -> ExitStatus {
        self.control.wait().await
    }

    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        self.control.gone()
    }

    async fn stderr_tail(&self) -> String {
        match self.asked.get() {
            Some(()) => SIGN_IN.to_owned(),
            None => self.control.stderr_tail().await,
        }
    }
}

impl Spawner for SignedIn {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let asked = Arc::new(OnceLock::new());
        let started: Arc<OnceLock<Arc<dyn ProcessControl>>> = Arc::default();
        let (is_asked, agent) = (Arc::clone(&asked), Arc::clone(&started));
        let heard = Heard {
            spawner: Arc::clone(&self.0),
            link: Arc::new(move |Printed { url, is_surely_one }| {
                // What it opens may be anything, such as the sign-in of a tool
                // that it runs. Only its own ends it, as in upstream.
                if is_surely_one || Authorization::parse(&url, Redirect::Loopback).is_some() {
                    let _ = is_asked.set(());
                    if let Some(agent) = agent.get() {
                        agent.kill();
                    }
                }
            }),
        };
        let connection = heard.spawn(command, stderr)?;
        let control = Arc::clone(&connection.control);
        // A link that came before this is seen here.
        if started.set(Arc::clone(&control)).is_ok() && asked.get().is_some() {
            control.kill();
        }
        Ok(Connection {
            control: Arc::new(Watched { control, asked }),
            ..connection
        })
    }
}
