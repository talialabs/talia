//! `list_issues`, `read_issue`, `create_issue`, `comment_on_issue`,
//! `set_issue_state`, `link_issue`, `unlink_issue` and `list_thread_issues`
//! (`toolkits/issues/handlers.ts`). The trackers are read through
//! `talia_kernel::IssueActions`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_contracts::ThreadIssueLink;
use talia_kernel::IssueActions;
use talia_model::{Thread, ThreadId};
use talia_prims::js::trim;
use talia_provider::McpCapability;

use super::access::{Calling, Services, id_argument};
use super::output;
use super::pull_requests::{failure, plain};
use super::routed::{Check, add_routed_with};
use crate::caller::Caller;
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

#[derive(Clone, Copy)]
enum Which {
    List,
    Read,
    Create,
    Comment,
    SetState,
    Link,
    Unlink,
    ListThread,
}

struct IssueTool {
    services: Arc<Services>,
    actions: Want<dyn IssueActions>,
    which: Which,
    name: &'static str,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let actions = app.wants::<dyn IssueActions>();
    for (name, which) in [
        ("list_issues", Which::List),
        ("read_issue", Which::Read),
        ("create_issue", Which::Create),
        ("comment_on_issue", Which::Comment),
        ("set_issue_state", Which::SetState),
        ("link_issue", Which::Link),
        ("unlink_issue", Which::Unlink),
        ("list_thread_issues", Which::ListThread),
    ] {
        let check = match which {
            Which::List | Which::Read | Which::ListThread => Check::Reads,
            _ => Check::Writes,
        };
        let tool = IssueTool {
            services: Arc::clone(services),
            actions: actions.clone(),
            which,
            name,
        };
        add_routed_with(app, services, name, check, plain, tool);
    }
}

/// An issue as the tools name it.
struct Target {
    project_id: String,
    tracker: String,
    host: String,
    scope: String,
    key: String,
    url: Option<String>,
    writable: bool,
    /// Present when resolving the URL already read the issue.
    issue: Option<Value>,
}

impl Target {
    fn read(found: &Value) -> Self {
        let text = |key: &str| found[key].as_str().unwrap_or_default().to_owned();
        Self {
            project_id: text("projectId"),
            tracker: text("tracker"),
            host: text("host"),
            scope: text("scope"),
            key: text("key"),
            url: None,
            writable: found["writable"] != false,
            issue: found.get("issue").cloned(),
        }
    }

    fn reference(&self) -> Value {
        json!({
            "projectId": self.project_id,
            "tracker": self.tracker,
            "host": self.host,
            "scope": self.scope,
            "key": self.key,
        })
    }

    /// Without a URL when the issue was named by key and never read.
    fn identity(&self) -> Value {
        let mut identity = self.reference();
        if let Some(url) = &self.url {
            identity["url"] = url.as_str().into();
        }
        identity
    }

    /// Whether a link names this issue (`threadIssueKeysEqual`).
    fn is(&self, link: &ThreadIssueLink) -> bool {
        let folded = |text: &str| trim(text).to_lowercase();
        link.tracker.as_str() == self.tracker
            && folded(link.host.as_str()) == folded(&self.host)
            && folded(link.scope.as_str()) == folded(&self.scope)
            && folded(link.key.as_str()) == folded(&self.key)
    }
}

/// A tracker's error as the agent reads it.
fn tracker_error(error: &Value) -> ToolError {
    let tag = error["_tag"].as_str().unwrap_or("IssueOperationError");
    let message = match tag {
        "IssueUnavailableError" => match error["reason"].as_str() {
            Some("tool-missing") => {
                "The tool this tracker is read through is not installed or set up.".to_owned()
            }
            Some("unauthenticated") => "This tracker has no working credentials.".to_owned(),
            _ => "Issues cannot be browsed for this project yet.".to_owned(),
        },
        _ => format!(
            "Issue operation {} failed: {}",
            error["operation"].as_str().unwrap_or_default(),
            error["detail"].as_str().unwrap_or_default()
        ),
    };
    failure(tag, &message)
}

fn names<'a>(list: &'a Value, key: &'a str) -> Vec<&'a Value> {
    list.as_array()
        .into_iter()
        .flatten()
        .map(|item| &item[key])
        .collect()
}

fn link_failed() -> ToolError {
    failure("IssueLinkFailedError", "Could not change the issue link.")
}

fn shown(links: &[ThreadIssueLink]) -> Value {
    let issues: Vec<Value> = links
        .iter()
        .map(|link| {
            json!({
                "projectId": link.project_id,
                "tracker": link.tracker,
                "host": link.host,
                "scope": link.scope,
                "key": link.key,
                "url": link.url,
                "source": link.source,
                "displayKey": link.display_key,
                "title": link.title,
            })
        })
        .collect();
    json!({ "issues": issues })
}

