//! What the account service asks this server: whether it is there, and for a
//! code for one device of the account. Upstream: `answerHealthRequest` and
//! `mintCredential` in `apps/server/src/cloud/CloudLink.ts`.
//!
//! Both routes are open to everybody, for the service has no session here. What
//! counts is the note in the request: signed by the service this server is
//! linked with, about this server and the linked account, not older than five
//! minutes, and good once.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use talia_app::{Environment, HookError, Need};
use talia_auth::{ConnectCodes, ConnectDevice};
use talia_kernel::{Env, SettingsReader};
use talia_prims::{DateTimeUtc, Random};
use tokio::sync::OnceCell;

use crate::files::{FileError, Files, Link, Note};
use crate::jwt::{self, Claims, Expected, PublicKey, SigningKey, seconds};

/// What the session of such a device is called in the list of clients.
const DEVICE: &str = "Talia Connect";
/// A note may not say that it is good for longer, in seconds.
const LONGEST: f64 = 300.0;
const HOUR: i64 = 3_600_000;

/// Why the service gets no answer. The texts of the first five are upstream's,
/// which T3's service and ours pass on.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Refused {
    /// Not linked: there is no key to check a note with.
    #[error("Cloud mint public key is not installed for this environment.")]
    NotLinked,
    #[error("Invalid cloud {0} request.")]
    Note(&'static str),
    #[error("Cloud {0} request was already consumed.")]
    Used(&'static str),
    #[error("Could not answer cloud health request.")]
    Health(#[source] Cause),
    #[error("Could not issue cloud connection credential.")]
    Mint(#[source] Cause),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Cause {
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Code(#[from] talia_auth::NoConnectCode),
    #[error("the key of the account service cannot be read")]
    ServiceKey,
    #[error("this server could not describe itself: {0}")]
    Environment(String),
    #[error("the work was given up: {0}")]
    GivenUp(#[from] tokio::task::JoinError),
}

#[derive(Deserialize)]
pub(crate) struct Question {
    pub proof: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Minted {
    credential: String,
    expires_at: DateTimeUtc,
    proof: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MintedClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    jti: String,
    iat: i64,
    exp: i64,
    environment_id: &'a str,
    client_proof_key_thumbprint: &'a str,
    request_nonce: &'a str,
    credential: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Healthy {
    environment_id: String,
    status: &'static str,
    descriptor: Value,
    checked_at: DateTimeUtc,
    proof: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthyClaims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    jti: String,
    iat: i64,
    exp: i64,
    environment_id: &'a str,
    request_nonce: &'a str,
    status: &'static str,
    descriptor: &'a Value,
    checked_at: DateTimeUtc,
}

/// The parts of the server that an answer needs.
pub(crate) struct Asked {
    pub files: Files,
    pub environment_id: String,
    pub env: Env,
    pub random: Arc<dyn Random>,
    pub codes: Need<dyn ConnectCodes>,
    pub environment: Need<dyn Environment>,
    pub settings: Need<dyn SettingsReader>,
    /// Read once: it never changes.
    pub key: OnceCell<Arc<SigningKey>>,
    /// When the old markers were removed last.
    pub pruned: AtomicI64,
}

/// A note that is good and has been used up.
struct Good {
    link: Link,
    claims: Claims,
    nonce: String,
}

impl Asked {
    /// What this server is called in a note, by itself and by the service.
    pub(crate) fn issuer(&self) -> String {
        format!("t3-env:{}", self.environment_id)
    }

    pub(crate) async fn key(&self) -> Result<&Arc<SigningKey>, Cause> {
        let key = self.key.get_or_try_init(|| async {
            let (files, random) = (self.files.clone(), Arc::clone(&self.random));
            let key = tokio::task::spawn_blocking(move || files.key(random.as_ref())).await??;
            Ok::<_, Cause>(Arc::new(key))
        });
        key.await
    }

    /// Whether `claims` are what the linked service may ask with for `scope`.
    fn fits(&self, claims: &Claims, link: &Link, scope: &str) -> bool {
        let is = |name, wanted: &str| claims.text(name) == Some(wanted);
        let lifetime = claims.whole("exp").zip(claims.whole("iat"));
        let scopes = claims.get("scope").and_then(Value::as_array);
        is("environmentId", &self.environment_id)
            && is("sub", &link.user)
            && claims.text("nonce").is_some()
            && lifetime.is_some_and(|(end, start)| end > start && end - start <= LONGEST)
            && scopes.is_some_and(|scopes| matches!(scopes.as_slice(), [only] if only == scope))
    }

    /// The key of the device a code is asked for. It is said twice, and both
    /// have to be the same.
    fn device(claims: &Claims) -> Option<String> {
        let key = claims.text("clientProofKeyThumbprint")?;
        let bound = jwt::filled(claims.get("cnf")?.as_object()?.get("jkt")?)?;
        let known = claims
            .get("deviceId")
            .is_none_or(|id| jwt::filled(id).is_some());
        (key == bound && known).then(|| key.to_owned())
    }

    /// Checks `proof` and uses it up. Every other step comes after this one.
    async fn good(
        &self,
        proof: String,
        note: Note,
        now: DateTimeUtc,
        failed: fn(Cause) -> Refused,
    ) -> Result<Good, Refused> {
        let (name, typ, scope) = match note {
            Note::Mint => ("mint", jwt::MINT_REQUEST, "environment:connect"),
            Note::Health => ("health", jwt::HEALTH_REQUEST, "environment:status"),
        };
        let files = self.files.clone();
        let link = tokio::task::spawn_blocking(move || files.link());
        let link = link.await.map_err(|error| failed(error.into()))?;
        let link = link.map_err(|error| failed(error.into()))?;
        let link = link.ok_or(Refused::NotLinked)?;
        let key = PublicKey::from_pem(&link.service_key);
        let expected = Expected {
            key: key.ok_or_else(|| failed(Cause::ServiceKey))?,
            typ,
            issuer: &link.issuer,
            audience: &self.issuer(),
            now: seconds(now),
            max_age: jwt::MAX_AGE,
        };
        let claims = jwt::verify(talia_prims::js::trim(&proof), &expected)
            .filter(|claims| self.fits(claims, &link, scope))
            .filter(|claims| note == Note::Health || Self::device(claims).is_some())
            .ok_or(Refused::Note(name))?;
        let text = |name| claims.text(name).map(str::to_owned);
        let (Some(id), Some(nonce)) = (text("jti"), text("nonce")) else {
            return Err(Refused::Note(name));
        };
        let files = self.files.clone();
        let once = nonce.clone();
        let fresh = tokio::task::spawn_blocking(move || files.use_up(note, [&id, &once], now));
        let fresh = fresh.await.map_err(|error| failed(error.into()))?;
        if !fresh.map_err(|error| failed(error.into()))? {
            return Err(Refused::Used(name));
        }
        self.prune(now);
        Ok(Good {
            link,
            claims,
            nonce,
        })
    }

    /// Markers only pile up where notes are used up, so that is where the old
    /// ones go, at most hourly. Nobody waits for it.
    fn prune(&self, now: DateTimeUtc) {
        let last = self.pruned.load(Ordering::Relaxed);
        let relaxed = Ordering::Relaxed;
        if now.millis() - last < HOUR
            || self
                .pruned
                .compare_exchange(last, now.millis(), relaxed, relaxed)
                .is_err()
        {
            return;
        }
        let files = self.files.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = files.prune(now) {
                tracing::warn!(%error, "could not remove old markers of Talia Connect");
            }
        });
    }

    pub(crate) async fn health(&self, proof: String) -> Result<Healthy, Refused> {
        let now = DateTimeUtc::now(self.env.clock.as_ref());
        let good = self.good(proof, Note::Health, now, Refused::Health).await?;
        self.describe(&good, now).await.map_err(Refused::Health)
    }

    /// How this server describes itself to the account service: without whether
    /// the machine is usually on. That says when its people are there, only their
    /// own devices use it, and those hear it from this server.
    pub(crate) async fn descriptor(&self) -> Result<Value, HookError> {
        let mut descriptor = self.environment.get().descriptor().await?;
        if let Some(fields) = descriptor.as_object_mut() {
            fields.shift_remove("alwaysOn");
        }
        Ok(descriptor)
    }

    async fn describe(&self, good: &Good, now: DateTimeUtc) -> Result<Healthy, Cause> {
        let descriptor = self.descriptor().await;
        let descriptor = descriptor.map_err(|error| Cause::Environment(error.to_string()))?;
        let claims = HealthyClaims {
            iss: &self.issuer(),
            aud: &good.link.issuer,
            sub: &self.environment_id,
            jti: self.env.uuids.v4(),
            iat: seconds(now),
            exp: seconds(now) + 300,
            environment_id: &self.environment_id,
            request_nonce: &good.nonce,
            status: "online",
            descriptor: &descriptor,
            checked_at: now,
        };
        let proof = self.key().await?.sign(jwt::HEALTH_ANSWER, &claims)?;
        Ok(Healthy {
            environment_id: self.environment_id.clone(),
            status: "online",
            descriptor,
            checked_at: now,
            proof,
        })
    }

    /// A code for one device of the account.
    pub(crate) async fn mint(&self, proof: String) -> Result<Minted, Refused> {
        let now = DateTimeUtc::now(self.env.clock.as_ref());
        let good = self.good(proof, Note::Mint, now, Refused::Mint).await?;
        let device = Self::device(&good.claims).ok_or(Refused::Note("mint"))?;
        self.let_in(&good, &device, now)
            .await
            .map_err(Refused::Mint)
    }

    async fn let_in(&self, good: &Good, device: &str, now: DateTimeUtc) -> Result<Minted, Cause> {
        let ask = self
            .settings
            .get()
            .current()
            .require_connect_device_approval;
        let device = ConnectDevice {
            key: device,
            label: DEVICE,
            ask,
            link: &crate::outage::name_of(&good.link),
        };
        let code = self.codes.get().connect_code(device).await?;
        let claims = MintedClaims {
            iss: &self.issuer(),
            aud: &good.link.issuer,
            sub: &self.environment_id,
            jti: self.env.uuids.v4(),
            iat: seconds(now),
            exp: seconds(code.expires_at),
            environment_id: &self.environment_id,
            client_proof_key_thumbprint: device.key,
            request_nonce: &good.nonce,
            credential: &code.credential,
        };
        let proof = self.key().await?.sign(jwt::MINT_ANSWER, &claims)?;
        Ok(Minted {
            credential: code.credential,
            expires_at: code.expires_at,
            proof,
        })
    }
}
