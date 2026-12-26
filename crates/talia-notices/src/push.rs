//! One request to a push service (RFC 8030), and what its answer means.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::Full;
use hyper::body::Bytes;
use hyper::header::{
    AUTHORIZATION, CONTENT_ENCODING, CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER, USER_AGENT,
};
use hyper::{Method, Request, StatusCode};
use talia_prims::{Clock, timeout};

use crate::services::PushAddress;

/// How long the push service keeps a notice for a phone that is off. What it is
/// about is likely over by then.
const KEPT: &str = "14400";
const CONNECTS: Duration = Duration::from_secs(10);
const ANSWERS: Duration = Duration::from_secs(20);

const TTL: HeaderName = HeaderName::from_static("ttl");
const URGENCY: HeaderName = HeaderName::from_static("urgency");
const TOPIC: HeaderName = HeaderName::from_static("topic");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answered {
    Taken,
    /// The address is dead.
    Gone,
    /// The signature was not taken.
    Unsigned,
    /// It will never take this one.
    Refused,
    /// It may later, and not before the time it said.
    Away(Option<Duration>),
}

pub(crate) struct Pushes {
    client: talia_net::Client<Full<Bytes>>,
    clock: Arc<dyn Clock>,
}

/// What goes to one address.
pub(crate) struct Push<'a> {
    pub to: &'a PushAddress,
    pub key: &'a str,
    pub token: &'a str,
    /// A newer one with the same takes the place of one that still waits.
    pub topic: Option<&'a str>,
    pub body: Vec<u8>,
}

fn meaning(status: StatusCode, after: Option<Duration>) -> Answered {
    match status.as_u16() {
        200..=299 => Answered::Taken,
        404 | 410 => Answered::Gone,
        401 | 403 => Answered::Unsigned,
        408 | 429 | 500..=599 => Answered::Away(after),
        // Also a way to somewhere else, which is not taken.
        _ => Answered::Refused,
    }
}

impl Push<'_> {
    fn request(self) -> Option<Request<Full<Bytes>>> {
        let signed = format!("vapid t={}, k={}", self.token, self.key);
        let mut signed = HeaderValue::try_from(signed).ok()?;
        // So that no log shows it.
        signed.set_sensitive(true);
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(self.to.as_str())
            .header(AUTHORIZATION, signed)
            .header(CONTENT_ENCODING, "aes128gcm")
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(USER_AGENT, "talia")
            .header(TTL, KEPT)
            .header(URGENCY, "high");
        if let Some(topic) = self.topic {
            request = request.header(TOPIC, topic);
        }
        request.body(Full::new(self.body.into())).ok()
    }
}

impl Pushes {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Result<Self, talia_tls::NoRoots> {
        let connector = talia_net::connector_within(talia_tls::client_config()?, CONNECTS);
        Ok(Self {
            client: talia_net::client(connector),
            clock,
        })
    }

    /// No redirect is followed. The log names the push service, never the
    /// address.
    pub(crate) async fn send(&self, push: Push<'_>) -> Answered {
        let origin = push.to.origin().to_owned();
        let Some(request) = push.request() else {
            tracing::warn!(origin, "a notice could not be made into a request");
            return Answered::Refused;
        };
        let answer = timeout(self.clock.as_ref(), ANSWERS, self.client.request(request)).await;
        let answer = match answer {
            Some(Ok(answer)) => answer,
            Some(Err(error)) => {
                let is_connect = error.is_connect();
                tracing::debug!(origin, is_connect, "a push service could not be reached");
                return Answered::Away(None);
            }
            None => {
                tracing::debug!(origin, "a push service did not answer in time");
                return Answered::Away(None);
            }
        };
        let status = answer.status();
        let after = answer.headers().get(RETRY_AFTER);
        let after = after.and_then(|it| it.to_str().ok()?.trim().parse().ok());
        let answered = meaning(status, after.map(Duration::from_secs));
        if answered != Answered::Taken {
            tracing::debug!(origin, %status, "a push service did not take a notice");
        }
        answered
    }
}
