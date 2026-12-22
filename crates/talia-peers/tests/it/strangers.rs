//! Where a code or a token must not go. After `PeerLinks.test.ts`.

use std::io::Write;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::support::{DAY, Expected, Side, plain};

type Heard = Arc<Mutex<Vec<String>>>;

/// A server that writes down who asked what, and answers with `answer`.
async fn stranger<R: IntoResponse + 'static>(
    answer: impl Fn(&str) -> R + Clone + Send + Sync + 'static,
) -> (String, Heard) {
    let heard = Heard::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let hears = Arc::clone(&heard);
    let router = Router::new().fallback(move |request: Request| {
        let line = format!(
            "{} {} {:?}",
            request.method(),
            request.uri(),
            request.headers()
        );
        hears.lock().unwrap().push(line);
        let answer = answer(request.uri().path()).into_response();
        async move { answer }
    });
    tokio::spawn(async move { axum::serve(listener, router).await });
    (origin, heard)
}

fn full(url: &str, code: &str) -> Value {
    json!({ "url": url, "access": "full-access", "pairingCode": code })
}

#[tokio::test]
async fn something_else_is_no_environment() {
    let a = Side::start("left").await;
    let (origin, _) = stranger(|_| "<html></html>").await;
    let failed = a
        .call("peerLinks.link", full(&origin, "ABCDEFGH2345"))
        .await;
    let port = origin.rsplit(':').next().unwrap().to_owned();
    let got = plain(&failed.to_string(), &[(port, "<stray>")]);
    let expected = Expected::read("links.json").take("something else");
    let got: Value = serde_json::from_str(&got).unwrap();
    assert_eq!(got, expected["answer"]);
}

#[tokio::test]
async fn a_redirect_is_not_followed_with_the_code() {
    let (a, b) = (Side::start("left").await, Side::start("right").await);
    let (elsewhere, heard) = stranger(|_| StatusCode::NOT_FOUND).await;
    let descriptor = b.descriptor.to_string();
    // Says it is the right one and sends the sign-in on.
    let (front, _) = stranger(move |path| {
        if path.starts_with("/.well-known") {
            return descriptor.clone().into_response();
        }
        let to = format!("{elsewhere}{path}");
        (StatusCode::TEMPORARY_REDIRECT, [("location", to)]).into_response()
    })
    .await;
    let code = b.link_code("full-access").await;
    let failed = a.call("peerLinks.link", full(&front, &code)).await;
    assert_eq!(failed["failed"][0]["error"]["reason"], "unreachable");
    assert!(heard.lock().unwrap().is_empty());
    assert_eq!(
        a.call("peerLinks.list", json!({})).await,
        json!({ "links": [] })
    );
}

#[tokio::test]
async fn a_token_only_goes_to_who_gave_it() {
    let (a, b) = (Side::start("left").await, Side::start("right").await);
    a.link(&b).await;
    let mut other = b.descriptor.clone();
    other["environmentId"] = json!("another-environment");
    let (origin, heard) = stranger(move |_| other.to_string()).await;
    let urls = json!([origin]).to_string();
    let moved = a.store.write(move |tx| {
        tx.execute("UPDATE peer_environment_links SET urls_json = ?", [urls])?;
        Ok::<_, talia_store::Error>(())
    });
    moved.await.unwrap();

    let right = json!({ "environmentId": "right-environment" });
    let listed = a.call("peerLinks.list", json!({})).await;
    assert_eq!(listed["links"][0]["status"], "unreachable");
    let asked = a.call("peerLinks.pairClient", right.clone()).await;
    assert_eq!(asked["reason"], "unreachable");
    let ended = a.call("peerLinks.unlink", right).await;
    assert_eq!(ended, json!({ "removed": true, "endedThere": false }));
    let heard = heard.lock().unwrap();
    assert!(!heard.is_empty());
    for line in heard.iter() {
        assert!(
            line.starts_with("GET /.well-known/t3/environment "),
            "{line}"
        );
        assert!(!line.to_lowercase().contains("authorization"), "{line}");
    }
}

