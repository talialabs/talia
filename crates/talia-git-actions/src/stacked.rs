//! `git.runStackedAction`: commit and push as one action, told as it goes
//! (`runStackedAction` of `GitWorkflowService.ts` and `GitManager.ts`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{RpcError, RpcRequest, RpcSink, Streaming, Want};
use talia_contracts_rpc::{
    GitRefName, GitRunStackedActionInput, GitStackedAction, VcsSwitchRefInput,
};
use talia_fold::change_request_key;
use talia_git::{
    CommitOptions, GitDriver, GitProgress, LocalStatusOptions, OutputStream, Pushed, PushedStatus,
    RemoteStatusDetails, RemoteStatusOptions, Stage, StatusDetails,
    resolve_auto_feature_branch_name, sanitize_feature_branch_name,
};
use talia_kernel::{DispatchOptions, Dispatcher, PullRequestCreation, Reads, SourceControlModel};
use talia_model::ClientCommand;
use talia_vcs::GitActionHost;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

use crate::change_request::{ChangeRequests, Forge};
use crate::checkout::checkout_root;
use crate::failed::{Failed, manager, unwritten};
use crate::feature::{Shared, decode};
use crate::pull_request::Opening;
use crate::words::{Message, description, progress_line, typed_message};
use crate::workspaces::Workspaces;
use crate::writing::{Writing, Written};

const WORKFLOW: &str = "GitWorkflowService.runStackedAction";
const COMMIT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const INDEX_SYNC_FAILED: &str =
    "Git could not update its index after the commit. Check git status before your next commit.";

pub(crate) struct StackedActions {
    pub services: Shared,
    pub host: Want<dyn GitActionHost>,
    pub model: Want<dyn SourceControlModel>,
    pub creation: Want<dyn PullRequestCreation>,
    pub reads: Want<dyn Reads>,
    pub dispatcher: Want<dyn Dispatcher>,
}

#[async_trait]
impl Streaming for StackedActions {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        let input: GitRunStackedActionInput = decode(request.payload)?;
        // The action runs apart, so that it puts the index back after the
        // client has left and this future is gone.
        let stop = request.cancelled.child_token();
        let _stop_when_left = stop.clone().drop_guard();
        let (events, mut told) = unbounded_channel();
        let services = self.services.get();
        let cwd = input.cwd.as_str().to_owned();
        let action = Action {
            git: services.git.with_cancel(stop.clone()),
            gh: services.has_program("gh"),
            host: self.host.get().cloned(),
            model: self.model.get().cloned(),
            creation: self.creation.get().cloned(),
            reads: self.reads.get().cloned(),
            dispatcher: self.dispatcher.get().cloned(),
            link: services.new_id(),
            workspaces: services.workspaces.clone(),
            teller: Teller {
                events,
                head: [
                    ("actionId".to_owned(), json!(input.action_id)),
                    ("cwd".to_owned(), json!(cwd)),
                    ("action".to_owned(), json!(input.action)),
                ]
                .into_iter()
                .collect(),
            },
            cwd: PathBuf::from(cwd),
            input,
            stop: stop.clone(),
        };
        let running = tokio::spawn(action.run());
        while let Some(event) = told.recv().await {
            if sink.send(vec![event]).await.is_err() {
                stop.cancel();
                break;
            }
        }
        running
            .await
            .unwrap_or_else(|error| Err(RpcError::Die(error.to_string())))
    }
}

/// Sends progress events, each with what all of them begin with.
#[derive(Clone)]
struct Teller {
    events: UnboundedSender<Value>,
    head: Map<String, Value>,
}

impl Teller {
    fn tell(&self, event: Value) {
        let mut whole = self.head.clone();
        if let Value::Object(fields) = event {
            whole.extend(fields);
        }
        // Nobody is left to hear it otherwise.
        let _ = self.events.send(Value::Object(whole));
    }

    fn phase(&self, phase: &str, label: &str, created: Option<&str>) {
        let mut event = json!({ "kind": "phase_started", "phase": phase, "label": label });
        if let Some(created) = created {
            event["createdBranch"] = created.into();
        }
        self.tell(event);
    }
}

/// How far an action got, for the event that says it failed.
#[derive(Default)]
struct Reached {
    phase: Option<&'static str>,
    created_branch: Option<String>,
}

/// What a commit is made with.
struct Suggestion {
    message: Message,
    /// A name for a new branch.
    branch: Option<String>,
}

