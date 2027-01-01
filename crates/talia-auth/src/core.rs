//! The rules, on an open database: issuing, checking and ending pairing codes
//! and sessions. Every function that writes runs inside one transaction, so
//! that a code is spent together with the session it buys, and "revoke all
//! others" comes wholly before or after it. Upstream takes a lock for that.
//! Upstream: `SessionStore.ts`, `PairingGrantStore.ts`, `EnvironmentAuth.ts`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

use axum::http::request::Parts;
use rusqlite::Connection;
use serde::Serialize;
use talia_app::Refusals;
use talia_contracts::{
    AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access, RuntimeMode,
    ServerAuthSessionMethod as Method,
};
use talia_kernel::Env;
use talia_prims::{DateTimeUtc, Random, js};
use talia_store::WriteTx;

use crate::changes::{Change, Changes};
use crate::check::TicketUse;
use crate::connect::CONNECT_SUBJECT;
use crate::desktop;
use crate::dpop::{self, Failure};
use crate::error::{AuthError, Ended, Result};
use crate::feature::Setup;
use crate::given;
use crate::outage::{GoingOn, Steady};
use crate::request::{self, CookieNames};
use crate::rows::{self, Client, Link, Session};
use crate::scopes;
use crate::token::{SessionClaims, SessionKind, Signer, TicketClaims, TicketKind};

pub(crate) const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
const SESSION_TTL: i64 = 30 * DAY;
/// A token bound to a key is short-lived; a session that renews lasts this long
/// from each renewal (`RENEWABLE_ACCESS_TOKEN_TTL`, `RENEWABLE_SESSION_WINDOW`).
const BOUND_TTL: i64 = 60 * MINUTE;
const RENEWAL_WINDOW: i64 = 30 * DAY;
/// How often the markers of old proofs are removed.
const PRUNE_EVERY: i64 = 60 * MINUTE;
const TICKET_TTL: i64 = 5 * MINUTE;
const CODE_TTL: i64 = 5 * MINUTE;

pub(crate) const CODE_ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const CODE_LENGTH: usize = 12;
const APPROVAL_CODES: [&str; 5] = ["READ", "SUPERVISED", "EDITS", "AUTO", "FULL"];

/// What a code for this level starts with (`MCP_APPROVAL_CODE_PREFIXES`).
fn approval_prefix(access: Access) -> &'static str {
    let [read, supervised, edits, auto, full] = APPROVAL_CODES;
    match access {
        Access::ReadOnly => read,
        Access::ApprovalRequired => supervised,
        Access::AutoAcceptEdits => edits,
        Access::Auto => auto,
        Access::FullAccess => full,
    }
}

const STARTUP_SUBJECT: &str = "administrative-bootstrap";
pub(crate) const PAIRING_SUBJECT: &str = "one-time-token";
/// Codes with one purpose: `mcp-approval:<access>` lets an agent sign in,
/// `mcp-approval:peer-link:<access>` a link.
pub(crate) const APPROVAL_SUBJECT: &str = "mcp-approval:";
/// Sessions of agents and links, which are only good for the MCP endpoint.
pub(crate) const AGENT_SUBJECT: &str = "mcp-client";
/// Sessions of upstream's development token, which talia does not have.
const DEVELOPMENT_SESSION: &str = "dev-auth-";

/// What a spent credential grants.
struct Grant {
    subject: String,
    scopes: Vec<Scope>,
    label: Option<String>,
    /// The code, for one that is written down.
    code: Option<String>,
}

/// Which ways in this server offers (`ServerAuthDescriptor`).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Descriptor {
    pub policy: &'static str,
    pub bootstrap_methods: &'static [&'static str],
    pub session_methods: [&'static str; 3],
    pub session_cookie_name: String,
    pub server_update_scope: &'static str,
}

pub(crate) struct Core {
    pub env: Env,
    pub random: Arc<dyn Random>,
    pub signer: Signer,
    pub setup: Setup,
    /// When this server started, in milliseconds.
    pub started: i64,
    pub cookies: CookieNames,
    pub descriptor: Descriptor,
    pub changes: Changes,
    /// The clock of [`crate::outage`].
    pub steady: Steady,
    pub going_on: GoingOn,
    /// Where the proofs used are written down.
    pub secrets: PathBuf,
    /// When the old ones were last removed, in millis.
    pub pruned: AtomicI64,
    /// How often "revoke all others" ran: a sign-in approved before it fails.
    pub revocations: AtomicU64,
    /// Bad credentials, for the log.
    pub refused: Refusals,
    /// Pairing codes that let nobody in, for the log.
    pub unpaired: Refusals,
}

/// A session a request showed a good token for.
#[derive(Clone, Debug)]
pub(crate) struct Verified {
    pub id: String,
    pub subject: String,
    pub method: Method,
    pub scopes: Vec<Scope>,
    pub expires_at: DateTimeUtc,
    /// The key its token is bound to: it is no good without a proof by it.
    pub proof_key: Option<String>,
    /// Whether it has `relay:configure` from a press on the switch of Talia Connect
    /// (`connect_right.rs`). Nobody writes that down: a token says for good what its session was
    /// made with, a renewed one too, and nothing but that press adds to the row.
    pub pressed: bool,
    /// Whether it goes on without the account service (`outage.rs`).
    pub without_service: bool,
}

