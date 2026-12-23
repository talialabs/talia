//! A `gh` of our own and a local server in GitHub's place.

#![allow(dead_code, reason = "each module of tests uses a part")]

use std::collections::VecDeque;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex, PoisonError};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::{Value, json};
use talia_prims::ManualClock;
use talia_pull_requests::github::{
    Endpoints, GhProcess, GitHub, GitHubConfig, HostSettings, NoSettings,
};
use tokio::sync::oneshot;

/// The clock's start in every test, as in the recorders.
pub const NOW: i64 = 1_700_000_000_000;

/// Answers `gh auth token` with `TOKEN` for the active login `octo`, and for no
/// other host or login. Every run is noted in `calls`.
const GH: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/calls"
case "$1 $2" in
  "auth token")
    [ -f "$here/signed-out" ] && { echo "no oauth token found" >&2; exit 1; }
    echo test-token ;;
  "config get") echo octo ;;
  *) exit 1 ;;
esac
"#;

/// `gh` with a token of each login, `token-<login>`, `octo` the active one.
pub const GH_OF_MANY: &str = r#"#!/bin/sh
case "$1 $2" in
  "auth token")
    case "$*" in
      *"--user "*) for last; do :; done; echo "token-$last" ;;
      *) echo token-octo ;;
    esac ;;
  "config get") echo octo ;;
  *) exit 1 ;;
esac
"#;

/// The logins Settings choose for repositories of github.com, and none for the
/// host.
#[derive(Clone, Default)]
pub struct Chosen(Arc<Mutex<Value>>);

impl Chosen {
    pub fn choose(&self, repositories: Value) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = repositories;
    }
}

impl HostSettings for Chosen {
    fn github(&self) -> (Value, Value) {
        let repositories = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let host = json!({ "repositories": *repositories });
        (json!({ "hosts": { "github.com": host } }), Value::Null)
    }
}

#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    pub fn ok(body: &Value) -> Self {
        Self {
            status: 200,
            headers: Vec::new(),
            body: body.to_string(),
        }
    }

    /// The `{status, headers, body}` of a recorded step.
    pub fn recorded(value: &Value) -> Self {
        let headers = value["headers"].as_object().into_iter().flatten();
        Self {
            status: value["status"].as_u64().unwrap_or(200) as u16,
            headers: headers
                .map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_owned()))
                .collect(),
            body: value["body"].as_str().unwrap_or_default().to_owned(),
        }
    }
}

/// A request as the server saw it.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(key, _)| key == name);
        found.map(|(_, value)| value.as_str())
    }

    /// The login whose token [`GH_OF_MANY`] gave it.
    pub fn login(&self) -> &str {
        let sent = self.header("authorization").unwrap_or_default();
        sent.strip_prefix("Bearer token-").unwrap_or(sent)
    }

    /// The name of its query, or its path.
    pub fn operation(&self) -> &str {
        operation(&self.path, &self.body)
    }
}

/// The name of a request's query, or its path.
pub fn operation<'a>(path: &'a str, body: &'a Value) -> &'a str {
    let Some(query) = body["query"].as_str() else {
        return path;
    };
    let name = query.split(['(', '{']).next().unwrap_or_default();
    name.split_whitespace().last().unwrap_or_default()
}

type Handler = Box<dyn FnMut(&Seen) -> Option<Answer> + Send>;

#[derive(Default)]
struct Log {
    seen: Vec<Seen>,
    queued: VecDeque<Answer>,
    handler: Option<Handler>,
    holds: Vec<Hold>,
}

struct Hold {
    of: Box<dyn Fn(&Seen) -> bool + Send>,
    arrived: oneshot::Sender<()>,
    go: oneshot::Receiver<()>,
}

/// An answer the server keeps back until it is let go.
pub struct Held {
    /// Done once the request is in.
    pub arrived: oneshot::Receiver<()>,
    go: oneshot::Sender<()>,
}

impl Held {
    pub fn release(self) {
        let _ = self.go.send(());
    }
}

#[derive(Clone, Default)]
pub struct Server(Arc<Mutex<Log>>);

impl Server {
    fn log(&self) -> std::sync::MutexGuard<'_, Log> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The answer to the next request no handler answers.
    pub fn queue(&self, answer: Answer) {
        self.log().queued.push_back(answer);
    }

    /// Forgets what was queued and not asked for. True when anything was.
    pub fn drop_queued(&self) -> bool {
        let mut log = self.log();
        let left = !log.queued.is_empty();
        log.queued.clear();
        left
    }

    /// Keeps back the answer to the first request `of` picks.
    pub fn hold(&self, of: impl Fn(&Seen) -> bool + Send + 'static) -> Held {
        let (arrived, has_arrived) = oneshot::channel();
        let (go, gone) = oneshot::channel();
        self.log().holds.push(Hold {
            of: Box::new(of),
            arrived,
            go: gone,
        });
        Held {
            arrived: has_arrived,
            go,
        }
    }

