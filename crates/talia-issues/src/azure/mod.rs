//! Azure DevOps work items as an issue tracker
//! (`AzureDevOpsIssueTracker.ts`), over `az`. Work items belong to a project,
//! so a scope is `organization/project` and every call names the
//! organization. A listing is a WIQL query, paged by the date and id of its
//! last row, as WIQL has no offset.

mod shape;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::{self, StreamExt, TryStreamExt};
use indexmap::IndexSet;
use regex::Regex;
use serde_json::{Map, Value, json};
use talia_contracts_rpc::{
    IssueCommentAudience, IssueInvolvement, IssueListSort, IssueListState, IssueReactionContent,
};
use talia_prims::Clock;
use talia_prims::js::{encode_uri_component, trim};
use tokio::sync::OnceCell;

use crate::cli::{Call, Failure, Tools};
use crate::tracker::{
    At, Capabilities, Changes, IssueDetail, IssueTracker, ListQuery, NewIssue, Page, Reason, Scope,
    TrackerError,
};
use shape::{Closed, Item, WorkItemType};

const API_VERSION: &str = "7.1";
const PAGE_SIZE: u64 = 100;
/// How long a project's finished states are kept: every `az` call costs
/// seconds, and they rarely change.
const CLOSED_STATES_MS: i64 = 10 * 60 * 1000;
/// Revisions are read a page per `az` process, oldest first.
const UPDATE_PAGES: u64 = 5;
/// Linked pull requests are read one `az` process each.
const LINKED_PULL_REQUESTS: usize = 10;
const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_OUTPUT: usize = 1_000_000;
/// Which type a new issue is filed as, in order of preference across the stock
/// processes.
const CREATE_TYPES: [&str; 5] = ["Issue", "Bug", "Task", "User Story", "Product Backlog Item"];
/// Leaves out the form layouts, which can outgrow the output's limit.
const TYPES_QUERY: &str = "{value: value[].{name: name, isDisabled: isDisabled || `false`, \
                           states: (states || `[]`)[].{name: name, category: category}}}";
const LIST_FIELDS: [&str; 11] = [
    "System.Id",
    "System.Title",
    "System.State",
    "System.CreatedDate",
    "System.ChangedDate",
    "System.CreatedBy",
    "System.AssignedTo",
    "System.CommentCount",
    "System.Tags",
    "System.TeamProject",
    "Microsoft.VSTS.Common.ClosedDate",
];

/// The tracker of the projects whose repository is on Azure DevOps.
#[must_use]
pub fn azure_issues(tools: Arc<dyn Tools>, clock: Arc<dyn Clock>) -> Arc<dyn IssueTracker> {
    Arc::new(Azure {
        tools,
        clock,
        closed: Mutex::default(),
        closing: Mutex::default(),
        typing: Mutex::default(),
    })
}

/// A checkout, the organization's address and the project's name.
type Key = (String, String, String);
/// The reads that are under way, so that those who ask together share one.
type Running<T> = Mutex<HashMap<Key, Weak<OnceCell<Result<Arc<T>, TrackerError>>>>>;

struct Azure {
    tools: Arc<dyn Tools>,
    clock: Arc<dyn Clock>,
    /// A project's finished states, and until when they are kept.
    closed: Mutex<HashMap<Key, (i64, Arc<Closed>)>>,
    closing: Running<Closed>,
    /// The work item types a detail reads; none is kept.
    typing: Running<Vec<WorkItemType>>,
}

/// The read of `key` under way, or a new one.
fn under_way<T>(running: &Running<T>, key: &Key) -> Arc<OnceCell<Result<Arc<T>, TrackerError>>> {
    let mut running = running.lock().unwrap_or_else(PoisonError::into_inner);
    let found = running.get(key).and_then(Weak::upgrade);
    if let Some(cell) = found.filter(|cell| !cell.initialized()) {
        return cell;
    }
    let cell = Arc::new(OnceCell::new());
    running.insert(key.clone(), Arc::downgrade(&cell));
    cell
}

/// The organization's address and the project a scope names.
#[derive(Clone)]
struct Project {
    organization: String,
    project: String,
}

