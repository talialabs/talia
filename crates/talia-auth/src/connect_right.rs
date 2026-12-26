//! `relay:configure` for the app that a person is sitting at: talia's own, not upstream's. A server
//! that was paired by a link gives its clients the standard scopes, and with those nobody can switch
//! Talia Connect on for it. When the person presses that switch, the app asks here, and the scope is
//! added to the session it asks with, and to no other.
//!
//! **What this gives access to.** Whoever has that scope decides which account service may make
//! credentials for this server. Only a session that can already open a terminal and manage access is
//! given it, so that it can do nothing new: it could run `talia connect` there. That it is the app is
//! what the client said of itself when it was paired; nothing here can know it.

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

/// What the app calls itself when it is paired (`native/crates/client/src/http.rs`).
const APP: &str = "talia desktop";

/// How a session stands to the scope that switching Talia Connect on needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectRight {
    /// It has it.
    Has,
    /// It is given it when it asks.
    Press,
    /// It is not of the kind that is given it, and may do all that a new sign-in of that kind may.
    SignIn,
    /// It may do too little here.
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
    // `terminal:operate`, `access:write` and `relay:write` are among them.
    if !scopes::standard().iter().all(has) {
        return ConnectRight::Never;
    }
    let is_app = session.subject == PAIRING_SUBJECT
        && matches!(
            session.method,
            Method::BearerAccessToken | Method::DpopAccessToken
        )
        && session.client.device_type == DeviceType::Desktop
        && session.client.label.as_deref() == Some(APP);
    if is_app {
        ConnectRight::Press
    } else {
        ConnectRight::SignIn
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
