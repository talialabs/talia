//! The tools that open, read and change pull requests on their host, and read
//! and re-run their checks (`toolkits/pullRequests/handlers.ts`). The host is asked through
//! [`PullRequestActions`], so that agents and the web app share one client,
//! one quota and one set of held reads.
//!
//! These tools declare their failures as errors, so the agent reads the
//! message alone.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Map, Value, json};
use talia_app::{Registry, Want};
use talia_contracts::{
    OrchestrationProjectShell, OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    ProviderApprovalPushHooks, ProviderApprovalPushHooksCommandsItem, RuntimeMode,
    ThreadPullRequestLinkSource as Source,
};
use talia_fold::{pull_request_key, pull_request_links};
use talia_kernel::{
    AgentPullRequest, AgentPullRequestError, AgentPullRequests, ManagedCeiling, OpenedForAgent,
    PullRequestActions, PushHooks, ThreadFolders, UnapprovedPushHooks,
};
use talia_model::{CommandId, InternalCommand, Thread, ThreadId};
use talia_prims::js;
use talia_settlement::visible;

use super::access::{Calling, Services, id_argument, unavailable};
use super::output;
use super::pull_requests::{CHILD_REPORT, Target, failure, plain, remote, resolve};
use super::review_position::{Line, positions};
use super::routed::{Check, add_routed_with};
use crate::caller::Caller;
use crate::client_input::{Approval, Question};
use crate::tool::{Tool, ToolCall, ToolError, ToolOutput};

/// Keeps one conversation page near the size of a capped CI log.
const CONVERSATION_PAGE_CHARS: usize = 32_000;
/// How many further pages of one review thread a read asks for.
const THREAD_COMMENT_PAGES: usize = 4;
/// How many pages of a diff a review looks through for the lines it names.
const REVIEW_DIFF_PAGES: usize = 10;
const HOOKS_SKIPPED: &str = "The repository's push hooks were not run, because this client cannot ask a person to approve them.";
const HOOKS_DECLINED: &str = "The person declined to run this repository's push hooks. Nothing was pushed and no PR was opened.";
const HOOKS_UNCONFIRMED: &str = "T3 Code has no approval from the person for this repository's push hooks. Nothing was pushed and no PR was opened. Call again to ask.";
const HOOKS_KEPT_CHANGING: &str =
    "This repository's push hooks kept changing while approval was asked. Nothing was pushed.";
/// The name of the request in a call's `inputRequests`.
const PUSH_HOOKS: &str = "push-hooks";
/// Each request is followed by one push, so the last approval is tried too.
const HOOKS_MAX_REQUESTS: u32 = 3;
const LABELS_NOT_ADDED: &str =
    "Its labels could not be added. Add them with pull_request_update, which says why if it fails.";

#[derive(Clone, Copy, Debug)]
enum Which {
    Create,
    List,
    Logs,
    Merge,
    Read,
    Rerun,
    Respond,
    Review,
    Update,
}

impl Which {
    fn name(self) -> &'static str {
        match self {
            Self::Create => "pull_request_create",
            Self::Logs => "ci_logs",
            Self::Rerun => "ci_rerun",
            Self::List => "pull_request_list",
            Self::Merge => "pull_request_merge",
            Self::Respond => "pull_request_respond",
            Self::Review => "pull_request_review",
            Self::Read => "pull_request_read",
            Self::Update => "pull_request_update",
        }
    }

    fn writes(self) -> bool {
        !matches!(self, Self::List | Self::Logs | Self::Read)
    }
}

struct ForgeTool {
    services: Arc<Services>,
    actions: Want<dyn PullRequestActions>,
    opener: Want<dyn AgentPullRequests>,
    folders: Want<dyn ThreadFolders>,
    ceiling: Want<dyn ManagedCeiling>,
    which: Which,
}

pub(super) fn register(app: &mut Registry, services: &Arc<Services>) {
    let actions = app.wants::<dyn PullRequestActions>();
    let opener = app.wants::<dyn AgentPullRequests>();
    let folders = app.wants::<dyn ThreadFolders>();
    let ceiling = app.wants::<dyn ManagedCeiling>();
    let each = [
        Which::Create,
        Which::List,
        Which::Logs,
        Which::Merge,
        Which::Read,
        Which::Rerun,
        Which::Respond,
        Which::Review,
        Which::Update,
    ];
    for which in each {
        let check = if which.writes() {
            Check::Writes
        } else {
            Check::Reads
        };
        let tool = ForgeTool {
            services: Arc::clone(services),
            actions: actions.clone(),
            opener: opener.clone(),
            folders: folders.clone(),
            ceiling: ceiling.clone(),
            which,
        };
        add_routed_with(app, services, which.name(), check, plain, tool);
    }
}

/// Why no pull request was opened, for a push whose hooks need no asking.
fn not_opened(error: AgentPullRequestError) -> ToolError {
    match error {
        AgentPullRequestError::Failed(why) => forge(why),
        AgentPullRequestError::Unapproved(_) => forge(HOOKS_KEPT_CHANGING),
    }
}

/// Pushes and opens with the repository's push hooks once the person approves
/// them, and without them for a client that can ask nobody.
async fn open_once_approved(
    opener: &dyn AgentPullRequests,
    caller: &Caller,
    mut opening: AgentPullRequest,
) -> Result<OpenedForAgent, ToolError> {
    let input = caller.input.as_deref();
    // A client asked by the last call's answer is back with the reply. It is
    // read before any push: a decline pushes nothing, whatever the hooks are.
    let approved = match input.and_then(|input| input.answered(PUSH_HOOKS)) {
        Some((state, Approval::Accepted)) => request_of(&state),
        Some((_, answer)) => return Err(hooks_refused(answer)),
        None => None,
    };
    let (mut digest, mut requests) = match approved {
        Some((digest, requests)) => (Some(digest), requests),
        None => (None, 0),
    };
    // A hook edited while the person reads the question is asked about again;
    // the limit bounds one that keeps changing.
    loop {
        opening.hooks = PushHooks::Approved(digest.take());
        let hooks = match opener.open_for_agent(opening.clone()).await {
            Ok(opened) => return Ok(opened),
            Err(AgentPullRequestError::Unapproved(hooks)) => hooks,
            Err(error) => return Err(not_opened(error)),
        };
        if requests >= HOOKS_MAX_REQUESTS {
            return Err(forge(HOOKS_KEPT_CHANGING));
        }
        requests += 1;
        let named = named_hooks(&opening.cwd, &hooks);
        let question = Question {
            key: PUSH_HOOKS,
            state: format!("{} {requests}", hooks.digest),
            message: hooks_question(&named, &hooks.digest),
            push_hooks: Some(named),
        };
        let answer = match input {
            Some(input) => input.ask(question).await,
            None => Approval::Unavailable,
        };
        match answer {
            Approval::Accepted => digest = Some(hooks.digest),
            Approval::Unavailable => {
                opening.hooks = PushHooks::Off;
                let opened = opener.open_for_agent(opening).await;
                return opened.map_err(not_opened);
            }
            // Never read: the question is this call's answer.
            Approval::Asked => return Err(forge("Waiting for approval.")),
            refused => return Err(hooks_refused(refused)),
        }
    }
}

fn hooks_refused(answer: Approval) -> ToolError {
    forge(match answer {
        Approval::Declined => HOOKS_DECLINED,
        _ => HOOKS_UNCONFIRMED,
    })
}

