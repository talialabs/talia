//! The commands that say which pull requests a thread has
//! (`dispatchThreadMutation`, `Orchestrator.ts`).

use async_trait::async_trait;
use talia_app::Want;
use talia_contracts::{
    OrchestrationV2CommandThreadPullRequestLink as LinkCommand,
    OrchestrationV2CommandThreadPullRequestLinkSync as SyncCommand,
    OrchestrationV2CommandThreadPullRequestSync as BranchCommand, ThreadLinkedPullRequest,
    ThreadPullRequestLinkSource as Source, TrimmedNonEmptyString,
};
use talia_fold::{PullRequestKey, legacy_pull_request_key, pull_request_key, pull_request_links};
use talia_kernel::{
    CommandHandler, Decide, DispatchError, EventSink, ProjectFolders, ReadError, cause,
};
use talia_model::{
    ClientCommand, Command, EventBody, EventDraft, InternalCommand, PullRequestLink, Thread,
    ThreadId, Timestamp,
};

use crate::watch::commands::{self, synced};

/// The commands this handler decides.
pub(crate) const TYPES: [&str; 7] = [
    "thread.pull-request.watch",
    "thread.pull-request-watch.sync",
    "thread.pull-request-watch.checks-reopen",
    "thread.pull-request.link",
    "thread.pull-request.unlink",
    "thread.pull-request-link.sync",
    "thread.pull-request.sync",
];

/// Decides [`TYPES`].
pub struct PullRequestCommands {
    projects: Want<dyn ProjectFolders>,
    events: Want<dyn EventSink>,
}

impl PullRequestCommands {
    /// Both are asked only by `thread.pull-request.sync`.
    pub fn new(projects: Want<dyn ProjectFolders>, events: Want<dyn EventSink>) -> Self {
        Self { projects, events }
    }
}

#[async_trait]
impl CommandHandler for PullRequestCommands {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let client = match command {
            Command::Client(client) => client,
            Command::Internal(internal) => return self.internal(cx, command, internal).await,
            Command::InterruptEvenIfSettled(_) => return Err(unbuilt(cx, command)),
        };
        let thread_id = command.thread_id().clone();
        let thread = load_thread(cx, &thread_id).await?;
        if thread.deleted_at.is_some() {
            return Err(refuse(
                cx,
                command,
                format!("Thread {thread_id} is deleted."),
            ));
        }
        let now = cx.now();
        match client.as_ref() {
            ClientCommand::ThreadPullRequestLink(wanted) => {
                let updated = link(&thread, wanted, now).map_err(|why| refuse(cx, command, why))?;
                synced(cx, updated.unwrap_or(thread), now);
            }
            ClientCommand::ThreadPullRequestUnlink(unwanted) => {
                let key =
                    pull_request_key(&unwanted.host, &unwanted.repository, unwanted.number, None);
                let updated = unlink(&thread, &key, now);
                synced(cx, updated.unwrap_or(thread), now);
            }
            ClientCommand::ThreadPullRequestLinkSync(state) => {
                let updated = sync_link(&thread, state).map_err(|why| refuse(cx, command, why))?;
                if let Some(updated) = updated {
                    let key = pull_request_key(&state.host, &state.repository, state.number, None);
                    let found = pull_request_links(&updated)
                        .into_iter()
                        .find(|link| key_of(link) == key);
                    if let Some(found) = found {
                        let body = EventBody::ThreadPullRequestLinkUpdated(Box::new(found));
                        cx.emit(
                            EventDraft::new(thread_id, now, body)
                                .instance(updated.provider_instance_id.clone()),
                        );
                    }
                }
            }
            ClientCommand::ThreadPullRequestWatch(wanted) => {
                commands::decide_watch(cx, command, wanted, &thread).await?;
            }
            ClientCommand::ThreadPullRequestSync(found) => {
                self.may_sync(cx, command, found, &thread).await?;
                let updated = sync_branch(thread, found, now);
                synced(cx, updated, now);
            }
            _ => return Err(unbuilt(cx, command)),
        }
        Ok(())
    }
}

