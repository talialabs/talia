//! The two secrets of a link. Both are made from the share's id with a key of
//! this server, so neither is stored, and closing or replacing the share ends
//! them. The invite is what stands behind `#` in the link and works once; the
//! session is the cookie the guest gets for it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use talia_app::{Need, ServerOptions};
use talia_contracts::GuestShareId;
use talia_model::ThreadId;
use talia_prims::Random;
use talia_web::Signer;

const KEY: &str = "guest-share-signing-key";
/// A short signature keeps the link short. 128 bits are far beyond guessing.
const INVITE_SIGNATURE_BYTES: usize = 16;

pub(crate) struct Credentials(Signer);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claims {
    kind: Session,
    thread_id: ThreadId,
    share_id: GuestShareId,
}

#[derive(Serialize, Deserialize)]
enum Session {
    #[serde(rename = "session")]
    Session,
}

/// The two parts of `<payload>.<signature>`.
fn split(token: &str) -> Option<(&str, &str)> {
    let (payload, signature) = token.split_once('.')?;
    let whole = !payload.is_empty() && !signature.is_empty() && !signature.contains('.');
    whole.then_some((payload, signature))
}

fn invited(share_id: &str) -> String {
    format!("guest-invite:{share_id}")
}

impl Credentials {
    pub(crate) fn new(options: Need<ServerOptions>, random: Arc<dyn Random>) -> Self {
        Self(Signer::new(KEY, options, random))
    }

    pub(crate) async fn invite(&self, share_id: &GuestShareId) -> std::io::Result<String> {
        let text = invited(share_id.as_str());
        let signature = self.0.sign_short(&text, INVITE_SIGNATURE_BYTES).await?;
        Ok(format!("{share_id}.{signature}"))
    }

    /// The share an invite is for, which may have ended.
    pub(crate) async fn open_invite(&self, token: &str) -> Option<GuestShareId> {
        let (share_id, signature) = split(token)?;
        let text = invited(share_id);
        let signed = self
            .0
            .verify_short(&text, INVITE_SIGNATURE_BYTES, signature);
        if !signed.await {
            return None;
        }
        GuestShareId::new(share_id).ok()
    }

    pub(crate) async fn session(
        &self,
        thread_id: &ThreadId,
        share_id: &GuestShareId,
    ) -> std::io::Result<String> {
        let claims = Claims {
            kind: Session::Session,
            thread_id: thread_id.clone(),
            share_id: share_id.clone(),
        };
        self.0.token(&talia_json::to_vec(&claims)?).await
    }

    pub(crate) async fn open_session(&self, token: &str) -> Option<(ThreadId, GuestShareId)> {
        let (payload, signature) = split(token)?;
        let claims = self.0.open(payload, signature).await?;
        let claims: Claims = talia_json::from_slice(&claims).ok()?;
        Some((claims.thread_id, claims.share_id))
    }
}
