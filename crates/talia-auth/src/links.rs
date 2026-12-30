//! Sessions and codes of MCP clients: a linked environment signs in here once
//! and calls `/mcp` and `/api/links/` from then on; an agent from outside (or
//! `t3 thread`) calls `/mcp` alone. `talia-peers` holds the sign-in itself
//! (OAuth); what is a rule of access is here.
//! Upstream: `EnvironmentAuth.ts` 1475-1514, 1708-1830.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use async_trait::async_trait;
use axum::http::request::Parts;
use rusqlite::Connection;
use talia_app::BodyDeadline;
use talia_contracts::{
    AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access, RuntimeMode,
    ServerAuthSessionMethod as Method,
};
use talia_prims::DateTimeUtc;
use talia_store::WriteTx;

use crate::core::{AGENT_SUBJECT, APPROVAL_SUBJECT, Code, Core, PAIRING_SUBJECT, later, live};
use crate::error::{AuthError, Result};
use crate::rows::{self, Client, DeviceType};
use crate::scopes;
use crate::service::Service;
use crate::{answer, request};

const DAY: i64 = 24 * 60 * 60 * 1000;
/// A link's session, from its last use (`MCP_CLIENT_SESSION_TTL`).
const LINK_TTL: i64 = 30 * DAY;
/// Its end is only moved when this much would be gained.
const RENEWAL_STEP: i64 = DAY;
/// In the name of a client that a linked server had a code made for, as upstream writes it
/// (`PeerClientPairing.ts`). Nothing else in the rows says it, and rows of before have it too. It
/// stays: the name of a code takes the place of what the client calls itself, and no session can
/// be renamed.
const VIA: &str = " · via ";
/// Long enough for a client to redeem a code this server handed to a link.
const CLIENT_CODE_TTL: i64 = 3 * 60 * 1000;

/// Another environment, signed in with its link (`McpClientSession`). In an
/// [`McpClient`] that is no link, the session of that client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedCaller {
    pub session_id: String,
    /// `T3 Code · <its name>`, as it registered.
    pub label: String,
    /// The most it may do here. The user chose it when linking.
    pub access: Access,
    pub expires_at: DateTimeUtc,
}

/// Anyone signed in to call `/mcp`: a linked environment, or a client such as
/// `t3 thread` that acts for the user (`McpClientSession`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpClient {
    /// Its session. Only a link's end moves with use.
    pub caller: LinkedCaller,
    /// Whether it is a link (`peerLink`).
    pub linked: bool,
}

/// Why a request does not come from a signed-in client. No text repeats a
/// credential.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum LinkRefused {
    #[error("no session of a signed-in client")]
    Credential,
    #[error("the session could not be checked")]
    Internal,
}

/// Why a code does not make a link (`ServerAuthMcpApprovalCodeError`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CodeRefused {
    #[error("That pairing code is unknown, expired, or already used.")]
    Unknown,
    #[error(
        "That pairing code cannot grant this access. It has not been used, so choose an access level it grants, or create a code with the standard scopes."
    )]
    InsufficientScope,
    #[error("Linking needs a plain pairing code, not an app approval code.")]
    ApprovalCode,
    #[error("The code could not be checked. Try again.")]
    Internal,
}

/// A session just made for a link. No `Debug`: it holds the token.
pub struct LinkSession {
    pub token: String,
    pub expires_at: DateTimeUtc,
}

/// A one-time code. No `Debug`: it holds the code.
pub struct LinkCode {
    pub credential: String,
    pub expires_at: DateTimeUtc,
}

/// A person's session that may approve a sign-in: it manages access, and it
/// may hand out only what it holds (`approvingSession`).
pub struct Approver {
    pub session_id: String,
    pub scopes: Vec<Scope>,
}

/// The accepting side of links and agents. `talia-auth` provides it.
#[async_trait]
pub trait LinkSessions: Send + Sync {
    /// The linked environment a request comes from, by its bearer token alone:
    /// cookies and tickets do not count. Each use keeps the link for longer.
    async fn authenticate(&self, parts: &Parts) -> Result<LinkedCaller, LinkRefused>;

