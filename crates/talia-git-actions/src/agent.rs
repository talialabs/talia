//! Opening a pull request with what an agent wrote, for its
//! `pull_request_create` tool (`createPullRequest` of `GitManager.ts`).

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use talia_app::Want;
use talia_git::{GitDriver, Invoke, LocalStatusOptions, PushedStatus, Refusal, StatusDetails};
use talia_kernel::{
    AgentPullRequest, AgentPullRequestError, AgentPullRequests, OpenedForAgent,
    PullRequestCreation, PushHooks, UnapprovedPushHooks,
};
use talia_vcs::GitActionHost;
use tokio_util::sync::CancellationToken;

use crate::change_request::{ChangeRequests, Forge};
use crate::checkout::checkout_root;
use crate::failed::{Failed, manager};
use crate::feature::Shared;
use crate::pull_request::{Given, Opening};
use crate::stacked::needs_push;

const OPERATION: &str = "createPullRequest";
const HOOKS_UNREADABLE: &str = "Could not read the repository's push hooks. Nothing was pushed.";

pub(crate) struct Opener {
    pub services: Shared,
    pub host: Want<dyn GitActionHost>,
    pub creation: Want<dyn PullRequestCreation>,
}

#[async_trait]
impl AgentPullRequests for Opener {
    async fn open_for_agent(
        &self,
        input: AgentPullRequest,
    ) -> Result<OpenedForAgent, AgentPullRequestError> {
        let services = self.services.get();
        let git = services.git.clone();
        let cwd = match &input.head {
            Some(head) => worktree_of(&git, &input.cwd, head)
                .await
                .map_err(|failed| AgentPullRequestError::Failed(failed.message))?,
            None => PathBuf::from(&input.cwd),
        };
        let host = self.host.get().cloned();
        // No branch switch or pull until the request is open. Those claim the top
        // folder. Without one the request fails further down, with its reason.
        let lease = match &host {
            Some(host) => {
                let folder = cwd.to_string_lossy();
                let root = checkout_root(&git, OPERATION, &folder).await;
                let root = root.unwrap_or_else(|_| folder.into_owned());
                Some(host.hold_for_action(&root).await)
            }
            None => None,
        };
        if let Some(host) = &host
            && let Some(why) = host.unfinished(&cwd.to_string_lossy()).await
        {
            return Err(AgentPullRequestError::Failed(why));
        }
        let creation = self.creation.get().cloned();
        let unread = |error: talia_git::Error| AgentPullRequestError::Failed(error.to_string());
        let mut approval = None;
        let hooked = input.hooks == PushHooks::Off && has_push_hooks(&git, &cwd).await;
        let git = match &input.hooks {
            PushHooks::Run => git,
            PushHooks::Off => git.without_hooks_of(&cwd).await.map_err(unread)?,
            PushHooks::Approved(digest) => {
                let state = services.state_dir.clone();
                let limited = git.pushing_approved(&cwd, digest.clone(), state).await;
                let (limited, refused) = limited.map_err(unread)?;
                approval = Some(Approved {
                    digest: digest.clone(),
                    repository: git,
                    refused,
                });
                limited
            }
        };
        let checkout = Checkout {
            hooked,
            approval,
            git,
            gh: services.has_program("gh"),
            cwd,
            creation,
        };
        let opened = checkout.open(&input).await;
        drop(lease);
        // A push or a new request leaves the cached status stale, whatever
        // came of the rest. It is only forgotten (`invalidateStatus`): read
        // and told now, the app would see the branch's request before the
        // thread is linked to it, and ask about it without its host.
        if let Some(host) = &host {
            host.invalidate_status(&checkout.cwd.to_string_lossy())
                .await;
        }
        opened.map_err(|stopped| match stopped {
            Stopped::Failed(failed) => AgentPullRequestError::Failed(failed.message),
            Stopped::Unapproved(hooks) => AgentPullRequestError::Unapproved(hooks),
        })
    }
}

/// A push that may only run what a person approved.
struct Approved {
    digest: Option<String>,
    /// The driver with the repository's hooks as they are.
    repository: GitDriver,
    /// Where the push leaves the hooks that are not the approved ones.
    refused: Refusal,
}

enum Stopped {
    Failed(Failed),
    Unapproved(Box<UnapprovedPushHooks>),
}

