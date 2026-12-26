//! Whose something is that a client left with this server for longer than its
//! session, such as the address for notices on a phone (`talia-notices`), and
//! whether that one may still come here. Upstream has nothing like it.

use async_trait::async_trait;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use talia_prims::DateTimeUtc;

use crate::core::{AGENT_SUBJECT, APPROVAL_SUBJECT, live};
use crate::error::{AuthError, Result};
use crate::rows;
use crate::service::Service;

/// A device, as far as this server can tell one from another.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Owner {
    /// The thumbprint of its key. Its sessions come and go.
    Key(String),
    /// A client without a key: only its session names it.
    Session(String),
}

/// Whether an owner is still known could not be found out; the log says why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the sessions could not be read")]
pub struct NoOwners;

/// `talia-auth` provides it.
#[async_trait]
pub trait SessionOwners: Send + Sync {
    /// Whose session `id` is. None for an agent, a linked server and a session
    /// that has ended.
    async fn owner(&self, id: &str) -> Result<Option<Owner>, NoOwners>;

    /// Those of `owners` that this server does not know any more: a device
    /// whose key is not trusted and has no session left, or a session that has
    /// ended. The key of a device of Talia Connect is trusted until somebody
    /// revokes it, however short its sessions are.
    async fn gone(&self, owners: Vec<Owner>) -> Result<Vec<Owner>, NoOwners>;
}

fn owner(conn: &Connection, id: &str, now: DateTimeUtc) -> Result<Option<Owner>> {
    let session = match live(conn, id, now) {
        Err(error) if error.is_credential() => return Ok(None),
        session => session?,
    };
    if session.subject == AGENT_SUBJECT || session.subject.starts_with(APPROVAL_SUBJECT) {
        return Ok(None);
    }
    let key = rows::proof_key_of_session(conn, id)?;
    Ok(Some(match key {
        Some(key) => Owner::Key(key),
        None => Owner::Session(id.to_owned()),
    }))
}

fn is_known(conn: &Connection, owner: &Owner, now: DateTimeUtc) -> Result<bool> {
    match owner {
        Owner::Key(key) => {
            Ok(rows::is_trusted(conn, key)? || rows::has_session_of_key(conn, key, now)?)
        }
        Owner::Session(id) => match live(conn, id, now) {
            Err(error) if error.is_credential() => Ok(false),
            session => session.map(|_| true),
        },
    }
}

fn unread(error: AuthError) -> NoOwners {
    tracing::warn!(%error, "could not look up whose session it is");
    NoOwners
}

#[async_trait]
impl SessionOwners for Service {
    async fn owner(&self, id: &str) -> Result<Option<Owner>, NoOwners> {
        let id = id.to_owned();
        let auth = self.auth().map_err(unread)?;
        let found = auth.read(move |core, conn| owner(conn, &id, core.now()));
        found.await.map_err(unread)
    }

    async fn gone(&self, owners: Vec<Owner>) -> Result<Vec<Owner>, NoOwners> {
        let auth = self.auth().map_err(unread)?;
        let gone = auth.read(move |core, conn| {
            let mut gone = Vec::new();
            for owner in owners {
                if !is_known(conn, &owner, core.now())? {
                    gone.push(owner);
                }
            }
            Ok(gone)
        });
        gone.await.map_err(unread)
    }
}
