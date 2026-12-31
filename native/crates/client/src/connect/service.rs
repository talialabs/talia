//! The account service: which machines the account has, how they are, a way to one, and taking one
//! out of the account. Upstream: `client-runtime/src/relay/managedRelay.ts` and, for what an answer
//! has to be, `relay/discovery.ts`.

use std::sync::Arc;

use hyper::Method;
use hyper::body::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};

use super::account::{Account, Inner, SignIn, lock};
use super::proof::{BadKey, Key};
use super::refusal::{self, Kind, Refusal};
use super::roster::Apps;
use super::web::{Answer, By, Sent, ask};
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

/// A proof that was made, and the thumbprint of the key that signed it.
pub(super) struct Shown {
    pub(super) proof: String,
    pub(super) key: String,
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

/// The computers on which the account's app is signed in, or was.
#[derive(Deserialize)]
struct SignIns {
    apps: Vec<AppSignIn>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSignIn {
    /// The thumbprint of its key.
    key: String,
    confirmed: bool,
    ended_at: Option<String>,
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

fn unproved(bad: BadKey) -> Refusal {
    Refusal::new(Kind::Blocked, bad.to_string())
}

/// Whether this is what a key is called: 32 bytes in base64url. A machine trims what it is sent, so
/// nothing else is passed on to one.
fn is_thumbprint(text: &str) -> bool {
    let fits = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    text.len() == 43 && text.bytes().all(fits)
}

/// What the service's list means for the app whose key is called `own`. Its own key is never among
/// those that machines are to forget.
fn read_apps(said: SignIns, own: &str) -> Apps {
    let mut confirmed = false;
    let mut ended = Vec::new();
    for app in said.apps {
        let is_own = app.key == own;
        if app.ended_at.is_none() {
            confirmed |= app.confirmed && is_own;
        } else if !is_own && is_thumbprint(&app.key) {
            ended.push(app.key);
        }
    }
    Apps { confirmed, ended }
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
        Ok(self.listed().await?.0)
    }

    /// The account's machines, and the ids of those whose address is not to be used: they are left
    /// out, not the others with them, and are in the account all the same.
    pub(super) async fn listed(&self) -> Result<(Vec<Linked>, Vec<String>), Refusal> {
        let turn = self.signed_in()?;
        let inner = self.inner();
        let body = { inner.as_account(turn, Method::GET, "/v1/environments", None) }.await?;
        let listed: Listed = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
        let place = &inner.asker.place;
        let (mut machines, mut unusable) = (Vec::new(), Vec::new());
        for record in listed.environments {
            let Some(origin) = place.machine(&record.endpoint.http_base_url) else {
                unusable.push(record.environment_id);
                continue;
            };
            machines.push(Linked {
                origin,
                tunnel: record.endpoint.provider_kind == "cloudflare_tunnel",
                environment_id: record.environment_id,
                label: crate::one_line(&record.label),
                linked_at: millis(&record.linked_at),
            });
        }
        Ok((machines, unusable))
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

    /// What the service says of the account's apps. One from before patch 13 of `connect/service`
    /// knows nothing of them, and refuses.
    pub(super) async fn apps(&self) -> Result<Apps, Refusal> {
        let turn = self.signed_in()?;
        let inner = self.inner();
        // The service puts an app into the list when it gives it a token.
        inner.bound(turn, FOR_STATUS).await?;
        let path = "/v1/client/app-sign-ins";
        let body = inner.as_account(turn, Method::GET, path, None).await?;
        let said: SignIns = serde_json::from_slice(&body).map_err(|_| Refusal::unreadable())?;
        let own = inner.key().await?;
        Ok(read_apps(said, own.thumbprint()))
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
        let body = inner.as_device(turn, FOR_STATUS, &path, None).await;
        let body = body.inspect_err(|no| inner.hears(turn, Some(&machine.environment_id), no))?;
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
            self.inner().says_no(turn, environment_id);
            Ok(())
        } else {
            Err(Refusal::unreadable())
        }
    }
}

impl Inner {
    /// Says that this request with the account's token comes from this device: the service asks for
    /// it once somebody has signed an app of the account out. Without a proof the request goes all
    /// the same, since the service may not ask for one; why there is none is said when it does.
    pub(super) fn beside(
        &self,
        key: &Result<Arc<Key>, Refusal>,
        method: &Method,
        address: &str,
        token: &str,
    ) -> Result<Shown, Refusal> {
        let key = key.as_ref().map_err(Refusal::clone)?;
        let once = self.asker.world.once();
        let proof = key.prove(method.as_str(), address, Some(token), &once);
        Ok(Shown {
            proof: proof.map_err(unproved)?,
            key: key.thumbprint().to_owned(),
        })
    }

