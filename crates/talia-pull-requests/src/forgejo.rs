//! Forgejo and Gitea (`ForgejoCli`): asked with `fj`'s stored account where it
//! has one for the server, else through the `gt` command line. The issue
//! tracker of these servers asks them through here too.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_prims::Clock;

use crate::forgejo_branch::Unfiltered;
use url::Url;

use crate::forgejo_fj::{self, Keys};
use crate::github::Transport;
use crate::tool::{Tool, Unrun};

mod repository;
pub(crate) use repository::{Unpublished, default_login, parsed, server_of};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// How long a token `fj` was seen to hold is not checked again.
const CHECKED_MS: i64 = 30_000;
/// The token `fj` was last seen to hold for each server, one map for the whole
/// process (`authLock`, `authenticated`): `fj` rewrites its file when it
/// renews one, so only one check runs at a time, whoever asks.
static CHECKED: tokio::sync::Mutex<BTreeMap<(String, String), (i64, String)>> =
    tokio::sync::Mutex::const_new(BTreeMap::new());

/// How a checkout reaches the server a host names, which says what else that
/// name may stand for (`matchForgejoLogin`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// Over HTTP(S), or nothing says: that host and port and no other. `plain`
    /// only where the remote itself is plain HTTP.
    Web { plain: bool },
    /// Over SSH, which names no web port and may go by an alias.
    Ssh,
}

/// The host and port of an HTTP(S) address, the port only where it is not the
/// scheme's own, and whether it is plain HTTP.
pub(crate) fn web_address(url: &str) -> Option<(String, bool)> {
    let url = Url::parse(url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))?;
    let host = url.host_str()?.to_lowercase();
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    Some((authority, url.scheme() == "http"))
}

/// A host without its port.
pub(crate) fn hostname(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => host,
    }
}

/// The host of an SSH remote, as `ssh://` or the `user@host:path` form.
pub(crate) fn ssh_host(url: &str) -> Option<String> {
    if let Ok(parsed) = Url::parse(url)
        && parsed.scheme() == "ssh"
    {
        return parsed.host_str().map(str::to_lowercase);
    }
    let (before, path) = url.split_once(':')?;
    let scp = !before.contains('/') && !path.starts_with('/');
    scp.then(|| before.rsplit('@').next().unwrap_or(before).to_lowercase())
}

/// What the remotes of a checkout (`git remote -v`) say of `host`. A remote
/// over HTTP(S) on that name settles it, whatever its port.
fn reach_of(remotes: &str, host: &str) -> Reach {
    let wanted = hostname(host);
    let fetched = remotes.lines().filter_map(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let url = fields.next()?;
        (fields.next() == Some("(fetch)")).then_some(url)
    });
    let (mut web, mut plain, mut ssh) = (false, None, false);
    for url in fetched {
        if let Some((authority, plain_http)) = web_address(url) {
            if hostname(&authority).eq_ignore_ascii_case(wanted) {
                web = true;
                if authority.eq_ignore_ascii_case(host) {
                    plain = Some(plain.unwrap_or(true) && plain_http);
                }
            }
        } else {
            ssh |= ssh_host(url).is_some_and(|name| name.eq_ignore_ascii_case(wanted));
        }
    }
    match ssh && !web {
        true => Reach::Ssh,
        false => Reach::Web {
            plain: plain == Some(true),
        },
    }
}

/// Why a server could not be asked or what it answered.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ForgejoError {
    #[error("Install Forgejo CLI (`fj` 0.6 or later) or Gitea CLI (`gt` 2.0 or later) and retry.")]
    Missing,
    #[error(
        "Forgejo denied access. Check this server's `gt auth status` credentials and permissions."
    )]
    SignedOut,
    /// No usable credential, said in other words.
    #[error("{0}")]
    Unauthenticated(String),
    /// A `gt` that is another program.
    #[error("{0}")]
    WrongCli(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("Forgejo repository or pull request was not found.")]
    NotFound,
    #[error("Forgejo API rate limit exceeded.")]
    RateLimited,
    #[error(
        "No matching Forgejo login. Use `fj auth login`, `fj auth add-token`, or `gt auth login` \
         for this server. For a server under a URL subpath, use `gt auth login`. When several \
         servers match, specify the repository's full server URL."
    )]
    NoLogin,
    #[error("{0}")]
    Failed(String),
}

