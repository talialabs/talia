//! What `talia pair` and `talia auth …` make and list: pairing codes and bearer
//! sessions for whoever owns the data (upstream's `EnvironmentAuth`, as
//! `cli/auth.ts` and `cli/pair.ts` use it). [`CommandSessions`] says who can do
//! this. Revoking goes through the HTTP API instead, so that a running server
//! closes what it has open.
//!
//! **What gives access**: [`CommandSessions::create_pairing_link`] makes a code
//! that signs a device in, and [`CommandSessions::issue_session`] a token that
//! is signed in. Each is in the answer, and the lists have neither. The code
//! also lies in clear in the database (`auth_pairing_links`), as upstream has
//! it, so a copy of the database holds it; the token does not.

use serde::Serialize;
use talia_contracts::{AuthEnvironmentScope as Scope, ServerAuthSessionMethod as Method};
use talia_prims::DateTimeUtc;

use crate::access::{DeviceRequest, TrustedDevice, waiting};
use crate::command_sessions::{CommandError, CommandSessions};
use crate::core::PAIRING_SUBJECT;
use crate::rows::{self, Client, DeviceType};

/// The subject of a session made by hand (`DEFAULT_SESSION_SUBJECT`).
const SESSION_SUBJECT: &str = "cli-issued-session";

/// A pairing code just made. No `Debug`: it holds the code.
pub struct NewPairingLink {
    pub id: String,
    pub credential: String,
    pub label: Option<String>,
    pub scopes: Vec<Scope>,
    pub expires_at: DateTimeUtc,
}

/// A code that can still be used, without the code.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingLink {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub scopes: Vec<Scope>,
    pub created_at: DateTimeUtc,
    pub expires_at: DateTimeUtc,
}

/// The devices that come in through Talia Connect.
pub struct ConnectDevices {
    /// Those that wait to be let in, each with the id of its code.
    pub waiting: Vec<(String, DeviceRequest)>,
    pub trusted: Vec<TrustedDevice>,
}

/// A session just issued. No `Debug`: it holds the token.
pub struct NewSession {
    pub session_id: String,
    pub token: String,
    pub method: Method,
    pub scopes: Vec<Scope>,
    pub subject: String,
    pub client: Client,
    pub expires_at: DateTimeUtc,
}

/// A session that is still good, without its token.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedSession {
    pub session_id: String,
    pub method: Method,
    pub scopes: Vec<Scope>,
    pub subject: String,
    pub client: Client,
    /// Only the server knows who is connected: a command always says no, as
    /// upstream's does.
    pub connected: bool,
    pub issued_at: DateTimeUtc,
    pub expires_at: DateTimeUtc,
    pub last_connected_at: Option<DateTimeUtc>,
}

impl CommandSessions {
    /// A code that one device can sign in with, once, for `ttl` millis or five
    /// minutes.
    pub async fn create_pairing_link(
        &self,
        scopes: Vec<Scope>,
        label: Option<String>,
        ttl: Option<i64>,
    ) -> Result<NewPairingLink, CommandError> {
        let code = self
            .0
            .write(move |core, tx| core.create_code(tx, PAIRING_SUBJECT, scopes, label, ttl))
            .await?;
        Ok(NewPairingLink {
            id: code.link.id,
            credential: code.credential,
            label: code.link.label,
            scopes: code.link.scopes,
            expires_at: code.link.expires_at,
        })
    }

    pub async fn pairing_links(&self) -> Result<Vec<PairingLink>, CommandError> {
        let links = self.0.read(|core, conn| core.listed_links(conn)).await?;
        Ok(links
            .into_iter()
            .map(|link| PairingLink {
                id: link.id,
                label: link.label,
                scopes: link.scopes,
                created_at: link.created_at,
                expires_at: link.expires_at,
            })
            .collect())
    }

    pub async fn connect_devices(&self) -> Result<ConnectDevices, CommandError> {
        let found = self
            .0
            .read(|core, conn| Ok((core.listed_links(conn)?, rows::devices(conn)?)));
        let (links, trusted) = found.await?;
        let waiting = links.into_iter().filter_map(|mut link| {
            let device = waiting(&mut link)?;
            Some((link.id, device))
        });
        Ok(ConnectDevices {
            waiting: waiting.collect(),
            trusted: trusted.into_iter().map(TrustedDevice::from).collect(),
        })
    }

    /// A bearer token of `scopes`, for `ttl` millis or thirty days.
    pub async fn issue_session(
        &self,
        scopes: Vec<Scope>,
        subject: Option<String>,
        label: Option<String>,
        ttl: Option<i64>,
    ) -> Result<NewSession, CommandError> {
        let subject = subject.unwrap_or_else(|| SESSION_SUBJECT.to_owned());
        let client = Client {
            label,
            device_type: DeviceType::Bot,
            ..Client::default()
        };
        let kept = (subject.clone(), client.clone());
        let (session_id, issued) = self
            .0
            .write(move |core, tx| core.issue_bearer(tx, &subject, scopes, client, None, ttl))
            .await?;
        let (subject, client) = kept;
        Ok(NewSession {
            session_id,
            token: issued.token,
            method: issued.method,
            scopes: issued.scopes,
            subject,
            client,
            expires_at: issued.expires_at,
        })
    }

    pub async fn sessions(&self) -> Result<Vec<ListedSession>, CommandError> {
        let sessions = self.0.read(|core, conn| core.listed_sessions(conn)).await?;
        Ok(sessions
            .into_iter()
            .map(|(session, connected)| ListedSession {
                session_id: session.id,
                method: session.method,
                scopes: session.scopes,
                subject: session.subject,
                client: session.client,
                connected,
                issued_at: session.issued_at,
                expires_at: session.expires_at,
                last_connected_at: session.last_connected_at,
            })
            .collect())
    }
}
