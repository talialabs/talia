//! What `talia pair` makes: a pairing code for whoever owns the data
//! (upstream's `EnvironmentAuth`, as `cli/pair.ts` uses it). [`CommandSessions`]
//! says who can do this.
//!
//! **What gives access**: [`CommandSessions::create_pairing_link`] makes a code
//! that signs a device in. It is in the answer and, in clear, in the database
//! (`auth_pairing_links`), as upstream has it: a copy of the database holds it.

use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::DateTimeUtc;

use crate::command_sessions::{CommandError, CommandSessions};
use crate::core::PAIRING_SUBJECT;

/// A pairing code just made. No `Debug`: it holds the code.
pub struct NewPairingLink {
    pub id: String,
    pub credential: String,
    pub label: Option<String>,
    pub scopes: Vec<Scope>,
    pub expires_at: DateTimeUtc,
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
}
