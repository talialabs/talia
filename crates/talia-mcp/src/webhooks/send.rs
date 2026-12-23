//! One POST to a webhook: signed as Standard Webhooks sign, to an address the
//! guard admits, following no redirect, within [`REQUEST_TIMEOUT`], and what
//! became of it. Nothing the endpoint says is kept, but for the answer to a
//! challenge; nothing here is logged.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use http_body_util::{BodyExt as _, Full};
use hyper::Request;
use hyper::body::Bytes;
use sha2::Sha256;
use talia_prims::{Clock, timeout};
use url::Url;

use super::address::Guard;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A verification reads this much of the answer at most; a delivery reads none.
const MAX_CHALLENGE_RESPONSE: usize = 8_192;

/// Why the endpoint did not take a request, in the words clients are told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Category {
    ConnectionRefused,
    Timeout,
    TlsError,
    Http4xx,
    Http5xx,
    ChallengeFailed,
}

impl Category {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ConnectionRefused => "connection_refused",
            Self::Timeout => "timeout",
            Self::TlsError => "tls_error",
            Self::Http4xx => "http_4xx",
            Self::Http5xx => "http_5xx",
            Self::ChallengeFailed => "challenge_failed",
        }
    }
}

pub(crate) enum Outcome {
    /// With the body, when it was asked for and was not too long.
    Delivered(Option<String>),
    Failed {
        category: Category,
        retryable: bool,
    },
}

fn unreachable(category: Category) -> Outcome {
    Outcome::Failed {
        category,
        retryable: true,
    }
}

/// The `webhook-signature` of one attempt: one entry for each key.
pub(crate) fn signature(keys: &[Vec<u8>], id: &str, timestamp: i64, body: &str) -> String {
    let signed = format!("{id}.{timestamp}.{body}");
    let entries = keys.iter().filter_map(|key| {
        // HMAC takes a key of any length.
        let mut mac = Hmac::<Sha256>::new_from_slice(key).ok()?;
        mac.update(signed.as_bytes());
        Some(format!(
            "v1,{}",
            STANDARD.encode(mac.finalize().into_bytes())
        ))
    });
    entries.collect::<Vec<_>>().join(" ")
}

type Client = talia_net::Client<Full<Bytes>, talia_net::Direct>;

/// What one request carries.
pub(crate) struct Post<'a> {
    pub url: &'a Url,
    /// The `webhook-id`, the same on every attempt.
    pub id: &'a str,
    pub subscription: &'a str,
    pub body: &'a str,
    /// Whether the answer's body matters.
    pub read: bool,
}

pub(crate) struct Sender {
    pub guard: Guard,
    /// Made when first needed.
    client: OnceLock<Client>,
}

impl Sender {
    pub(crate) fn new(guard: Guard) -> Self {
        Self {
            guard,
            client: OnceLock::new(),
        }
    }

    /// It must look names up with the guard: a name may answer differently
    /// from when it was checked.
    fn client(&self) -> &Client {
        self.client.get_or_init(|| {
            // A receiver the operator allows may speak plain HTTP on a machine
            // without certificates.
            let tls = talia_tls::client_config_or_none();
            talia_net::direct_client(tls, self.guard.checked_lookup())
        })
    }

    /// One attempt. `keys` gives what signs it at the time it is made.
    pub(crate) async fn send(
        &self,
        post: Post<'_>,
        keys: impl FnOnce(i64) -> Vec<Vec<u8>>,
        clock: &Arc<dyn Clock>,
    ) -> Outcome {
        if !self.guard.admits(post.url, &**clock).await {
            return unreachable(Category::ConnectionRefused);
        }
        let now = clock.now_millis();
        let timestamp = now.div_euclid(1_000);
        let signed = signature(&keys(now), post.id, timestamp, post.body);
        let request = Request::post(post.url.as_str())
            .header("webhook-id", post.id)
            .header("webhook-timestamp", timestamp)
            .header("webhook-signature", signed)
            .header("x-mcp-subscription-id", post.subscription)
            .header("content-type", "application/json")
            .header("connection", "close")
            .body(Full::new(Bytes::from(post.body.to_owned())));
        let Ok(request) = request else {
            return unreachable(Category::ConnectionRefused);
        };
        let exchanged = timeout(
            &**clock,
            REQUEST_TIMEOUT,
            exchange(self.client(), request, post.read),
        );
        exchanged
            .await
            .unwrap_or_else(|| unreachable(Category::Timeout))
    }
}

