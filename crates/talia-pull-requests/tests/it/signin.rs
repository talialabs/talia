//! Signing in with a code, against what upstream's server did with the same
//! made-up GitHub (`upstream/signin.mjs`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::Want;
use talia_kernel::{Cause, SignInStore};
use talia_prims::Clock;
use talia_prims::clock::Sleep;
use talia_pull_requests::github::{
    AppConfig, Context, GhProcess, GitHub, GitHubConfig, HostSettings, Method, RestRequest,
};
use talia_pull_requests::{Listing, SignIn};
use talia_shell::ProjectShells;
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

use crate::branch::git_driver;
use crate::fake::{Answer, Fake};
use crate::list::{Projects, project};

/// The settings' sign-ins, held in memory.
#[derive(Default)]
pub struct Store(Mutex<Map<String, Value>>);

impl Store {
    /// Signed in to github.com with `token`.
    pub fn signed_in(token: &str) -> Self {
        let store = Self::default();
        let session = json!({ "accessToken": token }).to_string();
        store.held().insert("github.com".to_owned(), session.into());
        store
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Map<String, Value>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl HostSettings for Store {
    fn github(&self) -> (Value, Value) {
        (json!({ "signIns": self.held().clone() }), Value::Null)
    }
}

#[async_trait]
impl SignInStore for Store {
    async fn save_sign_in(
        &self,
        kind: &str,
        host: &str,
        session: Option<String>,
        replacing: Option<String>,
    ) -> Result<Option<String>, Cause> {
        assert_eq!(kind, "github");
        let mut held = self.held();
        let saved =
            |held: &Map<String, Value>| held.get(host).and_then(Value::as_str).map(str::to_owned);
        if replacing.is_none() || saved(&held) == replacing {
            match session {
                Some(session) => held.insert(host.to_owned(), session.into()),
                None => held.remove(host),
            };
        }
        Ok(saved(&held))
    }
}

/// A clock whose short sleeps, the waits between two polls, end when the test
/// lets them; the long ones, request deadlines, never do.
struct Polls {
    clock: talia_prims::ManualClock,
    allowed: Arc<Semaphore>,
}

impl Clock for Polls {
    fn now_millis(&self) -> i64 {
        self.clock.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.clock.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration >= Duration::from_secs(10) {
            return Box::pin(std::future::pending());
        }
        let allowed = Arc::clone(&self.allowed);
        Box::pin(async move {
            if let Ok(poll) = allowed.acquire().await {
                poll.forget();
            }
        })
    }
}

struct Signing {
    fake: Fake,
    store: Arc<Store>,
    allowed: Arc<Semaphore>,
    github: GitHub,
    sign_in: SignIn,
}

async fn signing() -> anyhow::Result<Signing> {
    let fake = Fake::start().await?;
    let store = Arc::new(Store::default());
    let allowed = Arc::new(Semaphore::new(0));
    let clock = Polls {
        clock: fake.clock.clone(),
        allowed: Arc::clone(&allowed),
    };
    let base = fake.base.clone();
    let github = GitHub::new(GitHubConfig {
        gh: GhProcess {
            program: fake.dir.path().join("gh").into(),
            env: fake.env(),
            cwd: fake.dir.path().to_owned(),
        },
        clock: Arc::new(clock),
        settings: store.clone(),
        endpoints: Arc::new(fake.endpoints()),
    })
    .with_app(AppConfig {
        client_id: "Iv-made-up".to_owned(),
        store: store.clone(),
        web: Arc::new(move |_| base.clone()),
    });
    Ok(Signing {
        sign_in: SignIn::new(github.clone()),
        fake,
        store,
        allowed,
        github,
    })
}

fn queue(fake: &Fake, requests: &[Value]) {
    for request in requests {
        let status = request["status"].as_u64().unwrap();
        fake.server.queue(Answer {
            status: u16::try_from(status).unwrap(),
            headers: Vec::new(),
            body: match &request["reply"] {
                Value::Null => String::new(),
                reply => reply.to_string(),
            },
        });
    }
}

/// Method, path, form and authorization of each request.
fn asked(requests: &[Value]) -> Vec<Value> {
    requests
        .iter()
        .map(|request| {
            json!([
                request["method"],
                request["path"],
                request["form"],
                request["authorization"]
            ])
        })
        .collect()
}

fn seen(fake: &Fake) -> Vec<Value> {
    let form = |body: &str| {
        let fields: Map<String, Value> = url::form_urlencoded::parse(body.as_bytes())
            .map(|(name, value)| (name.into_owned(), Value::String(value.into_owned())))
            .collect();
        Value::Object(fields)
    };
    fake.server
        .take_seen()
        .into_iter()
        .map(|seen| {
            let body = seen.body.as_str().map_or_else(String::new, str::to_owned);
            let posted = seen.path.starts_with("/login/");
            json!([
                seen.method,
                seen.path,
                if posted { form(&body) } else { Value::Null },
                seen.header("authorization")
            ])
        })
        .collect()
}

#[tokio::test]
async fn signing_in_answers_as_upstream_does() -> anyhow::Result<()> {
    let recorded: Vec<Value> =
        serde_json::from_str(include_str!("../upstream/expected/signin.json"))?;
    let signing = signing().await?;
    let fake = &signing.fake;
    for case in &recorded {
        let name = case["name"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        let requests = case["requests"].as_array().unwrap();
        let input = &case["input"];
        queue(fake, requests);
        let polls = requests
            .iter()
            .filter(|request| request["path"] == "/login/oauth/access_token")
            .count();
        signing.allowed.add_permits(polls);
        let sign_in = &signing.sign_in;
        let answer = match method {
            "sourceControl.signInStart" => sign_in.start(input).await.map(|mut prompt| {
                prompt["expiresAt"] = json!("{expiresAt}");
                prompt
            }),
            "sourceControl.signInWait" => sign_in.wait(input).await,
            "sourceControl.signInCancel" => sign_in.cancel(input).await,
            "sourceControl.appAccess" => Ok(sign_in.access(input).await),
            "sourceControl.starred" => {
                let context = Context::new("github.com", "isStarred").interactive(true);
                let request = RestRequest::get("user/starred/octo/named");
                let done = signing.github.rest(&context, request).await;
                Ok(json!(done.is_ok()))
            }
            other => panic!("{other}"),
        };
        let answer = match answer {
            Ok(done) => json!({ "ok": done }),
            Err(error) => json!({ "error": error }),
        };
        assert_eq!(answer, case["answer"], "{name}");
        assert_eq!(seen(fake), asked(requests), "{name}");
        assert!(!fake.server.drop_queued(), "{name}");
    }
    // The last approved sign-in is what stays saved, and no other.
    let saved = signing.store.held().clone();
    let session: Value = serde_json::from_str(saved["github.com"].as_str().unwrap())?;
    assert_eq!(session["accessToken"], "app-access");
    assert_eq!(session["refreshToken"], "app-refresh");
    Ok(())
}

/// The settings, which cannot be written the first two times.
struct Unwritten {
    held: Arc<Store>,
    tried: AtomicUsize,
}

impl HostSettings for Unwritten {
    fn github(&self) -> (Value, Value) {
        self.held.github()
    }
}

#[async_trait]
impl SignInStore for Unwritten {
    async fn save_sign_in(
        &self,
        kind: &str,
        host: &str,
        session: Option<String>,
        replacing: Option<String>,
    ) -> Result<Option<String>, Cause> {
        if self.tried.fetch_add(1, Ordering::SeqCst) < 2 {
            return Err(talia_kernel::cause("the disk is full"));
        }
        self.held.save_sign_in(kind, host, session, replacing).await
    }
}

/// Upstream saves a refreshed sign-in three times, 250 ms apart: the old pair
/// is retired, so an unsaved one is lost with the process.
#[tokio::test]
async fn a_refreshed_sign_in_is_saved_again_after_a_pause() -> anyhow::Result<()> {
    let fake = Fake::start().await?;
    let store = Arc::new(Unwritten {
        held: Arc::new(Store::default()),
        tried: AtomicUsize::new(0),
    });
    let stale = json!({
        "accessToken": "old-token",
        "accessTokenExpiresAt": 0,
        "refreshToken": "old-refresh",
    });
    let stale = Value::String(stale.to_string());
    store.held.held().insert("github.com".to_owned(), stale);
    let allowed = Arc::new(Semaphore::new(0));
    let clock = Polls {
        clock: fake.clock.clone(),
        allowed: Arc::clone(&allowed),
    };
    let base = fake.base.clone();
    let github = GitHub::new(GitHubConfig {
        gh: GhProcess {
            program: fake.dir.path().join("gh").into(),
            env: fake.env(),
            cwd: fake.dir.path().to_owned(),
        },
        clock: Arc::new(clock),
        settings: store.clone(),
        endpoints: Arc::new(fake.endpoints()),
    })
    .with_app(AppConfig {
        client_id: "Iv-made-up".to_owned(),
        store: store.clone(),
        web: Arc::new(move |_| base.clone()),
    });
    fake.server.queue(Answer::ok(&json!({
        "access_token": "new-token",
        "refresh_token": "new-refresh",
        "expires_in": 28_800,
    })));

    let refreshing = tokio::spawn(async move {
        let credential = github.app_credential("github.com").await;
        credential.is_ok_and(|credential| credential.is_some())
    });
    // Each try after the first waits for its pause.
    for tried in 1..=2 {
        while store.tried.load(Ordering::SeqCst) < tried {
            tokio::task::yield_now().await;
        }
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
        assert_eq!(store.tried.load(Ordering::SeqCst), tried);
        allowed.add_permits(1);
    }
    assert!(refreshing.await?);
    assert_eq!(store.tried.load(Ordering::SeqCst), 3);
    let saved = store.held.held()["github.com"].to_string();
    assert!(saved.contains("new-refresh"), "{saved}");
    Ok(())
}

/// A write another server's client asks for as one account goes out as that
/// account: the app's only where it is known to reach the repository, and
/// never handed on to the other login when GitHub refuses it.
#[tokio::test]
async fn a_checked_write_is_sent_as_the_account_it_was_checked_as() -> anyhow::Result<()> {
    let everywhere = json!([{ "account": { "login": "Acme" }, "repository_selection": "all" }]);
    for (installed, account, other, token) in [
        (json!([]), "2", "1", "Bearer test-token"),
        (everywhere, "1", "2", "Bearer app-token"),
    ] {
        let signing = signing().await?;
        let session = json!({ "accessToken": "app-token" }).to_string();
        let session = Value::String(session);
        signing
            .store
            .held()
            .insert("github.com".to_owned(), session);
        let fake = &signing.fake;
        let shells: Arc<dyn ProjectShells> = Arc::new(Projects(vec![project("app", "Acme/App")?]));
        let listing = Listing::new(
            signing.github.clone(),
            git_driver(fake.dir.path()),
            Want::ready(shells),
            Arc::new(fake.clock.clone()),
        )
        .with_sign_in(Arc::new(signing.sign_in));
        let user = json!({ "id": account.parse::<u64>()?, "login": "octo" });
        fake.server
            .queue(Answer::ok(&json!({ "installations": installed })));
        fake.server.queue(Answer::ok(&user));
        let input = |expected: &str| {
            json!({
                "projectId": "app",
                "host": "github.com",
                "repository": "Acme/App",
                "number": 7,
                "expectedAccountId": expected,
            })
        };

        assert!(listing.verify_route(&input(other)).await.is_err());
        let route = listing.verify_route(&input(account)).await;
        let route = route.ok().flatten().expect("the account was verified");
        fake.server.take_seen();
        fake.server.queue(Answer {
            status: 404,
            headers: Vec::new(),
            body: json!({ "message": "Not Found" }).to_string(),
        });
        let context = Context::new("github.com", "addComment").repository("Acme/App");
        let request = RestRequest::new(Method::POST, "repos/Acme/App/issues/7/comments")
            .body(json!({ "body": "Thanks" }));
        let sent = route.keep(signing.github.rest(&context, request)).await;
        assert!(sent.is_err());

        let sent: Vec<_> = fake
            .server
            .take_seen()
            .into_iter()
            .map(|seen| seen.header("authorization").unwrap_or_default().to_owned())
            .collect();
        assert_eq!(sent, [token], "{account}");
    }
    Ok(())
}

#[tokio::test]
async fn the_apps_sign_in_follows_a_pull_requests_changes() -> anyhow::Result<()> {
    let signing = signing().await?;
    let github = &signing.github;
    let (changed, mut changes) = mpsc::channel(16);
    let follow = || {
        let stop = CancellationToken::new();
        github.follow_pull_request("github.com", "acme/app", 7, changed.clone(), stop)
    };
    // Without the app's sign-in there is no stream to ask for.
    follow().await;
    assert_eq!(signing.fake.server.seen().len(), 0);

    let session = json!({
        "accessToken": "app-token", "accessTokenExpiresAt": null,
        "refreshToken": null, "refreshTokenExpiresAt": null,
    });
    let session = Value::String(session.to_string());
    signing
        .store
        .held()
        .insert("github.com".to_owned(), session);
    let server = &signing.fake.server;
    let events = format!("{}/stream", signing.fake.base);
    server.queue(Answer::ok(&json!({ "id": 5, "events_url": events })));
    let answer = |status, body: &str| Answer {
        status,
        headers: Vec::new(),
        body: body.to_owned(),
    };
    server.queue(answer(
        200,
        ": keep-alive\n\nevent: message\ndata: {}\n\n\
         event: github.stream.end\ndata: {\"outcome\":\"subscription_ended\"}\n\n",
    ));
    server.queue(answer(204, ""));
    // The subscription expired, so another is asked for: the account's limit.
    server.queue(answer(422, r#"{"message":"limit"}"#));
    // The wait before asking again.
    signing.allowed.add_permits(1);
    follow().await;

    let seen = server.take_seen();
    let asked: Vec<_> = seen
        .iter()
        .map(|seen| format!("{} {}", seen.method, seen.path))
        .collect();
    assert_eq!(
        asked,
        [
            "POST /event-subscriptions",
            "GET /stream",
            "DELETE /event-subscriptions/5",
            "POST /event-subscriptions",
        ]
    );
    assert_eq!(
        seen[0].body["resource_url"],
        "https://github.com/acme/app/pull/7"
    );
    assert_eq!(
        seen[0].body["event_types"].as_array().map(Vec::len),
        Some(5)
    );
    assert_eq!(seen[1].header("authorization"), Some("Bearer app-token"));
    assert_eq!(seen[1].header("accept"), Some("text/event-stream"));
    // The opening, then the one event.
    assert!(changes.try_recv().is_ok() && changes.try_recv().is_ok());
    assert!(changes.try_recv().is_err());

    // The refusal holds for a while.
    follow().await;
    assert_eq!(server.seen().len(), 0);
    Ok(())
}
