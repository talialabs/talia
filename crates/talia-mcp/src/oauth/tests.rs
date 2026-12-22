//! The sign-in client against a fake OAuth server on this machine: what it
//! sends and answers, compared with upstream's own client over the same
//! scenarios (`tests/upstream/TaliaMcpOAuth.test.ts`), and what it must never
//! do with a grant.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::{Value, json};
use talia_prims::{ManualClock, SystemRandom};
use tempfile::TempDir;
use tokio::sync::Semaphore;

use super::*;
use crate::outbound::Reach;

const NOW: i64 = 1_800_000_000_000;

#[derive(Default)]
struct Fake {
    served: Mutex<Value>,
    requests: Mutex<Vec<Value>>,
    /// The `accept` header of each `GET` of the server's own address.
    probes: Mutex<Vec<Option<String>>>,
    base: Mutex<(String, String)>,
    /// When set, a token request says it arrived and waits to be let through.
    held: Mutex<Option<Arc<(Semaphore, Semaphore)>>>,
}

impl Fake {
    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The text with the placeholders of the scenarios filled in.
    fn filled(&self, text: &str) -> String {
        let (base, other) = Self::lock(&self.base).clone();
        text.replace("BASE", &base).replace("OTHER", &other)
    }

    fn served(&self) -> Value {
        let text = Self::lock(&self.served).to_string();
        let text = text.replace("PADDING", &"x".repeat(300_000));
        serde_json::from_str(&self.filled(&text)).unwrap()
    }

    fn base(&self) -> String {
        Self::lock(&self.base).0.clone()
    }
}

fn json_answer(status: u16, body: &Value) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn answer(State(fake): State<Arc<Fake>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let text = String::from_utf8(to_bytes(body, 1 << 20).await.unwrap().to_vec()).unwrap();
    let header = |name: &str| {
        let value = parts.headers.get(name);
        value.map(|value| value.to_str().unwrap().to_owned())
    };
    let kind = header("content-type");
    let form: Vec<(String, String)> = url::form_urlencoded::parse(text.as_bytes())
        .into_owned()
        .collect();
    let sent = match kind.as_deref() {
        Some("application/json") => serde_json::from_str(&text).unwrap(),
        Some("application/x-www-form-urlencoded") => json!(form),
        _ => json!(text),
    };
    let host = header("host").unwrap_or_default();
    let path_and_query = parts.uri.path_and_query().unwrap().as_str();
    Fake::lock(&fake.requests).push(json!({
        "method": parts.method.as_str(),
        "host": if host.starts_with("localhost") { "OTHER" } else { "BASE" },
        "path": path_and_query,
        "authorization": header("authorization"),
        "type": kind,
        "body": sent,
    }));
    let served = fake.served();
    let (method, path) = (parts.method.as_str(), parts.uri.path());
    if method == "GET"
        && let Some(document) = served["documents"].get(path)
    {
        return json_answer(200, document);
    }
    if method == "GET" && path == "/mcp" {
        Fake::lock(&fake.probes).push(header("accept"));
    }
    if method == "GET"
        && path == "/mcp"
        && let Some(challenge) = served["challenge"].as_str()
    {
        return Response::builder()
            .status(401)
            .header("www-authenticate", challenge)
            .body(Body::empty())
            .unwrap();
    }
    if method == "POST" && path == "/register" {
        let register = &served["register"];
        let status = u16::try_from(register["status"].as_u64().unwrap()).unwrap();
        return json_answer(status, &register["body"]);
    }
    if method == "POST" && path.starts_with("/token") {
        let grant = form.iter().find(|(name, _)| name == "grant_type");
        let grant = grant.map(|(_, value)| value.as_str()).unwrap_or_default();
        let held = Fake::lock(&fake.held).clone();
        if let Some(held) = held {
            held.0.add_permits(1);
            held.1.acquire().await.unwrap().forget();
        }
        let given = &fake.served()[grant];
        let status = u16::try_from(given["status"].as_u64().unwrap()).unwrap();
        return json_answer(status, &given["body"]);
    }
    json_answer(404, &json!({}))
}

