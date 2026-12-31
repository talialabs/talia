//! The session check other crates use, and the async side of [`Core`].

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use axum::http::request::Parts;
use axum::response::Response;
use rusqlite::Connection;
use serde_json::Value;
use talia_app::{BodyDeadline, ClientSession, HookError, Refusals, RpcError, Sender};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::Random;
use talia_store::{Store, WriteTx};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::{CancellationToken, DropGuard};
use url::Url;

use crate::changes::Change;
use crate::check::{Connection as Socket, SessionCheck, TicketUse};
use crate::connect::CONNECT_SUBJECT;
use crate::core::{Core, Verified};
use crate::dpop::{Failure, Looks};
use crate::error::{AuthError, Ended, Result};
use crate::outage::ConnectOutage;
use crate::rows::Session;
use crate::{answer, request, rows, scopes};

/// Makes the address a starting server prints. `talia-auth` provides it.
#[async_trait]
pub trait StartupPairing: Send + Sync {
    /// `<origin>/pair#token=<code>`: whoever opens it within five minutes, once,
    /// may do everything. Print it on the terminal and nowhere else: neither
    /// the log nor a browser's command line may have it.
    async fn pairing_url(&self, origin: &str) -> Result<String, HookError>;

    /// The same for a link that is meant for another device, as the one for a
    /// tunnel is. Its code is an ordinary pairing code with every right, so
    /// that a phone paired by it stays signed in. The startup code gives a
    /// device with a key one hour, as upstream does.
    async fn public_pairing_url(&self, origin: &str) -> Result<String, HookError>;
}

#[derive(Clone)]
pub(crate) struct Auth {
    pub store: Store,
    pub core: Arc<Core>,
}

