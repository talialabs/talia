//! Cursor Origin's REST API with the session of its own program, `origin`, as
//! the pull request pages and the branch lookup read and write it
//! (`OriginCli`). The token goes into a header to the API's own address and
//! nowhere else: no redirect is followed, no address out of an answer is asked,
//! and a text that is shown never holds it.

use std::collections::HashMap;
use std::ffi::OsString;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER};
use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_prims::Clock;
use url::Url;

use crate::bitbucket::is_waited_for;
use crate::github::{
    Answer, GitHubError, Limits, Method, Transport, retry_at_from_header, retry_hint,
};
use crate::remote::{encode_component, path_from_url, remote_host};
use crate::tool::{Tool, Unrun};

/// The git host, which every repository on Origin has.
pub(crate) const HOST: &str = "origin.cursor.com";
const API: &str = "https://api.cursor.com";
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BYTES: usize = 8_000_000;
/// How long a session is trusted before the program is asked again.
const SESSION_MS: i64 = 5 * 60_000;
/// How long a token that could not be read is not asked for again.
const UNREAD_MS: i64 = 10_000;

const UNAUTHENTICATED: &str =
    "Cursor Origin CLI is not signed in. Run `origin auth login` and retry.";
pub(crate) const UNCLEAR: &str =
    "It may have been done all the same; look at the pull request before trying again.";

static SIGNED_OUT: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?i)not authenticated|not (?:logged|signed) in|origin auth login|unauthenticated|unauthorized").ok()
});
static LIMITED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)rate.?limit|too many requests|\b429\b").ok());
static MISSING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)\bnot[_ ]found\b").ok());

/// The provider's word for a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    MissingTool,
    Unauthenticated,
    RateLimited,
    NotFound,
    Failed,
}

/// Why Origin gave no answer. The token is in none of these.
#[derive(Clone, Debug, thiserror::Error)]
#[error("{detail}")]
pub(crate) struct OriginError {
    pub kind: Kind,
    pub detail: String,
    /// What the API answered with, if it did.
    pub status: Option<u16>,
    /// When a request that was limited may be sent again.
    pub retry_at: Option<i64>,
    /// The place in a list is no longer known; `detail` says what to do.
    pub expired: bool,
}

impl OriginError {
    pub(crate) fn new(kind: Kind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            status: None,
            retry_at: None,
            expired: false,
        }
    }

    pub(crate) fn unauthenticated() -> Self {
        Self::new(Kind::Unauthenticated, UNAUTHENTICATED)
    }

    pub(crate) fn unreadable() -> Self {
        Self::new(
            Kind::Failed,
            "Cursor Origin returned a response this version cannot read.",
        )
    }

    /// Whether a part of a page is shown without what failed: not where asking
    /// is what is refused.
    pub(crate) fn recoverable(&self) -> bool {
        !matches!(self.kind, Kind::RateLimited | Kind::Unauthenticated)
    }

    /// Whether a change it is the answer to may have been made.
    fn unclear(&self) -> bool {
        self.status
            .is_none_or(|status| status >= 500 || status == 408)
    }
}

/// `read`, or `None` where the rest can be shown without it.
pub(crate) fn recovered<T>(read: Result<T, OriginError>) -> Result<Option<T>, OriginError> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.recoverable() => Ok(None),
        Err(error) => Err(error),
    }
}

/// One segment of a path of the API. A dot alone names another address, also
/// when it is escaped.
pub(crate) fn segment(text: &str) -> Result<String, OriginError> {
    let blank = text.chars().all(char::is_whitespace);
    if blank || matches!(text, "." | "..") || text.contains(char::is_control) {
        return Err(OriginError::new(
            Kind::Failed,
            "Cursor Origin was asked for something that has no usable name.",
        ));
    }
    Ok(encode_component(text))
}

/// The API's path of the repository named `owner/name`.
pub(crate) fn repository_path(name: &str) -> Result<String, OriginError> {
    let refused = || OriginError::new(Kind::Failed, MISNAMED);
    let named = segments(name).ok_or_else(refused)?;
    let (owner, name) = named.split_once('/').ok_or_else(refused)?;
    Ok(format!(
        "/v1/origin/repos/{}/{}",
        segment(owner)?,
        segment(name)?
    ))
}

