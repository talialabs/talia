//! `peer_environment_links`, with upstream's statements.

use rusqlite::{Connection, Row, params};
use talia_contracts_rpc::{AuthMcpClientAccess as Access, DateTimeUtc, PeerLink};
use talia_store::{FromRow, Json, Query as _, Result};

pub(crate) struct Stored {
    pub link: PeerLink,
    /// The file under `secrets/` that holds the token.
    pub secret: String,
}

fn invalid(column: usize) -> rusqlite::Error {
    let kind = rusqlite::types::Type::Text;
    rusqlite::Error::FromSqlConversionFailure(column, kind, "not what a link holds".into())
}

impl FromRow for Stored {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let time = |column: usize| -> rusqlite::Result<Option<DateTimeUtc>> {
            row.get::<_, Option<String>>(column)?
                .map(|text| DateTimeUtc::parse(&text).map_err(|_| invalid(column)))
                .transpose()
        };
        let needed = |column: usize| time(column)?.ok_or_else(|| invalid(column));
        let linked_at = needed(5)?;
        let access: String = row.get(4)?;
        Ok(Self {
            secret: row.get(1)?,
            link: PeerLink {
                environment_id: row
                    .get::<_, String>(0)?
                    .try_into()
                    .map_err(|_| invalid(0))?,
                label: row.get(2)?,
                urls: row.get::<_, Json<_>>(3)?.0,
                access: serde_json::from_value::<Access>(access.into()).map_err(|_| invalid(4))?,
                linked_at,
                // A token from before links were fenced would not keep the
                // work it starts apart, so only a new code brings it back.
                expires_at: if row.get::<_, i64>(9)? == 1 {
                    needed(6)?
                } else {
                    linked_at
                },
                last_reached_at: time(7)?,
                last_error: row.get(8)?,
            },
        })
    }
}

const SELECT: &str = "SELECT environment_id, secret_name, label, urls_json, access, linked_at, \
     expires_at, last_reached_at, last_error, fenced FROM peer_environment_links";

pub(crate) fn all(conn: &Connection) -> Result<Vec<Stored>> {
    conn.all(&format!("{SELECT} ORDER BY label, environment_id"), [])
}

pub(crate) fn one(conn: &Connection, environment: &str) -> Result<Option<Stored>> {
    conn.first(
        &format!("{SELECT} WHERE environment_id = ?1"),
        [environment],
    )
}

pub(crate) fn upsert(conn: &Connection, stored: &Stored) -> Result<()> {
    let link = &stored.link;
    conn.run(
        "INSERT INTO peer_environment_links (environment_id, secret_name, label, urls_json, \
         access, linked_at, expires_at, last_reached_at, last_error, fenced) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, 1) \
         ON CONFLICT (environment_id) DO UPDATE SET secret_name = excluded.secret_name, \
         fenced = excluded.fenced, label = excluded.label, urls_json = excluded.urls_json, \
         access = excluded.access, linked_at = excluded.linked_at, \
         expires_at = excluded.expires_at, last_reached_at = excluded.last_reached_at, \
         last_error = NULL",
        params![
            link.environment_id.as_str(),
            stored.secret,
            link.label,
            Json(&link.urls),
            link.access.as_str(),
            link.linked_at.to_string(),
            link.expires_at.to_string(),
            link.last_reached_at.map(|time| time.to_string()),
        ],
    )?;
    Ok(())
}

/// What is needed to end a link that was removed.
pub(crate) struct Removed {
    pub secret: String,
    pub urls: Vec<String>,
}

impl FromRow for Removed {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let urls: String = row.get(1)?;
        Ok(Self {
            secret: row.get(0)?,
            urls: serde_json::from_str(&urls).unwrap_or_default(),
        })
    }
}

/// Removes a link without reading the rest of its row, so that one this build
/// cannot read can still be forgotten.
pub(crate) fn remove(conn: &Connection, environment: &str) -> Result<Option<Removed>> {
    conn.first(
        "DELETE FROM peer_environment_links WHERE environment_id = ?1 \
         RETURNING secret_name, urls_json",
        [environment],
    )
}

pub(crate) fn set_label(conn: &Connection, environment: &str, label: &str) -> Result<()> {
    conn.run(
        "UPDATE peer_environment_links SET label = ?1 WHERE environment_id = ?2",
        [label, environment],
    )?;
    Ok(())
}

/// How the last call went: `None` when the other environment answered.
pub(crate) fn set_outcome(
    conn: &Connection,
    environment: &str,
    error: Option<&str>,
    now: DateTimeUtc,
) -> Result<()> {
    match error {
        None => conn.run(
            "UPDATE peer_environment_links SET last_reached_at = ?1, last_error = NULL \
             WHERE environment_id = ?2",
            [now.to_string().as_str(), environment],
        )?,
        Some(error) => conn.run(
            "UPDATE peer_environment_links SET last_error = ?1 WHERE environment_id = ?2",
            [error, environment],
        )?,
    };
    Ok(())
}

/// The other environment keeps a link that is used for longer; never shorter.
pub(crate) fn set_expiry(conn: &Connection, environment: &str, until: DateTimeUtc) -> Result<()> {
    conn.run(
        "UPDATE peer_environment_links SET expires_at = ?1 \
         WHERE environment_id = ?2 AND expires_at < ?1",
        [until.to_string().as_str(), environment],
    )?;
    Ok(())
}
