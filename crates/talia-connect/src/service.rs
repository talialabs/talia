//! The account service: what this machine asks of it. Upstream:
//! `packages/contracts/src/relay.ts` for the forms and `cloud/relayResponse.ts`
//! for what an error means.

use std::time::Duration;

use hyper::header::{DATE, HeaderName, RETRY_AFTER};
use hyper::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use talia_prims::DateTimeUtc;
use url::Url;

use crate::request::Stands;
use crate::web::{Answer, NoAnswer, Sent, Web};

const PATIENCE: Duration = Duration::from_secs(10);
/// Making a tunnel takes several calls to Cloudflare.
const MAKES: Duration = Duration::from_mins(2);
const LONGEST_WAIT: Duration = Duration::from_mins(15);
/// A machine whose clock differs by more, in milliseconds, may not be believed:
/// its notes are good for a minute, and the service lets another one pass.
const CLOCK: i64 = 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The sign-in or the link is not, or no longer, known.
    Unknown,
    /// Asking again brings the same answer.
    Refused,
    /// It may work later.
    Later,
}

/// The service did not do what it was asked. For people to read: it has the
/// service's own words and nothing of what was sent.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{said}")]
pub struct ServiceError {
    pub kind: Kind,
    /// A no to this machine, and not to how it asked.
    pub forbidden: bool,
    said: String,
    /// How long it asked to be left alone.
    pub after: Option<Duration>,
    /// It may have begun with what it was asked.
    pub heard: bool,
    /// How the machine's request to join an account ended, if the service says
    /// that it did.
    pub(crate) ended: Option<Stands>,
    /// It said no and why, in words that are its own.
    pub(crate) is_answer: bool,
    /// The time there, if it may be that it did not believe this machine, whose
    /// clock is wrong.
    pub clock: Option<DateTimeUtc>,
}

impl ServiceError {
    /// The answer to a note that had the service's own time: it is about the
    /// link, whatever the clock here says.
    pub(crate) fn in_time(self) -> Self {
        if self.clock.is_none() {
            return self;
        }
        Self {
            kind: Kind::Unknown,
            said: "Talia Connect does not accept the link of this machine.".to_owned(),
            clock: None,
            ..self
        }
    }

    fn later(why: &str) -> Self {
        Self {
            kind: Kind::Later,
            forbidden: false,
            said: format!("Talia Connect did not answer: {why}."),
            after: None,
            heard: true,
            ended: None,
            is_answer: false,
            clock: None,
        }
    }
}