fn scoped(host: &str, scope: &str) -> Result<Project, TrackerError> {
    let refused = || TrackerError::failed("An Azure DevOps scope is named `organization/project`.");
    let parts: Vec<&str> = scope
        .split('/')
        .map(trim)
        .filter(|part| !part.is_empty())
        .collect();
    // `az` replaces a value starting with `@` by that local file.
    if parts.iter().any(|part| part.starts_with('@')) {
        return Err(refused());
    }
    // A legacy organization is its hostname, so its scope may be the project
    // alone.
    if host.to_lowercase().ends_with(".visualstudio.com") {
        let project = match parts.as_slice() {
            [project] | [_, project] => project,
            _ => return Err(refused()),
        };
        return Ok(Project {
            organization: format!("https://{host}"),
            project: (*project).to_owned(),
        });
    }
    let [organization, project] = parts.as_slice() else {
        return Err(refused());
    };
    let organization = encode_uri_component(organization).map_err(|_| refused())?;
    Ok(Project {
        organization: format!("https://{host}/{organization}"),
        project: (*project).to_owned(),
    })
}

fn owned<const N: usize>(args: [&str; N]) -> Vec<String> {
    args.iter().map(|&arg| arg.to_owned()).collect()
}

/// A `wit` REST route, addressed by resource and route parameters.
fn invoke(
    at: &Project,
    resource: &str,
    route: &[String],
    query: &[String],
    method: Option<&str>,
    version: &str,
) -> Vec<String> {
    let mut args = owned([
        "devops",
        "invoke",
        "--detect",
        "false",
        "--organization",
        &at.organization,
        "--area",
        "wit",
        "--resource",
        resource,
        "--api-version",
        version,
        "--route-parameters",
    ]);
    args.push(format!("project={}", at.project));
    args.extend_from_slice(route);
    if !query.is_empty() {
        args.push("--query-parameters".to_owned());
        args.extend_from_slice(query);
    }
    if let Some(method) = method {
        args.extend(owned(["--http-method", method]));
    }
    args
}

fn show_item(at: &Project, number: u64) -> Vec<String> {
    owned([
        "boards",
        "work-item",
        "show",
        "--detect",
        "false",
        "--organization",
        &at.organization,
        "--id",
        &number.to_string(),
        "--expand",
        "relations",
    ])
}

/// Newest first, so the first page is the current discussion and a cursor
/// leads to older ones.
fn comments_page(at: &Project, number: u64, cursor: Option<&str>) -> Vec<String> {
    let mut query = vec![
        format!("$top={PAGE_SIZE}"),
        "order=desc".to_owned(),
        "$expand=reactions".to_owned(),
        "api-version=7.1-preview.4".to_owned(),
    ];
    query.extend(cursor.map(|cursor| format!("continuationToken={cursor}")));
    let route = [format!("workItemId={number}")];
    invoke(at, "comments", &route, &query, None, "7.1-preview")
}

/// `--option=value` for free text. `az` replaces a value starting with `@` by
/// that file's contents; `@-` reads it from stdin instead.
fn text_option(option: &str, value: &str) -> (String, Option<String>) {
    match value.starts_with('@') {
        true => (format!("{option}=@-"), Some(value.to_owned())),
        false => (format!("{option}={value}"), None),
    }
}

/// Azure keeps tags as one `; `-joined field and takes exactly one assignee.
fn field_args(
    labels: Option<&[String]>,
    assignees: Option<&[String]>,
) -> Result<Vec<String>, TrackerError> {
    if assignees.is_some_and(|assignees| assignees.len() > 1) {
        return Err(TrackerError::failed(
            "An Azure DevOps work item has one assignee at most.",
        ));
    }
    let tags = labels.map(|labels| ("System.Tags", labels.join("; ")));
    let assigned = assignees.map(|assignees| {
        let first = assignees.first().cloned().unwrap_or_default();
        ("System.AssignedTo", first)
    });
    let fields: Vec<_> = tags.into_iter().chain(assigned).collect();
    // `az` reads `field=@path` as that file, and a field has no stdin.
    if fields.iter().any(|(_, value)| value.starts_with('@')) {
        return Err(TrackerError::failed(
            "Azure DevOps takes no label or assignee that starts with `@`.",
        ));
    }
    Ok(fields
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect())
}