/// The normalized address of a repository. That of its page on cursor.com is
/// given as that on the git host, which is what remotes name.
pub(crate) fn on_git_host(key: String) -> String {
    let page = key.strip_prefix("www.").unwrap_or(&key);
    match page.strip_prefix("cursor.com/codebase/") {
        Some(name) => format!("{HOST}/{name}"),
        None => key,
    }
}

pub(crate) const MISNAMED: &str =
    "Specify an Origin repository as owner/name or a Cursor Origin URL.";

/// `parseOriginRepository`: `owner/name` as typed, or out of the address of a
/// remote on Origin or of a repository's page on cursor.com.
pub(crate) fn parse_repository(input: &str) -> Option<String> {
    static PAGE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let below = "tree|blob|commits?|pulls?";
        Regex::new(&format!(
            r"^/codebase/([^/]+/[^/]+?)(?:/(?:{below})(?:/|$)|/?$)"
        ))
        .ok()
    });
    let input = talia_prims::js::trim(input);
    if input.is_empty() {
        return None;
    }
    // The port of an HTTP remote is no part of the host's name.
    let remote = remote_host(input);
    let remote = remote.as_deref().and_then(|host| host.split(':').next());
    if remote == Some(HOST) {
        return segments(&path_from_url(input)?);
    }
    let Ok(url) = Url::parse(input) else {
        return segments(input);
    };
    if !matches!(url.scheme(), "http" | "https")
        || !matches!(url.host_str(), Some("cursor.com" | "www.cursor.com"))
    {
        return None;
    }
    segments(PAGE.as_ref()?.captures(url.path())?.get(1)?.as_str())
}

/// `normalizeOriginRepositoryPath`: `owner/name`, if that is what `path` says.
/// A `%` is refused too: none is in a name, and it could hide a segment.
pub(crate) fn segments(path: &str) -> Option<String> {
    let path = path.trim_end_matches('/');
    let path = match path.len().checked_sub(4).and_then(|at| path.get(at..)) {
        Some(end) if end.eq_ignore_ascii_case(".git") => &path[..path.len() - 4],
        _ => path,
    };
    let (owner, name) = path.split_once('/')?;
    let fit = |part: &str| {
        !matches!(part, "" | "." | "..")
            && !part.contains(|c: char| {
                c.is_whitespace()
                    || c.is_control()
                    || matches!(c, '/' | ':' | '@' | '?' | '#' | '\\' | '%')
            })
    };
    // The program would read a leading dash as an option.
    (fit(owner) && fit(name) && !owner.starts_with('-')).then(|| path.to_owned())
}

/// The token as it was last read, or why it was not.
struct Held {
    token: Result<HeaderValue, OriginError>,
    until: i64,
}

#[derive(Default)]
struct Account {
    name: Option<(String, i64)>,
    /// Counts the sessions that were turned down.
    epoch: u64,
}

pub(crate) struct Origin {
    env: HashMap<String, String>,
    clock: Arc<dyn Clock>,
    http: Transport,
    api: String,
    /// Held while the program is run, so that many who ask run it once.
    token: tokio::sync::Mutex<Option<Held>>,
    account: Mutex<Account>,
    limits: Limits,
}

/// Cursor Origin for the pages and the branch lookup, which share one session.
#[derive(Clone)]
pub struct OriginHost(pub(crate) Arc<Origin>);

impl OriginHost {
    /// Over an `origin` run with `env`.
    pub fn new(env: HashMap<String, String>, clock: Arc<dyn Clock>) -> Self {
        Self::at(API.to_owned(), env, clock)
    }

    /// The same, asking `api` in the place of Cursor's.
    pub fn at(api: String, env: HashMap<String, String>, clock: Arc<dyn Clock>) -> Self {
        Self(Arc::new(Origin {
            env,
            clock,
            http: Transport::default(),
            api,
            token: tokio::sync::Mutex::default(),
            account: Mutex::default(),
            limits: Limits::default(),
        }))
    }
}

