//! The review conversation and who and what is on a pull request:
//! `replyToThread`, `setThreadResolution`, `setReaction`, `updateComment`,
//! `setLabels`, `requestReviewers`, and the two lists to choose from.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::act::{Refused, Target};
use crate::detail::{nodes, trimmed};
use crate::github::Method;
use crate::list::Listing;
use crate::remote::encode_component;

pub(crate) const LABEL_REFUSAL: &str =
    "You need triage access on this repository to change its labels.";
const REVIEWER_REFUSAL: &str = "You need write access on this repository to ask for a review.";

impl Listing {
    /// Refuses a comment, review or thread of another pull request
    /// (`isSubjectOfPullRequest`).
    async fn own(&self, target: &Target<'_>, subject: &Value) -> Result<(), Refused> {
        let variables = json!({
            "owner": target.owner,
            "name": target.name,
            "number": target.number,
            "subjectId": subject,
        });
        let data = self.send(target, "PullRequestSubject", variables).await?;
        let expected = data["repository"]["pullRequest"]["id"].as_str();
        let node = &data["node"];
        let actual = node["__typename"].as_str().and_then(|kind| {
            let of = match kind {
                "IssueComment" => &node["pullRequest"],
                "PullRequestReviewComment" => &node["reviewCommentPullRequest"],
                "PullRequestReview" => &node["reviewPullRequest"],
                "PullRequestReviewThread" => &node["threadPullRequest"],
                _ => node,
            };
            of["id"].as_str()
        });
        if expected.is_some() && expected == actual {
            return Ok(());
        }
        Err(Refused::say(
            target.operation,
            "The named subject did not belong to the named pull request.",
        ))
    }

    pub(crate) async fn reply(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        // Whoever can read a GitHub pull request can reply.
        self.access(target).await?;
        self.own(target, &input["threadId"]).await?;
        let variables = json!({ "threadId": input["threadId"], "body": input["body"] });
        self.send(target, "AddReviewThreadReply", variables)
            .await
            .map(drop)
    }

    pub(crate) async fn resolve(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let viewer = self.access(target).await?;
        if !(viewer.writes || viewer.authored) {
            return Err(Refused::say(
                target.operation,
                "You need write access on this repository, or to have opened this change request, to resolve a review conversation.",
            ));
        }
        self.own(target, &input["threadId"]).await?;
        let name = if input["resolved"] == true {
            "ResolveReviewThread"
        } else {
            "UnresolveReviewThread"
        };
        let variables = json!({ "threadId": input["threadId"] });
        self.send(target, name, variables).await.map(drop)
    }

    /// Any reader may react, so nothing asks what the viewer may do.
    pub(crate) async fn react(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let subject = match input.get("subjectId").filter(|id| id.is_string()) {
            Some(id) => {
                self.own(target, id).await?;
                id.clone()
            }
            None => self.node_id(target).await?,
        };
        let content = input["content"].as_str().unwrap_or_default();
        let variables = json!({
            "subjectId": subject,
            "content": content.to_ascii_uppercase().replace('-', "_"),
        });
        let name = if input["reacted"] == true {
            "AddReaction"
        } else {
            "RemoveReaction"
        };
        self.send(target, name, variables).await.map(drop)
    }

    pub(crate) async fn edit_comment(
        &self,
        target: &Target<'_>,
        input: &Value,
    ) -> Result<(), Refused> {
        self.own(target, &input["commentId"]).await?;
        let name = if input["kind"] == "issue-comment" {
            "UpdateIssueComment"
        } else {
            "UpdateReviewComment"
        };
        let variables = json!({ "commentId": input["commentId"], "body": input["body"] });
        self.send(target, name, variables).await.map(drop)
    }

    /// What the viewer may do with labels, checked before either use.
    async fn may_label(&self, target: &Target<'_>) -> Result<(), Refused> {
        if self.access(target).await?.triages {
            return Ok(());
        }
        Err(Refused::say(target.operation, LABEL_REFUSAL))
    }