impl ForgejoError {
    fn failed(detail: &str) -> Self {
        Self::Failed(detail.to_owned())
    }

    fn unreadable() -> Self {
        Self::failed("Forgejo returned an invalid response.")
    }
}

/// Whose account reaches a repository.
#[derive(Clone, Debug)]
pub(crate) enum Account {
    /// One of `gt`'s, which sends the request.
    Gt { user: String },
    /// `fj`'s for this host, whose token talia sends.
    Fj { host: String },
}

/// A repository as an account reaches it.
#[derive(Clone, Debug)]
pub struct Target {
    /// Where the instance is served, with no slash at the end.
    pub(crate) base_url: String,
    pub(crate) account: Account,
    /// `repos/owner/name`, percent-encoded; empty for an account of the host.
    pub repository: String,
}

/// An API's answer.
pub struct Reply {
    pub body: String,
    /// What the `link` header says of a further page; `None` without one.
    pub next: Option<bool>,
    /// The `x-total-count` header.
    pub total: Option<u64>,
}

impl Reply {
    pub(crate) fn json(&self) -> Result<Value, ForgejoError> {
        serde_json::from_str(&self.body).map_err(|_| ForgejoError::unreadable())
    }
}

struct Login {
    url: String,
    user: String,
    active: bool,
}

pub(crate) struct Ran {
    pub status: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

/// Asks Forgejo and Gitea servers with the accounts of `fj` and `gt`.
pub struct ForgejoCli {
    env: HashMap<String, String>,
    pub(crate) clock: Arc<dyn Clock>,
    http: Transport,
    /// By server and repository: those whose list ignores `head`.
    pub(crate) unfiltered: std::sync::Mutex<HashMap<String, Arc<Unfiltered>>>,
}

impl ForgejoCli {
    #[must_use]
    pub fn new(env: HashMap<String, String>, clock: Arc<dyn Clock>) -> Self {
        Self {
            env,
            clock,
            http: Transport::default(),
            unfiltered: std::sync::Mutex::default(),
        }
    }