    /// Whoever a request to `/mcp` comes from, a link or not, by its bearer
    /// token alone (`authenticateMcpClient`). Only `/mcp` lets in one that is
    /// no link: all else a link may do asks [`authenticate`](Self::authenticate).
    async fn authenticate_mcp(&self, parts: &Parts) -> Result<McpClient, LinkRefused> {
        let caller = self.authenticate(parts).await?;
        Ok(McpClient {
            caller,
            linked: true,
        })
    }

    /// Completes once the session of a [`LinkedCaller`] is revoked or expires,
    /// also if it already has (`awaitInvalidation`).
    async fn ended(&self, session: &str);

    /// Read it before a sign-in is approved and give it to
    /// [`issue`](Self::issue): "revoke all others" ends sign-ins under way too.
    fn revocations(&self) -> u64;

    /// Spends a code: one made for a link with this access, or a plain one
    /// whose scopes cover it.
    async fn spend_code(&self, code: &str, access: Access) -> Result<(), CodeRefused>;

    /// Makes the session of a link. `parts` are of the request that asks.
    async fn issue(
        &self,
        parts: &Parts,
        label: &str,
        access: Access,
        revocations: u64,
    ) -> Result<LinkSession, LinkRefused>;

    /// The session a request from a browser carries, if it may approve.
    async fn approver(&self, _parts: &Parts) -> Option<Approver> {
        None
    }

    /// Spends a code for an agent's sign-in: an `AUTO-…` one made for exactly
    /// this access, or a plain one whose scopes cover it
    /// (`consumeMcpApprovalCode`).
    async fn spend_approval_code(&self, _code: &str, _access: Access) -> Result<(), CodeRefused> {
        Err(CodeRefused::Unknown)
    }

    /// Makes the session of an agent that is no link: it gets into `/mcp` and
    /// nowhere else, and ends thirty days from now whether it is used or not.
    async fn issue_agent(
        &self,
        _parts: &Parts,
        _label: &str,
        _access: Access,
        _revocations: u64,
    ) -> Result<LinkSession, LinkRefused> {
        Err(LinkRefused::Credential)
    }

    /// Ends the session of an agent's or a link's token (`revokeMcpClientToken`).
    /// A token that is none ends nothing.
    async fn revoke(&self, token: &str) -> Result<(), LinkRefused>;

    /// A code another environment can link with, made for `caller`.
    async fn link_code(
        &self,
        caller: &LinkedCaller,
        access: Access,
        label: &str,
    ) -> Result<LinkCode, LinkRefused>;

    /// A code one client can pair with, made for `caller`: the standard scopes
    /// that are among `scopes`. `None` if that leaves none.
    async fn client_code(
        &self,
        caller: &LinkedCaller,
        scopes: &[Scope],
        label: &str,
    ) -> Result<Option<LinkCode>, LinkRefused>;

    /// What the list of clients calls a session (`clientSessionLabel`).
    async fn client_label(&self, session: &str) -> String;
}

/// `mcpClientScopes`.
pub(crate) fn scopes_of(access: Access) -> Vec<Scope> {
    let mut scopes = vec![Scope::OrchestrationRead];
    if access != Access::ReadOnly {
        scopes.push(Scope::OrchestrationOperate);
    }
    if access == Access::FullAccess {
        scopes.extend([Scope::SettingsWrite, Scope::SourceControlWrite]);
    }
    scopes
}

/// How far its agents may go; a read-only link runs none.
fn ceiling(access: Access) -> Option<RuntimeMode> {
    match access {
        Access::ReadOnly => None,
        Access::ApprovalRequired => Some(RuntimeMode::ApprovalRequired),
        Access::AutoAcceptEdits => Some(RuntimeMode::AutoAcceptEdits),
        Access::Auto => Some(RuntimeMode::Auto),
        Access::FullAccess => Some(RuntimeMode::FullAccess),
    }
}