/// A fake server, a state folder and a client.
struct World {
    fake: Arc<Fake>,
    oauth: Arc<OAuth>,
    state: TempDir,
    clock: ManualClock,
}

fn client(state: &std::path::Path, clock: &ManualClock) -> Arc<OAuth> {
    let (state_dir, clock) = (state.to_owned(), clock.clone());
    let host = move || Host {
        clock: Arc::new(clock),
        state_dir,
    };
    Arc::new(OAuth::new(host, Arc::new(SystemRandom)))
}

async fn world(served: Value) -> World {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let fake = Arc::new(Fake::default());
    *Fake::lock(&fake.served) = served;
    *Fake::lock(&fake.base) = (
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
    );
    let app = Router::new().fallback(answer).with_state(Arc::clone(&fake));
    tokio::spawn(async move { axum::serve(listener, app).await });
    let state = TempDir::new().unwrap();
    let clock = ManualClock::at(NOW);
    let oauth = client(state.path(), &clock);
    World {
        fake,
        oauth,
        state,
        clock,
    }
}

impl World {
    /// The server a scenario describes, at `url`.
    fn server(&self, described: &Value, url: &str) -> McpServer {
        let mut transport = json!({ "type": "http", "url": url, "headers": [] });
        if let Some(client) = described.get("oauth") {
            let mut client = client.clone();
            if let Some(secret) = client.get("clientSecret").cloned() {
                client["clientSecret"] = json!({ "value": secret, "sensitive": true });
            }
            let text = self.fake.filled(&client.to_string());
            transport["oauth"] = serde_json::from_str(&text).unwrap();
        }
        McpServer {
            name: described["name"].as_str().unwrap().to_owned(),
            transport: serde_json::from_value(transport).unwrap(),
        }
    }

    fn plain(&self, name: &str) -> McpServer {
        let url = format!("{}/mcp", self.fake.base());
        self.server(&json!({ "name": name }), &url)
    }

    async fn sign_in(&self, server: &McpServer) {
        let authorization = self.oauth.start(server).await.unwrap();
        let pasted = approved(&authorization);
        self.oauth.complete(server, &pasted).await.unwrap();
    }
}

/// The address the browser would land on after approving.
fn approved(authorization: &str) -> String {
    let (redirect, state) = redirect_and_state(authorization);
    format!("{redirect}?code=c&state={state}")
}

fn param(url: &str, wanted: &str) -> String {
    let url = Url::parse(url).unwrap();
    let mut pairs = url.query_pairs();
    let found = pairs.find(|(name, _)| name == wanted);
    found.unwrap().1.into_owned()
}

fn redirect_and_state(authorization: &str) -> (String, String) {
    (
        param(authorization, "redirect_uri"),
        param(authorization, "state"),
    )
}

