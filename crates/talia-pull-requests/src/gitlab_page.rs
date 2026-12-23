//! A GitLab project's merge requests on the pull request pages: the list, one
//! of them, its conversation and its changes, asked of `glab`
//! (`GitLabPullRequestProvider`). To read only: nothing here acts on one.

use std::fmt::Write as _;

use futures_util::future::{join, join_all, join3};
use serde_json::{Map, Value, json};

use crate::answers::About;
use crate::detail::ref_key;
use crate::diff::quoted;
use crate::gitlab::{Glab, GlabError, encoded};
use crate::list::{Listing, Repository, author_filter};
use crate::summary::{ReadFailure, Reason};

/// GitLab's largest page.
const PAGE: usize = 100;
/// The files of one page of changes; larger ones fail on older GitLabs.
const DIFF_PAGE: usize = 30;
const TTL_MS: i64 = 30_000;
const VIEWER_TTL_MS: i64 = 10 * 60_000;

/// Upstream's GraphQL documents: what REST does not say.
const STATES_QUERY: &str = "query($fullPath: ID!, $iids: [String!]) {
  metadata { enterprise }
  project(fullPath: $fullPath) {
    mergeRequests(iids: $iids, first: 100) {
      nodes { iid approved approvedBy(first: 1) { nodes { username } }
  reviewers(first: 20) { nodes { username mergeRequestInteraction { reviewState } } }
  headPipeline { status } }
    }
  }
}";
const STATS_QUERY: &str = "query($fullPath: ID!, $iids: [String!]) {
  project(fullPath: $fullPath) {
    mergeRequests(iids: $iids, first: 100) {
      nodes { iid diffStatsSummary { additions deletions } }
    }
  }
}";
const LABELS_QUERY: &str = "query($fullPath: ID!, $iid: String!) {
  project(fullPath: $fullPath) {
    mergeRequest(iid: $iid) {
      userPermissions { adminMergeRequest }
      labels(first: 100) { nodes { title color description } }
    }
  }
}";

/// What the projects on another forge add to the list.
#[derive(Default)]
pub(crate) struct Listed {
    pub viewers: Map<String, Value>,
    pub providers: Vec<Value>,
    pub entries: Vec<Value>,
    pub errors: Vec<Value>,
    pub truncated: bool,
    /// Whether any host of theirs could be asked.
    pub read: bool,
    /// Where a repository's list carries on, by its key.
    pub next: Map<String, Value>,
}

fn trimmed(value: &Value) -> Option<&str> {
    let value = talia_prims::js::trim(value.as_str()?);
    (!value.is_empty()).then_some(value)
}

fn actor(raw: &Value) -> Option<Value> {
    let login = trimmed(&raw["username"])?;
    Some(json!({
        "login": login,
        "name": trimmed(&raw["name"]),
        "avatarUrl": trimmed(&raw["avatar_url"]),
    }))
}

/// The labels as REST names them, a name alone or an object.
fn labels(raw: &Value) -> Vec<(&str, Option<&str>, Option<&str>)> {
    let listed = raw.as_array().into_iter().flatten();
    listed
        .filter_map(|label| match label.as_str() {
            Some(_) => Some((trimmed(label)?, None, None)),
            None => Some((
                trimmed(&label["name"])?,
                trimmed(&label["color"]),
                trimmed(&label["description"]),
            )),
        })
        .collect()
}

fn state(raw: &Value) -> &'static str {
    if trimmed(&raw["merged_at"]).is_some() {
        return "merged";
    }
    match trimmed(&raw["state"]).map(str::to_lowercase).as_deref() {
        Some("merged") => "merged",
        Some("closed") => "closed",
        _ => "open",
    }
}

fn mergeability(raw: &Value) -> &'static str {
    if raw["has_conflicts"] == true {
        return "conflicting";
    }
    match trimmed(&raw["merge_status"])
        .map(str::to_lowercase)
        .as_deref()
    {
        Some("can_be_merged") => "mergeable",
        Some("cannot_be_merged") => "conflicting",
        _ => "unknown",
    }
}

