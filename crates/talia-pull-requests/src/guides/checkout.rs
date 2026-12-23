//! The scratch checkout a guide is written from, and the change read in it
//! (`checkoutHead` and `readChange` of `PullRequestReviewGuideService.ts`).

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use talia_git::{Error, GitDriver, Invoke, RemoveWorktree, WorktreeSettings};
use talia_prims::js;

use super::shape::{Change, parse_change};

const FETCH_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const DIFF_TIMEOUT: Duration = Duration::from_secs(60);
const DIFF_BYTES: usize = 64 * 1024 * 1024;
const OPERATION: &str = "PullRequestReviewGuideService.checkout";

static COMMIT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("^[0-9a-f]{7,64}$").ok());
static HELPER: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?is)^([a-z][a-z0-9+.-]*::)(.*)$").ok());
static AUTHORITY: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?is)^([a-z][a-z0-9+.-]*://)([^/]*)(.*)$").ok());
static QUERY: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\?[^#]*").ok());

/// The words of an error of git, or of this service: `detail` upstream.
#[derive(Debug)]
pub(crate) struct Failed(pub String);

impl From<Error> for Failed {
    fn from(error: Error) -> Self {
        Self(match error {
            Error::Exit(_) => "Git command exited with a non-zero status.".to_owned(),
            Error::Git(git) => git.detail,
            other => other.to_string(),
        })
    }
}

fn failed(detail: impl Into<String>) -> Failed {
    Failed(detail.into())
}

/// `withoutRemoteUrlCredentials`.
fn without_credentials(url: &str) -> String {
    let trimmed = js::trim_start(url);
    if let Some(helper) = HELPER.as_ref().and_then(|it| it.captures(trimmed)) {
        return format!("{}{}", &helper[1], without_credentials(&helper[2]));
    }
    let Some(parts) = AUTHORITY.as_ref().and_then(|it| it.captures(trimmed)) else {
        return trimmed.to_owned();
    };
    let (scheme, authority) = (&parts[1], &parts[2]);
    let at = authority.rfind('@');
    let address = format!("{}{}", &authority[at.map_or(0, |at| at + 1)..], &parts[3]);
    // Git reaches these schemes over SSH, comparing them exactly.
    if !["ssh://", "git+ssh://", "ssh+git://"].contains(&scheme) {
        let cut = QUERY.as_ref().map(|it| it.replace(&address, ""));
        return format!("{scheme}{}", cut.as_deref().unwrap_or(&address));
    }
    let login = at.map_or("", |at| &authority[..at]);
    match login.split(':').next().unwrap_or_default() {
        "" => format!("{scheme}{address}"),
        user => format!("{scheme}{user}@{address}"),
    }
}

/// What of a pull request is fetched, and where to.
pub(crate) struct Wanted<'a> {
    pub number: u64,
    pub head_sha: &'a str,
    pub head_branch: &'a str,
    pub base_branch: &'a str,
    /// The forge, as the pull request says it.
    pub provider: &'a str,
    /// The remote the project knows the repository by.
    pub remote_name: &'a str,
    pub remote_url: &'a str,
    /// Names this run's ref of the base.
    pub run_id: &'a str,
    /// The `worktreesDirectory` setting.
    pub directory: &'a str,
}

/// What has been made so far, so that it can be taken away however the run
/// ends.
#[derive(Default)]
pub(crate) struct Made {
    base_ref: Option<String>,
    worktree: Option<PathBuf>,
    /// Around the worktree; removed with it.
    folder: Option<tempfile::TempDir>,
}

/// What a run has brought into the repository.
pub(crate) struct Fetched {
    /// The remote it came from.
    pub remote: String,
    /// The folder the checkout goes under.
    pub parent: PathBuf,
    /// The base branch as it is now, and the pull request's head.
    pub base_tip: String,
    pub head: String,
}

pub(crate) struct Checkout {
    pub path: PathBuf,
    /// Where the change branched off.
    pub base_commit: String,
}

/// The project's repository, where the fetching is done.
#[derive(Clone, Copy)]
pub(crate) struct Repository<'a> {
    pub git: &'a GitDriver,
    pub root: &'a Path,
}