fn links(thread: &Thread) -> Vec<ThreadIssueLink> {
    thread.issues.clone().flatten().unwrap_or_default()
}

impl IssueTool {
    async fn ask(&self, method: &str, input: Value) -> Result<Value, Value> {
        match self.actions.get() {
            Some(actions) => actions.issues(method, input).await,
            None => Err(json!({ "_tag": "IssueUnavailableError" })),
        }
    }

    async fn tracker(&self, method: &str, input: Value) -> Result<Value, ToolError> {
        let asked = self.ask(method, input).await;
        asked.map_err(|error| tracker_error(&error))
    }

    async fn caller_thread(&self, caller: &Caller) -> Option<Thread> {
        let id = caller.thread_id()?;
        let reads = self.services.reads().ok()?;
        reads.find_thread(id).await.ok().flatten()
    }

    async fn require_thread(
        &self,
        caller: &Caller,
        input: &Map<String, Value>,
    ) -> Result<Thread, ToolError> {
        let named = id_argument(input, "threadId")
            .or_else(|| caller.thread_id().map(ThreadId::as_str))
            .ok_or_else(|| {
                failure(
                    "IssueThreadRequiredError",
                    "Pass threadId: this MCP client is not running inside a T3 thread.",
                )
            })?;
        let found = match ThreadId::try_from(named.to_owned()) {
            Ok(id) => {
                let found = self.services.reads()?.find_thread(&id).await;
                found.map_err(|_| link_failed())?
            }
            Err(_) => None,
        };
        found
            .filter(|thread| thread.deleted_at.is_none())
            .ok_or_else(|| {
                failure(
                    "IssueThreadNotFoundError",
                    &format!("Thread {named} was not found."),
                )
            })
    }

    /// Where a key alone is read: the named project's tracker, or the
    /// caller's thread's (`requireProjectScope`).
    async fn scope(
        &self,
        caller: &Caller,
        named: Option<&str>,
        scope: Option<&str>,
        key: Option<&str>,
    ) -> Result<Value, ToolError> {
        let project = match named {
            Some(named) => named.to_owned(),
            None => self
                .caller_thread(caller)
                .await
                .map(|thread| thread.project_id.to_string())
                .ok_or_else(|| {
                    failure(
                        "IssueProjectRequiredError",
                        "Pass projectId: this MCP client is not running inside a T3 thread.",
                    )
                })?,
        };
        let mut asked = json!({ "projectId": project });
        if let Some(scope) = scope {
            asked["scope"] = scope.into();
        }
        if let Some(key) = key {
            asked["key"] = key.into();
        }
        let found = self.ask("projectScope", asked).await;
        found.map_err(|error| match error["_tag"].as_str() {
            Some("IssueUnavailableError") => failure(
                "IssueProjectNotFoundError",
                &format!("Project {project} was not found or has no issue tracker."),
            ),
            _ => tracker_error(&error),
        })
    }

    /// Whichever shape the agent passed, as one reference (`resolveTarget`).
    /// `project` stands in for an omitted `projectId`.
    async fn resolve(
        &self,
        caller: &Caller,
        input: &Map<String, Value>,
        project: Option<&str>,
    ) -> Result<Target, ToolError> {
        let named = id_argument(input, "projectId").or(project);
        if let Some(url) = id_argument(input, "url") {
            let preferred = match named {
                Some(named) => Some(named.to_owned()),
                None => {
                    let thread = self.caller_thread(caller).await;
                    thread.map(|thread| thread.project_id.to_string())
                }
            };
            let mut asked = json!({ "url": url });
            if let Some(preferred) = preferred {
                asked["preferredProjectId"] = preferred.into();
            }
            let found = self.tracker("resolveUrl", asked).await?;
            let mut target = Target::read(&found);
            target.url = Some(url.to_owned());
            return Ok(target);
        }
        let Some(key) = id_argument(input, "key") else {
            return Err(failure(
                "IssueTargetIncompleteError",
                "Pass either url, or key (with projectId when not running inside a T3 thread).",
            ));
        };
        let scope = self.scope(caller, named, None, Some(key)).await?;
        let mut target = Target::read(&scope);
        // Every tracker's keys are numbers or case-insensitive like ENG-7.
        target.key = trim(key).to_uppercase();
        Ok(target)
    }