impl Auth {
    /// Runs one of [`Core`]'s functions that only read.
    pub(crate) async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Core, &Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let core = Arc::clone(&self.core);
        self.store.read(move |conn| work(&core, conn)).await
    }

    /// Runs one of [`Core`]'s functions that write, in one transaction. It runs
    /// to its end even if the client leaves.
    pub(crate) async fn write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Arc<Core>, &mut WriteTx<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let core = Arc::clone(&self.core);
        self.store.write(move |tx| work(&core, tx)).await
    }

    async fn check_token(&self, token: &str) -> Result<Verified> {
        let claims = self.core.signer.session(token)?;
        self.read(move |core, conn| core.verify(conn, &claims))
            .await
    }

    /// Who sent a request, by its cookie or its `Authorization` header. A token
    /// bound to a key counts only in the `DPoP` scheme and with a proof by that
    /// key, which is then used up.
    pub(crate) async fn check(&self, parts: &Parts) -> Result<Verified> {
        let checked = self.credential(parts).await;
        self.checked(parts, checked)
    }

    /// Lets the body of a request that may be here take its time, and logs why
    /// a credential was refused.
    fn checked(&self, parts: &Parts, checked: Result<Verified>) -> Result<Verified> {
        let checked = checked.and_then(|session| {
            if request::via_home(parts) {
                if !session.is_of_account() {
                    return Err(AuthError::AccountOnly);
                }
                // A ticket made elsewhere may be good for anybody: here everybody could read it.
                if !session.is_proven() {
                    let why = "a ticket that is not bound, at the port at home";
                    return Err(AuthError::Proof(Failure::InvalidProof, why));
                }
            }
            Ok(session)
        });
        match &checked {
            Ok(session) => {
                BodyDeadline::vouch_for(&parts.extensions);
                if session.subject == CONNECT_SUBJECT {
                    self.keep_time();
                }
            }
            // Whoever shows nothing, as every page does before it is paired, is
            // not worth a line.
            Err(AuthError::Missing) => {}
            Err(error) => {
                // Perhaps it ended because the clock went back, which has to be written down.
                if matches!(error, AuthError::Ended(Ended::Expired)) {
                    self.keep_time();
                }
                self.note(&self.core.refused, parts, error);
            }
        }
        checked
    }

    /// Writes down the time once in a while (`outage.rs`). Nobody waits for it.
    fn keep_time(&self) {
        if self.core.time_is_due() {
            let core = Arc::clone(&self.core);
            drop(self.store.write(move |tx| -> Result<()> {
                core.keep_time(tx)
                    .inspect_err(|error| tracing::error!(%error, "could not note the time"))
            }));
        }
    }

    fn note(&self, refusals: &Refusals, parts: &Parts, error: &AuthError) {
        if let Some(reason) = error.reason() {
            let from = Sender::of(&parts.headers, &parts.extensions);
            refusals.note(&self.core.env.clock, reason, from);
        }
    }

    /// Logs why a session's token was not renewed.
    pub(crate) fn refused(&self, parts: &Parts, error: &AuthError) {
        self.note(&self.core.refused, parts, error);
    }

    /// Logs why a pairing code let nobody in.
    pub(crate) fn unpaired(&self, parts: &Parts, error: &AuthError) {
        self.note(&self.core.unpaired, parts, error);
    }

    async fn credential(&self, parts: &Parts) -> Result<Verified> {
        let credential = request::credential(parts, &self.core.cookies)
            .filter(|credential| !credential.token.is_empty())
            .ok_or(AuthError::Missing)?;
        let pages = self.core.setup.dev.as_deref();
        if credential.source.is_cookie() && !request::is_own_origin(parts, pages) {
            return Err(AuthError::Invalid("a page of another origin"));
        }
        let session = self.check_token(&credential.token).await?;
        let sent = request::dpop_token(parts);
        let unproven = |why| Err(AuthError::Proof(Failure::InvalidProof, why));
        match &session.proof_key {
            // To take such a token as a bearer token would undo what binding is for.
            Some(_) if sent.as_ref() != Some(&credential.token) => {
                return unproven("a bound token needs DPoP authorization");
            }
            Some(key) => {
                let proof = request::header(parts, "dpop");
                self.prove(parts, proof, key, &credential.token).await?;
            }
            None if sent.is_some() => {
                return unproven("DPoP authorization with a token that is not bound");
            }
            None => {}
        }
        Ok(session)
    }

    /// Takes the proof of a request for `token`, which is bound to `key`.
    async fn prove(
        &self,
        parts: &Parts,
        proof: Option<String>,
        key: &str,
        token: &str,
    ) -> Result<()> {
        let core = Arc::clone(&self.core);
        let proof = core.proof(parts, proof.as_deref(), Some(key), Some(token))?;
        let looks = parts.extensions.get::<Looks>();
        if looks.is_some_and(|looks| looks.used(&proof)) {
            return Ok(());
        }
        let taken = tokio::task::spawn_blocking(move || core.use_proof(&proof).map(|()| proof));
        let proof = taken.await.map_err(std::io::Error::from)??;
        self.core.prune_proofs();
        if let Some(looks) = looks {
            looks.note(&proof);
        }
        Ok(())
    }

    async fn check_upgrade(&self, parts: &Parts, route: TicketUse) -> Result<Verified> {
        let query = request::query(parts);
        let ticket = query
            .get("wsTicket")
            .filter(|ticket| !talia_prims::js::trim(ticket).is_empty());
        let Some(ticket) = ticket else {
            return self.check(parts).await;
        };
        // Vouched for only after the proof: a copied bound ticket is a stranger's.
        let checked = self.ticketed(parts, &query, ticket, route).await;
        self.checked(parts, checked)
    }

    /// Who a socket's ticket stands for. A bound one needs a proof by its key.
    async fn ticketed(
        &self,
        parts: &Parts,
        query: &BTreeMap<String, String>,
        ticket: &str,
        route: TicketUse,
    ) -> Result<Verified> {
        let claims = self.core.signer.ticket(ticket)?;
        let session = self
            .read(move |core, conn| core.verify_ticket(conn, &claims, route))
            .await?;
        if let Some(key) = &session.proof_key {
            // A socket cannot set headers, so its proof may travel in the query.
            let proof = request::header(parts, "dpop").or_else(|| query.get("dpop").cloned());
            if proof.as_deref().is_none_or(str::is_empty) {
                let why = "a bound ticket without a proof";
                return Err(AuthError::Proof(Failure::InvalidProof, why));
            }
            self.prove(parts, proof, key, ticket).await?;
        }
        Ok(session)
    }

    /// Completes when the session is revoked or expires. `changes` was
    /// subscribed before this reads the session, so nothing is missed between.
    ///
    /// A device whose sessions are short signs in again with its key while its
    /// socket stays open. The socket then goes on with the newest of these
    /// sessions, if that has all the rights the socket was opened with, and
    /// ends when any session it went by is revoked.
    pub(crate) async fn ended(self, id: String, mut changes: UnboundedReceiver<Change>) {
        let mut chain = vec![id];
        loop {
            let sessions = chain.clone();
            let read = self.read(move |core, conn| going_by(core, conn, &sessions));
            let left = match read.await {
                Ok(Some(GoingBy::For(left))) => left,
                Ok(Some(GoingBy::Another(id))) => {
                    chain.push(id);
                    continue;
                }
                Ok(None) => return,
                Err(error) => {
                    tracing::error!(%error, "could not check a session with an open socket");
                    return;
                }
            };
            // Either way the rows decide: an expiry may have moved.
            tokio::select! {
                () = removed(&mut changes, &chain) => {}
                () = self.core.env.clock.sleep(left) => {}
            }
        }
    }
}

