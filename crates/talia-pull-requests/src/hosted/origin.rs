//! Cursor Origin, over its REST API with the session of its own program,
//! `origin` (`OriginCli`, `OriginSourceControlProvider`). The Cursor agent and
//! its sign-in have no part in it. The token is read from what `origin` prints
//! and only ever written into a header to the API's own address.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use talia_prims::Clock;

use super::{Unanswered, Urls, transport_safe};
use crate::github::{Method, Transport};
use crate::origin;
use crate::remote::encode_component;
use crate::tool::Tool;

const API: &str = "https://api.cursor.com";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BYTES: usize = 8_000_000;
/// How often a repository is asked to be private, and how long apart.
const TRIES: usize = 3;
const APART: Duration = Duration::from_secs(1);

const PRIVATE_ONLY: &str = "Cursor Origin repositories are private. Choose private visibility.";
const MISNAMED: &str = "Specify an Origin repository as owner/name or name.";
const NAMELESS: &str =
    "This Cursor account has no Origin namespace. Claim one at cursor.com/codebase.";
const UNSURE: &str = "Cursor Origin gave no clear answer. The repository may already have been \
     made, where your Cursor team can see it; look at cursor.com/codebase before trying again.";

/// Why a request got no usable answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failed {
    /// No session to ask with: nothing was sent.
    Unsigned,
    /// An answer that is no success.
    Status(u16),
    /// Sent, and no answer that can be read.
    Unread,
}

#[derive(Clone)]
pub(crate) struct OriginCli {
    env: HashMap<String, String>,
    clock: Arc<dyn Clock>,
    http: Arc<Transport>,
    api: String,
}

/// The token for the requests of one operation, once it was needed.
#[derive(Default)]
struct Session(Option<HeaderValue>);

impl OriginCli {
    pub(crate) fn new(env: HashMap<String, String>, clock: Arc<dyn Clock>) -> Self {
        Self {
            env,
            clock,
            http: Arc::default(),
            api: API.to_owned(),
        }
    }

    /// Asks `api` in the place of Cursor's.
    pub(crate) fn set_api(&mut self, api: String) {
        self.api = api;
    }

    /// `origin auth token`, as the header that carries it.
    async fn token(&self, cwd: &str) -> Option<HeaderValue> {
        let tool = Tool {
            program: "origin",
            args: vec!["auth".into(), "token".into()],
            env: &self.env,
            set: &[("NO_COLOR", "1")],
            cwd,
            stdin: None,
            timeout: TIMEOUT,
            max_bytes: MAX_BYTES,
        };
        let output = tool.run(self.clock.as_ref()).await.ok()?;
        let token = talia_prims::js::trim(&output.stdout);
        if output.code != Some(0) || token.is_empty() {
            return None;
        }
        let mut value = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
        value.set_sensitive(true);
        Some(value)
    }

    async fn send(
        &self,
        token: HeaderValue,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Vec<u8>), Failed> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(AUTHORIZATION, token);
        if body.is_some() {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        let url = format!("{}{path}", self.api);
        let body = body.map(|body| body.to_string().into_bytes());
        // Upstream's client follows no redirect either.
        let sent = self
            .http
            .send_following(0, method, &url, headers, body, MAX_BYTES, None);
        let answer = talia_prims::timeout(self.clock.as_ref(), TIMEOUT, sent)
            .await
            .and_then(Result::ok)
            .filter(|answer| !answer.truncated)
            .ok_or(Failed::Unread)?;
        Ok((answer.status, answer.body))
    }