fn access_of(scopes: &[Scope], ceiling: Option<RuntimeMode>) -> Access {
    if !scopes.contains(&Scope::OrchestrationOperate) {
        return Access::ReadOnly;
    }
    match ceiling {
        None | Some(RuntimeMode::ApprovalRequired) => Access::ApprovalRequired,
        Some(RuntimeMode::AutoAcceptEdits) => Access::AutoAcceptEdits,
        Some(RuntimeMode::Auto) => Access::Auto,
        Some(RuntimeMode::FullAccess) => Access::FullAccess,
    }
}

/// The subject of a code that only makes a link with this access.
fn code_subject(access: Access) -> String {
    format!("{APPROVAL_SUBJECT}peer-link:{}", access.as_str())
}

impl Core {
    /// The client a token of `/mcp` belongs to. The end written in a link's
    /// token is not the last word: its row's is.
    fn mcp_client(&self, conn: &Connection, token: &str) -> Result<McpClient> {
        let claims = self.signer.session(token)?;
        let session = self.check_claims(conn, &claims)?;
        if session.subject != AGENT_SUBJECT
            || session.method != Method::BearerAccessToken
            || session.proof_key.is_some()
        {
            return Err(AuthError::Invalid(
                "only an MCP client's session is accepted here",
            ));
        }
        let label = live(conn, &session.id, self.now())?.client.label;
        let caller = LinkedCaller {
            session_id: session.id,
            label: label.unwrap_or_else(|| "MCP client".to_owned()),
            access: access_of(&session.scopes, claims.rtc),
            expires_at: session.expires_at,
        };
        let linked = claims.plk == Some(1);
        Ok(McpClient { caller, linked })
    }

    /// Where the end of a link used now belongs, if it is worth moving there.
    fn renewed(&self, caller: &LinkedCaller) -> Option<DateTimeUtc> {
        let renewed = later(self.now(), LINK_TTL);
        (renewed.millis() - caller.expires_at.millis() >= RENEWAL_STEP).then_some(renewed)
    }

    fn renew(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        id: &str,
        expires_at: DateTimeUtc,
    ) -> Result<DateTimeUtc> {
        // It can have ended, or been moved by another use, since it was checked.
        let row = live(tx, id, self.now())?;
        if expires_at.millis() - row.expires_at.millis() < RENEWAL_STEP {
            return Ok(row.expires_at);
        }
        rows::extend_session(tx, id, expires_at)?;
        let changes = self.listed(tx, id)?.into_iter().collect();
        self.announce(tx, changes);
        Ok(expires_at)
    }

    /// Ends the session of `token`, if it is one of an MCP client.
    fn unlink(self: &Arc<Self>, tx: &mut WriteTx<'_>, token: &str) -> Result<()> {
        let ended = |claims| self.check_claims(tx, &claims);
        let session = match self.signer.session(token).and_then(ended) {
            Ok(session) => session,
            Err(error) if error.is_credential() => return Ok(()),
            Err(error) => return Err(error),
        };
        if session.subject == AGENT_SUBJECT && session.method == Method::BearerAccessToken {
            self.end_session(tx, &session.id)?;
        }
        Ok(())
    }

    /// Refuses a sign-in approved before the last "revoke all others". Ask
    /// inside the transaction that makes the session.
    fn unless_revoked_since(&self, revocations: u64) -> Result<()> {
        if self.revocations.load(Ordering::SeqCst) != revocations {
            return Err(AuthError::Invalid("all other sessions were revoked"));
        }
        Ok(())
    }

    /// `create_pairing_code` for a code that is only good for a link.
    pub(crate) fn create_link_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
        access: Access,
        label: Option<String>,
    ) -> Result<Code> {
        self.may_let_in(tx, caller)?;
        let scopes = scopes_of(access);
        self.create_code(tx, &code_subject(access), scopes, label, None)
    }
}

fn refused(error: AuthError) -> LinkRefused {
    if error.is_credential() {
        return LinkRefused::Credential;
    }
    tracing::error!(%error, "could not check or change a link's session");
    LinkRefused::Internal
}

