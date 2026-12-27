//! The server is played here: a socket in a folder, as `talia-preview` has it.

use tokio::net::UnixListener;
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

use super::*;
use crate::browser::driver::{Heard, Order};
use crate::keys::{Gate, Route};
use crate::store::Session;

type Server = tokio_tungstenite::WebSocketStream<tokio::net::UnixStream>;

struct Stage {
    folder: tempfile::TempDir,
    listener: UnixListener,
    host: Host,
    /// The connection to the server, which is up as long as this is there.
    _gate: Gate,
    /// Dropped, it ends the host.
    _runs: mpsc::UnboundedSender<String>,
    seen: mpsc::UnboundedReceiver<Seen>,
}

fn key(tab: &str) -> Key {
    ("thread".into(), tab.into())
}

/// The host serves for a client of its own.
fn serves(
    host: &Host,
) -> (
    Gate,
    mpsc::UnboundedSender<String>,
    mpsc::UnboundedReceiver<Seen>,
) {
    let session = Session {
        origin: "http://127.0.0.1:1".into(),
        environment_id: "here".into(),
        label: String::new(),
        token: "words".into(),
    };
    let (runs, inbox) = mpsc::unbounded_channel();
    let (told, seen) = mpsc::unbounded_channel();
    let tell = Arc::new(move |seen| {
        let _ = told.send(seen);
    });
    let mut gate = Gate::new(session.clone(), crate::Trust::default());
    gate.open(Route::paired(&session.origin.clone(), session));
    tokio::spawn(host.clone().run(gate.keys(), inbox, tell));
    (gate, runs, seen)
}

fn stage(environment: &str) -> Stage {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::write(folder.path().join(IDENTITY), format!("{environment}\n")).expect("an identity");
    let listener = UnixListener::bind(folder.path().join(SOCKET)).expect("a socket");
    let host = Host::new(folder.path().to_owned(), || {});
    let (gate, runs, seen) = serves(&host);
    Stage {
        folder,
        listener,
        host,
        _gate: gate,
        _runs: runs,
        seen,
    }
}

impl Stage {
    async fn takes_in(&mut self) -> Server {
        let (stream, _) = self.listener.accept().await.expect("it comes");
        let mut signed = None;
        let hears = |asked: &Request, answer: Response| {
            assert_eq!(asked.uri().path(), PATH);
            signed = asked.headers().get("authorization").cloned();
            Ok(answer)
        };
        let server = accept_hdr_async(stream, hears).await.expect("a socket");
        assert_eq!(signed.expect("signed"), "Bearer words");
        assert_eq!(self.seen.recv().await, Some(Seen::Open));
        server
    }
}

async fn next(server: &mut Server) -> Value {
    let message = server.next().await.expect("a message").expect("a message");
    serde_json::from_str(message.to_text().expect("words")).expect("JSON")
}

async fn says(server: &mut Server, message: Value) {
    server
        .send(Message::text(message.to_string()))
        .await
        .expect("sent");
}

fn cdp(tab: &str, message: &Value) -> Value {
    json!({"type": "cdp", "threadId": "thread", "tabId": tab, "message": message.to_string()})
}