    async fn may_ask_review(&self, target: &Target<'_>) -> Result<(), Refused> {
        if self.access(target).await?.writes {
            return Ok(());
        }
        Err(Refused::say(target.operation, REVIEWER_REFUSAL))
    }

    pub(crate) async fn label(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        self.may_label(target).await?;
        let path = format!(
            "repos/{}/issues/{}/labels",
            target.repository.name, target.number
        );
        if input["applied"] == true {
            let body = json!({ "labels": input["labels"] });
            return self
                .rest_write(target, Method::POST, path, Some(body))
                .await;
        }
        let labels = input["labels"].as_array().into_iter().flatten();
        for label in labels.filter_map(Value::as_str) {
            let one = format!("{path}/{}", encode_component(label));
            self.rest_write(target, Method::DELETE, one, None).await?;
        }
        Ok(())
    }

    pub(crate) async fn ask_review(
        &self,
        target: &Target<'_>,
        input: &Value,
    ) -> Result<(), Refused> {
        self.may_ask_review(target).await?;
        let reviewers = input["reviewers"].as_array().map_or(&[][..], Vec::as_slice);
        let of_kind = |kind: &str| -> Vec<&Value> {
            let matching = reviewers.iter().filter(|one| one["kind"] == kind);
            matching.map(|one| &one["id"]).collect()
        };
        let body = json!({
            "reviewers": of_kind("user"),
            "team_reviewers": of_kind("team"),
        });
        let method = if input["requested"] == true {
            Method::POST
        } else {
            Method::DELETE
        };
        let path = format!(
            "repos/{}/pulls/{}/requested_reviewers",
            target.repository.name, target.number
        );
        self.rest_write(target, method, path, Some(body)).await
    }

    pub(crate) async fn label_choices(&self, target: &Target<'_>) -> Result<Value, Refused> {
        self.may_label(target).await?;
        let found = self.about(target, "LabelCandidates", Value::Null).await?;
        Ok(label_candidates(&found))
    }

    pub(crate) async fn reviewer_choices(
        &self,
        target: &Target<'_>,
        input: &Value,
    ) -> Result<Value, Refused> {
        self.may_ask_review(target).await?;
        let extra = json!({ "query": input["query"] });
        let found = self.about(target, "ReviewerCandidates", extra).await?;
        let searched = trimmed(&input["query"]).is_some();
        Ok(reviewer_candidates(&found, searched))
    }
}

/// `toLabelCandidates`: a label on the pull request stays removable when the
/// repository's first page does not have it.
fn label_candidates(repository: &Value) -> Value {
    let mut applied: Vec<&str> = Vec::new();
    for label in nodes(&repository["pullRequest"]["labels"]) {
        if let Some(name) = trimmed(&label["name"])
            && !applied.contains(&name)
        {
            applied.push(name);
        }
    }
    let mut listed: Vec<(&str, Value)> = Vec::new();
    for node in nodes(&repository["labels"]) {
        let Some(name) = trimmed(&node["name"]) else {
            continue;
        };
        let candidate = json!({
            "name": name,
            "color": trimmed(&node["color"]),
            "description": trimmed(&node["description"]),
            "isApplied": applied.contains(&name),
        });
        match listed.iter_mut().find(|(held, _)| *held == name) {
            Some((_, held)) => *held = candidate,
            None => listed.push((name, candidate)),
        }
    }
    let missing = applied
        .iter()
        .filter(|name| !listed.iter().any(|(held, _)| held == *name));
    let mut candidates: Vec<Value> = missing
        .map(|name| json!({ "name": name, "color": null, "description": null, "isApplied": true }))
        .collect();
    candidates.extend(listed.into_iter().map(|(_, candidate)| candidate));
    json!({
        "candidates": candidates,
        "truncated": repository["labels"]["pageInfo"]["hasNextPage"] == true,
    })
}

