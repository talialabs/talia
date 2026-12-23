//! Acting on a Forgejo or Gitea pull request: the writes of
//! `ForgejoPullRequestProvider` and the checks `PullRequestService` makes
//! before them. Every write is sent once; one that was not clearly turned
//! down is never said to have done nothing.

use serde_json::{Map, Value, json};

use crate::act::{Refused, access_refusal, is_head_sha, moved};
use crate::forgejo::{ForgejoCli, ForgejoError, encoded};
use crate::forgejo_page::{Forge, is_draft, is_wip, unavailable};
use crate::list::{Listing, Repository};

/// What the host can do, as `definition.changeRequestActions` lists it.
pub(crate) const ACTIONS: [&str; 8] = [
    "merge",
    "ready",
    "draft",
    "close",
    "reopen",
    "update-branch",
    "enable-auto-merge",
    "disable-auto-merge",
];
/// Those that need write access; the rest the author may do too.
const WRITE_ACTIONS: [&str; 4] = [
    "merge",
    "update-branch",
    "enable-auto-merge",
    "disable-auto-merge",
];
const METHODS: [&str; 4] = ["merge", "squash", "rebase", "fast-forward"];
const UPDATE_METHODS: [&str; 2] = ["merge", "rebase"];
const VERDICTS: [&str; 3] = ["comment", "approve", "request-changes"];
const REVIEWER_REFUSAL: &str = "You need write access on this repository to ask for a review.";
const UNCLEAR: &str =
    "It may have been done all the same; look at the pull request before trying again.";
const TITLE_MAX_BYTES: usize = 255;

/// `capabilities` of the host.
pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "viewedFiles": "environment",
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": METHODS,
        "updateMethods": UPDATE_METHODS,
        "search": false,
        "reactions": true,
        "mentions": true,
        "referenceSigils": [],
        "labels": true,
        "review": {
            "inlineComment": true,
            "reply": false,
            "resolve": false,
            "verdicts": VERDICTS,
        },
        "reviewers": {
            "request": true,
            "listCandidates": true,
            "searchCandidates": false,
        },
        "edit": { "changeRequest": true, "comment": true },
    })
}

/// What `viewer` may do with `pull` of `repo`.
pub(crate) struct Permissions {
    actions: Vec<&'static str>,
    comment: bool,
    verdicts: &'static [&'static str],
    request_reviewers: bool,
    labels: bool,
    update_methods: &'static [&'static str],
}

impl Permissions {
    pub(crate) fn new(repo: &Value, pull: &Value, viewer: &str) -> Self {
        let writes = repo["permissions"]["push"] == true;
        let authored = pull["user"]["login"] == viewer;
        let edits = writes || authored;
        let active = repo["archived"] != true;
        let actions = ACTIONS.into_iter().filter(|action| {
            let may = if WRITE_ACTIONS.contains(action) {
                writes
            } else {
                edits
            };
            active && may
        });
        Self {
            actions: actions.collect(),
            comment: active && (pull["is_locked"] != true || writes),
            verdicts: match (active, authored) {
                (false, _) => &[],
                (true, true) => &["comment"],
                (true, false) => &VERDICTS,
            },
            request_reviewers: active && edits,
            labels: active && writes,
            update_methods: match (active && writes, repo["allow_rebase_update"] == true) {
                (false, _) => &[],
                (true, false) => &["merge"],
                (true, true) => &UPDATE_METHODS,
            },
        }
    }

    pub(crate) fn wire(&self) -> Value {
        json!({
            "actions": self.actions,
            "comment": self.comment,
            "resolve": false,
            "verdicts": self.verdicts,
            "requestReviewers": self.request_reviewers,
            "labels": self.labels,
            "updateMethods": self.update_methods,
        })
    }
}

/// The refusal with one more sentence, unless it says it already.
fn also(mut refusal: Refused, sentence: &str) -> Refused {
    if let Some(detail) = refusal.0["detail"].as_str()
        && !detail.contains(sentence)
    {
        refusal.0["detail"] = json!(format!("{detail} {sentence}"));
    }
    refusal
}