struct Committed {
    /// As the result has it.
    step: Value,
    /// The new commit and its subject.
    made: Option<(String, String)>,
    index_sync_failed: bool,
}

struct Action {
    git: GitDriver,
    gh: bool,
    host: Option<Arc<dyn GitActionHost>>,
    model: Option<Arc<dyn SourceControlModel>>,
    creation: Option<Arc<dyn PullRequestCreation>>,
    reads: Option<Arc<dyn Reads>>,
    dispatcher: Option<Arc<dyn Dispatcher>>,
    /// For the command that links a new pull request to its thread.
    link: String,
    workspaces: Workspaces,
    teller: Teller,
    cwd: PathBuf,
    input: GitRunStackedActionInput,
    stop: CancellationToken,
}

impl Action {
    async fn run(self) -> Result<(), RpcError> {
        let done = self.in_checkout().await;
        // A branch or commit can land before a later step fails.
        if let Some(host) = &self.host {
            host.refresh_status(self.input.cwd.as_str()).await;
        }
        done
    }

    async fn in_checkout(&self) -> Result<(), RpcError> {
        let root = checkout_root(&self.git, WORKFLOW, self.input.cwd.as_str()).await?;
        // No branch switch or pull until the action is over. A turn may start
        // during a push.
        let _lease = match &self.host {
            Some(host) => Some(tokio::select! {
                lease = host.hold_for_action(&root) => lease,
                () = self.stop.cancelled() => return Err(RpcError::Interrupted),
            }),
            None => None,
        };
        let mut reached = Reached::default();
        // Before anything is staged: in a half worktree each file that git did
        // not write yet would be committed as deleted.
        let unfinished = match &self.host {
            Some(host) => host.unfinished(self.input.cwd.as_str()).await,
            None => None,
        };
        let done = match unfinished {
            Some(why) => Err(self.refused(why)),
            None => self.steps(&root, &mut reached).await,
        };
        match done {
            Ok(result) => {
                let pr = result["pr"].clone();
                let pushed = result["push"]["status"] == "pushed";
                self.teller
                    .tell(json!({ "kind": "action_finished", "result": result }));
                self.link(&pr).await;
                if pushed {
                    self.read_pull_requests_again().await;
                }
                Ok(())
            }
            Err(Failed {
                error: RpcError::Interrupted,
                ..
            }) => Err(RpcError::Interrupted),
            Err(failed) => {
                let mut event = json!({
                    "kind": "action_failed",
                    "phase": reached.phase,
                    "message": failed.message.trim(),
                });
                if let Some(branch) = reached.created_branch {
                    event["createdBranch"] = branch.into();
                }
                self.teller.tell(event);
                Err(failed.error)
            }
        }
    }

    /// `refreshPushedPullRequests`: the push can have opened or moved one.
    async fn read_pull_requests_again(&self) {
        let Some(creation) = &self.creation else {
            return;
        };
        let (thread, named) = (id(&self.input.thread_id), id(&self.input.project_id));
        let cwd = self.input.cwd.as_str();
        if let Some(project) = self.workspaces.project_of(thread, named, cwd).await {
            creation.pushed(&project).await;
        }
    }

    fn refused(&self, detail: String) -> Failed {
        manager(
            "runStackedAction",
            self.input.cwd.as_str(),
            detail,
            None,
            None,
        )
    }

