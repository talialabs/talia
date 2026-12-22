//! Asks a linked environment for a pairing code: for a client of this one, or
//! to link another environment there. Upstream: `PeerClientPairing.ts` 154-259.

use hyper::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use hyper::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use talia_contracts_rpc::{AuthMcpClientAccess as Access, PeerLink};
use talia_contracts_rpc::{
    DateTimeUtc, PeerLinkClientPairingResult as Pairing,
    PeerLinkClientPairingResultCredential as Credential,
    PeerLinkClientPairingResultUnsupported as Unsupported,
    PeerLinkClientPairingResultUnsupportedReason as Why, TrimmedNonEmptyString,
};

use super::{Failure, PeerLinks, Reason, expired, probe_timeout};
use crate::transport::Body;

/// Whom the code is for.
pub(crate) enum For {
    /// A client here, with the scopes it has here.
    Client(Vec<String>),
    /// A link of another environment.
    Link(Access),
}

/// No `Debug`: it holds the code.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Minted {
    credential: TrimmedNonEmptyString,
    expires_at: DateTimeUtc,
}

fn unsupported(link: &PeerLink, reason: Why) -> Pairing {
    Pairing::Unsupported(Unsupported {
        r#type: Default::default(),
        environment_id: link.environment_id.clone(),
        label: link.label.clone(),
        urls: link.urls.clone(),
        reason,
    })
}

impl PeerLinks {
    pub(crate) async fn ask_pairing(
        &self,
        environment: &str,
        client_label: &str,
        wanted: For,
    ) -> Result<Pairing, Failure> {
        let link = self.get(environment).await?.ok_or_else(|| {
            let message = "This environment is no longer linked to that one.";
            Failure::new(Reason::UnknownLink, message)
        })?;
        if link.expires_at <= self.now() {
            return Err(expired(&link.label));
        }
        // The other one refuses this too; asking only costs a round trip.
        if link.access != Access::FullAccess {
            return Ok(unsupported(&link, Why::LinkAccess));
        }
        let Ok(peer) = self.resolve(environment).await else {
            return Ok(unsupported(&link, Why::Unreachable));
        };
        let can = &peer.capabilities;
        // One from before codes for links would pair the client instead.
        if can.link_client_pairing != Some(true)
            || (matches!(wanted, For::Link(_)) && can.link_pairing_for_link != Some(true))
        {
            return Ok(unsupported(&peer.link, Why::Version));
        }
        let request: Value = match wanted {
            For::Client(scopes) => json!({ "scopes": scopes, "clientLabel": client_label }),
            For::Link(access) => json!({
                "scopes": [], "clientLabel": client_label, "link": { "access": access },
            }),
        };
        let mut headers = HeaderMap::new();
        let Ok(mut bearer) = HeaderValue::from_str(&format!("Bearer {}", peer.token)) else {
            return Ok(unsupported(&peer.link, Why::Refused));
        };
        bearer.set_sensitive(true);
        headers.insert(AUTHORIZATION, bearer);
        let url = format!("{}/api/peer-link/client-pairing", peer.url);
        let transport = self.transport();
        let asked = transport.send(Method::POST, &url, headers, Body::Json(request));
        let Some(Ok(reply)) = self.within(probe_timeout(&peer.url), asked).await else {
            return Ok(unsupported(&peer.link, Why::Unreachable));
        };
        // Upstream sorts an answer it has no name for with the lost ones.
        if ![200, 400, 401, 403, 500].contains(&reply.status) {
            return Ok(unsupported(&peer.link, Why::Unreachable));
        }
        let minted = (reply.status == StatusCode::OK.as_u16())
            .then(|| reply.json::<Minted>())
            .flatten();
        // What could not be read is not logged: it may hold the code.
        let Some(minted) = minted else {
            return Ok(unsupported(&peer.link, Why::Refused));
        };
        Ok(Pairing::Credential(Credential {
            r#type: Default::default(),
            environment_id: link.environment_id,
            label: peer.link.label,
            urls: link.urls,
            credential: minted.credential,
            expires_at: minted.expires_at,
        }))
    }
}