/// Whether the server said no, so that nothing was done.
pub(crate) fn turned_down(error: &ForgejoError) -> bool {
    match error {
        ForgejoError::Failed(detail) => {
            let status = detail
                .strip_prefix("Forgejo API request failed (HTTP ")
                .and_then(|rest| rest.get(..3))
                .and_then(|status| status.parse::<u16>().ok());
            status.is_some_and(|status| (400..500).contains(&status) && status != 408)
                || detail == "Invalid Forgejo API path."
        }
        _ => true,
    }
}

fn refused(error: &ForgejoError, operation: &str) -> Refused {
    Refused(unavailable(error, operation))
}

fn text<'a>(input: &'a Value, name: &str) -> &'a str {
    input[name].as_str().unwrap_or_default()
}

/// An id that goes into a path: the server's are numbers.
fn number_id<'a>(id: &'a str, detail: &str, operation: &str) -> Result<&'a str, Refused> {
    let whole = !id.starts_with('0') && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    whole
        .then_some(id)
        .ok_or_else(|| Refused::say(operation, detail))
}

/// One action on one pull request.
struct Call<'a> {
    forge: Forge<'a>,
    number: u64,
    operation: &'a str,
}

impl Call<'_> {
    async fn get(&self, path: &str) -> Result<Value, Refused> {
        let found = self.forge.get(path).await;
        found.map_err(|error| refused(&error, self.operation))
    }

    async fn pull(&self) -> Result<Value, Refused> {
        self.get(&self.forge.pull(self.number)).await
    }

    async fn repository(&self) -> Result<Value, Refused> {
        self.get(self.forge.repo()).await
    }

    /// The error of a write: one the server did not clearly turn down may
    /// have landed, which is said.
    fn unwritten(&self, error: &ForgejoError) -> Refused {
        let refusal = refused(error, self.operation);
        if turned_down(error) {
            refusal
        } else {
            also(refusal, UNCLEAR)
        }
    }

    async fn write(&self, method: &str, path: &str, body: Option<Value>) -> Result<(), Refused> {
        let sent = self.forge.write(method, path, body.as_ref()).await;
        sent.map_err(|error| self.unwritten(&error))
    }

    async fn may(&self) -> Result<Permissions, Refused> {
        let (repo, pull, viewer) =
            futures_util::future::try_join3(self.repository(), self.pull(), self.get("user"))
                .await?;
        let viewer = viewer["login"].as_str().filter(|login| !login.is_empty());
        let viewer = viewer.ok_or_else(|| {
            refused(
                &ForgejoError::Failed("Forgejo returned an invalid response.".to_owned()),
                self.operation,
            )
        })?;
        Ok(Permissions::new(&repo, &pull, viewer))
    }

    /// Refuses when the head is no longer the one the person read
    /// (`pinnedHead`), and answers it in full.
    async fn pinned(&self, input: &Value) -> Result<Option<String>, Refused> {
        let Some(expected) = input["expectedHeadSha"].as_str() else {
            return Ok(None);
        };
        let pull = self.pull().await?;
        match pull["head"]["sha"].as_str() {
            Some(head) if is_head_sha(head, expected) => Ok(Some(head.to_owned())),
            head => Err(Refused::say(self.operation, moved(head, expected))),
        }
    }

    async fn comment(&self, input: &Value) -> Result<(), Refused> {
        if !self.may().await?.comment {
            let detail = "You need write access on this repository to comment on a change request.";
            return Err(Refused::say(self.operation, detail));
        }
        let path = format!("{}/comments", self.forge.issue(self.number));
        let body = json!({ "body": text(input, "body") });
        self.write("POST", &path, Some(body)).await
    }

    async fn update(&self, input: &Value) -> Result<(), Refused> {
        let refuse = |detail| Err(Refused::say("update", detail));
        if !input["maintainerCanModify"].is_null() {
            return refuse("This host does not support maintainer edits.");
        }
        let mut body = Map::new();
        for key in ["title", "body"] {
            if let Some(value) = input.get(key).filter(|value| value.is_string()) {
                body.insert(key.to_owned(), value.clone());
            }
        }
        if body.is_empty() {
            return refuse("Nothing was changed.");
        }
        let path = self.forge.pull(self.number);
        self.write("PATCH", &path, Some(Value::Object(body))).await
    }

    async fn edit_comment(&self, input: &Value) -> Result<(), Refused> {
        let id = number_id(
            text(input, "commentId"),
            "Invalid Forgejo comment ID.",
            self.operation,
        )?;
        let path = format!("{}/issues/comments/{id}", self.forge.repo());
        let body = json!({ "body": text(input, "body") });
        self.write("PATCH", &path, Some(body)).await
    }

    async fn review(&self, input: &Value) -> Result<(), Refused> {
        let verdict = text(input, "verdict");
        let body = text(input, "body");
        let comments = input["comments"].as_array().map_or(&[][..], Vec::as_slice);
        let refuse = |detail: String| Err(Refused::say("submitReview", detail));
        let (event, what) = match verdict {
            "comment" => ("COMMENT", "review"),
            "approve" => ("APPROVED", "approve"),
            "request-changes" => ("REQUEST_CHANGES", "request changes on"),
            other => return refuse(format!("This host cannot {other} a change request.")),
        };
        if verdict != "approve" && talia_prims::js::trim(body).is_empty() && comments.is_empty() {
            return refuse("A review needs a summary or at least one comment.".to_owned());
        }
        let may = self.may().await?;
        if !may.verdicts.contains(&verdict) {
            return refuse(format!(
                "You need write access on this repository to {what} a change request."
            ));
        }
        if !comments.is_empty() && !may.comment {
            return refuse(
                "You need write access on this repository to comment on a line of a change request."
                    .to_owned(),
            );
        }
        let head = match self.pinned(input).await? {
            Some(head) => head,
            None => {
                let pull = self.pull().await?;
                let head = pull["head"]["sha"].as_str().map(str::to_owned);
                head.ok_or_else(|| {
                    refused(
                        &ForgejoError::Failed("Forgejo returned an invalid response.".to_owned()),
                        self.operation,
                    )
                })?
            }
        };
        let lines: Vec<Value> = comments.iter().map(line_comment).collect();
        let body = json!({ "event": event, "body": body, "commit_id": head, "comments": lines });
        let path = format!("{}/reviews", self.forge.pull(self.number));
        self.write("POST", &path, Some(body)).await
    }

    async fn run_action(&self, input: &Value) -> Result<(), Refused> {
        let action = text(input, "action");
        let method = input["mergeMethod"].as_str();
        let update = input["updateMethod"].as_str();
        let refuse = |detail: String| Err(Refused::say("runAction", detail));
        if action == "delete-branch" {
            return refuse("This host cannot delete a change request's source branch.".to_owned());
        }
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
        if let Some(update) = update.filter(|update| !UPDATE_METHODS.contains(update)) {
            return refuse(format!("This host cannot update a branch by {update}."));
        }
        let may = self.may().await?;
        if !may.actions.contains(&action) {
            return refuse(access_refusal(action).to_owned());
        }
        if update.is_some_and(|update| !may.update_methods.contains(&update)) {
            return refuse(access_refusal("update-branch").to_owned());
        }
        let head = self.pinned(input).await?;
        let pull = self.forge.pull(self.number);
        match action {
            "merge" => self.merge(method, head, false).await,
            "enable-auto-merge" => self.merge(method, head, true).await,
            "disable-auto-merge" => self.write("DELETE", &format!("{pull}/merge"), None).await,
            "draft" => self.draft().await,
            "ready" => self.ready().await,
            "close" => {
                self.write("PATCH", &pull, Some(json!({ "state": "closed" })))
                    .await
            }
            "reopen" => {
                self.write("PATCH", &pull, Some(json!({ "state": "open" })))
                    .await
            }
            _ => {
                let path = format!("{pull}/update?style={}", update.unwrap_or("merge"));
                self.write("POST", &path, None).await
            }
        }
    }

    /// Merges, or with `when_checks_succeed` schedules the merge.
    async fn merge(
        &self,
        method: Option<&str>,
        head: Option<String>,
        when_checks_succeed: bool,
    ) -> Result<(), Refused> {
        let repo = self.repository().await?;
        let delete_branch = repo["default_delete_branch_after_merge"] == true;
        let how = match method {
            Some("fast-forward") => "fast-forward-only",
            other => other.unwrap_or("merge"),
        };
        let mut body = json!({ "Do": how, "delete_branch_after_merge": delete_branch });
        if let Some(head) = &head {
            body["head_commit_id"] = json!(head);
        }
        if when_checks_succeed {
            body["merge_when_checks_succeed"] = json!(true);
        }
        let path = format!("{}/merge", self.forge.pull(self.number));
        let sent = self.forge.write("POST", &path, Some(&body)).await;
        let Err(error) = sent else {
            return Ok(());
        };
        // Forgejo merges before it deletes the branch, so a refused deletion
        // still merged; and an answer that got lost may hide a merge. Only a
        // merge of the head the person saw counts.
        if !delete_branch && turned_down(&error) {
            return Err(self.unwritten(&error));
        }
        let look = self.pull().await.ok();
        if let Some(pull) = &look
            && pull["merged"] == true
            && head.is_none_or(|head| pull["head"]["sha"] == head.as_str())
        {
            return Ok(());
        }
        let unmerged = look.is_some_and(|pull| pull["merged"] == false);
        let refusal = self.unwritten(&error);
        Err(if delete_branch && !unmerged && turned_down(&error) {
            also(refusal, UNCLEAR)
        } else {
            refusal
        })
    }

    /// The pull request as the server holds it after its title was set.
    async fn retitle(&self, title: &str) -> Result<Value, Refused> {
        let path = self.forge.pull(self.number);
        let body = json!({ "title": title });
        let reply = self.forge.send("PATCH", &path, Some(&body)).await;
        let reply = reply.map_err(|error| self.unwritten(&error))?;
        match reply.json() {
            Ok(pull) if pull["title"].is_string() => Ok(pull),
            _ => self.pull().await.map_err(|refusal| also(refusal, UNCLEAR)),
        }
    }

    /// Forgejo has no draft flag: a title with a WIP prefix is the draft.
    async fn draft(&self) -> Result<(), Refused> {
        let refuse = |detail: String| Err(Refused::say("runAction", detail));
        let pull = self.pull().await?;
        if is_draft(&pull) {
            return Ok(());
        }
        let title = text(&pull, "title");
        if is_wip(title) {
            return refuse(
                "This Forgejo server does not treat the WIP title prefix as a draft.".to_owned(),
            );
        }
        let title = format!("WIP: {}", talia_prims::js::trim_start(title));
        if title.len() > TITLE_MAX_BYTES {
            return refuse(format!(
                "Adding the WIP prefix would exceed Forgejo's {TITLE_MAX_BYTES}-byte title limit and truncate the title. Shorten the pull request title first."
            ));
        }
        let updated = self.retitle(&title).await?;
        if is_draft(&updated) {
            return Ok(());
        }
        let ignored = updated["draft"] == false && is_wip(text(&updated, "title"));
        refuse(
            if ignored {
                "This Forgejo server does not treat the WIP title prefix as a draft. Remove the added WIP prefix from the pull request title if unwanted."
            } else {
                "Forgejo did not mark this pull request as a draft."
            }
            .to_owned(),
        )
    }

    async fn ready(&self) -> Result<(), Refused> {
        let mut patched = false;
        let done = self.unprefix(&mut patched).await;
        done.map_err(|refusal| match patched {
            true => also(
                refusal,
                "One WIP prefix has already been removed from the title.",
            ),
            false => refusal,
        })
    }

    /// Takes WIP prefixes off the title until Forgejo stops calling it a draft.
    async fn unprefix(&self, patched: &mut bool) -> Result<(), Refused> {
        let refuse = |detail: &str| Err(Refused::say("runAction", detail));
        let mut current = self.pull().await?;
        while is_draft(&current) {
            let before = text(&current, "title").to_owned();
            let title = strip_wip(&before);
            if title == before {
                return refuse(if *patched {
                    "Forgejo still marks this pull request as a draft after removing the WIP prefix. Edit the pull request title to remove any remaining server WIP prefix."
                } else {
                    "Forgejo marks this pull request as a draft with a prefix T3 Code does not recognize. Edit the pull request title to remove the server's WIP prefix."
                });
            }
            if talia_prims::js::trim(title).is_empty() {
                return refuse(
                    "Removing the WIP prefix would leave the pull request title empty. Edit the pull request title instead.",
                );
            }
            let updated = self.retitle(title).await?;
            *patched = true;
            let now = text(&updated, "title");
            if now != title && now != talia_prims::js::trim(title) && is_draft(&updated) {
                return refuse(if now == before {
                    "Forgejo did not update the pull request title when removing the WIP prefix."
                } else {
                    "The pull request title changed while removing the WIP prefix and is still a draft. Try again."
                });
            }
            current = updated;
        }
        Ok(())
    }

    async fn reviewer_choices(&self) -> Result<Value, Refused> {
        if !self.may().await?.request_reviewers {
            return Err(Refused::say(self.operation, REVIEWER_REFUSAL));
        }
        let path = format!("{}/assignees", self.forge.repo());
        let (pull, users) = futures_util::future::try_join(self.pull(), self.get(&path)).await?;
        let requested = pull["requested_reviewers"].as_array();
        let candidates: Vec<Value> = users
            .as_array()
            .into_iter()
            .flatten()
            .filter(|user| user["login"] != pull["user"]["login"])
            .filter_map(|user| {
                let mut actor = crate::forgejo_page::actor(user)?;
                actor["id"] = user["login"].clone();
                actor["kind"] = json!("user");
                actor["isRequested"] = json!(
                    requested
                        .is_some_and(|all| all.iter().any(|each| each["login"] == user["login"]))
                );
                Some(actor)
            })
            .collect();
        Ok(json!({ "candidates": candidates, "truncated": false }))
    }

    async fn ask_review(&self, input: &Value) -> Result<(), Refused> {
        if !self.may().await?.request_reviewers {
            return Err(Refused::say(self.operation, REVIEWER_REFUSAL));
        }
        let reviewers: Vec<&Value> = input["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|reviewer| &reviewer["id"])
            .collect();
        let method = if input["requested"] == true {
            "POST"
        } else {
            "DELETE"
        };
        let path = format!("{}/requested_reviewers", self.forge.pull(self.number));
        let body = json!({ "reviewers": reviewers });
        self.write(method, &path, Some(body)).await
    }

    async fn react(&self, input: &Value) -> Result<(), Refused> {
        let content = match text(input, "content") {
            "thumbs-up" => "+1",
            "thumbs-down" => "-1",
            same @ ("laugh" | "hooray" | "confused" | "heart" | "rocket" | "eyes") => same,
            _ => {
                return Err(Refused::say(
                    self.operation,
                    "Forgejo has no such reaction.",
                ));
            }
        };
        let mut comment = input["subjectId"].as_str().map(str::to_owned);
        if let Some(review) = comment.as_deref().and_then(|id| id.strip_prefix("review:")) {
            let review = number_id(review, "Invalid Forgejo review ID.", self.operation)?;
            let path = format!("{}/reviews/{review}", self.forge.pull(self.number));
            let review = self.get(&path).await?;
            let id = crate::forgejo_page::review_comment_id(&review).ok_or_else(|| {
                Refused::say(
                    self.operation,
                    "Forgejo did not return a comment ID for this review.",
                )
            })?;
            comment = Some(id.to_string());
        }
        let subject = match comment.as_deref() {
            Some(id) => {
                let id = number_id(id, "Invalid Forgejo comment ID.", self.operation)?;
                format!("{}/issues/comments/{}", self.forge.repo(), encoded(id))
            }
            None => self.forge.issue(self.number),
        };
        let method = if input["reacted"] == true {
            "POST"
        } else {
            "DELETE"
        };
        let body = json!({ "content": content });
        self.write(method, &format!("{subject}/reactions"), Some(body))
            .await
    }
}