fn is_draft(raw: &Value) -> bool {
    let draft = raw["draft"].as_bool();
    draft
        .or_else(|| raw["work_in_progress"].as_bool())
        .unwrap_or(false)
}

fn rebase_required(raw: &Value) -> Option<bool> {
    match trimmed(&raw["detailed_merge_status"]) {
        Some("need_rebase") => Some(true),
        Some("mergeable") => Some(false),
        _ => None,
    }
}

/// How many files a merge request changes; GitLab stops counting at a limit
/// and marks that with a plus.
fn changed_files(raw: &Value) -> u64 {
    trimmed(&raw["changes_count"])
        .map(|count| count.trim_end_matches('+'))
        .and_then(|count| count.parse().ok())
        .unwrap_or(0)
}

/// `toListState`: what the reviewers and the pipeline of a listed one say.
fn standing(
    node: &Value,
    enterprise: Option<bool>,
) -> (Option<&'static str>, Option<Option<&'static str>>) {
    let status = trimmed(&node["headPipeline"]["status"]).map(str::to_lowercase);
    let checks = match status.as_deref() {
        Some("success") => Some("passing"),
        Some("failure" | "failed" | "cancelled" | "canceled") => Some("failing"),
        Some("pending" | "created" | "waiting_for_resource" | "preparing" | "scheduled") => {
            Some("pending")
        }
        _ => None,
    };
    let reviewers = node["reviewers"]["nodes"].as_array();
    let asked_for_changes = reviewers
        .into_iter()
        .flatten()
        .any(|reviewer| reviewer["mergeRequestInteraction"]["reviewState"] == "REQUESTED_CHANGES");
    if asked_for_changes {
        return (checks, Some(Some("changes-requested")));
    }
    let approved = node["approved"].as_bool();
    let approvals = node["approvedBy"]["nodes"].as_array().map(Vec::len);
    let (Some(approved), Some(approvals)) = (approved, approvals) else {
        return (checks, None);
    };
    if !approved && approvals == 0 && enterprise.is_none() {
        return (checks, None);
    }
    let decision = if !approved && (enterprise == Some(true) || approvals > 0) {
        Some("review-required")
    } else {
        (approvals > 0).then_some("approved")
    };
    (checks, Some(decision))
}

fn unavailable(error: GlabError, operation: &'static str) -> Value {
    let reason = match error {
        GlabError::Missing => Reason::MissingTool,
        GlabError::SignedOut => Reason::Unauthenticated,
        _ => Reason::Failed,
    };
    let failure = ReadFailure {
        reason,
        detail: error.to_string(),
        operation,
    };
    let mut wire = failure.wire();
    if wire["_tag"] == "PullRequestOperationError" {
        wire["operation"] = json!(operation);
    }
    wire
}