impl PullRequestCommands {
    /// The commands only the server issues: what it read of watches.
    async fn internal(
        &self,
        cx: &mut Decide<'_>,
        command: &Command,
        internal: &InternalCommand,
    ) -> Result<(), DispatchError> {
        let thread = load_thread(cx, command.thread_id()).await?;
        if thread.deleted_at.is_some() {
            let why = format!("Thread {} is deleted.", thread.id);
            return Err(refuse(cx, command, why));
        }
        match internal {
            InternalCommand::ThreadPullRequestWatchSync {
                reading,
                others,
                wake,
                ..
            } => {
                commands::decide_sync(cx, command, reading, others, wake.as_deref(), &thread).await
            }
            InternalCommand::ThreadPullRequestWatchChecksReopen { after_push, .. } => {
                let now = cx.now();
                if let Some(next) = commands::reopen(&thread, *after_push, now) {
                    synced(cx, next, now);
                }
                Ok(())
            }
            _ => Err(unbuilt(cx, command)),
        }
    }

    /// What was looked up outside the decision is written only if nothing it
    /// was looked up from has changed since.
    async fn may_sync(
        &self,
        cx: &Decide<'_>,
        command: &Command,
        found: &BranchCommand,
        thread: &Thread,
    ) -> Result<(), DispatchError> {
        let id = &thread.id;
        if thread.archived_at.is_some() {
            return Err(refuse(cx, command, format!("Thread {id} is archived.")));
        }
        let Some(projects) = self.projects.get() else {
            return Err(unbuilt(cx, command));
        };
        let root = projects
            .workspace_root(&found.project_id)
            .await
            .map_err(|error| cx.fail(command, error))?;
        // A replacement rewrites the links, which the expected fields do not
        // capture.
        let replaced_since = match value(&found.linked_pull_request) {
            None => false,
            Some(_) => {
                let Some(events) = self.events.get() else {
                    return Err(unbuilt(cx, command));
                };
                let latest = events.latest_sequence(Some(id)).await.map_err(|error| {
                    DispatchError::Projection {
                        thread_id: id.clone(),
                        cause: Some(cause(error)),
                    }
                })?;
                u64::try_from(latest).is_ok_and(|latest| latest > found.snapshot_sequence)
            }
        };
        let expected = &found.expected;
        let unchanged = root.as_deref() == Some(expected.workspace_root.as_str())
            && !replaced_since
            && thread.project_id == found.project_id
            && thread.branch == expected.branch
            && thread.worktree_path.as_deref() == expected.worktree_path.as_deref()
            && value(&thread.linked_pull_request) == expected.linked_pull_request.as_ref()
            && value(&thread.branch_pull_request) == expected.branch_pull_request.as_ref();
        if unchanged {
            return Ok(());
        }
        let why = format!("Thread {id} changed before pull request discovery.");
        Err(refuse(cx, command, why))
    }
}

/// The thread with the link added, or `None` when it stays as it is.
fn link(thread: &Thread, wanted: &LinkCommand, now: Timestamp) -> Result<Option<Thread>, String> {
    let key = pull_request_key(
        &wanted.host,
        &wanted.repository,
        wanted.number,
        Some(&wanted.url),
    );
    let links = pull_request_links(thread);
    let existing = links.iter().find(|link| key_of(link) == key);
    let link = match existing {
        Some(existing) => {
            let undismisses = existing.source == Source::StackDismissed
                && !matches!(wanted.source, Source::Stack | Source::StackDismissed);
            if !undismisses {
                return Ok(None);
            }
            let mut link = existing.clone();
            link.source = wanted.source;
            // Restoring a dismissed link links it anew.
            link.linked_at = now.to_string();
            link.url = wanted.url.clone();
            if value(&wanted.repository_web_url).is_some() {
                link.repository_web_url = wanted.repository_web_url.clone();
            }
            link
        }
        None => {
            // A synced link carries the host's URL, whose path can give
            // another key for the same pull request.
            let by_url = |link: &PullRequestLink| {
                link.source != Source::StackDismissed && link.url == wanted.url
            };
            if links.iter().any(by_url) {
                return Ok(None);
            }
            let mut link = fresh(&key, wanted.url.clone(), wanted.source, now)?;
            // `null` in a command is the same as leaving it out.
            link.repository_web_url = wanted.repository_web_url.clone().filter(Option::is_some);
            link
        }
    };

    // A link hides the branch's pull request, so the first one keeps it: always
    // when the user links, and for one opened here when it is in another
    // repository.
    let mut kept = None;
    if let Some(branch) = value(&thread.branch_pull_request) {
        let branch_key = legacy_pull_request_key(&branch.repository, branch.number, &branch.url);
        let keeps = wanted.source == Source::Manual
            || (wanted.source == Source::Created
                && (branch_key.host != key.host || branch_key.repository != key.repository));
        let visible = links
            .iter()
            .any(|link| link.source != Source::StackDismissed);
        let normal = normal(&branch_key);
        if keeps && !visible && normal != key && !links.iter().any(|link| key_of(link) == normal) {
            kept = Some(fresh(&branch_key, branch.url.clone(), Source::Manual, now)?);
        }
    }
    let mut next: Vec<PullRequestLink> = kept.into_iter().collect();
    next.extend(links.iter().filter(|link| key_of(link) != key).cloned());
    next.push(link);
    Ok(Some(with_links(thread, next, now)))
}