impl Verified {
    /// Whether it is of a device that Talia Connect vouched for, and no good without its key.
    pub(crate) fn is_of_account(&self) -> bool {
        self.subject == CONNECT_SUBJECT && self.method == Method::DpopAccessToken
    }

    /// Whether what was shown for it is worth nothing to whoever read it along the way. A ticket
    /// that is not bound stands for a session that is.
    pub(crate) fn is_proven(&self) -> bool {
        self.proof_key.is_some()
    }

    /// Whether it may hand `scope` on to another client. What a press gave is for this one alone.
    pub(crate) fn may_give(&self, scope: Scope) -> bool {
        self.scopes.contains(&scope) && !(self.pressed && scope == Scope::RelayConfigure)
    }
}

/// A session just made. No `Debug`: it holds the token.
pub(crate) struct Issued {
    pub token: String,
    pub method: Method,
    pub scopes: Vec<Scope>,
    pub expires_at: DateTimeUtc,
}

/// A code just made. No `Debug`: it holds the code.
pub(crate) struct Code {
    pub link: Link,
    pub credential: String,
}

/// What sets a session apart from a browser's.
#[derive(Default)]
struct IssueKind {
    /// Of a linked environment, which keeps it by using it.
    link: bool,
    /// The most its agents may do.
    ceiling: Option<RuntimeMode>,
    /// Instead of thirty days, in millis.
    lifetime: Option<i64>,
    /// The key the token is bound to.
    key: Option<String>,
    /// The session renews, and lasts this long from now whatever its token.
    window: Option<i64>,
}

pub(crate) fn later(time: DateTimeUtc, millis: i64) -> DateTimeUtc {
    DateTimeUtc::from_millis(time.millis() + millis).unwrap_or(time)
}

/// A claim that was checked to be a date.
#[allow(clippy::cast_possible_truncation)]
fn date(claim: f64) -> Result<DateTimeUtc> {
    DateTimeUtc::from_millis(claim as i64).ok_or(AuthError::Invalid("invalid `exp` claim"))
}

/// The row of a session that is neither revoked nor expired.
pub(crate) fn live(conn: &Connection, id: &str, now: DateTimeUtc) -> Result<Session> {
    let row = rows::session(conn, id)?.ok_or(AuthError::Invalid("unknown session"))?;
    if row.revoked_at.is_some() {
        return Err(AuthError::Ended(Ended::Revoked));
    }
    if row.expires_at <= now {
        return Err(AuthError::Ended(Ended::Expired));
    }
    Ok(row)
}

pub(crate) fn replayed() -> AuthError {
    AuthError::Proof(Failure::Replay, "DPoP proof replayed")
}

fn refuse_agents(session: Verified) -> Result<Verified> {
    if session.subject == AGENT_SUBJECT {
        return Err(AuthError::Invalid("an agent's session outside /mcp"));
    }
    Ok(session)
}

fn is_code(text: &str) -> bool {
    text.len() == CODE_LENGTH
        && text
            .bytes()
            .all(|byte| CODE_ALPHABET.contains(&byte.to_ascii_uppercase()))
}

/// Whether this is a code to approve an agent's sign-in, such as `AUTO-…`.
pub(crate) fn is_approval_code(credential: &str) -> bool {
    js::trim(credential)
        .split_once('-')
        .is_some_and(|(level, code)| {
            is_code(code)
                && APPROVAL_CODES
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(level))
        })
}

/// Codes are read off a screen: case does not matter, nor grouping such as
/// `XXXX-XXXX-XXXX`. Anything else is taken as it is.
fn code_as_issued(credential: &str) -> String {
    let compact: String = credential
        .chars()
        .filter(|ch| *ch != '-' && !js::is_js_whitespace(*ch))
        .collect();
    if is_code(&compact) {
        return compact.to_ascii_uppercase();
    }
    if is_approval_code(credential) {
        js::trim(credential).to_ascii_uppercase()
    } else {
        credential.to_owned()
    }
}

impl Core {
    pub(crate) fn now(&self) -> DateTimeUtc {
        DateTimeUtc::now(self.env.clock.as_ref())
    }

    /// Publishes `changes` when `tx` commits, and never if it does not.
    pub(crate) fn announce(self: &Arc<Self>, tx: &mut WriteTx<'_>, changes: Vec<Change>) {
        let core = Arc::clone(self);
        tx.after_commit(move || {
            for change in &changes {
                if let Change::SessionRemoved(id) = change {
                    core.changes.forget(id);
                }
            }
            core.changes.publish(&changes);
        });
    }

    pub(crate) fn check_claims(
        &self,
        conn: &Connection,
        claims: &SessionClaims,
    ) -> Result<Verified> {
        let now = self.now();
        let row = rows::session(conn, claims.sid.as_str())?
            .ok_or(AuthError::Invalid("unknown session"))?;
        if row.revoked_at.is_some() {
            return Err(AuthError::Ended(Ended::Revoked));
        }
        // A peer link's token is never made anew, so only its row expires.
        let row_decides = claims.plk == Some(1);
        let token_expires_at = date(claims.exp)?;
        if (!row_decides && token_expires_at <= now) || row.expires_at <= now {
            return Err(AuthError::Ended(Ended::Expired));
        }
        let without_service = self.is_without_service(conn, &row)?;
        let has = |scopes: &[Scope]| scopes.contains(&Scope::RelayConfigure);
        Ok(Verified {
            without_service,
            pressed: has(&row.scopes) && !has(&claims.scopes),
            id: row.id,
            subject: claims.sub.clone(),
            method: claims.method,
            scopes: row.scopes,
            expires_at: if row_decides {
                row.expires_at
            } else {
                token_expires_at
            },
            proof_key: claims.jkt.clone(),
        })
    }

