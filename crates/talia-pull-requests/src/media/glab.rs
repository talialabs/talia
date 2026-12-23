//! The token `glab` keeps for a GitLab host (`GitLabCredentials.ts`). The host
//! comes from an address someone wrote into a merge request, so only the token
//! stored for that host may answer: `glab` hands a token of the environment to
//! whichever host it is asked about. When in doubt no token leaves.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use indexmap::IndexMap;
use regex::Regex;
use talia_prims::Clock;
use tokio::process::Command;
use tokio::sync::{Semaphore, watch};

use super::gitlab::Logins;
use super::pattern;

const TOKEN_TTL: i64 = 5 * 60_000;
/// A missing login is asked again soon, so a fresh `glab auth login` applies.
const MISSING_TTL: i64 = 10_000;
const CAPACITY: usize = 32;
const MAX_OUTPUT: usize = 64 * 1024;
const QUICK: Duration = Duration::from_secs(10);
/// Hosts `glab` is asked about at once. Anyone can write an address of a host,
/// and each host that is new costs processes and calls.
const AT_ONCE: usize = 4;
const STORED_ONLY: [(&str, &str); 5] = [
    ("GITLAB_TOKEN", ""),
    ("GITLAB_ACCESS_TOKEN", ""),
    ("OAUTH_TOKEN", ""),
    ("CI_JOB_TOKEN", ""),
    ("GLAB_ENABLE_CI_AUTOLOGIN", "false"),
];

static HOST_LINE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)^(?:[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?|\[[a-f0-9:.]+\])(?::[0-9]+)?$")
});
static ENDPOINT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)REST API Endpoint:\s*https?://([^/\s]+)/"));

/// The hosts `glab auth status` lists, each with the host its API calls go to,
/// which `api_host` can set apart from it (`parseGitLabAuthStatusHosts`).
fn hosts(status: &str) -> Vec<(String, Option<String>)> {
    let mut hosts: Vec<(String, Vec<&str>)> = Vec::new();
    for raw in status.lines() {
        let line = talia_prims::js::trim(raw);
        if line.is_empty() {
            continue;
        }
        let names_host = raw.len() == raw.trim_start().len() && HOST_LINE.is_match(line);
        if names_host {
            hosts.push((line.to_lowercase(), Vec::new()));
        } else if let Some((_, lines)) = hosts.last_mut() {
            lines.push(line);
        }
    }
    hosts
        .into_iter()
        .map(|(host, lines)| {
            let endpoint = ENDPOINT
                .captures(&lines.join("\n"))
                .map(|found| found[1].to_lowercase());
            (host, endpoint)
        })
        .collect()
}

type Answer = Option<Arc<str>>;

#[derive(Default)]
struct Held {
    /// What `glab` said and until when it holds, the one read last at the end.
    kept: IndexMap<String, (i64, Answer)>,
    /// The hosts it is being asked about now.
    asking: HashMap<String, watch::Receiver<Option<Answer>>>,
}

/// What one run of `glab` printed.
struct Said {
    out: String,
    err: String,
    /// It exited with 0.
    success: bool,
}

struct Glab {
    env: HashMap<String, String>,
    cwd: PathBuf,
    clock: Arc<dyn Clock>,
    /// Never held while `glab` runs.
    held: std::sync::Mutex<Held>,
    turns: Semaphore,
}

/// Asks `glab`, and keeps what it said.
pub(crate) struct Tokens(Arc<Glab>);

impl Tokens {
    pub(crate) fn new(env: HashMap<String, String>, cwd: PathBuf, clock: Arc<dyn Clock>) -> Self {
        Self(Arc::new(Glab {
            env,
            cwd,
            clock,
            held: std::sync::Mutex::default(),
            turns: Semaphore::new(AT_ONCE),
        }))
    }
}

impl Glab {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One host's question, in a task of its own: a client that leaves must
    /// not kill a `glab` that may be refreshing a login.
    async fn ask(self: Arc<Self>, host: String, tell: watch::Sender<Option<Answer>>) {
        // The semaphore is never closed.
        let _turn = self.turns.acquire().await.ok();
        let token = self.look_up(&host).await;
        let ttl = match token {
            Some(_) => TOKEN_TTL,
            None => MISSING_TTL,
        };
        let mut held = self.held();
        held.asking.remove(&host);
        held.kept.shift_remove(&host);
        if held.kept.len() >= CAPACITY {
            held.kept.shift_remove_index(0);
        }
        let until = self.clock.now_millis() + ttl;
        held.kept.insert(host, (until, token.clone()));
        drop(held);
        tell.send_replace(Some(token));
    }