impl Client {
    /// Whether a linked server had the code made that it was paired with. A person who names a
    /// link so is taken for one: it is then refused what it could have had, and never the reverse.
    pub(crate) fn is_via_link(&self) -> bool {
        let label = self.label.as_deref();
        label.is_some_and(|label| label.contains(VIA))
    }
}

/// The client of an MCP session, as the list of clients shows it.
fn bot(parts: &Parts, label: &str) -> Client {
    let mut client = request::client(parts);
    client.label = Some(label.to_owned());
    client.device_type = DeviceType::Bot;
    client
}

impl Service {
    /// Spends a code with every scope of `access` that is a plain one, or was
    /// made for `subject`.
    async fn spend(&self, code: &str, access: Access, subject: String) -> Result<(), CodeRefused> {
        let code = talia_prims::js::trim(code).to_owned();
        let spent = match self.auth() {
            Ok(auth) => {
                auth.write(move |core, tx| {
                    core.consume_all(tx, &code, &scopes_of(access), &subject)
                })
                .await
            }
            Err(error) => Err(error),
        };
        match spent {
            Ok(_) => Ok(()),
            Err(AuthError::ScopeNotGranted) => Err(CodeRefused::InsufficientScope),
            Err(error) if error.is_credential() => Err(CodeRefused::Unknown),
            Err(error) => {
                tracing::error!(%error, "could not check a sign-in's pairing code");
                Err(CodeRefused::Internal)
            }
        }
    }

    async fn link_write<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Arc<Core>, &mut WriteTx<'_>) -> Result<T> + Send + 'static,
    ) -> Result<T, LinkRefused> {
        self.auth()
            .map_err(refused)?
            .write(work)
            .await
            .map_err(refused)
    }
}

#[async_trait]
impl LinkSessions for Service {
    async fn authenticate(&self, parts: &Parts) -> Result<LinkedCaller, LinkRefused> {
        let client = self.authenticate_mcp(parts).await?;
        match client.linked {
            true => Ok(client.caller),
            false => Err(LinkRefused::Credential),
        }
    }

    async fn authenticate_mcp(&self, parts: &Parts) -> Result<McpClient, LinkRefused> {
        let token = request::bearer(parts).ok_or(LinkRefused::Credential)?;
        let auth = self.auth().map_err(refused)?;
        let mut client = auth
            .read(move |core, conn| core.mcp_client(conn, &token))
            .await
            .map_err(refused)?;
        // Another client's session ends when it was made to, used or not.
        if client.linked
            && let Some(expires_at) = auth.core.renewed(&client.caller)
        {
            let id = client.caller.session_id.clone();
            client.caller.expires_at = self
                .link_write(move |core, tx| core.renew(tx, &id, expires_at))
                .await?;
        }
        BodyDeadline::vouch_for(&parts.extensions);
        Ok(client)
    }

    async fn ended(&self, session: &str) {
        // Without a server nobody can have been let in.
        if let Ok(auth) = self.auth() {
            let changes = auth.core.changes.subscribe();
            auth.clone().ended(session.to_owned(), false, changes).await;
        }
    }

    fn revocations(&self) -> u64 {
        self.auth()
            .map(|auth| auth.core.revocations.load(Ordering::SeqCst))
            .unwrap_or_default()
    }

    async fn spend_code(&self, code: &str, access: Access) -> Result<(), CodeRefused> {
        if crate::core::is_approval_code(code) {
            return Err(CodeRefused::ApprovalCode);
        }
        self.spend(code, access, code_subject(access)).await
    }

    async fn approver(&self, parts: &Parts) -> Option<Approver> {
        let session = self.check(parts).await.ok()?;
        let holds = |scope| session.scopes.contains(&scope);
        // An agent's session is good for thirty days.
        if session.without_service {
            return None;
        }
        let may = holds(Scope::AccessWrite) && holds(Scope::OrchestrationRead);
        let mut scopes = session.scopes.clone();
        scopes.retain(|scope| session.may_give(*scope));
        may.then_some(Approver {
            session_id: session.id,
            scopes,
        })
    }

    async fn spend_approval_code(&self, code: &str, access: Access) -> Result<(), CodeRefused> {
        let subject = format!("{APPROVAL_SUBJECT}{}", access.as_str());
        self.spend(code, access, subject).await
    }