    pub(crate) fn verify(&self, conn: &Connection, claims: &SessionClaims) -> Result<Verified> {
        self.check_claims(conn, claims).and_then(refuse_agents)
    }

    pub(crate) fn verify_ticket(
        &self,
        conn: &Connection,
        claims: &TicketClaims,
        route: TicketUse,
    ) -> Result<Verified> {
        if claims.sid.as_str().starts_with(DEVELOPMENT_SESSION) {
            return Err(AuthError::Invalid("unknown session"));
        }
        let now = self.now();
        if date(claims.exp)? <= now {
            return Err(AuthError::Invalid("expired ticket"));
        }
        let row = live(conn, claims.sid.as_str(), now)?;
        let without_service = self.is_without_service(conn, &row)?;
        let session = refuse_agents(Verified {
            without_service,
            // A ticket does not say it. No route that takes one hands anything on.
            pressed: row.scopes.contains(&Scope::RelayConfigure),
            id: row.id,
            subject: row.subject,
            method: row.method,
            scopes: row.scopes,
            expires_at: row.expires_at,
            proof_key: claims.jkt.clone(),
        })?;
        if claims.aud.is_some_and(|issued_for| issued_for != route) {
            return Err(AuthError::Invalid("a ticket for the other kind of route"));
        }
        Ok(session)
    }

    /// `at_home`: it goes over the port where nothing encrypts it ([`request::via_home`]), and so is
    /// bound to `proof_key` whatever it is for.
    ///
    /// [`request::via_home`]: crate::request::via_home
    pub(crate) fn ticket(
        &self,
        session: &str,
        route: Option<TicketUse>,
        proof_key: Option<&str>,
        at_home: bool,
    ) -> Result<(String, DateTimeUtc)> {
        let now = self.now();
        let expires_at = later(now, TICKET_TTL);
        let token = self.signer.sign(&TicketClaims {
            v: 1,
            kind: TicketKind::Websocket,
            sid: session
                .to_owned()
                .try_into()
                .map_err(|_| AuthError::Claims)?,
            aud: route,
            // Upstream binds only a ticket for the socket that carries the commands.
            jkt: proof_key
                .filter(|_| at_home || route == Some(TicketUse::Rpc))
                .map(str::to_owned),
            iat: claim(now),
            exp: claim(expires_at),
        })?;
        Ok((token, expires_at))
    }

    fn issue(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        method: Method,
        subject: String,
        scopes: Vec<Scope>,
        client: Client,
        replaces: Option<&str>,
    ) -> Result<Issued> {
        let kind = IssueKind::default();
        self.issue_as(tx, method, subject, scopes, client, replaces, kind)
    }

    /// The session of a link, whose agents go as far as `ceiling`.
    pub(crate) fn issue_link(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        scopes: Vec<Scope>,
        client: Client,
        ceiling: Option<RuntimeMode>,
    ) -> Result<Issued> {
        let subject = AGENT_SUBJECT.to_owned();
        let method = Method::BearerAccessToken;
        let kind = IssueKind {
            link: true,
            ceiling,
            ..IssueKind::default()
        };
        self.issue_as(tx, method, subject, scopes, client, None, kind)
    }

    /// A session that is neither of a browser nor of a link: an agent's (subject
    /// [`AGENT_SUBJECT`]) as far as `ceiling`, or one of `lifetime` millis.
    pub(crate) fn issue_bearer(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        subject: &str,
        scopes: Vec<Scope>,
        client: Client,
        ceiling: Option<RuntimeMode>,
        lifetime: Option<i64>,
    ) -> Result<(String, Issued)> {
        let method = Method::BearerAccessToken;
        let kind = IssueKind {
            ceiling,
            lifetime,
            ..IssueKind::default()
        };
        let subject = subject.to_owned();
        let issued = self.issue_as(tx, method, subject, scopes, client, None, kind)?;
        let id = self.signer.session(&issued.token)?.sid.as_str().to_owned();
        Ok((id, issued))
    }

    #[allow(clippy::too_many_arguments)]
    fn issue_as(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        method: Method,
        subject: String,
        scopes: Vec<Scope>,
        client: Client,
        replaces: Option<&str>,
        kind: IssueKind,
    ) -> Result<Issued> {
        let now = self.now();
        let token_expires_at = later(now, kind.lifetime.unwrap_or(SESSION_TTL));
        let session = Session {
            id: self.env.uuids.v4(),
            subject,
            scopes,
            method,
            client,
            issued_at: now,
            expires_at: kind
                .window
                .map_or(token_expires_at, |window| later(now, window)),
            last_connected_at: None,
            revoked_at: None,
            without_service_until: None,
        };
        let id = session.id.clone();
        let token = self.signer.sign(&SessionClaims {
            v: 1,
            kind: SessionKind::Session,
            sid: id.try_into().map_err(|_| AuthError::Claims)?,
            sub: session.subject.clone(),
            scopes: session.scopes.clone(),
            method,
            jkt: kind.key.clone(),
            rtc: kind.ceiling,
            plk: kind.link.then_some(1),
            rnw: kind.window.map(|_| 1),
            iat: claim(now),
            exp: claim(token_expires_at),
        })?;
        let mut changes = Vec::new();
        if let Some(old) = replaces
            && rows::replace_session(tx, old, method, now)?
        {
            changes.push(Change::SessionRemoved(old.to_owned()));
            changes.extend(self.end_given_by(tx, &[old.to_owned()])?);
        }
        rows::insert_session(tx, &session, kind.key.as_deref())?;
        let issued = Issued {
            token,
            method,
            scopes: session.scopes.clone(),
            expires_at: token_expires_at,
        };
        changes.push(Change::SessionUpserted {
            session,
            connected: false,
        });
        self.announce(tx, changes);
        Ok(issued)
    }

