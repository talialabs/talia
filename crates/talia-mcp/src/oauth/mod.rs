//! The server's own OAuth client for the user's MCP servers
//! (`McpClientOAuth.ts`). It signs in (discovery, registration, PKCE, the
//! address the user pastes back), keeps the grant in the secret store and
//! renews it. A token leaves this module only for a server whose URL and OAuth
//! client are the ones it was granted for ([`grant::Grant::serves`]).
//!
//! **Everything that stores or sends a token is in this folder** (and in
//! `relay.rs`, which adds the access token to a request to that server).
//! Nothing here logs a token, a code, a secret or a URL.
//!
//! Work that spends something a server gives only once (a code, a rotated
//! refresh token) runs in a task of its own, so that a caller that hangs up
//! does not lose it. One lock per grant: one refresh at a time, and a sign-in
//! or sign-out waits for it.

mod grant;
mod wire;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest as _, Sha256};
use talia_prims::random::next_int_between;
use talia_prims::{Clock, Random};
use talia_provider::{McpServer, Secret};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use url::Url;

use self::grant::{Grant, Grants, key_of, url_of};
use self::wire::{Discovery, TokenFailure, Tokens, Wire};
use crate::outbound::Outbound;

/// A token is renewed this long before it expires.
const REFRESH_MARGIN_MS: f64 = 5.0 * 60_000.0;
/// The background refresh waits at least this long, so a short-lived or
/// unrefreshable token never spins.
const BACKGROUND_RETRY_MS: f64 = 60_000.0;
/// How long a started sign-in waits for its address.
const PENDING_TTL_MS: i64 = 10 * 60_000;
const DISCOVERY_TTL_MS: i64 = 10 * 60_000;

/// Why a sign-in or sign-out did not happen, in words safe to show: never a
/// URL with a code, a token or a secret.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub(crate) struct Failure {
    pub detail: String,
    /// Refused where the server sends its sign-in; no other client may sign it
    /// in either.
    pub untrusted: bool,
}

fn fail(detail: impl Into<String>) -> Failure {
    Failure {
        detail: detail.into(),
        untrusted: false,
    }
}

fn refuse_trust(server: &McpServer) -> Failure {
    Failure {
        detail: format!(
            "{} sends its sign-in to a server it doesn't trust. Set its OAuth issuer and token \
             endpoint to trust them.",
            server.name
        ),
        untrusted: true,
    }
}

/// A sign-in that waits for the address the user pastes back.
struct Pending {
    started_at: i64,
    configured_client: bool,
    state: String,
    verifier: String,
    redirect_uri: String,
    client_id: String,
    issued_client_secret: Option<String>,
    discovery: Discovery,
    url: String,
}

/// The refresh that waits for a grant to come near its expiry.
struct Background {
    server: McpServer,
    expires_at: f64,
    stop: CancellationToken,
}

#[derive(Default)]
struct Memory {
    pending: HashMap<String, Arc<Pending>>,
    discovered: HashMap<String, (i64, Option<Discovery>)>,
    /// Per grant, so one slow sign-in server never holds another's requests.
    locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Grants a refresh rotated that couldn't be saved yet; they stay the ones
    /// used until saved.
    unsaved: HashMap<String, Grant>,
    /// Sign-outs per server, so a start that began before one never publishes
    /// its attempt.
    sign_outs: HashMap<String, u64>,
    background: HashMap<String, Background>,
}

/// The server's clock and state folder, known once the server is put together.
pub(crate) struct Host {
    pub clock: Arc<dyn Clock>,
    pub state_dir: PathBuf,
}

pub(crate) struct OAuth {
    host: LazyLock<Host, Box<dyn FnOnce() -> Host + Send>>,
    random: Arc<dyn Random>,
    outbound: Outbound,
    memory: Mutex<Memory>,
    stop: CancellationToken,
    /// The tasks a shutdown waits for.
    tasks: TaskTracker,
}