impl From<NoAnswer> for ServiceError {
    fn from(why: NoAnswer) -> Self {
        Self {
            heard: matches!(why, NoAnswer::Late),
            ..Self::later(&why.to_string())
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Origin {
    pub local_http_host: &'static str,
    pub local_http_port: u16,
}

#[derive(Deserialize)]
struct Done {
    ok: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Held {
    #[serde(rename = "holdWebhooksWhileOffline")]
    _hold: bool,
}

#[derive(Deserialize)]
struct Woken {
    pending: bool,
}

#[derive(Deserialize)]
struct Challenge {
    challenge: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Endpoint {
    pub http_base_url: String,
    provider_kind: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Runtime {
    provider_kind: String,
    pub connector_token: String,
    #[serde(default)]
    pub tunnel_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Linked {
    pub cloud_user_id: String,
    pub environment_id: String,
    #[serde(flatten)]
    pub given: Given,
    pub relay_issuer: String,
    pub environment_credential: String,
    pub cloud_mint_public_key: String,
}

/// A tunnel and the name it has.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Given {
    pub endpoint: Endpoint,
    pub endpoint_runtime: Runtime,
}

impl Given {
    pub(crate) fn is_tunnel(&self) -> bool {
        let kinds = [
            &self.endpoint.provider_kind,
            &self.endpoint_runtime.provider_kind,
        ];
        kinds.into_iter().all(|kind| kind == "cloudflare_tunnel")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Registered {
    Ready,
    RecoveryRequired,
}

#[derive(Deserialize)]
struct Registration {
    status: Registered,
}

/// `RelayHostRequestHostView`: how a request to join an account stands.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub request_id: String,
    pub status: Stands,
    pub expires_at: String,
    /// The text that a proof for the link has to hold, while there is a yes that
    /// was not used.
    pub challenge: Option<String>,
}

impl View {
    /// It is shown to people and made part of an address.
    fn is_one(&self) -> bool {
        let id = self.request_id.strip_prefix("hr_").unwrap_or_default();
        let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        (16..=64).contains(&id.len())
            && id.bytes().all(is_plain)
            && self.status != Stands::Failed
            && DateTimeUtc::parse(&self.expires_at).is_some()
            && !self.expires_at.contains(char::is_control)
    }
}

/// `RelayWebPushSignatureResponse` of patch 0011. No `Debug`: the signature is
/// good for whoever has it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PushKey {
    pub public_key: String,
    #[serde(default)]
    pub signature: Option<String>,
}

/// Why there is no signature for notices.
pub(crate) enum NoSignature {
    /// It does not know this machine, or not any more.
    Unlinked,
    /// It has no key, or does not know the question.
    NoKey,
    /// Nobody gets anything there now.
    Closed,
    Away(ServiceError),
}

#[derive(Deserialize)]
struct Tagged {
    #[serde(rename = "_tag")]
    tag: String,
}

/// This server as the service knows it.
pub(crate) struct Machine<'a> {
    pub environment_id: &'a str,
    pub user: &'a str,
    pub credential: &'a str,
}

/// The service at one address.
pub(crate) struct Service<'a> {
    pub web: &'a Web,
    /// Its origin, without a slash at its end.
    pub address: &'a str,
}

fn unreadable() -> ServiceError {
    ServiceError::later("its answer cannot be read")
}

/// What a machine asks for: all that the service has, as upstream does.
fn wants() -> Value {
    json!({
        "notificationsEnabled": true,
        "liveActivitiesEnabled": true,
        "managedTunnelsEnabled": true,
    })
}

impl Service<'_> {
    /// Whatever it answers, a refusal too.
    async fn answer(
        &self,
        method: Method,
        path: &[&str],
        bearer: Option<&str>,
        body: Option<Value>,
        patience: Duration,
    ) -> Result<Answer, ServiceError> {
        let mut address =
            Url::parse(self.address).map_err(|_| ServiceError::from(NoAnswer::Request))?;
        if let Ok(mut segments) = address.path_segments_mut() {
            segments.clear().extend(path);
        }
        let sent = match body {
            Some(body) => Sent::json(&body)?,
            None => Sent::Nothing,
        };
        let asked = self
            .web
            .ask(method, address.as_str(), bearer, sent, patience);
        Ok(asked.await?)
    }

    async fn ask<'b, T: DeserializeOwned>(
        &self,
        method: Method,
        path: &[&str],
        bearer: impl Into<Option<&'b str>>,
        body: Option<Value>,
        patience: Duration,
    ) -> Result<T, ServiceError> {
        let asked = self.answer(method, path, bearer.into(), body, patience);
        let answer = asked.await?;
        if !answer.status.is_success() {
            return Err(refusal(&answer, self.web.now()));
        }
        answer.json().ok_or_else(unreadable)
    }

    async fn view(&self, path: &[&str], proof: &str) -> Result<View, ServiceError> {
        // Nobody is signed in here: what counts is the proof.
        let body = Some(json!({"proof": proof}));
        let asked = self.ask(Method::POST, path, None, body, PATIENCE);
        let view: View = asked.await?;
        view.is_one().then_some(view).ok_or_else(unreadable)
    }

    /// Asks whoever has the address in `proof` to add this machine.
    pub(crate) async fn create_request(&self, proof: &str) -> Result<View, ServiceError> {
        self.view(&["v1", "host-requests"], proof).await
    }

    /// `act`: `poll` or `cancel`.
    pub(crate) async fn host_request(
        &self,
        id: &str,
        act: &str,
        proof: &str,
    ) -> Result<View, ServiceError> {
        let view = self.view(&["v1", "host-requests", id, act], proof).await?;
        // Of another one it would say nothing about this.
        (view.request_id == id)
            .then_some(view)
            .ok_or_else(unreadable)
    }

    /// Uses the yes that the request `id` got: a link with the account it is of.
    pub(crate) async fn link_request(&self, id: &str, proof: &str) -> Result<Linked, ServiceError> {
        let path = ["v1", "host-requests", id, "link"];
        let body = Some(json!({"proof": proof}));
        self.ask(Method::POST, &path, None, body, MAKES).await
    }

    /// The text that a proof for a link has to hold.
    pub(crate) async fn challenge(&self, bearer: &str) -> Result<String, ServiceError> {
        let path = ["v1", "client", "environment-link-challenges"];
        let asked = self.ask(Method::POST, &path, bearer, Some(wants()), PATIENCE);
        let Challenge { challenge } = asked.await?;
        Ok(challenge)
    }

    pub(crate) async fn link(&self, bearer: &str, proof: &str) -> Result<Linked, ServiceError> {
        let mut body = json!({"proof": proof});
        if let (Some(body), Value::Object(wants)) = (body.as_object_mut(), wants()) {
            body.extend(wants);
        }
        let path = ["v1", "client", "environment-links"];
        self.ask(Method::POST, &path, bearer, Some(body), MAKES)
            .await
    }

    /// Takes a machine out of the account, and its tunnel away; false if it was
    /// not in it.
    pub(crate) async fn unlink(
        &self,
        bearer: &str,
        environment_id: &str,
    ) -> Result<bool, ServiceError> {
        let path = ["v1", "client", "environment-links", environment_id];
        let asked = self.ask(Method::DELETE, &path, bearer, None, MAKES);
        let Done { ok } = asked.await?;
        Ok(ok)
    }

    /// Says that the server is here, and hears whether its tunnel is good.
    pub(crate) async fn register(
        &self,
        machine: &Machine<'_>,
        tunnel: &str,
        origin: &Origin,
        proof: &str,
    ) -> Result<Registered, ServiceError> {
        let id = machine.environment_id;
        let path = ["v1", "environments", id, "tunnel", "recovery"];
        let body = json!({
            "cloudUserId": machine.user, "tunnelId": tunnel, "origin": origin, "proof": proof,
        });
        let asked = self.ask(
            Method::POST,
            &path,
            machine.credential,
            Some(body),
            PATIENCE,
        );
        let Registration { status } = asked.await?;
        Ok(status)
    }

    /// Has the tunnel repaired or made anew.
    pub(crate) async fn recover(
        &self,
        machine: &Machine<'_>,
        origin: &Origin,
        proof: &str,
    ) -> Result<Given, ServiceError> {
        let path = ["v1", "environments", machine.environment_id, "tunnel"];
        let body = json!({"cloudUserId": machine.user, "origin": origin, "proof": proof});
        self.ask(Method::POST, &path, machine.credential, Some(body), MAKES)
            .await
    }

    /// Whether the service keeps webhooks for this machine while it is off.
    pub(crate) async fn hold_webhooks(
        &self,
        machine: &Machine<'_>,
        hold: bool,
    ) -> Result<(), ServiceError> {
        let path = [
            "v1",
            "environments",
            machine.environment_id,
            "link-preferences",
        ];
        let body = Some(json!({"holdWebhooksWhileOffline": hold}));
        let asked = self.ask(Method::POST, &path, machine.credential, body, PATIENCE);
        let Held { .. } = asked.await?;
        Ok(())
    }

    /// Has the service send the webhooks that it kept; false if it has none.
    pub(crate) async fn wake_held_hooks(
        &self,
        machine: &Machine<'_>,
    ) -> Result<bool, ServiceError> {
        let id = machine.environment_id;
        let path = ["v1", "environments", id, "hooks", "wake"];
        let asked = self.ask(Method::POST, &path, machine.credential, None, PATIENCE);
        let Woken { pending } = asked.await?;
        Ok(pending)
    }

    /// The key that push services know this service by, and with `audience`, the
    /// origin of one of them, a signature for it.
    pub(crate) async fn push_signature(
        &self,
        machine: &Machine<'_>,
        audience: Option<&str>,
    ) -> Result<PushKey, NoSignature> {
        let id = machine.environment_id;
        let path = ["v1", "environments", id, "web-push-signature"];
        let body = audience.map_or_else(|| json!({}), |audience| json!({"audience": audience}));
        let asked = self.answer(
            Method::POST,
            &path,
            Some(machine.credential),
            Some(body),
            PATIENCE,
        );
        let answer = asked.await.map_err(NoSignature::Away)?;
        if answer.status.is_success() {
            let key = answer.json();
            return key.ok_or_else(|| NoSignature::Away(unreadable()));
        }
        let tagged: Option<Tagged> = answer.json();
        Err(match tagged.as_ref().map(|said| said.tag.as_str()) {
            Some("RelayWebPushNotConfiguredError") => NoSignature::NoKey,
            Some(CLOSED) => NoSignature::Closed,
            // It is older than this.
            _ if answer.status == StatusCode::NOT_FOUND => NoSignature::NoKey,
            // Nothing in the question has a time, so a wrong clock is no reason.
            _ if answer.status == StatusCode::UNAUTHORIZED => NoSignature::Unlinked,
            _ => NoSignature::Away(refusal(&answer, self.web.now())),
        })
    }

    /// Whether phones of the account show what agents do here as it happens;
    /// false if the service does not have the link.
    pub(crate) async fn live_activities(
        &self,
        machine: &Machine<'_>,
        enabled: bool,
    ) -> Result<bool, ServiceError> {
        let id = machine.environment_id;
        let path = ["v1", "environments", id, "live-activity-preference"];
        let body = Some(json!({
            "cloudUserId": machine.user, "liveActivitiesEnabled": enabled,
        }));
        let asked = self.ask(Method::POST, &path, machine.credential, body, PATIENCE);
        let Done { ok } = asked.await?;
        Ok(ok)
    }
}

/// `RelayProtectedError`, as much of it as tells what happened.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    #[serde(rename = "_tag")]
    tag: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    max_tunnels: Option<f64>,
    /// Of a request to join an account.
    #[serde(default)]
    status: Option<Stands>,
    trace_id: String,
}

const CLOSED: &str = "RelayEnvironmentLinkUnavailableError";

const EXPIRED: &str = "RelayEnvironmentLinkProofExpiredError";

const NO_REQUEST: &str = "RelayHostRequestNotFoundError";

impl Said {
    fn ended(&self) -> Option<Stands> {
        match self.tag.as_str() {
            "RelayHostRequestConflictError" => self.status.filter(|status| !status.is_open()),
            NO_REQUEST => Some(Stands::Expired),
            _ if self.reason.as_deref() == Some("key_mismatch") => Some(Stands::Expired),
            _ => None,
        }
    }