    /// Spends a pairing code, or takes the desktop app's credential. `requested`
    /// must share a scope with it, and a code bound to a key needs `proof_key`
    /// to be that one; a request that is refused leaves the code as it was.
    fn consume(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        credential: &str,
        requested: Option<&[Scope]>,
        proof_key: Option<&str>,
    ) -> Result<Grant> {
        let now = self.now();
        // Before the database: it is not in it, and is not written as a code is.
        if let Some(app) = &self.setup.desktop
            && desktop::admits(app, credential, self.started, now.millis())
        {
            return Ok(Grant {
                subject: desktop::SUBJECT.to_owned(),
                scopes: scopes::administrative(),
                label: None,
                code: None,
            });
        }
        let credential = code_as_issued(credential);
        let link = match rows::consume_link(tx, &credential, requested, proof_key, now)? {
            Some(link) => {
                self.announce(tx, vec![Change::LinkRemoved(link.id.clone())]);
                link
            }
            None => self.why_not(tx, &credential, proof_key, |link| {
                requested.is_none_or(|wanted| wanted.iter().any(|one| link.scopes.contains(one)))
            })?,
        };
        Ok(Grant {
            subject: link.subject,
            scopes: link.scopes,
            label: link.label,
            code: Some(link.id),
        })
    }

    /// Spends a code that has every scope of `required`, or was made for `subject`.
    pub(crate) fn consume_all(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        credential: &str,
        required: &[Scope],
        subject: &str,
    ) -> Result<Link> {
        let credential = code_as_issued(credential);
        let now = self.now();
        if let Some(link) = rows::consume_link_with(tx, &credential, required, subject, now)? {
            // Codes with a purpose are not in the list clients see.
            if !link.subject.starts_with(APPROVAL_SUBJECT) {
                self.announce(tx, vec![Change::LinkRemoved(link.id.clone())]);
            }
            return Ok(link);
        }
        self.why_not(tx, &credential, None, |link| {
            required.iter().all(|one| link.scopes.contains(one))
        })
    }

    fn why_not(
        &self,
        conn: &Connection,
        credential: &str,
        proof_key: Option<&str>,
        grants: impl Fn(&Link) -> bool,
    ) -> Result<Link> {
        let now = self.now();
        let refused = |why| Err(AuthError::Invalid(why));
        let Some(link) = rows::link_by_credential(conn, credential)? else {
            return refused("unknown pairing code");
        };
        if link.revoked_at.is_some() {
            return refused("revoked pairing code");
        }
        if link.consumed_at.is_some() {
            return refused("used pairing code");
        }
        if link.expires_at <= now {
            return refused("expired pairing code");
        }
        if link.proof_key.is_some() && link.proof_key.as_deref() != proof_key {
            return refused("pairing code bound to a key");
        }
        if !grants(&link) {
            return Err(AuthError::ScopeNotGranted);
        }
        if link.needs_approval && !link.approved {
            return Err(AuthError::Waiting(link.id));
        }
        refused("pairing code for something else")
    }

    /// A pairing code for a browser session. `previous` is the token of the
    /// cookie the browser had: that session ends with this one's start.
    pub(crate) fn pair_browser(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        credential: &str,
        mut client: Client,
        previous: Option<&str>,
    ) -> Result<Issued> {
        let previous = match previous.map(|token| {
            let claims = self.signer.session(token)?;
            self.check_claims(tx, &claims)
        }) {
            Some(Ok(session)) if session.method == Method::BrowserSessionCookie => Some(session.id),
            Some(Err(error)) if !error.is_credential() => return Err(error),
            _ => None,
        };
        let link = self.consume(tx, credential, None, None)?;
        if link.label.is_some() {
            client.label = link.label;
        }
        let method = Method::BrowserSessionCookie;
        self.issue(
            tx,
            method,
            link.subject,
            link.scopes,
            client,
            previous.as_deref(),
        )
    }