    async fn issue_agent(
        &self,
        parts: &Parts,
        label: &str,
        access: Access,
        revocations: u64,
    ) -> Result<LinkSession, LinkRefused> {
        let client = bot(parts, label);
        let (_, issued) = self
            .link_write(move |core, tx| {
                core.unless_revoked_since(revocations)?;
                let scopes = scopes_of(access);
                core.issue_bearer(tx, AGENT_SUBJECT, scopes, client, ceiling(access), None)
            })
            .await?;
        Ok(LinkSession {
            token: issued.token,
            expires_at: issued.expires_at,
        })
    }

    async fn issue(
        &self,
        parts: &Parts,
        label: &str,
        access: Access,
        revocations: u64,
    ) -> Result<LinkSession, LinkRefused> {
        let client = bot(parts, label);
        let issued = self
            .link_write(move |core, tx| {
                core.unless_revoked_since(revocations)?;
                core.issue_link(tx, scopes_of(access), client, ceiling(access))
            })
            .await?;
        Ok(LinkSession {
            token: issued.token,
            expires_at: issued.expires_at,
        })
    }

    async fn revoke(&self, token: &str) -> Result<(), LinkRefused> {
        let token = token.to_owned();
        self.link_write(move |core, tx| core.unlink(tx, &token))
            .await
    }

    async fn link_code(
        &self,
        caller: &LinkedCaller,
        access: Access,
        label: &str,
    ) -> Result<LinkCode, LinkRefused> {
        let (caller, label) = (caller.session_id.clone(), Some(label.to_owned()));
        let code = self
            .link_write(move |core, tx| core.create_link_code(tx, &caller, access, label))
            .await?;
        Ok(code.into())
    }

    async fn client_code(
        &self,
        caller: &LinkedCaller,
        scopes: &[Scope],
        label: &str,
    ) -> Result<Option<LinkCode>, LinkRefused> {
        let mut granted = scopes::standard();
        granted.retain(|scope| scopes.contains(scope));
        if granted.is_empty() {
            return Ok(None);
        }
        let label = if label.contains(VIA) {
            label.to_owned()
        } else {
            format!("{label}{VIA}{}", caller.label)
        };
        let (caller, label) = (caller.session_id.clone(), Some(label));
        let code = self
            .link_write(move |core, tx| {
                live(tx, &caller, core.now())?;
                core.create_code(tx, PAIRING_SUBJECT, granted, label, Some(CLIENT_CODE_TTL))
            })
            .await?;
        Ok(Some(code.into()))
    }

    async fn client_label(&self, session: &str) -> String {
        let id = session.to_owned();
        let found = match self.auth() {
            Ok(auth) => auth.read(move |_, conn| rows::session(conn, &id)).await,
            Err(error) => Err(error),
        };
        let client = found.ok().flatten().map(|row| row.client);
        let named = client.and_then(|client| {
            client.label.or_else(|| {
                let parts: Vec<String> = client.browser.into_iter().chain(client.os).collect();
                (!parts.is_empty()).then(|| parts.join(" on "))
            })
        });
        named.unwrap_or_else(|| "T3 Code client".to_owned())
    }
}

impl From<Code> for LinkCode {
    fn from(code: Code) -> Self {
        Self {
            credential: code.credential,
            expires_at: code.link.expires_at,
        }
    }
}

/// The body of a new code with a level (`AuthPairingCredentialResult`).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LevelCodeAnswer {
    id: String,
    credential: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    expires_at: DateTimeUtc,
    /// `peer-link`, or none for a code that approves an agent's sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    purpose: Option<&'static str>,
    access: Access,
}

pub(crate) fn code_answer(
    code: Code,
    access: Access,
    purpose: Option<&'static str>,
) -> axum::response::Response {
    answer::ok(&LevelCodeAnswer {
        id: code.link.id,
        credential: code.credential,
        label: code.link.label,
        expires_at: code.link.expires_at,
        purpose,
        access,
    })
}
