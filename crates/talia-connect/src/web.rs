//! Requests to the account service and to the sign-in: one address at a time, no
//! redirects, and answers of a limited size in a limited time.

use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue, USER_AGENT};
use hyper::{HeaderMap, Method, Request, Response, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use talia_prims::{Clock, DateTimeUtc, timeout};

const JSON: &str = "application/json";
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
    /// Something else is in its place: a proxy, or a network that wants a sign-in first.
    #[error("it could not be reached ({0})")]
    Stranger(String),
    #[error("it could not be reached (its name does not exist)")]
    NoSuchName,
    #[error("it could not be reached (its name could not be looked up)")]
    NoLookup,
    #[error("it did not answer in time")]
    Late,
    #[error("this machine has no network")]
    NoNetwork,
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

/// What the resolver said, if `error` is from there. There is no kind for it, and
/// the words are Rust's and those of the C library.
fn unresolved(error: &std::io::Error) -> Option<NoAnswer> {
    // systemd-resolved can say "busy" of a name that does not exist.
    if error.kind() == ErrorKind::ResourceBusy {
        return Some(NoAnswer::NoSuchName);
    }
    let said = error.to_string();
    if !said.contains("failed to lookup address information") {
        return None;
    }
    let none = ["not known", "No address associated"];
    let is_none = none.iter().any(|words| said.contains(words));
    Some(if is_none {
        NoAnswer::NoSuchName
    } else {
        NoAnswer::NoLookup
    })
}

fn unreachable(error: &talia_net::RequestError) -> NoAnswer {
    if matches!(error, talia_net::RequestError::ProxyAuthentication) {
        return NoAnswer::Stranger(error.to_string());
    }
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(one) = cause {
        if let Some(io) = one.downcast_ref::<std::io::Error>() {
            if io.kind() == ErrorKind::NetworkUnreachable {
                return NoAnswer::NoNetwork;
            }
            if let Some(unresolved) = unresolved(io) {
                return unresolved;
            }
            // Its certificate, or what it speaks, is not that of who was asked: how `rustls` says it.
            if io.kind() == ErrorKind::InvalidData {
                return NoAnswer::Stranger(io.to_string());
            }
        }
        if one
            .downcast_ref::<hyper::Error>()
            .is_some_and(hyper::Error::is_parse)
        {
            return NoAnswer::Stranger(one.to_string());
        }
        cause = one.source();
    }
    NoAnswer::Unreachable(error.to_string())
}

#[derive(Clone)]
pub(crate) struct Web {
    client: talia_net::Client<Full<Bytes>>,
    clock: Arc<dyn Clock>,
}

impl Web {
    pub(crate) fn new(clock: Arc<dyn Clock>) -> Result<Self, NoAnswer> {
        let trusted = talia_tls::client_config().map_err(|_| NoAnswer::NoCertificates)?;
        let client = talia_net::client(talia_net::connector(trusted));
        Ok(Self::with(client, clock))
    }

    pub(crate) fn with(client: talia_net::Client<Full<Bytes>>, clock: Arc<dyn Clock>) -> Self {
        Self { client, clock }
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
        let answer = self.send(method, address, JSON, bearer, sent);
        self.whole(answer, patience).await
    }

    /// Asks for an answer of another kind than JSON.
    pub(crate) async fn get_as(
        &self,
        kind: &'static str,
        address: &str,
        patience: Duration,
    ) -> Result<Answer, NoAnswer> {
        let answer = self.send(Method::GET, address, kind, None, Sent::Nothing);
        self.whole(answer, patience).await
    }

    /// Asks for JSON, and has the answer as soon as it begins.
    pub(crate) async fn begin(
        &self,
        address: &str,
        patience: Duration,
    ) -> Result<Response<Incoming>, NoAnswer> {
        let answer = self.send(Method::GET, address, JSON, None, Sent::Nothing);
        let answer = timeout(self.clock.as_ref(), patience, answer).await;
        answer.unwrap_or(Err(NoAnswer::Late))
    }

    async fn whole(
        &self,
        answer: impl Future<Output = Result<Response<Incoming>, NoAnswer>>,
        patience: Duration,
    ) -> Result<Answer, NoAnswer> {
        let whole = async {
            let (parts, body) = answer.await?.into_parts();
            Ok(Answer {
                status: parts.status,
                headers: parts.headers,
                body: read(body).await?,
            })
        };
        let answered = timeout(self.clock.as_ref(), patience, whole).await;
        answered.unwrap_or(Err(NoAnswer::Late))
    }

    /// The one place where a request is made. `http`'s builder keeps its first
    /// error whatever it is given afterwards, so all that a request needs comes
    /// here at once, its address too.
    async fn send(
        &self,
        method: Method,
        address: &str,
        accept: &'static str,
        bearer: Option<&str>,
        sent: Sent<'_>,
    ) -> Result<Response<Incoming>, NoAnswer> {
        let (kind, body) = match sent {
            Sent::Nothing => (None, Bytes::new()),
            Sent::Json(body) => (Some(JSON), body.into()),
            Sent::Form(fields) => {
                let mut form = url::form_urlencoded::Serializer::new(String::new());
                let form = form.extend_pairs(fields).finish();
                (Some("application/x-www-form-urlencoded"), form.into())
            }
        };
        let mut request = Request::builder()
            .method(method)
            .uri(address)
            .header(ACCEPT, accept)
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
        let answer = self.client.request(request).await;
        answer.map_err(|error| unreachable(&error))
    }
}

/// The body of an answer.
pub(crate) async fn read(body: Incoming) -> Result<Bytes, NoAnswer> {
    let body = Limited::new(body, LARGEST_ANSWER).collect().await;
    let body = body.map_err(|error| NoAnswer::Unreachable(error.to_string()))?;
    Ok(body.to_bytes())
}

#[cfg(test)]
mod tests {
    use std::net::ToSocketAddrs as _;

    use talia_tls::Extra;

    use super::*;

    /// What a request to a name says when the resolver gives `error`.
    async fn said(error: fn() -> std::io::Error) -> NoAnswer {
        let lookup: talia_net::Lookup = Arc::new(move |_| Box::pin(async move { Err(error()) }));
        let tls = talia_tls::trusting(Vec::new(), Extra::default());
        let client = talia_net::direct_client::<Full<Bytes>>(tls, lookup);
        let request = Request::get("https://prod-0123456789.connect.example/");
        let request = request.body(Full::default()).unwrap();
        unreachable(&client.request(request).await.unwrap_err())
    }

    #[tokio::test]
    async fn a_name_that_does_not_exist_is_told_from_one_that_cannot_be_looked_up() {
        // The C library's own answer. The name is too long for it to ask anybody.
        let none = said(|| {
            let long = "a".repeat(64) + ".example";
            (long.as_str(), 443).to_socket_addrs().unwrap_err()
        });
        assert!(matches!(none.await, NoAnswer::NoSuchName));
        let busy = said(|| ErrorKind::ResourceBusy.into());
        assert!(matches!(busy.await, NoAnswer::NoSuchName));
        let words = "failed to lookup address information: Temporary failure in name resolution";
        let away = std::io::Error::other(words);
        assert!(matches!(unresolved(&away), Some(NoAnswer::NoLookup)));
        let refused = said(|| ErrorKind::ConnectionRefused.into());
        assert!(matches!(refused.await, NoAnswer::Unreachable(_)));
        // What a connection says whose certificate is another's.
        let stranger =
            said(|| std::io::Error::new(ErrorKind::InvalidData, "invalid peer certificate"));
        assert!(matches!(stranger.await, NoAnswer::Stranger(_)));
    }
}
