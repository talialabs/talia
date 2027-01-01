//! The three auth tables, with upstream's statements. Upstream:
//! `persistence/AuthSessions.ts`, `AuthPairingLinks.ts`, `AuthConnectDevices.ts`.

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use rusqlite::{Connection, Row, named_params, params};
use serde::{Deserialize, Serialize};
use talia_contracts::{AuthEnvironmentScope as Scope, ServerAuthSessionMethod};
use talia_prims::DateTimeUtc;
use talia_store::{FromRow, Json, Query};

use crate::error::Result;

/// A time column: ISO text, which SQLite compares as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Time(pub DateTimeUtc);

impl FromSql for Time {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        DateTimeUtc::parse(value.as_str()?)
            .map(Time)
            .ok_or(FromSqlError::InvalidType)
    }
}

impl ToSql for Time {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.0.format_iso().into())
    }
}

struct Method(ServerAuthSessionMethod);

impl FromSql for Method {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?.to_owned();
        serde_json::from_value(text.into())
            .map(Method)
            .map_err(|error| FromSqlError::Other(Box::new(error)))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceType {
    Desktop,
    Mobile,
    Tablet,
    Bot,
    #[default]
    Unknown,
}

impl DeviceType {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Mobile => "mobile",
            Self::Tablet => "tablet",
            Self::Bot => "bot",
            Self::Unknown => "unknown",
        }
    }
}

impl FromSql for DeviceType {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?.to_owned();
        serde_json::from_value(text.into()).map_err(|error| FromSqlError::Other(Box::new(error)))
    }
}

/// What a client told about itself (`AuthClientMetadata`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Client {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    pub device_type: DeviceType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<String>,
}

/// A row of `auth_sessions`.
#[derive(Clone, Debug)]
pub(crate) struct Session {
    pub id: String,
    pub subject: String,
    pub scopes: Vec<Scope>,
    pub method: ServerAuthSessionMethod,
    pub client: Client,
    pub issued_at: DateTimeUtc,
    pub expires_at: DateTimeUtc,
    pub last_connected_at: Option<DateTimeUtc>,
    pub revoked_at: Option<DateTimeUtc>,
    /// In the list of clients only: it goes on while the account service is out, until then at most.
    pub without_service_until: Option<DateTimeUtc>,
}

const SESSION: &str = "SELECT session_id, subject, scopes, method, client_label, \
     client_ip_address, client_user_agent, client_device_type, client_os, client_browser, \
     issued_at, expires_at, last_connected_at, revoked_at FROM auth_sessions";

impl FromRow for Session {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let filled = |index| -> rusqlite::Result<Option<String>> {
            Ok(row
                .get::<_, Option<String>>(index)?
                .filter(|text| !text.is_empty()))
        };
        let time = |index| -> rusqlite::Result<Option<DateTimeUtc>> {
            Ok(row.get::<_, Option<Time>>(index)?.map(|time| time.0))
        };
        Ok(Self {
            id: row.get(0)?,
            subject: row.get(1)?,
            scopes: row.get::<_, Json<_>>(2)?.0,
            method: row.get::<_, Method>(3)?.0,
            client: Client {
                label: filled(4)?,
                ip_address: filled(5)?,
                user_agent: filled(6)?,
                device_type: row.get(7)?,
                os: filled(8)?,
                browser: filled(9)?,
            },
            issued_at: row.get::<_, Time>(10)?.0,
            expires_at: row.get::<_, Time>(11)?.0,
            last_connected_at: time(12)?,
            revoked_at: time(13)?,
            without_service_until: None,
        })
    }
}

pub(crate) struct Id(pub String);

impl FromRow for Id {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Id)
    }
}

fn ids(rows: Vec<Id>) -> Vec<String> {
    rows.into_iter().map(|row| row.0).collect()
}

pub(crate) fn session(conn: &Connection, id: &str) -> Result<Option<Session>> {
    Ok(conn.first(&format!("{SESSION} WHERE session_id = ?1"), [id])?)
}

/// The session that was made last for the key of session `id`: that one itself
/// for a session without a key.
pub(crate) fn newest_session_of_key(conn: &Connection, id: &str) -> Result<Option<Session>> {
    Ok(conn.first(
        &format!(
            "{SESSION} WHERE session_id = ?1 OR proof_key_thumbprint = (SELECT \
             proof_key_thumbprint FROM auth_sessions WHERE session_id = ?1) \
             ORDER BY issued_at DESC, rowid DESC LIMIT 1"
        ),
        [id],
    )?)
}