    pub(crate) async fn run(
        &self,
        program: &str,
        cwd: &str,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<Ran, ForgejoError> {
        let failed = || ForgejoError::failed("Forgejo CLI command failed.");
        let tool = Tool {
            program,
            args: args.iter().map(OsString::from).collect(),
            env: &self.env,
            set: &[],
            cwd,
            stdin,
            timeout: TIMEOUT,
            max_bytes: MAX_BYTES,
        };
        let output = tool.run(self.clock.as_ref()).await;
        let output = output.map_err(|error| match error {
            Unrun::Missing => ForgejoError::Missing,
            Unrun::TooMuch => {
                ForgejoError::failed("Forgejo API response exceeded the output size limit.")
            }
            Unrun::Unstarted | Unrun::Failed => failed(),
        })?;
        Ok(Ran {
            status: output.code,
            stdout: output.stdout.into_bytes(),
            stderr: output.stderr,
        })
    }

    /// The accounts `gt` is signed in to (`parseGtAccounts`).
    async fn logins(&self, cwd: &str) -> Result<Vec<Login>, ForgejoError> {
        let args = ["auth", "status", "--json", "host,user,active"];
        let ran = self.run("gt", cwd, &args, None).await?;
        if ran.status != Some(0) {
            // Another program of that name, such as Graphite's, rejects `version` too.
            let version = self.run("gt", cwd, &["version"], None).await?;
            return Err(match version.status {
                Some(0) => ForgejoError::failed(
                    "`gt auth status` failed. Run it on the T3 Code server to see what gt reports.",
                ),
                _ => ForgejoError::WrongCli(
                    "The `gt` on this server's PATH is not the Gitea CLI. Install Forgejo CLI (`fj` \
                     0.6 or later) or Gitea CLI (`gt` 2.0 or later) and retry."
                        .to_owned(),
                ),
            });
        }
        let accounts: Value = serde_json::from_slice(&ran.stdout).unwrap_or_default();
        let accounts = accounts.as_array().cloned().unwrap_or_default();
        Ok(accounts
            .iter()
            .filter_map(|account| {
                Some(Login {
                    url: account["host"].as_str()?.trim_end_matches('/').to_owned(),
                    user: account["user"].as_str()?.to_owned(),
                    active: account["active"].as_bool()?,
                })
            })
            .collect())
    }

    pub(crate) fn env(&self) -> &HashMap<String, String> {
        &self.env
    }

    /// Whether there is an `fj` to ask.
    async fn has_fj(&self, cwd: &str) -> Result<bool, ForgejoError> {
        match self.run("fj", cwd, &["version"], None).await {
            Ok(_) => Ok(true),
            Err(ForgejoError::Missing) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The token `fj` holds for `host`, after `fj` has had the chance to renew
    /// an expired one (`authenticateFj`).
    async fn fj_token(
        &self,
        cwd: &str,
        base_url: &str,
        host: &str,
    ) -> Result<String, ForgejoError> {
        let none = || {
            ForgejoError::Unauthenticated(
                "fj has no credentials for this server. Authenticate again with fj.".to_owned(),
            )
        };
        let home = self.env.get("HOME").map_or(cwd, String::as_str);
        let server = (home.to_owned(), base_url.to_owned());
        let mut checked = CHECKED.lock().await;
        let keys = forgejo_fj::read_keys(&self.env).await?;
        let held = keys.token(host).map(str::to_owned);
        let now = self.clock.now_millis();
        if let (Some(held), Some((at, token))) = (&held, checked.get(&server))
            && held == token
            && now - at < CHECKED_MS
        {
            return Ok(held.clone());
        }
        // `fj` reads the folder's repository even with `--host`, and fails on a
        // branch with no commit.
        let ran = self
            .run("fj", home, &["--host", base_url, "whoami"], None)
            .await?;
        if ran.status != Some(0) {
            return Err(ForgejoError::failed("Forgejo CLI command failed."));
        }
        let keys = forgejo_fj::read_keys(&self.env).await?;
        let token = keys.token(host).ok_or_else(none)?.to_owned();
        checked.insert(server, (now, token.clone()));
        Ok(token)
    }

    /// `fj`'s account for a server on `host`; `None` leaves it to `gt`.
    async fn fj_target(
        &self,
        cwd: &str,
        host: &str,
        name: &str,
        reach: Reach,
    ) -> Result<(Option<Target>, Keys), ForgejoError> {
        let keys = match forgejo_fj::read_keys(&self.env).await {
            Ok(keys) => keys,
            // What an uninstalled `fj` left must not shut out `gt`.
            Err(error) => match self.has_fj(cwd).await? {
                true => return Err(error),
                false => Keys::default(),
            },
        };
        let served = match reach {
            Reach::Web { plain } => keys.named(host, plain),
            Reach::Ssh => keys.serving(host),
        };
        let found = match served.as_slice() {
            [] => None,
            [only] => Some((*only).to_owned()),
            _ => {
                if self.has_fj(cwd).await? {
                    return Err(ForgejoError::Unauthenticated(
                        "Multiple fj logins match this repository. Specify its full server URL."
                            .to_owned(),
                    ));
                }
                None
            }
        };
        let Some(server) = found else {
            return Ok((None, keys));
        };
        // `fj` keeps no scheme: only a remote that is plain HTTP makes it that.
        let scheme = match reach {
            Reach::Web { plain: true } => "http",
            _ => "https",
        };
        let base_url = format!("{scheme}://{server}");
        match self.fj_token(cwd, &base_url, &server).await {
            Ok(_) => {}
            Err(ForgejoError::Missing) => return Ok((None, keys)),
            Err(error) => return Err(error),
        }
        let repository = match name {
            "" => String::new(),
            name => repository_path(name)?,
        };
        let target = Target {
            base_url,
            account: Account::Fj { host: server },
            repository,
        };
        Ok((Some(target), keys))
    }

    /// The account and address for the repository `name` on `host`
    /// (`resolveRepository`), reached as the checkout's remotes say; a `name`
    /// of "" asks for any account of the host.
    ///
    /// # Errors
    ///
    /// When neither `fj` nor `gt` has an account for it.
    pub async fn target(&self, cwd: &str, host: &str, name: &str) -> Result<Target, ForgejoError> {
        let listed = self.run("git", cwd, &["remote", "-v"], None).await;
        let remotes = match &listed {
            Ok(ran) => String::from_utf8_lossy(&ran.stdout),
            Err(_) => "".into(),
        };
        self.target_over(cwd, host, name, reach_of(&remotes, host))
            .await
    }

    /// As `target`, for a remote already known.
    pub(crate) async fn target_over(
        &self,
        cwd: &str,
        host: &str,
        name: &str,
        reach: Reach,
    ) -> Result<Target, ForgejoError> {
        let (found, keys) = self.fj_target(cwd, host, name, reach).await?;
        if let Some(target) = found {
            return Ok(target);
        }
        match self.gt_target(cwd, host, name, reach).await {
            // `fj` is there, and signed in elsewhere.
            Err(ForgejoError::Missing) if !keys.is_empty() && self.has_fj(cwd).await? => {
                Err(ForgejoError::NoLogin)
            }
            found => found,
        }
    }

    /// `gt`'s account (`matchForgejoLogin`). An instance mounted under a path
    /// owns the repositories below it, the deepest one first.
    async fn gt_target(
        &self,
        cwd: &str,
        host: &str,
        name: &str,
        reach: Reach,
    ) -> Result<Target, ForgejoError> {
        let logins = self.logins(cwd).await?;
        let mounted = |login: &Login, ported: bool| {
            let url = Url::parse(&login.url).ok()?;
            let authority = match url.port() {
                Some(port) if ported => format!("{}:{port}", url.host_str()?),
                _ => url.host_str()?.to_owned(),
            };
            let path = url.path().trim_matches('/').to_owned();
            let below = path.is_empty() || name.is_empty() || name.starts_with(&format!("{path}/"));
            (authority.eq_ignore_ascii_case(host) && below).then_some(path)
        };
        let on = |ported: bool| -> Vec<(String, &Login)> {
            logins
                .iter()
                .filter_map(|login| Some((mounted(login, ported)?, login)))
                .collect()
        };
        // SSH names no web port: every account of the name may be the one.
        let matches = on(reach != Reach::Ssh || host.contains(':'));
        let deepest = matches.iter().map(|(path, _)| path.len()).max();
        let matches: Vec<&(String, &Login)> = matches
            .iter()
            .filter(|(path, _)| Some(path.len()) == deepest)
            .collect();
        let (path, login) = match matches.as_slice() {
            [only] => only,
            [first, ..] if matches.iter().all(|(_, each)| each.url == first.1.url) => matches
                .iter()
                .find(|(_, each)| each.active)
                .ok_or(ForgejoError::NoLogin)?,
            _ => return Err(ForgejoError::NoLogin),
        };
        let repository = match (name, path.is_empty()) {
            ("", _) => String::new(),
            (name, true) => repository_path(name)?,
            (name, false) => repository_path(&name[path.len() + 1..])?,
        };
        Ok(Target {
            base_url: login.url.clone(),
            account: Account::Gt {
                user: login.user.clone(),
            },
            repository,
        })
    }

    /// Asks the API at `path`, below `/api/v1/` (`ForgejoCli.api`).
    ///
    /// # Errors
    ///
    /// When the server could not be asked or refused.
    pub async fn api(
        &self,
        cwd: &str,
        target: &Target,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Reply, ForgejoError> {
        let user = match &target.account {
            Account::Gt { user } => user,
            Account::Fj { host } => {
                let token = self.fj_token(cwd, &target.base_url, host).await?;
                let sent =
                    forgejo_fj::request(&self.http, &target.base_url, &token, method, path, body);
                return talia_prims::timeout(self.clock.as_ref(), TIMEOUT, sent)
                    .await
                    .ok_or_else(|| ForgejoError::failed("Forgejo API request timed out."))?;
            }
        };
        let url = format!("{}/api/v1/{path}", target.base_url);
        let mut args = vec!["api", "--include", "--host", &target.base_url];
        if !user.is_empty() {
            args.extend(["--user", user]);
        }
        args.extend(["--method", method]);
        let stdin = body.map(Value::to_string);
        if stdin.is_some() {
            args.extend(["--input", "-"]);
        }
        args.push(&url);
        let ran = self.run("gt", cwd, &args, stdin.as_deref()).await?;
        // `gt` exits non-zero on an HTTP failure; the status line it printed
        // says which. Exit code 4 without one: no credential it can use.
        let status = ran.stderr.lines().find_map(|line| {
            let after = line.strip_prefix("HTTP/")?.split_once(' ')?.1;
            after.get(..3)?.parse::<u16>().ok()
        });
        let answered = status.is_some_and(|status| (200..300).contains(&status));
        if !answered || ran.status != Some(0) {
            let body = String::from_utf8_lossy(&ran.stdout).trim().to_owned();
            return Err(match status {
                Some(401) => ForgejoError::SignedOut,
                None if ran.status == Some(4) => ForgejoError::SignedOut,
                Some(403) => ForgejoError::Forbidden(
                    "Forgejo denied access. Check this server's `gt auth status` credentials and \
                     permissions."
                        .to_owned(),
                ),
                Some(404) => ForgejoError::NotFound,
                Some(429) => ForgejoError::RateLimited,
                None => ForgejoError::failed("Forgejo API request failed without an HTTP status."),
                Some(status) if status < 300 => ForgejoError::Failed(format!(
                    "Forgejo CLI failed after the server answered (HTTP {status})."
                )),
                Some(status) if body.is_empty() => {
                    ForgejoError::Failed(format!("Forgejo API request failed (HTTP {status})."))
                }
                Some(status) => ForgejoError::Failed(format!(
                    "Forgejo API request failed (HTTP {status}): {body}"
                )),
            });
        }
        let header = |wanted: &str| {
            ran.stderr.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case(wanted).then(|| value.trim())
            })
        };
        Ok(Reply {
            next: header("link").map(next_of),
            total: header("x-total-count").and_then(|total| total.parse().ok()),
            body: String::from_utf8_lossy(&ran.stdout).into_owned(),
        })
    }
}

/// Whether a `link` header names a further page.
pub(crate) fn next_of(link: &str) -> bool {
    let link = link.to_ascii_lowercase();
    link.contains("rel=next") || link.contains("rel=\"next\"")
}

/// `repos/owner/name` of a repository's name.
fn repository_path(name: &str) -> Result<String, ForgejoError> {
    let parts: Vec<&str> = name.split('/').collect();
    match parts.as_slice() {
        [owner, repository] if !owner.is_empty() && !repository.is_empty() => {
            Ok(format!("repos/{}/{}", encoded(owner), encoded(repository)))
        }
        _ => Err(ForgejoError::failed(
            "Specify a Forgejo repository as owner/repository or its full server URL.",
        )),
    }
}

/// As `encodeURIComponent` writes a name.
pub(crate) fn encoded(name: &str) -> String {
    crate::remote::encode_component(name)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::sync::Mutex;

    use axum::Router;
    use axum::extract::{Request, State};
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse as _, Response};
    use talia_prims::SystemClock;

    use super::*;
    use crate::forgejo_branch::CheckedOut;

    const TOKEN: &str = "not-a-real-token";

    #[derive(Clone, Default)]
    struct Served {
        /// `method path authorization` of each request.
        seen: Arc<Mutex<Vec<String>>>,
        elsewhere: Arc<Mutex<String>>,
    }

    const PULL: &str = r#"{ "number": 4, "title": "Say more", "state": "open",
        "html_url": "http://code.example.test/acme/app/pulls/4",
        "head": { "ref": "topic", "repo": { "full_name": "acme/app" } },
        "base": { "ref": "trunk", "repo": { "full_name": "acme/app" } } }"#;