    /// What happened and what helps, or nothing for one that is not known.
    fn words(&self) -> Option<(String, &'static str)> {
        const CLOCK: &str = "Is this machine's date and time right? If so, update talia.";
        const LATER: &str = "It may work later.";
        let reason = self.reason.as_deref().map(shown);
        let reason = reason.as_deref().unwrap_or("no reason given");
        Some(match self.tag.as_str() {
            "RelayAuthInvalidError" => (
                format!("this machine's sign-in or link is not accepted ({reason})"),
                "Run `talia connect logout`, then `talia connect`.",
            ),
            EXPIRED => ("this machine's proof came too late".to_owned(), CLOCK),
            "RelayEnvironmentLinkProofInvalidError" => (
                format!("this machine's proof is not accepted ({reason})"),
                match reason {
                    "environment_key_mismatch" => {
                        "The account has this machine with another key. Remove it there, then run \
                         `talia connect` again."
                    }
                    _ => CLOCK,
                },
            ),
            "RelayEnvironmentLinkLimitExceededError" => (
                match self.max_tunnels {
                    Some(most) => format!("this account has its {most} machines already"),
                    None => "this account has as many machines as it may".to_owned(),
                },
                "Remove one there, or run `talia connect unlink` on it, then link this one again.",
            ),
            "RelayEnvironmentLinkFailedError" => (format!("linking failed ({reason})"), LATER),
            CLOSED => {
                (format!("no machine can be linked now ({reason})"), LATER)
            }
            "RelayEnvironmentConnectNotAuthorizedError" => {
                let account = "Is it the right account? `talia connect status` names it.";
                (format!("that is not allowed ({reason})"), account)
            }
            "RelayHostRequestInvalidError" => match reason {
                "invalid_address" => (
                    "that is not an address of a person".to_owned(),
                    "Enter a valid email address.",
                ),
                "key_mismatch" => ("the request is of another key".to_owned(), ""),
                _ => (
                    format!("this machine's proof is not accepted ({reason})"),
                    CLOCK,
                ),
            },
            NO_REQUEST => ("it does not have this request any more".to_owned(), ""),
            "RelayHostRequestConflictError" => (
                format!("the request is already {}", self.status?.word()),
                "",
            ),
            "RelayHostRequestRateLimitedError" => (
                "there were too many requests".to_owned(),
                "Try again later.",
            ),
            "RelayInternalError" => (format!("it has a fault ({reason})"), LATER),
            _ => return None,
        })
    }
}

/// The service takes a note with a wrong time for one that is forged, and so
/// it would seem as if this machine were no longer in the account.
fn wrong_clock(status: StatusCode, now: DateTimeUtc, there: DateTimeUtc) -> Option<ServiceError> {
    let ahead = now.millis() - there.millis();
    if status != StatusCode::UNAUTHORIZED || ahead.abs() <= CLOCK {
        return None;
    }
    let long = (ahead.abs() + 30 * 1000) / (60 * 1000);
    let how = if ahead > 0 { "ahead" } else { "behind" };
    Some(ServiceError {
        kind: Kind::Later,
        forbidden: false,
        said: format!(
            "This machine's clock is {long} min {how}. No new device can come in until its date \
             and time are right."
        ),
        after: None,
        heard: true,
        ended: None,
        is_answer: false,
        clock: Some(there),
    })
}

fn refusal(answer: &Answer, now: DateTimeUtc) -> ServiceError {
    let status = answer.status;
    let there = answer.header(DATE).and_then(DateTimeUtc::parse);
    if let Some(error) = there.and_then(|there| wrong_clock(status, now, there)) {
        return error;
    }
    let said: Option<Said> = answer.json();
    let words = said.as_ref().and_then(|said| Some((said, said.words()?)));
    // Upstream takes a proof that is too old for a wrong clock, which can be
    // put right; any other 401 stays as it is.
    let expired = words.as_ref().is_some_and(|(said, _)| said.tag == EXPIRED);
    let later = [StatusCode::REQUEST_TIMEOUT, StatusCode::TOO_MANY_REQUESTS];
    let kind = match status {
        StatusCode::UNAUTHORIZED if !expired => Kind::Unknown,
        _ if status.is_client_error() && !expired && !later.contains(&status) => Kind::Refused,
        _ => Kind::Later,
    };
    // Upstream goes by the words only where the service is not at fault.
    let is_answer = !status.is_server_error() && status != StatusCode::REQUEST_TIMEOUT;
    let named = words.as_ref().filter(|_| is_answer);
    let ended = named.and_then(|(said, _)| said.ended());
    let is_answer = named.is_some();
    let said = match words {
        Some((said, (what, hint))) => {
            let trace = shown(&said.trace_id);
            let hint = if hint.is_empty() {
                String::new()
            } else {
                format!(" {hint}")
            };
            format!("Talia Connect: {what}.{hint} Trace ID: {trace}.")
        }
        None => {
            let ray = answer.header(HeaderName::from_static("cf-ray"));
            let ray = ray.map(shown).filter(|ray| !ray.is_empty());
            let ray = ray.map_or_else(String::new, |ray| format!(" Cloudflare Ray ID: {ray}."));
            format!(
                "Talia Connect answered HTTP {} and did not say why.{ray}",
                status.as_u16()
            )
        }
    };
    let after = (kind == Kind::Later)
        .then(|| wait(answer.header(RETRY_AFTER)?.trim(), there.unwrap_or(now)))
        .flatten()
        .map(|after| after.min(LONGEST_WAIT))
        .filter(|after| !after.is_zero());
    ServiceError {
        kind,
        forbidden: status == StatusCode::FORBIDDEN,
        said,
        after,
        heard: true,
        ended,
        is_answer,
        clock: None,
    }
}

/// `Retry-After`: seconds, or a time.
fn wait(after: &str, now: DateTimeUtc) -> Option<Duration> {
    if let Ok(seconds) = after.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let long = DateTimeUtc::parse(after)?.millis() - now.millis();
    u64::try_from(long).ok().map(Duration::from_millis)
}

/// As much of a word from outside as may stand on a terminal.
fn shown(id: &str) -> String {
    let plain = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    id.chars().filter(plain).take(128).collect()
}

#[cfg(test)]
mod tests {
    use hyper::header::HeaderMap;