async fn exchange(client: &Client, request: Request<Full<Bytes>>, read: bool) -> Outcome {
    let response = match client.request(request).await {
        Ok(response) => response,
        Err(error) => return unreachable(category_of(&error)),
    };
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Outcome::Failed {
            category: if status >= 500 {
                Category::Http5xx
            } else {
                Category::Http4xx
            },
            retryable: status != 410 && status != 413,
        };
    }
    if !read {
        return Outcome::Delivered(None);
    }
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            return unreachable(Category::ConnectionRefused);
        };
        let Ok(data) = frame.into_data() else {
            continue;
        };
        if bytes.len() + data.len() > MAX_CHALLENGE_RESPONSE {
            return Outcome::Delivered(None);
        }
        bytes.extend_from_slice(&data);
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Outcome::Delivered(Some(text.to_owned()))
}

/// A certificate that is not accepted or a handshake the server breaks off is
/// TLS; everything else, a server that speaks no TLS too, is no connection.
fn category_of(error: &(dyn std::error::Error + 'static)) -> Category {
    let mut cause = Some(error);
    while let Some(error) = cause {
        // An I/O error keeps what it wraps out of its chain of sources, and
        // may wrap another.
        let wrapped = error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref);
        if let Some(inner) = wrapped {
            cause = Some(inner);
            continue;
        }
        if let Some(error) = error.downcast_ref::<rustls::Error>() {
            return match error {
                rustls::Error::InvalidCertificate(_)
                | rustls::Error::AlertReceived(_)
                | rustls::Error::PeerIncompatible(_)
                | rustls::Error::NoCertificatesPresented => Category::TlsError,
                _ => Category::ConnectionRefused,
            };
        }
        cause = error.source();
    }
    Category::ConnectionRefused
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    /// What a receiver on this machine answers, `then` closing, is taken for.
    async fn category_from(scheme: &str, then: &'static [u8]) -> Option<Category> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut heard = vec![0; 4096];
            let _heard = socket.read(&mut heard).await.unwrap();
            socket.write_all(then).await.unwrap();
        });
        let lookup = super::super::address::system_lookup();
        let sender = Sender::new(Guard::new(Some("127.0.0.1"), lookup));
        let url = Url::parse(&format!("{scheme}://127.0.0.1:{port}/")).unwrap();
        let post = Post {
            url: &url,
            id: "msg_1",
            subscription: "sub_1",
            body: "{}",
            read: false,
        };
        let clock: Arc<dyn Clock> = Arc::new(ManualClock::default());
        let outcome = sender.send(post, |_| vec![vec![1; 32]], &clock).await;
        server.await.unwrap();
        match outcome {
            Outcome::Delivered(_) => None,
            Outcome::Failed { category, .. } => Some(category),
        }
    }

    /// Past the check before the request, as a name that was public then.
    #[tokio::test]
    async fn the_client_itself_connects_to_no_private_address() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let here: talia_net::Lookup =
            Arc::new(|_| Box::pin(async { Ok(vec!["127.0.0.1".parse().unwrap()]) }));
        let sender = Sender::new(Guard::new(None, here));
        let request = Request::post(format!("http://hooks.example:{port}/"));
        let request = request.body(Full::new(Bytes::from("{}"))).unwrap();
        // One that accepts and closes would end as a refused connection too.
        tokio::select! {
            biased;
            _ = listener.accept() => panic!("it reached this machine"),
            outcome = exchange(sender.client(), request, false) => assert!(matches!(
                outcome,
                Outcome::Failed { category: Category::ConnectionRefused, .. }
            )),
        }
    }

    #[tokio::test]
    async fn a_broken_handshake_is_tls_and_no_tls_at_all_is_no_connection() {
        // A fatal alert: handshake_failure.
        let alert = b"\x15\x03\x03\x00\x02\x02\x28";
        let refused = category_from("https", alert).await;
        assert_eq!(refused, Some(Category::TlsError));
        let plain = b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n";
        let refused = category_from("https", plain).await;
        assert_eq!(refused, Some(Category::ConnectionRefused));
    }
}