fn sessions(clients: &Value) -> usize {
    let sessions = clients["payload"]["clientSessions"].as_array().unwrap();
    let links = sessions.iter();
    links
        .filter(|session| session["subject"] == "mcp-client")
        .count()
}

#[tokio::test]
async fn linking_again_ends_the_session_it_replaces() {
    let (a, b) = (Side::start("left").await, Side::start("right").await);
    a.link(&b).await;
    a.link(&b).await;
    assert_eq!(
        sessions(&b.first_of("subscribeAuthAccess", json!({})).await),
        1
    );
    let files = std::fs::read_dir(a.secrets()).unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    assert_eq!(
        names.filter(|name| name.starts_with("peer-link-")).count(),
        1
    );
}

#[tokio::test]
async fn a_link_ends_after_thirty_days_without_use() {
    let (a, b) = (Side::start("left").await, Side::start("right").await);
    a.link(&b).await;
    let right = json!({ "environmentId": "right-environment" });
    for side in [&a, &b] {
        side.clock.pass(29 * DAY);
    }
    let used = a.call("peerLinks.pairClient", right.clone()).await;
    assert_eq!(used["type"], "credential");
    for side in [&a, &b] {
        side.clock.pass(31 * DAY);
    }
    let listed = a.call("peerLinks.list", json!({})).await;
    assert_eq!(listed["links"][0]["status"], "expired");
    let used = a.call("peerLinks.pairClient", right).await;
    assert_eq!(used["failed"][0]["error"]["reason"], "expired", "{used}");
}

#[tokio::test]
async fn the_key_of_client_ids_is_private_and_stays() {
    let side = Side::start("right").await;
    let path = side.secrets().join("mcp-oauth-signing-key.bin");
    let key = std::fs::read(&path).unwrap();
    assert_eq!(key.len(), 32);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let _again = side.again().await;
    assert_eq!(std::fs::read(&path).unwrap(), key);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The servers log from threads of their own, so the log is the process's:
/// nextest runs every test in one.
#[tokio::test]
async fn no_code_and_no_token_is_logged() {
    let log = Log::default();
    let writer = log.clone();
    let logger = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _ = tracing::subscriber::set_global_default(logger);
    let (a, b) = (Side::start("left").await, Side::start("right").await);
    let auto = b.link_code("auto").await;
    let failed = a.call("peerLinks.link", full(&b.origin(), &auto)).await;
    a.link(&b).await;
    let right = json!({ "environmentId": "right-environment" });
    let code = a.call("peerLinks.pairClient", right.clone()).await;
    let file = std::fs::read_dir(a.secrets()).unwrap().find_map(|file| {
        let path = file.unwrap().path();
        let name = path.file_name()?.to_str()?;
        name.starts_with("peer-link-")
            .then(|| std::fs::read_to_string(&path).unwrap())
    });
    let token = file.unwrap();
    let grants: Vec<String> = {
        let exchanges = b.exchanges.lock().unwrap();
        let grants = exchanges
            .iter()
            .filter(|one| one.path.ends_with("/decision"));
        grants
            .filter_map(|one| {
                let to = one.answer.json()["redirectTo"].as_str()?.to_owned();
                Some(to.split_once("code=")?.1[..43].to_owned())
            })
            .collect()
    };
    a.call("peerLinks.unlink", right).await;
    assert_eq!(grants.len(), 1);
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("Approved the sign-in of a linked environment."));
    let mut secrets = grants;
    secrets.push(auto.clone());
    secrets.push(code["credential"].as_str().unwrap().to_owned());
    secrets.extend(token.split('.').map(str::to_owned));
    for secret in secrets {
        assert!(!logged.contains(&secret), "{secret} is in the log");
        assert!(!failed.to_string().contains(&secret));
    }
}