/// The query string of the list (`listPage`).
fn listed_path(repository: &Repository, input: &Value, viewer: &str, size: usize) -> String {
    let mut params: Vec<(&str, String)> = Vec::new();
    let wanted = input["state"].as_str().unwrap_or("open");
    let wanted = if wanted == "open" { "opened" } else { wanted };
    params.push(("state", wanted.to_owned()));
    let involvement = input["involvement"].as_str().unwrap_or("all");
    match involvement {
        "authored" => params.push(("author_username", viewer.to_owned())),
        "reviewing" => params.push(("reviewer_username", viewer.to_owned())),
        _ => {}
    }
    if let Some(search) = trimmed(&input["query"]) {
        params.push(("search", search.to_owned()));
    }
    let filters = &input["filters"];
    let listable = |name: &&str| {
        let name = talia_prims::js::trim(name);
        !name.contains(',')
            && !name.eq_ignore_ascii_case("none")
            && !name.eq_ignore_ascii_case("any")
    };
    let groups = filters["labels"].as_array().into_iter().flatten();
    let required: Vec<&str> = groups
        .filter_map(|group| match group.as_array()?.as_slice() {
            [only] => only.as_str(),
            _ => None,
        })
        .filter(listable)
        .collect();
    if !required.is_empty() {
        params.push(("labels", required.join(",")));
    }
    let excluded = filters["excludedLabels"].as_array().into_iter().flatten();
    let excluded: Vec<&str> = excluded
        .filter_map(Value::as_str)
        .filter(listable)
        .collect();
    if !excluded.is_empty() {
        params.push(("not[labels]", excluded.join(",")));
    }
    if let Some(author) = filters["author"].as_str()
        && involvement != "authored"
    {
        params.push(("author_username", author_filter(author, viewer).to_owned()));
    }
    if let Some(draft) = filters["draft"].as_str() {
        let wip = if draft == "only" { "yes" } else { "no" };
        params.push(("wip", wip.to_owned()));
    }
    match filters["review"].as_str() {
        Some("approved") => params.push(("approved_by_usernames[]", "Any".to_owned())),
        Some("none") => params.push(("approved_by_ids[]", "None".to_owned())),
        _ => {}
    }
    params.push(("order_by", "updated_at".to_owned()));
    params.push(("sort", "desc".to_owned()));
    params.push(("with_labels_details", "true".to_owned()));
    params.push(("per_page", size.to_string()));
    params.push(("page", "1".to_owned()));
    let mut path = format!("projects/{}/merge_requests", encoded(&repository.name));
    for (at, (name, value)) in params.iter().enumerate() {
        let joint = if at == 0 { '?' } else { '&' };
        // The names are GitLab's own and are written as they are.
        let _ = write!(path, "{joint}{name}={}", encoded(value));
    }
    path
}

fn entry(repository: &Repository, raw: &Value, viewer: &str, observed: i64) -> Option<Value> {
    let number = raw["iid"].as_u64()?;
    let mut fields = Map::new();
    let mut put = |key: &str, value: Value| {
        fields.insert(key.to_owned(), value);
    };
    put("viewer", json!(viewer));
    put("provider", json!("gitlab"));
    put("host", json!(repository.host));
    put("projectId", json!(repository.project_id));
    put("projectTitle", json!(repository.title));
    put("repository", json!(repository.name));
    put("number", json!(number));
    put("title", json!(raw["title"].as_str()?));
    put("url", json!(trimmed(&raw["web_url"])?));
    put("author", actor(&raw["author"]).unwrap_or(Value::Null));
    put("headBranch", json!(trimmed(&raw["source_branch"])?));
    put("baseBranch", json!(trimmed(&raw["target_branch"])?));
    put("state", json!(state(raw)));
    put("isDraft", json!(is_draft(raw)));
    put("mergeability", json!(mergeability(raw)));
    if let Some(required) = rebase_required(raw) {
        put("rebaseRequired", json!(required));
    }
    put("additions", json!(0));
    put("deletions", json!(0));
    put("createdAt", json!(raw["created_at"].as_str()?));
    put("updatedAt", json!(raw["updated_at"].as_str()?));
    put("observedAt", json!(observed));
    let login = |user: &Value| trimmed(&user["username"]).map(str::to_lowercase);
    let me = viewer.to_lowercase();
    let reviewers = raw["reviewers"].as_array().into_iter().flatten();
    let asked = login(&raw["author"]).is_none_or(|author| author != me)
        && reviewers.filter_map(login).any(|reviewer| reviewer == me);
    put("viewerReviewRequested", json!(asked));
    let named = labels(&raw["labels"]).into_iter();
    let named: Vec<Value> = named
        .map(|(name, color, description)| {
            json!({ "name": name, "color": color, "description": description })
        })
        .collect();
    put("labels", json!(named));
    Some(Value::Object(fields))
}

/// Whether a row has one label of every group asked for; GitLab only narrows
/// by the groups of one.
fn labelled(row: &Value, groups: &Value) -> bool {
    let groups = groups.as_array().into_iter().flatten();
    let carried = row["labels"].as_array();
    groups.filter_map(Value::as_array).all(|group| {
        group.is_empty()
            || group.iter().filter_map(Value::as_str).any(|wanted| {
                let carried = carried.into_iter().flatten();
                let mut names = carried.filter_map(|label| label["name"].as_str());
                names.any(|name| name.eq_ignore_ascii_case(wanted))
            })
    })
}