/// One comment of a review, on the line it was written on.
fn line_comment(comment: &Value) -> Value {
    let position = &comment["position"];
    let old = position["kind"] == "deleted"
        || (position["kind"] == "context" && position["side"] == "left");
    let path = match comment["oldPath"].as_str() {
        Some(path) if old => path,
        _ => text(comment, "path"),
    };
    let line = |name: &str| position[name].as_u64().unwrap_or_default();
    json!({
        "path": path,
        "body": text(comment, "body"),
        "old_position": if old { line("oldLine") } else { 0 },
        "new_position": if old { 0 } else { line("newLine") },
    })
}

/// `stripForgejoWipPrefix`: the title without the first of the server's
/// default prefixes it starts with.
fn strip_wip(title: &str) -> &str {
    let trimmed = talia_prims::js::trim_start(title);
    for prefix in ["WIP:", "[WIP]"] {
        let start = trimmed.get(..prefix.len());
        if start.is_some_and(|start| start.eq_ignore_ascii_case(prefix)) {
            return talia_prims::js::trim_start(&trimmed[prefix.len()..]);
        }
    }
    title
}

impl Listing {
    async fn forgejo_call<'a>(
        &self,
        gt: &'a ForgejoCli,
        repository: &'a Repository,
        operation: &'a str,
        input: &Value,
    ) -> Result<Call<'a>, Value> {
        let forge = Forge::new(gt, repository).await;
        Ok(Call {
            forge: forge.map_err(|error| unavailable(&error, operation))?,
            number: input["number"].as_u64().unwrap_or_default(),
            operation,
        })
    }

    /// A write of `pullRequests.*` on a Forgejo pull request, by the method's
    /// last word; labels are in `forgejo_page`.
    pub(crate) async fn forgejo_act(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        method: &str,
        input: &Value,
    ) -> Result<(), Value> {
        let refuse = |detail: &str| Err(Refused::say(method, detail).0);
        match method {
            "replyToThread" => return refuse("This host cannot reply to a review conversation."),
            "setThreadResolution" => {
                return refuse("This host cannot resolve a review conversation.");
            }
            _ => {}
        }
        let call = self.forgejo_call(gt, repository, method, input).await?;
        let done = match method {
            "comment" => call.comment(input).await,
            "submitReview" => call.review(input).await,
            "update" => call.update(input).await,
            "runAction" => call.run_action(input).await,
            "setReaction" => call.react(input).await,
            "updateComment" => call.edit_comment(input).await,
            "requestReviewers" => call.ask_review(input).await,
            _ => Err(Refused::say(method, "This action is not supported.")),
        };
        done.map_err(|refused| refused.0)
    }

    /// `pullRequests.reviewerCandidates` of a Forgejo pull request.
    pub(crate) async fn forgejo_reviewer_choices(
        &self,
        gt: &ForgejoCli,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let operation = "reviewerCandidates";
        let call = self.forgejo_call(gt, repository, operation, input).await?;
        call.reviewer_choices().await.map_err(|refused| refused.0)
    }
}