/// The digest a request's state asked about and which request of its call that
/// was. A client that sends back another count changes only how often its
/// person is asked.
fn request_of(state: &str) -> Option<(String, u32)> {
    let (digest, count) = state.rsplit_once(' ')?;
    let counts = count.starts_with(|first: char| matches!(first, '1'..='9'))
        && count.bytes().all(|byte| byte.is_ascii_digit());
    let count = counts.then(|| count.parse().unwrap_or(u32::MAX))?;
    (!digest.is_empty()).then(|| (digest.to_owned(), count))
}

/// The branch and hooks one approval names. Hooks kept in the checkout read as
/// the person knows them, such as `.husky/pre-push`.
fn named_hooks(cwd: &str, hooks: &UnapprovedPushHooks) -> ProviderApprovalPushHooks {
    let shown = |file: &String| {
        let inside = file.strip_prefix(cwd);
        let inside = inside.and_then(|rest| rest.strip_prefix(['/', '\\']));
        inside.unwrap_or(file).to_owned()
    };
    ProviderApprovalPushHooks {
        branch: hooks.branch.clone(),
        files: hooks.files.iter().map(shown).collect(),
        commands: hooks
            .commands
            .iter()
            .map(|(name, command)| ProviderApprovalPushHooksCommandsItem {
                name: name.clone(),
                command: command.clone(),
            })
            .collect(),
    }
}

/// What the person approves: the push, the hooks named, and the start of the
/// approval's digest, so that edited files read differently.
fn hooks_question(named: &ProviderApprovalPushHooks, digest: &str) -> String {
    let list = |one: &str, many: &str, items: &[String]| match items {
        [] => None,
        [only] => Some(format!("{one} {only}")),
        [first @ .., last] => Some(format!("{many} {} and {last}", first.join(", "))),
    };
    // A command is quoted whole on one line, so it cannot read as part of the
    // question.
    let commands: Vec<String> = named
        .commands
        .iter()
        .map(|hook| {
            let command = talia_json::stringify(&Value::from(hook.command.as_str()));
            format!("{} ({command})", hook.name)
        })
        .collect();
    let parts = [
        list("hook file", "hook files", &named.files),
        list("configured hook", "configured hooks", &commands),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    let key: String = digest.chars().take(8).collect();
    format!(
        "Push {} and run this repository's {} (contents {key})?",
        named.branch,
        parts.join(" and its ")
    )
}

/// `PullRequestForgeError`: what the host, or this machine, said.
fn forge(detail: impl AsRef<str>) -> ToolError {
    failure("PullRequestForgeError", detail.as_ref())
}

/// `isHeadSha`: whether `expected` names `head`, as the full SHA or a hex
/// prefix of at least 7 characters.
fn names(expected: &str, head: &str) -> bool {
    let wanted = expected.to_ascii_lowercase();
    if wanted.len() >= 7 && wanted.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        head.to_ascii_lowercase().starts_with(&wanted)
    } else {
        head == expected
    }
}

/// What a merge of a stack took in, for the result's note; `drafts` are the
/// numbers of the layers that were drafts.
fn covered(stack: &Value, drafts: &[Value], auto: bool) -> String {
    let heads = stack["expectedStackHeads"].as_array().into_iter().flatten();
    let heads: Vec<String> = heads
        .map(|layer| {
            let head = layer["headSha"].as_str().unwrap_or_default();
            let number = &layer["number"];
            let draft = if drafts.contains(number) {
                " (draft)"
            } else {
                ""
            };
            format!("#{number}{draft} at {head}")
        })
        .collect();
    let asked = if auto {
        "Auto-merge was enabled for these PRs of the stack"
    } else {
        "The merge was asked for these PRs of the stack"
    };
    format!(
        "{asked}, bottom first: {}. The heads below this PR's are those read just before, not ones you named.",
        heads.join(", ")
    )
}

/// The message of a `PullRequestError` as upstream's classes write it.
pub(super) fn message_of(error: &Value) -> String {
    let text = |key: &str| error[key].as_str();
    match text("_tag") {
        Some("PullRequestUnavailableError") => {
            let required = |fallback: &str| text("requirement").unwrap_or(fallback).to_owned();
            match text("reason") {
                Some("cli-missing") => {
                    required("The tool this host is read through is not installed or set up.")
                }
                Some("cli-unauthenticated") => required("This host has no working credentials."),
                Some("repository-without-project") => match text("host") {
                    Some(host) => format!(
                        "No project in T3 Code is on {host}. Add any {host} project to read its change requests."
                    ),
                    None => format!(
                        "{} is not a project in T3 Code. Add it as a project to read its change requests.",
                        text("repository").unwrap_or("This repository")
                    ),
                },
                _ => "Change requests cannot be browsed for this project's host yet.".to_owned(),
            }
        }
        Some("PullRequestOperationError") => format!(
            "Pull request operation {} failed: {}",
            text("operation").unwrap_or_default(),
            text("detail").unwrap_or_default()
        ),
        _ => text("message").unwrap_or_default().to_owned(),
    }
}

fn nothing_to_do(detail: &str) -> ToolError {
    failure("PullRequestNothingToDoError", detail)
}

fn invalid_cursor() -> ToolError {
    failure(
        "PullRequestCursorInvalidError",
        "This cursor is not from this tool. Pass a nextCursor from its last result.",
    )
}

fn no_branch_pull_request() -> ToolError {
    failure(
        "PullRequestBranchHasNoneError",
        "This thread's branch has no known PR. Pass number, or open one with pull_request_create.",
    )
}

fn no_project(repository: &str) -> ToolError {
    failure(
        "PullRequestProjectNotFoundError",
        &format!(
            "No project in this environment is a checkout of {repository}, so its pull requests cannot be read here. Add one with t3_project_create."
        ),
    )
}

fn decode_cursor(cursor: &str) -> Result<Value, ToolError> {
    let text = URL_SAFE_NO_PAD.decode(cursor.trim_end_matches('='));
    let text = text.map_err(|_| invalid_cursor())?;
    serde_json::from_slice(&text).map_err(|_| invalid_cursor())
}

fn encode_cursor(value: &Value) -> String {
    URL_SAFE_NO_PAD.encode(talia_json::stringify(value))
}

/// `PullRequestListCursors`
fn list_cursors(cursor: &str) -> Result<Value, ToolError> {
    let value = decode_cursor(cursor)?;
    let fits = value.as_object().is_some_and(|entries| {
        entries.iter().all(|(key, value)| {
            let value = value.as_str().map(js::trim);
            !js::trim(key).is_empty()
                && value
                    .is_some_and(|value| !value.is_empty() && value.encode_utf16().count() <= 4096)
        })
    });
    if fits {
        Ok(value)
    } else {
        Err(invalid_cursor())
    }
}

/// Where a `pull_request_read` goes on.
enum ReadCursor {
    Diff(String),
    Artifacts {
        page: u64,
        artifact: Option<Value>,
        head_sha: Option<String>,
    },
    /// `None` marks a list the read did not ask for.
    Conversation {
        threads: Option<usize>,
        comments: Option<usize>,
        include_resolved: bool,
    },
}