pub(crate) fn insert_session(
    conn: &Connection,
    session: &Session,
    proof_key: Option<&str>,
) -> Result<()> {
    let client = &session.client;
    conn.run(
        "INSERT INTO auth_sessions (session_id, subject, scopes, method, client_label, \
         client_ip_address, client_user_agent, client_device_type, client_os, client_browser, \
         issued_at, expires_at, revoked_at, proof_key_thumbprint) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, NULL, ?13)",
        params![
            session.id,
            session.subject,
            Json(&session.scopes),
            session.method.as_str(),
            client.label,
            client.ip_address,
            client.user_agent,
            client.device_type.as_str(),
            client.os,
            client.browser,
            Time(session.issued_at),
            Time(session.expires_at),
            proof_key,
        ],
    )?;
    Ok(())
}

/// Ends the session a new one of the same method takes the place of.
pub(crate) fn replace_session(
    conn: &Connection,
    id: &str,
    method: ServerAuthSessionMethod,
    now: DateTimeUtc,
) -> Result<bool> {
    let changed = conn.run(
        "UPDATE auth_sessions SET revoked_at = ?1 WHERE session_id = ?2 AND method = ?3 \
         AND revoked_at IS NULL AND expires_at > ?1",
        params![Time(now), id, method.as_str()],
    )?;
    Ok(changed > 0)
}

/// Ends the good sessions of `subject` got by `method`, and says which.
pub(crate) fn replace_subject(
    conn: &Connection,
    subject: &str,
    method: ServerAuthSessionMethod,
    now: DateTimeUtc,
) -> Result<Vec<String>> {
    Ok(ids(conn.all(
        "UPDATE auth_sessions SET revoked_at = ?1 WHERE subject = ?2 AND method = ?3 \
         AND revoked_at IS NULL AND expires_at > ?1 RETURNING session_id",
        params![Time(now), subject, method.as_str()],
    )?))
}

pub(crate) fn set_scopes(conn: &Connection, id: &str, scopes: &[Scope]) -> Result<()> {
    conn.run(
        "UPDATE auth_sessions SET scopes = ?1 WHERE session_id = ?2 AND revoked_at IS NULL",
        params![Json(scopes), id],
    )?;
    Ok(())
}

/// Sessions that are good, and expired ones that still hold a socket.
pub(crate) fn active_sessions(
    conn: &Connection,
    now: DateTimeUtc,
    connected: &[String],
) -> Result<Vec<Session>> {
    Ok(conn.all(
        &format!(
            "{SESSION} WHERE revoked_at IS NULL AND (expires_at > ?1 \
             OR session_id IN (SELECT value FROM json_each(?2))) \
             ORDER BY issued_at DESC, session_id DESC"
        ),
        params![Time(now), Json(connected)],
    )?)
}

pub(crate) fn set_connected(conn: &Connection, id: &str, now: DateTimeUtc) -> Result<()> {
    conn.run(
        "UPDATE auth_sessions SET last_connected_at = ?1 \
         WHERE session_id = ?2 AND revoked_at IS NULL",
        params![Time(now), id],
    )?;
    Ok(())
}

pub(crate) fn revoke_session(conn: &Connection, id: &str, now: DateTimeUtc) -> Result<bool> {
    let changed = conn.run(
        "UPDATE auth_sessions SET revoked_at = ?1 WHERE session_id = ?2 AND revoked_at IS NULL",
        params![Time(now), id],
    )?;
    Ok(changed > 0)
}

pub(crate) fn revoke_sessions_except(
    conn: &Connection,
    keep: &[String],
    now: DateTimeUtc,
) -> Result<Vec<String>> {
    Ok(ids(conn.all(
        "UPDATE auth_sessions SET revoked_at = ?1 \
         WHERE session_id NOT IN (SELECT value FROM json_each(?2)) AND revoked_at IS NULL \
         RETURNING session_id",
        params![Time(now), Json(keep)],
    )?))
}

pub(crate) fn proof_key_of_session(conn: &Connection, id: &str) -> Result<Option<String>> {
    let row: Option<Id> = conn.first(
        "SELECT proof_key_thumbprint FROM auth_sessions \
         WHERE session_id = ?1 AND proof_key_thumbprint IS NOT NULL",
        [id],
    )?;
    Ok(row.map(|row| row.0))
}

/// Whether the key has a session that is neither revoked nor over.
pub(crate) fn has_session_of_key(conn: &Connection, key: &str, now: DateTimeUtc) -> Result<bool> {
    let row: Option<Id> = conn.first(
        "SELECT session_id FROM auth_sessions WHERE proof_key_thumbprint = ?1 \
         AND revoked_at IS NULL AND expires_at > ?2 LIMIT 1",
        params![key, Time(now)],
    )?;
    Ok(row.is_some())
}

