//! Forgejo and Gitea, asked through the `gt` command line (`ForgejoCli`).
//! `fj`'s logins are not read yet.

use std::collections::HashMap;
use std::ffi::OsString;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_prims::Clock;
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BYTES: usize = 16 * 1024 * 1024;

/// Why `gt` could not be asked or what the server answered it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ForgejoError {
    #[error("Install Forgejo CLI (`fj` 0.6 or later) or Gitea CLI (`gt` 2.0 or later) and retry.")]
    Missing,
    #[error(
        "Forgejo denied access. Check this server's `gt auth status` credentials and permissions."
    )]
    SignedOut,
    #[error(
        "Forgejo denied access. Check this server's `gt auth status` credentials and permissions."
    )]
    Forbidden,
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

/// A repository as one of `gt`'s accounts reaches it.
#[derive(Clone, Debug)]
pub(crate) struct Target {
    /// Where the instance is served, with no slash at the end.
    pub base_url: String,
    pub user: String,
    /// `repos/owner/name`, percent-encoded.
    pub repository: String,
}

/// An API's answer.
pub(crate) struct Reply {
    pub body: String,
    /// What the `link` header says of a further page; `None` without one.
    pub next: Option<bool>,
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

pub(crate) struct Gt {
    env: HashMap<String, String>,
    clock: Arc<dyn Clock>,
}

impl Gt {
    pub(crate) fn new(env: HashMap<String, String>, clock: Arc<dyn Clock>) -> Self {
        Self { env, clock }
    }

    pub(crate) async fn run(
        &self,
        cwd: &str,
        args: &[&str],
        stdin: Option<&str>,
    ) -> Result<Ran, ForgejoError> {
        let mut command = Command::new("gt");
        command
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(&self.env)
            .stdin(match stdin {
                Some(_) => Stdio::piped(),
                None => Stdio::null(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // `PATH` of the server's environment is where `gt` is looked for.
        if let Some(path) = self.env.get("PATH") {
            command.env("PATH", OsString::from(path));
        }
        let failed = || ForgejoError::failed("Forgejo CLI command failed.");
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ForgejoError::Missing,
            _ => failed(),
        })?;
        let input = child.stdin.take();
        let written = async {
            if let (Some(mut input), Some(text)) = (input, stdin) {
                // A command that failed early need not read it all.
                let _ = input.write_all(text.as_bytes()).await;
            }
        };
        let exchange = async { tokio::join!(written, child.wait_with_output()).1 };
        let output = talia_prims::timeout(self.clock.as_ref(), TIMEOUT, exchange)
            .await
            .ok_or_else(failed)?
            .map_err(|_| failed())?;
        Ok(Ran {
            status: output.status.code(),
            stdout: output.stdout,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// The accounts `gt` is signed in to (`parseGtAccounts`).
    async fn logins(&self, cwd: &str) -> Result<Vec<Login>, ForgejoError> {
        let args = ["auth", "status", "--json", "host,user,active"];
        let ran = self.run(cwd, &args, None).await?;
        if ran.status != Some(0) {
            // Another program of that name, such as Graphite's, rejects `version` too.
            let version = self.run(cwd, &["version"], None).await?;
            return Err(ForgejoError::failed(match version.status {
                Some(0) => {
                    "`gt auth status` failed. Run it on the T3 Code server to see what gt reports."
                }
                _ => {
                    "The `gt` on this server's PATH is not the Gitea CLI. Install Forgejo CLI (`fj` \
                     0.6 or later) or Gitea CLI (`gt` 2.0 or later) and retry."
                }
            }));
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

    /// The account and address for the repository `name` on `host`
    /// (`resolveRepository`, `matchForgejoLogin`). An instance mounted under a
    /// path owns the repositories below it, the deepest one first.
    pub(crate) async fn target(
        &self,
        cwd: &str,
        host: &str,
        name: &str,
    ) -> Result<Target, ForgejoError> {
        let logins = self.logins(cwd).await?;
        let mounted = |login: &Login| {
            let url = Url::parse(&login.url).ok()?;
            let authority = match url.port() {
                Some(port) => format!("{}:{port}", url.host_str()?),
                None => url.host_str()?.to_owned(),
            };
            let path = url.path().trim_matches('/').to_owned();
            let below = path.is_empty() || name.starts_with(&format!("{path}/"));
            (authority.eq_ignore_ascii_case(host) && below).then_some(path)
        };
        let matches: Vec<(String, &Login)> = logins
            .iter()
            .filter_map(|login| Some((mounted(login)?, login)))
            .collect();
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
        let relative = match path.is_empty() {
            true => name,
            false => &name[path.len() + 1..],
        };
        let parts: Vec<&str> = relative.split('/').collect();
        let [owner, repository] = parts.as_slice() else {
            return Err(ForgejoError::failed(
                "Specify a Forgejo repository as owner/repository or its full server URL.",
            ));
        };
        Ok(Target {
            base_url: login.url.clone(),
            user: login.user.clone(),
            repository: format!("repos/{}/{}", encoded(owner), encoded(repository)),
        })
    }

    /// Asks the API at `path`, below `/api/v1/` (`ForgejoCli.api`).
    pub(crate) async fn api(
        &self,
        cwd: &str,
        target: &Target,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Reply, ForgejoError> {
        let url = format!("{}/api/v1/{path}", target.base_url);
        let mut args = vec!["api", "--include", "--host", &target.base_url];
        if !target.user.is_empty() {
            args.extend(["--user", &target.user]);
        }
        args.extend(["--method", method]);
        let stdin = body.map(Value::to_string);
        if stdin.is_some() {
            args.extend(["--input", "-"]);
        }
        args.push(&url);
        let ran = self.run(cwd, &args, stdin.as_deref()).await?;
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
                Some(403) => ForgejoError::Forbidden,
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
        if ran.stdout.len() > MAX_BYTES {
            return Err(ForgejoError::failed(
                "Forgejo API response exceeded the output size limit.",
            ));
        }
        let next = ran.stderr.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("link").then(|| {
                let value = value.to_ascii_lowercase();
                value.contains("rel=next") || value.contains("rel=\"next\"")
            })
        });
        Ok(Reply {
            body: String::from_utf8_lossy(&ran.stdout).into_owned(),
            next,
        })
    }
}

/// As `encodeURIComponent` writes a name.
pub(crate) fn encoded(name: &str) -> String {
    crate::remote::encode_component(name)
}