/// A list that names something.
fn given(list: &[String]) -> Option<&[String]> {
    (!list.is_empty()).then_some(list)
}

/// What a failed `az` said, without repeating any of it.
fn refused(failure: Failure) -> TrackerError {
    let (reason, detail) = match failure {
        Failure::Missing => (
            Reason::MissingTool,
            "Azure CLI (`az`) with the Azure DevOps extension is required but not available on \
             PATH.",
        ),
        Failure::Broken => (Reason::Failed, "Azure DevOps CLI command failed."),
        Failure::Exit { stderr } => {
            let said = stderr.to_lowercase();
            let any = |marks: &[&str]| marks.iter().any(|mark| said.contains(mark));
            if any(&[
                "az devops login",
                "please run 'az login'",
                "please run az login",
                "authentication failed",
                "not logged in",
                "no oauth token",
                "unauthorized",
            ]) {
                (
                    Reason::Unauthenticated,
                    "Azure DevOps CLI is not authenticated. Run `az devops login` and retry.",
                )
            } else if any(&[
                "tf400733",
                "api rate limit",
                "rate limit exceeded",
                "secondary rate limit",
                "too many requests",
                "http 429",
            ]) {
                (Reason::RateLimited, "Azure DevOps API rate limit exceeded.")
            } else if any(&["pull request"]) && any(&["not found", "does not exist"]) {
                (
                    Reason::NotFound,
                    "Pull request not found. Check the PR number or URL and try again.",
                )
            } else {
                (Reason::Failed, "Azure DevOps CLI command failed.")
            }
        }
    };
    TrackerError {
        reason,
        detail: detail.to_owned(),
        retry_at: None,
    }
}

fn unreadable(operation: &str) -> TrackerError {
    TrackerError::failed(format!(
        "Azure DevOps returned an unreadable {operation} response."
    ))
}

fn not_found() -> TrackerError {
    TrackerError {
        reason: Reason::NotFound,
        detail: "Azure DevOps could not find the requested work item.".into(),
        retry_at: None,
    }
}

/// The item of an answer, when it is this project's: `az` addresses a work
/// item by organization and id alone, so one of another project answers too.
fn placed(
    operation: &str,
    raw: &str,
    closed: &Closed,
    project: &str,
) -> Result<Item, TrackerError> {
    let item = shape::work_item(raw, closed).ok_or_else(|| unreadable(operation))?;
    let wanted = project.to_lowercase();
    item.filter(|item| item.project.as_deref().map(str::to_lowercase) == Some(wanted))
        .ok_or_else(not_found)
}

/// The date and id of the last row handed over, where the next page starts.
fn cursor_parts(cursor: &str) -> Option<(&str, &str)> {
    static CURSOR: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"^([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?Z)\|([1-9][0-9]{0,9})$")
            .ok()
    });
    let found = CURSOR.as_ref()?.captures(cursor)?;
    Some((found.get(1)?.as_str(), found.get(2)?.as_str()))
}

/// A WIQL string literal, where a quote is doubled.
fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

impl Azure {
    async fn az(
        &self,
        cwd: &str,
        mut args: Vec<String>,
        stdin: Option<String>,
    ) -> Result<String, TrackerError> {
        args.extend(owned(["--only-show-errors", "--output", "json"]));
        let call = Call {
            program: "az",
            args,
            cwd: cwd.to_owned(),
            env: Vec::new(),
            stdin,
            timeout: TIMEOUT,
            max_output: MAX_OUTPUT,
        };
        let output = self.tools.run(call).await.map_err(refused)?;
        if output.truncated {
            return Err(refused(Failure::Broken));
        }
        Ok(trim(&output.stdout).to_owned())
    }

    /// A request with a body, which `az devops invoke` only takes from a file.
    async fn send(
        &self,
        cwd: &str,
        mut args: Vec<String>,
        body: &Value,
    ) -> Result<String, TrackerError> {
        let unwritable = |_| TrackerError::failed("Could not write the Azure DevOps request body.");
        let file = tempfile::Builder::new()
            .prefix("talia-azure-issue-")
            .tempfile()
            .map_err(unwritable)?;
        let text = talia_json::stringify(body);
        tokio::fs::write(file.path(), text)
            .await
            .map_err(unwritable)?;
        let path = file.path().to_string_lossy().into_owned();
        args.extend(owned([
            "--in-file",
            &path,
            "--media-type",
            "application/json",
        ]));
        self.az(cwd, args, None).await
    }