/// `quoteGitPatchPath` over a diff GitLab sends one file at a time
/// (`mergeRequestPatch`).
fn patch(files: &[Value]) -> (String, bool) {
    let mut sections = Vec::new();
    let mut truncated = false;
    for file in files {
        let (Some(old), Some(new)) = (file["old_path"].as_str(), file["new_path"].as_str()) else {
            truncated = true;
            continue;
        };
        let hunks = file["diff"].as_str().unwrap_or_default();
        let withheld = file["too_large"] == true || file["collapsed"] == true;
        truncated |= hunks.is_empty() && withheld;
        let (added, deleted) = (file["new_file"] == true, file["deleted_file"] == true);
        let mode = |key: &str| file[key].as_str().filter(|mode| !mode.is_empty());
        let mut header = vec![format!(
            "diff --git {} {}",
            quoted(&format!("a/{old}")),
            quoted(&format!("b/{new}"))
        )];
        if added {
            header.push(format!(
                "new file mode {}",
                mode("b_mode").unwrap_or("100644")
            ));
        }
        if deleted {
            let mode = mode("a_mode").unwrap_or("100644");
            header.push(format!("deleted file mode {mode}"));
        }
        if let (false, false, Some(before), Some(after)) =
            (added, deleted, mode("a_mode"), mode("b_mode"))
            && before != after
        {
            header.push(format!("old mode {before}"));
            header.push(format!("new mode {after}"));
        }
        if file["renamed_file"] == true {
            let similarity = if hunks.is_empty() && !withheld {
                100
            } else {
                0
            };
            header.push(format!("similarity index {similarity}%"));
            header.push(format!("rename from {}", quoted(old)));
            header.push(format!("rename to {}", quoted(new)));
        }
        let side = |gone: bool, path: String| {
            if gone {
                "/dev/null".to_owned()
            } else {
                quoted(&path)
            }
        };
        header.push(format!("--- {}", side(added, format!("a/{old}"))));
        header.push(format!("+++ {}", side(deleted, format!("b/{new}"))));
        let mut section = header.join("\n");
        if !hunks.is_empty() {
            section.push('\n');
            section.push_str(hunks);
            if !hunks.ends_with('\n') {
                section.push('\n');
            }
        }
        sections.push(section);
    }
    (sections.join("\n"), truncated)
}

impl Listing {
    async fn gitlab_viewer(
        &self,
        glab: &Glab,
        repository: &Repository,
    ) -> Result<String, GlabError> {
        let key = format!("gitlab viewer {}", repository.host);
        if let Some(Value::String(held)) = self.held(&key, VIEWER_TTL_MS, VIEWER_TTL_MS) {
            return Ok(held);
        }
        let user = glab.api(&repository.root, &repository.host, "user").await?;
        let login = trimmed(&user["username"]).ok_or(GlabError::Unreadable)?;
        self.hold(key, json!(login));
        Ok(login.to_owned())
    }

    /// One project's merge requests, and whether there are more.
    async fn gitlab_rows(
        &self,
        glab: &Glab,
        repository: &Repository,
        viewer: &str,
        input: &Value,
        limit: usize,
    ) -> Result<(Vec<Value>, bool), GlabError> {
        let size = (limit + 1).min(PAGE);
        let path = listed_path(repository, input, viewer, size);
        let listed = glab.api(&repository.root, &repository.host, &path).await?;
        let listed = listed.as_array().ok_or(GlabError::Unreadable)?;
        let observed = self.clock.now_millis();
        let rows = listed
            .iter()
            .filter_map(|raw| entry(repository, raw, viewer, observed));
        let mut rows: Vec<Value> = rows.collect();
        let more = rows.len() > limit || listed.len() >= size;
        rows.truncate(limit);
        if rows.is_empty() {
            return Ok((rows, more));
        }
        let numbers: Vec<u64> = rows
            .iter()
            .filter_map(|row| row["number"].as_u64())
            .collect();
        self.add_standing(glab, repository, &numbers, &mut rows, false)
            .await;
        let filters = &input["filters"];
        rows.retain(|row| labelled(row, &filters["labels"]));
        if let Some(review @ ("changes-requested" | "review-required")) = filters["review"].as_str()
        {
            rows.retain(|row| row["reviewDecision"] == review);
        }
        Ok((rows, more))
    }

