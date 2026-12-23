//! Linear's GraphQL API, signed with a personal API key as it is (`Bearer` is
//! for OAuth tokens, which this is not) (`LinearApi.ts`). The queries are the
//! ones upstream sends.

use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_prims::Clock;
use talia_prims::js::trim;

use crate::http::{Http, HttpRequest, HttpResponse};
use crate::secrets::{Credential, Credentials, Token};
use crate::tracker::{Reason, TrackerError};

pub(super) const KIND: &str = "linear";
pub(crate) const API_URL: &str = "https://api.linear.app/graphql";
/// Upstream sets none; this is how long Node waits for one.
const TIMEOUT: Duration = Duration::from_secs(300);

/// An operation as upstream's client sends it.
#[derive(Clone, Copy)]
struct Operation {
    name: &'static str,
    query: &'static str,
}

macro_rules! operation {
    ($name:literal, $file:literal) => {
        Operation {
            name: $name,
            query: include_str!(concat!("queries/", $file, ".graphql")),
        }
    };
}

const VIEWER: Operation = operation!("T3Viewer", "viewer");
const ISSUES: Operation = operation!("T3Issues", "issues");
const ISSUE: Operation = operation!("T3Issue", "issue");
const COMMENTS: Operation = operation!("T3Comments", "comments");
const TEAM: Operation = operation!("T3Team", "team");
const ISSUE_CREATE: Operation = operation!("T3IssueCreate", "issue_create");
const ISSUE_UPDATE: Operation = operation!("T3IssueUpdate", "issue_update");
const COMMENT_CREATE: Operation = operation!("T3CommentCreate", "comment_create");
const REACTION_CREATE: Operation = operation!("T3ReactionCreate", "reaction_create");
const REACTION_DELETE: Operation = operation!("T3ReactionDelete", "reaction_delete");
const ISSUE_REACTIONS: Operation = operation!("T3IssueReactions", "issue_reactions");
const COMMENT_REACTIONS: Operation = operation!("T3CommentReactions", "comment_reactions");

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct User {
    pub id: String,
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Bot {
    pub name: Option<String>,
    pub user_display_name: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct State {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub position: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Label {
    pub id: String,
    pub name: String,
    pub color: String,
    /// Asked for with a team's labels only.
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Nodes<T> {
    pub nodes: Vec<T>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PageInfo {
    pub has_next_page: bool,
    pub end_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Connection<T> {
    pub nodes: Vec<T>,
    pub page_info: PageInfo,
}

impl<T> Connection<T> {
    pub(super) fn next_cursor(&self) -> Option<String> {
        let info = &self.page_info;
        info.end_cursor.clone().filter(|_| info.has_next_page)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Issue {
    pub identifier: String,
    pub title: String,
    pub url: String,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub canceled_at: Option<String>,
    pub state: State,
    pub creator: Option<User>,
    pub bot_actor: Option<Bot>,
    pub assignee: Option<User>,
    pub labels: Nodes<Label>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Reaction {
    pub id: String,
    pub emoji: String,
    pub user: Option<User>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comment {
    pub id: String,
    pub body: String,
    pub created_at: String,
    pub url: String,
    pub user: Option<User>,
    pub bot_actor: Option<Bot>,
    pub reactions: Vec<Reaction>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Attachment {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub metadata: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct History {
    pub id: String,
    pub created_at: String,
    pub actor: Option<User>,
    pub bot_actor: Option<Bot>,
    pub from_state: Option<State>,
    pub to_state: Option<State>,
    pub from_assignee: Option<User>,
    pub to_assignee: Option<User>,
    pub added_labels: Option<Vec<Label>>,
    pub removed_labels: Option<Vec<Label>>,
    pub from_title: Option<String>,
    pub to_title: Option<String>,
}

/// The team of a detail: the key, and its workflow's states.
#[derive(Debug, Deserialize)]
pub(super) struct Workflow {
    pub key: String,
    pub states: Nodes<State>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Detail {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub url: String,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub canceled_at: Option<String>,
    pub state: State,
    pub team: Workflow,
    pub creator: Option<User>,
    pub bot_actor: Option<Bot>,
    pub assignee: Option<User>,
    /// Label edits replace the whole set, so the detail carries every label,
    /// not the first 50.
    pub all_labels: Nodes<Label>,
    pub description: Option<String>,
    pub comments: Connection<Comment>,
    pub reactions: Vec<Reaction>,
    pub attachments: Nodes<Attachment>,
    pub history: Nodes<History>,
}

#[derive(Debug, Deserialize)]
pub(super) struct NamedTeam {
    pub key: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Template {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub content: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    pub has_form_fields: bool,
    #[serde(default)]
    pub template_data: Value,
}

#[derive(Debug, Deserialize)]
pub(super) struct Team {
    pub id: String,
    pub key: String,
    pub states: Connection<State>,
    pub labels: Connection<Label>,
    pub members: Connection<User>,
    pub templates: Nodes<Template>,
}

/// A team and the labels of the workspace.
pub(super) struct TeamScope {
    pub team: Team,
    pub workspace_labels: Vec<Label>,
    /// Linear had more than one page of something; a missing label or member
    /// may still exist.
    pub truncated: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Organization {
    url_key: String,
}

#[derive(Deserialize)]
pub(super) struct Viewer {
    pub viewer: User,
    organization: Organization,
    pub teams: Nodes<NamedTeam>,
}

impl Viewer {
    /// The workspace's URL key, the first path segment of its issue links.
    pub(super) fn workspace(&self) -> &str {
        &self.organization.url_key
    }
}

#[derive(Deserialize)]
struct Applied {
    success: bool,
}

#[derive(Deserialize)]
pub(super) struct Made {
    pub identifier: String,
    pub url: String,
}

fn rejected() -> TrackerError {
    TrackerError {
        reason: Reason::Unauthenticated,
        detail: "Linear rejected the API key.".to_owned(),
        retry_at: None,
    }
}

fn unexpected() -> TrackerError {
    TrackerError::failed("Linear returned an unexpected body.")
}

/// What every tracker call of Linear needs.
pub(super) struct Linear {
    pub http: Arc<dyn Http>,
    pub credentials: Credentials,
    pub clock: Arc<dyn Clock>,
    pub url: String,
}

impl Linear {
    /// The calls of an account's saved key.
    pub(super) async fn stored(&self, account: Option<&str>) -> Result<Signed<'_>, TrackerError> {
        let credential = self
            .credentials
            .get(KIND, account)
            .await
            .map_err(|_| TrackerError::failed("The stored credential could not be read."))?
            .ok_or_else(|| TrackerError {
                reason: Reason::Unauthenticated,
                detail: "Linear is not connected on this server.".to_owned(),
                retry_at: None,
            })?;
        Ok(self.signed(credential))
    }

    pub(super) fn signed(&self, credential: Credential) -> Signed<'_> {
        Signed {
            linear: self,
            credential,
        }
    }
}

/// The calls of one key.
pub(super) struct Signed<'a> {
    linear: &'a Linear,
    credential: Credential,
}

impl Signed<'_> {
    fn refusal(&self, response: &HttpResponse, body: Option<&Value>) -> Option<TrackerError> {
        let errors = body
            .and_then(|body| body["errors"].as_array())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let coded = |code: &str| errors.iter().any(|e| e["extensions"]["code"] == code);
        if response.status == 429 || coded("RATELIMITED") {
            let reset = response
                .header("x-ratelimit-requests-reset")
                .or_else(|| response.header("x-ratelimit-complexity-reset"))
                .map(trim)
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<i64>().ok());
            let now = self.linear.clock.now_millis();
            return Some(TrackerError {
                reason: Reason::RateLimited,
                detail: "Linear's rate limit was reached.".to_owned(),
                retry_at: reset.filter(|reset| *reset > now),
            });
        }
        if matches!(response.status, 401 | 403) || coded("AUTHENTICATION_ERROR") {
            return Some(rejected());
        }
        if let Some(first) = errors.first() {
            let said = trim(first["message"].as_str().unwrap_or_default());
            return Some(TrackerError::failed(if said.is_empty() {
                "Linear refused the request.".to_owned()
            } else {
                self.credential.scrub(said)
            }));
        }
        if !(200..300).contains(&response.status) || body.is_none() {
            return Some(TrackerError::failed(format!(
                "Linear returned HTTP {} with an unexpected body.",
                response.status
            )));
        }
        None
    }

    /// The `data` of an operation's answer.
    async fn call<T: DeserializeOwned>(
        &self,
        operation: Operation,
        variables: Value,
    ) -> Result<T, TrackerError> {
        let request = HttpRequest {
            method: "POST",
            url: self.linear.url.clone(),
            authorization: Token::new(self.credential.token.expose()),
            body: Some(json!({
                "query": trim(operation.query),
                "operationName": operation.name,
                "variables": variables,
            })),
            timeout: TIMEOUT,
            agent: None,
            follow: true,
        };
        let response = self
            .linear
            .http
            .send(request)
            .await
            .map_err(|_| TrackerError::failed("Linear could not be reached."))?;
        let mut body = serde_json::from_slice::<Value>(&response.body).ok();
        if let Some(refusal) = self.refusal(&response, body.as_ref()) {
            return Err(refusal);
        }
        let data = body.as_mut().map(|body| body["data"].take());
        serde_json::from_value(data.unwrap_or_default()).map_err(|_| unexpected())
    }

    /// A write that answers only whether it was done.
    async fn apply(
        &self,
        operation: Operation,
        field: &str,
        variables: Value,
    ) -> Result<(), TrackerError> {
        let mut data: Value = self.call(operation, variables).await?;
        let applied: Applied =
            serde_json::from_value(data[field].take()).map_err(|_| unexpected())?;
        if applied.success {
            Ok(())
        } else {
            Err(TrackerError::failed("Linear did not apply the change."))
        }
    }

    /// Who the key is, and the teams it reaches.
    pub(super) async fn viewer(&self) -> Result<Viewer, TrackerError> {
        self.call(VIEWER, json!({})).await
    }

    pub(super) async fn issues(
        &self,
        filter: Value,
        first: u64,
        after: Option<&str>,
        order_by: &str,
    ) -> Result<Connection<Issue>, TrackerError> {
        #[derive(Deserialize)]
        struct Data {
            issues: Connection<Issue>,
        }
        let variables =
            json!({ "first": first, "after": after, "filter": filter, "orderBy": order_by });
        let data: Data = self.call(ISSUES, variables).await?;
        Ok(data.issues)
    }

    /// `None` when Linear has no issue by that identifier, or the key cannot
    /// see it.
    pub(super) async fn issue(
        &self,
        identifier: &str,
        comments: usize,
    ) -> Result<Option<Detail>, TrackerError> {
        #[derive(Deserialize)]
        struct Data {
            issue: Detail,
        }
        let variables = json!({ "id": identifier, "comments": comments });
        match self.call::<Data>(ISSUE, variables).await {
            Ok(data) => Ok(Some(data.issue)),
            // Linear answers an unknown identifier with an error and no data,
            // not with null.
            Err(error)
                if error.reason == Reason::Failed
                    && error.detail.to_lowercase().contains("not found") =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(super) async fn comments(
        &self,
        identifier: &str,
        first: usize,
        after: &str,
    ) -> Result<Connection<Comment>, TrackerError> {
        #[derive(Deserialize)]
        struct Data {
            issue: Option<InIssue>,
        }
        #[derive(Deserialize)]
        struct InIssue {
            comments: Connection<Comment>,
        }
        let variables = json!({ "id": identifier, "first": first, "after": after });
        let data: Data = self.call(COMMENTS, variables).await?;
        match data.issue {
            Some(issue) => Ok(issue.comments),
            None => Err(TrackerError {
                reason: Reason::NotFound,
                detail: "This issue no longer exists.".to_owned(),
                retry_at: None,
            }),
        }
    }

    pub(super) async fn team(&self, key: &str) -> Result<Option<TeamScope>, TrackerError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Data {
            teams: Nodes<Team>,
            issue_labels: Connection<Label>,
        }
        let data: Data = self.call(TEAM, json!({ "key": key })).await?;
        let labels = data.issue_labels;
        Ok(data.teams.nodes.into_iter().next().map(|team| TeamScope {
            truncated: team.states.page_info.has_next_page
                || team.labels.page_info.has_next_page
                || team.members.page_info.has_next_page
                || labels.page_info.has_next_page,
            workspace_labels: labels.nodes,
            team,
        }))
    }

    pub(super) async fn create_issue(&self, input: Value) -> Result<Made, TrackerError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Data {
            issue_create: Creation,
        }
        #[derive(Deserialize)]
        struct Creation {
            success: bool,
            issue: Option<Made>,
        }
        let data: Data = self.call(ISSUE_CREATE, json!({ "input": input })).await?;
        let made = data.issue_create;
        made.issue
            .filter(|_| made.success)
            .ok_or_else(|| TrackerError::failed("Linear did not create the issue."))
    }

    pub(super) async fn update_issue(
        &self,
        identifier: &str,
        input: Value,
    ) -> Result<(), TrackerError> {
        let variables = json!({ "id": identifier, "input": input });
        self.apply(ISSUE_UPDATE, "issueUpdate", variables).await
    }

    pub(super) async fn create_comment(&self, input: Value) -> Result<(), TrackerError> {
        let variables = json!({ "input": input });
        self.apply(COMMENT_CREATE, "commentCreate", variables).await
    }

    pub(super) async fn create_reaction(&self, input: Value) -> Result<(), TrackerError> {
        let variables = json!({ "input": input });
        self.apply(REACTION_CREATE, "reactionCreate", variables)
            .await
    }

    pub(super) async fn delete_reaction(&self, id: &str) -> Result<(), TrackerError> {
        let variables = json!({ "id": id });
        self.apply(REACTION_DELETE, "reactionDelete", variables)
            .await
    }

    /// The reactions of an issue, with its own id.
    pub(super) async fn issue_reactions(&self, id: &str) -> Result<Vec<Reaction>, TrackerError> {
        #[derive(Deserialize)]
        struct Data {
            issue: Reacted,
        }
        #[derive(Deserialize)]
        struct Reacted {
            reactions: Vec<Reaction>,
        }
        let data: Data = self.call(ISSUE_REACTIONS, json!({ "id": id })).await?;
        Ok(data.issue.reactions)
    }

    /// The reactions of a comment, and the issue it is on.
    pub(super) async fn comment_reactions(
        &self,
        id: &str,
    ) -> Result<(Option<String>, Vec<Reaction>), TrackerError> {
        #[derive(Deserialize)]
        struct Data {
            comment: Reacted,
        }
        #[derive(Deserialize)]
        struct Reacted {
            issue: Option<Id>,
            reactions: Vec<Reaction>,
        }
        #[derive(Deserialize)]
        struct Id {
            id: String,
        }
        let data: Data = self.call(COMMENT_REACTIONS, json!({ "id": id })).await?;
        let comment = data.comment;
        Ok((comment.issue.map(|issue| issue.id), comment.reactions))
    }
}