impl From<Failed> for Stopped {
    fn from(failed: Failed) -> Self {
        Self::Failed(failed)
    }
}

impl From<talia_git::Error> for Stopped {
    fn from(error: talia_git::Error) -> Self {
        Self::Failed(error.into())
    }
}

fn unapproved(branch: &str, hooks: talia_git::PushHooks) -> Stopped {
    Stopped::Unapproved(Box::new(UnapprovedPushHooks {
        branch: branch.to_owned(),
        files: hooks.files,
        commands: hooks.commands,
        digest: hooks.digest,
    }))
}

struct Checkout {
    git: GitDriver,
    /// The repository has push hooks that are left out.
    hooked: bool,
    approval: Option<Approved>,
    gh: bool,
    cwd: PathBuf,
    creation: Option<std::sync::Arc<dyn PullRequestCreation>>,
}

impl Checkout {
    fn changes(&self) -> ChangeRequests<'_> {
        ChangeRequests {
            git: &self.git,
            cwd: &self.cwd,
            gh: self.gh,
            creation: self.creation.as_deref(),
        }
    }

    fn refused(&self, detail: String) -> Failed {
        let cwd = self.cwd.to_string_lossy();
        manager(OPERATION, &cwd, detail, None, None)
    }

    async fn status(&self) -> Result<StatusDetails, Failed> {
        let options = LocalStatusOptions {
            include_numstat: false,
            ..LocalStatusOptions::default()
        };
        Ok(self.git.status_details(&self.cwd, options).await?)
    }

    /// `requireHeadBranch`
    fn still_on(&self, input: &AgentPullRequest, status: &StatusDetails) -> Result<(), Failed> {
        match &input.head {
            Some(head) if status.branch.as_deref() != Some(head) => Err(self.refused(format!(
                "{head} is no longer checked out at {}. No pull request was opened. Try again.",
                self.cwd.display()
            ))),
            _ => Ok(()),
        }
    }

    /// The repository's default branch, by the host's word, else by what the
    /// remote's records say.
    async fn default_branch(&self) -> Option<String> {
        if let Some(creation) = &self.creation
            && let Ok(Some(named)) = creation.default_branch(&self.cwd.to_string_lossy()).await
        {
            return Some(named);
        }
        self.git.default_change_request_base(&self.cwd).await.ok()
    }

    /// Before a push's first side effect: a caller that needs approval learns
    /// which hooks to ask about. The push reads them again as it starts, so
    /// this is only the early answer (`requireApprovedPushHooks`).
    async fn require_approved(&self, branch: &str) -> Result<(), Stopped> {
        let Some(approval) = &self.approval else {
            return Ok(());
        };
        let hooks = approval.repository.push_hooks(&self.cwd).await;
        let hooks = hooks.map_err(|_| self.refused(HOOKS_UNREADABLE.to_owned()))?;
        match hooks {
            Some(hooks) if approval.digest.as_deref() != Some(&hooks.digest) => {
                Err(unapproved(branch, hooks))
            }
            _ => Ok(()),
        }
    }

    async fn open(&self, input: &AgentPullRequest) -> Result<OpenedForAgent, Stopped> {
        let forge = self.changes().forge().await?;
        // Upstream has private ones there: to say "open a public one" would
        // publish what was to stay private.
        if input.private && forge.kind() == "tanstack-source" {
            let detail = "This server cannot open a private pull request on TanStack Source \
                          yet. Nothing was pushed. Open it on source.tanstack.com. A public one \
                          would show what the commits say.";
            return Err(self.refused(detail.to_owned()).into());
        }
        if input.private {
            return Err(self
                .refused(format!(
                    "{} has no private {}s. Nothing was pushed. Leave out private to open a \
                     public one.",
                    forge.label(),
                    forge.terms().singular
                ))
                .into());
        }
        let status = self.status().await?;
        self.still_on(input, &status)?;
        let needs = status.branch.is_some() && needs_push(&self.git, &self.cwd, &status).await?;
        let pushed = match status.branch.as_deref().filter(|_| needs) {
            Some(branch) => {
                self.changes()
                    .ensure_not_base(&forge, &status, branch)
                    .await?;
                self.require_approved(branch).await?;
                let pushed = self.push(&forge, branch, input.head.as_deref()).await;
                // The hooks changed between the look and the push.
                let changed = self.approval.as_ref().and_then(|it| it.refused.take());
                if let Some(hooks) = changed {
                    return Err(unapproved(branch, hooks));
                }
                Some(pushed?)
            }
            None => None,
        };
        if let Some(pushed) = &pushed
            && !status.has_upstream
            && pushed.status == PushedStatus::Pushed
            && pushed.set_upstream == Some(false)
        {
            let branch = status.branch.as_deref().unwrap_or_default();
            let remote = pushed.upstream_branch.as_deref().unwrap_or_default();
            return Err(self
                .refused(format!(
                    "Pushed {branch} to {remote}, but could not record it as the branch's \
                     upstream. Set the upstream, then try again."
                ))
                .into());
        }
        let pushed_to = pushed.as_ref().and_then(|pushed| {
            let remote = pushed.push_remote.as_deref()?;
            Some((remote, pushed.upstream_branch.as_deref()?))
        });
        let opened = self.request(&forge, input, pushed_to).await;
        let mut opened = match opened {
            Ok(opened) => opened,
            // What did happen is said with why no request came of it.
            Err(failed) if status.branch.is_some() && (pushed.is_some() || status.has_upstream) => {
                let branch = status.branch.as_deref().unwrap_or_default();
                let done = match &pushed {
                    Some(pushed) if pushed.status == PushedStatus::Pushed => {
                        let to = pushed.upstream_branch.as_deref();
                        let to = to.map(|to| format!(" to {to}")).unwrap_or_default();
                        format!("Pushed {}{to}", pushed.branch)
                    }
                    Some(_) => format!("{branch} was already pushed"),
                    None => format!("{branch} needed no push"),
                };
                return Err(Stopped::Failed(Failed {
                    message: format!(
                        "{done}, but could not open the pull request. {}",
                        failed.message
                    ),
                    error: failed.error,
                }));
            }
            Err(failed) => return Err(failed.into()),
        };
        opened.hooks_skipped = self.hooked && needs;
        Ok(opened)
    }

    async fn push(
        &self,
        forge: &Forge,
        branch: &str,
        expected: Option<&str>,
    ) -> Result<talia_git::Pushed, Failed> {
        let pushed = self
            .git
            .push_current_branch(&self.cwd, Some(branch), expected.or(Some(branch)))
            .await;
        let pushed = match pushed {
            Ok(pushed) => pushed,
            Err(error) => {
                let detail = match &error {
                    talia_git::Error::Git(error) => {
                        let reason = error
                            .reason
                            .map(|reason| format!(" ({})", reason.wire_name()));
                        format!("{}{}", error.detail, reason.unwrap_or_default())
                    }
                    talia_git::Error::Exit(error) => error.detail.clone(),
                    other => other.to_string(),
                };
                return Err(self.refused(format!("Could not push {branch}: {detail}")));
            }
        };
        if pushed.status == PushedStatus::Pushed && forge.is_github() {
            self.git
                .share_branch_base_with_gh(&self.cwd, &pushed.branch)
                .await;
        }
        Ok(pushed)
    }

    async fn request(
        &self,
        forge: &Forge,
        input: &AgentPullRequest,
        pushed_to: Option<(&str, &str)>,
    ) -> Result<OpenedForAgent, Failed> {
        let status = self.status().await?;
        self.still_on(input, &status)?;
        let Some(branch) = status.branch.as_deref() else {
            let cwd = self.cwd.to_string_lossy();
            let detail = "Cannot create a pull request from detached HEAD.";
            return Err(manager("runPrStep", &cwd, detail, None, None));
        };
        let mut told = |_: String| {};
        let changes = self.changes();
        let Some(requests) = changes.pull_requests(forge) else {
            return Err(changes
                .open(forge, &status, branch, pushed_to, &mut told)
                .await);
        };
        let stop = CancellationToken::new();
        let opening = Opening {
            status: &status,
            branch,
            pushed_to,
            writing: None,
            reads: None,
            thread: None,
            stop: &stop,
            terms: forge.terms(),
            given: Some(Given {
                title: &input.title,
                body: &input.body,
                base: input.base.as_deref(),
                draft: input.draft,
            }),
        };
        let made = requests.open(opening, &mut told).await?;
        let base = made["baseBranch"].as_str();
        let stacked_on = match base {
            Some(base) => {
                let default = self.default_branch().await;
                default.filter(|default| default != base).map(|_| base)
            }
            None => None,
        };
        let created = made["status"] == "created";
        let url = made["url"].as_str().map(str::to_owned);
        Ok(OpenedForAgent {
            created,
            draft: (created && url.is_some()).then(|| made["isDraft"] == true),
            url,
            head: made["headBranch"].as_str().unwrap_or(branch).to_owned(),
            hooks_skipped: false,
            stacked_on: stacked_on.map(str::to_owned),
        })
    }
}