    /// Adds what the reviewers and the pipelines say to rows with these
    /// numbers, which are shown without it when that read fails. With `nulls`
    /// they also say that there is nothing.
    async fn add_standing(
        &self,
        glab: &Glab,
        repository: &Repository,
        numbers: &[u64],
        rows: &mut [Value],
        nulls: bool,
    ) {
        let numbers: Vec<String> = numbers.iter().map(u64::to_string).collect();
        let variables = json!({ "fullPath": repository.name, "iids": numbers });
        let states = glab
            .graphql(&repository.root, &repository.host, STATES_QUERY, variables)
            .await;
        let Ok(states) = states else {
            return;
        };
        let enterprise = states["data"]["metadata"]["enterprise"].as_bool();
        let nodes = states["data"]["project"]["mergeRequests"]["nodes"].as_array();
        for node in nodes.into_iter().flatten() {
            let number = node["iid"].as_str().and_then(|iid| iid.parse::<u64>().ok());
            let row = rows.iter_mut().find(|row| row["number"].as_u64() == number);
            let Some(row) = row.and_then(Value::as_object_mut) else {
                continue;
            };
            let (checks, decision) = standing(node, enterprise);
            if checks.is_some() || nulls {
                row.insert("checksState".to_owned(), json!(checks));
            }
            if let Some(decision) = decision.filter(|it| it.is_some() || nulls) {
                row.insert("reviewDecision".to_owned(), json!(decision));
            }
        }
    }

    /// A merge request as the sync of linked ones reads it
    /// (`getChangeRequestSummary`), never an earlier answer.
    pub(crate) async fn gitlab_summary(
        &self,
        glab: &Glab,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let (root, host) = (repository.root.as_str(), repository.host.as_str());
        let path = format!(
            "projects/{}/merge_requests/{number}?include_diverged_commits_count=true",
            encoded(&repository.name)
        );
        let one = json!({ "fullPath": repository.name, "iids": [number.to_string()] });
        let (raw, stats) = join(
            glab.api(root, host, &path),
            glab.graphql(root, host, STATS_QUERY, one),
        )
        .await;
        let failed = |error: GlabError| ReadFailure {
            reason: match error {
                GlabError::Missing => Reason::MissingTool,
                GlabError::SignedOut => Reason::Unauthenticated,
                GlabError::NotFound => Reason::NotFound,
                _ => Reason::Failed,
            },
            detail: error.to_string(),
            operation: "summary",
        };
        let raw = raw.map_err(failed)?;
        let observed = self.clock.now_millis();
        let mut row =
            entry(repository, &raw, "", observed).ok_or_else(|| failed(GlabError::Unreadable))?;
        let stats = stats.unwrap_or_default();
        let iid = number.to_string();
        let nodes = stats["data"]["project"]["mergeRequests"]["nodes"].as_array();
        let counted = nodes
            .into_iter()
            .flatten()
            .find(|node| node["iid"].as_str() == Some(iid.as_str()))
            .map_or(&Value::Null, |node| &node["diffStatsSummary"]);
        for name in ["additions", "deletions"] {
            if let Some(count) = counted[name].as_u64() {
                row[name] = json!(count);
            }
        }
        row["changedFiles"] = json!(changed_files(&raw));
        row["mergedAt"] = json!(trimmed(&raw["merged_at"]));
        row["closedAt"] = json!(trimmed(&raw["closed_at"]));
        self.add_standing(
            glab,
            repository,
            &[number],
            std::slice::from_mut(&mut row),
            true,
        )
        .await;
        Ok(row)
    }

