//! The sign-ins to MCP servers that Codex runs itself
//! (`CodexAdapter.mcpSignIn`). The address a person pastes holds a code, so
//! nothing here logs it or repeats what Codex says about it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_model::ProviderThread;
use talia_prims::clock::{Clock, timeout};
use talia_provider::{McpSignIn, McpSignInError, oauth_callback_url};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::watch;
use url::Url;

use super::runtime::CodexSession;
use super::{DEADLINE, Failed, Shared, TEN_SECONDS, native_id};
use crate::adapter::protocol;

/// How long Codex may take to finish a sign-in whose address it was given, and
/// one it may not have been given.
const FINISH: Duration = Duration::from_secs(30);
const MISSED: Duration = Duration::from_secs(2);
/// More than a callback page has to say.
const ANSWER_LIMIT: u64 = 64 * 1024;

/// A sign-in Codex started, waiting for its callback page on this machine to be
/// opened.
pub(super) struct Pending {
    redirect_uri: String,
    state: String,
    /// What `mcpServer/oauthLogin/completed` said of the server.
    succeeded: watch::Sender<Option<bool>>,
}

fn refused(detail: impl Into<String>) -> McpSignInError {
    McpSignInError::Refused(detail.into())
}

/// What Codex refused or did not answer. Its words can hold a server's address
/// or what an authorization server replied, so they are neither shown nor
/// logged: only the kind of failure and Codex's code are.
fn failed(error: &Failed) -> McpSignInError {
    let kind = match error {
        Failed::Codex(_) => "codex",
        Failed::Adapter(_) => "adapter",
        Failed::Home(_) => "home",
        Failed::Refused(_) | Failed::GoalTooLong(_) => "refused",
        Failed::Retired => "retired",
        Failed::Unresponsive(_) | Failed::Late(_) => "no answer",
        Failed::Initialize => "initialize",
    };
    let code = error.refusal().map(|refusal| refusal.code);
    tracing::warn!(kind, ?code, "Codex did not do an MCP sign-in request");
    protocol("Failed to start a Codex MCP sign-in.").into()
}

fn native(thread: &ProviderThread) -> Result<&str, McpSignInError> {
    let missing = || protocol("The provider thread has no native Codex thread id.");
    native_id(thread).ok_or_else(|| missing().into())
}

/// Opens Codex's callback page, on this machine only; `true` when it answered.
/// No redirect is followed.
async fn visit(callback: &Url, clock: Arc<dyn Clock>) -> bool {
    let (Some(host), Some(port)) = (callback.host_str(), callback.port_or_known_default()) else {
        return false;
    };
    // Its listener speaks plain HTTP.
    if callback.scheme() != "http" {
        return false;
    }
    let v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
    let addresses = match host {
        "127.0.0.1" => vec![v4],
        "[::1]" => vec![v6],
        _ => vec![v4, v6],
    };
    let mut connected = None;
    for address in addresses {
        if let Ok(stream) = TcpStream::connect((address, port)).await {
            connected = Some(stream);
            break;
        }
    }
    let Some(mut codex) = connected else {
        return false;
    };
    let host = match callback.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let query = callback.query().map(|query| format!("?{query}"));
    let request = format!(
        "GET {}{} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n",
        callback.path(),
        query.unwrap_or_default()
    );
    if codex.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut answer = BufReader::new(codex.take(ANSWER_LIMIT));
    let mut status = Vec::new();
    let read = answer.read_until(b'\n', &mut status).await;
    if read.is_err() || !status.starts_with(b"HTTP/1.") {
        return false;
    }
    // Codex has the address. The rest of the page is read on the side, so that
    // it is not cut off while it answers.
    tokio::spawn(async move {
        let mut sink = tokio::io::sink();
        let rest = tokio::io::copy(&mut answer, &mut sink);
        let _ = timeout(&*clock, TEN_SECONDS, rest).await;
    });
    true
}

impl Shared {
    fn sign_ins(&self) -> std::sync::MutexGuard<'_, super::SignIns> {
        self.sign_ins.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `mcpServer/oauthLogin/completed`. The first word of a sign-in holds.
    pub(super) fn sign_in_completed(&self, params: &Value) {
        let name = params["name"].as_str().unwrap_or_default();
        let pending = self.sign_ins().get(name).cloned();
        if let (Some(pending), Some(success)) = (pending, params["success"].as_bool()) {
            pending.succeeded.send_if_modified(|said| {
                let first = said.is_none();
                if first {
                    *said = Some(success);
                }
                first
            });
        }
    }

    /// A request that reaches out to an MCP server: slow perhaps, which says
    /// nothing against the app-server.
    async fn reaching(&self, method: &'static str, params: Option<Value>) -> Result<Value, Failed> {
        let clock = &self.adapter.host.env.clock;
        let answer = self.client.request(method, params);
        match timeout(&**clock, DEADLINE, answer).await {
            Some(answer) => Ok(answer?),
            None => Err(Failed::Unresponsive(method)),
        }
    }

    /// `withLoadedThread`: Codex unloads a thread it has not heard of for a
    /// while, and then does not know it until it is resumed.
    pub(super) async fn with_loaded(
        self: &Arc<Self>,
        thread: &ProviderThread,
        native: &str,
        method: &'static str,
        params: Value,
    ) -> Result<Value, Failed> {
        match self.reaching(method, Some(params.clone())).await {
            Err(error) if error.is_thread_not_found() => {
                self.reload(thread, native).await?;
                self.reaching(method, Some(params)).await
            }
            answer => answer,
        }
    }