    async fn list(&self, caller: &Caller, input: &Map<String, Value>) -> Result<Value, ToolError> {
        let scope = self
            .scope(caller, id_argument(input, "projectId"), None, None)
            .await?;
        let mut asked = json!({ "projectId": scope["projectId"], "state": "open" });
        for key in ["state", "query", "limit", "cursors"] {
            if let Some(value) = input.get(key) {
                asked[key] = value.clone();
            }
        }
        let found = self.tracker("list", asked).await?;
        let entries = found["entries"].as_array().into_iter().flatten();
        let issues: Vec<Value> = entries
            .map(|entry| {
                let mut shown = Map::new();
                for key in [
                    "projectId",
                    "tracker",
                    "host",
                    "scope",
                    "key",
                    "url",
                    "displayKey",
                    "title",
                    "state",
                ] {
                    shown.insert(key.to_owned(), entry[key].clone());
                }
                shown.insert("author".to_owned(), entry["author"]["login"].clone());
                shown.insert(
                    "assignees".to_owned(),
                    json!(names(&entry["assignees"], "login")),
                );
                shown.insert("labels".to_owned(), json!(names(&entry["labels"], "name")));
                for key in ["updatedAt", "commentCount"] {
                    shown.insert(key.to_owned(), entry[key].clone());
                }
                Value::Object(shown)
            })
            .collect();
        let errors: Vec<Value> = found["errors"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|error| json!({ "projectId": error["projectId"], "message": error["message"] }))
            .collect();
        Ok(json!({
            "issues": issues,
            "nextCursors": found["nextCursors"],
            "errors": errors,
        }))
    }