    /// What the service said no with. When it lets this app in no more, the sign-in ends here too.
    /// `shown` is the key that it was shown, or why it was shown none: then the no is about that
    /// and says nothing of this app, which stays signed in.
    pub(super) fn refused(
        self: &Arc<Self>,
        turn: u64,
        shown: Result<&str, &Refusal>,
        answer: &Answer,
    ) -> Refusal {
        let refusal = Refusal::of_service(answer.status, &answer.body);
        match (refusal.shut, shown) {
            (Some(_), Err(unshown)) => return unshown.clone(),
            (Some(shut), Ok(key)) => self.shuts(turn, shut, key.to_owned()),
            (None, _) => {}
        }
        refusal
    }

    /// What the browser brought back for the service is shown to it before anything else is asked: an
    /// account that has signed an app out lets this one in only then.
    async fn introduce(self: &Arc<Self>, turn: u64) -> Result<(), Refusal> {
        if lock(&self.app_code).is_none() {
            return Ok(());
        }
        match self.bound(turn, FOR_STATUS).await {
            // It is shown again with the next request, or nothing more is asked at all.
            Err(refusal) if refusal.kind == Kind::Later || refusal.shut.is_some() => Err(refusal),
            // Else the request says itself what is wrong.
            _ => Ok(()),
        }
    }