/// The message of an error's body, Connect's way or REST's.
fn message_of(body: &str) -> Option<String> {
    let body: Value = serde_json::from_str(body).ok()?;
    let body = body.as_object()?;
    let text = |value: Option<&Value>| match value {
        None => Some(None),
        Some(Value::String(text)) => Some(Some(text.clone())),
        Some(_) => None,
    };
    let message = text(body.get("message"))?;
    let error = match body.get("error") {
        Some(Value::Object(error)) => text(error.get("message"))?,
        error => text(error)?,
    };
    message.or(error)
}

fn found(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(text))
}

/// `classifyOriginFailure`: a command that ended with a failure.
fn command_failed(stdout: &str, stderr: &str) -> OriginError {
    let text = format!("{stderr}\n{stdout}");
    if found(&SIGNED_OUT, &text) {
        return OriginError::unauthenticated();
    }
    let kind = if found(&LIMITED, &text) {
        Kind::RateLimited
    } else if found(&MISSING, &text) {
        Kind::NotFound
    } else {
        Kind::Failed
    };
    let first = stderr.lines().map(talia_prims::js::trim);
    let first = first.into_iter().find(|line| !line.is_empty());
    let first = first.map(|line| match line.strip_prefix("Error:") {
        Some(rest) => talia_prims::js::trim(rest).to_owned(),
        None => line.to_owned(),
    });
    let detail = message_of(stdout).or(first);
    OriginError::new(
        kind,
        detail.unwrap_or_else(|| "Cursor Origin CLI command failed.".to_owned()),
    )
}

/// `originAccount`: who `origin auth status --json` says is signed in, or
/// `None` where this is no such status.
fn account_of(printed: &str) -> Option<Option<String>> {
    let status: Value = serde_json::from_str(printed).ok()?;
    let signed_in = status.get("authenticated")?.as_bool()?;
    let valid = match status.get("tokenValid") {
        None => true,
        Some(valid) => valid.as_bool()?,
    };
    let account = status.get("account").filter(|account| !account.is_null());
    let email = match account {
        None => None,
        Some(account) => match account.as_object()?.get("email") {
            None | Some(Value::Null) => None,
            Some(email) => Some(talia_prims::js::trim(email.as_str()?).to_owned()),
        },
    };
    Some(email.filter(|email| signed_in && valid && !email.is_empty()))
}

impl Origin {
    fn account(&self) -> MutexGuard<'_, Account> {
        self.account.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `origin` with `args`: its exit code and what it printed.
    async fn run(
        &self,
        cwd: &str,
        args: &[&str],
    ) -> Result<(Option<i32>, String, String), OriginError> {
        let tool = Tool {
            program: "origin",
            args: args.iter().map(OsString::from).collect(),
            env: &self.env,
            set: &[("NO_COLOR", "1")],
            cwd,
            stdin: None,
            timeout: TIMEOUT,
            max_bytes: MAX_BYTES,
        };
        let output = Box::pin(tool.run(self.clock.as_ref())).await;
        let output = output.map_err(|unrun| match unrun {
            Unrun::Missing => OriginError::new(
                Kind::MissingTool,
                "Cursor Origin CLI (`origin`) is required but not available on PATH.",
            ),
            _ => OriginError::new(Kind::Failed, "Cursor Origin CLI could not be run."),
        })?;
        Ok((output.code, output.stdout, output.stderr))
    }

    /// What `origin` prints for `args`, which no token is among.
    pub(crate) async fn execute(&self, cwd: &str, args: &[&str]) -> Result<String, OriginError> {
        let (code, stdout, stderr) = self.run(cwd, args).await?;
        if code == Some(0) {
            return Ok(stdout);
        }
        let mut error = command_failed(&stdout, &stderr);
        self.without_token(&mut error).await;
        Err(error)
    }

