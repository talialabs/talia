//! Acting on a GitLab merge request, over `glab`: the writes of
//! `GitLabPullRequestCli` and the checks `PullRequestService` makes before
//! them. Every write is sent once, and says it worked only when GitLab did.

use ring::digest;
use serde_json::{Map, Value, json};

use crate::act::{Refused, access_refusal, is_head_sha, moved};
use crate::gitlab::{Glab, GlabError, encoded};
use crate::gitlab_page::{actor, colored_labels, patch, state, trimmed};
use crate::list::{Listing, Repository};
use crate::merge_message::without_agent_credits;

/// What GitLab can do, as `definition.changeRequestActions` lists it.
pub(crate) const ACTIONS: [&str; 10] = [
    "merge",
    "ready",
    "draft",
    "close",
    "reopen",
    "update-branch",
    "enable-auto-merge",
    "disable-auto-merge",
    "revert",
    "delete-branch",
];
/// The actions `user.can_merge` answers for.
const MERGE_ACTIONS: [&str; 5] = [
    "merge",
    "update-branch",
    "enable-auto-merge",
    "disable-auto-merge",
    "revert",
];
const VERDICTS: [&str; 3] = ["comment", "approve", "request-changes"];
const METHODS: [&str; 3] = ["merge", "squash", "rebase"];
const PAGE: usize = 100;
const DIFF_PAGE: usize = 30;
const LABEL_REFUSAL: &str = "You need triage access on this repository to change its labels.";

const MERGE_MESSAGES_QUERY: &str = "query($fullPath: ID!, $iid: String!) {
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) { title squashOnMerge defaultMergeCommitMessage defaultSquashCommitMessage }
  }
}";
const SOURCE_BRANCH_QUERY: &str = "query($fullPath: ID!, $iid: String!) {
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) {
      state sourceBranch diffHeadSha
      sourceProject { fullPath }
      userPermissions { removeSourceBranch }
    }
  }
}";
const MAINTAINER_EDITS_QUERY: &str = "query($fullPath: ID!, $iid: String!) {
  currentUser { username }
  project(fullPath: $fullPath) {
    visibility
    mergeRequest(iid: $iid) {
      author { username }
      userPermissions { pushToSourceBranch }
      sourceBranchProtected
      sourceProject { visibility }
    }
  }
}";
pub(crate) const LABELS_QUERY: &str = "query($fullPath: ID!, $iid: String!) {
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) {
      userPermissions { adminMergeRequest }
      labels(first: 100) { nodes { title color description } }
    }
  }
}";
const SET_SELF_AS_REVIEWER: &str = "mutation($projectPath: ID!, $iid: String!, $reviewers: [String!]!) {
  mergeRequestSetReviewers(
    input: { projectPath: $projectPath, iid: $iid, reviewerUsernames: $reviewers, operationMode: APPEND }
  ) { errors }
}";
const REQUEST_CHANGES: &str = "mutation($projectPath: ID!, $iid: String!) {
  mergeRequestRequestChanges(input: { projectPath: $projectPath, iid: $iid }) { errors }
}";

/// The error of a `glab` that could not do what was asked.
pub(crate) fn failed(error: GlabError, operation: &str) -> Refused {
    let unusable = |reason: &str, requirement: &str| {
        Refused(json!({
            "_tag": "PullRequestUnavailableError",
            "reason": reason,
            "provider": "gitlab",
            "requirement": requirement,
        }))
    };
    match error {
        GlabError::Missing => unusable(
            "cli-missing",
            "GitLab CLI (`glab`) is required to browse change requests on this host. Install it from https://gitlab.com/gitlab-org/cli and reload.",
        ),
        GlabError::SignedOut => unusable(
            "cli-unauthenticated",
            "GitLab CLI is not authenticated. Run `glab auth login` and retry.",
        ),
        GlabError::RateLimited => Refused(json!({
            "_tag": "PullRequestOperationError",
            "operation": operation,
            "detail": error.to_string(),
            "reason": "rate-limited",
        })),
        GlabError::Unreadable => Refused::say(
            operation,
            format!("GitLab CLI returned an unreadable {operation} response."),
        ),
        GlabError::NotFound | GlabError::Failed => {
            Refused::say(operation, "GitLab CLI command failed.")
        }
    }
}

/// An id a client sent that goes into a path: nothing a path could be read
/// as more than one segment of.
fn segment<'a>(id: &'a str, operation: &str) -> Result<&'a str, Refused> {
    let plain = !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    plain
        .then_some(id)
        .ok_or_else(|| Refused::say(operation, "The id is not one GitLab hands out."))
}

/// What `glab --repo` is given: the project's page, which it reads as that
/// host and that path at any depth. A bare path of three parts or more it takes
/// for `host/group/project` where the first names a host it knows
/// (`fromFullName` in its `internal/glrepo`); upstream passes the bare path.
/// `None` where `name` is not a project's path, so would not be read back.
fn project_page(host: &str, name: &str) -> Option<String> {
    let segment = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    // `glab` drops a `.git` at the end, which no project's path has.
    let whole = name.contains('/') && name.split('/').all(segment) && !name.ends_with(".git");
    whole.then(|| format!("https://{host}/{name}"))
}

/// One merge request as `glab` is asked about it.
pub(crate) struct Call<'a> {
    pub(crate) glab: &'a Glab,
    pub(crate) repository: &'a Repository,
    pub(crate) number: u64,
    pub(crate) operation: &'a str,
}