    fn changes(&self) -> ChangeRequests<'_> {
        ChangeRequests {
            git: &self.git,
            cwd: &self.cwd,
            gh: self.gh,
            creation: self.creation.as_deref(),
        }
    }

    async fn status(&self) -> Result<StatusDetails, Failed> {
        let options = LocalStatusOptions {
            include_numstat: false,
            ..LocalStatusOptions::default()
        };
        Ok(self.git.status_details(&self.cwd, options).await?)
    }

    async fn needs_push(&self, status: &StatusDetails) -> Result<bool, Failed> {
        needs_push(&self.git, &self.cwd, status).await
    }

    /// The pull request a thread's action opened, or found open, is shown on
    /// the thread (`linkCreatedPullRequest`). The action has succeeded already,
    /// so a link that cannot be made is dropped.
    async fn link(&self, pr: &Value) {
        let (Some(dispatcher), Some(thread)) = (&self.dispatcher, id(&self.input.thread_id)) else {
            return;
        };
        let Some(command) = link_command(&self.link, &thread, pr) else {
            return;
        };
        let command = match serde_json::from_value::<ClientCommand>(command) {
            Ok(command) => command,
            Err(error) => {
                tracing::warn!(%error, "could not link a pull request to its thread");
                return;
            }
        };
        let dispatched = dispatcher.dispatch(command.into(), DispatchOptions::default());
        if let Err(error) = dispatched.await {
            tracing::warn!(%error, "could not link a pull request to its thread");
        }
    }

    /// Everything between the lease and the last event; returns the result.
    async fn steps(&self, root: &str, reached: &mut Reached) -> Result<Value, Failed> {
        use GitStackedAction::{Commit, CommitPush, CommitPushPr, CreatePr, Push};

        // Up to the push (`withLocalChanges`).
        let local = match &self.host {
            Some(host) => Some(tokio::select! {
                local = host.hold_local_changes(root) => local,
                () = self.stop.cancelled() => return Err(RpcError::Interrupted.into()),
            }),
            None => None,
        };
        let action = self.input.action;
        let cwd = self.input.cwd.as_str();
        let wants_pr = matches!(action, CreatePr | CommitPushPr);
        let wants_commit = matches!(action, Commit | CommitPush | CommitPushPr);
        let feature = self.input.feature_branch.flatten() == Some(true);
        let expected = self.input.expected_branch.clone().flatten();
        let expected = expected.as_ref().map(|name| name.as_str());
        // A feature branch moves the checkout on purpose.
        let step_branch = expected.filter(|_| !feature);
        let message = self.input.commit_message.clone().flatten();
        let message = message.as_ref().map(|message| message.as_str());

        let initial = self.status().await?;
        let wants_push = match action {
            Push | CommitPush | CommitPushPr => true,
            CreatePr => self.needs_push(&initial).await?,
            Commit => false,
        };
        if feature && !wants_commit {
            let detail = "Feature-branch checkout is only supported for commit actions.";
            return Err(self.refused(detail.to_owned()));
        }
        let phases: Vec<&str> = [
            (feature, "branch"),
            (wants_commit, "commit"),
            (wants_push, "push"),
            (wants_pr, "pr"),
        ]
        .into_iter()
        .filter_map(|(wanted, phase)| wanted.then_some(phase))
        .collect();
        self.teller
            .tell(json!({ "kind": "action_started", "phases": phases }));

        if !feature && initial.branch.is_none() {
            if wants_push {
                return Err(self.refused("Cannot push from detached HEAD.".to_owned()));
            }
            if wants_pr {
                let detail = "Cannot create a pull request from detached HEAD.";
                return Err(self.refused(detail.to_owned()));
            }
        }
        if let Some(expected) = expected
            && initial.branch.as_deref() != Some(expected)
        {
            return Err(self.refused(format!(
                "{expected} is no longer checked out at {cwd}. Nothing was changed."
            )));
        }

        let mut created = None;
        let mut suggested = None;
        if feature {
            reached.phase = Some("branch");
            self.teller
                .phase("branch", "Preparing feature branch...", None);
            let (name, suggestion) = self
                .feature_branch(initial.branch.as_deref(), message, reached)
                .await?;
            created = Some(name);
            suggested = Some(suggestion);
        }

        let current = created.as_deref().or(initial.branch.as_deref());
        let forge = self.changes().forge().await?;
        // A stale or missing `origin/HEAD` hides the default branch from the
        // status, so this is checked before anything is committed or pushed.
        if wants_pr
            && !feature
            && let Some(branch) = &initial.branch
        {
            self.changes()
                .ensure_not_base(&forge, &initial, branch)
                .await?;
        }

        let committed = if wants_commit {
            reached.phase = Some("commit");
            self.commit(current, message, suggested, step_branch)
                .await?
        } else {
            Committed {
                step: json!({ "status": "skipped_not_requested" }),
                made: None,
                index_sync_failed: false,
            }
        };

        drop(local);

        let pushed = if wants_push {
            self.teller.phase("push", "Pushing...", None);
            reached.phase = Some("push");
            // A change request is opened for the pushed branch, so push it by
            // name.
            let by_name = step_branch.or(current.filter(|_| wants_pr));
            let pushed = self
                .git
                .push_current_branch(&self.cwd, current, by_name)
                .await?;
            if pushed.status == PushedStatus::Pushed && forge.is_github() {
                self.git
                    .share_branch_base_with_gh(&self.cwd, &pushed.branch)
                    .await;
            }
            Some(pushed)
        } else {
            None
        };

        let pr = match wants_pr {
            true => Some(
                self.change_request(&forge, current, pushed.as_ref(), reached)
                    .await?,
            ),
            false => None,
        };

        let toast = self
            .toast(&forge, &committed, pushed.as_ref(), pr.as_ref(), feature)
            .await?;
        let branch = created.map_or_else(
            || json!({ "status": "skipped_not_requested" }),
            |name| json!({ "status": "created", "name": name }),
        );
        Ok(json!({
            "action": action,
            "branch": branch,
            "commit": committed.step,
            "push": pushed.as_ref().map_or_else(
                || json!({ "status": "skipped_not_requested" }),
                push_step,
            ),
            "pr": pr.unwrap_or_else(|| json!({ "status": "skipped_not_requested" })),
            "toast": toast,
        }))
    }

    /// The `pr` step (`runPrStep`).
    async fn change_request(
        &self,
        forge: &Forge,
        branch: Option<&str>,
        pushed: Option<&Pushed>,
        reached: &mut Reached,
    ) -> Result<Value, Failed> {
        let label = format!("Preparing {}...", forge.terms().short);
        self.teller.phase("pr", &label, None);
        reached.phase = Some("pr");
        let status = self.status().await?;
        let cwd = self.input.cwd.as_str();
        // The push sent this branch, so the request must not follow a later
        // checkout.
        if let Some(sent) = branch
            && status.branch.as_deref() != Some(sent)
        {
            let detail = format!(
                "{sent} is no longer checked out at {cwd}. No pull request was opened. Try again."
            );
            let reason = talia_contracts_rpc::GitManagerFailureReason::HeadMoved;
            return Err(manager(
                "createPullRequest",
                cwd,
                detail,
                Some(reason),
                None,
            ));
        }
        let Some(branch) = status.branch.as_deref() else {
            let detail = "Cannot create a pull request from detached HEAD.";
            let reason = talia_contracts_rpc::GitManagerFailureReason::DetachedHead;
            return Err(manager("runPrStep", cwd, detail, Some(reason), None));
        };
        let pushed_to = pushed.and_then(|pushed| {
            let remote = pushed.push_remote.as_deref()?;
            Some((remote, pushed.upstream_branch.as_deref()?))
        });
        let mut told = |label: String| self.teller.phase("pr", &label, None);
        let Some(requests) = self.changes().pull_requests(forge) else {
            let changes = self.changes();
            let refused = changes.open(forge, &status, branch, pushed_to, &mut told);
            return Err(refused.await);
        };
        let writing = match &self.model {
            Some(model) => Some(self.writing(Arc::clone(model)).await?),
            None => None,
        };
        let thread = id(&self.input.thread_id);
        let opening = Opening {
            status: &status,
            branch,
            pushed_to,
            writing: writing.as_ref(),
            reads: self.reads.as_deref(),
            thread: thread.as_deref(),
            stop: &self.stop,
            terms: forge.terms(),
            given: None,
        };
        requests.open(opening, &mut told).await
    }

    /// The open pull request of a branch that was just pushed, where one can be
    /// looked for. A failure to is not the push's.
    async fn open_request_of(&self, forge: &Forge, status: &RemoteStatusDetails) -> Option<String> {
        let requests = self.changes().pull_requests(forge)?;
        let branch = status.branch.as_deref()?;
        let upstream = status.upstream_ref.as_deref();
        let head = requests.head(branch, upstream, None).await;
        let found = requests.open_of(&head, None).await.ok()?;
        Some(found?.url)
    }

    /// The closing notice (`buildCompletionToast`).
    async fn toast(
        &self,
        forge: &Forge,
        committed: &Committed,
        pushed: Option<&Pushed>,
        pr: Option<&Value>,
        new_branch: bool,
    ) -> Result<Value, Failed> {
        let short = |sha: &str| sha.get(..7).unwrap_or(sha).to_owned();
        let sent = pushed.filter(|pushed| pushed.status == PushedStatus::Pushed);
        let request =
            pr.filter(|pr| matches!(pr["status"].as_str(), Some("created" | "opened_existing")));
        let term = forge.terms().short;
        let (title, subject) = match (request, sent, &committed.made) {
            (Some(request), _, _) => {
                let done = if request["status"] == "created" {
                    "Created"
                } else {
                    "Opened"
                };
                let number = request["number"]
                    .as_i64()
                    .map_or_else(String::new, |number| format!(" #{number}"));
                (format!("{done} {term}{number}"), request["title"].as_str())
            }
            (None, Some(pushed), made) => {
                let commit = made
                    .as_ref()
                    .map_or_else(String::new, |(sha, _)| format!(" {}", short(sha)));
                let to = pushed.upstream_branch.as_deref().unwrap_or(&pushed.branch);
                let subject = made.as_ref().map(|(_, subject)| subject.as_str());
                (format!("Pushed{commit} to {to}"), subject)
            }
            (None, None, Some((sha, subject))) => {
                (format!("Committed {}", short(sha)), Some(subject.as_str()))
            }
            (None, None, None) => ("Done".to_owned(), None),
        };

        let status = if self.input.action == GitStackedAction::Commit {
            None
        } else {
            let options = RemoteStatusOptions {
                refresh_upstream: false,
                include_ahead_of_default: false,
                require_divergence: false,
            };
            match self.git.status_details_remote(&self.cwd, options).await {
                Ok(status) => Some(status),
                Err(error) if error.is_cancelled() => return Err(error.into()),
                Err(_) => None,
            }
        };
        let on_default = status
            .as_ref()
            .is_some_and(|status| status.branch.is_some() && status.is_default_branch);
        let given = request.and_then(|request| request["url"].as_str().map(str::to_owned));
        // A push may have added to a request that is open already.
        let pushes = matches!(
            self.input.action,
            GitStackedAction::Push | GitStackedAction::CommitPush
        );
        let found = match &status {
            Some(status)
                if pushes
                    && sent.is_some()
                    && !new_branch
                    && !on_default
                    && given.is_none()
                    && status.has_upstream =>
            {
                self.open_request_of(forge, status).await
            }
            _ => None,
        };
        let open = found.or(given);
        let cta = if self.input.action == GitStackedAction::Commit {
            match committed.made {
                Some(_) => {
                    json!({ "kind": "run_action", "label": "Push", "action": { "kind": "push" } })
                }
                None => json!({ "kind": "none" }),
            }
        } else if let Some(url) = open.filter(|_| !on_default || request.is_some()) {
            json!({ "kind": "open_pr", "label": format!("View {term}"), "url": url })
        } else if pushes && sent.is_some() && status.is_some() && !on_default {
            let label = format!("Create {term}");
            json!({ "kind": "run_action", "label": label, "action": { "kind": "create_pr" } })
        } else {
            json!({ "kind": "none" })
        };

        let mut toast = json!({ "title": title.trim(), "cta": cta });
        let said = if committed.index_sync_failed {
            Some(INDEX_SYNC_FAILED.to_owned())
        } else {
            subject.and_then(description)
        };
        if let Some(said) = said {
            toast["description"] = said.into();
        }
        Ok(toast)
    }

    /// What to commit with; `None` when there is nothing to commit
    /// (`resolveCommitAndBranchSuggestion`).
    async fn suggest(
        &self,
        branch: Option<&str>,
        message: Option<&str>,
        include_branch: bool,
    ) -> Result<Option<Suggestion>, Failed> {
        let typed = message.and_then(typed_message);
        let files = self.input.file_paths.as_ref().and_then(Option::as_deref);
        let context = self
            .git
            .prepare_commit_context(&self.cwd, files, typed.is_none())
            .await?;
        let Some(context) = context else {
            return Ok(None);
        };
        if let Some(message) = typed {
            let name = include_branch.then(|| sanitize_feature_branch_name(&message.subject));
            return Ok(Some(Suggestion {
                message,
                branch: name,
            }));
        }
        let Some(model) = &self.model else {
            return Err(unwritten(
                "generateCommitMessage",
                "This server cannot write a commit message yet. Type one and try again.",
            ));
        };
        let written = async {
            let writing = self.writing(Arc::clone(model)).await?;
            let (summary, patch) = (&context.staged_summary, &context.staged_patch);
            let written = writing.commit(branch, summary, patch, include_branch);
            written
                .await
                .map_err(|detail| unwritten("generateCommitMessage", detail))
        };
        let Written { message, branch } = tokio::select! {
            written = written => written?,
            () = self.stop.cancelled() => return Err(RpcError::Interrupted.into()),
        };
        Ok(Some(Suggestion { message, branch }))
    }

    /// Who writes for this action, in the style its project wants.
    async fn writing(&self, model: Arc<dyn SourceControlModel>) -> Result<Writing, Failed> {
        let settings = serde_json::to_value(&*self.workspaces.settings.current())
            .map_err(|error| RpcError::Die(error.to_string()))?;
        let cwd = self.input.cwd.as_str();
        let project_id = self
            .workspaces
            .project_of(id(&self.input.thread_id), id(&self.input.project_id), cwd)
            .await;
        Ok(Writing {
            model,
            git: self.git.clone(),
            settings,
            cwd: self.cwd.clone(),
            project_id,
        })
    }

    /// `runFeatureBranchStep`: makes and checks out a branch for the commit.
    async fn feature_branch(
        &self,
        branch: Option<&str>,
        message: Option<&str>,
        reached: &mut Reached,
    ) -> Result<(String, Suggestion), Failed> {
        // A detached checkout is known by its commit; an unborn one has neither.
        let start_of = async |branch: Option<&str>| {
            let head = self.git.commit_of_head(&self.cwd).await?;
            let named = branch.map(|branch| format!("refs/heads/{branch}"));
            Ok::<_, Failed>(head.map(|head| named.unwrap_or(head)))
        };
        let cwd = self.input.cwd.as_str();
        let start = start_of(branch).await?;
        let Some(suggestion) = self.suggest(branch, message, true).await? else {
            return Err(manager(
                "runFeatureBranchStep",
                cwd,
                "Cannot create a feature branch because there are no changes to commit.",
                None,
                None,
            ));
        };
        let preferred = suggestion
            .branch
            .clone()
            .unwrap_or_else(|| sanitize_feature_branch_name(&suggestion.message.subject));
        let mut names = self.git.list_local_branch_names(&self.cwd).await?;
        if let (None, Some(branch)) = (&start, branch) {
            names.push(branch.to_owned());
        }
        let name = resolve_auto_feature_branch_name(&names, Some(&preferred));

        if let Some(host) = &self.host {
            host.assert_checkout_idle(WORKFLOW, cwd).await?;
        }
        // Another checkout can switch `HEAD` while a name is written.
        let now = self.git.head_ref_branch(&self.cwd).await?;
        if now.as_deref() != branch || start_of(now.as_deref()).await? != start {
            let what = branch.unwrap_or("The starting commit");
            return Err(manager(
                "runFeatureBranchStep",
                cwd,
                format!("{what} is no longer checked out at {cwd}. Nothing was changed."),
                None,
                None,
            ));
        }
        let checked_out = match &start {
            Some(start) => {
                let ref_name = GitRefName::new(name.as_str())
                    .map_err(|error| RpcError::Die(error.to_string()))?;
                self.git.branch_at(&self.cwd, &name, start).await?;
                let input = VcsSwitchRefInput {
                    cwd: self.input.cwd.clone(),
                    ref_name,
                };
                self.git.switch_ref(&input).await.map(drop)
            }
            None => self.git.checkout_unborn(&self.cwd, &name).await,
        };
        if let Err(error) = checked_out {
            // A failing `post-checkout` hook can leave `HEAD` on the new branch.
            let on_it = self.git.head_ref_branch(&self.cwd).await;
            if on_it.ok().flatten().as_deref() == Some(name.as_str()) {
                reached.created_branch = Some(name);
            }
            return Err(error.into());
        }
        reached.created_branch = Some(name.clone());
        Ok((name, suggestion))
    }

    /// `runCommitStep`.
    async fn commit(
        &self,
        branch: Option<&str>,
        message: Option<&str>,
        suggested: Option<Suggestion>,
        expected: Option<&str>,
    ) -> Result<Committed, Failed> {
        let skipped = || Committed {
            step: json!({ "status": "skipped_no_changes" }),
            made: None,
            index_sync_failed: false,
        };
        let on_new_branch = suggested.is_some();
        let typed = message.and_then(typed_message);
        let unverified = !on_new_branch && typed.is_some();
        let suggestion = match suggested.or_else(|| {
            typed.map(|message| Suggestion {
                message,
                branch: None,
            })
        }) {
            Some(suggestion) => suggestion,
            None => {
                if message.is_none_or(|message| message.trim().is_empty()) {
                    self.teller
                        .phase("commit", "Generating commit message...", None);
                }
                match self.suggest(branch, message, false).await? {
                    Some(suggestion) => suggestion,
                    None => return Ok(skipped()),
                }
            }
        };
        self.teller
            .phase("commit", "Committing...", branch.filter(|_| on_new_branch));

        let teller = self.teller.clone();
        let mut hook: Option<String> = None;
        let mut heard = |progress: GitProgress<'_>| match progress {
            GitProgress::Line { stream, text } => {
                if let Some(text) = progress_line(text) {
                    let stream = match stream {
                        OutputStream::Stdout => "stdout",
                        OutputStream::Stderr => "stderr",
                    };
                    teller.tell(json!({
                        "kind": "hook_output",
                        "hookName": hook,
                        "stream": stream,
                        "text": text,
                    }));
                }
            }
            GitProgress::HookStarted(name) => {
                hook = Some(name.to_owned());
                teller.tell(json!({ "kind": "hook_started", "hookName": name }));
            }
            GitProgress::HookFinished {
                name,
                exit_code,
                duration_ms,
                ..
            } => {
                if hook.as_deref() == Some(name) {
                    hook = None;
                }
                teller.tell(json!({
                    "kind": "hook_finished",
                    "hookName": name,
                    "exitCode": exit_code,
                    "durationMs": duration_ms.max(0),
                }));
            }
        };
        let files = self.input.file_paths.as_ref().and_then(Option::as_deref);
        let options = CommitOptions {
            expected_branch: expected,
            stage: Some(Stage { files, unverified }),
            timeout: Some(COMMIT_TIMEOUT),
            progress: Some(&mut heard),
        };
        let Message { subject, body } = suggestion.message;
        let Some(made) = self.git.commit(&self.cwd, &subject, &body, options).await? else {
            return Ok(skipped());
        };
        if let Some(name) = hook {
            self.teller.tell(json!({
                "kind": "hook_finished",
                "hookName": name,
                "exitCode": 0,
                "durationMs": null,
            }));
        }
        Ok(Committed {
            step: json!({ "status": "created", "commitSha": made.commit_sha, "subject": subject }),
            made: Some((made.commit_sha, subject)),
            index_sync_failed: made.index_sync_failed,
        })
    }
}