    async fn read(&self, caller: &Caller, input: &Map<String, Value>) -> Result<Value, ToolError> {
        let target = self.resolve(caller, input, None).await?;
        let detail = match &target.issue {
            Some(issue) => issue.clone(),
            None => self.tracker("detail", target.reference()).await?,
        };
        let mut answer = target.identity();
        answer["url"] = match &target.url {
            Some(url) => url.as_str().into(),
            None => detail["url"].clone(),
        };
        for key in [
            "displayKey",
            "title",
            "state",
            "writable",
            "capabilities",
            "states",
        ] {
            answer[key] = detail[key].clone();
        }
        answer["author"] = detail["author"]["login"].clone();
        answer["assignees"] = json!(names(&detail["assignees"], "login"));
        answer["labels"] = json!(names(&detail["labels"], "name"));
        for key in ["createdAt", "updatedAt", "closedAt", "body"] {
            answer[key] = detail[key].clone();
        }
        let comments: Vec<Value> = detail["comments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|comment| {
                let mut shown = json!({
                    "id": comment["id"],
                    "author": comment["author"]["login"],
                    "body": comment["body"],
                    "createdAt": comment["createdAt"],
                });
                if comment["internal"] == true {
                    shown["internal"] = true.into();
                }
                shown
            })
            .collect();
        answer["comments"] = comments.into();
        answer["commentsTruncated"] =
            (!detail["commentsCursor"].is_null() || detail["commentsUnavailable"] == true).into();
        let linked: Vec<Value> = detail["linkedPullRequests"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|linked| {
                json!({
                    "url": linked["url"],
                    "title": linked["title"],
                    "state": linked["state"],
                    "closesIssue": linked["closesIssue"],
                })
            })
            .collect();
        answer["linkedPullRequests"] = linked.into();
        Ok(answer)
    }

    /// `writesWithCapability`: work from a link changes nothing on a tracker.
    async fn writer(&self, caller: &Arc<Caller>) -> Result<(), ToolError> {
        let calling = self.services.writing_caller(caller, None).await;
        let calling = calling.map_err(plain)?;
        calling
            .not_linked("start work here that is not its link's")
            .map_err(plain)
    }

    async fn create(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        let named = id_argument(input, "projectId");
        let scope = id_argument(input, "scope");
        let mut asked = self.scope(caller, named, scope, None).await?;
        let mut answer = asked.clone();
        asked["title"] = input.get("title").cloned().unwrap_or(Value::Null);
        asked["body"] = input.get("body").cloned().unwrap_or_else(|| "".into());
        for key in ["labels", "assignees"] {
            asked[key] = input.get(key).cloned().unwrap_or_else(|| json!([]));
        }
        let created = self.tracker("create", asked).await?;
        for key in ["key", "url", "displayKey"] {
            answer[key] = created[key].clone();
        }
        Ok(answer)
    }

    async fn comment(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        let target = self.resolve(caller, input, None).await?;
        let mut asked = target.reference();
        asked["body"] = input.get("body").cloned().unwrap_or(Value::Null);
        if let Some(audience) = input.get("audience") {
            asked["audience"] = audience.clone();
        }
        self.tracker("comment", asked).await?;
        Ok(target.identity())
    }

    async fn set_state(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        let target = self.resolve(caller, input, None).await?;
        let mut asked = target.reference();
        asked["state"] = input.get("state").cloned().unwrap_or(Value::Null);
        self.tracker("setState", asked).await?;
        Ok(target.identity())
    }

    /// The caller, if it may change the thread the call names.
    async fn changer(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Calling, ToolError> {
        let named = id_argument(input, "threadId");
        let calling = self.services.writing_caller(caller, named).await;
        calling.map_err(plain)
    }

    async fn dispatch(
        &self,
        calling: &Calling,
        thread: &Thread,
        kind: &str,
        mut command: Value,
    ) -> Result<(), ToolError> {
        let uuid = self.services.env.get().uuids.v4();
        let tag = match kind {
            "thread.issue.link" => "link",
            _ => "unlink",
        };
        command["type"] = kind.into();
        command["commandId"] = format!("server:thread-issue-{tag}:{}:{uuid}", thread.id).into();
        command["threadId"] = json!(thread.id);
        let done = self.services.dispatch(calling, command).await;
        done.map(|_| ()).map_err(|_| link_failed())
    }

    async fn link(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let calling = self.changer(caller, input).await?;
        let thread = self.require_thread(caller, input).await?;
        let project = match id_argument(input, "projectId") {
            Some(named) => named.to_owned(),
            None => thread.project_id.to_string(),
        };
        let target = self.resolve(caller, input, Some(&project)).await?;
        // A project that only lent its tracker to read the issue does not own
        // the link: the asked-for project's issues would never show it.
        if !target.writable && target.project_id != project {
            return Err(failure(
                "IssueOperationError",
                &format!(
                    "Issue operation link failed: Project {project} has no {} issue tracker for {}.",
                    target.host, target.scope
                ),
            ));
        }
        // Reading the issue proves it exists and names it for the thread's row.
        let issue = match &target.issue {
            Some(issue) => issue.clone(),
            None => self.tracker("linkMetadata", target.reference()).await?,
        };
        let url = match &target.url {
            Some(url) => json!(url),
            None => issue["url"].clone(),
        };
        let already = links(&thread).iter().any(|link| target.is(link));
        if !already {
            let mut command = target.reference();
            command["url"] = url.clone();
            command["displayKey"] = issue["displayKey"].clone();
            command["title"] = issue["title"].clone();
            command["source"] = "agent".into();
            self.dispatch(&calling, &thread, "thread.issue.link", command)
                .await?;
        }
        let mut answer = target.identity();
        answer["url"] = url;
        answer["alreadyLinked"] = already.into();
        Ok(answer)
    }

    async fn unlink(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let calling = self.changer(caller, input).await?;
        let thread = self.require_thread(caller, input).await?;
        let project = thread.project_id.to_string();
        let target = self.resolve(caller, input, Some(&project)).await?;
        let mut answer = target.identity();
        let Some(existing) = links(&thread).into_iter().find(|link| target.is(link)) else {
            answer["wasLinked"] = false.into();
            return Ok(answer);
        };
        let mut command = target.reference();
        if let Some(fields) = command.as_object_mut() {
            fields.remove("projectId");
        }
        self.dispatch(&calling, &thread, "thread.issue.unlink", command)
            .await?;
        answer["url"] = json!(existing.url);
        answer["wasLinked"] = true.into();
        Ok(answer)
    }
}

#[async_trait]
impl Tool for IssueTool {
    fn is_available(&self) -> bool {
        self.actions.get().is_some()
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let caller = &call.caller;
        let input = &call.arguments;
        if !caller.may(McpCapability::Issues) {
            // Who may write at all is asked before what the tool needs.
            match self.which {
                Which::Create | Which::Comment | Which::SetState => self.writer(caller).await?,
                Which::Link | Which::Unlink => drop(self.changer(caller, input).await?),
                Which::List | Which::Read | Which::ListThread => {}
            }
            return Err(failure(
                "McpCapabilityUnavailableError",
                "MCP credential does not grant the issues capability.",
            ));
        }
        let answer = match self.which {
            Which::List => self.list(caller, input).await?,
            Which::Read => self.read(caller, input).await?,
            Which::Create => self.create(caller, input).await?,
            Which::Comment => self.comment(caller, input).await?,
            Which::SetState => self.set_state(caller, input).await?,
            Which::Link => self.link(caller, input).await?,
            Which::Unlink => self.unlink(caller, input).await?,
            Which::ListThread => shown(&links(&self.require_thread(caller, input).await?)),
        };
        Ok(output(self.name, &answer))
    }
}