    async fn types(
        &self,
        cwd: &str,
        at: &Project,
        operation: &str,
    ) -> Result<Vec<WorkItemType>, TrackerError> {
        let mut args = invoke(at, "workitemtypes", &[], &[], None, API_VERSION);
        args.extend(owned(["--query", TYPES_QUERY]));
        let raw = self.az(cwd, args, None).await?;
        let types: shape::Types = shape::decoded(&raw).ok_or_else(|| unreadable(operation))?;
        Ok(types.value)
    }

    /// The states a listing counts as finished; `refresh` reads them anew.
    async fn closed_states(
        &self,
        cwd: &str,
        at: &Project,
        refresh: bool,
    ) -> Result<Arc<Closed>, TrackerError> {
        let key = (cwd.to_owned(), at.organization.clone(), at.project.clone());
        if !refresh {
            let kept = self.closed.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((until, states)) = kept.get(&key)
                && self.clock.now_millis() < *until
            {
                return Ok(Arc::clone(states));
            }
        }
        let cell = under_way(&self.closing, &key);
        let read = cell.get_or_init(|| async {
            let types = self.types(cwd, at, "listIssues").await?;
            let states = Arc::new(shape::closed_names(&types));
            let until = self.clock.now_millis() + CLOSED_STATES_MS;
            let mut kept = self.closed.lock().unwrap_or_else(PoisonError::into_inner);
            kept.insert(key.clone(), (until, Arc::clone(&states)));
            Ok(states)
        });
        read.await.clone()
    }

    fn target(&self, at: At<'_>) -> Result<(Project, u64), TrackerError> {
        let project = scoped(at.host, at.scope)?;
        let number = shape::positive(at.key).ok_or_else(not_found)?;
        Ok((project, number))
    }

    async fn update_item(
        &self,
        cwd: &str,
        at: &Project,
        number: u64,
        more: Vec<String>,
        stdin: Option<String>,
    ) -> Result<(), TrackerError> {
        let mut args = owned([
            "boards",
            "work-item",
            "update",
            "--detect",
            "false",
            "--organization",
            &at.organization,
            "--id",
            &number.to_string(),
        ]);
        args.extend(more);
        self.az(cwd, args, stdin).await.map(drop)
    }

    /// The linked pull requests, one that this account cannot see left out.
    async fn linked(
        &self,
        cwd: &str,
        at: &Project,
        item: &Item,
    ) -> Result<Vec<Value>, TrackerError> {
        let numbers: IndexSet<u64> = item
            .relations
            .iter()
            .filter_map(shape::pull_request_number)
            .collect();
        let reads = numbers
            .into_iter()
            .take(LINKED_PULL_REQUESTS)
            .map(|number| {
                let args = owned([
                    "repos",
                    "pr",
                    "show",
                    "--detect",
                    "false",
                    "--organization",
                    &at.organization,
                    "--id",
                    &number.to_string(),
                ]);
                self.az(cwd, args, None)
            });
        let answers: Vec<_> = stream::iter(reads).buffered(2).collect().await;
        let mut links = Vec::new();
        for answer in answers {
            match answer {
                Ok(raw) => {
                    let link = shape::linked_pull_request(&raw);
                    links.extend(link.ok_or_else(|| unreadable("getIssue"))?);
                }
                Err(error) if error.reason == Reason::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(links)
    }
}

#[async_trait]
impl IssueTracker for Azure {
    fn kind(&self) -> &'static str {
        "azure-devops"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            create: true,
            edit: true,
            comment: true,
            labels: true,
            assignees: true,
            // On comments only; a work item itself takes none.
            reactions: true,
            templates: false,
            linked_pull_requests: true,
            events: true,
            search: true,
            internal_comments: false,
        }
    }