/// `toReviewerCandidates`: those already asked, then who can be assigned. A
/// search keeps only the people GitHub matched.
fn reviewer_candidates(repository: &Value, searched: bool) -> Value {
    let pull = &repository["pullRequest"];
    let author = trimmed(&pull["author"]["login"]);
    // The newest request of each reviewer is when the outstanding one was made.
    let mut asked_at: HashMap<(bool, &str), &str> = HashMap::new();
    for node in nodes(&pull["requestEvents"]) {
        let asked = &node["requestedReviewer"];
        let slug = trimmed(&asked["slug"]);
        let id = slug.or_else(|| trimmed(&asked["login"]));
        let (Some(id), Some(at)) = (id, trimmed(&node["createdAt"])) else {
            continue;
        };
        let held = asked_at.entry((slug.is_some(), id)).or_insert(at);
        *held = at.max(held);
    }
    let mut found: Vec<(bool, &str, Value)> = Vec::new();
    for request in nodes(&pull["reviewRequests"]) {
        let asked = &request["requestedReviewer"];
        let slug = trimmed(&asked["slug"]);
        let Some(id) = slug.or_else(|| trimmed(&asked["login"])) else {
            continue;
        };
        let team = slug.is_some();
        // A team row names its own fields, even when they are null.
        let either =
            |first: &str, second: &str| trimmed(asked.get(first).unwrap_or(&asked[second]));
        let login = if team {
            trimmed(&asked["combinedSlug"]).unwrap_or(id)
        } else {
            id
        };
        let mut candidate = json!({
            "id": id,
            "kind": if team { "team" } else { "user" },
            "login": login,
            "name": either("teamName", "name"),
            "avatarUrl": either("teamAvatarUrl", "avatarUrl"),
            "isRequested": true,
        });
        if let Some(at) = asked_at.get(&(team, id)) {
            candidate["requestedAt"] = json!(at);
        }
        match found.iter_mut().find(|row| row.0 == team && row.1 == id) {
            Some(row) => row.2 = candidate,
            None => found.push((team, id, candidate)),
        }
    }
    // GitHub's own suggestions lead the rest.
    let suggested = pull["suggestedReviewers"].as_array();
    for node in suggested.into_iter().flatten() {
        let reviewer = &node["reviewer"];
        let Some(login) = trimmed(&reviewer["login"]) else {
            continue;
        };
        if Some(login) == author || found.iter().any(|row| !row.0 && row.1 == login) {
            continue;
        }
        let why = if node["isAuthor"] == true {
            "touched these files"
        } else if node["isCommenter"] == true {
            "commented on these files"
        } else {
            "suggested by GitHub"
        };
        let candidate = json!({
            "id": login,
            "kind": "user",
            "login": login,
            "name": trimmed(&reviewer["name"]),
            "avatarUrl": trimmed(&reviewer["avatarUrl"]),
            "isRequested": false,
            "suggestion": why,
        });
        found.push((false, login, candidate));
    }
    let mut matched: Vec<&str> = Vec::new();
    for node in nodes(&repository["assignableUsers"]) {
        let Some(login) = trimmed(&node["login"]) else {
            continue;
        };
        matched.push(login);
        if Some(login) == author || found.iter().any(|row| !row.0 && row.1 == login) {
            continue;
        }
        let candidate = json!({
            "id": login,
            "kind": "user",
            "login": login,
            "name": trimmed(&node["name"]),
            "avatarUrl": trimmed(&node["avatarUrl"]),
            "isRequested": false,
        });
        found.push((false, login, candidate));
    }
    let kept = found
        .into_iter()
        .filter(|(team, id, _)| !searched || (!team && matched.contains(id)));
    json!({
        "candidates": kept.map(|(_, _, candidate)| candidate).collect::<Vec<_>>(),
        "truncated": repository["assignableUsers"]["pageInfo"]["hasNextPage"] == true,
    })
}
