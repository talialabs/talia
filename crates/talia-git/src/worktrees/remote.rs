//! The remote commit a new worktree can start from.

use std::ffi::OsString;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, Result};
use crate::process::Env;
use crate::text::ascii_trim;
use crate::vcs::git_config_entries;
use talia_prims::js::trim as js_trim;

const FETCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Keeps a background fetch from ever prompting.
const NO_PROMPT_ENV: [(&str, &str); 5] = [
    ("GCM_INTERACTIVE", "never"),
    ("GIT_ASKPASS", ""),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("SSH_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBranch {
    pub remote: String,
    pub branch: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseCommit {
    pub commit_sha: String,
    /// `<remote>/<branch>`.
    pub remote_ref_name: String,
}

pub(crate) struct RemoteRef {
    pub remote_ref: String,
    pub branch: String,
    pub remote: String,
}

/// Splits `<remote>/<branch>` at a known remote; `remotes` longest first, as a
/// remote name can contain slashes.
pub(crate) fn parse_remote_ref(reference: &str, remotes: &[String]) -> Option<RemoteRef> {
    let reference = ascii_trim(reference);
    let (remote, branch) = remotes.iter().find_map(|remote| {
        let branch = reference.strip_prefix(remote.as_str())?.strip_prefix('/')?;
        Some((remote, branch))
    })?;
    (!branch.is_empty()).then(|| RemoteRef {
        remote_ref: reference.to_owned(),
        branch: branch.to_owned(),
        remote: remote.clone(),
    })
}

fn pattern(source: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns are constants")]
    Regex::new(source).unwrap()
}

static REF_LOCK: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i)^(?:(?:error|fatal): cannot lock ref\b|fatal: Unable to create ['"].+\.lock['"]:|error: fetching ref [^\t ]+ failed: (?:incorrect old value provided|reference already exists)$)"#,
    )
});
static HTTP_TRANSFER: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:error: RPC failed; curl [0-9]+ |fatal: unable to access .+: Operation too slow\b)",
    )
});
static AUTH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:fatal: (?:Authentication failed|could not read (?:Username|Password))\b|[^\t ]+: Permission denied \(publickey)",
    )
});
static NETWORK: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:(?:fatal: |ssh: )?Could not resolve host(?:name)?\b|fatal: unable to access .+: (?:Could not resolve host|Failed to connect)\b|ssh: connect to host [^\t ]+ port [0-9]+: (?:Connection timed out|Connection refused|Network is unreachable)\b)",
    )
});
static NO_REPOSITORY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)^(?:remote: Repository not found\.?$|fatal: repository .+ not found$|fatal: .+ does not appear to be a git repository$)",
    )
});
static BROKEN_REF: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^fatal: bad object refs/"));

fn any_line(stderr: &str, regex: &Regex) -> bool {
    stderr.split('\n').any(|line| regex.is_match(js_trim(line)))
}

/// Git 2.53 calls a lost race for a ref a failed fetch of it; older ones cannot
/// lock it.
pub(crate) fn is_ref_lock_failure(stderr: &str) -> bool {
    any_line(stderr, &REF_LOCK)
}

/// What to tell the user about a failed fetch, without quoting stderr.
pub(crate) fn fetch_failure_detail(stderr: &str) -> Option<&'static str> {
    if any_line(stderr, &AUTH) {
        Some(
            "Git could not authenticate with the remote. Check Git credentials or SSH access on the server, then retry.",
        )
    } else if any_line(stderr, &NETWORK) {
        Some(
            "Git could not reach the remote. Check the server's network connection and remote host, then retry.",
        )
    } else if any_line(stderr, &NO_REPOSITORY) {
        Some(
            "Git could not access the remote repository. Check the remote URL and repository permissions on the server.",
        )
    } else if any_line(stderr, &REF_LOCK) {
        Some(
            "Git could not update a local reference. Another Git operation or a stale lock may be blocking the fetch; check the repository on the server, then retry.",
        )
    } else if any_line(stderr, &BROKEN_REF) {
        Some(
            "Git found a broken local ref. Check the local repository on the server for a damaged or stray ref, then retry.",
        )
    } else {
        None
    }
}