/// Every unlinked pull request leaves a tombstone, so that neither stack sync
/// nor the branch brings it back.
fn unlink(thread: &Thread, key: &PullRequestKey, now: Timestamp) -> Option<Thread> {
    let links = pull_request_links(thread);
    let existing = links.iter().position(|link| key_of(link) == *key)?;
    let (mut links, at) = fold_duplicates(links, existing);
    let link = &mut links[at];
    end_watch(link);
    link.source = Source::StackDismissed;
    link.snapshot = None;
    link.stack = None;
    link.review_target = None;
    Some(with_links(thread, links, now))
}

/// What the host says about a linked pull request.
fn sync_link(thread: &Thread, state: &SyncCommand) -> Result<Option<Thread>, String> {
    let key = pull_request_key(&state.host, &state.repository, state.number, None);
    let links = pull_request_links(thread);
    let Some(existing) = links.iter().position(|link| key_of(link) == key) else {
        return Ok(None);
    };
    let (mut links, at) = fold_duplicates(links, existing);
    let link = &mut links[at];
    // An older spelling of the key takes the canonical one.
    link.host = non_empty(&key.host)?;
    link.repository = non_empty(&key.repository)?;
    if let Some(Some(url)) = &state.url {
        link.url = url.clone();
    }
    link.snapshot = Some(state.snapshot.clone());
    link.stack = state.stack.clone();
    // Not a change the user made: the thread keeps its place.
    let updated_at = thread.updated_at;
    Ok(Some(with_links(thread, links, updated_at)))
}

fn with_links(thread: &Thread, links: Vec<PullRequestLink>, updated_at: Timestamp) -> Thread {
    let mut next = thread.clone();
    let still_linked = value(&thread.linked_pull_request).filter(|linked| {
        let key = normal(&legacy_key_of(linked));
        links
            .iter()
            .any(|link| link.source != Source::StackDismissed && key_of(link) == key)
    });
    next.linked_pull_request = Some(still_linked.cloned());
    next.pull_requests = Some(Some(links));
    next.updated_at = updated_at;
    next
}

/// The pull request of the thread's branch, and with it the one link older
/// clients keep. The thread keeps its place in the list.
fn sync_branch(mut thread: Thread, found: &BranchCommand, now: Timestamp) -> Thread {
    if let Some(linked) = value(&found.linked_pull_request) {
        let replaced: Vec<PullRequestKey> = value(&thread.linked_pull_request)
            .into_iter()
            .chain([linked])
            .map(|linked| normal(&legacy_key_of(linked)))
            .collect();
        let mut links: Vec<PullRequestLink> = pull_request_links(&thread)
            .into_iter()
            .filter(|link| !replaced.contains(&key_of(link)))
            .collect();
        links.extend(legacy_link(&thread, linked, now));
        thread.linked_pull_request = Some(Some(linked.clone()));
        thread.pull_requests = Some(Some(links));
    }
    thread.branch_pull_request = Some(found.branch_pull_request.clone());
    thread
}

/// The link that stands for a thread's one linked pull request
/// (`legacyPullRequestLink`).
fn legacy_link(
    thread: &Thread,
    linked: &ThreadLinkedPullRequest,
    now: Timestamp,
) -> Option<PullRequestLink> {
    let key = legacy_key_of(linked);
    let wanted = normal(&key);
    let existing = pull_request_links(thread)
        .into_iter()
        .find(|link| key_of(link) == wanted);
    let mut link = fresh(&key, linked.url.clone(), Source::Manual, now).ok()?;
    if let Some(existing) = existing {
        link.repository_web_url = existing.repository_web_url;
        match existing.watch {
            Some(watch) => link.watch = Some(watch),
            None => link.ended_watch = existing.ended_watch.filter(Option::is_some),
        }
    }
    Some(link)
}

