//! Jira Cloud's REST API (v3), signed with the account email and API token
//! saved in Settings and sent to the site saved beside them (`JiraApi.ts`).
//! Jira writes its refusals for people, so they pass through, scrubbed of the
//! token.

use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_contracts_rpc::IssueCommentAudience;
use talia_prims::Clock;
use talia_prims::js::{encode_uri_component, trim};
use url::Url;

use crate::http::{Http, HttpRequest, HttpResponse};
use crate::secrets::{Credential, Credentials, Token};
use crate::tracker::{Reason, TrackerError};

pub(super) const KIND: &str = "jira";
const TIMEOUT: Duration = Duration::from_secs(30);
const PAGE: usize = 100;
/// Pages read of a list that only feeds a picker; past it the list is reported
/// truncated.
const MAX_PAGES: usize = 5;

const ISSUE_FIELDS: [&str; 9] = [
    "summary",
    "status",
    "project",
    "reporter",
    "assignee",
    "labels",
    "created",
    "updated",
    "resolutiondate",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct User {
    pub account_id: String,
    pub display_name: Option<String>,
    pub email_address: Option<String>,
    pub account_type: Option<String>,
    pub avatar_urls: Option<IndexMap<String, String>>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Category {
    pub key: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    pub name: String,
    pub status_category: Option<Category>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Transition {
    pub id: String,
    pub name: String,
    pub to: Status,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Change {
    pub field: String,
    pub from_string: Option<String>,
    #[serde(rename = "toString")]
    pub to: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct History {
    pub id: String,
    pub author: Option<User>,
    pub created: String,
    pub items: Vec<Change>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Project {
    pub project_type_key: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Fields {
    pub summary: String,
    pub status: Status,
    pub project: Option<Project>,
    pub reporter: Option<User>,
    pub assignee: Option<User>,
    pub labels: Option<Vec<String>>,
    pub created: String,
    pub updated: String,
    pub resolutiondate: Option<String>,
    #[serde(default)]
    pub description: Value,
}

#[derive(Debug, Deserialize)]
pub(super) struct Changelog {
    pub histories: Vec<History>,
}

#[derive(Debug, Deserialize)]
pub(super) struct Issue {
    pub key: String,
    pub fields: Fields,
    pub transitions: Option<Vec<Transition>>,
    pub changelog: Option<Changelog>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Comment {
    pub id: String,
    pub author: Option<User>,
    #[serde(default)]
    pub body: Value,
    pub created: String,
    /// False on a Service Management internal note.
    pub jsd_public: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct CommentPage {
    pub comments: Vec<Comment>,
    pub total: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SearchPage {
    pub issues: Vec<Issue>,
    pub next_page_token: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct NamedProject {
    pub key: String,
    pub name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueTypes {
    issue_types: Vec<IssueType>,
}

#[derive(Deserialize)]
pub(super) struct IssueType {
    pub id: String,
    pub name: String,
    pub subtask: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Permission {
    have_permission: bool,
}

#[derive(Deserialize)]
struct Permissions {
    permissions: IndexMap<String, Permission>,
}

#[derive(Deserialize)]
struct Created {
    key: String,
}

#[derive(Deserialize)]
struct Page<T> {
    values: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ErrorBody {
    error_messages: Option<Vec<String>>,
    errors: Option<IndexMap<String, String>>,
    message: Option<String>,
}

fn unauthenticated(detail: &str) -> TrackerError {
    TrackerError {
        reason: Reason::Unauthenticated,
        detail: detail.to_owned(),
        retry_at: None,
    }
}

/// `acme`, `acme.atlassian.net` or any page of the site, as the origin
/// requests go to. Https only: the email and token ride on every request.
pub(super) fn site_url(site: &str) -> Option<Url> {
    let trimmed = trim(site);
    let bare = !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    let named = if bare {
        format!("{trimmed}.atlassian.net")
    } else {
        trimmed.to_owned()
    };
    let schemed = named.split_once("://").is_some_and(|(scheme, _)| {
        let mut chars = scheme.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    });
    let address = if schemed {
        named
    } else {
        format!("https://{named}")
    };
    let url = Url::parse(&address).ok()?;
    let dotted = url.host_str().is_some_and(|host| host.contains('.'));
    (url.scheme() == "https" && dotted).then_some(url)
}

/// What every tracker call of Jira needs.
pub(super) struct Jira {
    pub http: Arc<dyn Http>,
    pub credentials: Credentials,
    pub clock: Arc<dyn Clock>,
}

impl Jira {
    /// The account's saved site and key.
    pub(super) async fn stored(&self, account: Option<&str>) -> Result<Signed<'_>, TrackerError> {
        let credential = self
            .credentials
            .get(KIND, account)
            .await
            .map_err(|_| TrackerError::failed("The stored credential could not be read."))?
            .ok_or_else(|| unauthenticated("Jira is not connected on this server."))?;
        self.signed(credential)
    }

    pub(super) fn signed(&self, credential: Credential) -> Result<Signed<'_>, TrackerError> {
        let site = credential.fields.get("site").map_or("", String::as_str);
        let Some(url) = site_url(site) else {
            return Err(unauthenticated(
                "Enter the Jira site as yourteam.atlassian.net.",
            ));
        };
        let email = credential
            .fields
            .get("email")
            .map_or("", |email| trim(email));
        if email.is_empty() {
            return Err(unauthenticated("Enter the Jira account's email."));
        }
        let authorization = Token::new(credential.token.basic(email));
        Ok(Signed {
            jira: self,
            origin: url.origin().ascii_serialization(),
            authorization,
            credential,
        })
    }
}

/// The calls of one account.
pub(super) struct Signed<'a> {
    jira: &'a Jira,
    pub origin: String,
    authorization: Token,
    credential: Credential,
}

fn segment(text: &str) -> String {
    // A lone surrogate cannot be in a Rust string, so encoding cannot fail.
    encode_uri_component(text).unwrap_or_default()
}

fn query(path: &str, pairs: &[(&str, &str)]) -> String {
    if pairs.is_empty() {
        return path.to_owned();
    }
    let mut encoded = url::form_urlencoded::Serializer::new(String::new());
    encoded.extend_pairs(pairs);
    format!("{path}?{}", encoded.finish())
}

impl Signed<'_> {
    fn refusal(&self, response: &HttpResponse) -> TrackerError {
        let said = serde_json::from_slice::<ErrorBody>(&response.body)
            .ok()
            .and_then(|body| {
                let mut said = body.error_messages.unwrap_or_default();
                said.extend(body.errors.unwrap_or_default().into_values());
                said.extend(body.message);
                said.iter()
                    .map(|message| trim(message))
                    .find(|message| !message.is_empty())
                    .map(|message| self.credential.scrub(message))
            });
        let failed = |detail: String| TrackerError::failed(detail);
        match response.status {
            429 => {
                let seconds = response.header("retry-after").map(trim);
                let seconds = seconds
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|s| s.parse::<i64>().ok());
                TrackerError {
                    reason: Reason::RateLimited,
                    detail: "Jira's rate limit was reached.".to_owned(),
                    retry_at: seconds.map(|seconds| {
                        let wait = seconds.saturating_mul(1_000);
                        self.jira.clock.now_millis().saturating_add(wait)
                    }),
                }
            }
            401 => unauthenticated("Jira rejected the email or API token."),
            404 => TrackerError {
                reason: Reason::NotFound,
                detail: said.unwrap_or_else(|| "Jira has nothing at that address.".to_owned()),
                retry_at: None,
            },
            403 => failed(
                said.unwrap_or_else(|| "This Jira account is not allowed to do that.".to_owned()),
            ),
            status => failed(said.unwrap_or_else(|| format!("Jira returned HTTP {status}."))),
        }
    }

    async fn send(
        &self,
        method: &'static str,
        path: String,
        body: Option<Value>,
    ) -> Result<HttpResponse, TrackerError> {
        let request = HttpRequest {
            method,
            url: format!("{}{path}", self.origin),
            authorization: self.authorization.clone(),
            body,
            timeout: TIMEOUT,
            agent: None,
            follow: true,
        };
        let response = self
            .jira
            .http
            .send(request)
            .await
            .map_err(|_| TrackerError::failed("Jira could not be reached."))?;
        if !(200..300).contains(&response.status) {
            return Err(self.refusal(&response));
        }
        Ok(response)
    }

    async fn read<T: DeserializeOwned>(
        &self,
        method: &'static str,
        path: String,
        body: Option<Value>,
    ) -> Result<T, TrackerError> {
        let response = self.send(method, path, body).await?;
        serde_json::from_slice(&response.body)
            .map_err(|_| TrackerError::failed("Jira returned an unexpected body."))
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        pairs: &[(&str, &str)],
    ) -> Result<T, TrackerError> {
        self.read("GET", query(path, pairs), None).await
    }

    /// Reads `startAt` pages until Jira has no more or the cap is reached. A
    /// `filtered` endpoint drops entries after paging, so only an empty page
    /// ends it. `startAt` and `maxResults` go between `before` and `after`.
    async fn paged<R: DeserializeOwned, T>(
        &self,
        filtered: bool,
        path: &str,
        before: &[(&str, &str)],
        after: &[(&str, &str)],
        items: fn(R) -> Vec<T>,
    ) -> Result<(Vec<T>, bool), TrackerError> {
        let max = PAGE.to_string();
        let mut found = Vec::new();
        for page in 0..MAX_PAGES {
            let start = (page * PAGE).to_string();
            let mut pairs = before.to_vec();
            pairs.push(("startAt", &start));
            pairs.push(("maxResults", &max));
            pairs.extend_from_slice(after);
            let batch = items(self.get(path, &pairs).await?);
            let length = batch.len();
            found.extend(batch);
            let ended = if filtered { length == 0 } else { length < PAGE };
            if ended {
                return Ok((found, false));
            }
        }
        Ok((found, true))
    }

    pub(super) async fn myself(&self) -> Result<User, TrackerError> {
        self.get("/rest/api/3/myself", &[]).await
    }

    pub(super) async fn projects(&self) -> Result<Vec<NamedProject>, TrackerError> {
        let path = "/rest/api/3/project/search";
        let order = [("orderBy", "name")];
        let values = |page: Page<NamedProject>| page.values;
        Ok(self.paged(false, path, &[], &order, values).await?.0)
    }

    pub(super) async fn search(
        &self,
        jql: &str,
        limit: u64,
        token: Option<&str>,
    ) -> Result<SearchPage, TrackerError> {
        let mut body = json!({ "jql": jql, "maxResults": limit, "fields": ISSUE_FIELDS });
        if let Some(token) = token {
            body["nextPageToken"] = json!(token);
        }
        self.read("POST", "/rest/api/3/search/jql".to_owned(), Some(body))
            .await
    }

    pub(super) async fn issue(&self, key: &str) -> Result<Issue, TrackerError> {
        let mut fields = ISSUE_FIELDS.join(",");
        fields.push_str(",description");
        let path = format!("/rest/api/3/issue/{}", segment(key));
        let pairs = [
            ("fields", fields.as_str()),
            ("expand", "transitions,changelog"),
        ];
        self.get(&path, &pairs).await
    }

    /// Newest first, `start` counting from the newest.
    pub(super) async fn comments(
        &self,
        key: &str,
        start: usize,
        limit: usize,
    ) -> Result<CommentPage, TrackerError> {
        let path = format!("/rest/api/3/issue/{}/comment", segment(key));
        let (start, limit) = (start.to_string(), limit.to_string());
        let pairs = [
            ("startAt", start.as_str()),
            ("maxResults", limit.as_str()),
            ("orderBy", "-created"),
        ];
        self.get(&path, &pairs).await
    }

    /// Which of the named permissions the account holds on the issue.
    pub(super) async fn permissions(
        &self,
        key: &str,
        names: &[&str],
    ) -> Result<Vec<bool>, TrackerError> {
        let wanted = names.join(",");
        let pairs = [("issueKey", key), ("permissions", wanted.as_str())];
        let found: Permissions = self.get("/rest/api/3/mypermissions", &pairs).await?;
        let held = names.iter().map(|name| {
            let permission = found.permissions.get(*name);
            permission.is_some_and(|permission| permission.have_permission)
        });
        Ok(held.collect())
    }

    pub(super) async fn issue_types(&self, project: &str) -> Result<Vec<IssueType>, TrackerError> {
        let project = segment(project);
        let path = format!("/rest/api/3/issue/createmeta/{project}/issuetypes");
        let max = PAGE.to_string();
        let found: IssueTypes = self.get(&path, &[("maxResults", &max)]).await?;
        Ok(found.issue_types)
    }

    /// The key of the issue made.
    pub(super) async fn create(&self, fields: Value) -> Result<String, TrackerError> {
        let body = json!({ "fields": fields });
        let made: Created = self
            .read("POST", "/rest/api/3/issue".to_owned(), Some(body))
            .await?;
        Ok(made.key)
    }

    pub(super) async fn update(&self, key: &str, fields: Value) -> Result<(), TrackerError> {
        let path = format!("/rest/api/3/issue/{}", segment(key));
        let body = json!({ "fields": fields });
        self.send("PUT", path, Some(body)).await.map(drop)
    }

    pub(super) async fn transition(&self, key: &str, id: &str) -> Result<(), TrackerError> {
        let path = format!("/rest/api/3/issue/{}/transitions", segment(key));
        let body = json!({ "transition": { "id": id } });
        self.send("POST", path, Some(body)).await.map(drop)
    }

    /// On a Service Management issue the comment is an internal note unless
    /// the audience is the public.
    pub(super) async fn comment(
        &self,
        key: &str,
        document: Value,
        audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        #[derive(Deserialize)]
        struct Holder {
            fields: InProject,
        }
        #[derive(Deserialize)]
        struct InProject {
            project: Option<Project>,
        }
        let path = format!("/rest/api/3/issue/{}", segment(key));
        let found: Holder = self.get(&path, &[("fields", "project")]).await?;
        let project = found.fields.project;
        let kind = project.and_then(|project| project.project_type_key);
        let service_desk = kind.as_deref() == Some("service_desk");
        if !service_desk && audience == Some(IssueCommentAudience::Internal) {
            return Err(TrackerError::failed(format!(
                "{key} is not in a Service Management project, so it has no internal notes."
            )));
        }
        // A service desk comment is a reply the customer sees unless marked
        // internal.
        let body = if service_desk {
            let internal = audience != Some(IssueCommentAudience::Public);
            json!({
                "body": document,
                "properties": [{ "key": "sd.public.comment", "value": { "internal": internal } }],
            })
        } else {
            json!({ "body": document })
        };
        let response = self
            .send("POST", format!("{path}/comment"), Some(body))
            .await?;
        if response.status != 204 && serde_json::from_slice::<Value>(&response.body).is_err() {
            return Err(TrackerError::failed("Jira returned an unexpected body."));
        }
        Ok(())
    }

    /// The label names, and whether there may be more.
    pub(super) async fn labels(&self) -> Result<(Vec<String>, bool), TrackerError> {
        let values = |page: Page<String>| page.values;
        self.paged(false, "/rest/api/3/label", &[], &[], values)
            .await
    }

    /// Who the project can assign, narrowed by `filter`, and whether there may
    /// be more.
    pub(super) async fn assignable(
        &self,
        project: &str,
        filter: Option<(&str, &str)>,
    ) -> Result<(Vec<User>, bool), TrackerError> {
        let path = "/rest/api/3/user/assignable/search";
        let before = [("project", project)];
        let after: Vec<_> = filter.into_iter().collect();
        // Jira drops users the caller may not see after paging, so a short
        // page is not the last.
        self.paged(true, path, &before, &after, |users: Vec<User>| users)
            .await
    }

    pub(super) async fn find_users(&self, wanted: &str) -> Result<Vec<User>, TrackerError> {
        let pairs = [("query", wanted), ("maxResults", "20")];
        self.get("/rest/api/3/user/search", &pairs).await
    }
}
