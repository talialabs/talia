//! The token `glab` keeps for a GitLab host (`GitLabCredentials.ts`). The host
//! comes from an address someone wrote into a merge request, so only the token
//! stored for that host may answer: `glab` hands a token of the environment to
//! whichever host it is asked about.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use indexmap::IndexMap;
use regex::Regex;
use talia_prims::Clock;
use tokio::process::Command;
use tokio::sync::Mutex;

use super::gitlab::Logins;
use super::pattern;

const TOKEN_TTL: i64 = 5 * 60_000;
/// A missing login is asked again soon, so a fresh `glab auth login` applies.
const MISSING_TTL: i64 = 10_000;
const CAPACITY: usize = 32;
const MAX_OUTPUT: usize = 64 * 1024;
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

type Kept = IndexMap<String, (i64, Option<Arc<str>>)>;

/// Asks `glab`, and keeps what it said.
pub(crate) struct Tokens {
    env: HashMap<String, String>,
    cwd: PathBuf,
    clock: Arc<dyn Clock>,
    kept: Mutex<Kept>,
}

impl Tokens {
    pub(crate) fn new(env: HashMap<String, String>, cwd: PathBuf, clock: Arc<dyn Clock>) -> Self {
        Self {
            env,
            cwd,
            clock,
            kept: Mutex::default(),
        }
    }

    async fn look_up(&self, host: &str) -> Option<Arc<str>> {
        let stored = self
            .said(&["config", "get", "token", "--host", host])
            .await?;
        // `glab` answers a host it does not know with its top level `token`,
        // which must not leave for that host.
        let own = !stored.is_empty() && stored != self.said(&["config", "get", "token"]).await?;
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
        (!token.is_empty()).then(|| token.into())
    }

    /// The login `glab` lists for `host`, by its name or by its `api_host`.
    async fn configured(&self, host: &str) -> Option<String> {
        // Only `--all` lists every host from 1.79; an older `glab` refuses it.
        for args in [&["auth", "status", "--all"][..], &["auth", "status"][..]] {
            let (out, err) = self.run(args, Duration::from_secs(30)).await?;
            let found = hosts(&format!("{out}\n{err}"));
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
        let (out, _) = self.run(args, Duration::from_secs(10)).await?;
        Some(talia_prims::js::trim(&out).to_owned())
    }

    /// Both outputs, whatever the exit code; `None` when `glab` did not run.
    async fn run(&self, args: &[&str], limit: Duration) -> Option<(String, String)> {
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
        let text = |bytes: &[u8]| {
            String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_OUTPUT)]).into_owned()
        };
        Some((text(&output.stdout), text(&output.stderr)))
    }
}

#[async_trait]
impl Logins for Tokens {
    async fn token(&self, host: &str) -> Option<Arc<str>> {
        let host = talia_prims::js::trim(host).to_lowercase();
        // Held across the question: one image after another asks `glab` once.
        let mut kept = self.kept.lock().await;
        if let Some((until, token)) = kept.get(&host)
            && self.clock.now_millis() < *until
        {
            return token.clone();
        }
        let token = self.look_up(&host).await;
        let ttl = match token {
            Some(_) => TOKEN_TTL,
            None => MISSING_TTL,
        };
        kept.shift_remove(&host);
        if kept.len() >= CAPACITY {
            kept.shift_remove_index(0);
        }
        kept.insert(host, (self.clock.now_millis() + ttl, token.clone()));
        token
    }

    async fn forget(&self, host: &str) {
        let host = talia_prims::js::trim(host).to_lowercase();
        self.kept.lock().await.shift_remove(&host);
    }
}