    /// The GitLab projects' part of `pullRequests.list`. A list is not carried
    /// on: the first page is all of a project's.
    pub(crate) async fn gitlab_list(
        &self,
        glab: &Glab,
        repositories: &[Repository],
        input: &Value,
        limit: usize,
    ) -> Listed {
        let mut listed = Listed::default();
        let mut hosts: Vec<&Repository> = Vec::new();
        for repository in repositories {
            if !hosts.iter().any(|each| each.host == repository.host) {
                hosts.push(repository);
            }
        }
        let asked = hosts.iter().map(|one| self.gitlab_viewer(glab, one));
        let viewers = join_all(asked).await;
        let mut readable: Vec<(&Repository, &str)> = Vec::new();
        for (one, viewer) in hosts.iter().zip(&viewers) {
            let detail = match viewer {
                Ok(login) => {
                    listed.viewers.insert(one.host.clone(), json!(login));
                    listed.read = true;
                    Value::Null
                }
                Err(error) => json!(error.to_string()),
            };
            let on_host = repositories.iter().filter(|r| r.host == one.host);
            listed.providers.push(json!({
                "host": one.host,
                "kind": "gitlab",
                "searchesOnHost": true,
                "actions": [],
                "projectCount": on_host.clone().count(),
                "configured": viewer.is_ok(),
                "detail": detail,
            }));
            for repository in on_host {
                match viewer {
                    Ok(login) => readable.push((repository, login)),
                    Err(_) => listed.errors.push(unread(repository)),
                }
            }
        }
        let reads = readable
            .iter()
            .map(|(repository, viewer)| self.gitlab_rows(glab, repository, viewer, input, limit));
        for ((repository, _), rows) in readable.iter().zip(join_all(reads).await) {
            match rows {
                Ok((rows, more)) => {
                    listed.truncated |= more;
                    listed.entries.extend(rows);
                }
                Err(_) => listed.errors.push(unread(repository)),
            }
        }
        listed
    }

    /// `pullRequests.detail` of a merge request.
    pub(crate) async fn gitlab_detail(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("detail", repository, number);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Ok(held);
        }
        let (root, host) = (repository.root.as_str(), repository.host.as_str());
        let path = format!(
            "projects/{}/merge_requests/{number}?include_diverged_commits_count=true",
            encoded(&repository.name)
        );
        let one = json!({ "fullPath": repository.name, "iid": number.to_string() });
        let some = json!({ "fullPath": repository.name, "iids": [number.to_string()] });
        let (raw, named, stats) = join3(
            glab.api(root, host, &path),
            glab.graphql(root, host, LABELS_QUERY, one),
            glab.graphql(root, host, STATS_QUERY, some),
        )
        .await;
        let raw = raw.map_err(|error| unavailable(error, "detail"))?;
        let viewer = self.gitlab_viewer(glab, repository).await.ok();
        let invalid = || unavailable(GlabError::Unreadable, "detail");