/// The part of one scenario's steps that is compared.
async fn play(scenario: &Value) -> Value {
    let world = world(scenario["fake"].clone()).await;
    let base = world.fake.base();
    let other = Fake::lock(&world.fake.base).1.clone();
    let mut described = scenario["server"].clone();
    let mut url = format!("{base}/mcp");
    let mut authorization = String::new();
    let mut secrets: Vec<(String, &str)> = Vec::new();
    let mut results: Vec<Value> = Vec::new();
    let failed = |failure: Failure| match failure.untrusted {
        true => json!({ "error": failure.detail, "untrusted": true }),
        false => json!({ "error": failure.detail }),
    };
    for step in scenario["steps"].as_array().unwrap() {
        let (kind, argument) = match step.as_str() {
            Some(kind) => (kind.to_owned(), Value::Null),
            None => {
                let (kind, argument) = step.as_object().unwrap().iter().next().unwrap();
                (kind.clone(), argument.clone())
            }
        };
        let server = world.server(&described, &url);
        let oauth = &world.oauth;
        match kind.as_str() {
            "server" => described = argument,
            "url" => url = world.fake.filled(argument.as_str().unwrap()),
            "fake" => {
                let mut served = Fake::lock(&world.fake.served);
                for (key, value) in argument.as_object().unwrap() {
                    served[key] = value.clone();
                }
            }
            "status" => results.push(json!(status(oauth, &server).await)),
            "holdsToken" => results.push(json!(oauth.holds_token(&server).await)),
            "accessToken" => {
                let refused = argument.as_str().map(Secret::new);
                let token = oauth.access_token(&server, refused.as_ref()).await;
                results.push(json!(token.as_ref().map(Secret::reveal)));
            }
            "signOut" => results.push(match oauth.sign_out(&server, || {}).await {
                Ok(()) => json!("ok"),
                Err(failure) => failed(failure),
            }),
            "start" => results.push(match oauth.start(&server).await {
                Ok(started) => {
                    let redirect = Url::parse(&param(&started, "redirect_uri")).unwrap();
                    secrets.push((redirect.port().unwrap().to_string(), "PORT"));
                    secrets.push((param(&started, "state"), "STATE"));
                    secrets.push((param(&started, "code_challenge"), "CHALLENGE"));
                    authorization.clone_from(&started);
                    json!({ "authorizationUrl": started })
                }
                Err(failure) => failed(failure),
            }),
            "complete" => {
                let (redirect, state) = redirect_and_state(&authorization);
                let pasted = match argument.as_str().unwrap() {
                    "approved" => approved(&authorization),
                    text => text
                        .replace("BARE_REDIRECT", &redirect.replace("http://", ""))
                        .replace("REDIRECT", &redirect)
                        .replace("STATE", &state),
                };
                let before = Fake::lock(&world.fake.requests).len();
                results.push(match oauth.complete(&server, &pasted).await {
                    Ok(()) => json!("ok"),
                    Err(failure) => failed(failure),
                });
                // The verifier is checked against the challenge, then named.
                let challenge = param(&authorization, "code_challenge");
                for request in &mut Fake::lock(&world.fake.requests)[before..] {
                    let fields = request["body"].as_array_mut();
                    for field in fields.into_iter().flatten() {
                        if field[0] == "code_verifier" {
                            let verifier = field[1].as_str().unwrap();
                            let digest = Sha256::digest(verifier.as_bytes());
                            assert_eq!(URL_SAFE_NO_PAD.encode(digest), challenge);
                            field[1] = json!("VERIFIER");
                        }
                    }
                }
            }
            other => panic!("unknown step {other}"),
        }
    }
    world.oauth.stop().await;
    let requests = Fake::lock(&world.fake.requests).clone();
    let mut text = json!({ "results": results, "requests": requests }).to_string();
    for (secret, name) in &secrets {
        text = text.replace(secret.as_str(), name);
    }
    for (address, name) in [(&base, "BASE"), (&other, "OTHER")] {
        let encoded: String = url::form_urlencoded::byte_serialize(address.as_bytes()).collect();
        text = text.replace(address.as_str(), name).replace(&encoded, name);
    }
    // The port of a redirect nobody listens on, also of a start that failed.
    let port = regex::Regex::new(r"127\.0\.0\.1(:|%3A)\d+(/|%2F)callback").unwrap();
    let text = port.replace_all(&text, "127.0.0.1${1}PORT${2}callback");
    serde_json::from_str(&text).unwrap()
}

/// `McpClientOAuth.status`, as the list of servers asks it in its steps.
async fn status(oauth: &Arc<OAuth>, server: &McpServer) -> &'static str {
    if oauth.access_token(server, None).await.is_some() {
        return "signedIn";
    }
    if oauth.offers_sign_in(server).await {
        return "signedOut";
    }
    let url = Url::parse(grant::url_of(server).unwrap()).unwrap();
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::at(NOW));
    match Outbound::default().reach(&url, &clock).await {
        Reach::Answered => "noSignIn",
        _ => "unreachable",
    }
}