    pub fn handle(&self, handler: impl FnMut(&Seen) -> Option<Answer> + Send + 'static) {
        self.log().handler = Some(Box::new(handler));
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.log().seen.clone()
    }

    pub fn take_seen(&self) -> Vec<Seen> {
        std::mem::take(&mut self.log().seen)
    }
}

async fn answer(State(server): State<Server>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 1 << 22).await.unwrap_or_default();
    let seen = Seen {
        method: parts.method.to_string(),
        path: parts
            .uri
            .path_and_query()
            .map(ToString::to_string)
            .unwrap_or_default(),
        headers: parts
            .headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or_default().to_owned()))
            .collect(),
        // A form, unlike JSON, stays the text it was.
        body: serde_json::from_slice(&body).unwrap_or_else(|_| match body.is_empty() {
            true => Value::Null,
            false => Value::String(String::from_utf8_lossy(&body).into_owned()),
        }),
    };
    let (answer, hold) = {
        let mut log = server.log();
        log.seen.push(seen.clone());
        let held = log.holds.iter().position(|hold| (hold.of)(&seen));
        let hold = held.map(|at| log.holds.remove(at));
        let handled = log.handler.as_mut().and_then(|handler| handler(&seen));
        (handled.or_else(|| log.queued.pop_front()), hold)
    };
    if let Some(hold) = hold {
        let _ = hold.arrived.send(());
        let _ = hold.go.await;
    }
    let answer = answer.unwrap_or_else(|| Answer {
        status: 599,
        headers: Vec::new(),
        body: json!({ "message": format!("no answer for {}", seen.path) }).to_string(),
    });
    let mut response = Response::builder().status(answer.status);
    for (name, value) in &answer.headers {
        response = response.header(name, value);
    }
    response.body(Body::from(answer.body)).unwrap_or_default()
}

/// The scripted world of one test.
pub struct Fake {
    pub dir: tempfile::TempDir,
    pub server: Server,
    pub base: String,
    pub clock: ManualClock,
}

impl Fake {
    pub async fn start() -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let gh = dir.path().join("gh");
        std::fs::write(&gh, GH)?;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755))?;
        let server = Server::default();
        let app = Router::new().fallback(answer).with_state(server.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Self {
            dir,
            server,
            base,
            clock: ManualClock::at(NOW),
        })
    }

    /// The environment of `gh`: nothing of the user's.
    pub fn env(&self) -> Vec<(OsString, OsString)> {
        let home = self.dir.path().as_os_str().to_owned();
        let mut path = home.clone();
        path.push(":/usr/bin:/bin");
        vec![
            ("PATH".into(), path),
            ("HOME".into(), home),
            ("DBUS_SESSION_BUS_ADDRESS".into(), "disabled:".into()),
        ]
    }

    pub fn endpoints(&self) -> impl Fn(&str) -> Endpoints + Send + Sync + use<> {
        let base = self.base.clone();
        move |_| Endpoints {
            rest: base.clone(),
            graphql: format!("{base}/graphql"),
        }
    }

    /// A client whose requests carry their host as the first path segment.
    pub fn github_by_host(&self) -> GitHub {
        let base = self.base.clone();
        self.github_at(move |host| Endpoints {
            rest: format!("{base}/{host}"),
            graphql: format!("{base}/{host}/graphql"),
        })
    }

    pub fn github(&self) -> GitHub {
        self.github_at(self.endpoints())
    }

    /// A client whose tokens come from `env`.
    pub fn github_with_env(&self, env: Vec<(OsString, OsString)>) -> GitHub {
        self.configured(env, self.endpoints())
    }

    fn github_at(&self, endpoints: impl Fn(&str) -> Endpoints + Send + Sync + 'static) -> GitHub {
        self.configured(self.env(), endpoints)
    }

    /// A client that asks for a repository as the login chosen for it.
    pub fn github_as(&self, chosen: &Chosen) -> anyhow::Result<GitHub> {
        let gh = self.dir.path().join("gh-of-many");
        std::fs::write(&gh, GH_OF_MANY)?;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755))?;
        Ok(GitHub::new(GitHubConfig {
            gh: GhProcess {
                program: gh.into(),
                env: self.env(),
                cwd: self.dir.path().to_owned(),
            },
            clock: Arc::new(self.clock.clone()),
            settings: Arc::new(chosen.clone()),
            endpoints: Arc::new(self.endpoints()),
        }))
    }

    fn configured(
        &self,
        env: Vec<(OsString, OsString)>,
        endpoints: impl Fn(&str) -> Endpoints + Send + Sync + 'static,
    ) -> GitHub {
        GitHub::new(GitHubConfig {
            gh: GhProcess {
                program: self.dir.path().join("gh").into(),
                env,
                cwd: self.dir.path().to_owned(),
            },
            clock: Arc::new(self.clock.clone()),
            settings: Arc::new(NoSettings),
            endpoints: Arc::new(endpoints),
        })
    }

    /// The arguments of every `gh` run.
    pub fn gh_calls(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }
}
