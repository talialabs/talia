//! Who is given the session.
//!
//! The token may only go to the server it came from. An address alone does not say that: a laptop
//! on another network can find something else at the same address. So there is one place that
//! hands the session out, [`Keys::session`], and it does so only
//!
//! - while the client's own connection, which was opened after the check, is up, and
//! - after the address has said once more which server it is. A connection that is gone is not
//!   noticed at once; the answer to this question carries nothing of the session.
//!
//! The other use of the token is the client's own connection (`client::connect`), which asks the
//! same question first. Pairing sends the code of the link, never a token.

use std::sync::Arc;
use std::time::Duration;

use hyper::header::{self, HeaderMap};
use hyper::http::request::Builder;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Error as SocketError;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use crate::client::NOT_CONNECTED;
use crate::http::{self, PROTOCOL};
use crate::rpc::socket_url;
use crate::store::Session;
use crate::transport::{self, Trust};
use crate::wire::Capabilities;

/// Said when something else answers at the saved address.
pub(crate) const OTHER_SERVER: &str = "Another server answers at this address now.";

/// The client's side: it holds the session and says when the connection is up.
pub(crate) struct Gate {
    keys: Keys,
    up: watch::Sender<bool>,
}

impl Gate {
    pub(crate) fn new(session: Session, trust: Trust) -> Self {
        let (up, seen) = watch::channel(false);
        let keys = Keys {
            session: Arc::new(session),
            trust,
            up: seen,
        };
        Self { keys, up }
    }

    /// The connection to the checked server is open, or is not.
    pub(crate) fn set(&self, up: bool) {
        self.up.send_replace(up);
    }

    /// For what runs beside the client's connection.
    pub(crate) fn keys(&self) -> Keys {
        self.keys.clone()
    }

    /// The worker's own connection, which is what checks the server. The future borrows nothing.
    pub(crate) fn connect(
        &self,
    ) -> impl Future<Output = Result<(Socket, Capabilities), Unopened>> + use<> {
        let Keys { session, trust, .. } = self.keys();
        async move { open(&session, &trust).await }
    }
}

async fn open(session: &Session, trust: &Trust) -> Result<(Socket, Capabilities), Unopened> {
    let environment = http::environment_trusting(&session.origin, trust).await;
    let environment = environment.map_err(|error| Unopened::Failed(error.to_string()))?;
    // Before the token is sent anywhere. Everything beside this connection asks `Keys::session`.
    if environment.environment_id != session.environment_id {
        return Err(Unopened::OtherServer);
    }
    if environment.orchestration_protocol_version != Some(PROTOCOL) {
        return Err(Unopened::OtherVersion);
    }
    let failed = |error: &dyn std::fmt::Display| Unopened::Failed(error.to_string());
    let mut request = socket_url(&session.origin)
        .into_client_request()
        .map_err(|error| failed(&error))?;
    let bearer = format!("Bearer {}", session.token)
        .parse()
        .map_err(|error| failed(&error))?;
    request.headers_mut().insert("authorization", bearer);
    let url = url::Url::parse(&session.origin).map_err(|error| failed(&error))?;
    let opened = async {
        let stream = transport::open(&url, trust)
            .await
            .map_err(SocketError::Io)?;
        tokio_tungstenite::client_async(request, stream).await
    };
    let opened = tokio::time::timeout(SOCKET_OPEN_TIMEOUT, opened).await;
    match opened {
        Ok(Ok((socket, _))) => Ok((socket, environment.capabilities)),
        Ok(Err(SocketError::Http(answer))) if matches!(answer.status().as_u16(), 401 | 403) => {
            Err(Unopened::SignIn)
        }
        // Without the library's "IO error:" before what `transport` says.
        Ok(Err(SocketError::Io(error))) => Err(failed(&error)),
        Ok(Err(error)) => Err(failed(&error)),
        Err(_) => Err(Unopened::Failed("The server did not answer.".to_owned())),
    }
}

pub(crate) type Socket = tokio_tungstenite::WebSocketStream<Box<dyn transport::Stream>>;

pub(crate) enum Unopened {
    Failed(String),
    SignIn,
    OtherServer,
    OtherVersion,
}

const SOCKET_OPEN_TIMEOUT: Duration = Duration::from_secs(15);

/// Leave to send one thing to the server. It signs a request and does not hand the token out.
pub(crate) struct Granted {
    session: Arc<Session>,
    trust: Trust,
}

impl Granted {
    pub(crate) fn origin(&self) -> &str {
        &self.session.origin
    }

