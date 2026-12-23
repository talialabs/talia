//! `pullRequests.checks`, the head's checks alone, asked again while some
//! still run; and `pullRequests.preview`, the few fields a hover shows
//! (`PullRequestService.checks` and `.preview`).

use serde_json::{Map, Value, json};

use crate::activity::actor;
use crate::answers::About;
use crate::bitbucket::Bitbucket;
use crate::bitbucket::waited_for;
use crate::bitbucket_page::{read_pull, unavailable};
use crate::detail::{Observed, ref_key, trimmed};
use crate::github::{Context, GitHubError, GraphQlRequest};
use crate::list::{Listing, Repository};
use crate::summary::ReadFailure;

/// How long checks stand, counted from when they were read.
const CHECKS_TTL_MS: i64 = 15_000;
const PREVIEW_TTL_MS: i64 = 60_000;
const MERGED_PREVIEW_TTL_MS: i64 = 10 * 60_000;
/// What a preview shows of a detail that is already held.
const PREVIEW_FIELDS: [&str; 9] = [
    "projectId",
    "repository",
    "number",
    "title",
    "url",
    "author",
    "state",
    "isDraft",
    "createdAt",
];

fn failed(operation: &str) -> impl Fn(ReadFailure) -> Value {
    move |failure| {
        let mut wire = failure.wire();
        if wire["_tag"] == "PullRequestOperationError" {
            wire["operation"] = json!(operation);
        }
        wire
    }
}

fn wire_checks(observed: Observed, at: i64) -> Value {
    let mut checks = json!({
        "observedAt": at,
        "state": observed.state,
        "checks": observed.checks,
    });
    if let Some(approvals) = observed.approvals {
        checks["workflowApprovalsRequired"] = json!(approvals);
    }
    checks
}