    /// WIQL has its own word for the viewer. Looking a name up needs a host a
    /// token of one organization cannot reach.
    async fn viewer(&self, _cwd: &str, _host: &str) -> Result<String, TrackerError> {
        Ok("@Me".to_owned())
    }

    async fn list(&self, asked: ListQuery<'_>) -> Result<Page, TrackerError> {
        let cursor = match asked.cursor {
            None => None,
            Some(cursor) => Some(cursor_parts(cursor).ok_or_else(|| {
                TrackerError::failed("The cursor was not one Azure DevOps handed out.")
            })?),
        };
        let limit = asked.limit.clamp(1, PAGE_SIZE);
        let text = asked.query.map(trim).unwrap_or_default();
        let created = matches!(asked.sort, IssueListSort::Created);
        let date = match created {
            true => "[System.CreatedDate]",
            false => "[System.ChangedDate]",
        };
        let cwd = asked.at.cwd;
        let at = scoped(asked.at.host, asked.at.scope)?;
        let refresh = asked.refresh && cursor.is_none();
        let closed = self.closed_states(cwd, &at, refresh).await?;

        let mut query = format!(
            "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = {}",
            quoted(&at.project)
        );
        let mut names: Vec<&String> = closed.iter().collect();
        // Upstream names them as the types did; the order says nothing.
        names.sort();
        let names: Vec<String> = names.into_iter().map(|name| quoted(name)).collect();
        let names = names.join(", ");
        match asked.state {
            IssueListState::Open => query += &format!(" AND [System.State] NOT IN ({names})"),
            IssueListState::Closed => query += &format!(" AND [System.State] IN ({names})"),
            IssueListState::All => {}
        }
        // There is no way to ask who was mentioned, so that narrows nothing.
        match asked.involvement {
            IssueInvolvement::Assigned => query += " AND [System.AssignedTo] = @Me",
            IssueInvolvement::Authored => query += " AND [System.CreatedBy] = @Me",
            IssueInvolvement::Mentioned | IssueInvolvement::All => {}
        }
        if !text.is_empty() {
            query += &format!(" AND [System.Title] CONTAINS {}", quoted(text));
        }
        for label in asked.labels {
            query += &format!(" AND [System.Tags] CONTAINS {}", quoted(label));
        }
        if let Some(assignee) = asked.assignee {
            query += &format!(" AND [System.AssignedTo] = {}", quoted(assignee));
        }
        if let Some((at_date, id)) = cursor {
            let at_date = quoted(at_date);
            query += &format!(
                " AND ({date} < {at_date} OR ({date} = {at_date} AND [System.Id] < {id}))"
            );
        }
        query += &format!(" ORDER BY {date} DESC, [System.Id] DESC");

        // One more than the page, which is how a next page reveals itself.
        let top = [
            "timePrecision=true".to_owned(),
            format!("$top={}", limit + 1),
        ];
        let args = invoke(&at, "wiql", &[], &top, Some("POST"), API_VERSION);
        let raw = self.send(cwd, args, &json!({ "query": query })).await?;
        let found: shape::Found = shape::decoded(&raw).ok_or_else(|| unreadable("listIssues"))?;
        let ids = found.work_items.unwrap_or_default();
        if ids.is_empty() {
            return Ok(Page {
                items: Vec::new(),
                next_cursor: None,
            });
        }
        let wanted: Vec<i64> = ids.iter().take(limit as usize).map(|row| row.id).collect();
        let args = invoke(&at, "workitemsbatch", &[], &[], Some("POST"), API_VERSION);
        let body = json!({ "ids": wanted, "fields": LIST_FIELDS });
        let raw = self.send(cwd, args, &body).await?;
        let mut items = shape::work_items(&raw, &closed).ok_or_else(|| unreadable("listIssues"))?;
        // The cursor is the last row WIQL sorted, so its order is restored.
        let position: HashMap<String, usize> = ids
            .iter()
            .enumerate()
            .map(|(index, row)| (row.id.to_string(), index))
            .collect();
        items.sort_by_key(|item| position.get(item.text("key")).copied().unwrap_or(0));
        let next_cursor = items
            .last()
            .filter(|_| ids.len() as u64 > limit)
            .map(|last| {
                let field = if created { "createdAt" } else { "updatedAt" };
                format!("{}|{}", last.text(field), last.text("key"))
            });
        Ok(Page {
            items: items.into_iter().map(|item| item.summary).collect(),
            next_cursor,
        })
    }

