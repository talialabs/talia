//! `GitCafe`'s issues over its REST API, read-only
//! (`GitCafeIssueTracker.ts`). It pages by an opaque `after`, cannot tell who
//! an issue mentions and narrows by any of several labels, so labels and
//! assignees are matched on the rows.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListSort, IssueReactionContent,
};
use talia_prims::js::{to_upper_case, trim};
use talia_pull_requests::Api;
use url::{Url, form_urlencoded};

use super::Forge;
use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};

const PAGE_SIZE: u64 = 100;
const MAX_COMMENT_PAGES: usize = 30;
const MAX_LABEL_PAGES: usize = 10;

pub(super) struct GitCafe(pub Arc<Api>);

/// `TrimmedNonEmptyString`.
fn filled<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let text = String::deserialize(deserializer)?;
    let text = trim(&text);
    if text.is_empty() {
        return Err(serde::de::Error::custom("is blank"));
    }
    Ok(text.to_owned())
}

/// A field that must be there and may be `null`.
fn nullable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(deserializer)
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Actor {
    #[serde(rename_all = "camelCase")]
    Local {
        #[serde(rename = "actorId")]
        _actor_id: String,
        #[serde(deserialize_with = "filled")]
        handle: String,
        #[serde(deserialize_with = "nullable")]
        display_name: Option<String>,
        #[serde(deserialize_with = "nullable")]
        avatar_url: Option<String>,
        bot: Option<bool>,
    },
    #[serde(rename_all = "camelCase")]
    Github {
        #[serde(rename = "actorId")]
        _actor_id: String,
        #[serde(deserialize_with = "filled")]
        login: String,
        #[serde(deserialize_with = "nullable")]
        avatar_url: Option<String>,
        account_type: Option<String>,
    },
    Unavailable {
        #[serde(rename = "actorId")]
        _actor_id: String,
    },
}

impl Actor {
    fn shown(&self, host: &str) -> Option<Value> {
        let (login, name, avatar, bot) = match self {
            Self::Local {
                handle,
                display_name,
                avatar_url,
                bot,
                ..
            } => (
                handle,
                display_name.as_deref(),
                avatar_url,
                *bot == Some(true),
            ),
            Self::Github {
                login,
                avatar_url,
                account_type,
                ..
            } => (
                login,
                None,
                avatar_url,
                account_type.as_deref() == Some("bot"),
            ),
            Self::Unavailable { .. } => return None,
        };
        // Its own avatars come as paths, read against the host.
        let base = Url::parse(&format!("https://{host}")).ok();
        let avatar = avatar.as_deref().and_then(|avatar| {
            let url = base.as_ref()?.join(avatar).ok()?;
            Some(url.to_string())
        });
        Some(match bot {
            true => json!({ "isBot": true, "login": login, "name": name, "avatarUrl": avatar }),
            false => json!({ "login": login, "name": name, "avatarUrl": avatar }),
        })
    }
}

#[derive(Deserialize)]
struct Label {
    #[serde(deserialize_with = "filled")]
    name: String,
    #[serde(deserialize_with = "nullable")]
    color: Option<String>,
}