    use super::*;

    /// One answer, and what upstream's own code took it for.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Meaning {
        status: u16,
        headers: std::collections::HashMap<String, String>,
        body: Value,
        rejection: String,
        retry_after_millis: Option<u64>,
    }

    #[derive(Deserialize)]
    struct Recorded {
        meanings: Vec<Meaning>,
    }

    fn meant(status: u16, headers: &HeaderMap, body: &Value) -> ServiceError {
        let body = match body {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            body => body.to_string(),
        };
        let status = StatusCode::from_u16(status).unwrap();
        let now = DateTimeUtc::parse("2026-01-02T03:04:05Z").unwrap();
        refusal(&Answer::of(status, headers.clone(), body.into()), now)
    }

    #[test]
    fn a_wrong_clock_is_no_reason_to_think_that_the_link_is_gone() {
        let at = |time: &str, status: u16| {
            let mut headers = HeaderMap::new();
            headers.insert(DATE, time.parse().unwrap());
            meant(status, &headers, &Value::Null)
        };
        for (time, how) in [
            ("Fri, 02 Jan 2026 02:59:00 GMT", "clock is 5 min ahead"),
            ("Fri, 02 Jan 2026 03:05:06 GMT", "clock is 1 min behind"),
            ("Sat, 03 Jan 2026 03:04:05 GMT", "clock is 1440 min behind"),
        ] {
            let error = at(time, 401);
            assert_eq!((error.kind, error.clock.is_some()), (Kind::Later, true));
            assert!(error.to_string().contains(how), "{error}");
            // Said again to a note with the right time, it is about the link.
            let error = error.in_time();
            assert_eq!((error.kind, error.clock), (Kind::Unknown, None), "{time}");
            // Any other answer means what it says.
            assert_eq!(at(time, 403).kind, Kind::Refused);
        }
        for near in [
            "Fri, 02 Jan 2026 03:03:05 GMT",
            "Fri, 02 Jan 2026 03:05:05 GMT",
            "not a time",
        ] {
            assert_eq!(at(near, 401).kind, Kind::Unknown, "{near}");
        }
    }

