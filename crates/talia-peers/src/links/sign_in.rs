//! Signing in to another environment's `/mcp`: register, decide with the
//! pairing code, exchange the grant for a token. It is the sign-in of an
//! outside agent, without a browser.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::StatusCode;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use talia_contracts_rpc::AuthMcpClientAccess as Access;
use url::Url;

use super::{Failure, PeerLinks, Reason};
use crate::accept::SOFTWARE_ID;
use crate::transport::{Body, Reply};

/// Nothing listens there: the grant comes back in the answer.
const REDIRECT_URI: &str = "http://127.0.0.1/t3code-peer-link";
/// As long as upstream's `fetch` waits for an answer to begin.
const TIMEOUT: Duration = Duration::from_secs(300);

/// No `Debug`: it holds the token.
pub(super) struct Issued {
    pub token: String,
    pub lasts_millis: i64,
}

#[derive(Deserialize)]
struct Registered {
    client_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Decided {
    redirect_to: String,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    token_type: String,
    expires_in: f64,
}

/// An OAuth refusal; its codes are not shown.
#[derive(Deserialize)]
struct Refusal {
    #[serde(rename = "error")]
    _code: String,
    error_description: String,
}

#[derive(Deserialize)]
struct NotApproved {
    message: String,
}

fn rejected(message: impl Into<String>) -> Failure {
    Failure::new(Reason::PairingRejected, message)
}

impl PeerLinks {
    fn random_text(&self, length: usize) -> String {
        let mut bytes = vec![0; length];
        self.0.random.fill(&mut bytes);
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// One step, which answers `done` when it went well. `refused` reads the
    /// refusal the step knows, a 400.
    async fn step<T: serde::de::DeserializeOwned>(
        &self,
        origin: &str,
        path: &str,
        body: Body,
        done: StatusCode,
        refused: impl FnOnce(&Reply) -> Option<Failure>,
    ) -> Result<T, Failure> {
        let gone = || {
            let message = format!("{origin} stopped answering while linking.");
            Failure::new(Reason::Unreachable, message)
        };
        let url = format!("{origin}{path}");
        let asked = self.0.transport.post(&url, body);
        let reply = self.within(TIMEOUT, asked).await;
        let reply = reply.ok_or_else(gone)?.map_err(|_| gone())?;
        let understood = match reply.status {
            status if status == done.as_u16() => reply.json().map(Ok),
            400 => refused(&reply).map(Err),
            _ => return Err(gone()),
        };
        understood.unwrap_or_else(|| {
            Err(Failure::new(
                Reason::Incompatible,
                format!(
                    "{origin} answered in a shape this version does not understand. \
                     Update both environments."
                ),
            ))
        })
    }

    pub(super) async fn sign_in(
        &self,
        origin: &str,
        access: Access,
        code: &str,
        client_name: &str,
    ) -> Result<Issued, Failure> {
        let registration = Body::Json(json!({
            "client_name": client_name,
            "software_id": SOFTWARE_ID,
            "redirect_uris": [REDIRECT_URI],
        }));
        let registered: Registered = self
            .step(
                origin,
                "/oauth/mcp/register",
                registration,
                StatusCode::CREATED,
                |reply| {
                    let refusal: Refusal = reply.json()?;
                    Some(rejected(format!(
                        "The peer refused to register this environment: {}",
                        refusal.error_description
                    )))
                },
            )
            .await?;
        let verifier = self.random_text(32);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = self.random_text(16);
        let resource = format!("{origin}/mcp");
        let decision = Body::Json(json!({
            "authorization": {
                "response_type": "code",
                "client_id": registered.client_id,
                "redirect_uri": REDIRECT_URI,
                "code_challenge": challenge,
                "code_challenge_method": "S256",
                "state": state,
                "resource": resource,
            },
            "decision": { "_tag": "pairing-code", "access": access, "code": code },
        }));
        let decided: Decided = self
            .step(
                origin,
                "/oauth/mcp/decision",
                decision,
                StatusCode::OK,
                |reply| {
                    let refusal: NotApproved = reply.json()?;
                    Some(rejected(refusal.message))
                },
            )
            .await?;
        let Ok(redirect) = Url::parse(&decided.redirect_to) else {
            return Err(Failure::new(
                Reason::Incompatible,
                format!(
                    "{origin} answered the sign-in with an address this version cannot read. \
                     Update both environments."
                ),
            ));
        };
        let parameter = |wanted: &str| {
            let mut pairs = redirect.query_pairs();
            pairs
                .find(|(name, _)| name == wanted)
                .map(|(_, value)| value.into_owned())
        };
        let grant = parameter("code").filter(|_| parameter("state").as_ref() == Some(&state));
        let Some(grant) = grant else {
            return Err(rejected(parameter("error_description").unwrap_or_else(
                || {
                    "The peer did not approve the link. Check the pairing code and try again."
                        .to_owned()
                },
            )));
        };
        let exchange = Body::Form(vec![
            ("grant_type", "authorization_code".to_owned()),
            ("code", grant),
            ("redirect_uri", REDIRECT_URI.to_owned()),
            ("client_id", registered.client_id),
            ("code_verifier", verifier),
            ("resource", resource),
        ]);
        let token: Token = self
            .step(
                origin,
                "/oauth/mcp/token",
                exchange,
                StatusCode::OK,
                |reply| {
                    let refusal: Refusal = reply.json()?;
                    Some(rejected(format!(
                        "The peer refused the sign-in: {}",
                        refusal.error_description
                    )))
                },
            )
            .await?;
        if token.token_type != "Bearer" {
            return Err(Failure::new(
                Reason::Incompatible,
                format!(
                    "{origin} answered in a shape this version does not understand. \
                     Update both environments."
                ),
            ));
        }
        Ok(Issued {
            token: token.access_token,
            #[allow(clippy::cast_possible_truncation, reason = "clamped by the cast")]
            lasts_millis: (token.expires_in * 1000.0) as i64,
        })
    }
}