#[derive(Deserialize)]
struct Assignee {
    actor: Actor,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issue {
    number: u64,
    #[serde(deserialize_with = "filled")]
    title: String,
    #[serde(deserialize_with = "nullable")]
    description: Option<String>,
    #[serde(deserialize_with = "filled")]
    state_type: String,
    author: Actor,
    created_at: String,
    updated_at: String,
    #[serde(deserialize_with = "nullable")]
    closed_at: Option<String>,
    labels: Vec<Label>,
    assignees: Vec<Assignee>,
}

#[derive(Deserialize)]
struct Paged<T> {
    items: Vec<T>,
    #[serde(deserialize_with = "nullable")]
    next: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    #[serde(deserialize_with = "filled")]
    id: String,
    author: Actor,
    body: String,
    created_at: String,
}

#[derive(Deserialize)]
struct LabelId {
    #[serde(deserialize_with = "filled")]
    id: String,
    #[serde(deserialize_with = "filled")]
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Principal {
    #[serde(deserialize_with = "filled")]
    actor_id: String,
    #[serde(deserialize_with = "filled")]
    handle: String,
}

/// `owner/name` as `GitCafe` takes it in a path.
fn repository(scope: &str) -> bool {
    let segment = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    };
    !scope.ends_with(".git")
        && scope
            .split_once('/')
            .is_some_and(|(owner, name)| segment(owner) && segment(name))
}

fn same_name(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// `key` is the number it is listed or was asked for by.
fn summary(issue: &Issue, key: &str, at: Scope<'_>) -> Map<String, Value> {
    let mut letters = issue.state_type.chars();
    let first = letters.next().map(|c| to_upper_case(&c.to_string()));
    let name = format!("{}{}", first.unwrap_or_default(), letters.as_str());
    let state = match &issue.closed_at {
        None => json!({ "category": "open", "name": name }),
        Some(_) => json!({
            "category": "closed",
            "name": name,
            "closeReason": match issue.state_type.as_str() {
                "canceled" => "canceled",
                _ => "completed",
            },
        }),
    };
    let assignees: Vec<Value> = issue
        .assignees
        .iter()
        .filter_map(|assignee| assignee.actor.shown(at.host))
        .collect();
    let labels: Vec<Value> = issue
        .labels
        .iter()
        .map(|label| json!({ "name": label.name, "color": label.color }))
        .collect();
    super::entries([
        ("key", json!(key)),
        ("displayKey", json!(format!("#{key}"))),
        ("title", json!(issue.title)),
        (
            "url",
            json!(format!("https://{}/{}/issues/{key}", at.host, at.scope)),
        ),
        ("author", json!(issue.author.shown(at.host))),
        ("state", state),
        ("createdAt", json!(issue.created_at)),
        ("updatedAt", json!(issue.updated_at)),
        ("closedAt", json!(issue.closed_at)),
        ("assignees", json!(assignees)),
        ("labels", json!(labels)),
        // Listings carry no comment count.
        ("commentCount", json!(0)),
    ])
}

fn query_string(params: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish()
}

impl GitCafe {
    /// Reads below `/api`. The token goes to this host, so only its own hosts
    /// and repository paths are read.
    async fn read<T: DeserializeOwned>(
        &self,
        host: &str,
        scope: Option<&str>,
        path: &str,
    ) -> Result<T, TrackerError> {
        if Forge::GitCafe.host(host).is_none() || scope.is_some_and(|scope| !repository(scope)) {
            return Err(TrackerError::failed("This is not a GitCafe repository."));
        }
        let text = self
            .0
            .request(Forge::GitCafe, host, "GET", path, None)
            .await?;
        serde_json::from_str(&text)
            .map_err(|_| TrackerError::failed("GitCafe returned an unreadable response."))
    }

    async fn principal(&self, host: &str, scope: Option<&str>) -> Result<Principal, TrackerError> {
        self.read(host, scope, "/auth/principal").await
    }

    /// One page of a listing of the repository, `after` the one before it.
    async fn page<T: DeserializeOwned>(
        &self,
        at: Scope<'_>,
        path: &str,
        after: Option<&str>,
    ) -> Result<Paged<T>, TrackerError> {
        let limit = PAGE_SIZE.to_string();
        let mut params = vec![("limit", limit.as_str())];
        if let Some(after) = after {
            params.push(("after", after));
        }
        let path = format!("{path}?{}", query_string(&params));
        self.read(at.host, Some(at.scope), &path).await
    }

    async fn all_comments(&self, at: At<'_>) -> Result<Vec<Value>, TrackerError> {
        let scope = Scope {
            cwd: at.cwd,
            host: at.host,
            scope: at.scope,
        };
        let path = format!("/repos/{}/issues/{}/comments/", at.scope, at.key);
        let mut comments = Vec::new();
        let mut after = None;
        for _ in 0..MAX_COMMENT_PAGES {
            let found: Paged<Comment> = self.page(scope, &path, after.as_deref()).await?;
            comments.extend(found.items.iter().map(|comment| {
                json!({
                    "id": comment.id,
                    "author": comment.author.shown(at.host),
                    "body": comment.body,
                    "createdAt": comment.created_at,
                    "url": null,
                })
            }));
            let Some(next) = found.next else {
                return Ok(comments);
            };
            after = Some(next);
        }
        Err(TrackerError::failed(
            "This issue has too many comments to show here.",
        ))
    }

    /// The id of the first wanted label, to narrow the query by, or `None` when
    /// the repository lacks one of them. Any of several ids matches, so one is
    /// enough.
    async fn label_to_narrow_by(
        &self,
        at: Scope<'_>,
        names: &[String],
    ) -> Result<Option<String>, TrackerError> {
        let path = format!("/repos/{}/labels", at.scope);
        let mut ids: HashMap<String, String> = HashMap::new();
        let mut after = None;
        for _ in 0..MAX_LABEL_PAGES {
            let found: Paged<LabelId> = self.page(at, &path, after.as_deref()).await?;
            for label in found.items {
                if let Some(name) = names.iter().find(|name| same_name(name, &label.name)) {
                    ids.insert(name.to_lowercase(), label.id);
                }
            }
            if names
                .iter()
                .all(|name| ids.contains_key(&name.to_lowercase()))
            {
                return Ok(names
                    .first()
                    .and_then(|name| ids.remove(&name.to_lowercase())));
            }
            let Some(next) = found.next else {
                return Ok(None);
            };
            after = Some(next);
        }
        Err(TrackerError::failed("This repository has too many labels."))
    }
}

fn read_only() -> TrackerError {
    TrackerError::failed("GitCafe issues are read here, not changed.")
}

#[async_trait]
impl IssueTracker for GitCafe {
    fn kind(&self) -> &'static str {
        "gitcafe"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            search: true,
            ..Capabilities::default()
        }
    }