    /// A pairing code for a token of its own, bound to the key that signed
    /// `proof` if one came with it. The inner error is a refusal that spends the
    /// code: the write is kept. A proof that had been used before is one, as
    /// upstream has it. So is `at_home`, the port for the devices of the account
    /// ([`talia_app::ViaHome`]), where no other code counts: nothing encrypts the
    /// way there, so whoever listened has such a code too.
    pub(crate) fn pair_token(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        credential: &str,
        mut client: Client,
        requested: Option<&[Scope]>,
        proof: Option<&dpop::Proof>,
        at_home: bool,
    ) -> Result<Result<Issued>> {
        let key = proof.map(|proof| proof.thumbprint.clone());
        // One that does not have what is asked of it is not spent, but was read there all the same.
        let wanted = requested.filter(|_| !at_home);
        let link = self.consume(tx, credential, wanted, key.as_deref())?;
        if at_home && (link.subject != CONNECT_SUBJECT || key.is_none()) {
            return Ok(Err(AuthError::AccountOnly));
        }
        // Remembered whether or not it had to ask, so that the devices already
        // in use stay in when somebody turns approval on, and are listed.
        if link.subject == CONNECT_SUBJECT
            && let Some(key) = &key
        {
            rows::trust_device(tx, key, &client, self.now())?;
            self.announce(tx, vec![Change::DevicesChanged]);
        }
        let mut scopes = match requested {
            None => link.scopes,
            Some(requested) => requested
                .iter()
                .copied()
                .filter(|scope| link.scopes.contains(scope))
                .collect(),
        };
        // It ended meanwhile, or may do less by now.
        let giver = match &link.code {
            Some(code) => self.giver(tx, code)?,
            None => None,
        };
        if let Some(giver) = &giver {
            scopes.retain(|scope| giver.scopes.contains(scope));
        }
        if scopes.is_empty() {
            return Err(AuthError::ScopeNotGranted);
        }
        if link.label.is_some() {
            client.label = link.label;
        }
        // Only plain pairing links renew. The code of the startup address and
        // every other keep their own lifetimes.
        let renewing = proof.filter(|_| link.subject == PAIRING_SUBJECT);
        if let Some(proof) = renewing
            && !self.record_proof(proof)?
        {
            return Ok(Err(replayed()));
        }
        let method = match proof {
            Some(_) => Method::DpopAccessToken,
            None => Method::BearerAccessToken,
        };
        // The desktop app signs in again and again: the session it had ends.
        if link.subject == desktop::SUBJECT {
            let ended = rows::replace_subject(tx, &link.subject, method, self.now())?;
            let mut changes = self.end_given_by(tx, &ended)?;
            changes.extend(ended.into_iter().map(Change::SessionRemoved));
            self.announce(tx, changes);
        }
        let ends = { link.code.clone() }.filter(|_| giver.is_some());
        let vouched = { link.code }.filter(|_| link.subject == CONNECT_SUBJECT);
        let vouched = vouched.zip(key.clone());
        let left = giver.map_or(i64::MAX, |giver| {
            giver.expires_at.millis() - self.now().millis()
        });
        let kind = IssueKind {
            lifetime: proof.map(|_| BOUND_TTL.min(left)),
            window: renewing.map(|_| RENEWAL_WINDOW.min(left)),
            key,
            ..IssueKind::default()
        };
        let issued = self.issue_as(tx, method, link.subject, scopes, client, None, kind)?;
        if let Some(code) = ends {
            let session = self.signer.session(&issued.token)?.sid;
            given::became(tx, &code, session.as_str())?;
        }
        if let Some((code, key)) = vouched {
            let session = self.signer.session(&issued.token)?.sid;
            self.yes_is_of(tx, &code, session.as_str(), &key)?;
        }
        Ok(Ok(issued))
    }

    /// A new token for a session that renews, asked for with its last one,
    /// expired or not, and a proof by its key. The session then lasts another
    /// thirty days.
    pub(crate) fn renew_token(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        token: &str,
        proof: &dpop::Proof,
    ) -> Result<Issued> {
        let claims = self.signer.session(token)?;
        // The token's own end does not matter here: the session's row does.
        if claims.rnw != Some(1) || claims.jkt.as_ref() != Some(&proof.thumbprint) {
            return Err(AuthError::Invalid("a token that cannot be renewed"));
        }
        let now = self.now();
        let row = live(tx, claims.sid.as_str(), now)?;
        // Before the proof is taken: one that is over with its giver is over.
        let giver = self.giver(tx, &row.id)?;
        let left = giver.map_or(i64::MAX, |giver| giver.expires_at.millis() - now.millis());
        self.use_proof(proof)?;
        if !rows::extend_session(tx, &row.id, later(now, RENEWAL_WINDOW.min(left)))? {
            return Err(AuthError::Invalid("a token that cannot be renewed"));
        }
        let expires_at = later(now, BOUND_TTL.min(left));
        let method = claims.method;
        let token = self.signed_again(token, now, expires_at)?;
        let change = self.listed(tx, &row.id)?;
        self.announce(tx, change.into_iter().collect());
        Ok(Issued {
            token,
            method,
            scopes: row.scopes,
            expires_at,
        })
    }

    /// The session with which this one, or what comes of this code, ends. An error when that is over.
    fn giver(&self, conn: &Connection, id: &str) -> Result<Option<Session>> {
        let by = given::giver(conn, id)?;
        by.map(|by| live(conn, &by, self.now())).transpose()
    }

    /// The name of the session of a token that was just issued, if it ends with another one.
    pub(crate) fn given_id(&self, conn: &Connection, token: &str) -> Result<Option<String>> {
        let id = self.signer.session(token)?.sid.as_str().to_owned();
        Ok(given::giver(conn, &id)?.map(|_| id))
    }

    /// Ends what these sessions gave.
    fn end_given_by(&self, tx: &WriteTx<'_>, sessions: &[String]) -> Result<Vec<Change>> {
        let ended = given::end_given_by(tx, sessions, self.now())?;
        Ok(ended.into_iter().map(Change::SessionRemoved).collect())
    }

    /// `token` with another life.
    pub(crate) fn signed_again(
        &self,
        token: &str,
        now: DateTimeUtc,
        expires_at: DateTimeUtc,
    ) -> Result<String> {
        self.signer.sign(&SessionClaims {
            iat: claim(now),
            exp: claim(expires_at),
            ..self.signer.session(token)?
        })
    }

