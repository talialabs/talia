//! Codex's own sign-in to an MCP server, with its callback page played by the
//! test.

use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, Once};
use std::time::Duration;

use serde_json::{Value, json};
use talia_kernel::ImportedWork;
use talia_model::ProviderThread;
use talia_prims::ManualClock;
use talia_provider::{AdapterError, McpSignInError, SessionRuntime};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::codex::{Codex, ensure, factory, factory_beside, factory_with, native, session};
use crate::history::Beside;

async fn opened(codex: &mut Codex, factory: &talia_codex::CodexFactory) -> Opened {
    let runtime = session(factory, "codex", &json!({}), codex).await;
    let (thread, ()) = tokio::join!(
        runtime.ensure_thread(ensure()),
        codex.answers("thread/start", native()),
    );
    Opened(runtime, thread.unwrap())
}

struct Opened(Arc<dyn SessionRuntime>, ProviderThread);

impl Opened {
    fn start(&self) -> JoinHandle<Result<Option<String>, McpSignInError>> {
        let (runtime, thread) = (Arc::clone(&self.0), self.1.clone());
        tokio::spawn(async move {
            let sign_in = runtime.mcp_sign_in().unwrap();
            sign_in.start(&thread, "logs").await
        })
    }

    fn complete(&self, address: &str) -> JoinHandle<Result<(), McpSignInError>> {
        let (runtime, thread) = (Arc::clone(&self.0), self.1.clone());
        let address = address.to_owned();
        tokio::spawn(async move {
            let sign_in = runtime.mcp_sign_in().unwrap();
            sign_in.complete(&thread, "logs", &address).await
        })
    }
}

/// A sign-in page that sends the browser back to `redirect`.
fn page(redirect: &str) -> String {
    let redirect: String = url::form_urlencoded::byte_serialize(redirect.as_bytes()).collect();
    format!("https://id.invalid/authorize?state=made-up&redirect_uri={redirect}")
}

/// The server has no sign-in yet; Codex gives `url` to approve on.
async fn asked_to_sign_in(codex: &mut Codex, url: &str) {
    let waiting = json!({ "data": [{ "name": "logs", "runtimeStatus": "needsAuth" }] });
    let status = codex.takes("mcpServerStatus/list", waiting).await;
    assert_eq!(status["serverName"], "logs");
    assert_eq!(status["threadId"], "native");
    assert_eq!(status["detail"], "toolsAndAuthOnly");
    let answer = json!({ "authorizationUrl": url });
    let login = codex.takes("mcpServer/oauth/login", answer).await;
    assert_eq!(login, json!({ "name": "logs", "threadId": "native" }));
}

async fn completed(codex: &mut Codex, success: bool) {
    let params = json!({ "name": "logs", "success": success });
    let method = "mcpServer/oauthLogin/completed";
    codex
        .say(json!({ "method": method, "params": params }))
        .await;
}

/// Codex's listener for one visit; gives the request line it got.
async fn callback_page() -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    let visited = tokio::spawn(async move {
        let (mut browser, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(&mut browser);
        let mut first = String::new();
        reader.read_line(&mut first).await.unwrap();
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).await.unwrap();
            if header == "\r\n" {
                break;
            }
        }
        // It redirects on; nobody follows.
        let answer = "HTTP/1.1 302 Found\r\nLocation: http://elsewhere.invalid/\r\n\
                      Content-Length: 0\r\nConnection: close\r\n\r\n";
        browser.write_all(answer.as_bytes()).await.unwrap();
        first.trim_end().to_owned()
    });
    (address, visited)
}

fn detail<T: std::fmt::Debug>(result: Result<T, McpSignInError>) -> String {
    match result {
        Err(McpSignInError::Refused(detail)) => detail,
        other => panic!("not refused: {other:?}"),
    }
}

const NOT_OURS: &str = "That address isn't from this sign-in. Paste the address your browser \
                        went to after you approved.";
const AGAIN: &str = "Start the sign-in to logs again.";

#[tokio::test]
async fn a_pasted_address_reaches_codexs_callback_page() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    assert_eq!(detail(session.complete("x").await.unwrap()), AGAIN);

    let (address, visited) = callback_page().await;
    let url = page(&format!("http://{address}/callback"));
    let started = session.start();
    asked_to_sign_in(codex, &url).await;
    assert_eq!(started.await.unwrap().unwrap(), Some(url.clone()));

    let other = format!("{address}/callback?code=made-up&state=other");
    assert_eq!(detail(session.complete(&other).await.unwrap()), NOT_OURS);
    // The browser hid the scheme.
    let done = session.complete(&format!("{address}/callback?code=made-up&state=made-up"));
    assert_eq!(
        visited.await.unwrap(),
        "GET /callback?code=made-up&state=made-up HTTP/1.1"
    );
    completed(codex, true).await;
    done.await.unwrap().unwrap();
    assert_eq!(detail(session.complete("x").await.unwrap()), AGAIN);
}