/// The worktree of this repository that has `branch` checked out
/// (`worktreeOfBranch`).
async fn worktree_of(git: &GitDriver, cwd: &str, branch: &str) -> Result<PathBuf, Failed> {
    let refused = |detail: String| manager(OPERATION, cwd, detail, None, None);
    let name = format!("refs/heads/{branch}");
    let args = [
        "for-each-ref",
        "--format=%(refname)%00%(worktreepath)%00",
        &name,
    ];
    let listed = git
        .run(Invoke::new(
            "GitManager.worktreeOfBranch",
            Path::new(cwd),
            args,
        ))
        .await?;
    // The pattern also matches refs under `<branch>/`, and a path may hold a
    // newline.
    let fields: Vec<&str> = listed
        .stdout
        .split('\0')
        .map(|field| field.strip_prefix('\n').unwrap_or(field))
        .collect();
    let found = fields.chunks(2).find(|pair| pair[0] == name);
    let Some(found) = found else {
        return Err(refused(format!(
            "This repository has no local branch {branch}. Nothing was pushed."
        )));
    };
    let worktree = found.get(1).copied().unwrap_or_default();
    if worktree.is_empty() {
        return Err(refused(format!(
            "{branch} is not checked out in any worktree of this repository. Nothing was pushed. \
             Check it out in a worktree, then try again."
        )));
    }
    // Git keeps the path of a worktree that was moved by hand, and anything may
    // be there now.
    let own = common_dir(git, Path::new(cwd)).await;
    if own.is_none() || own != common_dir(git, Path::new(worktree)).await {
        return Err(refused(format!(
            "{worktree}, where Git lists {branch}, is not a worktree of this repository now. \
             Nothing was pushed. Run git worktree repair or prune, then try again."
        )));
    }
    Ok(PathBuf::from(worktree))
}