    /// The proof a request came with, good but for whether it was used before
    /// ([`Self::use_proof`]).
    pub(crate) fn proof(
        &self,
        parts: &Parts,
        proof: Option<&str>,
        proof_key: Option<&str>,
        token: Option<&str>,
    ) -> Result<dpop::Proof> {
        let url = request::url_of(parts).ok_or(AuthError::Invalid("invalid DPoP request URL"))?;
        let expected = dpop::Expected {
            method: parts.method.as_str(),
            url: &url,
            now: self.now().millis().div_euclid(1000),
            key: proof_key,
            token,
        };
        dpop::verify(proof.unwrap_or_default(), &expected)
            .map_err(|(failure, why)| AuthError::Proof(failure, why))
    }

    /// False if the proof was recorded before. Writes a file.
    fn record_proof(&self, proof: &dpop::Proof) -> Result<bool> {
        let uuids = self.env.uuids.as_ref();
        Ok(dpop::record(&self.secrets, proof, self.now(), uuids)?)
    }

    /// Markers only pile up where proofs are taken, so that is where the old
    /// ones go: after the first proof since a start, then at most hourly. Call
    /// it after a proof was taken, within a tokio runtime; nobody waits.
    pub(crate) fn prune_proofs(self: &Arc<Self>) {
        let now = self.now();
        let last = self.pruned.load(Ordering::Relaxed);
        let due = now.millis() - last >= PRUNE_EVERY;
        let mine = due
            && self
                .pruned
                .compare_exchange(last, now.millis(), Ordering::Relaxed, Ordering::Relaxed)
                .is_ok();
        if mine {
            let core = Arc::clone(self);
            tokio::task::spawn_blocking(move || {
                if let Err(error) = dpop::prune(&core.secrets, now) {
                    tracing::warn!(%error, "could not remove old proof markers");
                }
            });
        }
    }

    /// Takes a proof that counts once. Writes a file.
    pub(crate) fn use_proof(&self, proof: &dpop::Proof) -> Result<()> {
        if self.record_proof(proof)? {
            Ok(())
        } else {
            Err(replayed())
        }
    }

    /// Twelve characters, each equally likely.
    pub(crate) fn random_code(&self) -> String {
        let mut code = String::with_capacity(CODE_LENGTH);
        while code.len() < CODE_LENGTH {
            let mut bytes = [0; CODE_LENGTH];
            self.random.fill(&mut bytes);
            // 256 is a multiple of 32, so no byte has to be thrown away.
            for byte in bytes {
                if code.len() < CODE_LENGTH {
                    code.push(char::from(CODE_ALPHABET[usize::from(byte) % 32]));
                }
            }
        }
        code
    }