    async fn look_up(&self, host: &str) -> Answer {
        let stored = self
            .said(&["config", "get", "token", "--host", host])
            .await?;
        // `glab` answers a host it does not know with its top level `token`,
        // which must not leave for that host.
        let top = match stored.as_str() {
            "" => None,
            _ => Some(self.run(&["config", "get", "token"], QUICK).await?),
        };
        // Only a `glab` that answered well shows that the token is the host's
        // own; without that the host has to be one `glab` lists.
        let shared = top
            .as_ref()
            .filter(|top| top.success)
            .map(|top| talia_prims::js::trim(&top.out));
        let own = shared.is_some_and(|shared| stored != shared);
        let login = match own {
            true => host.to_owned(),
            false => self.configured(host).await?,
        };
        // An OAuth login expires within hours and `glab` refreshes it only on
        // an API call.
        let oauth = self
            .said(&["config", "get", "is_oauth2", "--host", &login])
            .await?;
        if oauth == "true" {
            let _ = self.said(&["api", "--hostname", &login, "user"]).await;
        }
        let token = self
            .said(&["config", "get", "token", "--host", &login])
            .await?;
        // A config that changed under the questions.
        let not_theirs = own && shared == Some(token.as_str());
        (!token.is_empty() && !not_theirs).then(|| token.into())
    }

    /// The login `glab` lists for `host`, by its name or by its `api_host`.
    async fn configured(&self, host: &str) -> Option<String> {
        // Only `--all` lists every host from 1.79; an older `glab` refuses it.
        for args in [&["auth", "status", "--all"][..], &["auth", "status"][..]] {
            let said = self.run(args, Duration::from_secs(30)).await?;
            let found = hosts(&format!("{}\n{}", said.out, said.err));
            if !found.is_empty() {
                return found
                    .into_iter()
                    .find(|(name, api)| name == host || api.as_deref() == Some(host))
                    .map(|(name, _)| name);
            }
        }
        None
    }

    async fn said(&self, args: &[&str]) -> Option<String> {
        let said = self.run(args, QUICK).await?;
        Some(talia_prims::js::trim(&said.out).to_owned())
    }

    /// `None` when `glab` did not run to an exit code: not there, over its time
    /// or killed. Any code counts, as upstream's `allowNonZeroExit`.
    async fn run(&self, args: &[&str], limit: Duration) -> Option<Said> {
        let mut command = Command::new("glab");
        command
            .args(args)
            .current_dir(&self.cwd)
            .env_clear()
            .envs(&self.env)
            .envs(STORED_ONLY)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let child = command.spawn().ok()?;
        let output = talia_prims::timeout(self.clock.as_ref(), limit, child.wait_with_output());
        let output = output.await?.ok()?;
        output.status.code()?;
        let text = |bytes: &[u8]| {
            String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_OUTPUT)]).into_owned()
        };
        Some(Said {
            out: text(&output.stdout),
            err: text(&output.stderr),
            success: output.status.success(),
        })
    }
}

#[async_trait]
impl Logins for Tokens {
    async fn token(&self, host: &str) -> Answer {
        let host = talia_prims::js::trim(host).to_lowercase();
        let mut asked = {
            let mut held = self.0.held();
            if let Some(index) = held.kept.get_index_of(&host) {
                let (until, token) = &held.kept[index];
                if self.0.clock.now_millis() < *until {
                    let token = token.clone();
                    let last = held.kept.len() - 1;
                    held.kept.move_index(index, last);
                    return token;
                }
            }
            match held.asking.get(&host) {
                Some(asked) => asked.clone(),
                None => {
                    let (tell, asked) = watch::channel(None);
                    held.asking.insert(host.clone(), asked.clone());
                    tokio::spawn(self.0.clone().ask(host, tell));
                    asked
                }
            }
        };
        let said = asked.wait_for(Option::is_some).await;
        said.ok().and_then(|said| (*said).clone()).flatten()
    }

    async fn forget(&self, host: &str) {
        let host = talia_prims::js::trim(host).to_lowercase();
        self.0.held().kept.shift_remove(&host);
    }
}