    async fn start_sign_in(
        self: &Arc<Self>,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Option<String>, McpSignInError> {
        let native = native(thread)?;
        // A notice can outlive its problem, as when another client signed the
        // server in.
        let asked = json!({
            "serverName": server, "threadId": native, "detail": "toolsAndAuthOnly",
        });
        let status = self.with_loaded(thread, native, "mcpServerStatus/list", asked);
        let connected = status.await.is_ok_and(|status| {
            let mut entries = status["data"].as_array().into_iter().flatten();
            entries.any(|entry| entry["runtimeStatus"] == "connected")
        });
        if connected {
            return Ok(None);
        }
        // With the thread, Codex connects the server there again once the
        // sign-in succeeds.
        let login = json!({ "name": server, "threadId": native });
        let answer = self.with_loaded(thread, native, "mcpServer/oauth/login", login);
        let answer = answer.await.map_err(|error| failed(&error))?;
        let url = answer["authorizationUrl"].as_str();
        let url = url.ok_or_else(|| protocol("Codex gave no sign-in page."))?;
        let unusable = || {
            refused(format!(
                "Codex returned a sign-in page for {server} that T3 Code can't open."
            ))
        };
        let page = Url::parse(url).map_err(|_| unusable())?;
        // Named twice, the browser and this server could each take another one.
        let param = |wanted: &str| {
            let mut found = page.query_pairs().filter(|(name, _)| name == wanted);
            match (found.next(), found.next()) {
                (value, None) => Ok(value.map(|(_, value)| value.into_owned())),
                _ => Err(unusable()),
            }
        };
        if let (Some(redirect_uri), Some(state)) = (param("redirect_uri")?, param("state")?) {
            let pending = Pending {
                redirect_uri,
                state,
                succeeded: watch::Sender::new(None),
            };
            self.sign_ins().insert(server.to_owned(), Arc::new(pending));
        }
        Ok(Some(url.to_owned()))
    }

    async fn complete_sign_in(
        &self,
        server: &str,
        callback_url: &str,
    ) -> Result<(), McpSignInError> {
        let pending = self.sign_ins().get(server).cloned();
        let pending =
            pending.ok_or_else(|| refused(format!("Start the sign-in to {server} again.")))?;
        let clock = &self.adapter.host.env.clock;
        let mut delivered = true;
        // A browser on this machine may already have opened Codex's callback
        // page.
        if pending.succeeded.borrow().is_none() {
            let callback = oauth_callback_url(callback_url, &pending.redirect_uri, &pending.state);
            let callback = callback.ok_or_else(|| {
                refused(
                    "That address isn't from this sign-in. Paste the address your browser went \
                     to after you approved.",
                )
            })?;
            let host = callback.host_str().unwrap_or_default();
            if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
                let host = match callback.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                };
                return Err(refused(format!(
                    "Codex takes this sign-in at {host}. Finish it in a browser that can reach \
                     that address."
                )));
            }
            // Codex listens on the machine it runs on, which may not be the
            // browser's. Its listener closes once a browser reached it, so a
            // refused request can still win.
            let visited = visit(&callback, Arc::clone(clock));
            delivered = timeout(&**clock, TEN_SECONDS, visited).await == Some(true);
        }
        let mut said = pending.succeeded.subscribe();
        let limit = if delivered { FINISH } else { MISSED };
        let succeeded = tokio::select! {
            said = timeout(&**clock, limit, said.wait_for(Option::is_some)) => {
                said.and_then(Result::ok).and_then(|said| *said)
            }
            () = self.ended.cancelled() => return Err(stopped()),
        };
        let succeeded = succeeded.ok_or_else(|| {
            let did = if delivered { "finish" } else { "take" };
            refused(format!(
                "Codex didn't {did} the sign-in to {server}. Start again."
            ))
        })?;
        {
            // A newer start may have replaced this sign-in while it finished.
            let mut sign_ins = self.sign_ins();
            let ours = (sign_ins.get(server)).is_some_and(|now| Arc::ptr_eq(now, &pending));
            if ours {
                sign_ins.remove(server);
            }
        }
        if !succeeded {
            return Err(refused(format!(
                "{server} didn't accept the sign-in. Start again."
            )));
        }
        Ok(())
    }
}

fn stopped() -> McpSignInError {
    talia_provider::AdapterError::SessionStopped {
        driver: crate::adapter::driver(),
    }
    .into()
}

#[async_trait]
impl McpSignIn for CodexSession {
    async fn start(
        &self,
        thread: &ProviderThread,
        server: &str,
    ) -> Result<Option<String>, McpSignInError> {
        self.shared().start_sign_in(thread, server).await
    }

    async fn complete(
        &self,
        _thread: &ProviderThread,
        server: &str,
        callback_url: &str,
    ) -> Result<(), McpSignInError> {
        self.shared().complete_sign_in(server, callback_url).await
    }

    /// Codex connects every loaded thread's servers again from their config,
    /// the thread-level entries of the gateway included.
    async fn reconnect(
        &self,
        _thread: &ProviderThread,
        server: &str,
    ) -> Result<(), McpSignInError> {
        // It connects the servers, which may take as long as a sign-in request.
        let shared = self.shared();
        let reloaded = shared.reaching("config/mcpServer/reload", None).await;
        reloaded.map(|_| ()).map_err(|_| {
            refused(format!(
                "Signed in, but {server} didn't reconnect. Restart the agent session to use it."
            ))
        })
    }
}
