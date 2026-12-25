//! Requests to the account service and to the sign-in: one address at a time, no
//! redirects, and answers of a limited size in a limited time.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue, USER_AGENT};
use hyper::{HeaderMap, Method, Request, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use talia_prims::{Clock, DateTimeUtc, timeout};

const LARGEST_ANSWER: usize = 1024 * 1024;

/// There was no answer. Says nothing of what was sent.
#[derive(Clone, Debug, thiserror::Error)]
pub enum NoAnswer {
    #[error("this machine has no TLS certificates")]
    NoCertificates,
    #[error("the request could not be made")]
    Request,
    #[error("it could not be reached ({0})")]
    Unreachable(String),
    #[error("it did not answer in time")]
    Late,
}

pub(crate) enum Sent<'a> {
    Nothing,
    Json(Vec<u8>),
    Form(&'a [(&'a str, &'a str)]),
}

impl Sent<'_> {
    pub(crate) fn json(value: &impl Serialize) -> Result<Self, NoAnswer> {
        let body = talia_json::to_vec(value);
        body.map(Self::Json).map_err(|_| NoAnswer::Request)
    }
}

pub(crate) struct Answer {
    pub status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Answer {
    #[cfg(test)]
    pub(crate) fn of(status: StatusCode, headers: HeaderMap, body: Bytes) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }

    pub(crate) fn header(&self, name: HeaderName) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    pub(crate) fn json<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }
}

#[derive(Clone)]
pub(crate) struct Web {
    client: talia_net::Client<Full<Bytes>>,
    clock: Arc<dyn Clock>,
}

impl Web {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Result<Self, NoAnswer> {
        let trusted = talia_tls::client_config().map_err(|_| NoAnswer::NoCertificates)?;
        Ok(Self {
            client: talia_net::client(talia_net::connector(trusted)),
            clock,
        })
    }

    pub(crate) fn now(&self) -> DateTimeUtc {
        DateTimeUtc::now(self.clock.as_ref())
    }

    pub(crate) async fn ask(
        &self,
        method: Method,
        address: &str,
        bearer: Option<&str>,
        sent: Sent<'_>,
        patience: Duration,
    ) -> Result<Answer, NoAnswer> {
        let (kind, body) = match sent {
            Sent::Nothing => (None, Bytes::new()),
            Sent::Json(body) => (Some("application/json"), body.into()),
            Sent::Form(fields) => {
                let mut form = url::form_urlencoded::Serializer::new(String::new());
                let form = form.extend_pairs(fields).finish();
                (Some("application/x-www-form-urlencoded"), form.into())
            }
        };
        let mut request = Request::builder()
            .method(method)
            .uri(address)
            .header(ACCEPT, "application/json")
            .header(USER_AGENT, "talia");
        if let Some(kind) = kind {
            request = request.header(CONTENT_TYPE, kind);
        }
        if let Some(bearer) = bearer {
            let bearer = HeaderValue::try_from(format!("Bearer {bearer}"));
            let mut bearer = bearer.map_err(|_| NoAnswer::Request)?;
            // So that no log shows it.
            bearer.set_sensitive(true);
            request = request.header(AUTHORIZATION, bearer);
        }
        let request = request.body(Full::new(body));
        let request = request.map_err(|_| NoAnswer::Request)?;
        let exchange = async {
            let answer = self.client.request(request).await;
            let answer = answer.map_err(|error| NoAnswer::Unreachable(error.to_string()))?;
            let (parts, body) = answer.into_parts();
            let body = Limited::new(body, LARGEST_ANSWER).collect().await;
            let body = body.map_err(|error| NoAnswer::Unreachable(error.to_string()))?;
            Ok(Answer {
                status: parts.status,
                headers: parts.headers,
                body: body.to_bytes(),
            })
        };
        let answered = timeout(self.clock.as_ref(), patience, exchange).await;
        answered.unwrap_or(Err(NoAnswer::Late))
    }
}