fn read_cursor(cursor: &str) -> Result<ReadCursor, ToolError> {
    let value = decode_cursor(cursor)?;
    let text = |key: &str| {
        let text = value.get(key).and_then(Value::as_str).map(js::trim);
        text.filter(|text| !text.is_empty()).map(str::to_owned)
    };
    if let Some(diff) = text("diff") {
        return Ok(ReadCursor::Diff(diff));
    }
    let positive = |value: &Value| value.as_u64().filter(|number| *number > 0);
    if let Some(page) = value.get("artifacts").and_then(positive) {
        let artifact = value.get("artifact");
        let selector = artifact.filter(|it| {
            positive(it).is_some() || it.as_str().is_some_and(|it| !js::trim(it).is_empty())
        });
        let head_sha = value.get("headSha");
        if artifact.is_some() == selector.is_some()
            && (head_sha.is_none() || text("headSha").is_some())
        {
            return Ok(ReadCursor::Artifacts {
                page,
                artifact: selector.cloned(),
                head_sha: text("headSha"),
            });
        }
        return Err(invalid_cursor());
    }
    let place = |key: &str| match value.get(key) {
        Some(Value::Null) => Some(None),
        Some(number) => number
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .map(Some),
        None => None,
    };
    let resolved = value.get("includeResolved").and_then(Value::as_bool);
    match (place("threads"), place("comments"), resolved) {
        (Some(threads), Some(comments), Some(include_resolved)) => Ok(ReadCursor::Conversation {
            threads,
            comments,
            include_resolved,
        }),
        _ => Err(invalid_cursor()),
    }
}

fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// Review threads and comments, a page near [`CONVERSATION_PAGE_CHARS`].
fn conversation_page(
    activity: &Value,
    threads: Option<usize>,
    comments: Option<usize>,
    include_resolved: bool,
) -> (Vec<&Value>, Vec<&Value>, Option<Value>) {
    // Offsets index the unfiltered lists, whose order resolving a thread does
    // not change.
    let review_threads = items(activity, "reviewThreads");
    let all_comments = items(activity, "comments");
    let mut page_threads = Vec::new();
    let mut page_comments = Vec::new();
    let mut size = 0;
    let mut thread = threads.map(|start| start.min(review_threads.len()));
    let mut comment = comments.map(|start| start.min(all_comments.len()));
    let mut fits = |item: &Value, shown: usize| {
        let next = size + talia_json::stringify(item).encode_utf16().count();
        if next > CONVERSATION_PAGE_CHARS && shown > 0 {
            return false;
        }
        size = next;
        true
    };
    // Review threads come first: they hold the feedback an agent acts on.
    while let Some(at) = thread.filter(|at| *at < review_threads.len()) {
        let next = &review_threads[at];
        if include_resolved || next["isResolved"] != true {
            if !fits(next, page_threads.len() + page_comments.len()) {
                break;
            }
            page_threads.push(next);
        }
        thread = Some(at + 1);
    }
    let threads_done = thread.is_none_or(|at| at == review_threads.len());
    if threads_done {
        while let Some(at) = comment.filter(|at| *at < all_comments.len()) {
            if !fits(&all_comments[at], page_threads.len() + page_comments.len()) {
                break;
            }
            page_comments.push(&all_comments[at]);
            comment = Some(at + 1);
        }
    }
    let done = threads_done && comment.is_none_or(|at| at == all_comments.len());
    let next = (!done).then(
        || json!({ "threads": thread, "comments": comment, "includeResolved": include_resolved }),
    );
    (page_threads, page_comments, next)
}

fn checks_summary(checks: &[Value]) -> Value {
    let (mut passed, mut skipped, mut neutral, mut pending) = (0, 0, 0, 0);
    let mut incomplete = false;
    let mut failed = Vec::new();
    for check in checks {
        if check["placeholder"] == true {
            incomplete = true;
            continue;
        }
        match check["status"].as_str() {
            Some("failure" | "cancelled") => failed.push(check["name"].clone()),
            Some("pending" | "action-required") => pending += 1,
            Some("skipped") => skipped += 1,
            Some("neutral") => neutral += 1,
            Some("success") => passed += 1,
            _ => {}
        }
    }
    let mut summary = json!({ "passed": passed, "pending": pending, "failed": failed });
    if skipped > 0 {
        summary["skipped"] = skipped.into();
    }
    if neutral > 0 {
        summary["neutral"] = neutral.into();
    }
    if incomplete {
        summary["incomplete"] = true.into();
    }
    summary
}

/// The fields of `value` named in `keys`, those it has.
fn picked(value: &Value, keys: &[&str]) -> Value {
    let mut out = Map::new();
    for key in keys {
        if let Some(found) = value.get(*key) {
            out.insert((*key).to_owned(), found.clone());
        }
    }
    Value::Object(out)
}

fn login(author: &Value) -> Value {
    author.get("login").cloned().unwrap_or(Value::Null)
}

fn said(comment: &Value) -> Value {
    let mut out = json!({
        "author": login(&comment["author"]),
        "body": comment["body"],
        "createdAt": comment["createdAt"],
    });
    if comment["editedAt"]
        .as_str()
        .is_some_and(|it| !it.is_empty())
    {
        out["editedAt"] = comment["editedAt"].clone();
    }
    out
}

/// Which pull request a call is about, and where.
struct Located {
    target: Target,
    /// `PullRequestRef`
    reference: Value,
}

impl Located {
    fn identity(&self) -> Map<String, Value> {
        let key = &self.target.key;
        Map::from_iter([
            ("host".to_owned(), key.host.clone().into()),
            ("repository".to_owned(), key.repository.clone().into()),
            ("number".to_owned(), key.number.into()),
            ("url".to_owned(), self.target.url.clone().into()),
        ])
    }

    /// The reference with what one method takes besides.
    fn with(&self, fields: Value) -> Value {
        let mut input = self.reference.clone();
        if let (Some(input), Value::Object(fields)) = (input.as_object_mut(), fields) {
            input.extend(fields);
        }
        input
    }
}

impl ForgeTool {
    fn actions(&self) -> Result<&Arc<dyn PullRequestActions>, ToolError> {
        self.actions
            .get()
            .ok_or_else(|| unavailable("no pull request service"))
    }

    async fn ask(&self, method: &str, input: Value) -> Result<Value, ToolError> {
        let answer = self.actions()?.pull_requests(method, input).await;
        answer.map_err(|error| forge(message_of(&error)))
    }

    /// `requireThread` of a tool that names none: the caller's own.
    async fn own_thread(&self, caller: &Arc<Caller>) -> Result<Thread, ToolError> {
        let Some(id) = caller.thread_id().map(ThreadId::as_str) else {
            return Err(failure(
                "PullRequestThreadRequiredError",
                "This tool requires a T3 thread: this MCP client is not running inside one.",
            ));
        };
        let found = match ThreadId::try_from(id.to_owned()) {
            Ok(id) => self.services.reads()?.find_thread(&id).await,
            Err(_) => Ok(None),
        };
        match found.map_err(unavailable)? {
            Some(thread) if thread.deleted_at.is_none() => Ok(thread),
            _ => {
                let message = format!("Thread {id} was not found.");
                Err(plain(self.services.not_found(caller, id, &message).await))
            }
        }
    }

    /// The thread's project with what its checkout is of (`addressedProject`).
    async fn project(
        &self,
        thread: &Thread,
    ) -> Result<Option<OrchestrationProjectShell>, ToolError> {
        let Some(projects) = self.services.projects.get() else {
            return Ok(None);
        };
        let listed = projects.list().await.map_err(unavailable)?;
        let mut found = listed
            .into_iter()
            .find(|project| project.id.as_str() == thread.project_id.as_str());
        if let Some(project) = &mut found
            && project
                .repository_identity
                .as_ref()
                .is_none_or(Option::is_none)
        {
            let identity = projects.identity(project.workspace_root.as_str()).await;
            project.repository_identity = Some(identity);
        }
        Ok(found)
    }