    /// One request, read. A token that is turned down may have been replaced by
    /// `origin auth login`: it is read again once.
    async fn api(
        &self,
        session: &mut Session,
        cwd: &str,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let mut answer = (401, Vec::new());
        for _ in 0..2 {
            if session.0.is_none() {
                session.0 = self.token(cwd).await;
            }
            let token = session.0.clone().ok_or(Failed::Unsigned)?;
            answer = self.send(token, method.clone(), path, body).await?;
            if answer.0 != 401 {
                break;
            }
            session.0 = None;
        }
        let (status, body) = answer;
        if !(200..300).contains(&status) {
            return Err(Failed::Status(status));
        }
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(json!({}));
        }
        serde_json::from_slice(&body).map_err(|_| Failed::Unread)
    }

    /// `getRepositoryCloneUrls`: where `asked`, a name or an address, is
    /// cloned from.
    pub(crate) async fn looked_up(&self, cwd: &str, asked: &str) -> Result<Urls, Unanswered> {
        let name = origin::parse_repository(asked);
        let name = name.ok_or_else(|| Unanswered::told(origin::MISNAMED))?;
        let path = origin::repository_path(&name).map_err(|_| Unanswered::default())?;
        let mut session = Session::default();
        let found = self.api(&mut session, cwd, Method::GET, &path, None);
        let found = found.await.map_err(|failed| match failed {
            Failed::Status(404) => Unanswered::not_found(&name),
            Failed::Status(403) => Unanswered::told(format!(
                "Your Cursor account does not have access to {} on Origin. Ask the repository \
                 owner for access and try again.",
                transport_safe(&name)
            )),
            _ => Unanswered::default(),
        })?;
        cloned_from(&found, &name).ok_or_else(Unanswered::default)
    }

    async fn namespace(&self, session: &mut Session, cwd: &str) -> Result<String, Unanswered> {
        let path = "/v1/origin/namespaces";
        let found = self.api(session, cwd, Method::GET, path, None).await;
        let found = found.map_err(|_| Unanswered::default())?;
        match personal(&found) {
            Some(Some(slug)) => Ok(slug),
            Some(None) => Err(Unanswered::told(NAMELESS)),
            None => Err(Unanswered::default()),
        }
    }

    /// The name that owns the account's own repositories (`personalNamespace`).
    pub(crate) async fn personal_namespace(&self, cwd: &str) -> Option<String> {
        self.namespace(&mut Session::default(), cwd).await.ok()
    }

    /// Cursor Origin's `createRepository`: the repository is made and then made
    /// private, since Origin shows a new one to the whole team. Both happen in
    /// a task of their own: a request is dropped when its client leaves, and a
    /// repository that is still to be made private must not be left then.
    pub(crate) async fn create(
        &self,
        cwd: &str,
        asked: &str,
        private: bool,
    ) -> Result<Urls, Unanswered> {
        if !private {
            return Err(Unanswered::told(PRIVATE_ONLY));
        }
        let parts: Vec<&str> = asked.split('/').collect();
        // `.` and `..` would name another address of the API.
        let unfit = |part: &&str| matches!(talia_prims::js::trim(part), "" | "." | "..");
        if parts.len() > 2 || parts.iter().any(unfit) {
            return Err(Unanswered::told(MISNAMED));
        }
        let mut session = Session::default();
        let (owner, name) = match parts[..] {
            [owner, name] => (owner.to_owned(), name),
            _ => (self.namespace(&mut session, cwd).await?, asked),
        };
        let (cli, cwd, name) = (self.clone(), cwd.to_owned(), name.to_owned());
        let made = tokio::spawn(async move { cli.make(session, &cwd, &owner, &name).await });
        made.await.unwrap_or_else(|_| Err(Unanswered::told(UNSURE)))
    }

    /// Makes `owner/name` and makes it private.
    async fn make(
        &self,
        mut session: Session,
        cwd: &str,
        owner: &str,
        name: &str,
    ) -> Result<Urls, Unanswered> {
        let session = &mut session;
        let repositories = format!("/v1/origin/repos/{}", encode_component(owner));
        let body = json!({ "name": name });
        let made = self.api(session, cwd, Method::POST, &repositories, Some(&body));
        let made = made.await.map_err(|failed| match failed {
            Failed::Unsigned => Unanswered::default(),
            Failed::Status(status) if (400..500).contains(&status) && status != 408 => {
                Unanswered::default()
            }
            Failed::Status(_) | Failed::Unread => Unanswered::told(UNSURE),
        })?;
        let full = format!("{owner}/{name}");
        cloned_from(&made, &full).ok_or_else(|| Unanswered::told(UNSURE))?;
        let path = format!("{repositories}/{}", encode_component(name));
        let hidden = self.make_private(session, cwd, &path, &full).await;
        hidden.ok_or_else(|| {
            // Whoever asked may have left.
            tracing::warn!("a new Cursor Origin repository could not be made private");
            Unanswered::told(format!(
                "Created {}, but could not make it private, so your Cursor team can still see it. \
                 Set it to private on cursor.com.",
                transport_safe(&full)
            ))
        })
    }

    async fn make_private(
        &self,
        session: &mut Session,
        cwd: &str,
        path: &str,
        full: &str,
    ) -> Option<Urls> {
        let body = json!({ "visibility": "private" });
        for tried in 1..=TRIES {
            let answer = self.api(session, cwd, Method::PATCH, path, Some(&body));
            match answer.await {
                // An answer may say that the change was not applied.
                Ok(answer)
                    if answer["visibility"]
                        .as_str()
                        .is_none_or(|it| it == "private") =>
                {
                    if let Some(urls) = cloned_from(&answer, full) {
                        return Some(urls);
                    }
                }
                Err(Failed::Unsigned | Failed::Status(401 | 429)) => return None,
                _ => {}
            }
            if tried < TRIES {
                self.clock.sleep(APART).await;
            }
        }
        None
    }
}

/// The slug of the first namespace of a person; `None` where this is no such
/// list.
fn personal(list: &Value) -> Option<Option<String>> {
    let list = list.as_object()?;
    let entries = match list.get("namespaces") {
        None | Some(Value::Null) => return Some(None),
        Some(entries) => entries.as_array()?,
    };
    let mut found = None;
    for entry in entries {
        let entry = &entry["namespace"];
        let (slug, kind) = (entry["slug"].as_str()?, entry["type"].as_str()?);
        if kind == "user" {
            found.get_or_insert(slug);
        }
    }
    Some(found.filter(|slug| !slug.is_empty()).map(str::to_owned))
}

/// `cloneUrls`. Origin has no SSH address, and `origin auth login` sets git up
/// for HTTPS, which stands for both.
fn cloned_from(found: &Value, asked: &str) -> Option<Urls> {
    let name = found["name"].as_str()?;
    let optional = |value: &Value| match value {
        Value::Null => Some(None),
        value => value.as_str().map(|text| Some(text.to_owned())),
    };
    let owner = match &found["owner"] {
        Value::Null => None,
        owner => Some(owner["slug"].as_str()?),
    };
    let named = optional(&found["fullName"])?;
    let name_with_owner = named.unwrap_or_else(|| match owner {
        Some(owner) => format!("{owner}/{name}"),
        None => asked.to_owned(),
    });
    let url = optional(&found["cloneUrl"])?
        .unwrap_or_else(|| format!("https://origin.cursor.com/{name_with_owner}.git"));
    Some(Urls {
        name_with_owner,
        ssh_url: url.clone(),
        url,
    })
}
