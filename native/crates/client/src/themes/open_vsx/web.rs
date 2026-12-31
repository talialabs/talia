//! The requests to Open VSX. A request says only that talia asks; the answer is read as far as it
//! may be long. An address the registry gives has to be its own; where that one leads, another
//! `https` host may serve it, as a browser follows it.

use std::time::Duration;

use http_body_util::{BodyExt, Empty};
use hyper::body::{Body, Bytes};
use hyper::{Method, Request, header};
use hyper_util::rt::TokioIo;
use url::Url;

use crate::proxy;
use crate::transport::{self, Trust};

const MOST_HOPS: usize = 5;
/// For a connection with the head of its answer, and then for every piece of it.
const PATIENCE: Duration = Duration::from_secs(30);

pub struct Answer {
    /// A status of success.
    pub ok: bool,
    /// What the answer says its length is.
    pub length: Option<u64>,
    pub body: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The registry was not reached.
    Unreachable,
    /// The proxy of this computer does not lead there.
    Proxy,
    TooLarge,
}

/// Who answers: the registry, or a test.
pub trait Web {
    /// A `GET` of `url`, or with `head` only what it says of itself. No more than `most` bytes.
    fn ask(&self, url: Url, head: bool, most: u64)
    -> impl Future<Output = Result<Answer, Trouble>>;
}

/// The registry on the net.
pub struct Net {
    trust: Trust,
}

impl Default for Net {
    fn default() -> Self {
        Self {
            // Nothing in the environment names other certificates for it.
            trust: Trust::of_the_system(),
        }
    }
}

/// The first address is the registry's own; after it, any `https` host the registry leads to.
fn allowed(url: &Url, first: bool) -> bool {
    (!first || url.host_str() == Some("open-vsx.org"))
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
}

/// All that is said to a host: nothing of the device, the session or a server.
fn request(url: &Url, head: bool) -> Result<Request<Empty<Bytes>>, hyper::http::Error> {
    Request::builder()
        .method(if head { Method::HEAD } else { Method::GET })
        .uri(&url[url::Position::BeforePath..url::Position::AfterQuery])
        .header(header::HOST, url.authority())
        .header(header::USER_AGENT, "talia")
        .header(header::ACCEPT, "*/*")
        .body(Empty::new())
}

fn unreachable<E>(_: E) -> Trouble {
    Trouble::Unreachable
}

impl Web for Net {
    async fn ask(&self, mut url: Url, head: bool, most: u64) -> Result<Answer, Trouble> {
        for hop in 0..=MOST_HOPS {
            if !allowed(&url, hop == 0) {
                return Err(Trouble::Unreachable);
            }
            let asked = async {
                let socket = transport::open(&url, &self.trust).await;
                let socket = socket.map_err(|error| match proxy::Fault::of(&error) {
                    Some(_) => Trouble::Proxy,
                    None => Trouble::Unreachable,
                })?;
                let made = hyper::client::conn::http1::handshake(TokioIo::new(socket)).await;
                let (mut sender, connection) = made.map_err(unreachable)?;
                tokio::spawn(connection);
                let request = request(&url, head).map_err(unreachable)?;
                sender.send_request(request).await.map_err(unreachable)
            };
            let answer = tokio::time::timeout(PATIENCE, asked).await;
            let mut answer = answer.map_err(|_| match self.trust.gave_up(&url) {
                Some(_) => Trouble::Proxy,
                None => Trouble::Unreachable,
            })??;
            if answer.status().is_redirection() {
                let to = answer.headers().get(header::LOCATION);
                let to = to.and_then(|to| to.to_str().ok());
                url = to
                    .and_then(|to| url.join(to).ok())
                    .ok_or(Trouble::Unreachable)?;
                continue;
            }
            let length = answer.headers().get(header::CONTENT_LENGTH);
            let length = length.and_then(|one| one.to_str().ok()?.parse::<u64>().ok());
            let ok = answer.status().is_success();
            let mut body = Vec::new();
            if ok && !head {
                if answer.body().size_hint().lower() > most {
                    return Err(Trouble::TooLarge);
                }
                loop {
                    let piece = tokio::time::timeout(PATIENCE, answer.frame()).await;
                    let Some(piece) = piece.map_err(unreachable)? else {
                        break;
                    };
                    let piece = piece.map_err(unreachable)?;
                    let Some(bytes) = piece.data_ref() else {
                        continue;
                    };
                    if (body.len() + bytes.len()) as u64 > most {
                        return Err(Trouble::TooLarge);
                    }
                    body.extend_from_slice(bytes);
                }
            }
            return Ok(Answer { ok, length, body });
        }
        Err(Trouble::Unreachable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(address: &str) -> Url {
        Url::parse(address).expect("an address")
    }

    #[test]
    fn a_request_says_only_that_talia_asks() {
        for head in [false, true] {
            let request = request(&at("https://open-vsx.org/api/-/search?query=night#x"), head);
            let request = request.expect("a request");
            assert_eq!(request.uri(), "/api/-/search?query=night");
            let mut said: Vec<_> = { request.headers().iter() }
                .map(|(name, value)| (name.as_str(), value.to_str().expect("text")))
                .collect();
            said.sort_unstable();
            let all = [
                ("accept", "*/*"),
                ("host", "open-vsx.org"),
                ("user-agent", "talia"),
            ];
            assert_eq!(said, all);
        }
    }

    #[test]
    fn it_starts_at_the_registry_and_follows_it_over_https_alone() {
        let first = |address: &str| allowed(&at(address), true);
        let later = |address: &str| allowed(&at(address), false);
        assert!(first("https://open-vsx.org/api"));
        for address in [
            "http://open-vsx.org/api",
            "https://open-vsx.org:8443/api",
            "https://name:word@open-vsx.org/api",
            "https://open-vsx.org.example.com/api",
            "https://example.com/api",
        ] {
            assert!(!first(address), "{address}");
        }
        assert!(later("https://files.example.com/a.vsix"));
        for address in [
            "http://files.example.com/a.vsix",
            "https://a:b@files.example.com/a",
        ] {
            assert!(!later(address), "{address}");
        }
    }
}