fn id<T: serde::Serialize>(id: &Option<Option<T>>) -> Option<String> {
    let value = serde_json::to_value(id.as_ref()?.as_ref()?).ok()?;
    value.as_str().map(str::to_owned)
}

/// Whether the branch has to be pushed before its pull request can be opened
/// (`createPrNeedsPush`).
pub(crate) async fn needs_push(
    git: &GitDriver,
    cwd: &Path,
    status: &StatusDetails,
) -> Result<bool, Failed> {
    if !status.has_upstream {
        return Ok(true);
    }
    let Some(branch) = &status.branch else {
        return Ok(false);
    };
    if status.ahead_count > 0 {
        return Ok(true);
    }
    // A current upstream says nothing about a separate push remote.
    match git.resolve_push_target(cwd, branch, true).await {
        Ok(target) => Ok(target.is_some_and(|target| target.via_push_remote)),
        Err(error) if error.is_cancelled() => Err(error.into()),
        Err(_) => Ok(false),
    }
}

fn push_step(pushed: &Pushed) -> Value {
    let status = match pushed.status {
        PushedStatus::Pushed => "pushed",
        PushedStatus::SkippedUpToDate => "skipped_up_to_date",
    };
    let mut step = json!({ "status": status, "branch": pushed.branch });
    if let Some(upstream) = &pushed.upstream_branch {
        step["upstreamBranch"] = upstream.as_str().into();
    }
    if let Some(set) = pushed.set_upstream {
        step["setUpstream"] = set.into();
    }
    step
}

/// `createdPullRequestKey`: each forge's own reading of the address, so that a
/// project in a GitLab subgroup keeps its whole path.
fn link_command(id: &str, thread: &str, pr: &Value) -> Option<Value> {
    if !matches!(pr["status"].as_str(), Some("created" | "opened_existing")) {
        return None;
    }
    let (number, address) = (pr["number"].as_i64()?, pr["url"].as_str()?);
    let key = change_request_key(address)?;
    Some(json!({
        "type": "thread.pull-request.link",
        "commandId": format!("server:pr-created-link:{id}"),
        "threadId": thread,
        "host": key.host,
        "repository": key.repository,
        "number": number,
        "url": address,
        "source": "created",
    }))
}