        // REST names the labels of one merge request without their colors.
        let named = named.unwrap_or_default();
        let named = named["data"]["project"]["mergeRequest"]["labels"]["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let colored: Vec<Value> = labels(&raw["labels"])
            .into_iter()
            .map(|(name, color, description)| {
                let known = named.iter().find(|label| label["title"] == name);
                let color = color.or_else(|| trimmed(&known?["color"]));
                let description = description.or_else(|| trimmed(&known?["description"]));
                json!({ "name": name, "color": color, "description": description })
            })
            .collect();
        let stats = stats.unwrap_or_default();
        let counted = &stats["data"]["project"]["mergeRequests"]["nodes"][0]["diffStatsSummary"];
        let changed = changed_files(&raw);
        let reviewers = raw["reviewers"].as_array().into_iter().flatten();
        let reviewers: Vec<Value> = reviewers.filter_map(actor).collect();

        let mut fields = Map::new();
        let mut put = |key: &str, value: Value| {
            fields.insert(key.to_owned(), value);
        };
        put("provider", json!("gitlab"));
        put(
            "capabilities",
            json!({
                "diff": true,
                "comment": false,
                "actions": [],
                "mergeMethods": [],
                "search": true,
                "mentions": false,
                "referenceSigils": ["#", "!"],
                "review": {
                    "inlineComment": false,
                    "rangeComment": false,
                    "reply": false,
                    "resolve": false,
                    "verdicts": [],
                },
                "reviewers": {
                    "request": false,
                    "listCandidates": false,
                    "searchCandidates": false,
                },
            }),
        );
        put("projectId", json!(repository.project_id));
        put("projectTitle", json!(repository.title));
        put("workspaceRoot", json!(repository.root));
        put("repository", json!(repository.name));
        put("number", json!(number));
        put("title", json!(raw["title"].as_str().ok_or_else(invalid)?));
        put(
            "body",
            json!(raw["description"].as_str().unwrap_or_default()),
        );
        put("url", json!(trimmed(&raw["web_url"]).ok_or_else(invalid)?));
        put("author", actor(&raw["author"]).unwrap_or(Value::Null));
        put("state", json!(state(&raw)));
        put("isDraft", json!(is_draft(&raw)));
        put("mergeability", json!(mergeability(&raw)));
        if let Some(required) = rebase_required(&raw) {
            put("rebaseRequired", json!(required));
        }
        put(
            "additions",
            json!(counted["additions"].as_u64().unwrap_or(0)),
        );
        put(
            "deletions",
            json!(counted["deletions"].as_u64().unwrap_or(0)),
        );
        put("changedFiles", json!(changed));
        let head = trimmed(&raw["source_branch"]).ok_or_else(invalid)?;
        put("headBranch", json!(head));
        if let Some(sha) = trimmed(&raw["sha"]) {
            put("headSha", json!(sha));
        }
        let base = trimmed(&raw["target_branch"]).ok_or_else(invalid)?;
        put("baseBranch", json!(base));
        put("createdAt", raw["created_at"].clone());
        put("updatedAt", raw["updated_at"].clone());
        put("observedAt", json!(self.clock.now_millis()));
        put("mergedAt", json!(trimmed(&raw["merged_at"])));
        put("closedAt", json!(trimmed(&raw["closed_at"])));
        put("reviewers", json!(reviewers));
        put("labels", json!(colored));
        put("checks", json!([]));
        put(
            "mergeCapabilities",
            json!({ "merge": false, "squash": false, "rebase": false }),
        );
        put(
            "viewerPermissions",
            json!({
                "actions": [],
                "comment": false,
                "resolve": false,
                "verdicts": [],
                "requestReviewers": false,
            }),
        );
        if let Some(viewer) = viewer {
            put("viewer", json!(viewer));
        }
        match raw["diverged_commits_count"].as_u64() {
            None => put("baseComparison", json!("unknown")),
            Some(0) => put("baseComparison", json!("up-to-date")),
            Some(behind) => {
                put("baseComparison", json!("behind"));
                put("behindBy", json!(behind));
            }
        }
        let detail = Value::Object(fields);
        self.hold_about(key, About::of(repository, number), detail.clone());
        Ok(detail)
    }