impl OAuth {
    pub(crate) fn new(
        host: impl FnOnce() -> Host + Send + 'static,
        random: Arc<dyn Random>,
    ) -> Self {
        Self {
            host: LazyLock::new(Box::new(host)),
            random,
            outbound: Outbound::default(),
            memory: Mutex::default(),
            stop: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn grants(&self) -> Grants {
        Grants::new(&self.host.state_dir)
    }

    fn wire(&self) -> Wire<'_> {
        Wire {
            outbound: &self.outbound,
            clock: &self.host.clock,
        }
    }

    fn now(&self) -> i64 {
        self.host.clock.now_millis()
    }

    #[allow(clippy::cast_precision_loss, reason = "a time in milliseconds")]
    fn now_exact(&self) -> f64 {
        self.now() as f64
    }

    async fn locked(&self, key: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = Arc::clone(self.memory().locks.entry(key.to_owned()).or_default());
        lock.lock_owned().await
    }

    /// Stops the background refreshes and waits for what is being saved.
    pub(crate) async fn stop(&self) {
        self.stop.cancel();
        self.tasks.close();
        self.tasks.wait().await;
    }

    async fn discover(&self, url: &str) -> Option<Discovery> {
        let now = self.now();
        if let Some((at, value)) = self.memory().discovered.get(url)
            && now - at < DISCOVERY_TTL_MS
        {
            return value.clone();
        }
        let value = self.wire().discover(url).await;
        let found = (now, value.clone());
        self.memory().discovered.insert(url.to_owned(), found);
        value
    }

    /// Whether a server no grant is held for offers an OAuth sign-in.
    pub(crate) async fn offers_sign_in(&self, server: &McpServer) -> bool {
        match url_of(server) {
            Some(url) => self.discover(url).await.is_some(),
            None => false,
        }
    }

    /// Discovery is tried again the next time, in case the server comes back
    /// with OAuth.
    pub(crate) fn forget_discovery(&self, server: &McpServer) {
        if let Some(url) = url_of(server) {
            self.memory().discovered.remove(url);
        }
    }

    /// The page to approve on. Its redirect is a loopback address the user
    /// pastes back.
    pub(crate) async fn start(&self, server: &McpServer) -> Result<String, Failure> {
        let name = &server.name;
        let key = key_of(server);
        let sign_outs = self.memory().sign_outs.get(&key).copied();
        let Some(url) = url_of(server) else {
            return Err(fail(format!("{name} runs locally; it has no sign-in.")));
        };
        let Some(discovery) = self.discover(url).await else {
            return Err(fail(format!("{name} doesn't offer an OAuth sign-in.")));
        };
        if !grant::token_endpoint_trusted(server, &discovery.issuer, &discovery.token_endpoint) {
            return Err(refuse_trust(server));
        }
        // Nothing listens here: the user pastes back the address the browser
        // was sent to.
        let port = next_int_between(&*self.random, 20_000, 60_000);
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let registered = grant::configured_oauth(server).map(|oauth| oauth.client_id.as_str());
        let (client_id, issued_client_secret) = match (registered, &discovery.registration_endpoint)
        {
            (Some(client_id), _) => {
                if !grant::configured_issuer_allowed(server, &discovery.issuer) {
                    return Err(refuse_trust(server));
                }
                (client_id.to_owned(), None)
            }
            (None, Some(endpoint)) => match self.wire().register(endpoint, &redirect_uri).await {
                None => return Err(unreachable(name)),
                Some(None) => {
                    let detail = format!("{name} didn't register T3 Code as a client.");
                    return Err(fail(detail));
                }
                Some(Some(client)) => client,
            },
            (None, None) => {
                return Err(fail(format!(
                    "{name} needs a client you register with it. Add its client ID (and secret) to \
                     the server."
                )));
            }
        };
        let verifier = self.random_text::<32>();
        let state = self.random_text::<16>();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut authorization = discovery.authorization_endpoint.clone();
        let scope = discovery.scopes.join(" ");
        let mut params = vec![
            ("response_type", "code"),
            ("client_id", &client_id),
            ("redirect_uri", &redirect_uri),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("resource", url),
        ];
        if !discovery.scopes.is_empty() {
            params.push(("scope", &scope));
        }
        // Google issues a refresh token only when asked for offline access.
        if (authorization.host_str()).is_some_and(|host| host.ends_with("google.com")) {
            params.push(("access_type", "offline"));
            params.push(("prompt", "consent"));
        }
        set_params(&mut authorization, &params);
        let attempt = Pending {
            started_at: self.now(),
            configured_client: registered.is_some(),
            state,
            verifier,
            redirect_uri,
            client_id,
            issued_client_secret,
            discovery,
            url: url.to_owned(),
        };
        // Checked and published under one lock, so a sign-out can't land
        // between the two.
        let mut memory = self.memory();
        if memory.sign_outs.get(&key).copied() != sign_outs {
            return Err(fail(format!("Start the sign-in to {name} again.")));
        }
        memory.pending.insert(key, Arc::new(attempt));
        Ok(authorization.into())
    }

    fn random_text<const BYTES: usize>(&self) -> String {
        let mut bytes = [0; BYTES];
        self.random.fill(&mut bytes);
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// Finishes a sign-in with the address the browser was sent to.
    pub(crate) async fn complete(
        self: &Arc<Self>,
        server: &McpServer,
        callback_url: &str,
    ) -> Result<(), Failure> {
        let (this, server) = (Arc::clone(self), server.clone());
        let callback_url = callback_url.to_owned();
        let name = server.name.clone();
        // The code works once: what it gives is saved even if the caller has
        // gone.
        let task = (self.tasks).spawn(async move { this.finish(&server, &callback_url).await });
        task.await
            .unwrap_or_else(|_| Err(fail(format!("Couldn't finish the sign-in to {name}."))))
    }

    async fn finish(
        self: &Arc<Self>,
        server: &McpServer,
        callback_url: &str,
    ) -> Result<(), Failure> {
        let name = &server.name;
        let again = || fail(format!("Start the sign-in to {name} again."));
        let key = key_of(server);
        let attempt = self.memory().pending.get(&key).cloned();
        let current = |memory: &Memory, attempt: &Arc<Pending>| {
            let held = memory.pending.get(&key);
            held.is_some_and(|held| Arc::ptr_eq(held, attempt))
        };
        // The attempt must still be fresh, for the same URL, client and trusted
        // issuer.
        let Some(attempt) = attempt else {
            return Err(again());
        };
        if self.now() - attempt.started_at > PENDING_TTL_MS
            || Some(attempt.url.as_str()) != url_of(server)
            || !grant::grant_matches(
                server,
                attempt.configured_client,
                &attempt.client_id,
                &attempt.discovery.issuer,
                &attempt.discovery.token_endpoint,
            )
        {
            // A newer attempt stored meanwhile stays: only this one is stale.
            let mut memory = self.memory();
            if current(&memory, &attempt) {
                memory.pending.remove(&key);
            }
            return Err(again());
        }
        let code = callback_code(name, &attempt, callback_url)?;
        let secret = attempt.issued_client_secret.as_deref().or_else(|| {
            (attempt.configured_client)
                .then(|| grant::configured_secret(server))
                .flatten()
        });
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", attempt.redirect_uri.as_str()),
            ("code_verifier", attempt.verifier.as_str()),
            ("resource", attempt.url.as_str()),
        ];
        let tokens = self
            .wire()
            .token(
                &attempt.discovery.token_endpoint,
                &form,
                &attempt.client_id,
                secret,
                attempt.discovery.basic_auth_only,
            )
            .await
            .map_err(|failure| token_failure(name, &failure))?;
        let granted = Grant {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_at: tokens.expires_at,
            token_endpoint: attempt.discovery.token_endpoint.clone(),
            client_id: attempt.client_id.clone(),
            issued_client_secret: attempt.issued_client_secret.clone(),
            configured_client: attempt.configured_client.then_some(true),
            issuer: attempt.discovery.issuer.clone(),
            basic_auth: attempt.discovery.basic_auth_only.then_some(true),
            resource: attempt.url.clone(),
            url: attempt.url.clone(),
        };
        // Under the grant's lock: a refresh already running must not overwrite
        // the new grant. The attempt must still be the current one, or a
        // sign-out or a newer sign-in came meanwhile.
        let _held = self.locked(&key).await;
        if !current(&self.memory(), &attempt) {
            return Err(again());
        }
        if !self.grants().write(&key, &granted).await {
            return Err(fail(format!("Couldn't save the sign-in to {name}.")));
        }
        {
            let mut memory = self.memory();
            memory.unsaved.remove(&key);
            // A newer sign-in may have started while this one saved; leave its
            // attempt alone.
            if current(&memory, &attempt) {
                memory.pending.remove(&key);
            }
        }
        self.keep_fresh(&key, server, Some(&granted));
        Ok(())
    }

    /// The stored grant, if it may be used with the server as it is now.
    async fn stored(&self, key: &str, server: &McpServer) -> Option<Grant> {
        let held = self.memory().unsaved.get(key).cloned();
        let grant = match held {
            Some(grant) => Some(grant),
            None => self.grants().read(key).await,
        };
        grant.filter(|grant| grant.serves(server))
    }

    /// Drops a grant that is of no more use.
    async fn forget(&self, key: &str) {
        self.memory().unsaved.remove(key);
        if !self.grants().remove(key).await {
            tracing::warn!("a sign-in to an MCP server could not be removed");
        }
    }

    /// A token a request can carry now; one the server just refused is renewed
    /// first. `None`: no usable sign-in for the server's URL.
    pub(crate) async fn access_token(
        self: &Arc<Self>,
        server: &McpServer,
        refused: Option<&Secret>,
    ) -> Option<Secret> {
        let refused = refused.map(|token| token.reveal().to_owned());
        let grant = self.fresh(server, refused).await?;
        Some(Secret::new(grant.access_token))
    }

    /// The grant, refreshed when it is near its end or `refused` is its token.
    /// Waiting for the grant's lock ends with the caller; the refresh and the
    /// save do not.
    async fn fresh(self: &Arc<Self>, server: &McpServer, refused: Option<String>) -> Option<Grant> {
        let key = key_of(server);
        let held = self.locked(&key).await;
        let (this, server) = (Arc::clone(self), server.clone());
        let task = self.tasks.spawn(async move {
            let _held = held;
            let grant = this.renewed(&key, &server, refused.as_deref()).await;
            this.keep_fresh(&key, &server, grant.as_ref());
            grant
        });
        task.await.ok().flatten()
    }

    /// [`Self::fresh`] under the lock.
    async fn renewed(&self, key: &str, server: &McpServer, refused: Option<&str>) -> Option<Grant> {
        let grant = self.stored(key, server).await?;
        let unsaved = self.memory().unsaved.contains_key(key);
        if unsaved && self.grants().write(key, &grant).await {
            self.memory().unsaved.remove(key);
        }
        let now = self.now_exact();
        let rejected = refused == Some(grant.access_token.as_str());
        if !rejected && (grant.expires_at).is_none_or(|at| at - now > REFRESH_MARGIN_MS) {
            return Some(grant);
        }
        let Some(refresh_token) = grant.refresh_token.clone() else {
            // A token that still works lasts until it expires; then the user
            // signs in again.
            if !rejected && grant.expires_at.is_some_and(|at| at > now) {
                return Some(grant);
            }
            self.forget(key).await;
            return None;
        };
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.as_str()),
            ("resource", grant.resource.as_str()),
        ];
        let answer = self
            .wire()
            .token(
                &grant.token_endpoint,
                &form,
                &grant.client_id,
                grant.client_secret(server),
                grant.basic_auth == Some(true),
            )
            .await;
        match answer {
            Err(failure) => {
                // The request took time: the old token must still be good now.
                let after = self.now_exact();
                let usable = !rejected && grant.expires_at.is_some_and(|at| at > after);
                // Only a refused grant is forgotten; an outage keeps it for the
                // next try.
                if !usable && is_terminal(&failure) {
                    self.forget(key).await;
                }
                usable.then_some(grant)
            }
            Ok(Tokens {
                access_token,
                refresh_token: rotated,
                expires_at,
            }) => {
                let next = Grant {
                    access_token,
                    refresh_token: Some(rotated.unwrap_or(refresh_token)),
                    // A refresh without `expires_in` leaves no expiry, not the
                    // old token's.
                    expires_at,
                    ..grant
                };
                // The server may already have retired the old refresh token:
                // until the new grant is saved, it stays the one this process
                // uses.
                if self.grants().write(key, &next).await {
                    self.memory().unsaved.remove(key);
                } else {
                    self.memory().unsaved.insert(key.to_owned(), next.clone());
                    tracing::warn!(server = %server.name, "a renewed MCP sign-in could not be saved");
                }
                Some(next)
            }
        }
    }

    /// Refreshes a grant ahead of its expiry even while nothing calls the
    /// server, so a request rarely waits and an idle refresh token doesn't
    /// lapse. One per grant, timed to the newest; it ends when the grant can no
    /// longer be refreshed, and a sign-out stops it.
    fn keep_fresh(self: &Arc<Self>, key: &str, server: &McpServer, grant: Option<&Grant>) {
        let expires_at = grant
            .filter(|grant| grant.refresh_token.is_some())
            .and_then(|grant| grant.expires_at);
        let mut memory = self.memory();
        let Some(expires_at) = expires_at else {
            if let Some(old) = memory.background.remove(key) {
                old.stop.cancel();
            }
            return;
        };
        if let Some(known) = memory.background.get_mut(key)
            && known.expires_at.total_cmp(&expires_at).is_eq()
        {
            known.server = server.clone();
            return;
        }
        let stop = self.stop.child_token();
        let waiting = Background {
            server: server.clone(),
            expires_at,
            stop: stop.clone(),
        };
        if let Some(old) = memory.background.insert(key.to_owned(), waiting) {
            old.stop.cancel();
        }
        let ahead = Arc::clone(self).refresh_ahead(key.to_owned(), expires_at, stop);
        self.tasks.spawn(ahead);
    }

    fn refresh_ahead(
        self: Arc<Self>,
        key: String,
        expires_at: f64,
        stop: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            loop {
                let due = expires_at - REFRESH_MARGIN_MS - self.now_exact();
                let sleep = self.host.clock.sleep(background_wait(due));
                if stop.run_until_cancelled(sleep).await.is_none() {
                    return;
                }
                let server = (self.memory().background.get(&key))
                    .filter(|known| known.expires_at.total_cmp(&expires_at).is_eq())
                    .map(|known| known.server.clone());
                let Some(server) = server else {
                    return;
                };
                // Only an unchanged grant (the server was unreachable) is
                // retried here; a new one has its own refresh.
                let grant = self.fresh(&server, None).await;
                let same = (grant.and_then(|grant| grant.expires_at))
                    .is_some_and(|at| at.total_cmp(&expires_at).is_eq());
                if !same {
                    return;
                }
            }
        })
    }

    /// Whether a sign-in is held for this server at its current URL; reads only
    /// the store.
    pub(crate) async fn holds_token(&self, server: &McpServer) -> bool {
        let Some(grant) = self.stored(&key_of(server), server).await else {
            return false;
        };
        grant.refresh_token.is_some() || grant.expires_at.is_none_or(|at| at > self.now_exact())
    }

    /// Forgets the sign-in to the server, and any still waiting for its
    /// address, then does `then`. Both happen in a task of their own: a caller
    /// that goes away must not leave a rotated grant behind.
    pub(crate) async fn sign_out(
        self: &Arc<Self>,
        server: &McpServer,
        then: impl FnOnce() + Send + 'static,
    ) -> Result<(), Failure> {
        let (this, server) = (Arc::clone(self), server.clone());
        let name = server.name.clone();
        let task = self.tasks.spawn(async move {
            this.drop_grant(&server).await?;
            then();
            Ok(())
        });
        task.await
            .unwrap_or_else(|_| Err(fail(format!("Couldn't sign out of {name}."))))
    }

    async fn drop_grant(&self, server: &McpServer) -> Result<(), Failure> {
        let key = key_of(server);
        let _held = self.locked(&key).await;
        {
            let mut memory = self.memory();
            *memory.sign_outs.entry(key.clone()).or_default() += 1;
            memory.pending.remove(&key);
        }
        // Unlike a lapsed grant's cleanup, a sign-out the user asked for must
        // not pretend.
        if !self.grants().remove(&key).await {
            return Err(fail(format!("Couldn't sign out of {}.", server.name)));
        }
        // Only now: if the removal failed, a rotated grant held here is still
        // the current one.
        let mut memory = self.memory();
        memory.unsaved.remove(&key);
        if let Some(waiting) = memory.background.remove(&key) {
            waiting.stop.cancel();
        }
        Ok(())
    }
}