    async fn answer(State(served): State<Served>, request: Request) -> Response {
        let path = request.uri().path().to_owned();
        let held = request.headers().get(header::AUTHORIZATION);
        let held = held.and_then(|held| held.to_str().ok()).unwrap_or("none");
        served
            .seen
            .lock()
            .unwrap()
            .push(format!("{} {path} {held}", request.method()));
        let moved =
            |to: String| (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, to)]).into_response();
        match path.rsplit('/').next().unwrap_or_default() {
            "moved" => moved("/api/v1/repos/acme/app".to_owned()),
            "away" => moved(format!("{}/api/v1/user", served.elsewhere.lock().unwrap())),
            "outside" => moved("/login".to_owned()),
            "gone" => StatusCode::NOT_FOUND.into_response(),
            "closed" => (StatusCode::FORBIDDEN, "no").into_response(),
            "expired" => StatusCode::UNAUTHORIZED.into_response(),
            "4" => PULL.into_response(),
            "app" => r#"{"clone_url":"https://clone.example.test/acme/app.git",
                         "ssh_url":"git@clone.example.test:acme/app.git"}"#
                .into_response(),
            _ => (
                [(header::LINK, "<http://x/?page=2>; rel=\"next\"")],
                "[]".to_owned(),
            )
                .into_response(),
        }
    }

    async fn serve(served: Served) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let app = Router::new().fallback(answer).with_state(served);
        tokio::spawn(async move { axum::serve(listener, app).await });
        address
    }

    fn program(home: &Path, name: &str, script: &str) {
        let at = home.join(name);
        std::fs::write(&at, script).unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A home where `fj` holds a token for `host`, on Linux and on macOS, and
    /// where `alias.example.test` is an SSH name of it.
    fn signed_in(home: &Path, host: &str) -> ForgejoCli {
        let keys = serde_json::json!({
            "hosts": { host: { "type": "Application", "token": TOKEN } },
            "aliases": { "alias.example.test": host },
        });
        for folder in [
            ".local/share/forgejo-cli",
            "Library/Application Support/forgejo-cli.forgejo-cli",
        ] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
            std::fs::write(home.join(folder).join("keys.json"), keys.to_string()).unwrap();
        }
        program(
            home,
            "fj",
            "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/fj-calls\"\n",
        );
        let env = HashMap::from([
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
            (
                "PATH".to_owned(),
                format!("{}:/usr/bin:/bin", home.display()),
            ),
        ]);
        ForgejoCli::new(env, Arc::new(SystemClock::new()))
    }

    #[tokio::test]
    async fn fj_s_token_is_sent_to_its_server_and_nowhere_else() {
        let (served, other) = (Served::default(), Served::default());
        let host = serve(served.clone()).await;
        *served.elsewhere.lock().unwrap() = format!("http://{}", serve(other.clone()).await);
        let home = tempfile::tempdir().unwrap();
        let cli = signed_in(home.path(), &host);
        let cwd = home.path().to_string_lossy().into_owned();
        // Only the checkout's own remote makes `fj`'s server plain HTTP.
        let secure = cli.target(&cwd, &host, "acme/app").await.unwrap();
        assert_eq!(secure.base_url, format!("https://{host}"));
        let remote = format!("http://{host}/acme/app.git");
        for args in [&["init", "-q"][..], &["remote", "add", "origin", &remote]] {
            let ran = cli.run("git", &cwd, args, None).await.unwrap();
            assert_eq!(ran.status, Some(0));
        }
        let account = cli.target(&cwd, &host, "").await.unwrap();
        assert_eq!(account.repository, "");
        let target = cli.target(&cwd, &host, "acme/app").await.unwrap();
        assert_eq!(target.base_url, format!("http://{host}"));
        let ask = |path: &'static str| cli.api(&cwd, &target, "GET", path, None);

        let reply = ask("repos/acme/app/pulls").await.unwrap();
        assert_eq!((reply.body.as_str(), reply.next), ("[]", Some(true)));
        assert!(ask("repos/acme/moved").await.is_ok());
        for path in ["repos/acme/away", "repos/acme/outside"] {
            let refused = ask(path).await.err().unwrap().to_string();
            assert!(refused.contains("HTTP 307"), "{refused}");
        }
        assert_eq!(
            ask("repos/acme/gone").await.err(),
            Some(ForgejoError::NotFound)
        );
        assert!(matches!(
            ask("repos/acme/closed").await.err(),
            Some(ForgejoError::Forbidden(_))
        ));
        assert!(matches!(
            ask("repos/acme/expired").await.err(),
            Some(ForgejoError::Unauthenticated(detail)) if detail.contains("fj credentials")
        ));
        for path in [
            "//other.example.test/x",
            "http://other.example.test/x",
            "../../x",
        ] {
            let refused = ask(path).await.err().unwrap().to_string();
            assert_eq!(refused, "Invalid Forgejo API path.", "{path}");
        }

        assert!(other.seen.lock().unwrap().is_empty());
        let seen = served.seen.lock().unwrap().clone();
        let held = format!("token {TOKEN}");
        assert!(seen.iter().all(|one| one.ends_with(&held)), "{seen:#?}");
        assert!(seen.contains(&format!("GET /api/v1/repos/acme/app {held}")));
        assert!(!seen.iter().any(|one| one.contains("/login")), "{seen:#?}");
        // `fj` renews an expired token; it is asked once per server address.
        let calls = std::fs::read_to_string(home.path().join("fj-calls")).unwrap();
        assert_eq!(
            calls,
            format!("--host https://{host} whoami\n--host http://{host} whoami\n")
        );
    }

    #[tokio::test]
    async fn without_a_key_for_the_server_gt_is_left_to_answer() {
        let home = tempfile::tempdir().unwrap();
        let cli = signed_in(home.path(), "code.example.test");
        let cwd = home.path().to_string_lossy().into_owned();
        let asked = |host: &'static str| cli.target(&cwd, host, "acme/app");
        // `fj` is there and signed in elsewhere; there is no `gt`.
        let refused = asked("other.example.test").await.err();
        assert_eq!(refused, Some(ForgejoError::NoLogin));
        // What an uninstalled `fj` left behind is not used.
        std::fs::remove_file(home.path().join("fj")).unwrap();
        let refused = asked("code.example.test").await.err();
        assert_eq!(refused, Some(ForgejoError::Missing));
    }

    /// Gitea lists every pull request whatever `head` says: all pages are read,
    /// and later only what is new.
    #[tokio::test]
    async fn a_branch_s_pull_request_is_found_past_ten_pages() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let asked = Arc::clone(&seen);
        let pull = |number: u64| {
            let branch = if number == 12 { "topic" } else { "other" };
            serde_json::json!({
                "number": number, "title": "Say more", "state": "open",
                "updated_at": format!("2026-01-{:02}T00:00:00Z", 28 - number),
                "html_url": format!("http://code.example.test/acme/app/pulls/{number}"),
                "head": { "ref": branch, "repo": { "full_name": "acme/app" } },
                "base": { "ref": "trunk", "repo": { "full_name": "acme/app" } },
            })
        };
        let app = Router::new().fallback(move |request: Request| {
            let path = request.uri().path().to_owned();
            let query = request.uri().query().unwrap_or_default().to_owned();
            asked.lock().unwrap().push(format!("{path}?{query}"));
            let body = match path.rsplit('/').next() {
                Some("pulls") => {
                    let page = query.rsplit("page=").next().unwrap().parse::<u64>();
                    let page = page.unwrap();
                    let listed = (page <= 12).then(|| pull(page));
                    serde_json::json!(listed.into_iter().collect::<Vec<_>>())
                }
                Some(number) => pull(number.parse().unwrap()),
                None => serde_json::Value::Null,
            };
            std::future::ready(body.to_string())
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let home = tempfile::tempdir().unwrap();
        let cli = signed_in(home.path(), &host);
        let cwd = home.path().to_string_lossy().into_owned();
        let remote = format!("http://{host}/acme/app.git");

        for reads in [15, 3] {
            seen.lock().unwrap().clear();
            let found = cli.pull_requests(&cwd, &remote, "topic", true, 1).await;
            let found: Vec<i64> = found.unwrap().iter().map(|pr| pr.number).collect();
            assert_eq!(found, [12]);
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), reads, "{seen:?}");
        }
    }

    /// A token is for the host and port it was stored for. An HTTP remote that
    /// names another port, or an SSH name of that server, is another server.
    #[tokio::test]
    async fn an_http_remote_is_sent_no_token_of_another_address() {
        let served = Served::default();
        let host = serve(served.clone()).await;
        let home = tempfile::tempdir().unwrap();
        let cli = signed_in(home.path(), &host);
        let cwd = home.path().to_string_lossy().into_owned();
        for remote in [
            "http://127.0.0.1/acme/app.git",
            "http://alias.example.test/acme/app.git",
            "https://127.0.0.1/acme/app.git",
            "git://127.0.0.1/acme/app.git",
        ] {
            let found = cli.pull_requests(&cwd, remote, "topic", true, 1).await;
            assert_eq!(found.err(), Some(ForgejoError::NoLogin), "{remote}");
        }
        assert!(served.seen.lock().unwrap().is_empty());
        let calls = std::fs::read_to_string(home.path().join("fj-calls")).unwrap();
        assert!(!calls.contains("whoami"), "{calls}");

        // SSH names no web port and may go by another name.
        for remote in [
            "git@127.0.0.1:acme/app.git",
            "ssh://git@127.0.0.1:2222/acme/app.git",
            "git@alias.example.test:acme/app.git",
        ] {
            let target = cli.target_at(&cwd, remote).await.unwrap();
            assert_eq!(target.base_url, format!("https://{host}"), "{remote}");
        }
    }

    /// With `fj`'s account git fetches the pull request: over HTTPS when the
    /// checkout's remote is HTTP(S), however that is written.
    #[tokio::test]
    async fn a_checkout_fetches_as_the_remote_is_reached() {
        let host = serve(Served::default()).await;
        let home = tempfile::tempdir().unwrap();
        let cli = signed_in(home.path(), &host);
        let cwd = home.path().to_string_lossy().into_owned();
        let remote = format!("HTTP://{host}/acme/app.git");
        let done = cli.check_out(&cwd, &remote, "4").await.unwrap();
        assert!(
            matches!(&done, CheckedOut::Fetch { url, .. }
                if url == "https://clone.example.test/acme/app.git"),
            "{done:?}"
        );
    }

    /// What a page is asked for is a host alone: the checkout's remotes say
    /// how it is reached.
    #[test]
    fn the_remotes_of_a_checkout_say_what_a_host_may_stand_for() {
        let listed = |urls: &[&str]| {
            let lines = urls.iter().enumerate();
            lines
                .map(|(at, url)| format!("r{at}\t{url} (fetch)\nr{at}\t{url} (push)\n"))
                .collect::<String>()
        };
        let web = |plain| Reach::Web { plain };
        for (urls, host, wanted) in [
            (&["git@code:acme/app.git"][..], "code", Reach::Ssh),
            (&["ssh://git@code:2222/acme/app"], "code", Reach::Ssh),
            (&["work:acme/app.git"], "work", Reach::Ssh),
            (&["http://code:3000/acme/app"], "code:3000", web(true)),
            (&["https://code:3000/acme/app"], "code:3000", web(false)),
            (
                &["http://code/acme/app", "git@code:acme/app"],
                "code",
                web(true),
            ),
            // One remote over HTTPS is enough not to send anything in the clear.
            (&["http://code/a/b", "https://code/a/b"], "code", web(false)),
            (
                &["http://code:4000/a/b", "git@code:a/b"],
                "code",
                web(false),
            ),
            (&["git@other:a/b"], "code", web(false)),
            (&["/srv/code", "git://code/a/b"], "code", web(false)),
            (&[], "code", web(false)),
        ] {
            assert_eq!(reach_of(&listed(urls), host), wanted, "{urls:?} {host}");
        }
    }

    /// `fj` rewrites its file when it renews a token: one check at a time, and
    /// what it found serves whoever asks next.
    #[tokio::test]
    async fn fj_is_asked_once_however_many_ask_together() {
        let home = tempfile::tempdir().unwrap();
        let (one, other) = (
            signed_in(home.path(), "code.example.test"),
            signed_in(home.path(), "code.example.test"),
        );
        let cwd = home.path().to_string_lossy().into_owned();
        let ask = |cli: &'static str| {
            let cli = if cli == "one" { &one } else { &other };
            cli.target_over(
                &cwd,
                "code.example.test",
                "acme/app",
                Reach::Web { plain: false },
            )
        };
        let (a, b, c, d) = tokio::join!(ask("one"), ask("other"), ask("one"), ask("other"));
        for found in [a, b, c, d] {
            assert!(found.is_ok());
        }
        let calls = std::fs::read_to_string(home.path().join("fj-calls")).unwrap();
        assert_eq!(calls, "--host https://code.example.test whoami\n");
    }

    /// What is wrong with `fj`'s account is said of `fj`, not of `gt`.
    #[tokio::test]
    async fn a_broken_fj_account_is_reported_as_signed_out() {
        let home = tempfile::tempdir().unwrap();
        let cli = signed_in(home.path(), "code.example.test");
        let cwd = home.path().to_string_lossy().into_owned();
        for folder in [
            ".local/share/forgejo-cli",
            "Library/Application Support/forgejo-cli.forgejo-cli",
        ] {
            std::fs::write(home.path().join(folder).join("keys.json"), "{").unwrap();
        }
        let refused = cli.target(&cwd, "code.example.test", "acme/app").await;
        let refused = refused.err().unwrap();
        assert!(
            matches!(&refused, ForgejoError::Unauthenticated(detail) if detail.contains("fj")),
            "{refused:?}"
        );
    }
}
