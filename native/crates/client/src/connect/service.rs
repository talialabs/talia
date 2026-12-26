//! The account service: which machines the account has, how they are, a way to one, and taking one
//! out of the account. Upstream: `client-runtime/src/relay/managedRelay.ts` and, for what an answer
//! has to be, `relay/discovery.ts`.

use hyper::Method;
use hyper::body::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};

use super::account::{Account, Inner, SignIn, lock};
use super::refusal::{self, Kind, Refusal};
use super::web::{By, Sent, ask};
use crate::failure::{Class, Hop, Stop};
use crate::time::{Millis, millis};
use crate::wire::Environment;

/// On the wire: upstream's own app in a browser.
const CLIENT: &str = "t3-web";
const EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const JWT: &str = "urn:ietf:params:oauth:token-type:jwt";
const ACCESS_TOKEN: &str = "urn:ietf:params:oauth:token-type:access_token";
/// What a question about a machine's state asks for, and what a way to it does. Upstream asks for
/// the two apart.
const FOR_STATUS: &str = "environment:status environment:connect";
const FOR_CONNECT: &str = "environment:connect";
/// A token this close to its end is not sent any more.
const SPENT: Millis = 5 * 1000;

/// How many tunnels an account has at a service that does not say it: upstream's, and ours before
/// it gave more (`DEFAULT_MANAGED_TUNNEL_LIMIT`).
const TUNNELS_UNSAID: usize = 3;

/// What the service gave for this device's key.
pub(super) struct Bound {
    token: String,
    expires_at: Millis,
}

/// A machine of the account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linked {
    pub environment_id: String,
    pub label: String,
    /// Where it is reached.
    pub origin: String,
    pub linked_at: Option<Millis>,
    /// It is reached through a tunnel of the account, which has only some ([`Account::tunnels`]).
    pub tunnel: bool,
}

/// How a machine is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub online: bool,
    /// Why it is not, when that is known.
    pub why: Option<String>,
    /// What it calls itself now.
    pub label: Option<String>,
    /// Which version of the protocol it speaks, when it said something of itself.
    pub protocol: Option<i64>,
}

/// A way to a machine, good once and for a moment, and only for this device's key.
pub(super) struct Way {
    pub(super) origin: String,
    pub(super) credential: String,
}

