//! A session that ends with another one: talia's own, not upstream's.
//!
//! An app that reaches this server over SSH has a session that is bound to no key, and is told
//! another address of this server, on Tailscale say. That session must not be sent there, so the app
//! asks with it for one more, for the key of its own device (`ownKeyThumbprint` in
//! `/api/auth/pairing-token`).
//!
//! **What this gives access to.** Nothing that the first session did not:
//!
//! - the code is good for that one key, and so is the session;
//! - it may do what the first one may, but for `relay:configure`, and never more;
//! - it lasts no longer: it ends in the moment in which the first one is revoked, and a renewal
//!   never moves its end behind that of the first;
//! - what it gets for its own key by itself (`bindToSessionKey`) ends with the first one as well.
//!
//! It may make a code for another device, as the first one may, and that one stays.
//!
//! **Ending it.** The first one and all that came of it are of one device, so each may end each
//! other alone, and itself. Whoever else ends one of them ends them all: the device would have
//! another one in a moment. One that is over already is only over: who names it, as an app that
//! comes late does, does not mean the device.

use rusqlite::{Connection, params};
use talia_prims::DateTimeUtc;
use talia_store::{Json, Query, WriteTx};

use crate::error::Result;
use crate::rows::{self, Id, Time};

/// Makes the table, which only talia has. `id` is of the session, or of the code for it while nobody
/// has used that.
pub(crate) fn prepare(tx: &WriteTx<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS talia_given_sessions (id TEXT NOT NULL PRIMARY KEY, \
         given_by TEXT NOT NULL);",
    )?;
    Ok(())
}

/// False in data that only an older talia or upstream's server has written to, as a command may find
/// it.
fn is_prepared(conn: &Connection) -> Result<bool> {
    let row: Option<Id> = conn.first(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'talia_given_sessions'",
        [],
    )?;
    Ok(row.is_some())
}

/// What comes of this code ends with the session `by`.
pub(crate) fn note(conn: &Connection, code: &str, by: &str, now: DateTimeUtc) -> Result<()> {
    // One that was used has the name of its session.
    conn.run(
        "DELETE FROM talia_given_sessions WHERE id IN \
         (SELECT id FROM auth_pairing_links WHERE expires_at <= ?1)",
        [Time(now)],
    )?;
    conn.run(
        "INSERT INTO talia_given_sessions (id, given_by) VALUES (?1, ?2)",
        [code, by],
    )?;
    Ok(())
}

/// The code was used for this session.
pub(crate) fn became(conn: &Connection, code: &str, session: &str) -> Result<()> {
    conn.run(
        "UPDATE talia_given_sessions SET id = ?2 WHERE id = ?1",
        [code, session],
    )?;
    Ok(())
}

/// The session with which this session, or what comes of this code, ends. None: it ends by itself.
pub(crate) fn giver(conn: &Connection, id: &str) -> Result<Option<String>> {
    if !is_prepared(conn)? {
        return Ok(None);
    }
    let row: Option<Id> = conn.first(
        "SELECT given_by FROM talia_given_sessions WHERE id = ?1",
        [id],
    )?;
    Ok(row.map(|Id(by)| by))
}

/// The session with which this one ends in the end: itself where it ends by itself.
pub(crate) fn first(conn: &Connection, id: &str) -> Result<String> {
    let mut line = vec![id.to_owned()];
    while let Some(last) = line.last()
        && let Some(by) = giver(conn, last)?
        && !line.contains(&by)
    {
        line.push(by);
    }
    Ok(line.pop().unwrap_or_default())
}

/// All that ends with these sessions, over or not. The codes that nobody has used are among them.
fn given_by(conn: &Connection, sessions: &[String]) -> Result<Vec<String>> {
    if sessions.is_empty() || !is_prepared(conn)? {
        return Ok(Vec::new());
    }
    let given: Vec<Id> = conn.all(
        "WITH RECURSIVE given (id) AS (\
         SELECT id FROM talia_given_sessions WHERE given_by IN (SELECT value FROM json_each(?1)) \
         UNION SELECT next.id FROM talia_given_sessions AS next \
         JOIN given ON next.given_by = given.id) SELECT id FROM given",
        params![Json(sessions)],
    )?;
    Ok(given.into_iter().map(|Id(id)| id).collect())
}

/// Every session of the device that has this one, as far as they end with each other.
pub(crate) fn all_with(conn: &Connection, id: &str) -> Result<Vec<String>> {
    let mut all = vec![first(conn, id)?];
    all.extend(given_by(conn, &all)?);
    Ok(all)
}

/// Whether one of those is bound to this key. A session was only ever given to who has the key.
pub(crate) fn has_key(conn: &Connection, id: &str, key: &str) -> Result<bool> {
    for one in all_with(conn, id)? {
        if rows::proof_key_of_session(conn, &one)?.as_deref() == Some(key) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Ends all that these sessions gave, and says which that was.
pub(crate) fn end_given_by(
    conn: &Connection,
    sessions: &[String],
    now: DateTimeUtc,
) -> Result<Vec<String>> {
    let mut ended = Vec::new();
    for id in given_by(conn, sessions)? {
        if rows::revoke_session(conn, &id, now)? {
            ended.push(id);
        }
    }
    Ok(ended)
}