#[tokio::test]
async fn a_sign_in_that_codex_turns_down_or_finished_by_itself() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let url = page("http://127.0.0.1:9/callback");
    let started = session.start();
    asked_to_sign_in(codex, &url).await;
    started.await.unwrap().unwrap();
    // A browser on this machine opened the page before anything was pasted.
    completed(codex, false).await;
    completed(codex, true).await;
    // Once the next request is answered, both were read before it.
    let reloading = {
        let (runtime, thread) = (Arc::clone(&session.0), session.1.clone());
        tokio::spawn(async move {
            let sign_in = runtime.mcp_sign_in().unwrap();
            sign_in.reconnect(&thread, "logs").await
        })
    };
    codex.answers("config/mcpServer/reload", json!({})).await;
    reloading.await.unwrap().unwrap();
    assert_eq!(
        detail(session.complete("anything").await.unwrap()),
        "logs didn't accept the sign-in. Start again."
    );
}

#[tokio::test]
async fn a_redirect_to_another_machine_is_not_visited() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let url = page("http://devbox.invalid:1455/callback");
    let started = session.start();
    asked_to_sign_in(codex, &url).await;
    started.await.unwrap().unwrap();
    let pasted = "http://devbox.invalid:1455/callback?code=made-up&state=made-up";
    assert_eq!(
        detail(session.complete(pasted).await.unwrap()),
        "Codex takes this sign-in at devbox.invalid:1455. Finish it in a browser that can \
         reach that address."
    );
}

#[tokio::test]
async fn a_server_that_is_connected_needs_no_sign_in_and_an_unloaded_thread_is_resumed() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let started = session.start();
    let id = codex.asked("mcpServerStatus/list").await;
    let error = json!({ "code": -32600, "message": "thread not found: native" });
    codex.say(json!({ "id": id, "error": error })).await;
    codex
        .answers("thread/read", json!({ "thread": { "cwd": "/" } }))
        .await;
    let resumed: Value = codex.takes("thread/resume", native()).await;
    assert_eq!(resumed["threadId"], "native");
    assert_eq!(resumed["excludeTurns"], true);
    assert!(resumed.get("model").is_none(), "{resumed}");
    let connected = json!({ "data": [{ "name": "logs", "runtimeStatus": "connected" }] });
    codex.answers("mcpServerStatus/list", connected).await;
    assert_eq!(started.await.unwrap().unwrap(), None);
}

/// A `thread not found` answer to the next request of `method`.
async fn unloaded(codex: &mut Codex, method: &str) {
    let id = codex.asked(method).await;
    let error = json!({ "code": -32600, "message": "thread not found: native" });
    codex.say(json!({ "id": id, "error": error })).await;
}

thread_local! {
    /// What the test of this thread logged.
    static LOGGED: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

struct Log;

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        // A thread that ends can still log when this is gone.
        let _ = LOGGED.try_with(|logged| logged.borrow_mut().extend_from_slice(bytes));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Keeps what is logged from now on. For all threads: with a subscriber of one
/// thread, a test on another that is first at a log line switches the line off
/// for good.
fn keep_log() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let subscriber = tracing_subscriber::fmt().with_writer(|| Log).finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
        // Lines that were reached while it was being set.
        tracing::callsite::rebuild_interest_cache();
    });
    LOGGED.take();
}

#[tokio::test]
async fn what_codex_says_of_a_refused_sign_in_is_not_logged() {
    keep_log();
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let started = session.start();
    codex
        .answers("mcpServerStatus/list", json!({ "data": [] }))
        .await;
    let id = codex.asked("mcpServer/oauth/login").await;
    let message = "https://id.invalid/made-up-address said made-up-reply";
    let error = json!({ "code": -32603, "message": message });
    codex.say(json!({ "id": id, "error": error })).await;
    assert!(started.await.unwrap().is_err());
    let logged = String::from_utf8(LOGGED.take()).unwrap();
    assert!(logged.contains("-32603"), "{logged}");
    assert!(!logged.contains("made-up"), "{logged}");
}

#[tokio::test]
async fn a_thread_another_server_goes_on_with_is_not_resumed() {
    let imported: Arc<dyn ImportedWork> = Arc::new(Beside);
    let (factory, mut codex) = factory_beside(Path::new("/nowhere"), 1, Some(imported));
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let started = session.start();
    unloaded(codex, "mcpServerStatus/list").await;
    // Neither read nor resumed: the next request is the sign-in's own.
    unloaded(codex, "mcpServer/oauth/login").await;
    assert!(matches!(
        started.await.unwrap(),
        Err(McpSignInError::Adapter(_))
    ));
}