pub(crate) fn revoke_sessions_of_key(
    conn: &Connection,
    key: &str,
    now: DateTimeUtc,
) -> Result<Vec<String>> {
    Ok(ids(conn.all(
        "UPDATE auth_sessions SET revoked_at = ?1 \
         WHERE proof_key_thumbprint = ?2 AND revoked_at IS NULL RETURNING session_id",
        params![Time(now), key],
    )?))
}

/// A row of `auth_pairing_links`, without its credential.
#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub id: String,
    pub scopes: Vec<Scope>,
    pub subject: String,
    pub label: Option<String>,
    pub proof_key: Option<String>,
    pub created_at: DateTimeUtc,
    pub expires_at: DateTimeUtc,
    pub consumed_at: Option<DateTimeUtc>,
    pub revoked_at: Option<DateTimeUtc>,
    /// Waits for someone to approve the device it is bound to.
    pub needs_approval: bool,
    pub approved: bool,
    pub requested_client: Option<Client>,
}

const LINK_COLUMNS: &str = "id, scopes, subject, label, proof_key_thumbprint, created_at, \
     expires_at, consumed_at, revoked_at, requires_connect_approval, \
     EXISTS (SELECT 1 FROM auth_connect_devices WHERE \
     auth_connect_devices.proof_key_thumbprint = auth_pairing_links.proof_key_thumbprint), \
     requested_client_json";

impl FromRow for Link {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let time = |index| -> rusqlite::Result<Option<DateTimeUtc>> {
            Ok(row.get::<_, Option<Time>>(index)?.map(|time| time.0))
        };
        Ok(Self {
            id: row.get(0)?,
            scopes: row.get::<_, Json<_>>(1)?.0,
            subject: row.get(2)?,
            label: row
                .get::<_, Option<String>>(3)?
                .filter(|label| !label.is_empty()),
            proof_key: row.get(4)?,
            created_at: row.get::<_, Time>(5)?.0,
            expires_at: row.get::<_, Time>(6)?.0,
            consumed_at: time(7)?,
            revoked_at: time(8)?,
            needs_approval: row.get(9)?,
            approved: row.get(10)?,
            requested_client: row.get::<_, Option<Json<_>>>(11)?.map(|json| json.0),
        })
    }
}

pub(crate) fn insert_link(conn: &Connection, link: &Link, credential: &str) -> Result<()> {
    conn.run(
        "INSERT INTO auth_pairing_links (id, credential, method, scopes, subject, label, \
         proof_key_thumbprint, requires_connect_approval, created_at, expires_at, consumed_at, \
         revoked_at) VALUES (?1, ?2, 'one-time-token', ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL)",
        params![
            link.id,
            credential,
            Json(&link.scopes),
            link.subject,
            link.label,
            link.proof_key,
            link.needs_approval,
            Time(link.created_at),
            Time(link.expires_at),
        ],
    )?;
    Ok(())
}

/// Moves the end of a session that was not revoked; false for one that was.
pub(crate) fn extend_session(conn: &Connection, id: &str, expires_at: DateTimeUtc) -> Result<bool> {
    let changed = conn.run(
        "UPDATE auth_sessions SET expires_at = ?1 WHERE session_id = ?2 AND revoked_at IS NULL",
        params![Time(expires_at), id],
    )?;
    Ok(changed > 0)
}

/// Spends a code for a link: `consume_link`, but every scope of `required` has
/// to be in it, and one made for `subject` counts too.
pub(crate) fn consume_link_with(
    conn: &Connection,
    credential: &str,
    required: &[Scope],
    subject: &str,
    now: DateTimeUtc,
) -> Result<Option<Link>> {
    Ok(conn.first(
        &format!(
            "UPDATE auth_pairing_links SET consumed_at = :now \
             WHERE credential = :credential AND revoked_at IS NULL AND consumed_at IS NULL \
             AND expires_at > :now \
             AND (subject NOT LIKE 'mcp-approval:%' OR subject = :subject) \
             AND proof_key_thumbprint IS NULL AND requires_connect_approval = 0 \
             AND NOT EXISTS (SELECT 1 FROM json_each(:required) AS required \
             WHERE required.value NOT IN \
             (SELECT value FROM json_each(auth_pairing_links.scopes))) \
             RETURNING {LINK_COLUMNS}"
        ),
        named_params! {
            ":now": Time(now),
            ":credential": credential,
            ":subject": subject,
            ":required": Json(required),
        },
    )?)
}