    pub(crate) fn create_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        subject: &str,
        scopes: Vec<Scope>,
        label: Option<String>,
        ttl: Option<i64>,
    ) -> Result<Code> {
        let credential = self.random_code();
        self.insert_code(tx, credential, subject, scopes, label, ttl, None)
    }

    /// A code that approves one agent's sign-in at `access` and nothing else,
    /// such as `AUTO-…`. `caller` is checked again, as for a pairing code.
    pub(crate) fn create_approval_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
        access: Access,
        label: Option<String>,
        proof_key: Option<String>,
    ) -> Result<Code> {
        self.may_let_in(tx, caller)?;
        let credential = format!("{}-{}", approval_prefix(access), self.random_code());
        let subject = format!("{APPROVAL_SUBJECT}{}", access.as_str());
        let scopes = crate::links::scopes_of(access);
        self.insert_code(tx, credential, &subject, scopes, label, None, proof_key)
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        credential: String,
        subject: &str,
        scopes: Vec<Scope>,
        label: Option<String>,
        ttl: Option<i64>,
        proof_key: Option<String>,
    ) -> Result<Code> {
        let id = self.env.uuids.v4();
        let now = self.now();
        let link = Link {
            id,
            scopes,
            subject: subject.to_owned(),
            label,
            proof_key,
            created_at: now,
            expires_at: later(now, ttl.unwrap_or(CODE_TTL)),
            consumed_at: None,
            revoked_at: None,
            needs_approval: false,
            approved: false,
            requested_client: None,
        };
        self.keep_code(tx, link, credential)
    }

    pub(crate) fn keep_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        link: Link,
        credential: String,
    ) -> Result<Code> {
        rows::insert_link(tx, &link, &credential)?;
        // Codes with a purpose are not in the list clients see.
        if !link.subject.starts_with(APPROVAL_SUBJECT) {
            self.announce(tx, vec![Change::LinkUpserted(link.clone())]);
        }
        Ok(Code { link, credential })
    }

    /// A code for another device, or with `proof_key` for the caller's own at
    /// another address. `caller` is checked again in here: a session revoked a
    /// moment ago must not leave a code behind.
    pub(crate) fn create_pairing_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
        scopes: Vec<Scope>,
        label: Option<String>,
        proof_key: Option<String>,
    ) -> Result<Code> {
        self.may_let_in(tx, caller)?;
        // What a session gets for its own key does not outlast the one that it ends with itself.
        let ends = proof_key.is_some() && given::giver(tx, caller)?.is_some();
        let credential = self.random_code();
        let subject = PAIRING_SUBJECT;
        let code = self.insert_code(tx, credential, subject, scopes, label, None, proof_key)?;
        if ends {
            given::note(tx, &code.link.id, caller, self.now())?;
        }
        Ok(code)
    }

    /// A code for `key`, that of the caller's own device, to which the caller's session is not bound.
    /// What comes of it ends with that session ([`given`]).
    pub(crate) fn create_own_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
        scopes: Vec<Scope>,
        label: Option<String>,
        key: String,
    ) -> Result<Code> {
        self.may_let_in(tx, caller)?;
        let (credential, subject) = (self.random_code(), PAIRING_SUBJECT);
        let code = self.insert_code(tx, credential, subject, scopes, label, None, Some(key))?;
        given::note(tx, &code.link.id, caller, self.now())?;
        Ok(code)
    }

    /// The code in the address a starting server prints.
    pub(crate) fn create_startup_code(self: &Arc<Self>, tx: &mut WriteTx<'_>) -> Result<Code> {
        let ttl = self.startup_ttl();
        self.create_code(tx, STARTUP_SUBJECT, scopes::administrative(), None, ttl)
    }

    /// The code of a printed link that is meant for another device: the rights
    /// and life of the startup code, but a pairing code, which renews.
    pub(crate) fn create_public_code(self: &Arc<Self>, tx: &mut WriteTx<'_>) -> Result<Code> {
        let ttl = self.startup_ttl();
        self.create_code(tx, PAIRING_SUBJECT, scopes::administrative(), None, ttl)
    }

    /// A development server restarts often, and its address is kept open.
    fn startup_ttl(&self) -> Option<i64> {
        self.setup.development().then_some(DAY)
    }

    pub(crate) fn revoke_code(self: &Arc<Self>, tx: &mut WriteTx<'_>, id: &str) -> Result<bool> {
        let revoked = rows::revoke_link(tx, id, self.now())?;
        if revoked {
            self.announce(tx, vec![Change::LinkRemoved(id.to_owned())]);
        }
        Ok(revoked)
    }

    /// Stops trusting a device's key, and ends its sessions and its codes.
    pub(crate) fn revoke_device(self: &Arc<Self>, tx: &mut WriteTx<'_>, key: &str) -> Result<bool> {
        let now = self.now();
        let mut changes: Vec<Change> = rows::revoke_unspent_links_of_key(tx, key, now)?
            .into_iter()
            .map(Change::LinkRemoved)
            .collect();
        let removed = rows::remove_device(tx, key)?;
        if removed {
            changes.push(Change::DevicesChanged);
        }
        let sessions = rows::revoke_sessions_of_key(tx, key, now)?;
        let revoked = removed || !sessions.is_empty();
        changes.extend(self.end_given_by(tx, &sessions)?);
        changes.extend(sessions.into_iter().map(Change::SessionRemoved));
        self.announce(tx, changes);
        Ok(revoked)
    }

    /// Ends another client's session. A device let in by its key would come
    /// straight back, so the key goes too, unless the caller uses it as well.
    pub(crate) fn revoke_client(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
        target: &str,
    ) -> Result<bool> {
        let first = given::first(tx, target)?;
        let is_given = first != target;
        if caller == target && !is_given {
            return Err(AuthError::OwnSession);
        }
        if is_given {
            // Its own device lets go of one address, also after it was let in anew.
            let is_own = given::first(tx, caller)? == first
                || match rows::proof_key_of_session(tx, target)? {
                    Some(key) => given::has_key(tx, caller, &key)?,
                    None => false,
                };
            // One that nobody sees any more is not meant as the device.
            if is_own || self.listed(tx, target)?.is_none() {
                return self.end_session(tx, target);
            }
        }
        // Anybody else means the device, which would get another one from the first.
        let ended = is_given && self.end_client(tx, caller, &first)?;
        Ok(self.end_client(tx, caller, target)? || ended)
    }

    fn end_client(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
        target: &str,
    ) -> Result<bool> {
        if let Some(key) = rows::proof_key_of_session(tx, target)?
            && !given::has_key(tx, caller, &key)?
        {
            return self.revoke_device(tx, &key);
        }
        self.end_session(tx, target)
    }

    pub(crate) fn end_session(self: &Arc<Self>, tx: &mut WriteTx<'_>, id: &str) -> Result<bool> {
        let revoked = rows::revoke_session(tx, id, self.now())?;
        let mut changes = self.end_given_by(tx, &[id.to_owned()])?;
        if revoked {
            changes.push(Change::SessionRemoved(id.to_owned()));
        }
        self.announce(tx, changes);
        Ok(revoked)
    }

    /// Ends every way in but the caller's: codes, trusted devices, sessions.
    pub(crate) fn revoke_others(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
    ) -> Result<usize> {
        // Counted once the rows are gone for every reader, as upstream counts
        // last: whoever reads the new count can use none of them. The writer
        // takes no other job before the hook has run.
        let core = Arc::clone(self);
        tx.after_commit(move || {
            core.revocations.fetch_add(1, Ordering::SeqCst);
        });
        let now = self.now();
        let key = rows::proof_key_of_session(tx, caller)?;
        let mut changes: Vec<Change> = rows::revoke_unspent_links_except(tx, key.as_deref(), now)?
            .into_iter()
            .map(Change::LinkRemoved)
            .collect();
        if rows::remove_devices_except(tx, key.as_deref())? {
            changes.push(Change::DevicesChanged);
        }
        // Those that end with the caller's, or it with them, are of the same device.
        let keep = given::all_with(tx, caller)?;
        let sessions = rows::revoke_sessions_except(tx, &keep, now)?;
        let count = sessions.len();
        changes.extend(sessions.into_iter().map(Change::SessionRemoved));
        self.announce(tx, changes);
        Ok(count)
    }

    /// The session as the list of clients shows it, if it still does: one that
    /// has expired stays while it holds a socket.
    pub(crate) fn listed(&self, conn: &Connection, id: &str) -> Result<Option<Change>> {
        let connected = self.changes.is_connected(id);
        let now = self.now();
        let session = rows::session(conn, id)?
            .filter(|row| row.revoked_at.is_none() && (connected || row.expires_at > now));
        let session = session.map(|session| self.with_end(conn, session));
        Ok(session
            .transpose()?
            .map(|session| Change::SessionUpserted { session, connected }))
    }

    /// With how long it goes on without the account service, if it does.
    fn with_end(&self, conn: &Connection, mut session: Session) -> Result<Session> {
        if session.subject == CONNECT_SUBJECT {
            session.without_service_until = self.goes_on_until(conn, &session.id)?;
        }
        Ok(session)
    }

    pub(crate) fn socket_opened(self: &Arc<Self>, tx: &mut WriteTx<'_>, id: &str) -> Result<()> {
        if self.changes.socket_opened(id) {
            rows::set_connected(tx, id, self.now())?;
        }
        let change = self.listed(tx, id)?;
        self.announce(tx, change.into_iter().collect());
        Ok(())
    }

    pub(crate) fn socket_closed(self: &Arc<Self>, tx: &mut WriteTx<'_>, id: &str) -> Result<()> {
        self.changes.socket_closed(id);
        let change = self
            .listed(tx, id)?
            .unwrap_or_else(|| Change::SessionRemoved(id.to_owned()));
        self.announce(tx, vec![change]);
        Ok(())
    }

    /// The codes a client may see: not the startup address's, nor an agent's,
    /// nor a device's that was approved and only has to come back.
    pub(crate) fn listed_links(&self, conn: &Connection) -> Result<Vec<Link>> {
        let mut links = rows::active_links(conn, self.now())?;
        links.retain(|link| {
            !(link.needs_approval && link.approved)
                && link.subject != STARTUP_SUBJECT
                && !link.subject.starts_with(APPROVAL_SUBJECT)
        });
        Ok(links)
    }

    /// Those who can manage access first, then the connected, then the newest.
    pub(crate) fn listed_sessions(&self, conn: &Connection) -> Result<Vec<(Session, bool)>> {
        let connected = self.changes.connected();
        let mut sessions: Vec<(Session, bool)> =
            rows::active_sessions(conn, self.now(), &connected)?
                .into_iter()
                .map(|session| {
                    let connected = connected.contains(&session.id);
                    Ok((self.with_end(conn, session)?, connected))
                })
                .collect::<Result<_>>()?;
        sessions.sort_by_key(|(session, connected)| {
            (
                !session.scopes.contains(&Scope::AccessWrite),
                !connected,
                std::cmp::Reverse(session.issued_at),
            )
        });
        Ok(sessions)
    }
}