impl GitDriver {
    pub(crate) async fn remote_names(&self, cwd: &Path) -> Result<Vec<String>> {
        let exec = Exec::new("GitVcsDriver.listRemoteNames", cwd, ["remote"]);
        Ok(self
            .stdout(exec)
            .await?
            .split('\n')
            .map(ascii_trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect())
    }

    pub(crate) async fn remotes_longest_first(&self, cwd: &Path) -> Result<Vec<String>> {
        let mut names = self.remote_names(cwd).await?;
        names.sort_by_key(|name| std::cmp::Reverse(name.encode_utf16().count()));
        Ok(names)
    }

    /// `origin`, else the first remote.
    pub(crate) async fn primary_remote(&self, cwd: &Path) -> Result<Option<String>> {
        let names = self.remote_names(cwd).await?;
        if names.is_empty() {
            return Ok(None);
        }
        let exec = Exec::new(
            "GitVcsDriver.remoteExists",
            cwd,
            ["remote", "get-url", "--", "origin"],
        )
        .allow_failure();
        if self.run_git(exec).await?.exit_code == 0 {
            return Ok(Some("origin".to_owned()));
        }
        Ok(names.into_iter().next())
    }

    /// The remote branch a new worktree from `name` should be based on.
    pub async fn resolve_worktree_base_remote(
        &self,
        cwd: &Path,
        name: &str,
    ) -> Result<Option<RemoteBranch>> {
        let remotes = self.remotes_longest_first(cwd).await?;
        let full = format!("refs/heads/{name}");
        let exec = Exec::new(
            "GitVcsDriver.resolveWorktreeBaseRemote",
            cwd,
            [
                "for-each-ref",
                "--format=%(refname)\t%(upstream:remotename)\t%(upstream:remoteref)",
                &full,
            ],
        );
        // `for-each-ref` also returns the branches under this name.
        let listed = self.stdout(exec).await?;
        let local = listed
            .split('\n')
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .find(|fields| fields[0] == full);
        let target = match local {
            // A remote of "." tracks a local branch and is no remote name.
            Some(fields) => {
                let remote = fields.get(1).copied().unwrap_or_default();
                let merge = fields.get(2).copied().unwrap_or_default();
                merge
                    .strip_prefix("refs/heads/")
                    .filter(|_| remotes.iter().any(|r| r == remote))
                    .map(|branch| RemoteBranch {
                        remote: remote.to_owned(),
                        branch: branch.to_owned(),
                    })
            }
            None => parse_remote_ref(name, &remotes).map(|parsed| RemoteBranch {
                remote: parsed.remote,
                branch: parsed.branch,
            }),
        }
        .unwrap_or_else(|| RemoteBranch {
            remote: "origin".to_owned(),
            branch: name.to_owned(),
        });
        // `HEAD` and revision expressions are not branches a remote can serve.
        let branch = &target.branch;
        let unusable = branch == "HEAD"
            || branch.starts_with('-')
            || branch.contains("..")
            || branch.contains("@{")
            || branch.bytes().any(|b| {
                b <= b' ' || matches!(b, 0x7f | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
            });
        Ok((remotes.contains(&target.remote) && !unusable).then_some(target))
    }

    /// Fetches the base branch and returns its commit, or `None` when there is
    /// no remote branch.
    pub async fn fetch_worktree_base_commit(
        &self,
        cwd: &Path,
        name: &str,
        remote: Option<RemoteBranch>,
    ) -> Result<Option<BaseCommit>> {
        let done = self
            .fetch_worktree_base_commit_inner(cwd, name, remote)
            .await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn fetch_worktree_base_commit_inner(
        &self,
        cwd: &Path,
        name: &str,
        remote: Option<RemoteBranch>,
    ) -> Result<Option<BaseCommit>> {
        let target = match remote {
            Some(target) => Some(target),
            None => self.resolve_worktree_base_remote(cwd, name).await?,
        };
        let Some(RemoteBranch { remote, branch }) = target else {
            return Ok(None);
        };
        let remote_ref_name = format!("{remote}/{branch}");
        // A missing remote branch can leave a stale tracking ref behind.
        if !self
            .fetch_remote_branch(cwd, &remote, &remote_ref_name)
            .await?
        {
            return Ok(None);
        }
        let commit = format!("refs/remotes/{remote_ref_name}^{{commit}}");
        let exec = Exec::new(
            "GitVcsDriver.fetchWorktreeBaseCommit",
            cwd,
            ["rev-parse", "--verify", "--quiet", &commit],
        )
        .allow_failure();
        let ran = self.run_git(exec).await?;
        Ok((ran.exit_code == 0).then(|| BaseCommit {
            commit_sha: js_trim(&ran.stdout).to_owned(),
            remote_ref_name,
        }))
    }

    /// The commit of the remote-tracking ref for `name`, without fetching.
    pub async fn resolve_remote_tracking_commit(
        &self,
        cwd: &Path,
        name: &str,
        fallback_remote: &str,
    ) -> Result<BaseCommit> {
        let remotes = self.remotes_longest_first(cwd).await?;
        let remote_ref_name = parse_remote_ref(name, &remotes).map_or_else(
            || format!("{fallback_remote}/{name}"),
            |parsed| parsed.remote_ref,
        );
        let commit = format!("refs/remotes/{remote_ref_name}^{{commit}}");
        let exec = Exec::new(
            "GitVcsDriver.resolveRemoteTrackingCommit",
            cwd,
            ["rev-parse", "--verify", &commit],
        );
        let commit_sha = js_trim(&self.stdout(exec).await?).to_owned();
        Ok(BaseCommit {
            commit_sha,
            remote_ref_name,
        })
    }

    pub(crate) fn fetch_environment(&self) -> (Env, Env) {
        let host = &self.vcs.settings.env;
        let mut plain: Env = NO_PROMPT_ENV
            .iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        if host
            .get(std::ffi::OsStr::new("T3CODE_GIT_PRESERVE_ASKPASS"))
            .is_some_and(|v| v == "1")
        {
            let askpass = host
                .get(std::ffi::OsStr::new("GIT_ASKPASS"))
                .cloned()
                .unwrap_or_default();
            plain.insert("GIT_ASKPASS".into(), askpass);
        }
        // Give up on a stalled transfer instead of waiting out the timeout.
        let mut merged = host.clone();
        merged.extend(plain.clone());
        let entries = [
            ("http.lowSpeedLimit", OsString::from("1000")),
            ("http.lowSpeedTime", OsString::from("30")),
        ];
        let mut bounded = plain.clone();
        for (key, value) in git_config_entries(&merged, &entries) {
            bounded.insert(key.into(), value);
        }
        (plain, bounded)
    }

    /// Fetches one branch of `remote`; `false` when the remote has no such
    /// branch.
    pub async fn fetch_remote_branch(&self, cwd: &Path, remote: &str, name: &str) -> Result<bool> {
        let done = self.fetch_remote_branch_inner(cwd, remote, name).await;
        self.invalidate_refs(cwd).await;
        done
    }

    async fn fetch_remote_branch_inner(
        &self,
        cwd: &Path,
        remote: &str,
        name: &str,
    ) -> Result<bool> {
        const OPERATION: &str = "GitVcsDriver.fetchRemote";
        let branch = parse_remote_ref(name, &[remote.to_owned()])
            .map_or_else(|| name.to_owned(), |parsed| parsed.branch);
        let refspec = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
        let args = ["fetch", "--quiet", "--no-tags", "--", remote, &refspec];
        let (plain, bounded) = self.fetch_environment();
        let run = |env: &Env| {
            self.run_git(
                Exec::new(OPERATION, cwd, args)
                    .stable()
                    .env(env)
                    .timeout(FETCH_TIMEOUT)
                    .allow_failure(),
            )
        };
        let mut ran = run(&bounded).await?;
        // A lost race for a ref or a stalled socket succeeds on a rerun; the
        // rerun drops the low-speed limit, which also stops slow remotes.
        if ran.exit_code != 0
            && (any_line(&ran.stderr, &REF_LOCK) || any_line(&ran.stderr, &HTTP_TRANSFER))
        {
            ran = run(&plain).await?;
        }
        if ran.exit_code == 0 {
            return Ok(true);
        }
        let missing = format!("fatal: couldn't find remote ref refs/heads/{branch}");
        if ran
            .stderr
            .split('\n')
            .any(|line| line.strip_suffix('\r').unwrap_or(line) == missing)
        {
            return Ok(false);
        }
        let detail = fetch_failure_detail(&ran.stderr)
            .map_or_else(|| format!("git fetch {remote} failed"), str::to_owned);
        Err(Error::from(ran.failure(OPERATION, cwd, args.len(), detail)))
    }
}