/// How long to wait for a grant due in `due` ms. A server may give any
/// lifetime; a day is as long as one wait needs to be.
fn background_wait(due: f64) -> Duration {
    Duration::try_from_secs_f64(due.max(BACKGROUND_RETRY_MS) / 1000.0)
        .unwrap_or(Duration::MAX)
        .min(Duration::from_secs(86_400))
}

fn unreachable(name: &str) -> Failure {
    fail(format!("Couldn't reach {name}'s sign-in server."))
}

fn token_failure(name: &str, failure: &TokenFailure) -> Failure {
    match failure {
        TokenFailure::Unreachable => unreachable(name),
        TokenFailure::Refused {
            code: "invalid_client",
            ..
        } => fail(format!(
            "{name} didn't accept the client. Check its client ID and secret."
        )),
        TokenFailure::Refused { code, .. } => {
            let code = match code.is_empty() {
                true => String::new(),
                false => format!(" ({code})"),
            };
            fail(format!(
                "{name} didn't accept the sign-in{code}. Start again."
            ))
        }
    }
}

/// Whether the grant itself is gone. A refused client is a settings problem:
/// fixing the client recovers the same grant.
fn is_terminal(failure: &TokenFailure) -> bool {
    matches!(
        failure,
        TokenFailure::Refused { status, code: "invalid_grant" }
            if matches!(status.as_u16(), 400 | 401)
    )
}