/// How often a socket looks at the time whose session can go on without the account service, also
/// before it does: one that waited for the whole hour would sleep on past the end of the day after
/// the machine slept.
const LOOKS_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);

/// What an open socket goes by.
enum GoingBy {
    /// Its last session, for so long.
    For(std::time::Duration),
    /// A later session of the same key; its last one is over.
    Another(String),
}

/// `None` when the socket that went by `sessions`, the first of which opened
/// it, has to close.
fn going_by(core: &Core, conn: &Connection, sessions: &[String]) -> Result<Option<GoingBy>> {
    let now = core.now();
    let mut rows = Vec::with_capacity(sessions.len());
    for id in sessions {
        match rows::session(conn, id)?.filter(|row| row.revoked_at.is_none()) {
            Some(row) => rows.push(row),
            None => return Ok(None),
        }
    }
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return Ok(None);
    };
    // Nothing when it is over.
    let goes_on = |session: &Session| match core.is_without_service(conn, session) {
        Err(AuthError::Ended(_)) => Ok(None),
        found => found.map(|_| Some(())),
    };
    let left = u64::try_from(last.expires_at.millis() - now.millis()).unwrap_or_default();
    if left > 0 && goes_on(last)?.is_some() {
        let left = std::time::Duration::from_millis(left);
        // A machine that sleeps stops the wait and not the time.
        let left = match core.can_go_on(conn, last)? {
            true => left.min(LOOKS_AGAIN),
            false => left,
        };
        return Ok(Some(GoingBy::For(left)));
    }
    let next = rows::newest_session_of_key(conn, &first.id)?.filter(|next| {
        next.id != last.id
            && next.subject == first.subject
            && first.scopes.iter().all(|scope| next.scopes.contains(scope))
            && !sessions.contains(&next.id)
    });
    let Some(next) = next else {
        return Ok(None);
    };
    let next = goes_on(&next)?.map(|_| next);
    Ok(next.map(|next| GoingBy::Another(next.id)))
}

async fn removed(changes: &mut UnboundedReceiver<Change>, sessions: &[String]) {
    while let Some(change) = changes.recv().await {
        if matches!(&change, Change::SessionRemoved(id) if sessions.contains(id)) {
            return;
        }
    }
    // The server is gone; so is whoever would revoke.
    std::future::pending().await
}

/// An open socket, as long as it is kept.
struct Open {
    auth: Auth,
    id: String,
    _watch: DropGuard,
}

impl Drop for Open {
    fn drop(&mut self) {
        let core = Arc::clone(&self.auth.core);
        let id = std::mem::take(&mut self.id);
        // Runs although nobody waits for it, after the work submitted before.
        drop(self.auth.store.write(move |tx| -> Result<()> {
            core.socket_closed(tx, &id)
                .inspect_err(|error| tracing::error!(%error, "could not record a closed socket"))
        }));
    }
}

/// What the feature provides. It is empty until the start hook ran.
pub(crate) struct Service {
    pub auth: OnceLock<Auth>,
    pub random: Arc<dyn Random>,
    /// Missing in a server that has no Talia Connect.
    pub outage: OnceLock<Arc<dyn ConnectOutage>>,
}

impl Service {
    pub(crate) fn auth(&self) -> Result<&Auth> {
        self.auth.get().ok_or(AuthError::Starting)
    }

    fn let_in(&self, session: Verified, parts: &Parts) -> ClientSession {
        if session.without_service
            && let Some(auth) = self.auth.get()
        {
            auth.core.going_on.note(&session.id);
        }
        client_session(session, parts)
    }

    async fn upgrade(&self, parts: &Parts, route: TicketUse) -> Result<Verified> {
        self.auth()?.check_upgrade(parts, route).await
    }

    pub(crate) async fn check(&self, parts: &Parts) -> Result<Verified, Response> {
        let checked = match self.auth() {
            Ok(auth) => auth.check(parts).await,
            Err(error) => Err(error),
        };
        checked.map_err(|error| {
            answer::with_dpop_challenge(
                answer::refusal(self.random.as_ref(), &error, "internal_error"),
                request::asks_with_dpop(parts) && error.is_credential(),
            )
        })
    }
}