impl Call<'_> {
    fn project(&self, rest: &str) -> String {
        format!("projects/{}/{rest}", encoded(&self.repository.name))
    }

    /// The path of the merge request, with `rest` after it.
    pub(crate) fn one(&self, rest: &str) -> String {
        format!(
            "{}{rest}",
            self.project(&format!("merge_requests/{}", self.number))
        )
    }

    async fn run(&self, args: &[&str], stdin: Option<&str>) -> Result<String, Refused> {
        let (root, host) = (&self.repository.root, &self.repository.host);
        let done = self.glab.command(root, host, args, stdin).await;
        done.map_err(|error| failed(error, self.operation))
    }

    pub(crate) async fn get(&self, path: &str) -> Result<Value, Refused> {
        let printed = self.run(&["api", path], None).await?;
        serde_json::from_str(&printed).map_err(|_| failed(GlabError::Unreadable, self.operation))
    }

    /// A write, its body over standard input, which keeps it out of the
    /// process list and keeps `glab` from reading a number or a flag in it.
    async fn write(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        header: Option<&str>,
    ) -> Result<String, Refused> {
        let body = body.map(|body| body.to_string());
        let mut args = vec!["api", path, "--method", method];
        if body.is_some() {
            args.extend(["--input", "-", "--header", "Content-Type: application/json"]);
        }
        if let Some(header) = header {
            args.extend(["--header", header]);
        }
        self.run(&args, body.as_deref()).await
    }

    pub(crate) async fn graphql(&self, query: &str, variables: Value) -> Result<Value, Refused> {
        let (root, host) = (&self.repository.root, &self.repository.host);
        let answer = self.glab.graphql(root, host, query, variables).await;
        answer.map_err(|error| failed(error, self.operation))
    }

    fn of(&self) -> Value {
        json!({ "fullPath": self.repository.name, "iid": self.number.to_string() })
    }

    /// A mutation, which GitLab refuses with its reasons in an HTTP 200.
    async fn mutate(&self, query: &str, variables: Value) -> Result<(), Refused> {
        let answer = self.graphql(query, variables).await?;
        // The document's own errors, then each mutation's.
        let whole = answer["errors"].as_array().map_or(&[][..], Vec::as_slice);
        let payloads = answer["data"].as_object();
        let mut reasons: Vec<&str> = whole
            .iter()
            .map(|error| error["message"].as_str().unwrap_or("no reason given"))
            .collect();
        reasons.extend(
            payloads
                .into_iter()
                .flat_map(serde_json::Map::values)
                .flat_map(|payload| payload["errors"].as_array().into_iter().flatten())
                .filter_map(Value::as_str),
        );
        if reasons.is_empty() {
            if payloads.is_none() {
                return Err(failed(GlabError::Unreadable, self.operation));
            }
            return Ok(());
        }
        let detail = format!("GitLab refused it: {}", reasons.join("; "));
        Err(Refused::say(self.operation, detail))
    }

    /// The merge request as REST has it.
    pub(crate) async fn raw(&self) -> Result<Value, Refused> {
        let raw = self
            .get(&self.one("?include_diverged_commits_count=true"))
            .await?;
        match raw["iid"].as_u64() {
            Some(_) => Ok(raw),
            None => Err(failed(GlabError::Unreadable, self.operation)),
        }
    }

    /// The head and the two bases a line is placed against.
    pub(crate) async fn diff_refs(&self) -> Result<[String; 3], Refused> {
        let raw = self.get(&self.one("")).await?;
        let refs = &raw["diff_refs"];
        let sha = |name: &str| trimmed(&refs[name]).map(str::to_owned);
        match (sha("base_sha"), sha("head_sha"), sha("start_sha")) {
            (Some(base), Some(head), Some(start)) => Ok([base, head, start]),
            _ => Err(Refused::say(
                self.operation,
                "The merge request reported no diff revisions.",
            )),
        }
    }

    /// Refuses when the head is no longer the one the person read.
    async fn pinned(&self, input: &Value) -> Result<Option<String>, Refused> {
        let Some(expected) = input["expectedHeadSha"].as_str() else {
            return Ok(None);
        };
        let raw = self.raw().await?;
        let head = trimmed(&raw["sha"]);
        match head {
            Some(head) if is_head_sha(head, expected) => Ok(Some(head.to_owned())),
            _ => Err(Refused::say(self.operation, moved(head, expected))),
        }
    }
}

/// What the viewer may do with one merge request, as GitLab says it.
#[derive(Default)]
pub(crate) struct Rights {
    merge: bool,
    labels: bool,
    maintainer_edits: bool,
    delete_branch: bool,
}

impl Rights {
    /// `gitLabViewerPermissions`.
    pub(crate) fn permissions(&self) -> Value {
        let actions: Vec<&str> = ACTIONS
            .into_iter()
            .filter(|action| match *action {
                "delete-branch" => self.delete_branch,
                action => self.merge || !MERGE_ACTIONS.contains(&action),
            })
            .collect();
        let mut permissions = json!({
            "actions": actions,
            "comment": true,
            "resolve": true,
            "verdicts": VERDICTS,
            "requestReviewers": true,
            "maintainerEdits": self.maintainer_edits,
            "labels": self.labels,
        });
        if self.merge {
            permissions["updateMethods"] = json!(["rebase"]);
        }
        permissions
    }

    fn allows(&self, action: &str) -> bool {
        match action {
            "delete-branch" => self.delete_branch,
            action => ACTIONS.contains(&action) && (self.merge || !MERGE_ACTIONS.contains(&action)),
        }
    }
}

/// What the pages of a GitLab merge request can do, whoever reads them.
pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": METHODS,
        "deleteBranch": true,
        "updateMethods": ["rebase"],
        "search": true,
        "reactions": true,
        "mentions": true,
        "referenceSigils": ["#", "!"],
        "viewedFiles": "environment",
        "review": {
            "inlineComment": true,
            "rangeComment": true,
            "reply": true,
            "resolve": true,
            "verdicts": VERDICTS,
        },
        "reviewers": { "request": true, "listCandidates": true, "searchCandidates": true },
        "labels": true,
        "edit": { "changeRequest": true, "comment": true, "maintainerEdits": true },
        "withheldFileDiff": true,
    })
}