/// `searchParams.set` for each, in turn.
fn set_params(url: &mut Url, params: &[(&str, &str)]) {
    let mut pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    for (name, value) in params {
        let at = pairs.iter().position(|(known, _)| known == name);
        pairs.retain(|(known, _)| known != name);
        let pair = ((*name).to_owned(), (*value).to_owned());
        pairs.insert(at.unwrap_or(pairs.len()), pair);
    }
    url.query_pairs_mut().clear().extend_pairs(pairs);
}

/// The code of the address the user pasted, when it is this attempt's.
fn callback_code(name: &str, attempt: &Pending, pasted: &str) -> Result<String, Failure> {
    // A pasted address may lack its scheme.
    let pasted = pasted.trim();
    let parsed = Url::parse(pasted).or_else(|_| Url::parse(&format!("http://{pasted}")));
    let Ok(callback) = parsed else {
        return Err(fail(
            "That isn't an address. Paste the whole address from your browser.",
        ));
    };
    let param = |wanted: &str| {
        let mut pairs = callback.query_pairs();
        pairs
            .find(|(key, _)| key == wanted)
            .map(|(_, value)| value.into_owned())
    };
    let address = format!(
        "{}{}",
        callback.origin().ascii_serialization(),
        callback.path()
    );
    if address != attempt.redirect_uri || param("state").as_deref() != Some(&attempt.state) {
        return Err(fail(
            "That address isn't from this sign-in. Paste the address your browser went to after you \
             approved.",
        ));
    }
    match param("code") {
        Some(code) => Ok(code),
        None if param("error").as_deref() == Some("access_denied") => {
            Err(fail(format!("The sign-in to {name} was declined.")))
        }
        None => Err(fail(format!(
            "{name} didn't finish the sign-in. Start again."
        ))),
    }
}