/// A time as a claim, in milliseconds.
#[allow(clippy::cast_precision_loss)]
fn claim(time: DateTimeUtc) -> f64 {
    time.millis() as f64
}

#[cfg(test)]
pub(crate) mod tests {
    use talia_app::ServerOptions;
    use talia_prims::UuidSource;
    use talia_store::{StateDir, Store};
    use tempfile::TempDir;

    use super::*;

    struct Fixed;

    impl UuidSource for Fixed {
        fn v4(&self) -> String {
            "00000000-0000-4000-8000-000000000001".to_owned()
        }
        fn v7(&self) -> String {
            self.v4()
        }
    }

    impl Random for Fixed {
        fn next_f64(&self) -> f64 {
            0.5
        }
        fn fill(&self, bytes: &mut [u8]) {
            bytes.fill(1);
        }
    }

    /// A core with a database of its own. Its ids are all the same: it is good for one session.
    pub(crate) async fn opened() -> (TempDir, Store, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDir::new(dir.path());
        let store = Store::open(talia_store::Options::new(state)).await.unwrap();
        let env = Env {
            clock: Arc::new(talia_prims::ManualClock::at(0)),
            uuids: Arc::new(Fixed),
        };
        let options = ServerOptions {
            host: None,
            port: 3773,
            base_dir: dir.path().to_owned(),
            state_dir: dir.path().to_owned(),
            cwd: dir.path().to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        };
        let setup = Setup {
            dev: None,
            desktop: None,
        };
        let core = crate::feature::core(env, Arc::new(Fixed), &options, setup, "env", &[7; 32]);
        (dir, store, Arc::new(core.unwrap()))
    }

    #[tokio::test]
    async fn revoke_all_others_is_counted_once_the_rows_are_gone() {
        let (_dir, store, core) = opened().await;
        let inside = Arc::clone(&core);
        let before = store
            .write(move |tx| {
                inside.revoke_others(tx, "caller")?;
                // A reader still finds every session now.
                Ok::<_, AuthError>(inside.revocations.load(Ordering::SeqCst))
            })
            .await
            .unwrap();
        assert_eq!(before, 0);
        assert_eq!(core.revocations.load(Ordering::SeqCst), 1);
    }
}
