//! Opening a pull request for the branch of a checkout (`openPrFromBranch`,
//! `runPrStep` and `resolvePrBase` of `GitManager.ts`).

use std::path::Path;

use serde_json::{Value, json};
use talia_contracts_rpc::GitManagerFailureReason as Reason;
use talia_git::{ChangeRequestBase, GitDriver, Published, StatusDetails};
use talia_kernel::{OpenPullRequest, PublishedHead, PullRequestCreation, Reads};
use tokio_util::sync::CancellationToken;

use crate::change_request::{Terms, forge_failed};
use crate::failed::{Failed, manager, unwritten};
use crate::template;
use crate::thread_context::{self, ThreadContext};
use crate::writing::{Change, Writing};

/// What the pull request of one checkout is made with.
pub(crate) struct PullRequests<'a> {
    /// `github`, `gitlab` or `azure-devops`, as errors name it.
    pub provider: &'static str,
    pub git: &'a GitDriver,
    pub cwd: &'a Path,
    pub creation: &'a dyn PullRequestCreation,
}

/// What it takes beyond that to open one.
pub(crate) struct Opening<'a> {
    pub status: &'a StatusDetails,
    pub branch: &'a str,
    /// The push remote and the branch there as `remote/branch`, when the push
    /// went to one that the branch does not track.
    pub pushed_to: Option<(&'a str, &'a str)>,
    /// `None` on a server that has no model.
    pub writing: Option<&'a Writing>,
    pub reads: Option<&'a dyn Reads>,
    pub thread: Option<&'a str>,
    pub stop: &'a CancellationToken,
    pub terms: Terms,
    /// What an agent wrote, in place of what a model would.
    pub given: Option<Given<'a>>,
}

/// A title and description that are not the model's to write.
pub(crate) struct Given<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// The branch to open into, when one is named.
    pub base: Option<&'a str>,
    pub draft: bool,
}