/// An error that a part of a read may be shown without
/// (`orWhenUnanswered`): not one that says `glab` cannot be used at all.
fn optional(result: Result<Value, Refused>) -> Result<Value, Refused> {
    match result {
        Err(refused) if refused.0["_tag"] == "PullRequestUnavailableError" => Err(refused),
        other => Ok(other.unwrap_or_default()),
    }
}

impl Call<'_> {
    /// What the viewer may do, from the merge request (`raw`) and what
    /// [`LABELS_QUERY`] answered.
    pub(crate) async fn rights(&self, raw: &Value, labels: &Value) -> Result<Rights, Refused> {
        let permissions = &labels["data"]["project"]["mergeRequest"]["userPermissions"];
        let mut rights = Rights {
            merge: raw["user"]["can_merge"] != false,
            labels: permissions["adminMergeRequest"] == true,
            ..Rights::default()
        };
        if state(raw) == "open" {
            // Only an open fork's has maintainer edits to change.
            let ids = (
                raw["source_project_id"].as_i64(),
                raw["target_project_id"].as_i64(),
            );
            if matches!(ids, (Some(source), Some(target)) if source != target) {
                let asked = self.graphql(MAINTAINER_EDITS_QUERY, self.of()).await;
                rights.maintainer_edits = may_edit(&optional(asked)?);
            }
        } else {
            let asked = self.graphql(SOURCE_BRANCH_QUERY, self.of()).await;
            let source = optional(asked)?;
            let merge_request = &source["data"]["project"]["mergeRequest"];
            rights.delete_branch = merge_request["userPermissions"]["removeSourceBranch"] == true;
        }
        Ok(rights)
    }

    /// Read fresh for every write: access granted or withdrawn a moment ago
    /// counts.
    async fn may(&self) -> Result<Rights, Refused> {
        let (raw, labels) =
            futures_util::future::join(self.raw(), self.graphql(LABELS_QUERY, self.of())).await;
        self.rights(&raw?, &optional(labels)?).await
    }
}

/// `decodeMaintainerEditsPermissionJson`.
fn may_edit(answer: &Value) -> bool {
    let data = &answer["data"];
    let project = &data["project"];
    let merge_request = &project["mergeRequest"];
    let open = |visibility: &Value| matches!(visibility.as_str(), Some("public" | "internal"));
    let me = data["currentUser"]["username"].as_str();
    me.is_some()
        && merge_request["author"]["username"].as_str() == me
        && merge_request["userPermissions"]["pushToSourceBranch"] == true
        && merge_request["sourceBranchProtected"] == false
        && open(&project["visibility"])
        && open(&merge_request["sourceProject"]["visibility"])
}

impl Listing {
    /// A write of `pullRequests.*` on a merge request, by the method's last
    /// word.
    pub(crate) async fn gitlab_act(
        &self,
        glab: &Glab,
        repository: &Repository,
        method: &str,
        input: &Value,
    ) -> Result<(), Value> {
        let call = Call {
            glab,
            repository,
            number: input["number"].as_u64().unwrap_or_default(),
            operation: method,
        };
        let done = match method {
            "comment" => call.comment(input).await,
            "submitReview" => call.review(input).await,
            "update" => call.rewrite(input).await,
            "runAction" => call.run_action(input).await,
            "replyToThread" => call.reply(input).await,
            "setThreadResolution" => call.resolve(input).await,
            "setReaction" => call.react(input).await,
            "updateComment" => call.edit_comment(input).await,
            "setLabels" => call.label(input).await,
            "requestReviewers" => call.ask_review(input).await,
            _ => Err(Refused::say(method, "This action is not supported.")),
        };
        done.map_err(|refused| refused.0)
    }

    /// `labelCandidates` or `reviewerCandidates`, which only read.
    pub(crate) async fn gitlab_choices(
        &self,
        glab: &Glab,
        repository: &Repository,
        method: &str,
        input: &Value,
    ) -> Result<Value, Value> {
        let call = Call {
            glab,
            repository,
            number: input["number"].as_u64().unwrap_or_default(),
            operation: method,
        };
        let listed = if method == "labelCandidates" {
            call.label_choices().await
        } else {
            call.reviewer_choices(input).await
        };
        listed.map_err(|refused| refused.0)
    }
}

fn text<'a>(input: &'a Value, name: &str) -> &'a str {
    input[name].as_str().unwrap_or_default()
}