    async fn issue(&self, at: At<'_>) -> Result<IssueDetail, TrackerError> {
        let cwd = at.cwd;
        let (project, number) = self.target(at)?;
        let key = (
            cwd.to_owned(),
            project.organization.clone(),
            project.project.clone(),
        );
        let cell = under_way(&self.typing, &key);
        // Every `az` call costs seconds, so nothing that needs only the id
        // waits on another read.
        let types = || async {
            let read = cell.get_or_init(|| async {
                self.types(cwd, &project, "getIssue").await.map(Arc::new)
            });
            read.await.clone()
        };
        let closed = || async { types().await.map(|types| shape::closed_names(&types)) };
        let item = async {
            let raw = self.az(cwd, show_item(&project, number), None).await?;
            placed("getIssue", &raw, &closed().await?, &project.project)
        };
        let conversation = async {
            let args = comments_page(&project, number, None);
            let raw = self.az(cwd, args, None).await?;
            shape::comments(&raw).ok_or_else(|| unreadable("getIssue"))
        };
        let revisions = async {
            let mut events = Vec::new();
            for page in 0..UPDATE_PAGES {
                let mut query = vec![format!("$top={PAGE_SIZE}")];
                if page > 0 {
                    query.push(format!("$skip={}", page * PAGE_SIZE));
                }
                let route = [format!("id={number}")];
                let args = invoke(&project, "updates", &route, &query, None, API_VERSION);
                let raw = self.az(cwd, args, None).await?;
                let (found, count) =
                    shape::events(&raw, &closed().await?).ok_or_else(|| unreadable("getIssue"))?;
                events.extend(found);
                if (count as u64) < PAGE_SIZE {
                    break;
                }
            }
            Ok::<_, TrackerError>(events)
        };
        let (types, item, conversation, events) =
            tokio::join!(types(), item, conversation, revisions);
        let types = types?;
        let item = item?;
        let (mut comments, cursor) = conversation?;
        comments.reverse();
        let events = events?;
        let states = shape::states(&types, &item);
        let links = self.linked(cwd, &project, &item).await?;
        let mut summary = item.summary.clone();
        // Its type's own entry, so the category is the one that type gives
        // the name.
        let current = summary["state"]["name"].clone();
        if let Some(own) = states.iter().find(|state| state["name"] == current) {
            summary.insert("state".to_owned(), own.clone());
        }
        let permissions = json!({
            // Azure states no permission where `az boards` reaches.
            "setState": true,
            "comment": true,
            "edit": true,
            "labels": true,
            "assignees": true,
        });
        let rest: Map<String, Value> = shape::entries([
            ("viewerPermissions", permissions),
            ("states", json!(states)),
            ("viewer", Value::Null),
            ("body", json!(item.body)),
            ("comments", json!(comments)),
            ("commentsCursor", json!(cursor)),
            ("events", json!(events)),
            ("linkedPullRequests", json!(links)),
        ]);
        Ok(IssueDetail { summary, rest })
    }

    async fn comments(&self, at: At<'_>, cursor: &str) -> Result<Value, TrackerError> {
        let (project, number) = self.target(at)?;
        // `az` would read a `continuationToken=@path` as that file.
        if cursor.starts_with('@') {
            return Err(TrackerError::failed(
                "The cursor was not one Azure DevOps handed out.",
            ));
        }
        let args = comments_page(&project, number, Some(cursor));
        let raw = self.az(at.cwd, args, None).await?;
        let (mut comments, next) =
            shape::comments(&raw).ok_or_else(|| unreadable("getComments"))?;
        comments.reverse();
        Ok(json!({ "comments": comments, "nextCursor": next }))
    }

    async fn templates(&self, _at: Scope<'_>) -> Result<Value, TrackerError> {
        Err(TrackerError::failed("Azure DevOps has no issue templates."))
    }