/// The first line a command in `cwd` answers, when it succeeds.
async fn answered(git: &GitDriver, cwd: &Path, args: &[&str]) -> Option<String> {
    let invoke = Invoke::new("GitManager.worktreeOfBranch.commonDir", cwd, args);
    let done = git.run(invoke).await.ok()?;
    Some(done.stdout.trim_end_matches('\n').to_owned())
}

async fn common_dir(git: &GitDriver, checkout: &Path) -> Option<PathBuf> {
    let checkout = tokio::fs::canonicalize(checkout).await.ok()?;
    let found = answered(git, &checkout, &["rev-parse", "--git-common-dir"]).await?;
    tokio::fs::canonicalize(checkout.join(found)).await.ok()
}

/// Whether a push from `cwd` would run a hook of the repository: a `pre-push`
/// or `reference-transaction` file Git may execute, or one its configuration
/// defines (`readPushHooks`). A doubt counts as one.
async fn has_push_hooks(git: &GitDriver, cwd: &Path) -> bool {
    let Some(folder) = answered(git, cwd, &["rev-parse", "--git-path", "hooks"]).await else {
        return true;
    };
    let folder = cwd.join(folder);
    for name in ["pre-push", "reference-transaction"] {
        let Ok(found) = tokio::fs::metadata(folder.join(name)).await else {
            continue;
        };
        #[cfg(unix)]
        let runs = std::os::unix::fs::PermissionsExt::mode(&found.permissions()) & 0o111 != 0;
        #[cfg(not(unix))]
        let runs = true;
        if found.is_file() && runs {
            return true;
        }
    }
    let configured = git.configured_hooks(cwd).await;
    configured.map_or(true, |hooks| {
        hooks.iter().any(|hook| !hook.push_events.is_empty())
    })
}