impl Listing {
    /// Upstream's `pullRequests.checks`, or its error.
    pub async fn checks(&self, input: &Value) -> Result<Value, Value> {
        if let Some((pages, repository)) = self.on_azure(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            return self.azure_asked_checks(pages, &repository, number).await;
        }
        if let Some((pages, repository)) = self.on_origin(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            return waited_for(self.origin_asked_checks(pages, &repository, number)).await;
        }
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            let checks = self.gitlab_checks(glab, &repository, number).await;
            return checks.map_err(failed("checks"));
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            let key = ref_key("checks", &repository, number);
            if let Some(held) = self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS) {
                return Ok(held);
            }
            let at = self.clock.now_millis();
            let read = self.bitbucket_checks(api, &repository, number);
            let mut checks = waited_for(read).await?;
            checks["observedAt"] = json!(at);
            self.hold_about(key, About::of(&repository, number), checks.clone());
            return Ok(checks);
        }
        // Upstream's GitCafe provider reads no checks alone.
        if self.on_gitcafe(input).await.is_some() {
            return Ok(Value::Null);
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            let key = ref_key("checks", &repository, number);
            if let Some(held) = self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS) {
                return Ok(held);
            }
            let at = self.clock.now_millis();
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let mut checks = self.tanstack_checks(api, &repository, number).await?;
            checks["observedAt"] = json!(at);
            self.hold_read(key, about, mark, checks.clone());
            return Ok(checks);
        }
        let repository = self.addressed(input).await?;
        let number = input["number"].as_u64().unwrap_or_default();
        let key = ref_key("checks", &repository, number);
        if let Some(held) = self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS) {
            return Ok(held);
        }
        // A detail read under way answers this too.
        let flight = self.flight(ref_key("core", &repository, number));
        let _flight = flight.lock().await;
        if let Some(held) = self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS) {
            return Ok(held);
        }
        let at = self.clock.now_millis();
        let found = self.core(&repository, number, false).await;
        let found = found.map_err(failed("checks"))?;
        let observed = self.observed(&repository, number, &found, false).await;
        let checks = wire_checks(observed.map_err(failed("checks"))?, at);
        self.hold_about(key, About::of(&repository, number), checks.clone());
        Ok(checks)
    }

    /// The checks a detail read just saw answer the next question for them.
    pub(crate) fn seed_checks(&self, repository: &Repository, number: u64, detail: &Value) {
        let key = ref_key("checks", repository, number);
        if self.held(&key, CHECKS_TTL_MS, CHECKS_TTL_MS).is_some() {
            return;
        }
        let mut checks = Map::new();
        for field in ["observedAt", "state", "checks", "workflowApprovalsRequired"] {
            if let Some(value) = detail.get(field) {
                checks.insert(field.to_owned(), value.clone());
            }
        }
        self.hold_about(key, About::of(repository, number), Value::Object(checks));
    }

    /// Upstream's `pullRequests.preview`, or its error.
    pub async fn preview(&self, input: &Value) -> Result<Value, Value> {
        const OPERATION: &str = "getPullRequestPreview";
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            return self.bitbucket_preview(api, &repository, input).await;
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            return self.forgejo_preview(gt, &repository, input).await;
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            if let Some(held) = self.held_preview(&repository, number) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let preview = self.tanstack_preview(api, &repository, number).await?;
            let key = ref_key("preview", &repository, number);
            self.hold_read(key, about, mark, preview.clone());
            return Ok(preview);
        }
        if let Some((pages, repository)) = self.on_azure(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            return self.azure_preview(pages, &repository, number).await;
        }
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            return self.gitcafe_preview(api, &repository, input).await;
        }
        if let Some((pages, repository)) = self.on_origin(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            return self.origin_preview(pages, &repository, number).await;
        }
        let repository = self.addressed(input).await?;
        let number = input["number"].as_u64().unwrap_or_default();
        if let Some(held) = self.held_preview(&repository, number) {
            return Ok(held);
        }
        let key = ref_key("preview", &repository, number);
        let told = |error: GitHubError| failed("preview")(ReadFailure::from(error));
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Err(json!({
                "_tag": "PullRequestOperationError",
                "operation": "preview",
                "detail": "The repository name is not valid.",
            }));
        };
        let request = GraphQlRequest {
            query: include_str!("github/queries/preview.graphql").to_owned(),
            operation_name: "PullRequestPreview".to_owned(),
            variables: json!({ "owner": owner, "name": name, "number": number }),
            max_bytes: None,
            timeout: None,
        };
        let context = Context::new(&repository.host, OPERATION);
        let answer = self.github.graphql(&context, request).await.map_err(told)?;
        let data = answer.strict().map_err(told)?;
        let pr = &data["repository"]["pullRequest"];
        if pr.is_null() {
            return Err(told(GitHubError::NotFound {
                host: repository.host.clone(),
                operation: OPERATION.to_owned(),
                errors: Vec::new(),
                credential: None,
                account: None,
                repository_visible: false,
            }));
        }
        let state = match pr["state"].as_str() {
            _ if trimmed(&pr["mergedAt"]).is_some() => "merged",
            Some("MERGED") => "merged",
            Some("CLOSED") => "closed",
            _ => "open",
        };
        let preview = json!({
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": pr["number"],
            "title": pr["title"],
            "url": pr["url"],
            "author": actor(&pr["author"]),
            "state": state,
            "isDraft": pr["isDraft"],
            "createdAt": pr["createdAt"],
        });
        self.hold_about(key, About::of(&repository, number), preview.clone());
        Ok(preview)
    }

    /// A preview out of what is held: of the detail, else of an earlier one.
    pub(crate) fn held_preview(&self, repository: &Repository, number: u64) -> Option<Value> {
        let detail = ref_key("detail", repository, number);
        if let Some(held) = self.held(&detail, PREVIEW_TTL_MS, MERGED_PREVIEW_TTL_MS) {
            let fields = PREVIEW_FIELDS
                .into_iter()
                .filter_map(|field| Some((field.to_owned(), held.get(field)?.clone())));
            return Some(Value::Object(fields.collect()));
        }
        let key = ref_key("preview", repository, number);
        self.held(&key, PREVIEW_TTL_MS, MERGED_PREVIEW_TTL_MS)
    }

    async fn bitbucket_preview(
        &self,
        api: &Bitbucket,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        if let Some(held) = self.held_preview(repository, number) {
            return Ok(held);
        }
        let pull = read_pull(api, &repository.name, number).await;
        let pull = pull.map_err(|error| unavailable(&error, "preview"))?;
        let preview = json!({
            "projectId": repository.project_id,
            "repository": repository.name,
            "number": number,
            "title": pull.title,
            "url": pull.url,
            "author": pull.author,
            "state": pull.state,
            "isDraft": pull.is_draft,
            "createdAt": pull.created_at,
        });
        let key = ref_key("preview", repository, number);
        self.hold_about(key, About::of(repository, number), preview.clone());
        Ok(preview)
    }
}