    async fn candidates(&self, at: Scope<'_>, _query: Option<&str>) -> Result<Value, TrackerError> {
        let cwd = at.cwd;
        let project = scoped(at.host, at.scope)?;
        let read = |raw: &str| {
            shape::decoded::<Vec<shape::Team>>(raw).ok_or_else(|| unreadable("listCandidates"))
        };
        let tags = async {
            let args = invoke(&project, "tags", &[], &[], None, API_VERSION);
            let raw = self.az(cwd, args, None).await?;
            shape::labels(&raw).ok_or_else(|| unreadable("listCandidates"))
        };
        // Nothing in `az boards` lists who a work item may go to; the
        // project's teams are the nearest thing.
        let team = |more: &[&str]| {
            let mut args = owned([
                "devops",
                "team",
                more[0],
                "--detect",
                "false",
                "--organization",
                &project.organization,
                "--project",
                &project.project,
            ]);
            args.extend(more[1..].iter().map(|&arg| arg.to_owned()));
            args
        };
        let members = async {
            let raw = self.az(cwd, team(&["list", "--top", "10"]), None).await?;
            let teams = read(&raw)?;
            let top = PAGE_SIZE.to_string();
            let lists: Vec<Vec<String>> = teams
                .iter()
                .map(|one| team(&["list-member", "--team", &one.id, "--top", &top]))
                .collect();
            let reads = lists.into_iter().map(|args| async move {
                let raw = self.az(cwd, args, None).await?;
                shape::decoded::<Vec<shape::Member>>(&raw)
                    .ok_or_else(|| unreadable("listCandidates"))
            });
            let members: Vec<Vec<shape::Member>> =
                stream::iter(reads).buffered(3).try_collect().await?;
            Ok(members.into_iter().flatten().collect::<Vec<_>>())
        };
        let (labels, members) = tokio::try_join!(tags, members)?;
        // Teams are a sample, so somebody missing is not ineligible.
        Ok(json!({
            "labels": labels,
            "assignees": shape::assignees(&members),
            "truncated": true,
        }))
    }

    async fn create(&self, issue: NewIssue<'_>) -> Result<Value, TrackerError> {
        let cwd = issue.at.cwd;
        let (title, title_in) = text_option("--title", issue.title);
        let body = (!issue.body.is_empty()).then(|| text_option("--description", issue.body));
        // `az` has one stdin, so a second value read from it goes in a call of
        // its own.
        let follows = title_in.is_some() && body.as_ref().is_some_and(|(_, stdin)| stdin.is_some());
        let at = scoped(issue.at.host, issue.at.scope)?;
        let types = self.types(cwd, &at, "create").await?;
        let offered: Vec<&str> = types
            .iter()
            .filter(|one| !one.is_disabled)
            .map(|one| one.name.as_str())
            .collect();
        let kind = CREATE_TYPES
            .iter()
            .copied()
            .find(|name| offered.contains(name))
            .or_else(|| offered.first().copied())
            .ok_or_else(|| TrackerError::failed("The project offers no work item type to file."))?;
        let fields = field_args(given(issue.labels), given(issue.assignees))?;
        let closed = shape::closed_names(&types);
        let mut args = owned([
            "boards",
            "work-item",
            "create",
            "--detect",
            "false",
            "--organization",
            &at.organization,
            "--project",
            &at.project,
            "--type",
            kind,
        ]);
        args.push(title);
        let mut stdin = title_in;
        if let Some((arg, body_in)) = body.as_ref().filter(|_| !follows) {
            args.push(arg.clone());
            stdin = stdin.or_else(|| body_in.clone());
        }
        if !fields.is_empty() {
            args.push("--fields".to_owned());
            args.extend(fields);
        }
        let raw = self.az(cwd, args, stdin).await?;
        let item = shape::work_item(&raw, &closed)
            .flatten()
            .ok_or_else(|| unreadable("create"))?;
        if let Some((arg, body_in)) = body.filter(|_| follows) {
            let number = item.text("key").parse().map_err(|_| unreadable("create"))?;
            self.update_item(cwd, &at, number, vec![arg], body_in)
                .await?;
        }
        Ok(json!({
            "key": item.text("key"),
            "displayKey": item.text("displayKey"),
            "url": item.text("url"),
        }))
    }

