//! Where the browser comes back to after a ChatGPT sign-in on this machine: a
//! port of the loopback address, open only for one attempt.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::HeaderValue;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use talia_prims::Clock;
use talia_prims::clock::timeout;
use talia_prims::js;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio_util::sync::{CancellationToken, DropGuard};
use url::Url;

use super::is_client_id;

pub const PATH: &str = "/auth/callback";
/// For the browser to read the page.
const PAGE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONNECTIONS: usize = 32;
/// For a connection to ask for something, so that silent ones do not keep the
/// browser out.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Between two tries when no connection can be taken, such as without a free
/// file descriptor.
const ACCEPT_PAUSE: Duration = Duration::from_millis(100);

/// `codexCallbackUrl`: the address the browser was sent back to, if it answers
/// this sign-in: the redirect's own address, its one state, and one code or one
/// error.
pub fn answer_to(value: &str, redirect: &str, state: &str) -> Option<Url> {
    if value.encode_utf16().count() > 16_384 {
        return None;
    }
    let expected = Url::parse(redirect).ok()?;
    let pasted = js::trim(value);
    let has_scheme = pasted.split_once("://").is_some_and(|(scheme, _)| {
        let mut letters = scheme.chars();
        letters.next().is_some_and(|c| c.is_ascii_alphabetic())
            && letters.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let url = if has_scheme {
        Url::parse(pasted)
    } else {
        // An address bar can hide it.
        Url::parse(&format!("{}://{pasted}", expected.scheme()))
    };
    let url = url.ok()?;
    let all = |name: &str| -> Vec<String> {
        let pairs = url.query_pairs().filter(|(key, _)| key == name);
        pairs.map(|(_, value)| value.into_owned()).collect()
    };
    let (states, codes, errors, clients) =
        (all("state"), all("code"), all("error"), all("client_id"));
    let one = |some: &[String], none: &[String]| {
        matches!(some, [only] if !only.is_empty()) && none.is_empty()
    };
    let ours = url.origin() == expected.origin()
        && url.path() == expected.path()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none_or(str::is_empty)
        && matches!(states.as_slice(), [only] if only == state)
        && (one(&codes, &errors) || one(&errors, &codes))
        && clients.len() <= 1
        && clients.iter().all(|id| is_client_id(id));
    ours.then_some(url)
}

/// Where a browser came back to. It waits for a page.
pub struct Returned {
    pub url: Url,
    page: oneshot::Sender<Page>,
    /// Ends when the browser has the page.
    read: CancellationToken,
}

pub struct Page {
    pub html: String,
    /// Of the one script that may run in it.
    pub nonce: String,
}

impl Returned {
    /// Shows the page and waits until the browser has it.
    pub async fn show(self, clock: &dyn Clock, page: Page) {
        if self.page.send(page).is_ok() {
            let _ = timeout(clock, PAGE_TIMEOUT, self.read.cancelled()).await;
        }
    }
}

/// The open port. It closes, with all its connections, when this is dropped.
pub struct Listener {
    pub port: u16,
    returned: mpsc::Receiver<Returned>,
    _open: DropGuard,
}

impl Listener {
    /// `used` says that the answer has been given, here or by hand.
    pub async fn open(
        state: String,
        used: Arc<AtomicBool>,
        clock: Arc<dyn Clock>,
    ) -> std::io::Result<Self> {
        let socket = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = socket.local_addr()?.port();
        let (sender, returned) = mpsc::channel(1);
        let asked = Arc::new(Asked {
            state,
            used,
            returned: sender,
        });
        let open = CancellationToken::new();
        let closed = open.clone();
        tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                let accepted = tokio::select! {
                    accepted = socket.accept() => accepted,
                    () = closed.cancelled() => return,
                };
                while connections.try_join_next().is_some() {}
                let Ok((connection, _)) = accepted else {
                    tokio::select! {
                        () = clock.sleep(ACCEPT_PAUSE) => continue,
                        () = closed.cancelled() => return,
                    }
                };
                if connections.len() < MAX_CONNECTIONS {
                    let (asked, clock) = (Arc::clone(&asked), Arc::clone(&clock));
                    connections.spawn(serve(connection, asked, clock));
                }
            }
        });
        Ok(Self {
            port,
            returned,
            _open: open.drop_guard(),
        })
    }

    /// Waits until the browser comes back.
    pub async fn returned(&mut self) -> Returned {
        match self.returned.recv().await {
            Some(returned) => returned,
            None => std::future::pending().await,
        }
    }
}

struct Asked {
    state: String,
    used: Arc<AtomicBool>,
    returned: mpsc::Sender<Returned>,
}

async fn serve(connection: TcpStream, asked: Arc<Asked>, clock: Arc<dyn Clock>) {
    let read = CancellationToken::new();
    let _over = read.clone().drop_guard();
    let requested = CancellationToken::new();
    let has_request = requested.clone();
    let service = service_fn(move |request| {
        requested.cancel();
        let (asked, read) = (Arc::clone(&asked), read.clone());
        async move { Ok::<_, Infallible>(asked.answer(&request, read).await) }
    });
    let connection = hyper::server::conn::http1::Builder::new()
        .keep_alive(false)
        .serve_connection(TokioIo::new(connection), service);
    let is_silent = async {
        clock.sleep(REQUEST_TIMEOUT).await;
        if has_request.is_cancelled() {
            std::future::pending::<()>().await;
        }
    };
    tokio::select! {
        _ = connection => {}
        () = is_silent => {}
    }
}

fn plain(status: StatusCode, text: &'static str) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::from(text));
    *response.status_mut() = status;
    response
}

impl Asked {
    async fn answer(
        &self,
        request: &Request<Incoming>,
        read: CancellationToken,
    ) -> Response<Full<Bytes>> {
        if request.method() != Method::GET || request.uri().path() != PATH {
            return plain(StatusCode::NOT_FOUND, "");
        }
        let over = || plain(StatusCode::GONE, "Sign-in is no longer active.");
        if self.used.load(Ordering::SeqCst) {
            return over();
        }
        let base = format!("http://127.0.0.1{PATH}");
        let came = format!("{base}?{}", request.uri().query().unwrap_or_default());
        // A stray request does not end the sign-in: the real one may still come.
        let Some(url) = answer_to(&came, &base, &self.state) else {
            let text = "This response does not belong to the active sign-in.";
            return plain(StatusCode::BAD_REQUEST, text);
        };
        if self.used.swap(true, Ordering::SeqCst) {
            return over();
        }
        let (page, shown) = oneshot::channel();
        let returned = Returned { url, page, read };
        if self.returned.send(returned).await.is_err() {
            return over();
        }
        // It ends without one when the sign-in is given up.
        let Ok(Page { html, nonce }) = shown.await else {
            return over();
        };
        let policy = format!(
            "default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-{nonce}'; base-uri 'none'; frame-ancestors 'none'"
        );
        let mut response = Response::new(Full::from(html));
        let headers = response.headers_mut();
        for (name, value) in [
            ("content-type", "text/html; charset=utf-8"),
            ("cache-control", "no-store"),
            ("referrer-policy", "no-referrer"),
            ("content-security-policy", &policy),
            ("x-content-type-options", "nosniff"),
        ] {
            if let Ok(value) = HeaderValue::from_str(value) {
                headers.insert(name, value);
            }
        }
        response
    }
}