    #[test]
    fn a_time_to_come_back_at_is_as_good_as_a_number_of_seconds() {
        let mut headers = HeaderMap::new();
        let mut after = |name, value: &str| {
            headers.insert(name, value.parse().unwrap());
            meant(503, &headers, &Value::Null).after
        };
        let ten = Some(Duration::from_secs(10));
        assert_eq!(after(RETRY_AFTER, "Fri, 02 Jan 2026 03:04:15 GMT"), ten);
        assert_eq!(after(RETRY_AFTER, "Fri, 02 Jan 2026 03:04:00 GMT"), None);
        let most = after(RETRY_AFTER, "Sat, 03 Jan 2026 03:04:15 GMT");
        assert_eq!(most, Some(LONGEST_WAIT));
        // By the clock there, as this one may be wrong.
        after(RETRY_AFTER, "Fri, 02 Jan 2026 05:00:10 GMT");
        assert_eq!(after(DATE, "Fri, 02 Jan 2026 05:00:00 GMT"), ten);
    }

    #[test]
    fn an_error_means_what_it_means_to_upstream() {
        let recorded = include_str!("../tests/upstream/expected/link.json");
        let Recorded { meanings } = serde_json::from_str(recorded).unwrap();
        assert_eq!(meanings.len(), 18);
        for one in meanings {
            let headers = HeaderMap::try_from(&one.headers).unwrap();
            let error = meant(one.status, &headers, &one.body);
            let kind = match one.rejection.as_str() {
                "unauthorized" => Kind::Unknown,
                "forbidden" | "rejected" => Kind::Refused,
                "unavailable" => Kind::Later,
                other => panic!("{other}"),
            };
            let what = format!("{} {}: {error}", one.status, one.body);
            assert_eq!(error.kind, kind, "{what}");
            let after = one.retry_after_millis.map(Duration::from_millis);
            assert_eq!(error.after, after, "{what}");
        }
    }

    #[test]
    fn a_person_reads_what_happened_and_what_helps() {
        let mut headers = HeaderMap::new();
        let full = json!({
            "_tag": "RelayEnvironmentLinkLimitExceededError",
            "code": "environment_link_limit_exceeded",
            "maxTunnels": 3,
            "traceId": "trace-1\u{1b}[31m",
        });
        assert_eq!(
            meant(403, &headers, &full).to_string(),
            "Talia Connect: this account has its 3 machines already. Remove one there, or run \
             `talia connect unlink` on it, then link this one again. Trace ID: trace-131m."
        );
        assert_eq!(
            meant(502, &headers, &json!("a page")).to_string(),
            "Talia Connect answered HTTP 502 and did not say why."
        );
        headers.insert("cf-ray", "9a0-MAD".parse().unwrap());
        assert_eq!(
            meant(502, &headers, &json!("a page")).to_string(),
            "Talia Connect answered HTTP 502 and did not say why. Cloudflare Ray ID: 9a0-MAD."
        );
    }
}