impl PullRequests<'_> {
    /// Where `branch` is published, as `remote/branch` of `remote` says.
    pub async fn head(
        &self,
        branch: &str,
        upstream_ref: Option<&str>,
        remote: Option<&str>,
    ) -> PublishedHead {
        let cwd = self.cwd.to_string_lossy();
        self.creation
            .published_head(&cwd, branch, upstream_ref, remote)
            .await
    }

    pub async fn open_of(
        &self,
        head: &PublishedHead,
        base: Option<&str>,
    ) -> Result<Option<OpenPullRequest>, Failed> {
        let cwd = self.cwd.to_string_lossy();
        let found = self.creation.open_pull_request(&cwd, head, base).await;
        found.map_err(|failure| forge_failed(self.cwd, self.provider, failure))
    }

    /// `resolvePrBase`
    pub async fn base(
        &self,
        branch: &str,
        upstream_ref: Option<&str>,
        head: &PublishedHead,
    ) -> Result<ChangeRequestBase, Failed> {
        let upstream = upstream_ref.filter(|_| !head.cross_repository);
        let remote = head.remote_name.as_deref();
        let recorded = self
            .git
            .recorded_change_request_base(self.cwd, branch, upstream, remote)
            .await?;
        if let Some(recorded) = recorded {
            return Ok(recorded);
        }
        let cwd = self.cwd.to_string_lossy();
        // A host that cannot be asked leaves it to the remote's records.
        let named = self.creation.default_branch(&cwd).await.ok().flatten();
        let branch = match named {
            Some(named) => named,
            None => self.git.default_change_request_base(self.cwd).await?,
        };
        Ok(ChangeRequestBase {
            revision: branch.clone(),
            branch,
        })
    }

    /// The `pr` step of the result. `told` hears the label of each new phase.
    pub async fn open(
        &self,
        opening: Opening<'_>,
        told: &mut (dyn FnMut(String) + Send),
    ) -> Result<Value, Failed> {
        let Opening {
            status,
            branch,
            pushed_to,
            ..
        } = opening;
        // A fetch limited to some branches can leave a published one without
        // an upstream, and then the remote is asked.
        let pushed = if status.has_upstream {
            pushed_to.map(|(remote, full)| (remote.to_owned(), full.to_owned()))
        } else {
            Some(self.published(branch, pushed_to).await?)
        };
        let head = match &pushed {
            Some((remote, full)) => self.head(branch, Some(full), Some(remote)).await,
            None => {
                let upstream = status.upstream_ref.as_deref();
                self.head(branch, upstream, None).await
            }
        };
        // A head can be open into several bases: only one into the named one
        // is this request.
        let named = opening.given.as_ref().and_then(|given| given.base);
        if let Some(found) = self.open_of(&head, named).await? {
            return Ok(json!({
                "status": "opened_existing",
                "url": found.url,
                "number": found.number,
                "baseBranch": found.base,
                "headBranch": found.head,
                "title": found.title,
            }));
        }
        // A request made now would leave those out. The count is against the
        // upstream, which a push elsewhere leaves behind.
        if status.has_upstream && pushed_to.is_none() && status.ahead_count > 0 {
            let commits = status.ahead_count;
            let plural = if commits == 1 { "" } else { "s" };
            return Err(self.refused(
                format!(
                    "The branch has {commits} unpushed commit{plural}. Push before opening the PR."
                ),
                Reason::UnpushedCommits,
            ));
        }
        let upstream = status.upstream_ref.as_deref();
        let mut base = self.base(branch, upstream, &head).await?;
        if let Some(named) = named {
            base.branch = named.to_owned();
            base.revision = named.to_owned();
        }
        let (title, body) = match &opening.given {
            Some(given) => (given.title.to_owned(), given.body.to_owned()),
            None => self.written(&opening, &base, &head, told).await?,
        };
        told(format!("Creating {}...", opening.terms.singular));
        let cwd = self.cwd.to_string_lossy();
        let draft = opening.given.as_ref().is_some_and(|given| given.draft);
        let creation = self.creation;
        let opened = if draft {
            creation
                .create_draft_pull_request(&cwd, &head, &base.branch, &title, &body)
                .await
        } else {
            creation
                .create_pull_request(&cwd, &head, &base.branch, &title, &body)
                .await
        };
        opened.map_err(|failure| forge_failed(self.cwd, self.provider, failure))?;
        // It exists now, so a lookup that fails only loses what it would add.
        let created = match self.open_of(&head, Some(&base.branch)).await {
            Ok(created) => created,
            Err(failed) => {
                tracing::warn!(error = %failed.message, "lookup after opening a pull request");
                None
            }
        };
        let Some(created) = created else {
            return Ok(json!({
                "status": "created",
                "baseBranch": base.branch,
                "headBranch": head.head_branch,
                "title": title,
            }));
        };
        let mut made = json!({
            "status": "created",
            "url": created.url,
            "number": created.number,
            "baseBranch": created.base,
            "headBranch": created.head,
            "title": created.title,
        });
        if created.draft {
            made["isDraft"] = true.into();
        }
        Ok(made)
    }

    /// The remote that has the local branch's commit, and the branch there as
    /// `remote/branch` (`verifyPublishedPrHead`).
    async fn published(
        &self,
        branch: &str,
        pushed_to: Option<(&str, &str)>,
    ) -> Result<(String, String), Failed> {
        let target = match pushed_to {
            Some((remote, full)) => {
                let name = full.strip_prefix(&format!("{remote}/"));
                let name = name.or_else(|| full.split_once('/').map(|(_, name)| name));
                Some((remote.to_owned(), name.unwrap_or(full).to_owned()))
            }
            None => {
                let target = self
                    .git
                    .resolve_push_target(self.cwd, branch, false)
                    .await?;
                target.map(|target| (target.remote_name, target.branch_name))
            }
        };
        if let Some((remote, name)) = target {
            let there = self
                .git
                .published_head_of(self.cwd, branch, &remote, &name)
                .await?;
            match there {
                None => {
                    let detail = "Could not verify the remote branch for the pull request.";
                    let cwd = self.cwd.to_string_lossy();
                    return Err(manager("runPrStep", &cwd, detail, None, None));
                }
                Some(Published::Current) => {
                    let full = format!("{remote}/{name}");
                    return Ok((remote, full));
                }
                Some(Published::Other) => {
                    return Err(self.refused(
                        "The remote branch points to a different commit. Push before opening the \
                         pull request.",
                        Reason::UnpushedCommits,
                    ));
                }
                Some(Published::Missing) => {}
            }
        }
        Err(self.refused(
            "Current branch has not been pushed. Push before creating a PR.",
            Reason::NotPushed,
        ))
    }

    /// The title and the description, as the model writes them.
    async fn written(
        &self,
        opening: &Opening<'_>,
        base: &ChangeRequestBase,
        head: &PublishedHead,
        told: &mut (dyn FnMut(String) + Send),
    ) -> Result<(String, String), Failed> {
        told(format!("Generating {} content...", opening.terms.short));
        const OPERATION: &str = "generatePrContent";
        let Some(writing) = opening.writing else {
            let detail = "This server cannot write a pull request description yet.";
            return Err(unwritten(OPERATION, detail));
        };
        let from = self
            .git
            .change_request_range_base(self.cwd, &base.revision)
            .await?;
        let range = self.git.range_context(self.cwd, &from).await?;
        let template = match writing.follows_templates() {
            true => template::detect(self.git, self.cwd, &from, self.provider).await,
            false => None,
        };
        let thread = match (opening.reads, opening.thread) {
            (Some(reads), Some(thread)) => {
                thread_context::read(reads, thread, &writing.settings).await
            }
            _ => ThreadContext::default(),
        };
        let change = Change {
            base: &base.branch,
            head: &head.head_branch,
            commits: &range.commit_summary,
            stat: &range.diff_summary,
            patch: &range.diff_patch,
            template: template.as_deref(),
            thread: thread.digest.as_deref(),
            producers: &thread.producers,
        };
        let written = tokio::select! {
            written = writing.pull_request(&change) => written,
            () = opening.stop.cancelled() => return Err(talia_git::Error::Cancelled.into()),
        };
        written.map_err(|detail| unwritten(OPERATION, detail))
    }

    fn refused(&self, detail: impl Into<String>, reason: Reason) -> Failed {
        let cwd = self.cwd.to_string_lossy();
        manager("runPrStep", &cwd, detail, Some(reason), None)
    }
}