#[tokio::test]
async fn a_slow_reload_is_waited_for_as_a_sign_in_request_is() {
    let clock = ManualClock::at(0);
    let held = clock.clone();
    let (factory, mut codex) = factory_with(Path::new("/nowhere"), 1, |host| {
        host.env.clock = Arc::new(held);
    });
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let (runtime, thread) = (Arc::clone(&session.0), session.1.clone());
    let reloading = tokio::spawn(async move {
        let sign_in = runtime.mcp_sign_in().unwrap();
        sign_in.reconnect(&thread, "logs").await
    });
    let id = codex.asked("config/mcpServer/reload").await;
    clock.advance(Duration::from_secs(60)).await;
    codex.say(json!({ "id": id, "result": {} })).await;
    reloading.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_callback_page_that_stays_open_has_the_address_already() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    let started = session.start();
    asked_to_sign_in(codex, &page(&format!("http://{address}/callback"))).await;
    started.await.unwrap().unwrap();
    let done = session.complete(&format!("{address}/callback?code=made-up&state=made-up"));
    // Its status line, and then nothing more for as long as `browser` is held.
    let (mut browser, _) = listener.accept().await.unwrap();
    browser.write_all(b"HTTP/1.1 200 OK\r\n").await.unwrap();
    completed(codex, true).await;
    done.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_page_that_names_its_state_twice_is_refused() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let url = format!("{}&state=other", page("http://127.0.0.1:9/callback"));
    let started = session.start();
    asked_to_sign_in(codex, &url).await;
    assert_eq!(
        detail(started.await.unwrap()),
        "Codex returned a sign-in page for logs that T3 Code can't open."
    );
}

#[tokio::test]
async fn a_title_sent_while_a_sign_in_resumes_a_thread_waits_for_it() {
    let (factory, mut codex) = factory(Path::new("/nowhere"), 1);
    let codex = &mut codex[0];
    let session = opened(codex, &factory).await;
    let started = session.start();
    unloaded(codex, "mcpServerStatus/list").await;
    codex
        .answers("thread/read", json!({ "thread": { "cwd": "/" } }))
        .await;
    let id = codex.asked("thread/resume").await;
    let renamed = session.0.apply_thread_title(&session.1, "Anew".to_owned());
    renamed.await.unwrap();
    codex.say(json!({ "id": id, "result": native() })).await;
    let named = codex.takes("thread/name/set", json!({})).await;
    assert_eq!(named["name"], "Anew");
    let connected = json!({ "data": [{ "name": "logs", "runtimeStatus": "connected" }] });
    codex.answers("mcpServerStatus/list", connected).await;
    assert_eq!(started.await.unwrap().unwrap(), None);
}

/// A session whose time stands still, waiting for a sign-in of `redirect`.
async fn waiting_at(redirect: &str) -> (ManualClock, Codex, Opened) {
    let clock = ManualClock::at(0);
    let held = clock.clone();
    let (factory, mut codex) = factory_with(Path::new("/nowhere"), 1, |host| {
        host.env.clock = Arc::new(held);
    });
    let mut codex = codex.remove(0);
    let session = opened(&mut codex, &factory).await;
    let started = session.start();
    asked_to_sign_in(&mut codex, &page(redirect)).await;
    started.await.unwrap().unwrap();
    (clock, codex, session)
}

const CALLBACK: &str = "?code=made-up&state=made-up";

#[tokio::test]
async fn an_address_codex_did_not_take_is_given_two_seconds() {
    // Nothing listens there.
    let redirect = "http://127.0.0.1:9/callback";
    let (clock, _codex, session) = waiting_at(redirect).await;
    let done = session.complete(&format!("{redirect}{CALLBACK}"));
    clock.advance(Duration::ZERO).await;
    clock.advance(Duration::from_millis(1900)).await;
    assert!(!done.is_finished());
    clock.advance(Duration::from_millis(100)).await;
    assert_eq!(
        detail(done.await.unwrap()),
        "Codex didn't take the sign-in to logs. Start again."
    );
}

#[tokio::test]
async fn an_address_codex_took_is_given_thirty_seconds_and_no_longer_than_the_session() {
    let (address, visited) = callback_page().await;
    let redirect = format!("http://{address}/callback");
    let (clock, mut codex, session) = waiting_at(&redirect).await;
    let done = session.complete(&format!("{redirect}{CALLBACK}"));
    visited.await.unwrap();
    clock.advance(Duration::ZERO).await;
    clock.advance(Duration::from_millis(29_900)).await;
    assert!(!done.is_finished());
    clock.advance(Duration::from_millis(100)).await;
    assert_eq!(
        detail(done.await.unwrap()),
        "Codex didn't finish the sign-in to logs. Start again."
    );

    // The session ends while the next one waits.
    let started = session.start();
    let (address, visited) = callback_page().await;
    let redirect = format!("http://{address}/callback");
    asked_to_sign_in(&mut codex, &page(&redirect)).await;
    started.await.unwrap().unwrap();
    let done = session.complete(&format!("{redirect}{CALLBACK}"));
    visited.await.unwrap();
    session.0.close().await;
    assert!(matches!(
        done.await.unwrap(),
        Err(McpSignInError::Adapter(AdapterError::SessionStopped { .. }))
    ));
}