fn client_session(session: Verified, parts: &Parts) -> ClientSession {
    let (of_account, without_service) = (session.is_of_account(), session.without_service);
    // With it this server can be put into another account (`talia-connect`), which lasts.
    let withheld = session.without_service.then_some(Scope::RelayConfigure);
    let mut query = request::query(parts);
    query.remove("wsTicket");
    query.remove("dpop");
    let mut client = ClientSession {
        session_id: session.id,
        client_id: String::new(),
        scopes: session
            .scopes
            .into_iter()
            .filter(|scope| Some(*scope) != withheld)
            .map(|scope| scope.as_str().to_owned())
            .collect(),
        query,
    };
    client.set_route(talia_app::route_of(&parts.headers, request::peer(parts)));
    client.set_of_account(of_account);
    client.set_via_home(request::via_home(parts));
    client.set_lets_nobody_in(without_service);
    client
}

#[async_trait]
impl SessionCheck for Service {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        self.check(parts)
            .await
            .map(|session| self.let_in(session, parts))
    }

    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: talia_contracts::AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.has_scope(scope.as_str()) {
            Ok(session)
        } else {
            Err(answer::scope_required(self.random.as_ref(), scope))
        }
    }

    async fn authenticate_upgrade(
        &self,
        parts: &Parts,
        route: TicketUse,
    ) -> Result<ClientSession, Response> {
        self.upgrade(parts, route)
            .await
            .map(|session| self.let_in(session, parts))
            .map_err(|error| answer::refusal(self.random.as_ref(), &error, "internal_error"))
    }

    fn authorize(
        &self,
        session: &ClientSession,
        method: &str,
        payload: &Value,
    ) -> Result<(), RpcError> {
        scopes::authorize(session, method, payload)?;
        if session.is_via_home() && scopes::lets_in(method, payload) {
            return Err(scopes::unencrypted());
        }
        let goes_on = |auth: &Auth| auth.core.going_on.has(&session.session_id);
        if self.auth.get().is_some_and(goes_on) && scopes::lets_in(method, payload) {
            return Err(scopes::without_service());
        }
        Ok(())
    }

    async fn watched(&self, session: &ClientSession) -> Socket {
        let ended = CancellationToken::new();
        let Ok(auth) = self.auth() else {
            ended.cancel();
            return Socket::new(ended, ());
        };
        let changes = auth.core.changes.subscribe();
        let stop = CancellationToken::new();
        let watch = {
            let (auth, ended, stop) = (auth.clone(), ended.clone(), stop.clone());
            let id = session.session_id.clone();
            async move {
                tokio::select! {
                    () = auth.ended(id, changes) => ended.cancel(),
                    () = stop.cancelled() => {}
                }
            }
        };
        tokio::spawn(watch);
        Socket::new(ended, stop.drop_guard())
    }

    async fn connected(&self, session: &ClientSession) -> Socket {
        let ended = CancellationToken::new();
        let Ok(auth) = self.auth() else {
            // Nothing can have been authenticated yet.
            ended.cancel();
            return Socket::new(ended, ());
        };
        let id = session.session_id.clone();
        let changes = auth.core.changes.subscribe();
        let stop = CancellationToken::new();
        let watch = {
            let (auth, id, ended, stop) = (auth.clone(), id.clone(), ended.clone(), stop.clone());
            async move {
                tokio::select! {
                    () = auth.ended(id, changes) => ended.cancel(),
                    () = stop.cancelled() => {}
                }
            }
        };
        let open = Open {
            auth: auth.clone(),
            id: id.clone(),
            _watch: stop.drop_guard(),
        };
        // Not waited for: the upgrade is answered after this, and a long write
        // (the rewrite of a database) must not hold it up. Writes run in the
        // order they were submitted, so the close recorded on drop comes after.
        let core = Arc::clone(&auth.core);
        drop(auth.store.write(move |tx| -> Result<()> {
            core.socket_opened(tx, &id)
                .inspect_err(|error| tracing::error!(%error, "could not record an open socket"))
        }));
        tokio::spawn(watch);
        Socket::new(ended, open)
    }
}

#[async_trait]
impl StartupPairing for Service {
    async fn pairing_url(&self, origin: &str) -> Result<String, HookError> {
        let url = Url::parse(origin)?;
        let code = self
            .auth()?
            .write(|core, tx| core.create_startup_code(tx))
            .await?;
        Ok(with_code(url, &code.credential))
    }

    async fn public_pairing_url(&self, origin: &str) -> Result<String, HookError> {
        let url = Url::parse(origin)?;
        let code = self
            .auth()?
            .write(|core, tx| core.create_public_code(tx))
            .await?;
        Ok(with_code(url, &code.credential))
    }
}

/// The page that pairs with `code`, at the address of `url`.
fn with_code(mut url: Url, code: &str) -> String {
    url.set_path("/pair");
    if url.query().is_some() {
        let kept: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(name, _)| name != "token")
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect();
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept);
        }
    }
    url.set_fragment(Some(&format!("token={code}")));
    url.into()
}