/// Spends a code, if it can be spent now: one statement, so that of two
/// requests with one code only one gets a row back. A code bound to a key is
/// only for who proved to hold `proof_key`; an agent's never matches. A code
/// that waits for approval counts once its device is trusted.
pub(crate) fn consume_link(
    conn: &Connection,
    credential: &str,
    requested: Option<&[Scope]>,
    proof_key: Option<&str>,
    now: DateTimeUtc,
) -> Result<Option<Link>> {
    Ok(conn.first(
        &format!(
            "UPDATE auth_pairing_links SET consumed_at = :now \
             WHERE credential = :credential AND revoked_at IS NULL AND consumed_at IS NULL \
             AND expires_at > :now AND subject NOT LIKE 'mcp-approval:%' \
             AND (proof_key_thumbprint IS NULL OR proof_key_thumbprint = :key) \
             AND (requires_connect_approval = 0 OR proof_key_thumbprint IN \
             (SELECT proof_key_thumbprint FROM auth_connect_devices)) \
             AND (:any OR EXISTS (SELECT 1 FROM json_each(:requested) AS requested \
             WHERE requested.value IN (SELECT value FROM json_each(auth_pairing_links.scopes)))) \
             RETURNING {LINK_COLUMNS}"
        ),
        named_params! {
            ":now": Time(now),
            ":credential": credential,
            ":key": proof_key,
            ":any": requested.is_none(),
            ":requested": Json(requested.unwrap_or_default()),
        },
    )?)
}

pub(crate) fn link_by_credential(conn: &Connection, credential: &str) -> Result<Option<Link>> {
    Ok(conn.first(
        &format!("SELECT {LINK_COLUMNS} FROM auth_pairing_links WHERE credential = ?1"),
        [credential],
    )?)
}

pub(crate) fn active_links(conn: &Connection, now: DateTimeUtc) -> Result<Vec<Link>> {
    Ok(conn.all(
        &format!(
            "SELECT {LINK_COLUMNS} FROM auth_pairing_links WHERE revoked_at IS NULL \
             AND consumed_at IS NULL AND expires_at > ?1 ORDER BY created_at DESC, id DESC"
        ),
        [Time(now)],
    )?)
}

/// Refuses a device's request that was approved already: denying it now would
/// leave the device trusted. For a waiting one this is the denial.
pub(crate) fn revoke_link(conn: &Connection, id: &str, now: DateTimeUtc) -> Result<bool> {
    let changed = conn.run(
        "UPDATE auth_pairing_links SET revoked_at = ?1, connect_denied = requires_connect_approval \
         WHERE id = ?2 AND revoked_at IS NULL AND consumed_at IS NULL \
         AND NOT (requires_connect_approval = 1 AND proof_key_thumbprint IN \
         (SELECT proof_key_thumbprint FROM auth_connect_devices))",
        params![Time(now), id],
    )?;
    Ok(changed > 0)
}

/// Every code nobody used yet, except those bound to `keep`.
pub(crate) fn revoke_unspent_links_except(
    conn: &Connection,
    keep: Option<&str>,
    now: DateTimeUtc,
) -> Result<Vec<String>> {
    Ok(ids(conn.all(
        "UPDATE auth_pairing_links SET revoked_at = ?1 WHERE revoked_at IS NULL \
         AND consumed_at IS NULL AND (proof_key_thumbprint IS NULL \
         OR proof_key_thumbprint IS NOT ?2) RETURNING id",
        params![Time(now), keep],
    )?))
}

pub(crate) fn revoke_unspent_links_of_key(
    conn: &Connection,
    key: &str,
    now: DateTimeUtc,
) -> Result<Vec<String>> {
    Ok(ids(conn.all(
        "UPDATE auth_pairing_links SET revoked_at = ?1 WHERE revoked_at IS NULL \
         AND consumed_at IS NULL AND proof_key_thumbprint = ?2 RETURNING id",
        params![Time(now), key],
    )?))
}

/// A row of `auth_connect_devices`: a device key let in without asking.
#[derive(Clone, Debug)]
pub(crate) struct Device {
    pub proof_key: String,
    pub client: Option<Client>,
    pub approved_at: DateTimeUtc,
}

impl FromRow for Device {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            proof_key: row.get(0)?,
            client: row.get::<_, Option<Json<_>>>(1)?.map(|json| json.0),
            approved_at: row.get::<_, Time>(2)?.0,
        })
    }
}

pub(crate) fn devices(conn: &Connection) -> Result<Vec<Device>> {
    Ok(conn.all(
        "SELECT proof_key_thumbprint, client_json, approved_at FROM auth_connect_devices \
         ORDER BY approved_at DESC, proof_key_thumbprint",
        [],
    )?)
}