    pub(crate) fn trust(&self) -> &Trust {
        &self.trust
    }

    /// The request with the session's token.
    pub(crate) fn sign(&self, request: Builder) -> Builder {
        request.header(header::AUTHORIZATION, self.bearer())
    }

    /// The same for the request that opens a socket.
    ///
    /// # Errors
    /// When the token is nothing a header can carry.
    pub(crate) fn sign_upgrade(
        &self,
        headers: &mut HeaderMap,
    ) -> Result<(), header::InvalidHeaderValue> {
        headers.insert(header::AUTHORIZATION, self.bearer().parse()?);
        Ok(())
    }

    fn bearer(&self) -> String {
        format!("Bearer {}", self.session.token)
    }

    /// For a test that has no client.
    #[cfg(test)]
    pub(crate) fn of(session: Session) -> Self {
        Self {
            session: Arc::new(session),
            trust: Trust::default(),
        }
    }
}

/// The client is gone.
#[derive(Debug)]
pub(crate) struct Gone;

/// What a task beside the client's connection has of the session.
#[derive(Clone)]
pub(crate) struct Keys {
    session: Arc<Session>,
    trust: Trust,
    up: watch::Receiver<bool>,
}

impl Keys {
    /// The address, which is no secret. What is sent there with the session's help, or of the
    /// person's (a file, a recording), asks [`Keys::session`] first.
    pub(crate) fn origin(&self) -> &str {
        &self.session.origin
    }

    pub(crate) fn trust(&self) -> &Trust {
        &self.trust
    }

    /// Leave for one request or one socket, which follows at once.
    ///
    /// # Errors
    /// With the words for the person: nothing was sent.
    pub(crate) async fn session(&self) -> Result<Granted, String> {
        if !*self.up.borrow() {
            return Err(NOT_CONNECTED.to_owned());
        }
        let environment = http::environment_trusting(&self.session.origin, &self.trust).await;
        let environment = environment.map_err(|error| error.to_string())?;
        if environment.environment_id != self.session.environment_id {
            return Err(OTHER_SERVER.to_owned());
        }
        // It may have been lost while the address was asked.
        if !*self.up.borrow() {
            return Err(NOT_CONNECTED.to_owned());
        }
        Ok(Granted {
            session: Arc::clone(&self.session),
            trust: self.trust.clone(),
        })
    }

    /// Waits for the connection.
    pub(crate) async fn connected(&self) -> Result<(), Gone> {
        let mut up = self.up.clone();
        up.wait_for(|up| *up).await.map(drop).map_err(|_| Gone)
    }

    /// Waits until there is no connection, or no client.
    pub(crate) async fn lost(&self) {
        let mut up = self.up.clone();
        // An error says that the client is gone, which is lost too.
        let _ = up.wait_for(|up| !*up).await;
    }

    /// Runs `work` while there is a connection, again after each new one, until the client is gone.
    pub(crate) async fn each_connection<W: Future<Output = ()>>(&self, work: impl Fn() -> W) {
        while self.connected().await.is_ok() {
            tokio::select! {
                () = work() => self.lost().await,
                () = self.lost() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// Where something is signed with the session. A new place belongs here, in the list of
    /// `tests/it/keys.rs`, and behind [`Keys::session`](super::Keys::session).
    const SIGNS: [(&str, usize); 7] = [
        ("browser/stream.rs", 1),
        ("browser_files.rs", 1),
        ("devices/hub.rs", 1),
        ("devices/screen.rs", 1),
        ("dictation/desk.rs", 1),
        ("http.rs", 3),
        ("read_aloud/desk.rs", 1),
    ];

    #[test]
    fn what_signs_with_the_session_is_known() {
        fn walk(folder: &Path, root: &Path, found: &mut Vec<(String, usize)>) {
            for entry in std::fs::read_dir(folder).expect("the sources") {
                let path = entry.expect("a source").path();
                if path.is_dir() {
                    walk(&path, root, found);
                    continue;
                }
                let name = path
                    .strip_prefix(root)
                    .expect("below")
                    .display()
                    .to_string();
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let signs = text.matches(".sign(").count() + text.matches(".sign_upgrade(").count();
                let header = text.contains("AUTHORIZATION") || text.contains("\"authorization\"");
                assert!(
                    !header || name == "keys.rs",
                    "{name} writes the header itself"
                );
                if signs > 0 && name != "keys.rs" {
                    found.push((name, signs));
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&root, &root, &mut found);
        found.sort();
        let listed: Vec<(String, usize)> =
            SIGNS.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect();
        assert_eq!(found, listed);
    }
}