impl Call<'_> {
    async fn note(&self, body: &str) -> Result<(), Refused> {
        let path = self.one("/notes");
        let body = Some(json!({ "body": body }));
        self.write("POST", &path, body, None).await.map(drop)
    }

    async fn comment(&self, input: &Value) -> Result<(), Refused> {
        self.may().await?;
        self.note(text(input, "body")).await
    }

    async fn rewrite(&self, input: &Value) -> Result<(), Refused> {
        let mut body = Map::new();
        for (from, to) in [
            ("title", "title"),
            ("body", "description"),
            ("maintainerCanModify", "allow_collaboration"),
        ] {
            if let Some(value) = input.get(from).filter(|value| !value.is_null()) {
                body.insert(to.to_owned(), value.clone());
            }
        }
        if body.is_empty() {
            return Err(Refused::say("update", "Nothing was changed."));
        }
        let path = self.one("");
        let body = Some(Value::Object(body));
        self.write("PUT", &path, body, None).await.map(drop)
    }

    async fn edit_comment(&self, input: &Value) -> Result<(), Refused> {
        let id = segment(text(input, "commentId"), self.operation)?;
        let path = self.one(&format!("/notes/{id}"));
        let body = Some(json!({ "body": text(input, "body") }));
        self.write("PUT", &path, body, None).await.map(drop)
    }

    async fn reply(&self, input: &Value) -> Result<(), Refused> {
        let id = segment(text(input, "threadId"), self.operation)?;
        self.may().await?;
        let path = self.one(&format!("/discussions/{id}/notes"));
        let body = Some(json!({ "body": text(input, "body") }));
        self.write("POST", &path, body, None).await.map(drop)
    }

    async fn resolve(&self, input: &Value) -> Result<(), Refused> {
        let id = segment(text(input, "threadId"), self.operation)?;
        self.may().await?;
        let path = self.one(&format!("/discussions/{id}"));
        let body = Some(json!({ "resolved": input["resolved"] == true }));
        self.write("PUT", &path, body, None).await.map(drop)
    }

    async fn react(&self, input: &Value) -> Result<(), Refused> {
        let content = text(input, "content");
        let name = award_name(content)
            .ok_or_else(|| Refused::say(self.operation, "GitLab has no such reaction."))?;
        let subject = match input["subjectId"].as_str() {
            Some(note) => {
                let note = segment(note, self.operation)?;
                self.one(&format!("/notes/{note}/award_emoji"))
            }
            None => self.one("/award_emoji"),
        };
        if input["reacted"] == true {
            let path = format!("{subject}?name={name}");
            return self.write("POST", &path, None, None).await.map(drop);
        }
        // GitLab takes an award back by its id: the viewer's own of that name.
        let viewer = self.viewer().await?;
        for page in 1.. {
            let path = format!("{subject}?per_page={PAGE}&page={page}");
            let listed = self.get(&path).await?;
            let listed = listed
                .as_array()
                .ok_or_else(|| failed(GlabError::Unreadable, self.operation))?;
            let own = listed.iter().find(|award| {
                trimmed(&award["name"]).is_some_and(|it| it.eq_ignore_ascii_case(name))
                    && trimmed(&award["user"]["username"]) == Some(viewer.as_str())
            });
            if let Some(id) = own.and_then(|award| award["id"].as_u64()) {
                let path = format!("{subject}/{id}");
                return self.write("DELETE", &path, None, None).await.map(drop);
            }
            // An empty page is the end, also where the host caps its size;
            // one without end is stopped.
            if listed.is_empty() || page >= PAGE {
                return Ok(());
            }
        }
        Ok(())
    }

    async fn viewer(&self) -> Result<String, Refused> {
        let user = self.get("user").await?;
        let login = trimmed(&user["username"]).ok_or_else(|| {
            Refused::say(
                self.operation,
                "GitLab CLI returned no username for the authenticated account.",
            )
        })?;
        Ok(login.to_owned())
    }

    async fn review(&self, input: &Value) -> Result<(), Refused> {
        let verdict = text(input, "verdict");
        let body = text(input, "body");
        let comments = input["comments"].as_array().map_or(&[][..], Vec::as_slice);
        let empty = talia_prims::js::trim(body).is_empty();
        if verdict != "approve" && empty && comments.is_empty() {
            return Err(Refused::say(
                "submitReview",
                "A review needs a summary or at least one comment.",
            ));
        }
        self.may().await?;
        let head = self.pinned(input).await?;
        // GitLab has no pending review: requesting changes goes first, so an
        // older server fails before any comment lands, and approval last, so
        // half a review never approves.
        if verdict == "request-changes" {
            let viewer = self.viewer().await?;
            let target = json!({
                "projectPath": self.repository.name,
                "iid": self.number.to_string(),
            });
            let mut with_reviewer = target.clone();
            with_reviewer["reviewers"] = json!([viewer]);
            self.mutate(SET_SELF_AS_REVIEWER, with_reviewer).await?;
            self.mutate(REQUEST_CHANGES, target).await?;
        }
        if !comments.is_empty() {
            self.line_comments(comments, head.as_deref()).await?;
        }
        if !empty {
            self.note(body).await?;
        }
        if verdict == "approve" {
            // GitLab answers 409 when `sha` is no longer the head.
            let pinned = head.map(|sha| json!({ "sha": sha }));
            let path = self.one("/approve");
            self.write("POST", &path, pinned, None).await?;
        }
        Ok(())
    }

    async fn line_comments(&self, comments: &[Value], head: Option<&str>) -> Result<(), Refused> {
        let [base, newest, start] = self.diff_refs().await?;
        // The lines are placed on this head, so it must be the reviewed one.
        if let Some(expected) = head
            && newest != expected
        {
            let detail = format!("GitLab refused it: the head is now {newest}, not {expected}");
            return Err(Refused::say(self.operation, detail));
        }
        let ranged: Vec<String> = comments
            .iter()
            .filter(|comment| {
                let from = &comment["startPosition"];
                !from.is_null()
                    && (from["kind"] != "context" || comment["position"]["kind"] != "context")
            })
            .map(header_of)
            .collect();
        let patch = self.patch_covering(&ranged).await;
        for comment in comments {
            let path = text(comment, "path");
            let mut position = Map::new();
            let mut put = |key: &str, value: Value| {
                position.insert(key.to_owned(), value);
            };
            put("base_sha", json!(base));
            put("head_sha", json!(newest));
            put("start_sha", json!(start));
            put("position_type", json!("text"));
            // Both sides of the diff are resolved, which differ for a
            // renamed file alone.
            put(
                "old_path",
                json!(comment["oldPath"].as_str().unwrap_or(path)),
            );
            put("new_path", json!(path));
            position.extend(lines(&comment["position"]));
            if let Some(range) = line_range(&patch, comment) {
                position.insert("line_range".to_owned(), range);
            }
            let said = json!({ "body": text(comment, "body"), "position": position });
            let path = self.one("/discussions");
            self.write("POST", &path, Some(said), None).await?;
        }
        Ok(())
    }

    /// The diff up to the page that has all of `headers`, which only steer the
    /// highlight of a range: without it a review is not held up.
    async fn patch_covering(&self, headers: &[String]) -> String {
        let mut collected = String::new();
        for page in 1..=PAGE {
            let held = format!("\n{collected}");
            if headers
                .iter()
                .all(|header| held.contains(&format!("\n{header}")))
            {
                break;
            }
            let path = self.one(&format!("/diffs?per_page={DIFF_PAGE}&page={page}"));
            let Ok(files) = self.get(&path).await else {
                return String::new();
            };
            let Some(files) = files.as_array() else {
                return String::new();
            };
            let (slice, _) = patch(files);
            if !collected.is_empty() {
                collected.push('\n');
            }
            collected.push_str(&slice);
            if files.len() < DIFF_PAGE {
                break;
            }
        }
        collected
    }

    async fn label_choices(&self) -> Result<Value, Refused> {
        if !self.may().await?.labels {
            return Err(Refused::say("labelCandidates", LABEL_REFUSAL));
        }
        let path = self.project(&format!(
            "labels?per_page={PAGE}&include_ancestor_groups=true"
        ));
        let (raw, named, listed) = futures_util::future::join3(
            self.raw(),
            self.graphql(LABELS_QUERY, self.of()),
            self.get(&path),
        )
        .await;
        let applied = colored_labels(&raw?, &optional(named)?);
        let listed = listed?;
        let listed = listed
            .as_array()
            .ok_or_else(|| failed(GlabError::Unreadable, self.operation))?;
        let on = |name: &str| applied.iter().any(|label| label["name"] == name);
        let known = |name: &str| {
            listed
                .iter()
                .any(|label| trimmed(&label["name"]) == Some(name))
        };
        // Applied ones past the first page stay, so they can be taken off.
        let mut candidates: Vec<Value> = applied
            .iter()
            .filter(|label| !label["name"].as_str().is_some_and(known))
            .map(|label| {
                let mut label = label.clone();
                label["description"] = Value::Null;
                label["isApplied"] = json!(true);
                label
            })
            .collect();
        candidates.extend(listed.iter().filter_map(|label| {
            let name = trimmed(&label["name"])?;
            // GitLab's own picker hides archived labels.
            if label["archived"] == true && !on(name) {
                return None;
            }
            Some(json!({
                "name": name,
                "color": trimmed(&label["color"]),
                "description": trimmed(&label["description"]),
                "isApplied": on(name),
            }))
        }));
        Ok(json!({ "candidates": candidates, "truncated": listed.len() >= PAGE }))
    }

    async fn label(&self, input: &Value) -> Result<(), Refused> {
        if !self.may().await?.labels {
            return Err(Refused::say("setLabels", LABEL_REFUSAL));
        }
        let labels: Vec<&str> = input["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let applied = input["applied"] == true;
        if applied {
            // GitLab makes any label it is asked to add that there is not.
            let mut unknown = Vec::new();
            for label in &labels {
                let name = talia_prims::js::encode_uri_component(label)
                    .map_err(|_| failed(GlabError::Failed, self.operation))?;
                let path = self.project(&format!("labels/{name}?include_ancestor_groups=true"));
                let (root, host) = (&self.repository.root, &self.repository.host);
                let args = ["api", &path];
                let asked = self.glab.command(root, host, &args, None);
                let found = match asked.await {
                    // The lookup also matches a numeric id.
                    Ok(printed) => {
                        let found: Value = serde_json::from_str(&printed)
                            .map_err(|_| failed(GlabError::Unreadable, self.operation))?;
                        trimmed(&found["name"]) == Some(*label)
                    }
                    Err(GlabError::NotFound) => false,
                    Err(error) => return Err(failed(error, self.operation)),
                };
                if !found {
                    unknown.push(format!("\"{label}\""));
                }
            }
            if !unknown.is_empty() {
                let detail = format!("The project has no label named {}.", unknown.join(", "));
                return Err(Refused::say("setLabels", detail));
            }
        }
        // GitLab's label names cannot have a comma.
        let key = if applied {
            "add_labels"
        } else {
            "remove_labels"
        };
        let body = Some(json!({ key: labels.join(",") }));
        let path = self.one("");
        self.write("PUT", &path, body, None).await.map(drop)
    }

    async fn users(&self, search: &str) -> Result<Vec<Value>, Refused> {
        let mut path = format!("users?per_page={PAGE}");
        let search = talia_prims::js::trim(search);
        if !search.is_empty() {
            path.push_str(&format!("&search={}", encoded(search)));
        }
        let listed = self.get(&self.project(&path)).await?;
        match listed {
            Value::Array(listed) => Ok(listed),
            _ => Err(failed(GlabError::Unreadable, self.operation)),
        }
    }

    async fn reviewer_choices(&self, input: &Value) -> Result<Value, Refused> {
        self.may().await?;
        let query = text(input, "query");
        let (raw, users) = futures_util::future::join(self.raw(), self.users(query)).await;
        let (raw, users) = (raw?, users?);
        let reviewers = raw["reviewers"].as_array().map_or(&[][..], Vec::as_slice);
        let choice = |user: &Value, requested: bool| {
            let mut choice = actor(user)?;
            choice["id"] = json!(user["id"].as_u64()?.to_string());
            choice["kind"] = json!("user");
            choice["isRequested"] = json!(requested);
            Some(choice)
        };
        let searching = !talia_prims::js::trim(query).is_empty();
        let mut candidates: Vec<Value> = if searching {
            Vec::new()
        } else {
            reviewers
                .iter()
                .filter_map(|user| choice(user, true))
                .collect()
        };
        let listed: Vec<Value> = candidates.iter().map(|one| one["id"].clone()).collect();
        // Every reviewer, also one with no username here.
        let asked: Vec<u64> = reviewers.iter().filter_map(|u| u["id"].as_u64()).collect();
        let author = trimmed(&raw["author"]["username"]);
        candidates.extend(users.iter().filter_map(|user| {
            let id = user["id"].as_u64()?;
            // GitLab does not take the author as a reviewer.
            if trimmed(&user["username"]) == author || listed.contains(&json!(id.to_string())) {
                return None;
            }
            choice(user, asked.contains(&id))
        }));
        Ok(json!({ "candidates": candidates, "truncated": users.len() >= PAGE }))
    }

    async fn ask_review(&self, input: &Value) -> Result<(), Refused> {
        self.may().await?;
        let raw = self.raw().await?;
        // GitLab replaces `reviewer_ids` wholesale.
        let mut ids: Vec<u64> = raw["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|user| user["id"].as_u64())
            .collect();
        let requested = input["requested"] == true;
        for reviewer in input["reviewers"].as_array().into_iter().flatten() {
            let id = reviewer["id"]
                .as_str()
                .and_then(|id| id.parse::<u64>().ok());
            let Some(id) = id.filter(|id| (1..=(1 << 53) - 1).contains(id)) else {
                continue;
            };
            if !requested {
                ids.retain(|held| *held != id);
            } else if !ids.contains(&id) {
                ids.push(id);
            }
        }
        let path = self.one("");
        let body = Some(json!({ "reviewer_ids": ids }));
        self.write("PUT", &path, body, None).await.map(drop)
    }

    async fn run_action(&self, input: &Value) -> Result<(), Refused> {
        let action = text(input, "action");
        let method = input["mergeMethod"].as_str();
        let refuse = |detail: String| Err(Refused::say("runAction", detail));
        if !input["stackNumber"].is_null() {
            return refuse(
                "This stack action is not supported or has no expected head revision.".to_owned(),
            );
        }
        if !ACTIONS.contains(&action) {
            return refuse(format!("This host cannot {action} a change request."));
        }
        if let Some(method) = method.filter(|method| !METHODS.contains(method)) {
            return refuse(format!(
                "This host cannot merge with the {method} strategy."
            ));
        }
        let update = input["updateMethod"].as_str();
        if let Some(update) = update.filter(|update| *update != "rebase") {
            return refuse(format!("This host cannot update a branch by {update}."));
        }
        let rights = self.may().await?;
        if !rights.allows(action) {
            return refuse(access_refusal(action).to_owned());
        }
        if update.is_some() && !rights.merge {
            return refuse(access_refusal("update-branch").to_owned());
        }
        let head = self.pinned(input).await?;
        match action {
            "delete-branch" => self.delete_source_branch().await,
            "revert" => self.revert().await,
            "disable-auto-merge" => {
                let path = self.one("/cancel_merge_when_pipeline_succeeds");
                self.write("POST", &path, None, None).await.map(drop)
            }
            "merge" | "enable-auto-merge" => {
                let drop_credits = input["removeAgentCreditsOnMerge"] == true;
                self.merge(action, method, head, drop_credits).await
            }
            "ready" => self.mr("update", &["--ready"]).await,
            "draft" => self.mr("update", &["--draft"]).await,
            "update-branch" => self.mr("rebase", &[]).await,
            other => self.mr(other, &[]).await,
        }
    }

    /// `glab mr <what> <number> --repo <project>`.
    async fn mr(&self, what: &str, flags: &[&str]) -> Result<(), Refused> {
        let repository = self.repository;
        let Some(page) = project_page(&repository.host, &repository.name) else {
            return Err(Refused::say(
                self.operation,
                "The repository name is not valid.",
            ));
        };
        let number = self.number.to_string();
        let mut args = vec!["mr", what, &number, "--repo", &page];
        args.extend(flags);
        self.run(&args, None).await.map(drop)
    }

    async fn merge(
        &self,
        action: &str,
        method: Option<&str>,
        expected: Option<String>,
        drop_credits: bool,
    ) -> Result<(), Refused> {
        // Without the flag `glab` arms auto-merge while a pipeline runs.
        let auto = if action == "merge" {
            "--auto-merge=false"
        } else {
            "--auto-merge=true"
        };
        let mut flags = vec![auto.to_owned(), "--yes".to_owned()];
        if method == Some("squash") {
            flags.push("--squash".to_owned());
        }
        if method == Some("rebase") {
            // GitLab's rebase takes no SHA, so the reviewed head is checked
            // just before it.
            if let Some(expected) = &expected {
                let [_, head, _] = self.diff_refs().await?;
                if head != *expected {
                    let detail =
                        format!("GitLab refused it: the head is now {head}, not {expected}");
                    return Err(Refused::say(self.operation, detail));
                }
            }
            self.mr("rebase", &[]).await?;
        }
        let [_, head, _] = self.diff_refs().await?;
        // After a rebase the head checked above is replaced.
        let head = match expected {
            Some(expected) if method != Some("rebase") => expected,
            _ => head,
        };
        flags.extend(["--sha".to_owned(), head]);
        if drop_credits {
            // Read after the SHA guard, so that a push since then fails the
            // merge instead of merging commits these messages do not cover.
            let read = self.graphql(MERGE_MESSAGES_QUERY, self.of()).await?;
            if read.get("errors").is_some() || !read["data"].is_object() {
                return Err(failed(GlabError::Unreadable, self.operation));
            }
            let messages = &read["data"]["project"]["mergeRequest"];
            let title = messages["title"].as_str();
            // `glab` drops an empty message, which would bring the credits back.
            let clean = |message: &str| {
                let cleaned = without_agent_credits(message);
                if talia_prims::js::trim(&cleaned).is_empty() {
                    title.unwrap_or(message).to_owned()
                } else {
                    cleaned
                }
            };
            if let Some(merge) = messages["defaultMergeCommitMessage"].as_str() {
                let cleaned = clean(merge);
                if cleaned != merge {
                    flags.extend(["--message".to_owned(), cleaned]);
                }
            }
            let squashes = method == Some("squash") || messages["squashOnMerge"] == true;
            if let Some(squash) = messages["defaultSquashCommitMessage"].as_str()
                && squashes
            {
                let cleaned = clean(squash);
                if cleaned != squash {
                    // `glab` takes it only alongside `--squash`.
                    if !flags.iter().any(|flag| flag == "--squash") {
                        flags.push("--squash".to_owned());
                    }
                    flags.extend(["--squash-message".to_owned(), cleaned]);
                }
            }
        }
        let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
        self.mr("merge", &flags).await
    }

    /// What GitLab's own Revert button does: revert onto a new branch and
    /// open a merge request.
    async fn revert(&self) -> Result<(), Refused> {
        let target = self.get(&self.one("")).await?;
        let (Some(title), Some(onto)) =
            (target["title"].as_str(), target["target_branch"].as_str())
        else {
            return Err(failed(GlabError::Unreadable, self.operation));
        };
        if target["state"] != "merged" {
            return Err(Refused::say(
                "runAction",
                "Only a merged merge request can be reverted.",
            ));
        }
        let recorded = trimmed(&target["merge_commit_sha"])
            .or_else(|| trimmed(&target["squash_commit_sha"]))
            .map(str::to_owned);
        let commit = match recorded {
            Some(commit) => commit,
            None => self.sole_commit().await?,
        };
        // It goes into a path.
        let commit = segment(&commit, self.operation)?;
        let branch = format!("revert-{}", commit.chars().take(8).collect::<String>());
        let body = json!({ "branch": branch, "ref": onto });
        let path = self.project("repository/branches");
        self.write("POST", &path, Some(body), None).await?;
        let reverted = self.revert_onto(commit, &branch, onto, title).await;
        if reverted.is_err() {
            // Left behind, it would make every retry fail on creating it.
            let path = self.project(&format!("repository/branches/{}", encoded(&branch)));
            if let Err(refused) = self.write("DELETE", &path, None, None).await {
                tracing::warn!(detail = %refused.0["detail"], "a revert branch was left behind");
            }
        }
        reverted
    }

    async fn revert_onto(
        &self,
        commit: &str,
        branch: &str,
        onto: &str,
        title: &str,
    ) -> Result<(), Refused> {
        let path = self.project(&format!("repository/commits/{commit}/revert"));
        let body = json!({ "branch": branch });
        self.write("POST", &path, Some(body), None).await?;
        let body = json!({
            "source_branch": branch,
            "target_branch": onto,
            "title": format!("Revert \"{title}\""),
            "description": format!("This reverts merge request !{}", self.number),
            "remove_source_branch": true,
        });
        let path = self.project("merge_requests");
        self.write("POST", &path, Some(body), None).await.map(drop)
    }

    /// GitLab reverts a fast-forward merge without squash only when it landed
    /// as one commit.
    async fn sole_commit(&self) -> Result<String, Refused> {
        let listed = self.get(&self.one("/commits?per_page=2")).await?;
        match listed.as_array().map(Vec::as_slice) {
            Some([only]) => trimmed(&only["id"])
                .map(str::to_owned)
                .ok_or_else(|| failed(GlabError::Unreadable, self.operation)),
            Some(_) => Err(Refused::say(
                "runAction",
                "This merge request landed as several commits, so there is no single commit to revert.",
            )),
            None => Err(failed(GlabError::Unreadable, self.operation)),
        }
    }

    async fn delete_source_branch(&self) -> Result<(), Refused> {
        let number = self.number;
        let refuse = |detail: String| Err(Refused::say("runAction", detail));
        let answer = self.graphql(SOURCE_BRANCH_QUERY, self.of()).await?;
        let source = &answer["data"]["project"]["mergeRequest"];
        if source.is_null() {
            return Err(failed(GlabError::Unreadable, self.operation));
        }
        // `locked` is GitLab's state while a merge runs.
        if !matches!(source["state"].as_str(), Some("merged" | "closed")) {
            return refuse(format!(
                "Close or merge merge request !{number} before deleting its source branch."
            ));
        }
        if source["userPermissions"]["removeSourceBranch"] != true {
            return refuse("GitLab does not let you delete this source branch. It may be protected, or you may not be able to push to it.".to_owned());
        }
        let project = source["sourceProject"]["fullPath"].as_str();
        let (Some(project), Some(head), Some(branch)) = (
            project,
            trimmed(&source["diffHeadSha"]),
            source["sourceBranch"].as_str(),
        ) else {
            return refuse(format!(
                "GitLab did not report a source project for merge request !{number}."
            ));
        };
        let name = talia_prims::js::encode_uri_component(branch)
            .map_err(|_| failed(GlabError::Failed, self.operation))?;
        let path = format!("projects/{}/repository/branches/{name}", encoded(project));
        let found = self.get(&path).await?;
        if found["default"] == true {
            return refuse(
                "The source branch is its project's default branch and cannot be deleted here."
                    .to_owned(),
            );
        }
        if trimmed(&found["commit"]["id"]) != Some(head) {
            return refuse("The source branch has new commits and was not deleted.".to_owned());
        }
        // GitLab's delete takes no SHA. It answers 412 when the head was
        // authored after this, which catches a commit pushed since the read.
        let unmodified = trimmed(&found["commit"]["authored_date"])
            .and_then(http_date)
            .map(|date| format!("If-Unmodified-Since: {date}"));
        self.write("DELETE", &path, None, unmodified.as_deref())
            .await
            .map(drop)
    }
}

/// A date as `toUTCString` writes it.
fn http_date(at: &str) -> Option<String> {
    let millis = talia_prims::DateTimeUtc::parse(at)?.millis();
    let at = jiff::Timestamp::from_millisecond(millis).ok()?;
    Some(at.strftime("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

pub(crate) fn award_name(content: &str) -> Option<&'static str> {
    AWARDS
        .iter()
        .find(|(ours, _)| *ours == content)
        .map(|(_, gitlab)| *gitlab)
}

/// The reactions, ours and GitLab's name of each.
pub(crate) const AWARDS: [(&str, &str); 8] = [
    ("thumbs-up", "thumbsup"),
    ("thumbs-down", "thumbsdown"),
    ("laugh", "laughing"),
    ("hooray", "tada"),
    ("confused", "confused"),
    ("heart", "heart"),
    ("rocket", "rocket"),
    ("eyes", "eyes"),
];

/// Where one end of a comment is, as GitLab names lines.
fn lines(position: &Value) -> Map<String, Value> {
    let mut named = Map::new();
    let kind = position["kind"].as_str().unwrap_or_default();
    if kind != "added" {
        named.insert("old_line".to_owned(), position["oldLine"].clone());
    }
    if kind != "deleted" {
        named.insert("new_line".to_owned(), position["newLine"].clone());
    }
    named
}

/// `gitLabDiffHeader` of the file a comment is on.
fn header_of(comment: &Value) -> String {
    let path = text(comment, "path");
    let old = comment["oldPath"].as_str().unwrap_or(path);
    format!(
        "diff --git {} {}\n",
        crate::diff::quoted(&format!("a/{old}")),
        crate::diff::quoted(&format!("b/{path}"))
    )
}

/// The old and new line counters GitLab's diff parser holds at a changed line
/// (`gitLabLineCounters`).
fn counters(patch: &str, header: &str, position: &Value) -> Option<(u64, u64)> {
    let line = |name: &str| position[name].as_u64();
    let kind = position["kind"].as_str().unwrap_or_default();
    if kind == "context" {
        return Some((line("oldLine")?, line("newLine")?));
    }
    let held = format!("\n{patch}");
    let start = held.find(&format!("\n{header}"))?;
    let from = (start + header.len() - 1).min(patch.len());
    let end = patch
        .get(from..)
        .and_then(|rest| rest.find("\ndiff --git "))
        .map_or(patch.len(), |at| from + at);
    let section = patch.get(start..end)?;
    let hunks = &section[section.find("\n@@ ")? + 1..];
    let (mut old, mut new) = (0, 0);
    for text in hunks.split('\n') {
        if let Some((before, after)) = hunk_start(text) {
            (old, new) = (before, after);
        } else if text.starts_with('+') {
            if kind == "added" && line("newLine") == Some(new) {
                return Some((old, new));
            }
            new += 1;
        } else if text.starts_with('-') {
            if kind == "deleted" && line("oldLine") == Some(old) {
                return Some((old, new));
            }
            old += 1;
        } else if text.starts_with(' ') {
            old += 1;
            new += 1;
        }
    }
    None
}

/// The first line of each side from `@@ -a,b +c,d @@`.
fn hunk_start(line: &str) -> Option<(u64, u64)> {
    let mut words = line.strip_prefix("@@ -")?.split(' ');
    let (old, new) = (words.next()?, words.next()?.strip_prefix('+')?);
    words.next()?.starts_with("@@").then_some(())?;
    let first = |range: &str| range.split(',').next()?.parse().ok();
    Some((first(old)?, first(new)?))
}

/// The range of a comment on several lines, which GitLab finds by the codes of
/// its two ends (`gitLabLineRange`).
fn line_range(patch: &str, comment: &Value) -> Option<Value> {
    let start = &comment["startPosition"];
    if start.is_null() {
        return None;
    }
    // GitLab names a line by the SHA-1 of its file's path.
    let path = text(comment, "path").as_bytes();
    let digest = digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, path);
    let file: String = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let header = header_of(comment);
    let end = |position: &Value| {
        let named = lines(position);
        let at = counters(patch, &header, position);
        let side = |name: &str| named.get(name).and_then(Value::as_u64).unwrap_or(0);
        let (old, new) = at.unwrap_or_else(|| (side("old_line"), side("new_line")));
        let kind = match position["kind"].as_str() {
            Some("added") => json!("new"),
            Some("deleted") => json!("old"),
            _ => Value::Null,
        };
        let code = format!("{file}_{old}_{new}");
        let mut end = json!({ "line_code": code, "type": kind });
        if let Value::Object(end) = &mut end {
            end.extend(named);
        }
        (code, end)
    };
    let (first, from) = end(start);
    let (last, to) = end(&comment["position"]);
    (first != last).then(|| json!({ "start": from, "end": to }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_named_to_glab_by_its_page_on_its_own_host() {
        for name in [
            "group/app",
            "first.last/app",
            "my.group/sub/deeper/app",
            "gitlab.com/group/app",
            "group/.gitlab-profile",
        ] {
            let page = format!("https://gitlab.example/{name}");
            assert_eq!(project_page("gitlab.example", name), Some(page));
        }
        for name in [
            "group",
            "group//app",
            "group/..",
            "group/app.git",
            "group/app?x=1",
            "group/app#1",
            "https://evil.example/group/app",
            "git@evil.example:group/app",
        ] {
            assert_eq!(project_page("gitlab.example", name), None, "{name}");
        }
    }

    #[test]
    fn an_id_that_is_more_than_one_segment_is_refused() {
        assert!(segment("6a9c1750b37d513a43987b574953fceb50b03ce7", "x").is_ok());
        for id in ["", "..", "1/../../user", "1?x=2", "%2e%2e"] {
            assert!(segment(id, "x").is_err(), "{id}");
        }
    }
}
