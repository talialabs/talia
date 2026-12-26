//! `relay:configure` for the app that a person is sitting at: talia's own, not upstream's. A server
//! that was paired by a link gives its clients the standard scopes, and with those nobody can switch
//! Talia Connect on for it. When the person presses that switch, the app asks here, and the scope is
//! added to the session it asks with, and to no other.
//!
//! **What this gives access to.** Whoever has that scope decides which account service may make
//! credentials for this server. Only a session that can already open a terminal and manage access is
//! given it, so that it can do nothing new: it could run `talia connect` there. That it is the app is
//! what the client said of itself when it was paired; nothing here can know it. What it was given it
//! may not hand on (`Verified::may_give`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::Serialize;
use talia_contracts::{AuthEnvironmentScope as Scope, ServerAuthSessionMethod as Method};
use talia_store::WriteTx;

use crate::core::{Core, PAIRING_SUBJECT, live};
use crate::error::Result;
use crate::rows::{self, DeviceType, Session};
use crate::scopes;
use crate::service::Service;

/// How the app's user agent starts, in every version that can pair (`native/crates/client/src/rpc.rs`).
/// Not its label: the name of a pairing link takes that one's place, and `talia pair` always gives one.
const APP: &str = "talia-desktop (";

/// How a session stands to the scope that switching Talia Connect on needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectRight {
    /// It has it.
    Has,
    /// It is given it when it asks.
    Press,
    /// It is not of the kind that is given it.
    Never,
}

/// Says how a session stands. `talia-auth` provides it.
#[async_trait]
pub trait ConnectRights: Send + Sync {
    /// None when it cannot be read; the log says why.
    async fn connect_right(&self, session_id: &str) -> Option<ConnectRight>;
}

/// The rule. Everything it goes by is in the session's row.
fn right_of(session: &Session) -> ConnectRight {
    let has = |scope: &Scope| session.scopes.contains(scope);
    if has(&Scope::RelayConfigure) {
        return ConnectRight::Has;
    }
    let agent = session.client.user_agent.as_deref();
    // `terminal:operate`, `access:write` and `relay:write` are among them.
    let is_app = scopes::standard().iter().all(has)
        && session.subject == PAIRING_SUBJECT
        && matches!(
            session.method,
            Method::BearerAccessToken | Method::DpopAccessToken
        )
        && session.client.device_type == DeviceType::Desktop
        && agent.is_some_and(|agent| agent.starts_with(APP))
        && !session.client.is_via_link();
    if is_app {
        ConnectRight::Press
    } else {
        ConnectRight::Never
    }
}

impl Core {
    /// Adds the scope to the session `caller` if the rule allows it. It is read again in here: one
    /// that was revoked a moment ago gets nothing.
    pub(crate) fn give_connect_right(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
    ) -> Result<ConnectRight> {
        let mut session = live(tx, caller, self.now())?;
        let right = right_of(&session);
        if right != ConnectRight::Press {
            return Ok(right);
        }
        session.scopes.push(Scope::RelayConfigure);
        rows::set_scopes(tx, &session.id, &session.scopes)?;
        let id = session.id;
        let change = self.listed(tx, &id)?;
        self.announce(tx, change.into_iter().collect());
        tx.after_commit(move || {
            tracing::info!(
                session = id,
                "gave a client the scope relay:configure: Talia Connect was switched on in it"
            );
        });
        Ok(ConnectRight::Has)
    }
}

#[async_trait]
impl ConnectRights for Service {
    async fn connect_right(&self, session_id: &str) -> Option<ConnectRight> {
        let id = session_id.to_owned();
        let read = match self.auth() {
            Ok(auth) => {
                let row = auth.read(move |core, conn| live(conn, &id, core.now()));
                row.await
            }
            Err(error) => Err(error),
        };
        read.map(|session| right_of(&session))
            .inspect_err(|error| tracing::error!(%error, "could not read what a session may do"))
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AuthError;
    use crate::rows::Client;

    /// The request is let in first and its session changed after that: what is revoked in between
    /// is given nothing.
    #[tokio::test]
    async fn a_revocation_between_the_check_and_the_grant_wins() {
        let (_dir, store, core) = crate::core::tests::opened().await;
        let app = Client {
            user_agent: Some(format!("{APP}Linux)")),
            device_type: DeviceType::Desktop,
            ..Client::default()
        };
        let inside = Arc::clone(&core);
        let made = store.write(move |tx| {
            inside.issue_bearer(tx, PAIRING_SUBJECT, scopes::standard(), app, None, None)
        });
        let (id, issued) = made.await.unwrap();

        let (inside, session) = (Arc::clone(&core), id.clone());
        let checked = store.write(move |tx| {
            let claims = inside.signer.session(&issued.token)?;
            let checked = inside.verify(tx, &claims)?;
            assert_eq!(checked.id, session);
            Ok::<_, AuthError>(right_of(&live(tx, &session, inside.now())?))
        });
        assert_eq!(checked.await.unwrap(), ConnectRight::Press);

        let (inside, session) = (Arc::clone(&core), id.clone());
        let ended = store.write(move |tx| inside.end_session(tx, &session));
        ended.await.unwrap();

        let session = id.clone();
        let given = store.write(move |tx| core.give_connect_right(tx, &session));
        let refused = given.await.unwrap_err();
        assert!(refused.is_credential(), "{refused:?}");
        let row = store.write(move |tx| rows::session(tx, &id)).await.unwrap();
        assert_eq!(row.unwrap().scopes, scopes::standard());
    }
}