impl Repository<'_> {
    async fn run(&self, cwd: &Path, args: &[&str], limit: Duration) -> Result<String, Failed> {
        let invoke = Invoke::new(OPERATION, cwd, args);
        let invoke = invoke.timeout(limit).max_output(DIFF_BYTES);
        Ok(self.git.run(invoke).await?.stdout)
    }

    async fn ask(&self, args: &[&str]) -> Result<String, Failed> {
        self.run(self.root, args, DIFF_TIMEOUT).await
    }

    /// The remote whose address is the one the project's identity has: names
    /// can be stale.
    async fn remote(&self, name: &str, url: &str) -> Result<String, Failed> {
        let listed = self.ask(&["remote"]).await?;
        let others = listed
            .split('\n')
            .filter(|it| !it.is_empty() && *it != name);
        for candidate in std::iter::once(name).chain(others) {
            let key = format!("remote.{candidate}.url");
            let read = [
                vec!["remote", "get-url", "--", candidate],
                vec!["config", "--get-all", &key],
            ];
            for args in read {
                let Ok(said) = self.ask(&args).await else {
                    continue;
                };
                let first = said.split('\n').next().unwrap_or_default();
                if without_credentials(js::trim(first)) == url {
                    return Ok(candidate.to_owned());
                }
            }
        }
        Err(failed(
            "This project's checkout no longer has a remote for the pull request's repository.",
        ))
    }

    async fn fetch(&self, remote: &str, refspec: &str) -> Result<(), Failed> {
        let args = ["fetch", "--quiet", "--no-tags", "--", remote, refspec];
        self.run(self.root, &args, FETCH_TIMEOUT).await.map(drop)
    }

    /// The commit `sha` abbreviates, and no branch or tag of that name.
    async fn commit(&self, sha: &str) -> Result<String, Failed> {
        let commit = self.git.resolve_commit(self.root, sha).await?;
        match commit.starts_with(sha) {
            true => Ok(commit),
            false => Err(failed(format!(
                "{sha} names {commit} here, a branch or tag rather than the commit."
            ))),
        }
    }

    /// The head of pull request `number`, fetched from where it can be.
    pub(crate) async fn head(
        &self,
        remote: &str,
        provider: &str,
        number: u64,
        reported: &str,
        branch: &str,
    ) -> Result<String, Failed> {
        let sha = js::to_lower_case(reported);
        if !COMMIT.as_ref().is_some_and(|it| it.is_match(&sha)) {
            return Err(failed(format!(
                "The host reported a head for #{number} that is not a commit hash."
            )));
        }
        let branch_ref = format!("refs/heads/{branch}");
        let head_ref = match provider {
            "github" | "tanstack-source" => Some(format!("refs/pull/{number}/head")),
            "gitlab" => Some(format!("refs/merge-requests/{number}/head")),
            _ => None,
        };
        // Each place with what is fetched from it.
        let mut sources: Vec<(String, Option<&str>)> = vec![("local objects".to_owned(), None)];
        if matches!(sha.len(), 40 | 64) {
            sources.push(("the commit".to_owned(), Some(&sha)));
        }
        sources.push((format!("branch {branch}"), Some(&branch_ref)));
        if let Some(head_ref) = &head_ref {
            sources.push((head_ref.clone(), Some(head_ref)));
        }
        let mut failures = Vec::new();
        for (source, fetched) in sources {
            let found = async {
                if let Some(fetched) = fetched {
                    if fetched == branch_ref {
                        self.ask(&["check-ref-format", &branch_ref]).await?;
                    }
                    self.fetch(remote, fetched).await?;
                }
                self.commit(&sha).await
            };
            match found.await {
                Ok(commit) => return Ok(commit),
                Err(Failed(detail)) => failures.push(format!("{source}: {detail}")),
            }
        }
        Err(failed(format!(
            "Could not find head {sha} of #{number}. {}",
            failures.join(" ")
        )))
    }

    /// Fetches the base and the head of the pull request.
    pub(crate) async fn bring(
        &self,
        wanted: &Wanted<'_>,
        worktrees: &WorktreeSettings,
        made: &mut Made,
    ) -> Result<Fetched, Failed> {
        let settings = WorktreeSettings {
            directory: wanted.directory.to_owned(),
            ..worktrees.clone()
        };
        let parent = talia_git::worktrees_directory(&settings).ok_or_else(|| {
            failed("The worktree location must be an absolute folder on this machine, not a drive root. Change it in Settings → Worktrees.")
        })?;
        let remote = self.remote(wanted.remote_name, wanted.remote_url).await?;
        // A name of the host's must not be read as a refspec.
        let base = wanted.base_branch;
        self.ask(&["check-ref-format", "--branch", base]).await?;
        if base.starts_with('+') || base.contains(':') {
            return Err(failed(
                "The pull request's base branch name is not one git can fetch.",
            ));
        }
        // `FETCH_HEAD` is shared by every fetch of the repository.
        let base_ref = format!("refs/t3/review-guide/{}/base", wanted.run_id);
        made.base_ref = Some(base_ref.clone());
        self.fetch(&remote, &format!("+refs/heads/{base}:{base_ref}"))
            .await?;
        let base_tip = self.git.resolve_commit(self.root, &base_ref).await?;
        let head = self
            .head(
                &remote,
                wanted.provider,
                wanted.number,
                wanted.head_sha,
                wanted.head_branch,
            )
            .await?;
        Ok(Fetched {
            remote,
            parent,
            base_tip,
            head,
        })
    }

    /// The head checked out in a folder of its own, and where it left the base.
    pub(crate) async fn check_out(
        &self,
        fetched: &Fetched,
        made: &mut Made,
    ) -> Result<Checkout, Failed> {
        let parent = &fetched.parent;
        let unusable = |_| {
            failed(format!(
                "Could not use the worktree location {}. Check that its drive is available and writable, or change it in Settings → Worktrees.",
                parent.display()
            ))
        };
        tokio::fs::create_dir_all(parent).await.map_err(unusable)?;
        // The code of a private repository goes in: ours alone, as `mkdtemp`
        // makes a folder.
        let folder = tempfile::Builder::new()
            .prefix("review-guide-")
            .permissions(Permissions::from_mode(0o700))
            .tempdir_in(parent)
            .map_err(unusable)?;
        let path = folder.path().join("checkout");
        made.folder = Some(folder);
        let written = path.display().to_string();
        // It is only read: the repository's hooks would only slow or fail it.
        let args = [
            "-c",
            "core.hooksPath=/dev/null",
            "worktree",
            "add",
            "--detach",
            "--quiet",
            &written,
            &fetched.head,
        ];
        self.run(self.root, &args, FETCH_TIMEOUT).await?;
        // Only a worktree git made is removed: after a failed add, git has
        // nothing of it, and removing it anyway would prune every worktree of
        // the repository whose folder is away.
        made.worktree = Some(path.clone());
        let merged = self
            .run(
                &path,
                &["merge-base", &fetched.base_tip, "HEAD"],
                DIFF_TIMEOUT,
            )
            .await?;
        Ok(Checkout {
            path,
            base_commit: js::trim(&merged).to_owned(),
        })
    }

    async fn diff(&self, checkout: &Checkout, options: &[&str]) -> Result<String, Failed> {
        let range = format!("{}...HEAD", checkout.base_commit);
        // The user's own prefixes would hide the file names from the parser.
        let mut args = vec!["-c", "core.quotePath=false", "diff"];
        args.extend(["--src-prefix=a/", "--dst-prefix=b/"]);
        args.extend(options);
        args.push(&range);
        self.run(&checkout.path, &args, DIFF_TIMEOUT).await
    }

    /// The files and hunks of the change in the checkout.
    pub(crate) async fn change(&self, checkout: &Checkout) -> Result<Change, Failed> {
        let plain = [
            "--unified=0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
        ];
        let (names, patch) = tokio::try_join!(
            self.diff(checkout, &["--name-only", "-z"]),
            self.diff(checkout, &plain),
        )?;
        Ok(parse_change(&names, &patch))
    }

    /// Takes away what was made. What cannot be removed is only logged.
    pub(crate) async fn clean_up(&self, made: Made) {
        if let Some(path) = made.worktree {
            let remove = RemoveWorktree {
                cwd: self.root.to_owned(),
                path,
                force: true,
                allow_untracked: false,
            };
            if let Err(error) = self.git.remove_worktree(&remove).await {
                tracing::warn!(%error, "could not remove a review guide's checkout");
            }
        }
        drop(made.folder);
        if let Some(base_ref) = made.base_ref
            && let Err(Failed(detail)) = self.ask(&["update-ref", "-d", &base_ref]).await
        {
            tracing::warn!(detail, "could not remove a review guide's ref");
        }
    }
}
