//! One request to the account service, to the sign-in behind it, or to a machine that has given no
//! session yet. Nobody is followed elsewhere, and an error never says what was sent.

use std::time::Duration;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request};
use url::Url;
use url::form_urlencoded::Serializer;

use super::refusal::{Kind, Refusal};
use crate::failure::Stop;
use crate::http::{HttpError, PROTOCOL, send_one};
use crate::transport::Trust;

/// As upstream's `MANAGED_RELAY_REQUEST_TIMEOUT_MS`. In an outage of the account service a machine needs
/// seven seconds of it to be sure (`FIRST` and `SECOND` in `crates/talia-connect/src/outage.rs`).
pub(super) const PATIENCE: Duration = Duration::from_secs(10);
const LARGEST_ANSWER: usize = 1024 * 1024;

/// What says who asks.
pub(super) enum By<'a> {
    Nobody,
    /// The account's own token, and a proof of this device's key where there is one. A service that
    /// asks no such proof there does not look at it.
    Account {
        token: &'a str,
        proof: Option<&'a str>,
    },
    /// This device's key; with a token that is bound to it, once there is one.
    Key {
        proof: &'a str,
        token: Option<&'a str>,
    },
}

pub(super) enum Sent<'a> {
    Nothing,
    Form(&'a [(&'a str, &'a str)]),
    Json(&'a serde_json::Value),
}

pub(super) struct Answer {
    pub(super) status: u16,
    pub(super) body: Bytes,
}

impl Answer {
    pub(super) fn is_yes(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub(super) fn json<T: serde::de::DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }
}

pub(super) enum NoAnswer {
    /// Why, as the system says it.
    Unreachable(String),
    Silent,
    /// The proxy of this computer, in its own words.
    Proxy(String),
}

impl NoAnswer {
    /// Of the service or the sign-in behind it.
    pub(super) fn of_service(self) -> Refusal {
        match self {
            Self::Unreachable(_) => Refusal::unreachable(),
            Self::Silent => Refusal::silent(),
            Self::Proxy(why) => Refusal::by_a_proxy(why).out(),
        }
    }

    /// `told`: it was asked at an address that it told itself. Talia Connect has no part in that,
    /// and may well be what the connection goes over right then.
    pub(super) fn of_machine(self, told: bool) -> Refusal {
        match self {
            Self::Unreachable(why) if told => Refusal::new(
                Kind::Later,
                format!("This address of the machine cannot be reached from here: {why}."),
            )
            .at(Stop::UNREACHABLE),
            Self::Silent if told => Refusal::new(
                Kind::Later,
                "The machine did not answer at this address in time.",
            )
            .at(Stop::UNREACHABLE),
            Self::Unreachable(why) => {
                Refusal::machine_away(&format!("The machine cannot be reached: {why}."))
            }
            Self::Silent => Refusal::machine_away("The machine did not answer in time."),
            Self::Proxy(why) => Refusal::by_a_proxy(why),
        }
    }
}

fn secret(value: &str) -> Result<HeaderValue, NoAnswer> {
    let value = HeaderValue::from_str(value);
    let mut value = value.map_err(|_| NoAnswer::Unreachable("it cannot be signed".to_owned()))?;
    value.set_sensitive(true);
    Ok(value)
}

pub(super) async fn ask(
    trust: &Trust,
    method: Method,
    address: &str,
    by: By<'_>,
    sent: Sent<'_>,
) -> Result<Answer, NoAnswer> {
    let failed = |error: &dyn std::fmt::Display| NoAnswer::Unreachable(error.to_string());
    let url = Url::parse(address).map_err(|error| failed(&error))?;
    let (kind, body) = match sent {
        Sent::Nothing => (None, String::new()),
        Sent::Form(fields) => (
            Some("application/x-www-form-urlencoded"),
            Serializer::new(String::new()).extend_pairs(fields).finish(),
        ),
        Sent::Json(value) => (Some("application/json"), talia_json::stringify(value)),
    };
    let mut request = Request::builder()
        .method(method)
        .uri(url.path())
        .header(header::HOST, url.authority())
        .header(header::USER_AGENT, crate::rpc::AGENT)
        .header(header::ACCEPT, "application/json")
        .header("x-t3-orchestration-protocol", PROTOCOL)
        .header(header::CONTENT_LENGTH, body.len())
        .body(Full::new(Bytes::from(body)))
        .map_err(|error| failed(&error))?;
    let headers = request.headers_mut();
    if let Some(kind) = kind {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    }
    match by {
        By::Nobody => {}
        By::Account { token, proof } => {
            if let Some(proof) = proof {
                headers.insert("dpop", secret(proof)?);
            }
            headers.insert(header::AUTHORIZATION, secret(&format!("Bearer {token}"))?);
        }
        By::Key { proof, token } => {
            headers.insert("dpop", secret(proof)?);
            if let Some(token) = token {
                headers.insert(header::AUTHORIZATION, secret(&format!("DPoP {token}"))?);
            }
        }
    }
    let origin = url.origin().ascii_serialization();
    let answer = send_one(PATIENCE, &origin, &url, trust, request, LARGEST_ANSWER).await;
    match answer {
        Ok((status, body)) => Ok(Answer {
            status: status.as_u16(),
            body,
        }),
        Err(HttpError::Silent) => Err(NoAnswer::Silent),
        Err(HttpError::Proxy(why)) => Err(NoAnswer::Proxy(why)),
        Err(HttpError::Unreachable(_, why)) => Err(NoAnswer::Unreachable(why)),
        Err(error) => Err(failed(&error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::failure::{Cause, Failure};
    use crate::proxy::Proxies;

    /// The third is still asked when the time is over.
    #[tokio::test(start_paused = true)]
    async fn silent_proxies_are_no_outage_of_the_service() {
        let trust = Proxies::of_silent_ones(3);
        trust.lead("service.example.com", &[([192, 0, 2, 7], 443).into()]);
        let began = tokio::time::Instant::now();
        let address = "https://service.example.com/v1/machines";
        let asked = ask(&trust, Method::GET, address, By::Nobody, Sent::Nothing).await;
        assert!(began.elapsed() >= PATIENCE);
        let refusal = asked.err().expect("nobody answers").of_service();
        assert!(refusal.words.contains("proxy"), "{}", refusal.words);
        let failure = Failure::from(refusal);
        assert_eq!(failure.stop.cause, Some(Cause::Proxy));
    }
}