    /// The thread's project, and the pull request the arguments name, or
    /// the one of the thread's branch (`locate`).
    async fn locate(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Located, ToolError> {
        let thread = self.own_thread(caller).await?;
        let repository = id_argument(input, "repository");
        let Some(project) = self.project(&thread).await? else {
            return Err(no_project(repository.unwrap_or_default()));
        };
        let number = input.get("number").and_then(Value::as_u64);
        let links = pull_request_links(&thread);
        let of_branch = thread.branch_pull_request.clone().flatten();
        // Status sync sets `branchPullRequest` later, so a PR this thread just
        // opened counts too, unless it is another branch's.
        let branch = thread.branch.as_ref().map(|it| it.as_str());
        let opened = of_branch.is_none().then(|| {
            links.iter().rev().find(|link| {
                link.source == Source::Created
                    && link
                        .snapshot
                        .as_ref()
                        .is_none_or(|snapshot| Some(snapshot.head_branch.as_str()) == branch)
            })
        });
        let opened = opened.flatten();
        let project_remote = remote(Some(&project));
        let branch_repository = project_remote.as_ref().and_then(|remote| {
            let identity = remote.identity;
            identity
                .display_name
                .as_deref()
                .map(str::to_owned)
                .or_else(|| {
                    let owner = identity.owner.as_deref()?;
                    Some(format!("{owner}/{}", identity.name.as_deref()?))
                })
        });
        let wanted = repository.map(str::to_owned).or(branch_repository);
        let project_host = project_remote.as_ref().and_then(|it| it.host.as_deref());
        // A number names a PR on the project's own host when it has one.
        let known = match number {
            None => of_branch
                .as_ref()
                .map(|found| {
                    json!({
                        "url": found.url.as_str(),
                        "repository": found.repository.as_str(),
                        "number": found.number,
                    })
                })
                .or_else(|| {
                    opened.map(|link| {
                        json!({ "url": link.url, "repository": link.repository, "number": link.number })
                    })
                }),
            Some(number) => {
                let matched: Vec<_> = visible(&links)
                    .into_iter()
                    .filter(|link| {
                        link.number == number
                            && project_host
                                .is_none_or(|host| js::to_lower_case(link.host.as_str()) == host)
                            && wanted.as_ref().is_none_or(|wanted| {
                                js::to_lower_case(link.repository.as_str())
                                    == js::to_lower_case(wanted)
                            })
                    })
                    .collect();
                match matched.as_slice() {
                    [link] => Some(
                        json!({ "url": link.url, "repository": link.repository, "number": number }),
                    ),
                    _ => None,
                }
            }
        };
        let named = match (known, number) {
            (Some(known), _) => known,
            (None, Some(number)) => {
                let mut named = json!({ "number": number });
                if let Some(wanted) = &wanted {
                    named["repository"] = wanted.clone().into();
                }
                named
            }
            (None, None) => return Err(no_branch_pull_request()),
        };
        let named = named.as_object().cloned().unwrap_or_default();
        let target = resolve(&named, Some(&project))?;
        let reference = json!({
            "projectId": project.id,
            "host": target.key.host,
            "repository": target.key.repository,
            "number": target.key.number,
        });
        let unsynced = opened.is_some_and(|link| link.snapshot.is_none());
        if number.is_none() && unsynced {
            // Only the host knows which branch it was opened from.
            let summary = self.ask("summary", reference.clone()).await?;
            if summary["headBranch"].as_str() != branch {
                return Err(no_branch_pull_request());
            }
        }
        Ok(Located { target, reference })
    }

    /// The checks of the writing tools (`writesWithCapability`).
    async fn writer(&self, caller: &Arc<Caller>) -> Result<Calling, ToolError> {
        let calling = self.services.writing_caller(caller, None).await;
        let calling = calling.map_err(plain)?;
        calling
            .not_linked("start work here that is not its link's")
            .map_err(plain)?;
        Ok(calling)
    }

    /// The folder `pull_request_create` opens from (`pullRequestCwd`).
    async fn checkout(
        &self,
        thread: &Thread,
        project: &OrchestrationProjectShell,
    ) -> Result<String, ToolError> {
        let worktree = thread.worktree_path.as_ref().map(|path| path.as_str());
        let own = worktree.unwrap_or(project.workspace_root.as_str());
        let identified = project.repository_identity.as_ref();
        // A repository with no remote also has no identity: its pull request
        // must not go to a nested one.
        if identified.is_some_and(Option::is_some)
            || tokio::fs::try_exists(Path::new(own).join(".git"))
                .await
                .unwrap_or(false)
        {
            return Ok(own.to_owned());
        }
        let Some(folders) = self.folders.get() else {
            return Ok(own.to_owned());
        };
        let project_id = &thread.project_id;
        let workspace = folders.for_thread(project_id, worktree).await;
        let workspace = workspace.map_err(|error| forge(error.to_string()))?;
        let repositories: Vec<_> = workspace
            .folders
            .iter()
            .filter(|folder| folder.is_git_repository)
            .collect();
        match repositories.as_slice() {
            [] => Ok(own.to_owned()),
            [only] => Ok(only.path.clone()),
            several => {
                let names: Vec<&str> = several.iter().map(|it| it.name.as_str()).collect();
                Err(forge(format!(
                    "This project's folder is not a repository and holds several ({}), so pull_request_create cannot tell which one to open a PR from.",
                    names.join(", ")
                )))
            }
        }
    }

    async fn create(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let calling = self.writer(caller).await?;
        let thread = self.own_thread(caller).await?;
        let Some(project) = self.project(&thread).await? else {
            return Err(no_project(""));
        };
        let opener = self
            .opener
            .get()
            .ok_or_else(|| unavailable("no git actions"))?;
        let flag = |key: &str| input.get(key).and_then(Value::as_bool) == Some(true);
        let draft = flag("draft");
        let text = |key: &str| id_argument(input, key).map(str::to_owned);
        let opening = AgentPullRequest {
            cwd: self.checkout(&thread, &project).await?,
            head: text("head"),
            title: text("title").unwrap_or_default(),
            body: input
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            base: text("base"),
            draft,
            private: flag("private"),
            hooks: PushHooks::Run,
        };
        let opened = if self.may_run_hooks(&calling) {
            let opened = opener.open_for_agent(opening).await;
            opened.map_err(not_opened)?
        } else {
            open_once_approved(opener.as_ref(), caller, opening).await?
        };
        let Some(url) = &opened.url else {
            return Err(forge(
                "The host accepted the PR but does not list it yet. Find it with pull_request_list.",
            ));
        };
        let named = json!({ "url": url }).as_object().cloned();
        let target = resolve(&named.unwrap_or_default(), Some(&project))?;
        let reference = json!({
            "projectId": project.id,
            "host": target.key.host,
            "repository": target.key.repository,
            "number": target.key.number,
        });
        let located = Located { target, reference };

        // A request the branch already had, or one the host opened ready.
        let mut not_drafted = None;
        if draft && (!opened.created || opened.draft == Some(false)) {
            not_drafted = self.draft(&located, opened.created).await.err();
        }
        let mut labelled = true;
        if input.contains_key("labels") {
            let labels = trimmed(input, "labels");
            let asked = located.with(json!({ "labels": labels, "applied": true }));
            labelled = self.ask("setLabels", asked).await.is_ok();
        }
        self.link(&calling, &thread, &located.target).await?;

        // Best effort: the PR is open either way, and a plain chain still
        // merges layer by layer.
        let mut notes = Vec::new();
        let mut stack = None;
        if input.get("stack") != Some(&Value::Bool(false)) {
            let reference = located.reference.clone();
            match self.actions()?.pull_requests("linkStack", reference).await {
                Ok(linked) if !linked.is_null() => stack = Some(linked),
                Ok(_) => {}
                Err(error) => notes.push(format!(
                    "It is open, but not in a native stack: {}",
                    message_of(&error)
                )),
            }
        }
        if opened.hooks_skipped {
            notes.push(HOOKS_SKIPPED.to_owned());
        }
        if !labelled {
            notes.push(LABELS_NOT_ADDED.to_owned());
        }
        if let Some(why) = not_drafted {
            notes.push(format!(
                "It is open, and was not made a draft: {why} Say so, and leave it open."
            ));
        }
        let mut result = located.identity();
        result.insert("headBranch".to_owned(), opened.head.clone().into());
        result.insert("created".to_owned(), opened.created.into());
        if let Some(stack) = stack {
            let layers = stack["layers"].as_array().map_or(&[][..], Vec::as_slice);
            let numbers: Vec<&Value> = layers.iter().map(|layer| &layer["number"]).collect();
            result.insert(
                "stack".to_owned(),
                json!({ "number": stack["number"], "url": stack["url"], "numbers": numbers }),
            );
        }
        if !notes.is_empty() {
            result.insert("note".to_owned(), notes.join(" ").into());
        }
        if thread.lineage.relationship_to_parent == Some(Relationship::Subagent) {
            result.insert("next".to_owned(), CHILD_REPORT.into());
        }
        Ok(Value::Object(result))
    }

    /// The repository's push hooks are its owner's code. Below full access,
    /// by the thread's modes or an administrator's limit, the agent's own
    /// commands wait for a person, so these do too.
    fn may_run_hooks(&self, calling: &Calling) -> bool {
        let limit = self.ceiling.get().and_then(|it| it.runtime_mode());
        let limited = limit.is_some_and(|it| it.max != RuntimeMode::FullAccess);
        !limited && calling.full_access("", "").is_ok()
    }

    /// Makes the pull request a draft (`draftOpened`), and says why when it is
    /// not one.
    async fn draft(&self, located: &Located, created: bool) -> Result<(), String> {
        let actions = self.actions().map_err(|_| "No host to ask.".to_owned())?;
        let why = |error: Value| message_of(&error);
        if !created {
            let asked = located.with(json!({ "allowStale": false }));
            let summary = actions.pull_requests("summary", asked).await.map_err(why)?;
            if summary["isDraft"] == true {
                return Ok(());
            }
        }
        let asked = located.with(json!({ "action": "draft" }));
        let done = actions.pull_requests("runAction", asked).await;
        done.map(drop).map_err(why)
    }

    /// `linkToThread`: the thread shows the pull request it opened.
    async fn link(
        &self,
        calling: &Calling,
        thread: &Thread,
        target: &Target,
    ) -> Result<(), ToolError> {
        let linked = pull_request_links(thread).iter().any(|link| {
            link.source != Source::StackDismissed
                && pull_request_key(&link.host, &link.repository, link.number, Some(&link.url))
                    == target.key
        });
        if linked {
            return Ok(());
        }
        let uuid = self.services.env.get().uuids.v4();
        let command = json!({
            "type": "thread.pull-request.link",
            "commandId": format!("server:mcp-pr-create:{}:{uuid}", thread.id),
            "threadId": thread.id,
            "host": target.key.host,
            "repository": target.key.repository,
            "number": target.key.number,
            "url": target.url,
            "source": "created",
        });
        let done = self.services.dispatch(calling, command).await;
        done.map(drop).map_err(|_| {
            failure(
                "PullRequestLinkFailedError",
                "Could not link the pull request.",
            )
        })
    }

    async fn list(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let thread = self.own_thread(caller).await?;
        let mut asked = json!({
            "projectId": thread.project_id,
            "state": input.get("state").cloned().unwrap_or_else(|| "open".into()),
            "involvement": input.get("involvement").cloned().unwrap_or_else(|| "all".into()),
            "limit": input.get("limit").cloned().unwrap_or_else(|| 30.into()),
        });
        if let Some(query) = id_argument(input, "query") {
            asked["query"] = query.into();
        }
        if let Some(cursor) = id_argument(input, "cursor") {
            asked["cursors"] = list_cursors(cursor)?;
        }
        let listed = self.ask("list", asked).await?;
        let entries = items(&listed, "entries");
        if entries.is_empty()
            && let Some(error) = items(&listed, "errors").first()
        {
            return Err(forge(error["message"].as_str().unwrap_or_default()));
        }
        let rows: Vec<Value> = entries
            .iter()
            .map(|entry| {
                json!({
                    "number": entry["number"],
                    "title": entry["title"],
                    "url": entry["url"],
                    "author": login(&entry["author"]),
                    "headBranch": entry["headBranch"],
                    "baseBranch": entry["baseBranch"],
                    "state": entry["state"],
                    "isDraft": entry["isDraft"],
                    "reviewDecision": entry.get("reviewDecision").cloned().unwrap_or(Value::Null),
                    "checksState": entry.get("checksState").cloned().unwrap_or(Value::Null),
                    "updatedAt": entry["updatedAt"],
                })
            })
            .collect();
        let next = listed["nextCursors"]
            .as_object()
            .filter(|cursors| !cursors.is_empty())
            .map(|_| encode_cursor(&listed["nextCursors"]));
        Ok(json!({
            "pullRequests": rows,
            "truncated": listed["truncated"],
            "nextCursor": next,
        }))
    }

    async fn read(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let cursor = id_argument(input, "cursor").map(read_cursor).transpose()?;
        let located = self.locate(caller, input).await?;
        // A cursor continues the one section it came from.
        let asked: Vec<&str> = match &cursor {
            None => items_of(input, "include"),
            Some(ReadCursor::Diff(_)) => vec!["diff"],
            Some(ReadCursor::Artifacts { .. }) => vec!["artifacts"],
            Some(ReadCursor::Conversation {
                threads, comments, ..
            }) => [threads.map(|_| "threads"), comments.map(|_| "comments")]
                .into_iter()
                .flatten()
                .collect(),
        };
        let wants = |section: &str| asked.contains(&section);
        let include_resolved = match &cursor {
            Some(ReadCursor::Conversation {
                include_resolved, ..
            }) => *include_resolved,
            _ => input.get("includeResolved") == Some(&Value::Bool(true)),
        };
        let detail = self.ask("detail", located.reference.clone()).await?;
        let activity = self.ask("activity", located.reference.clone()).await?;
        let diff = if wants("diff") {
            let fields = match &cursor {
                Some(ReadCursor::Diff(at)) => json!({ "cursor": at }),
                _ => json!({}),
            };
            Some(self.ask("diff", located.with(fields)).await?)
        } else {
            None
        };
        if let Some(ReadCursor::Artifacts { head_sha, .. }) = &cursor
            && head_sha.as_deref() != detail["headSha"].as_str()
        {
            return Err(invalid_cursor());
        }
        let selector = match &cursor {
            None => input.get("artifact"),
            Some(ReadCursor::Artifacts { artifact, .. }) => artifact.as_ref(),
            _ => None,
        };
        let artifacts = if wants("artifacts") || selector.is_some() {
            let page = match &cursor {
                Some(ReadCursor::Artifacts { page, .. }) => *page,
                _ => 1,
            };
            self.artifacts(&located, &detail, page, selector).await?
        } else {
            None
        };

        let wants_threads = wants("threads");
        let wants_comments = wants("comments");
        let page = (wants_threads || wants_comments).then(|| match &cursor {
            Some(ReadCursor::Conversation {
                threads, comments, ..
            }) => conversation_page(&activity, *threads, *comments, include_resolved),
            _ => conversation_page(
                &activity,
                wants_threads.then_some(0),
                wants_comments.then_some(0),
                include_resolved,
            ),
        });

        let unresolved = items(&activity, "reviewThreads");
        let unresolved = unresolved.iter().filter(|it| it["isResolved"] != true);
        let mut result = Value::Object(located.identity());
        let copied = |result: &mut Value, key: &str| {
            result[key] = detail.get(key).cloned().unwrap_or(Value::Null);
        };
        for key in ["title", "state", "isDraft"] {
            copied(&mut result, key);
        }
        if let Some(visibility) = detail.get("visibility") {
            result["visibility"] = visibility.clone();
        }
        result["author"] = login(&detail["author"]);
        for key in [
            "headBranch",
            "baseBranch",
            "headSha",
            "mergeability",
            "behindBy",
            "autoMergeEnabled",
        ] {
            copied(&mut result, key);
        }
        result["checks"] = checks_summary(items(&detail, "checks"));
        result["unresolvedThreads"] = unresolved.count().into();
        if activity["reviewThreadsTruncated"] == true {
            result["unresolvedThreadsTruncated"] = true.into();
        }
        if wants("body") {
            copied(&mut result, "body");
        }
        if wants("checks") {
            result["checkRuns"] = detail["checks"].clone();
        }
        if let Some(artifacts) = artifacts {
            result["artifacts"] = artifacts;
        }
        if let Some((threads, comments, next)) = page {
            let mut conversation = json!({});
            if wants_threads {
                let mut shown = Vec::new();
                for thread in threads {
                    shown.push(self.review_thread(&located, thread).await?);
                }
                conversation["reviewThreads"] = shown.into();
            }
            if wants_comments {
                let comments = comments.into_iter().map(|comment| {
                    let mut out = said(comment);
                    out["id"] = comment["id"].clone();
                    out["kind"] = comment["kind"].clone();
                    out["path"] = comment["path"].clone();
                    out["reviewState"] = comment["reviewState"].clone();
                    out
                });
                conversation["comments"] = comments.collect::<Vec<_>>().into();
            }
            let truncated = (wants_comments && activity["commentsTruncated"] == true)
                || (wants_threads && activity["reviewThreadsTruncated"] == true);
            conversation["truncated"] = truncated.into();
            conversation["nextCursor"] = next.map(|next| encode_cursor(&next)).into();
            result["conversation"] = conversation;
        }
        if let Some(diff) = diff {
            let next = diff["nextCursor"].as_str();
            result["diff"] = json!({
                "patch": diff["patch"],
                "truncated": diff["truncated"],
                "nextCursor": next.map(|next| encode_cursor(&json!({ "diff": next }))),
            });
        }
        Ok(result)
    }

    /// One review thread with its comments past the first page, when the host
    /// pages them.
    async fn review_thread(&self, located: &Located, thread: &Value) -> Result<Value, ToolError> {
        let mut comments: Vec<Value> = items(thread, "comments").iter().map(said).collect();
        let mut cursor = thread["nextCommentsCursor"].as_str().map(str::to_owned);
        let actions = self.actions()?;
        for _ in 0..THREAD_COMMENT_PAGES {
            let Some(at) = cursor.clone() else {
                break;
            };
            let input = located.with(json!({ "threadId": thread["id"], "cursor": at }));
            let Ok(read) = actions.pull_requests("threadComments", input).await else {
                break;
            };
            comments.extend(items(&read, "comments").iter().map(said));
            cursor = read["nextCursor"].as_str().map(str::to_owned);
        }
        let mut out = picked(thread, &["id", "path", "line", "isResolved", "isOutdated"]);
        out["comments"] = comments.into();
        out["moreComments"] = cursor.is_some().into();
        Ok(out)
    }

    async fn artifacts(
        &self,
        located: &Located,
        detail: &Value,
        page: u64,
        selector: Option<&Value>,
    ) -> Result<Option<Value>, ToolError> {
        if detail["capabilities"]["artifacts"] != true || detail["provider"] != "github" {
            return Ok(None);
        }
        let input = located.with(json!({ "headSha": detail["headSha"], "page": page }));
        let reports = match self.actions()?.pull_requests("artifacts", input).await {
            Ok(reports) => reports,
            Err(error) => {
                return if no_artifacts(&error) {
                    Ok(None)
                } else {
                    Err(forge(message_of(&error)))
                };
            }
        };
        if reports.is_null() {
            return Ok(None);
        }
        let mut rows: Vec<&Value> = items(&reports, "items").iter().collect();
        if let Some(selector) = selector {
            let named = |item: &&Value| item["number"] == *selector || item["name"] == *selector;
            rows = rows.into_iter().find(named).into_iter().collect();
        }
        let shown: Vec<Value> = rows
            .iter()
            .map(|item| {
                let mut out = picked(item, &["number", "name", "type", "commitSha", "updatedAt"]);
                if selector.is_some() {
                    out["body"] = item["body"].clone();
                    if item["truncated"] == true {
                        out["truncated"] = true.into();
                    }
                }
                out
            })
            .collect();
        let more = reports["hasNextPage"] == true && (selector.is_none() || shown.is_empty());
        let next = more.then(|| {
            let mut next = json!({ "artifacts": page + 1 });
            if let Some(selector) = selector {
                next["artifact"] = selector.clone();
            }
            if let Some(head) = detail["headSha"].as_str() {
                next["headSha"] = head.into();
            }
            encode_cursor(&next)
        });
        Ok(Some(json!({ "items": shown, "nextCursor": next })))
    }

    async fn logs(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        let located = self.locate(caller, input).await?;
        let lines = input.get("tailLines").and_then(Value::as_u64);
        let mut asked = located.with(json!({ "tailLines": lines.unwrap_or(200) }));
        if let Some(check) = id_argument(input, "check") {
            asked["check"] = check.into();
        }
        let checks = self.ask("checkLogs", asked).await?;
        let mut result = located.identity();
        result.insert("checks".to_owned(), checks);
        Ok(Value::Object(result))
    }

    async fn rerun(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        let located = self.locate(caller, input).await?;
        let mut asked = located.with(json!({}));
        if let Some(check) = id_argument(input, "check") {
            asked["check"] = check.into();
        }
        let checks = self.ask("rerunChecks", asked).await?;
        self.reopen_watch(caller, &checks).await;
        let mut result = located.identity();
        result.insert("checks".to_owned(), checks);
        Ok(Value::Object(result))
    }

    /// A watch of this thread that knows its checks no longer does, once some
    /// run again. A failure does not undo the rerun.
    async fn reopen_watch(&self, caller: &Arc<Caller>, checks: &Value) {
        let rerun = checks.as_array().into_iter().flatten();
        if !rerun.clone().any(|check| check["rerun"] == true) {
            return;
        }
        let Ok(thread) = self.own_thread(caller).await else {
            return;
        };
        let answered = pull_request_links(&thread).iter().any(|link| {
            link.watch
                .as_ref()
                .and_then(Option::as_ref)
                .is_some_and(|watch| watch.checks_pending.is_some())
        });
        let Some(dispatcher) = self.services.dispatcher.get().filter(|_| answered) else {
            return;
        };
        let uuid = self.services.env.get().uuids.v4();
        let command_id = format!("server:mcp-ci-rerun-checks:{}:{uuid}", thread.id);
        let Ok(command_id) = CommandId::new(command_id) else {
            return;
        };
        let command = InternalCommand::ThreadPullRequestWatchChecksReopen {
            command_id,
            thread_id: thread.id.clone(),
            after_push: false,
        };
        let done = dispatcher
            .dispatch(command.into(), Default::default())
            .await;
        if let Err(error) = done {
            tracing::warn!(thread = %thread.id, error = %error, "a rerun did not reach the watch");
        }
    }

    async fn respond(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        let body = id_argument(input, "body");
        let thread = id_argument(input, "reviewThreadId");
        let resolved = input.get("resolved").and_then(Value::as_bool);
        if body.is_none() && (thread.is_none() || resolved.is_none()) {
            return Err(nothing_to_do("Pass body, or reviewThreadId with resolved."));
        }
        if thread.is_none() && resolved.is_some() {
            return Err(nothing_to_do("resolved needs reviewThreadId."));
        }
        let located = self.locate(caller, input).await?;
        if let Some(body) = body {
            match thread {
                None => {
                    let asked = located.with(json!({ "body": body }));
                    self.ask("comment", asked).await?;
                }
                Some(thread) => {
                    let asked = located.with(json!({ "threadId": thread, "body": body }));
                    self.ask("replyToThread", asked).await?;
                }
            }
        }
        if let (Some(thread), Some(resolved)) = (thread, resolved) {
            let asked = located.with(json!({ "threadId": thread, "resolved": resolved }));
            let answer = self
                .actions()?
                .pull_requests("setThreadResolution", asked)
                .await;
            if let Err(error) = answer {
                let why = message_of(&error);
                // A retry with the body would post the reply twice.
                return Err(forge(match body {
                    None => why,
                    Some(_) => format!(
                        "The reply was posted, but setting resolved failed: {why} Retry without body."
                    ),
                }));
            }
        }
        let mut result = located.identity();
        result.insert("replied".to_owned(), body.is_some().into());
        result.insert("resolved".to_owned(), json!(resolved));
        Ok(Value::Object(result))
    }

    async fn review(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        let verdict = id_argument(input, "verdict").unwrap_or_default();
        let head = id_argument(input, "expectedHeadSha");
        if verdict == "approve" && head.is_none() {
            return Err(forge(
                "Approving needs expectedHeadSha: the headSha pull_request_read reported for the commits you reviewed.",
            ));
        }
        let located = self.locate(caller, input).await?;
        let comments = input.get("comments").and_then(Value::as_array);
        let comments = self
            .line_comments(&located, comments.map(Vec::as_slice).unwrap_or_default())
            .await?;
        let body = input
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let mut asked = located.with(json!({
            "verdict": verdict,
            "body": body,
            "comments": comments,
        }));
        if let Some(head) = head {
            asked["expectedHeadSha"] = head.into();
        }
        self.ask("submitReview", asked).await?;
        Ok(Value::Object(located.identity()))
    }

    /// Line comments placed by the diff, which says whether each line was
    /// added, removed or kept (`reviewComments`).
    async fn line_comments(
        &self,
        located: &Located,
        comments: &[Value],
    ) -> Result<Vec<Value>, ToolError> {
        let line = |comment: &'_ Value, key: &str| comment[key].as_u64();
        let new = |comment: &Value| comment["side"].as_str() != Some("old");
        let mut placed: Vec<Option<Value>> = vec![None; comments.len()];
        // Comments whose end line some page showed, so a failure names the
        // line that is missing.
        let mut shown = vec![false; comments.len()];
        let mut cursor: Option<Value> = None;
        for _ in 0..REVIEW_DIFF_PAGES {
            if placed.iter().all(Option::is_some) {
                break;
            }
            let mut asked = located.with(json!({}));
            if let Some(cursor) = &cursor {
                asked["cursor"] = cursor.clone();
            }
            let diff = self.ask("diff", asked).await?;
            let wanted: Vec<Line<'_>> = comments
                .iter()
                .zip(&placed)
                .filter(|(_, placed)| placed.is_none())
                .flat_map(|(comment, _)| {
                    let path = comment["path"].as_str().unwrap_or_default();
                    let new = new(comment);
                    [line(comment, "line"), line(comment, "startLine")]
                        .into_iter()
                        .flatten()
                        .map(move |line| Line { path, line, new })
                })
                .collect();
            let found = positions(diff["patch"].as_str().unwrap_or_default(), &wanted);
            for (at, comment) in comments.iter().enumerate() {
                if placed[at].is_some() {
                    continue;
                }
                let path = comment["path"].as_str().unwrap_or_default();
                let place = |number: u64| {
                    found.get(&Line {
                        path,
                        line: number,
                        new: new(comment),
                    })
                };
                let Some(end) = line(comment, "line").and_then(place) else {
                    continue;
                };
                shown[at] = true;
                let start = line(comment, "startLine").map(place);
                if start == Some(None) {
                    continue;
                }
                let mut draft = json!({ "path": path, "position": end.position });
                if let Some(old) = &end.old_path {
                    draft["oldPath"] = old.clone().into();
                }
                if let Some(Some(start)) = start {
                    draft["startPosition"] = start.position.clone();
                }
                draft["body"] = comment["body"].clone();
                placed[at] = Some(draft);
            }
            if diff["nextCursor"].is_null() {
                break;
            }
            cursor = Some(diff["nextCursor"].clone());
        }
        if let Some(at) = placed.iter().position(Option::is_none) {
            let missing = &comments[at];
            let number = line(missing, "startLine")
                .filter(|_| shown[at])
                .or_else(|| line(missing, "line"))
                .unwrap_or_default();
            return Err(forge(format!(
                "{} line {number} ({} side) is not in this PR's diff. Comment on a changed line or one shown around it.",
                missing["path"].as_str().unwrap_or_default(),
                if new(missing) { "new" } else { "old" },
            )));
        }
        Ok(placed.into_iter().flatten().collect())
    }

    async fn merge(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        let located = self.locate(caller, input).await?;
        let mut stack = None;
        if input.get("stack").and_then(Value::as_bool) == Some(true) {
            let lands = located.reference.clone();
            let lands = self.actions()?.pull_requests("mergeLandsStack", lands);
            if !matches!(lands.await, Ok(Value::Bool(true))) {
                stack = Some(self.stack_scope(&located, input).await?);
            }
        }
        let auto = input.get("auto").and_then(Value::as_bool) == Some(true);
        let mut asked = located.with(json!({
            "action": if auto { "enable-auto-merge" } else { "merge" },
            "expectedHeadSha": id_argument(input, "expectedHeadSha"),
        }));
        if let Some(method) = id_argument(input, "method") {
            asked["mergeMethod"] = method.into();
        }
        let covered = stack
            .as_ref()
            .map(|(stack, drafts)| covered(stack, drafts, auto));
        if let (Some(asked), Some((Value::Object(stack), _))) = (asked.as_object_mut(), stack) {
            asked.extend(stack);
        }
        self.ask("runAction", asked).await?;
        // The host has acted by now, so a failed read is not a failed merge: an
        // error here would invite a second merge.
        let after = located.with(json!({ "allowStale": false }));
        let after = self.actions()?.pull_requests("summary", after).await;
        let mut result = located.identity();
        match after {
            Ok(after) => {
                result.insert("state".to_owned(), after["state"].clone());
            }
            Err(error) => {
                let (done, again) = if auto {
                    ("Auto-merge is on", "enable it")
                } else {
                    ("The host accepted the merge", "merge")
                };
                result.insert("state".to_owned(), Value::Null);
                result.insert(
                    "note".to_owned(),
                    format!(
                        "{done}, but reading the PR afterwards failed: {} Do not {again} again. pull_request_read shows its state.",
                        message_of(&error)
                    )
                    .into(),
                );
            }
        }
        if let Some(covered) = covered {
            let note = match result.get("note").and_then(Value::as_str) {
                Some(note) => format!("{note} {covered}"),
                None => covered,
            };
            result.insert("note".to_owned(), note.into());
        }
        Ok(Value::Object(result))
    }

    /// What merges a pull request together with the open ones below it
    /// (`stackMergeScope`): the stack and the head of every layer that would
    /// land. The merge is refused if one differs from this read. Only the
    /// target's head can be one the caller saw (`expectedHeadSha`); those below
    /// are talia's own read, as upstream's, so the result names them. Beside
    /// what is sent stand the numbers of the draft layers, for that note only.
    async fn stack_scope(
        &self,
        located: &Located,
        input: &Map<String, Value>,
    ) -> Result<(Value, Vec<Value>), ToolError> {
        let read = || self.ask("freshStack", located.reference.clone());
        let mut stack = read().await?;
        let expected = id_argument(input, "expectedHeadSha");
        if stack.is_null() {
            let link = located.with(json!({ "expectedHeadSha": expected }));
            let linked = self.ask("linkStack", link).await?;
            if !linked.is_null() {
                stack = read().await?;
            }
        }
        let number = located.target.key.number;
        let layers = stack["layers"].as_array().map_or(&[][..], Vec::as_slice);
        let Some(end) = layers.iter().position(|layer| layer["number"] == number) else {
            return Err(forge(format!(
                "PR #{number} has no open PR below it to stack with, or this host has no native stacks. Merge it without stack."
            )));
        };
        let mut heads = Vec::new();
        let (mut drafts, mut moved) = (Vec::new(), false);
        for layer in &layers[..=end] {
            if layer["state"] == "merged" {
                continue;
            }
            if layer["isDraft"] == true {
                drafts.push(layer["number"].clone());
            }
            let read = layer["headSha"].as_str();
            let head = match expected {
                Some(expected) if layer["number"] == number => {
                    let named = read.filter(|head| names(expected, head));
                    moved = named.is_none();
                    Some(named.unwrap_or(expected))
                }
                _ => read,
            };
            let Some(head) = head else {
                return Err(forge(format!(
                    "The host did not report PR #{}'s head, so the stack cannot be pinned. Try again.",
                    layer["number"]
                )));
            };
            heads.push(json!({ "number": layer["number"], "headSha": head }));
        }
        // GitHub's list of stacks, which the merge is checked against, leaves
        // drafts out. A moved head is for the merge to refuse, which says so
        // first. GitCafe is sent a draft too and decides itself, as upstream
        // sends it.
        let host = located.target.key.host.as_str();
        let cafe = matches!(host, "git.cafe" | "staging.git.cafe");
        if !drafts.is_empty() && !moved && !cafe {
            return Err(forge(
                "Pull request operation runAction failed: This operation is not supported for this stack.",
            ));
        }
        let sent = json!({ "stackNumber": stack["number"], "expectedStackHeads": heads });
        Ok((sent, drafts))
    }

    async fn update(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        self.writer(caller).await?;
        const FIELDS: [&str; 7] = [
            "title",
            "body",
            "ready",
            "state",
            "addLabels",
            "removeLabels",
            "requestReviewers",
        ];
        if FIELDS.iter().all(|field| !input.contains_key(*field)) {
            return Err(nothing_to_do(
                "Pass title, body, ready, state, addLabels, removeLabels, or requestReviewers.",
            ));
        }
        let located = self.locate(caller, input).await?;
        let title = id_argument(input, "title");
        let body = input.get("body");
        if title.is_some() || body.is_some() {
            let mut fields = Map::new();
            if let Some(title) = title {
                fields.insert("title".into(), title.into());
            }
            if let Some(body) = body {
                fields.insert("body".into(), body.clone());
            }
            self.ask("update", located.with(fields.into())).await?;
        }
        for (field, applied) in [("addLabels", true), ("removeLabels", false)] {
            if input.contains_key(field) {
                let labels = trimmed(input, field);
                let fields = json!({ "labels": labels, "applied": applied });
                self.ask("setLabels", located.with(fields)).await?;
            }
        }
        if input.contains_key("requestReviewers") {
            let mut reviewers = Vec::new();
            for name in trimmed(input, "requestReviewers") {
                reviewers.push(self.reviewer(&located, &name).await?);
            }
            let fields = json!({ "reviewers": reviewers, "requested": true });
            self.ask("requestReviewers", located.with(fields)).await?;
        }
        if let Some(ready) = input.get("ready").and_then(Value::as_bool) {
            let action = if ready { "ready" } else { "draft" };
            self.ask("runAction", located.with(json!({ "action": action })))
                .await?;
        }
        if let Some(state) = input.get("state").and_then(Value::as_str) {
            let action = if state == "closed" { "close" } else { "reopen" };
            self.ask("runAction", located.with(json!({ "action": action })))
                .await?;
        }
        Ok(located.identity().into())
    }

    /// A login or org/team, matched to the host's own reviewer id.
    async fn reviewer(&self, located: &Located, name: &str) -> Result<Value, ToolError> {
        let found = self
            .ask("reviewerCandidates", located.with(json!({ "query": name })))
            .await?;
        let wanted = js::to_lower_case(name);
        let is = |value: &Value| {
            value
                .as_str()
                .is_some_and(|it| js::to_lower_case(it) == wanted)
        };
        let matched = items(&found, "candidates")
            .iter()
            .find(|candidate| is(&candidate["login"]) || is(&candidate["id"]));
        match matched {
            Some(candidate) => Ok(picked(candidate, &["id", "kind"])),
            None => Err(forge(format!(
                "No reviewer named {name} can be requested on this PR."
            ))),
        }
    }

    async fn run(
        &self,
        caller: &Arc<Caller>,
        input: &Map<String, Value>,
    ) -> Result<Value, ToolError> {
        match self.which {
            Which::Create => self.create(caller, input).await,
            Which::Logs => self.logs(caller, input).await,
            Which::Rerun => self.rerun(caller, input).await,
            Which::Merge => self.merge(caller, input).await,
            Which::Respond => self.respond(caller, input).await,
            Which::Review => self.review(caller, input).await,
            Which::List => self.list(caller, input).await,
            Which::Read => self.read(caller, input).await,
            Which::Update => self.update(caller, input).await,
        }
    }
}

/// The strings of a list argument, trimmed.
fn trimmed(input: &Map<String, Value>, key: &str) -> Vec<String> {
    let list = items_of(input, key);
    list.iter().map(|it| js::trim(it).to_owned()).collect()
}

fn items_of<'a>(input: &'a Map<String, Value>, key: &str) -> Vec<&'a str> {
    let list = input.get(key).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

#[async_trait]
impl Tool for ForgeTool {
    fn is_available(&self) -> bool {
        self.actions.get().is_some()
            && (!matches!(self.which, Which::Create) || self.opener.get().is_some())
    }

    async fn call(&self, call: ToolCall) -> Result<ToolOutput, ToolError> {
        let result = self.run(&call.caller, &call.arguments).await?;
        Ok(output(self.which.name(), &result))
    }
}

/// Whether a pull request is shown without its artifacts after this failure.
fn no_artifacts(error: &Value) -> bool {
    let reason = error["reason"].as_str();
    matches!(reason, Some("not-found" | "provider-unsupported")) || error["forbidden"] == true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_artifacts_do_not_fail_the_read() {
        for skipped in [
            json!({ "reason": "not-found" }),
            json!({ "forbidden": true }),
        ] {
            assert!(no_artifacts(&skipped), "{skipped}");
        }
        assert!(!no_artifacts(
            &json!({ "detail": "GitHub returned HTTP 500." })
        ));
    }
}