    /// `pullRequests.activity` of a merge request: its comments, those on a
    /// line among them, and its commits.
    pub(crate) async fn gitlab_activity(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let one = format!(
            "projects/{}/merge_requests/{number}",
            encoded(&repository.name)
        );
        let (root, host) = (repository.root.as_str(), repository.host.as_str());
        let notes = format!("{one}/notes?per_page={PAGE}&page=1&order_by=created_at&sort=asc");
        let commits = format!("{one}/commits?per_page={PAGE}&with_stats=true");
        let (notes, commits) =
            join(glab.api(root, host, &notes), glab.api(root, host, &commits)).await;
        let notes = notes.map_err(|error| unavailable(error, "activity"))?;
        let notes = notes.as_array().cloned().unwrap_or_default();
        let web = format!(
            "https://{host}/{}/-/merge_requests/{number}",
            repository.name
        );
        let comments: Vec<Value> = notes
            .iter()
            .filter(|note| note["system"] != true)
            .filter_map(|note| {
                let id = note["id"].as_u64()?;
                let body = note["body"].as_str().filter(|b| !b.trim().is_empty())?;
                let line = trimmed(&note["type"]) == Some("DiffNote");
                let place = &note["position"];
                let path = trimmed(&place["new_path"]).or_else(|| trimmed(&place["old_path"]));
                Some(json!({
                    "id": id.to_string(),
                    "kind": if line { "review-comment" } else { "issue-comment" },
                    "author": actor(&note["author"]),
                    "body": body,
                    "createdAt": note["created_at"],
                    "url": format!("{web}#note_{id}"),
                    "path": path,
                    "reviewState": null,
                    "reactions": [],
                }))
            })
            .collect();
        let commits = commits.ok();
        let listed = commits.as_ref().and_then(Value::as_array);
        // GitLab names the newest first; the page reads oldest first.
        let commits: Vec<Value> = listed
            .into_iter()
            .flatten()
            .rev()
            .filter_map(|commit| {
                let date = trimmed(&commit["committed_date"])
                    .or_else(|| trimmed(&commit["created_at"]))?;
                let name = trimmed(&commit["author_name"]);
                let login = name.or_else(|| trimmed(&commit["author_email"]));
                let authors = login.map_or_else(Vec::new, |login| {
                    vec![json!({ "login": login, "name": name, "avatarUrl": null })]
                });
                let mut said = Map::new();
                said.insert("oid".to_owned(), json!(commit["id"].as_str()?));
                let headline = commit["title"].as_str().unwrap_or_default();
                said.insert("messageHeadline".to_owned(), json!(headline));
                said.insert("committedDate".to_owned(), json!(date));
                for key in ["additions", "deletions"] {
                    if let Some(count) = commit["stats"][key].as_u64() {
                        said.insert(key.to_owned(), json!(count));
                    }
                }
                said.insert("authors".to_owned(), json!(authors));
                Some(Value::Object(said))
            })
            .collect();
        Ok(json!({
            "reactions": [],
            "comments": comments,
            "commentCount": comments.len(),
            "commentsTruncated": notes.len() >= PAGE,
            "reviewThreads": [],
            "overviewThreads": [],
            "commits": commits,
        }))
    }

    /// `pullRequests.diff` of a merge request, or of one of its commits.
    pub(crate) async fn gitlab_diff(
        &self,
        glab: &Glab,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let project = format!("projects/{}", encoded(&repository.name));
        let page = input["cursor"]
            .as_str()
            .and_then(|cursor| cursor.parse::<u32>().ok())
            .unwrap_or(1);
        let commit = input["commit"].as_str();
        let (changes, size) = match commit {
            Some(sha) if !sha.is_empty() && sha.chars().all(|c| c.is_ascii_hexdigit()) => {
                (format!("{project}/repository/commits/{sha}/diff"), PAGE)
            }
            Some(_) => return Err(unavailable(GlabError::NotFound, "diff")),
            None => (
                format!("{project}/merge_requests/{number}/diffs"),
                DIFF_PAGE,
            ),
        };
        let path = format!("{changes}?per_page={size}&page={page}");
        let files = glab
            .api(&repository.root, &repository.host, &path)
            .await
            .map_err(|error| unavailable(error, "diff"))?;
        let files = files
            .as_array()
            .ok_or_else(|| unavailable(GlabError::Unreadable, "diff"))?;
        let (patch, truncated) = patch(files);
        let next = (files.len() >= size).then(|| (page + 1).to_string());
        Ok(json!({
            "patch": patch,
            "truncated": truncated,
            "nextCursor": next,
            "withheldFilesReadable": false,
        }))
    }
}

fn unread(repository: &Repository) -> Value {
    json!({
        "projectId": repository.project_id,
        "projectTitle": repository.title,
        "message": format!("{} could not be read.", repository.name),
    })
}