#[derive(Deserialize)]
struct Exchanged {
    access_token: String,
    issued_token_type: String,
    token_type: String,
    expires_in: i64,
    scope: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Endpoint {
    http_base_url: String,
    #[serde(default)]
    provider_kind: String,
}

#[derive(Deserialize)]
struct Listed {
    environments: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    environment_id: String,
    label: String,
    endpoint: Endpoint,
    linked_at: String,
}

/// Of upstream's answer about a plan, which ours has no other use for.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    #[serde(default)]
    max_tunnels_override: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    environment_id: String,
    endpoint: Endpoint,
    status: String,
    #[serde(default)]
    descriptor: Option<Environment>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    offline_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connected {
    environment_id: String,
    endpoint: Endpoint,
    credential: String,
}

/// One part of a path, as `encodeURIComponent` writes it.
pub(super) fn path_part(text: &str) -> String {
    { text.bytes() }
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// Whether both name the same scopes, in any order.
fn same_scopes(granted: &str, asked: &str) -> bool {
    let sorted = |scopes: &str| {
        let mut scopes: Vec<String> = scopes.split(' ').map(str::to_owned).collect();
        scopes.sort();
        scopes.dedup();
        scopes
    };
    sorted(granted) == sorted(asked)
}

/// The service says something else than what was asked for: another machine, another address.
fn mixed_up() -> Refusal {
    Refusal::new(
        Kind::Blocked,
        "Talia Connect answered for another machine than the one that was asked for.",
    )
    .at(Stop::at(Hop::Service))
}

impl Account {
    /// The number of the sign-in to work under.
    pub(super) fn signed_in(&self) -> Result<u64, Refusal> {
        let turn = self.inner().turn();
        match self.sign_in_state() {
            SignIn::In { .. } => Ok(turn),
            _ => Err(Refusal::signed_out()),
        }
    }

    /// The account's machines.
    ///
    /// # Errors
    /// When nobody is signed in, or the service does not answer or says no.
    pub async fn machines(&self) -> Result<Vec<Linked>, Refusal> {
        let turn = self.signed_in()?;
        let inner = self.inner();
        let body = { inner.as_account(turn, Method::GET, "/v1/environments", None) }.await?;
        let listed: Listed = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
        let place = &inner.asker.place;
        // One whose address is not to be used is left out, not the others with it.
        Ok({ listed.environments.into_iter() }
            .filter_map(|record| {
                Some(Linked {
                    origin: place.machine(&record.endpoint.http_base_url)?,
                    tunnel: record.endpoint.provider_kind == "cloudflare_tunnel",
                    environment_id: record.environment_id,
                    label: crate::one_line(&record.label),
                    linked_at: millis(&record.linked_at),
                })
            })
            .collect())
    }

    /// How many tunnels the account may have. Only to be shown: whether there is a place for one
    /// more is for the service to say, when it is asked for a link.
    ///
    /// # Errors
    /// As [`Account::machines`].
    pub async fn tunnels(&self) -> Result<usize, Refusal> {
        let turn = self.signed_in()?;
        let path = "/v1/client/t3chat-link";
        let body = { self.inner().as_account(turn, Method::GET, path, None) }.await?;
        let plan: Plan = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
        Ok(plan.max_tunnels_override.unwrap_or(TUNNELS_UNSAID))
    }

    /// How a machine of the account is.
    ///
    /// # Errors
    /// As [`Account::machines`].
    pub async fn status(&self, machine: &Linked) -> Result<Status, Refusal> {
        let turn = self.signed_in()?;
        let inner = self.inner();
        let path = format!(
            "/v1/environments/{}/status",
            path_part(&machine.environment_id)
        );
        let body = inner.as_device(turn, FOR_STATUS, &path, None).await?;
        let said: Said = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
        let described = said.descriptor.as_ref();
        let right = said.environment_id == machine.environment_id
            && inner.asker.place.machine(&said.endpoint.http_base_url)
                == Some(machine.origin.clone())
            && described.is_none_or(|it| it.environment_id == machine.environment_id);
        if !right {
            return Err(mixed_up());
        }
        let online = said.status == "online";
        let reason = said.offline_reason.as_deref().and_then(refusal::offline);
        let why = reason.map(str::to_owned).or(said.error);
        Ok(Status {
            online,
            why: why.filter(|_| !online),
            label: described.map(|it| crate::one_line(&it.label)),
            protocol: described.map(|it| {
                // One from before there were versions.
                it.orchestration_protocol_version.unwrap_or(1)
            }),
        })
    }

    /// Takes a machine out of the account, for everybody who is signed in to it.
    ///
    /// # Errors
    /// As [`Account::machines`].
    pub async fn deregister(&self, environment_id: &str) -> Result<(), Refusal> {
        let turn = self.signed_in()?;
        let path = format!("/v1/client/environment-links/{}", path_part(environment_id));
        let body = self
            .inner()
            .as_account(turn, Method::DELETE, &path, None)
            .await?;
        let said: Value = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
        if said["ok"] == true {
            Ok(())
        } else {
            Err(Refusal::unreadable())
        }
    }
}

impl Inner {
    /// A request with the account's own token.
    pub(super) async fn as_account(
        self: &std::sync::Arc<Self>,
        turn: u64,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Bytes, Refusal> {
        let address = format!("{}{path}", self.asker.place.service);
        let trust = &self.asker.trust;
        let mut token = self.token(turn, None).await?;
        let mut again = true;
        loop {
            self.same(turn)?;
            let by = By::Account(&token);
            let sent = body.map_or(Sent::Nothing, Sent::Json);
            let answer = ask(trust, method.clone(), &address, by, sent).await;
            self.same(turn)?;
            let answer = answer.map_err(super::web::NoAnswer::of_service)?;
            if answer.is_yes() {
                return Ok(answer.body);
            }
            let refusal = Refusal::of_service(answer.status, &answer.body);
            token = self.instead(turn, refusal, token, &mut again).await?;
        }
    }

    /// Another account token after the service answered `refusal` to this one, once. If there is
    /// none, the refusal stands.
    pub(super) async fn instead(
        self: &std::sync::Arc<Self>,
        turn: u64,
        refusal: Refusal,
        token: String,
        again: &mut bool,
    ) -> Result<String, Refusal> {
        if !(refusal.bad_token && std::mem::take(again)) {
            return Err(refusal);
        }
        let next = self.token(turn, Some(&token)).await?;
        if next == token {
            Err(refusal)
        } else {
            Ok(next)
        }
    }

    /// A `POST` with a token that is bound to this device's key, and a proof. A token that the
    /// service turns down before its end is replaced once.
    async fn as_device(
        self: &std::sync::Arc<Self>,
        turn: u64,
        scopes: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Bytes, Refusal> {
        let address = format!("{}{path}", self.asker.place.service);
        let key = self.key().await?;
        let mut again = true;
        loop {
            let token = self.bound(turn, scopes).await?;
            let once = self.asker.world.once();
            let proof = key.prove("POST", &address, Some(&token), &once);
            let proof = proof.map_err(|bad| Refusal::new(Kind::Blocked, bad.to_string()))?;
            self.same(turn)?;
            let by = By::Key {
                proof: &proof,
                token: Some(&token),
            };
            let sent = body.map_or(Sent::Nothing, Sent::Json);
            let answer = ask(&self.asker.trust, Method::POST, &address, by, sent).await;
            self.same(turn)?;
            let answer = answer.map_err(super::web::NoAnswer::of_service)?;
            if answer.is_yes() {
                return Ok(answer.body);
            }
            let refusal = Refusal::of_service(answer.status, &answer.body);
            if !(refusal.bad_token && std::mem::take(&mut again)) {
                return Err(refusal);
            }
            // Only the one that was turned down: another may be there by now.
            let mut kept = lock(&self.bound);
            if kept.get(scopes).is_some_and(|bound| bound.token == token) {
                kept.remove(scopes);
            }
        }
    }

    /// The service's token for this device's key.
    async fn bound(
        self: &std::sync::Arc<Self>,
        turn: u64,
        scopes: &'static str,
    ) -> Result<String, Refusal> {
        let _one = self.binding.lock().await;
        self.same(turn)?;
        let now = self.asker.world.now();
        let kept = lock(&self.bound)
            .get(scopes)
            .filter(|bound| bound.expires_at > now + SPENT)
            .map(|bound| bound.token.clone());
        if let Some(token) = kept {
            return Ok(token);
        }
        let key = self.key().await?;
        let service = &self.asker.place.service;
        let address = format!("{service}/v1/client/dpop-token");
        let mut subject = self.token(turn, None).await?;
        let mut again = true;
        let answer = loop {
            let proof = key.prove("POST", &address, None, &self.asker.world.once());
            let proof = proof.map_err(|bad| Refusal::new(Kind::Blocked, bad.to_string()))?;
            let fields = [
                ("grant_type", EXCHANGE),
                ("subject_token", subject.as_str()),
                ("subject_token_type", JWT),
                ("requested_token_type", ACCESS_TOKEN),
                ("resource", service.as_str()),
                ("scope", scopes),
                ("client_id", CLIENT),
            ];
            let by = By::Key {
                proof: &proof,
                token: None,
            };
            self.same(turn)?;
            let sent = Sent::Form(&fields);
            let answer = ask(&self.asker.trust, Method::POST, &address, by, sent).await;
            self.same(turn)?;
            let answer = answer.map_err(super::web::NoAnswer::of_service)?;
            if answer.is_yes() {
                break answer;
            }
            let refusal = Refusal::of_service(answer.status, &answer.body);
            subject = self.instead(turn, refusal, subject, &mut again).await?;
        };
        let granted: Exchanged = answer.json().ok_or_else(Refusal::unreadable)?;
        if granted.token_type != "DPoP" || granted.issued_token_type != ACCESS_TOKEN {
            return Err(Refusal::unreadable());
        }
        if !same_scopes(&granted.scope, scopes) {
            return Err(Refusal::new(
                Kind::Blocked,
                "Talia Connect gave this device other rights than it asked for.",
            )
            .at(Stop::at(Hop::Service).class(Class::Permission)));
        }
        let lasts = granted.expires_in.saturating_mul(1000);
        let mut kept = lock(&self.bound);
        // Signing out empties this: nothing is put in after it.
        self.same(turn)?;
        let expires_at = self.asker.world.now().saturating_add(lasts);
        let token = granted.access_token.clone();
        kept.insert(scopes, Bound { token, expires_at });
        Ok(granted.access_token)
    }

    /// A way to a machine for this device's key.
    pub(super) async fn way(
        self: &std::sync::Arc<Self>,
        turn: u64,
        environment_id: &str,
    ) -> Result<Way, Refusal> {
        let thumbprint = self.key().await?.thumbprint().to_owned();
        let path = format!("/v1/environments/{}/connect", path_part(environment_id));
        let body = json!({ "clientKeyThumbprint": thumbprint });
        let body = self
            .as_device(turn, FOR_CONNECT, &path, Some(&body))
            .await?;
        let said: Connected = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
        if said.environment_id != environment_id {
            return Err(mixed_up());
        }
        let origin = self.asker.place.machine(&said.endpoint.http_base_url);
        Ok(Way {
            origin: origin.ok_or_else(mixed_up)?,
            credential: said.credential,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_one_part_of_the_path_and_scopes_are_a_set() {
        assert_eq!(path_part("a/../b?c#d é"), "a%2F..%2Fb%3Fc%23d%20%C3%A9");
        assert!(same_scopes("b a a", "a b"));
        assert!(!same_scopes("a", "a b"));
        assert!(!same_scopes("a b c", "a b"));
    }
}