#[tokio::test]
async fn the_server_drives_the_tabs_that_the_app_has_and_no_other() {
    let mut stage = stage("here");
    // Before there is a connection.
    let _driver = stage.host.attach(&key("1"), || {});
    stage.host.shown(&key("1"), true);
    let mut server = stage.takes_in().await;
    assert_eq!(
        next(&mut server).await,
        json!({"type": "attached", "threadId": "thread", "tabId": "1"})
    );
    assert_eq!(next(&mut server).await["shown"], true);

    let ask = json!({"id": 5, "method": "Target.attachToTarget", "params": {}});
    says(&mut server, cdp("2", &ask)).await;
    says(&mut server, cdp("1", &ask)).await;
    let answer = next(&mut server).await;
    assert_eq!(
        (&answer["type"], &answer["tabId"]),
        (&json!("cdp"), &json!("1"))
    );
    let answer: Value =
        serde_json::from_str(answer["message"].as_str().expect("words")).expect("JSON");
    assert_eq!(
        (&answer["id"], &answer["result"]["sessionId"]),
        (&json!(5), &json!("page"))
    );
    assert!(!stage.host.is_used(&key("1")));

    says(&mut server, json!({"type": "pointer", "threadId": "thread", "tabId": "2", "phase": "move", "x": 1, "y": 2})).await;
    says(&mut server, json!({"type": "viewerSize", "threadId": "thread", "tabId": "1", "size": {"width": 0, "height": 5}})).await;
    says(&mut server, json!({"type": "pointer", "threadId": "thread", "tabId": "1", "phase": "click", "x": 3, "y": 4.5})).await;
    says(
        &mut server,
        cdp(
            "1",
            &json!({"id": 6, "method": "Page.navigate", "params": {"url": "file:///"}}),
        ),
    )
    .await;
    assert!(
        next(&mut server).await["message"]
            .as_str()
            .is_some_and(|why| why.contains("error"))
    );
    let pointer = Said::Pointer {
        key: key("1"),
        x: 3.0,
        y: 4.5,
        presses: true,
    };
    assert_eq!(stage.host.said(), [Said::Size(key("1"), None), pointer]);
    assert!(stage.host.is_used(&key("1")));

    stage.host.detach(&key("1"));
    assert_eq!(next(&mut server).await["type"], "detached");
    drop(server);
    assert_eq!(stage.seen.recv().await, Some(Seen::Lost));
    assert!(!stage.host.is_open());
}

/// When the app signs in anew, another client has the host while the one before still ends.
#[tokio::test]
async fn who_signs_in_anew_goes_on_as_the_one_that_draws() {
    let mut stage = stage("here");
    let _driver = stage.host.attach(&key("1"), || {});
    let mut before = stage.takes_in().await;
    assert_eq!(next(&mut before).await["type"], "attached");
    let (gate, runs, seen) = serves(&stage.host);
    // The server has one place, and this one still holds it.
    let early = tokio::time::timeout(Duration::from_millis(100), stage.listener.accept());
    assert!(early.await.is_err());
    // The client before is gone.
    stage = Stage {
        _gate: gate,
        _runs: runs,
        seen,
        ..stage
    };
    let mut server = stage.takes_in().await;
    assert_eq!(next(&mut server).await["type"], "attached");
    // The end of the one before took nothing from this one.
    stage.host.detach(&key("1"));
    assert_eq!(next(&mut server).await["type"], "detached");
    assert!(stage.host.is_open());
}

/// The client goes before its watch does. It must not come once more with a sign-in that is over.
#[tokio::test]
async fn who_has_no_client_any_more_does_not_come_again() {
    let mut stage = stage("here");
    let _server = stage.takes_in().await;
    let Stage {
        listener,
        _gate: gate,
        _runs: runs,
        mut seen,
        ..
    } = stage;
    drop(gate);
    assert_eq!(seen.recv().await, Some(Seen::Lost));
    let comes = tokio::time::timeout(SOON * 3, listener.accept()).await;
    assert!(comes.is_err());
    // It has ended by itself.
    assert!(runs.is_closed());
}

/// The server has not seen yet that the app's connection before is over.
#[tokio::test]
async fn who_is_refused_says_why_and_comes_again_soon() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut stage = stage("here");
    let (mut stream, _) = stage.listener.accept().await.expect("it comes");
    let mut asked = [0; 4096];
    let _ = stream.read(&mut asked).await.expect("a request");
    let refusal = "HTTP/1.1 409 Conflict\r\ncontent-length: 20\r\n\r\nAnother app has them";
    stream.write_all(refusal.as_bytes()).await.expect("sent");
    drop(stream);
    assert_eq!(stage.seen.recv().await, Some(Seen::Lost));
    let why = stage.host.why_not().expect("why");
    assert!(why.contains("409"), "{why}");
    let again = tokio::time::timeout(AGAIN / 2, stage.takes_in()).await;
    assert!(
        again.is_ok(),
        "an agent's page would open elsewhere so long"
    );
    assert_eq!(stage.host.why_not(), None);
}