    async fn comment(
        &self,
        at: At<'_>,
        body: &str,
        _audience: Option<IssueCommentAudience>,
    ) -> Result<(), TrackerError> {
        let (project, number) = self.target(at)?;
        let route = [format!("workItemId={number}")];
        let query = [
            "format=markdown".to_owned(),
            "api-version=7.1-preview.4".to_owned(),
        ];
        let args = invoke(
            &project,
            "comments",
            &route,
            &query,
            Some("POST"),
            "7.1-preview",
        );
        let sent = self.send(at.cwd, args, &json!({ "text": body })).await;
        sent.map(drop)
    }

    async fn update(&self, at: At<'_>, changes: Changes<'_>) -> Result<(), TrackerError> {
        let (project, number) = self.target(at)?;
        let fields = field_args(changes.labels, changes.assignees)?;
        // `az` names a work item by id alone, so the read proves the item is
        // the scope's own; it also names the field the item keeps its text in.
        let raw = self.az(at.cwd, show_item(&project, number), None).await?;
        let item = placed("update", &raw, &Closed::new(), &project.project)?;
        // Each text, and whether it goes among `--fields`.
        let mut texts = Vec::new();
        if let Some(title) = changes.title {
            texts.push((text_option("--title", title), false));
        }
        if let Some(body) = changes.body {
            texts.push(match item.body_field {
                "System.Description" => (text_option("--description", body), false),
                field => (text_option(field, body), true),
            });
        }
        // One stdin, so each value read from it needs its own call.
        let apart = texts
            .iter()
            .filter(|((_, stdin), _)| stdin.is_some())
            .count()
            > 1;
        let batches: Vec<Vec<_>> = match apart {
            true => texts.into_iter().map(|text| vec![text]).collect(),
            false => vec![texts],
        };
        for (index, batch) in batches.into_iter().enumerate() {
            // `az` keeps only the last `--fields`.
            let mut pairs = if index == 0 {
                fields.clone()
            } else {
                Vec::new()
            };
            let (mut args, mut stdin) = (Vec::new(), None);
            for ((arg, text_in), field) in batch {
                match field {
                    true => pairs.push(arg),
                    false => args.push(arg),
                }
                stdin = stdin.or(text_in);
            }
            if !pairs.is_empty() {
                args.push("--fields".to_owned());
                args.extend(pairs);
            }
            self.update_item(at.cwd, &project, number, args, stdin)
                .await?;
        }
        Ok(())
    }

    async fn set_state(&self, at: At<'_>, state: &str) -> Result<(), TrackerError> {
        let (project, number) = self.target(at)?;
        let raw = self.az(at.cwd, show_item(&project, number), None).await?;
        let item = placed("setState", &raw, &Closed::new(), &project.project)?;
        let types = self.types(at.cwd, &project, "setState").await?;
        let states = shape::states(&types, &item);
        if !states.iter().any(|one| one["name"] == state) {
            return Err(TrackerError::failed(format!(
                "This work item has no \"{state}\" state."
            )));
        }
        let args = owned(["--state", state]);
        self.update_item(at.cwd, &project, number, args, None).await
    }

    async fn react(
        &self,
        at: At<'_>,
        subject: Option<&str>,
        content: IssueReactionContent,
        reacted: bool,
    ) -> Result<(), TrackerError> {
        let (project, number) = self.target(at)?;
        let subject = subject
            .ok_or_else(|| TrackerError::failed("Azure DevOps reactions go on comments only."))?;
        if shape::positive(subject).is_none() {
            return Err(TrackerError::failed(
                "The comment id names no Azure DevOps comment.",
            ));
        }
        let content = serde_json::to_value(content).unwrap_or_default();
        let kind = content.as_str().and_then(shape::reaction_type);
        let kind =
            kind.ok_or_else(|| TrackerError::failed("Azure DevOps has no such reaction."))?;
        let route = [
            format!("workItemId={number}"),
            format!("commentId={subject}"),
            format!("reactionType={kind}"),
        ];
        let method = if reacted { "PUT" } else { "DELETE" };
        let args = invoke(
            &project,
            "commentsReactions",
            &route,
            &["api-version=7.1-preview.1".to_owned()],
            Some(method),
            "7.1-preview",
        );
        self.az(at.cwd, args, None).await.map(drop)
    }
}