    /// Takes the token out of a text that somebody else wrote.
    async fn without_token(&self, error: &mut OriginError) {
        let held = self.token.lock().await;
        let Some(Held {
            token: Ok(token), ..
        }) = held.as_ref()
        else {
            return;
        };
        hide(token, error);
    }

    async fn read_token(&self, cwd: &str) -> Result<HeaderValue, OriginError> {
        let (code, stdout, stderr) = self.run(cwd, &["auth", "token"]).await?;
        if code != Some(0) {
            let mut error = command_failed(&stdout, &stderr);
            // What it printed may be the token.
            if error.kind != Kind::Unauthenticated {
                error.detail = "Cursor Origin CLI could not hand over a session token. Check \
                                `origin auth status`."
                    .to_owned();
            }
            return Err(error);
        }
        let token = talia_prims::js::trim(&stdout);
        if token.is_empty() {
            return Err(OriginError::unauthenticated());
        }
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| OriginError::unauthenticated())?;
        value.set_sensitive(true);
        Ok(value)
    }

    /// The session's token, read from the program when it is not held.
    async fn bearer(&self, cwd: &str) -> Result<HeaderValue, OriginError> {
        let mut held = self.token.lock().await;
        if let Some(held) = held.as_ref()
            && held.until > self.clock.now_millis()
        {
            return held.token.clone();
        }
        let token = self.read_token(cwd).await;
        let kept = if token.is_ok() { SESSION_MS } else { UNREAD_MS };
        *held = Some(Held {
            token: token.clone(),
            until: self.clock.now_millis().saturating_add(kept),
        });
        token
    }

    /// Forgets a token that was turned down, unless a newer one is held.
    async fn forget(&self, refused: &HeaderValue) {
        let mut held = self.token.lock().await;
        let same = matches!(held.as_ref(), Some(Held { token: Ok(token), .. }) if token == refused);
        if same {
            *held = None;
            let mut account = self.account();
            account.name = None;
            account.epoch += 1;
        }
    }

    async fn send(
        &self,
        token: HeaderValue,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, OriginError> {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(AUTHORIZATION, token);
        if body.is_some() {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        let url = format!("{}{path}", self.api);
        let body = body.map(|body| talia_json::stringify(body).into_bytes());
        let sent = self
            .http
            .send_following(0, method, &url, headers, body, MAX_BYTES, None);
        Box::pin(talia_prims::timeout(self.clock.as_ref(), TIMEOUT, sent))
            .await
            .and_then(Result::ok)
            .ok_or_else(|| OriginError::new(Kind::Failed, "Could not reach Cursor Origin."))
    }

    /// One request's successful answer. A token that is turned down may have
    /// been replaced by `origin auth login`: it is read again once.
    async fn ask(
        &self,
        cwd: &str,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, OriginError> {
        let mut token = self.bearer(cwd).await?;
        let mut answer = self.send(token.clone(), method.clone(), path, body).await?;
        if answer.status == 401 {
            self.forget(&token).await;
            token = self.bearer(cwd).await.map_err(|mut error| {
                // Turned down, so nothing was done.
                error.status = Some(401);
                error
            })?;
            answer = self.send(token.clone(), method, path, body).await?;
        }
        if (200..300).contains(&answer.status) {
            return Ok(answer);
        }
        let mut error = answered(&answer, self.clock.now_millis());
        hide(&token, &mut error);
        Err(error)
    }

    /// What the API has at `path`, read as `T`.
    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        cwd: &str,
        path: &str,
    ) -> Result<T, OriginError> {
        let answer = self.ask(cwd, Method::GET, path, None).await?;
        if answer.truncated {
            return Err(OriginError::new(
                Kind::Failed,
                "Cursor Origin sent a response too large to read.",
            ));
        }
        let body = match answer.body.iter().all(u8::is_ascii_whitespace) {
            true => b"{}".as_slice(),
            false => &answer.body,
        };
        serde_json::from_slice(body).map_err(|_| OriginError::unreadable())
    }

    /// A change, sent once. What the API answers to one it made is not read:
    /// a body that cannot be must not look like a change that was not made.
    pub(crate) async fn write(
        &self,
        cwd: &str,
        method: Method,
        path: &str,
        body: &Value,
    ) -> Result<(), OriginError> {
        // Without a token nothing is sent, which is a clear answer.
        self.bearer(cwd).await?;
        let sent = self.ask(cwd, method, path, Some(body)).await;
        sent.map(drop).map_err(|mut error| {
            if error.unclear() {
                error.detail = format!("{} {UNCLEAR}", error.detail);
            }
            error
        })
    }

    /// The account that is signed in, by its address (`viewer`).
    pub(crate) async fn viewer(&self, cwd: &str) -> Result<String, OriginError> {
        let held = self.account().name.clone();
        if let Some((name, until)) = held
            && until > self.clock.now_millis()
        {
            return Ok(name);
        }
        // Read once more if the session was turned down meanwhile.
        for _ in 0..2 {
            let epoch = self.account().epoch;
            let (code, stdout, stderr) = self.run(cwd, &["auth", "status", "--json"]).await?;
            let Some(found) = account_of(&stdout) else {
                return Err(match code {
                    Some(0) => OriginError::new(
                        Kind::Failed,
                        "Cursor Origin returned an unreadable auth status.",
                    ),
                    _ => command_failed(&stdout, &stderr),
                });
            };
            let mut account = self.account();
            if account.epoch != epoch {
                continue;
            }
            let name = found.ok_or_else(OriginError::unauthenticated)?;
            let until = self.clock.now_millis().saturating_add(SESSION_MS);
            account.name = Some((name.clone(), until));
            return Ok(name);
        }
        Err(OriginError::new(
            Kind::Failed,
            "The Cursor Origin session changed. Retry the request.",
        ))
    }

    /// Runs `work`, one step of a page, unless Origin asked to be left alone
    /// (`withRateLimitBackoff`). Changes go out all the same, and so does what
    /// a person waits for.
    pub(crate) async fn guarded<T>(
        &self,
        changes: bool,
        work: impl Future<Output = Result<T, OriginError>>,
    ) -> Result<T, OriginError> {
        let waited = changes || is_waited_for();
        let now = self.clock.now_millis();
        let lease = self.limits.check(HOST, "", waited, now).map_err(|error| {
            let retry_at = match error {
                GitHubError::Paused { retry_at, .. } => retry_at,
                _ => now,
            };
            OriginError {
                retry_at: Some(retry_at),
                ..OriginError::new(
                    Kind::RateLimited,
                    format!(
                        "cursor-origin requests to {HOST} are paused due to a rate limit. {}",
                        retry_hint(retry_at)
                    ),
                )
            }
        })?;
        // A page is many requests: its state is kept off the stack.
        let done = Box::pin(work).await;
        let now = self.clock.now_millis();
        match &done {
            Ok(_) => self.limits.record_success(HOST, "", lease, now),
            Err(error) if error.kind == Kind::RateLimited => {
                self.limits
                    .record_rate_limit(HOST, "", lease, error.retry_at, now);
            }
            Err(_) => {}
        }
        done
    }
}

fn hide(token: &HeaderValue, error: &mut OriginError) {
    let token = token.to_str().unwrap_or_default();
    let token = token.strip_prefix("Bearer ").unwrap_or(token);
    if !token.is_empty() && error.detail.contains(token) {
        error.detail = error.detail.replace(token, "…");
    }
}

/// `classifyOriginResponse`: an answer that is no success.
fn answered(answer: &Answer, now: i64) -> OriginError {
    let status = answer.status;
    let header = |name: &str| {
        answer
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    let mut error = match status {
        401 => OriginError::unauthenticated(),
        429 => {
            let reset =
                header("x-ratelimit-reset").and_then(|reset| reset.trim().parse::<f64>().ok());
            let reset = reset.map(|reset| (reset * 1000.0) as i64);
            OriginError {
                retry_at: retry_at_from_header(header(RETRY_AFTER.as_str()), now)
                    .or(reset.filter(|reset| *reset > now)),
                ..OriginError::new(Kind::RateLimited, "Cursor Origin API rate limit exceeded.")
            }
        }
        _ => {
            let kind = match status {
                404 => Kind::NotFound,
                _ => Kind::Failed,
            };
            let said = message_of(&String::from_utf8_lossy(&answer.body));
            let said =
                said.unwrap_or_else(|| format!("Cursor Origin request failed (HTTP {status})."));
            OriginError::new(kind, said)
        }
    };
    error.status = Some(status);
    error
}

/// Upstream's `PullRequestError` for a failed `operation`.
pub(crate) fn unavailable(error: &OriginError, operation: &str) -> Value {
    let unusable = |reason: &str| {
        json!({
            "_tag": "PullRequestUnavailableError",
            "reason": reason,
            "provider": "cursor-origin",
        })
    };
    match error.kind {
        Kind::MissingTool => unusable("cli-missing"),
        Kind::Unauthenticated => unusable("cli-unauthenticated"),
        kind => {
            let mut wire = json!({
                "_tag": "PullRequestOperationError",
                "operation": operation,
                "detail": error.detail,
            });
            if kind == Kind::NotFound {
                wire["reason"] = json!("not-found");
            }
            wire
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{
        Kind, account_of, command_failed, parse_repository, repository_path, segment, segments,
    };

    /// Against upstream's `parseOriginRepository` (`record.sh publish_origin`).
    #[test]
    fn a_repository_is_named_as_upstream_reads_it() {
        let recorded = include_str!("../tests/upstream/expected/publish_origin.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let names = recorded["names"].as_array().unwrap();
        assert!(names.len() > 40);
        for one in names {
            let input = one["input"].as_str().unwrap();
            // Unlike upstream, no `%` is part of a name: see `segments`.
            let theirs = one["name"].as_str().filter(|name| !name.contains('%'));
            assert_eq!(parse_repository(input).as_deref(), theirs, "{input:?}");
        }
    }

    #[test]
    fn names_that_would_leave_the_repository_are_refused() {
        assert_eq!(
            repository_path("acme/web").unwrap(),
            "/v1/origin/repos/acme/web"
        );
        assert_eq!(segments("acme/web.git/").as_deref(), Some("acme/web"));
        for name in [
            "",
            "acme",
            "acme/",
            "/web",
            "acme/..",
            "../web",
            "./web",
            "acme/web/x",
            "acme/%2e%2e",
            "acme/ ",
            "acme/we b",
            "acme/web?x",
            "acme/web#x",
            "a@b/web",
            "acme\\x/web",
            "acme/a\nb",
            "-x/web",
        ] {
            assert!(repository_path(name).is_err(), "{name:?}");
        }
        for name in ["", ".", "..", " ", "\n", "a\r\nb"] {
            assert!(segment(name).is_err(), "{name:?}");
        }
        assert_eq!(segment("heads/a b").unwrap(), "heads%2Fa%20b");
        assert_eq!(segment("%2e%2e").unwrap(), "%252e%252e");
    }

    #[test]
    fn a_command_that_failed() {
        let said = |stdout, stderr| {
            let error = command_failed(stdout, stderr);
            (error.kind, error.detail)
        };
        let signed_out = said("", "Error: not signed in\n");
        assert_eq!(signed_out.0, Kind::Unauthenticated);
        assert_eq!(
            said("", "\nError:  the branch is gone \nmore"),
            (Kind::Failed, "the branch is gone".to_owned())
        );
        assert_eq!(
            said(r#"{"error":{"message":"pull request not found"}}"#, "x"),
            (Kind::NotFound, "pull request not found".to_owned())
        );
        assert_eq!(said("", "HTTP 429").0, Kind::RateLimited);
    }

    #[test]
    fn who_is_signed_in() {
        let ok = r#"{"authenticated":true,"account":{"email":" octo@example.test "}}"#;
        assert_eq!(account_of(ok), Some(Some("octo@example.test".to_owned())));
        let expired = r#"{"authenticated":true,"tokenValid":false,"account":{"email":"o"}}"#;
        assert_eq!(account_of(expired), Some(None));
        assert_eq!(account_of("nothing"), None);
    }
}