    fn read_only(&self) -> bool {
        true
    }

    async fn viewer(&self, _cwd: &str, host: &str) -> Result<String, TrackerError> {
        Ok(self.principal(host, None).await?.handle)
    }

    async fn list(&self, asked: ListQuery<'_>) -> Result<Page, TrackerError> {
        // It cannot tell who an issue mentions.
        if asked.involvement == IssueInvolvement::Mentioned {
            return Ok(Page {
                items: Vec::new(),
                next_cursor: None,
            });
        }
        let limit = asked.limit.clamp(1, PAGE_SIZE).to_string();
        let sort = match asked.sort {
            IssueListSort::Created => "created",
            IssueListSort::Updated => "updated",
        };
        let mut params = vec![
            ("limit", limit.as_str()),
            ("sort", sort),
            ("direction", "desc"),
        ];
        let state = asked.state.as_str();
        if state != "all" {
            params.push(("statuses", state));
        }
        let text = asked.query.map(trim).unwrap_or_default();
        if !text.is_empty() {
            params.push(("q", text));
        }
        let viewer;
        if asked.involvement != IssueInvolvement::All {
            viewer = self.principal(asked.at.host, Some(asked.at.scope)).await?;
            let by = match asked.involvement {
                IssueInvolvement::Authored => "author",
                _ => "assignee",
            };
            params.push((by, &viewer.actor_id));
        }
        let labels = asked.labels;
        let narrow;
        if !labels.is_empty() {
            // Without the label list, the rows below still apply every label.
            match self.label_to_narrow_by(asked.at, labels).await {
                Ok(None) => {
                    return Ok(Page {
                        items: Vec::new(),
                        next_cursor: None,
                    });
                }
                Ok(Some(id)) => {
                    narrow = id;
                    params.push(("labels", &narrow));
                }
                Err(_) => {}
            }
        }
        if let Some(cursor) = asked.cursor {
            params.push(("after", cursor));
        }
        let path = format!(
            "/repos/{}/issues/?{}",
            asked.at.scope,
            query_string(&params)
        );
        let page: Paged<Issue> = self
            .read(asked.at.host, Some(asked.at.scope), &path)
            .await?;
        let matches = |issue: &&Issue| {
            let carried = |name: &String| {
                let mut carried = issue.labels.iter();
                carried.any(|label| same_name(&label.name, name))
            };
            let assigned = |wanted: &str| {
                let mut actors = issue.assignees.iter();
                actors.any(|assignee| {
                    assignee.actor.shown(asked.at.host).is_some_and(|actor| {
                        same_name(actor["login"].as_str().unwrap_or_default(), wanted)
                    })
                })
            };
            labels.iter().all(carried) && asked.assignee.is_none_or(assigned)
        };
        Ok(Page {
            items: page
                .items
                .iter()
                .filter(matches)
                .map(|issue| summary(issue, &issue.number.to_string(), asked.at))
                .collect(),
            next_cursor: page.next.filter(|next| Some(next.as_str()) != asked.cursor),
        })
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let key = at.key;
        if !(1..=10).contains(&key.len())
            || key.starts_with('0')
            || !key.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(TrackerError {
                reason: Reason::NotFound,
                detail: "GitCafe could not find the issue.".into(),
                retry_at: None,
            });
        }
        let path = format!("/repos/{}/issues/{key}", at.scope);
        // A token that may read issues but not comments still shows the issue.
        let (issue, comments) = tokio::join!(
            self.read::<Issue>(at.host, Some(at.scope), &path),
            self.all_comments(at),
        );
        let issue = issue?;
        // A moved issue is answered under the address that was asked: its new
        // number would name another issue of this repository.
        let mut summary = summary(
            &issue,
            key,
            Scope {
                cwd: at.cwd,
                host: at.host,
                scope: at.scope,
            },
        );
        let unavailable = comments.is_err();
        let comments = comments.unwrap_or_default();
        summary.insert("commentCount".into(), json!(comments.len()));
        // In the order upstream's schema writes them.
        let mut rest = super::entries([
            (
                "viewerPermissions",
                json!({
                    "setState": false,
                    "comment": false,
                    "edit": false,
                    "labels": false,
                    "assignees": false,
                }),
            ),
            ("states", json!([])),
            ("viewer", Value::Null),
            ("body", json!(issue.description.unwrap_or_default())),
            ("comments", json!(comments)),
            ("commentsCursor", Value::Null),
        ]);
        if unavailable {
            rest.insert("commentsUnavailable".into(), json!(true));
        }
        rest.insert("events".into(), json!([]));
        rest.insert("linkedPullRequests".into(), json!([]));
        Ok(IssueDetail { summary, rest })
    }

    async fn comments(&self, _at: At<'_>, _cursor: &str) -> Result<Value, TrackerError> {
        // The detail reads every comment, so it hands out no cursor.
        Err(TrackerError::failed(
            "GitCafe issues show every comment at once.",
        ))
    }

    async fn templates(&self, _at: Scope<'_>) -> Result<Value, TrackerError> {
        Err(read_only())
    }

    async fn candidates(
        &self,
        _at: Scope<'_>,
        _query: Option<&str>,
    ) -> Result<Value, TrackerError> {
        Err(read_only())
    }

    async fn create(&self, _issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        Err(read_only())
    }

    async fn comment(
        &self,
        _at: At<'_>,
        _body: &str,
        _audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        Err(read_only())
    }

    async fn update(&self, _at: At<'_>, _changes: Changes<'_>) -> Result<(), TrackerError> {
        Err(read_only())
    }

    async fn set_state(&self, _at: At<'_>, _state: &str) -> Result<(), TrackerError> {
        Err(read_only())
    }

    async fn react(
        &self,
        _at: At<'_>,
        _subject: Option<&str>,
        _content: IssueReactionContent,
        _reacted: bool,
    ) -> Result<(), TrackerError> {
        Err(read_only())
    }
}