/// A link the host has said nothing about yet.
pub(crate) fn fresh(
    key: &PullRequestKey,
    url: TrimmedNonEmptyString,
    source: Source,
    now: Timestamp,
) -> Result<PullRequestLink, String> {
    Ok(PullRequestLink {
        host: non_empty(&key.host)?,
        repository: non_empty(&key.repository)?,
        number: key.number,
        url,
        repository_web_url: None,
        source,
        review_target: None,
        linked_at: now.to_string(),
        snapshot: None,
        stack: None,
        watch: None,
        ended_watch: None,
    })
}

/// Links stored before a key had one spelling can name one pull request twice.
/// One link stands for all of them in the first one's place
/// (`foldDuplicatesInto`). Returns where it is.
fn fold_duplicates(
    mut links: Vec<PullRequestLink>,
    existing: usize,
) -> (Vec<PullRequestLink>, usize) {
    let key = key_of(&links[existing]);
    let group: Vec<usize> = std::iter::once(existing)
        .chain((0..links.len()).filter(|&at| at != existing && key_of(&links[at]) == key))
        .collect();
    if group.len() == 1 {
        return (links, existing);
    }
    // A visible one if any is, keeping a watch any of them holds.
    let kept = group
        .iter()
        .copied()
        .find(|&at| links[at].source != Source::StackDismissed)
        .unwrap_or(existing);
    let watch = match &links[kept].watch {
        Some(Some(watch)) => Some(Some(watch.clone())),
        _ => group.iter().find_map(|&at| links[at].watch.clone()),
    };
    let mut survivor = links[kept].clone();
    if watch != survivor.watch {
        match watch {
            Some(watch) => {
                survivor.watch = Some(watch);
                survivor.ended_watch = None;
            }
            None => end_watch(&mut survivor),
        }
    }
    links[existing] = survivor;
    for &at in group[1..].iter().rev() {
        links.remove(at);
    }
    // The first of the group comes before all its duplicates.
    (links, existing)
}

/// A watch that ends is remembered (`withPullRequestWatch` with none).
pub(crate) fn end_watch(link: &mut PullRequestLink) {
    let ended = link.ended_watch.take();
    link.ended_watch = match link.watch.take() {
        Some(Some(watch)) => Some(Some(watch)),
        _ => ended,
    };
}

pub(crate) fn key_of(link: &PullRequestLink) -> PullRequestKey {
    pull_request_key(&link.host, &link.repository, link.number, Some(&link.url))
}

/// A key read from a URL or a command, in the spelling keys are compared in.
fn normal(key: &PullRequestKey) -> PullRequestKey {
    pull_request_key(&key.host, &key.repository, key.number, None)
}

fn legacy_key_of(linked: &ThreadLinkedPullRequest) -> PullRequestKey {
    legacy_pull_request_key(&linked.repository, linked.number, &linked.url)
}

fn non_empty(text: &str) -> Result<TrimmedNonEmptyString, String> {
    TrimmedNonEmptyString::new(text.to_owned()).map_err(|error| error.to_string())
}

/// The value of a field that may be absent or `null`.
fn value<T>(field: &Option<Option<T>>) -> Option<&T> {
    field.as_ref().and_then(Option::as_ref)
}

async fn load_thread(cx: &Decide<'_>, thread_id: &ThreadId) -> Result<Thread, DispatchError> {
    let found = cx
        .reads
        .find_thread(thread_id)
        .await
        .and_then(|thread| thread.ok_or_else(|| ReadError::NotFound(thread_id.clone())));
    found.map_err(|error| DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    })
}

fn refuse(cx: &Decide<'_>, command: &Command, why: impl Into<String>) -> DispatchError {
    cx.fail(command, cause(why.into()))
}

fn unbuilt(cx: &Decide<'_>, command: &Command) -> DispatchError {
    let why = format!("{} is not available on this server yet", command.kind());
    refuse(cx, command, why)
}