#[tokio::test]
async fn sends_and_answers_what_upstream_does() {
    let scenarios: Vec<Value> =
        serde_json::from_str(include_str!("../../tests/upstream/oauth-scenarios.json")).unwrap();
    let recorded: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/wire/oauth.json")).unwrap();
    assert_eq!(recorded.as_object().unwrap().len(), scenarios.len());
    let mut wrong = String::new();
    for scenario in &scenarios {
        let name = scenario["name"].as_str().unwrap();
        let ours = play(scenario).await;
        let theirs = &recorded[name];
        for part in ["results", "requests"] {
            let (ours, theirs) = (ours[part].as_array(), theirs[part].as_array());
            let (ours, theirs) = (ours.unwrap(), theirs.unwrap());
            let at = (0..ours.len().max(theirs.len())).find(|&at| ours.get(at) != theirs.get(at));
            if let Some(at) = at {
                let (ours, theirs) = (ours.get(at), theirs.get(at));
                writeln!(
                    wrong,
                    "{name}: {part}[{at}]\n  talia    {ours:?}\n  upstream {theirs:?}"
                )
                .unwrap();
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

const LONG_LIVED: &str = r#"{"access_token": "first", "expires_in": 3600, "refresh_token": "r"}"#;

fn served(authorization_code: &str) -> Value {
    json!({
        "documents": {
            "/.well-known/oauth-authorization-server": {
                "issuer": "BASE",
                "authorization_endpoint": "BASE/authorize",
                "token_endpoint": "BASE/token",
                "registration_endpoint": "BASE/register",
            },
        },
        "challenge": null,
        "register": { "status": 201, "body": { "client_id": "registered" } },
        "authorization_code": {
            "status": 200,
            "body": serde_json::from_str::<Value>(authorization_code).unwrap(),
        },
        "refresh_token": {
            "status": 200,
            "body": { "access_token": "second", "expires_in": 3600, "refresh_token": "r2" },
        },
    })
}

/// A token that is due at once.
const SHORT: &str = r#"{"access_token": "first", "expires_in": 60, "refresh_token": "r"}"#;

fn hold(fake: &Fake) -> Arc<(Semaphore, Semaphore)> {
    let held = Arc::new((Semaphore::new(0), Semaphore::new(0)));
    *Fake::lock(&fake.held) = Some(Arc::clone(&held));
    held
}

#[tokio::test]
async fn a_refresh_is_saved_though_whoever_asked_has_gone() {
    let world = world(served(SHORT)).await;
    let server = world.plain("logs");
    world.sign_in(&server).await;
    let held = hold(&world.fake);
    let asked = {
        let (oauth, server) = (Arc::clone(&world.oauth), server.clone());
        tokio::spawn(async move { oauth.access_token(&server, None).await })
    };
    held.0.acquire().await.unwrap().forget();
    asked.abort();
    assert!(asked.await.unwrap_err().is_cancelled());
    held.1.add_permits(1);
    world.oauth.stop().await;
    // A client that starts anew reads what was saved, and asks nothing.
    let requests = Fake::lock(&world.fake.requests).len();
    let again = client(world.state.path(), &world.clock);
    let token = again.access_token(&server, None).await.unwrap();
    assert_eq!(token.reveal(), "second");
    assert_eq!(Fake::lock(&world.fake.requests).len(), requests);
}

#[tokio::test]
async fn a_finished_sign_in_is_saved_though_whoever_asked_has_gone() {
    let world = world(served(LONG_LIVED)).await;
    let server = world.plain("logs");
    let authorization = world.oauth.start(&server).await.unwrap();
    let pasted = approved(&authorization);
    // Polled until the work is in its own task, then dropped.
    {
        let finishing = world.oauth.complete(&server, &pasted);
        tokio::pin!(finishing);
        assert!(futures_util::poll!(&mut finishing).is_pending());
    }
    world.oauth.stop().await;
    let again = client(world.state.path(), &world.clock);
    assert!(again.holds_token(&server).await);
}

#[cfg(unix)]
#[tokio::test]
async fn a_grant_is_a_file_only_its_owner_can_read() {
    use std::os::unix::fs::PermissionsExt as _;

    let world = world(served(LONG_LIVED)).await;
    let server = world.plain("logs");
    world.sign_in(&server).await;
    world.sign_in(&world.plain("mail")).await;
    let secrets = world.state.path().join("secrets");
    let mode = |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode();
    assert_eq!(mode(&secrets) & 0o777, 0o700);
    let files: Vec<_> = std::fs::read_dir(&secrets)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    // One per server, so saving one never touches another's.
    assert_eq!(files.len(), 2, "{files:?}");
    for file in &files {
        assert_eq!(mode(file) & 0o777, 0o600, "{file:?}");
    }
    assert_eq!(world.oauth.sign_out(&server, || {}).await, Ok(()));
    assert!(!world.oauth.holds_token(&server).await);
    assert!(world.oauth.holds_token(&world.plain("mail")).await);
    world.oauth.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_rotated_grant_that_cannot_be_saved_is_still_used() {
    use std::os::unix::fs::PermissionsExt as _;

    let world = world(served(SHORT)).await;
    let server = world.plain("logs");
    world.sign_in(&server).await;
    // A folder where the file belongs: nothing can be renamed onto it.
    let secrets = world.state.path().join("secrets");
    let file = std::fs::read_dir(&secrets)
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let kept = std::fs::read(file.path()).unwrap();
    let held = hold(&world.fake);
    let asked = {
        let (oauth, server) = (Arc::clone(&world.oauth), server.clone());
        tokio::spawn(async move { oauth.access_token(&server, None).await })
    };
    held.0.acquire().await.unwrap().forget();
    std::fs::remove_file(file.path()).unwrap();
    std::fs::create_dir(file.path()).unwrap();
    held.1.add_permits(1);
    *Fake::lock(&world.fake.held) = None;
    let token = asked.await.unwrap().unwrap();
    assert_eq!(token.reveal(), "second");
    let requests = Fake::lock(&world.fake.requests).len();
    let token = world.oauth.access_token(&server, None).await.unwrap();
    assert_eq!(token.reveal(), "second");
    assert_eq!(Fake::lock(&world.fake.requests).len(), requests);
    // Saved as soon as it can be.
    std::fs::remove_dir(file.path()).unwrap();
    std::fs::write(file.path(), kept).unwrap();
    std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600)).unwrap();
    world.oauth.access_token(&server, None).await.unwrap();
    let saved = std::fs::read_to_string(file.path()).unwrap();
    assert!(saved.contains("\"second\""), "the rotated grant is saved");
    world.oauth.stop().await;
}

#[tokio::test]
async fn a_sign_out_during_a_slow_exchange_wins() {
    let world = world(served(SHORT)).await;
    let server = world.plain("logs");
    world.sign_in(&server).await;
    let held = hold(&world.fake);
    let refreshing = {
        let (oauth, server) = (Arc::clone(&world.oauth), server.clone());
        tokio::spawn(async move { oauth.access_token(&server, None).await })
    };
    held.0.acquire().await.unwrap().forget();
    let leaving = {
        let (oauth, server) = (Arc::clone(&world.oauth), server.clone());
        tokio::spawn(async move { oauth.sign_out(&server, || {}).await })
    };
    held.1.add_permits(1);
    refreshing.await.unwrap().unwrap();
    leaving.await.unwrap().unwrap();
    assert!(!world.oauth.holds_token(&server).await);
    assert!(world.oauth.access_token(&server, None).await.is_none());
    world.oauth.stop().await;
}

#[tokio::test]
async fn two_refreshes_at_once_ask_the_server_once() {
    let world = world(served(SHORT)).await;
    let server = world.plain("logs");
    world.sign_in(&server).await;
    let before = Fake::lock(&world.fake.requests).len();
    let held = hold(&world.fake);
    let ask = || {
        let (oauth, server) = (Arc::clone(&world.oauth), server.clone());
        tokio::spawn(async move { oauth.access_token(&server, None).await })
    };
    let (one, other) = (ask(), ask());
    held.0.acquire().await.unwrap().forget();
    // Two are let through: a second request would be answered, and counted.
    held.1.add_permits(2);
    for asked in [one, other] {
        assert_eq!(asked.await.unwrap().unwrap().reveal(), "second");
    }
    assert_eq!(Fake::lock(&world.fake.requests).len(), before + 1);
    world.oauth.stop().await;
}

#[tokio::test]
async fn a_sign_out_during_a_code_exchange_wins() {
    let world = world(served(LONG_LIVED)).await;
    let server = world.plain("logs");
    let pasted = approved(&world.oauth.start(&server).await.unwrap());
    let held = hold(&world.fake);
    let finishing = {
        let (oauth, server) = (Arc::clone(&world.oauth), server.clone());
        tokio::spawn(async move { oauth.complete(&server, &pasted).await })
    };
    held.0.acquire().await.unwrap().forget();
    world.oauth.sign_out(&server, || {}).await.unwrap();
    held.1.add_permits(1);
    let refused = finishing.await.unwrap().unwrap_err();
    assert_eq!(refused.detail, "Start the sign-in to logs again.");
    assert!(!world.oauth.holds_token(&server).await);
    world.oauth.stop().await;
}

#[tokio::test]
async fn a_sign_out_goes_on_though_whoever_asked_has_gone() {
    let world = world(served(LONG_LIVED)).await;
    let server = world.plain("logs");
    world.sign_in(&server).await;
    let done = Arc::new(AtomicBool::new(false));
    {
        let done = Arc::clone(&done);
        let leaving = world
            .oauth
            .sign_out(&server, move || done.store(true, Ordering::Relaxed));
        tokio::pin!(leaving);
        assert!(futures_util::poll!(&mut leaving).is_pending());
    }
    world.oauth.stop().await;
    assert!(done.load(Ordering::Relaxed));
    assert!(!world.oauth.holds_token(&server).await);
}

#[tokio::test]
async fn the_challenge_is_asked_for_as_anything() {
    let mut served = served(LONG_LIVED);
    served["documents"] = json!({});
    let world = world(served).await;
    assert!(!world.oauth.offers_sign_in(&world.plain("logs")).await);
    assert_eq!(*Fake::lock(&world.fake.probes), [Some("*/*".to_owned())]);
}

#[test]
fn any_lifetime_makes_a_wait_of_a_day_at_most() {
    let day = Duration::from_secs(86_400);
    for due in [1e300, f64::INFINITY, f64::MAX] {
        assert_eq!(background_wait(due), day);
    }
    assert_eq!(background_wait(-1.0), Duration::from_secs(60));
    assert_eq!(background_wait(f64::NAN), Duration::from_secs(60));
}

#[tokio::test]
async fn an_idle_sign_in_is_refreshed_ahead_of_its_expiry() {
    let world = world(served(LONG_LIVED)).await;
    let server = world.plain("logs");
    world.sign_in(&server).await;
    let held = hold(&world.fake);
    // Five minutes before the hour is over, and nobody has asked.
    world.clock.advance(Duration::from_secs(55 * 60 - 1)).await;
    assert_eq!(held.0.available_permits(), 0);
    let advancing = world.clock.advance(Duration::from_secs(1));
    let refreshed = async {
        held.0.acquire().await.unwrap().forget();
        held.1.add_permits(1);
    };
    tokio::join!(advancing, refreshed);
    world.oauth.stop().await;
    let again = client(world.state.path(), &world.clock);
    let token = again.access_token(&server, None).await.unwrap();
    assert_eq!(token.reveal(), "second");
}

#[tokio::test]
async fn an_old_started_sign_in_is_not_finished() {
    let world = world(served(LONG_LIVED)).await;
    let server = world.plain("logs");
    let first = world.oauth.start(&server).await.unwrap();
    let second = world.oauth.start(&server).await.unwrap();
    let again = fail("Start the sign-in to logs again.");
    // A newer start wins over an older one.
    let stale = world.oauth.complete(&server, &approved(&first)).await;
    assert!(
        stale
            .unwrap_err()
            .detail
            .contains("isn't from this sign-in")
    );
    world.clock.advance(Duration::from_secs(10 * 60 + 1)).await;
    let late = world.oauth.complete(&server, &approved(&second)).await;
    assert_eq!(late, Err(again));
    assert!(!world.oauth.holds_token(&server).await);
    world.oauth.stop().await;
}