/// Remembers a device's key, or what is newly known of a device that was let in.
pub(crate) fn trust_device(
    conn: &Connection,
    key: &str,
    client: &Client,
    now: DateTimeUtc,
) -> Result<()> {
    conn.run(
        "INSERT INTO auth_connect_devices (proof_key_thumbprint, client_json, approved_at) \
         VALUES (?1, ?2, ?3) ON CONFLICT (proof_key_thumbprint) DO UPDATE \
         SET client_json = COALESCE(excluded.client_json, auth_connect_devices.client_json)",
        params![key, Json(client), Time(now)],
    )?;
    Ok(())
}

/// Trusts the device that waits with the code `link`. False if none does.
pub(crate) fn trust_waiting_device(
    conn: &Connection,
    link: &str,
    now: DateTimeUtc,
) -> Result<bool> {
    let changed = conn.run(
        "INSERT INTO auth_connect_devices (proof_key_thumbprint, client_json, approved_at) \
         SELECT proof_key_thumbprint, requested_client_json, ?2 FROM auth_pairing_links \
         WHERE id = ?1 AND requires_connect_approval = 1 AND proof_key_thumbprint IS NOT NULL \
         AND revoked_at IS NULL AND consumed_at IS NULL AND expires_at > ?2 \
         ON CONFLICT (proof_key_thumbprint) DO UPDATE \
         SET client_json = COALESCE(excluded.client_json, auth_connect_devices.client_json)",
        params![link, Time(now)],
    )?;
    Ok(changed > 0)
}

pub(crate) fn is_trusted(conn: &Connection, key: &str) -> Result<bool> {
    let row: Option<Id> = conn.first(
        "SELECT proof_key_thumbprint FROM auth_connect_devices WHERE proof_key_thumbprint = ?1",
        [key],
    )?;
    Ok(row.is_some())
}

/// The code a device already waits with, and its end. One that was denied stays
/// the device's answer until it expires, so that asking again asks nobody.
pub(crate) fn waiting_code(
    conn: &Connection,
    key: &str,
    now: DateTimeUtc,
) -> Result<Option<(String, DateTimeUtc)>> {
    struct Waiting(String, DateTimeUtc);
    impl FromRow for Waiting {
        fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
            Ok(Self(row.get(0)?, row.get::<_, Time>(1)?.0))
        }
    }
    let row: Option<Waiting> = conn.first(
        "SELECT credential, expires_at FROM auth_pairing_links WHERE proof_key_thumbprint = ?1 \
         AND requires_connect_approval = 1 AND (revoked_at IS NULL OR connect_denied = 1) \
         AND consumed_at IS NULL AND expires_at > ?2 ORDER BY created_at DESC, id DESC LIMIT 1",
        params![key, Time(now)],
    )?;
    Ok(row.map(|row| (row.0, row.1)))
}

/// Notes what the device says of itself, the first time it does and only while
/// it waits.
pub(crate) fn set_requested_client(conn: &Connection, id: &str, client: &Client) -> Result<bool> {
    let changed = conn.run(
        "UPDATE auth_pairing_links SET requested_client_json = ?2 WHERE id = ?1 \
         AND requires_connect_approval = 1 AND requested_client_json IS NULL \
         AND proof_key_thumbprint NOT IN \
         (SELECT proof_key_thumbprint FROM auth_connect_devices)",
        params![id, Json(client)],
    )?;
    Ok(changed > 0)
}

/// A code nobody spent, withdrew or let expire.
pub(crate) fn active_link(conn: &Connection, id: &str, now: DateTimeUtc) -> Result<Option<Link>> {
    Ok(conn.first(
        &format!(
            "SELECT {LINK_COLUMNS} FROM auth_pairing_links WHERE id = ?1 AND revoked_at IS NULL \
             AND consumed_at IS NULL AND expires_at > ?2"
        ),
        params![id, Time(now)],
    )?)
}

pub(crate) fn remove_device(conn: &Connection, key: &str) -> Result<bool> {
    let changed = conn.run(
        "DELETE FROM auth_connect_devices WHERE proof_key_thumbprint = ?1",
        [key],
    )?;
    Ok(changed > 0)
}

pub(crate) fn remove_devices_except(conn: &Connection, keep: Option<&str>) -> Result<bool> {
    let changed = conn.run(
        "DELETE FROM auth_connect_devices WHERE proof_key_thumbprint IS NOT ?1",
        [keep],
    )?;
    Ok(changed > 0)
}