    /// A request with the account's own token.
    pub(super) async fn as_account(
        self: &Arc<Self>,
        turn: u64,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Bytes, Refusal> {
        let address = format!("{}{path}", self.asker.place.service);
        let trust = &self.asker.trust();
        self.introduce(turn).await?;
        let mut token = self.token(turn, None).await?;
        let key = self.key().await;
        let mut again = true;
        loop {
            self.same(turn)?;
            let shown = self.beside(&key, &method, &address, &token);
            let by = By::Account {
                token: &token,
                proof: shown.as_ref().ok().map(|shown| &*shown.proof),
            };
            let sent = body.map_or(Sent::Nothing, Sent::Json);
            let answer = ask(trust, method.clone(), &address, by, sent).await;
            self.same(turn)?;
            let answer = answer.map_err(super::web::NoAnswer::of_service)?;
            if answer.is_yes() {
                return Ok(answer.body);
            }
            let refusal = self.refused(turn, shown.as_ref().map(|shown| &*shown.key), &answer);
            token = self.instead(turn, refusal, token, &mut again).await?;
        }
    }

    /// Another account token after the service answered `refusal` to this one, once. If there is
    /// none, the refusal stands.
    pub(super) async fn instead(
        self: &Arc<Self>,
        turn: u64,
        refusal: Refusal,
        token: String,
        again: &mut bool,
    ) -> Result<String, Refusal> {
        if !(refusal.bad_token && std::mem::take(again)) {
            self.hears(turn, None, &refusal);
            return Err(refusal);
        }
        let next = self.token(turn, Some(&token)).await?;
        if next == token {
            self.hears(turn, None, &refusal);
            Err(refusal)
        } else {
            Ok(next)
        }
    }

    /// A `POST` with a token that is bound to this device's key, and a proof. A token that the
    /// service turns down before its end is replaced once.
    async fn as_device(
        self: &Arc<Self>,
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
            let proof = proof.map_err(unproved)?;
            self.same(turn)?;
            let by = By::Key {
                proof: &proof,
                token: Some(&token),
            };
            let sent = body.map_or(Sent::Nothing, Sent::Json);
            let answer = ask(&self.asker.trust(), Method::POST, &address, by, sent).await;
            self.same(turn)?;
            let answer = answer.map_err(super::web::NoAnswer::of_service)?;
            if answer.is_yes() {
                return Ok(answer.body);
            }
            let refusal = self.refused(turn, Ok(key.thumbprint()), &answer);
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
    async fn bound(self: &Arc<Self>, turn: u64, scopes: &'static str) -> Result<String, Refusal> {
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
        let computer = self.computer().await;
        let app_code = lock(&self.app_code).clone();
        let service = &self.asker.place.service;
        let address = format!("{service}/v1/client/dpop-token");
        let mut subject = self.token(turn, None).await?;
        let mut again = true;
        let answer = loop {
            let proof = key.prove("POST", &address, None, &self.asker.world.once());
            let proof = proof.map_err(unproved)?;
            let mut fields = vec![
                ("grant_type", EXCHANGE),
                ("subject_token", subject.as_str()),
                ("subject_token_type", JWT),
                ("requested_token_type", ACCESS_TOKEN),
                ("resource", service.as_str()),
                ("scope", scopes),
                ("client_id", CLIENT),
                // For the list of the account's apps. A service without one does not look at these.
                ("app_system", computer.system),
            ];
            fields.extend(computer.name.as_deref().map(|name| ("app_name", name)));
            fields.extend(app_code.as_deref().map(|code| ("app_code", code)));
            let by = By::Key {
                proof: &proof,
                token: None,
            };
            self.same(turn)?;
            let sent = Sent::Form(&fields);
            let answer = ask(&self.asker.trust(), Method::POST, &address, by, sent).await;
            self.same(turn)?;
            let answer = answer.map_err(super::web::NoAnswer::of_service)?;
            if answer.is_yes() {
                break answer;
            }
            let refusal = self.refused(turn, Ok(key.thumbprint()), &answer);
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
        // It is good once. Not one that somebody has signed in with since.
        let mut shown = lock(&self.app_code);
        if *shown == app_code {
            *shown = None;
        }
        drop(shown);
        let expires_at = self.asker.world.now().saturating_add(lasts);
        let token = granted.access_token.clone();
        kept.insert(scopes, Bound { token, expires_at });
        Ok(granted.access_token)
    }

    /// A way to a machine for this device's key.
    pub(super) async fn way(
        self: &Arc<Self>,
        turn: u64,
        environment_id: &str,
    ) -> Result<Way, Refusal> {
        let thumbprint = self.key().await?.thumbprint().to_owned();
        let path = format!("/v1/environments/{}/connect", path_part(environment_id));
        let body = json!({ "clientKeyThumbprint": thumbprint });
        let body = self.as_device(turn, FOR_CONNECT, &path, Some(&body)).await;
        let body = body.inspect_err(|no| self.hears(turn, Some(environment_id), no))?;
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

    #[test]
    fn no_machine_is_told_to_forget_this_app() {
        let (own, other) = ("o".repeat(43), "-_9".repeat(14) + "x");
        let list = |keys: &[(&str, bool)]| SignIns {
            apps: { keys.iter() }
                .map(|(key, ended)| AppSignIn {
                    key: (*key).to_owned(),
                    confirmed: true,
                    ended_at: ended.then(|| "2026-12-27T10:00:00.000Z".to_owned()),
                })
                .collect(),
        };
        let spaced = [format!("{own} "), format!("\n{own}")];
        let short = "o".repeat(42);
        let ended =
            [&*own, &*spaced[0], &*spaced[1], &*short, "", "ö", &*other].map(|key| (key, true));
        let apps = read_apps(list(&ended), &own);
        assert_eq!(apps.ended, std::slice::from_ref(&other));
        assert!(!apps.confirmed, "it was ended");

        let apps = read_apps(list(&[(&*own, false), (&*other, false)]), &own);
        assert!(apps.confirmed && apps.ended.is_empty());
        assert!(!read_apps(list(&[(&*other, false), (&*spaced[0], false)]), &own).confirmed);
    }
}