/// The server counts from one for each connection to a page. What the one before still waits for
/// must not come as the answer to another.
#[tokio::test]
async fn what_an_earlier_connection_waits_for_ends_with_it() {
    let mut stage = stage("here");
    let driver = stage.host.attach(&key("1"), || {});
    let mut server = stage.takes_in().await;
    let waits = json!({"id": 1, "method": "Page.captureScreenshot", "params": {}});
    let asks = json!({"id": 2, "method": "Target.attachToTarget", "params": {}});
    let answers = |message: Value| {
        let answer = message["message"].as_str().expect("words").to_owned();
        serde_json::from_str::<Value>(&answer).expect("JSON")["id"].clone()
    };
    let picture = |driver: &Driver| {
        { driver.orders().into_iter() }
            .find_map(|order| match order {
                Order::Picture(number) => Some(number),
                _ => None,
            })
            .expect("a picture")
    };
    for lost in [false, true] {
        assert_eq!(next(&mut server).await["type"], "attached");
        says(&mut server, cdp("1", &waits)).await;
        says(&mut server, cdp("1", &asks)).await;
        assert_eq!(answers(next(&mut server).await), 2);
        let number = picture(&driver);
        if lost {
            drop(server);
            assert_eq!(stage.seen.recv().await, Some(Seen::Lost));
            server = stage.takes_in().await;
            assert_eq!(next(&mut server).await["type"], "attached");
        } else {
            let release = json!({"type": "release", "threadId": "thread", "tabId": "1"});
            says(&mut server, release).await;
        }
        says(&mut server, cdp("1", &asks)).await;
        assert_eq!(answers(next(&mut server).await), 2);
        driver.hears(Heard::Pictured(number, Ok(String::new())));
        says(&mut server, cdp("1", &asks)).await;
        assert_eq!(answers(next(&mut server).await), 2);
        if !lost {
            stage.host.moves(&key("1"), &key("1"));
            assert_eq!(next(&mut server).await["type"], "detached");
        }
    }
}

#[tokio::test]
async fn a_page_whose_server_is_gone_asks_the_person_for_files() {
    let mut stage = stage("here");
    let driver = stage.host.attach(&key("1"), || {});
    let mut server = stage.takes_in().await;
    assert_eq!(next(&mut server).await["type"], "attached");
    let wants = json!({
        "id": 1, "method": "Page.setInterceptFileChooserDialog", "params": {"enabled": true},
    });
    says(&mut server, cdp("1", &wants)).await;
    assert_eq!(next(&mut server).await["type"], "cdp");
    assert!(driver.wants_files(false));
    // It ends without a word, in the middle of an agent's work, and does not come again.
    drop(server);
    assert_eq!(stage.seen.recv().await, Some(Seen::Lost));
    let is_the_persons = async {
        while driver.wants_files(false) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(5), is_the_persons).await;
    assert!(waited.is_ok());
}

#[tokio::test]
async fn another_server_is_not_given_the_sign_in() {
    let stage = stage("another");
    assert!(!is_here(stage.folder.path(), "here"));
    assert!(is_here(stage.folder.path(), "another"));
    let comes = tokio::time::timeout(Duration::from_millis(300), stage.listener.accept()).await;
    assert!(comes.is_err());
}

#[test]
fn what_is_asked_of_a_page_all_the_time_is_no_work_in_it() {
    for (method, params, is) in [
        (
            "Runtime.evaluate",
            json!({"expression": "document.title"}),
            false,
        ),
        (
            "Runtime.evaluate",
            json!({"expression": "1", "awaitPromise": false}),
            true,
        ),
        ("Page.getNavigationHistory", json!({}), false),
        ("Input.insertText", json!({}), true),
    ] {
        assert_eq!(
            is_work(&json!({"method": method, "params": params}).to_string()),
            is,
            "{method}"
        );
    }
}
