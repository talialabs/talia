//! The watcher over a host and threads of our own, with the real decisions:
//! when a thread is woken, that it is woken once, and when a watch ends. What
//! the wakes say is compared with upstream in `src/watch/tests.rs`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_fold::MemoryOverlay;
use talia_kernel::testing::{CountingUuids, FakeReads, UpsertOverlay};
use talia_kernel::{
    CommandHandler, CommandTable, Decide, DispatchError, DispatchOptions, Dispatched, Dispatcher,
    Env, KeyedLocks, Overlay, Reads, ThreadGuard,
};
use talia_model::{
    ClientCommand, Command, CommandId, InternalCommand, Thread, ThreadId, ThreadRecords, TurnItem,
};
use talia_prims::ManualClock;
use talia_pull_requests::{
    Feeds, Fingerprint, PullRequestCommands, ReadFailure, Reason, WatchHost, WatchedThreads,
    Watcher,
};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

const AT: &str = "2023-11-14T22:13:20.000Z";
const NOW: i64 = 1_700_000_000_000;

/// The pull requests as the host has them.
#[derive(Default)]
struct Host {
    details: Mutex<HashMap<u64, Value>>,
    version: AtomicU32,
    broken: AtomicBool,
    /// The conversation, a page at a time.
    pages: Mutex<Vec<Vec<Value>>>,
    /// The time the host gives its answers.
    read_at: Mutex<Option<i64>>,
    /// Where each read of the conversation started.
    asked: Mutex<Vec<Option<String>>>,
    /// A Forgejo, which sends no change events.
    forge: AtomicBool,
    /// A GitLab, which sends none either.
    gitlab: AtomicBool,
    /// It cannot say what moved.
    blind: AtomicBool,
    /// Its fingerprint tells of all a detail read would.
    covers: AtomicBool,
    /// The reads of the checks alone.
    check_reads: AtomicU32,
    /// The times open views were told to read again.
    moves: AtomicU32,
    /// A change the host's feed is to tell of.
    news: Notify,
    /// The feeds followed and not yet ended.
    feeds: AtomicU32,
}

impl Host {
    fn set(&self, number: u64, state: &str, checks: &str) {
        let merged = (state == "merged").then_some(AT);
        let provider = match () {
            () if self.forge.load(Ordering::SeqCst) => "forgejo",
            () if self.gitlab.load(Ordering::SeqCst) => "gitlab",
            () => "github",
        };
        let detail = json!({
            "provider": provider, "number": number, "title": "Watched", "state": state,
            "url": url(number), "headSha": "abc1234def", "baseBranch": "main",
            "headBranch": "feature", "mergeability": "mergeable", "isDraft": false,
            "updatedAt": AT, "mergedAt": merged, "closedAt": merged, "viewer": "agent-user",
            "author": { "login": "agent-user", "name": null, "avatarUrl": null },
            "checks": [{ "name": "lint", "status": checks, "description": null, "url": null }],
        });
        self.details.lock().unwrap().insert(number, detail);
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    fn up(&self) -> Result<(), ReadFailure> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(ReadFailure {
                reason: Reason::Unauthenticated,
                detail: "the host is down".to_owned(),
                operation: "detail",
            });
        }
        Ok(())
    }
}

#[async_trait]
impl WatchHost for Host {
    async fn detail(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.up()?;
        let number = reference["number"].as_u64().unwrap();
        Ok(self.details.lock().unwrap()[&number].clone())
    }

    async fn activity(
        &self,
        _reference: &Value,
        after: Option<&Value>,
    ) -> Result<Value, ReadFailure> {
        self.up()?;
        let after = after.and_then(|after| after["commentsAfter"].as_str());
        self.asked.lock().unwrap().push(after.map(str::to_owned));
        let at: usize = after.map_or(0, |after| after.parse().unwrap());
        let pages = self.pages.lock().unwrap();
        let more = at + 1 < pages.len();
        let mut page = json!({
            "comments": pages.get(at).cloned().unwrap_or_default(),
            "commentsTruncated": more, "reviewThreadsTruncated": false,
            "reviewThreads": [], "commits": [],
        });
        if more {
            page["nextRemarks"] =
                json!({ "commentsAfter": (at + 1).to_string(), "reviewsAfter": null });
        }
        if let Some(read_at) = *self.read_at.lock().unwrap() {
            page["remarksReadAt"] = json!(read_at);
        }
        Ok(page)
    }

    async fn thread_comments(&self, _input: &Value) -> Result<Value, ReadFailure> {
        Ok(json!({ "comments": [], "nextCursor": null, "hasMore": false }))
    }

    async fn fingerprint(&self, _reference: &Value) -> Result<Option<Fingerprint>, ReadFailure> {
        self.up()?;
        // A Forgejo never says.
        if self.blind.load(Ordering::SeqCst) || self.forge.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let version = self.version.load(Ordering::SeqCst).to_string();
        Ok(Some(Fingerprint {
            status: version.clone(),
            remarks: version,
            covers_detail: self.covers.load(Ordering::SeqCst),
        }))
    }

    async fn checks(&self, reference: &Value) -> Result<Value, ReadFailure> {
        self.check_reads.fetch_add(1, Ordering::SeqCst);
        self.detail(reference).await
    }

    async fn invalidate(&self, _reference: &Value) {}

    async fn moved(&self, _reference: &Value) {
        self.moves.fetch_add(1, Ordering::SeqCst);
    }

    async fn changes(
        &self,
        _reference: &Value,
        changed: mpsc::Sender<()>,
        stop: CancellationToken,
    ) {
        self.feeds.fetch_add(1, Ordering::SeqCst);
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                () = self.news.notified() => changed.send(()).await.unwrap(),
            }
        }
        self.feeds.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs the other tasks until `done`.
async fn until(done: impl Fn() -> bool) {
    for _ in 0..10_000 {
        if done() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("it never came");
}

/// One thread, stored, and the engine that changes it.
pub struct Server {
    /// Where the linked pull requests are.
    on: (&'static str, &'static str),
    records: Mutex<ThreadRecords>,
    env: Env,
    clock: ManualClock,
    /// The text of every message the thread was sent.
    told: Arc<Mutex<Vec<String>>>,
    table: CommandTable,
}

/// Takes the message a wake is, in the place of the message commands.
struct Messages(Arc<Mutex<Vec<String>>>);

#[async_trait]
impl CommandHandler for Messages {
    async fn decide(&self, _cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let Command::Client(command) = command else {
            panic!("an internal message: {command:?}");
        };
        let value = serde_json::to_value(command).unwrap();
        assert_eq!(value["type"], "message.dispatch");
        assert_eq!(value["createdBy"], "agent");
        self.0
            .lock()
            .unwrap()
            .push(value["text"].as_str().unwrap().to_owned());
        Ok(())
    }
}

impl Server {
    fn new(numbers: &[u64]) -> Arc<Self> {
        Self::on("github.com", "acme/app", numbers)
    }

    pub fn on(host: &'static str, repository: &'static str, numbers: &[u64]) -> Arc<Self> {
        let links: Vec<Value> = numbers
            .iter()
            .map(|&number| {
                json!({
                    "host": host, "repository": repository, "number": number,
                    "url": url(number), "source": "manual", "linkedAt": AT,
                })
            })
            .collect();
        let thread = json!({
            "createdBy": "user", "creationSource": "web", "id": "thread-1",
            "projectId": "project:1", "title": "A thread", "providerInstanceId": "claude",
            "modelSelection": { "instanceId": "claude", "model": "a-model" },
            "runtimeMode": "full-access", "interactionMode": "default", "branch": null,
            "worktreePath": null, "activeProviderThreadId": null,
            "lineage": {
                "parentThreadId": null, "relationshipToParent": null, "rootThreadId": "thread-1",
            },
            "forkedFrom": null, "createdAt": AT, "updatedAt": AT, "archivedAt": null,
            "settledOverride": null, "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
            "pullRequests": links,
        });
        let told = Arc::new(Mutex::default());
        let mut table = CommandTable::default();
        table.insert("message.dispatch", Arc::new(Messages(Arc::clone(&told))));
        let clock = ManualClock::at(NOW);
        Arc::new(Self {
            on: (host, repository),
            records: Mutex::new(ThreadRecords::of(serde_json::from_value(thread).unwrap())),
            env: Env {
                clock: Arc::new(clock.clone()),
                uuids: Arc::new(CountingUuids::default()),
            },
            clock,
            told,
            table,
        })
    }

    async fn run(&self, command: Command) -> Result<(), DispatchError> {
        let records = self.records.lock().unwrap().clone();
        let reads: Arc<dyn Reads> = Arc::new(FakeReads::with(records));
        let overlay: Arc<dyn Overlay> = Arc::new(UpsertOverlay);
        let lock = KeyedLocks::default()
            .thread(command.thread_id().clone())
            .await;
        let mut cx = Decide::new(&lock, &self.env, &reads, &overlay, &self.table);
        let commands = PullRequestCommands::new(Want::absent(), Want::absent());
        commands.decide(&mut cx, &command).await?;
        MemoryOverlay.apply(&mut self.records.lock().unwrap(), &cx.plan.events);
        Ok(())
    }

    /// Asks for a watch, as the tool does.
    pub async fn watch(&self, number: u64) {
        self.set_watching(number, true).await;
    }

    async fn set_watching(&self, number: u64, watching: bool) {
        let command: ClientCommand = serde_json::from_value(json!({
            "type": "thread.pull-request.watch", "commandId": format!("watch-{number}"),
            "threadId": "thread-1", "host": self.on.0, "repository": self.on.1,
            "number": number, "watching": watching, "checksPending": watching.then_some(true),
        }))
        .unwrap();
        self.run(command.into()).await.unwrap();
    }

    fn watched_numbers(&self) -> Vec<u64> {
        let thread = serde_json::to_value(&self.records.lock().unwrap().thread).unwrap();
        let links = thread["pullRequests"].as_array().unwrap();
        links
            .iter()
            .filter(|link| !link["watch"].is_null())
            .map(|link| link["number"].as_u64().unwrap())
            .collect()
    }

    pub fn told(&self) -> Vec<String> {
        self.told.lock().unwrap().clone()
    }

    /// A watcher of these threads that reads `host`.
    pub fn over(self: &Arc<Self>, host: Arc<dyn WatchHost>) -> Watcher {
        Watcher::new(host, self.clone(), self.clone(), self.env.clone())
    }

    fn watcher(self: &Arc<Self>, host: &Arc<Host>) -> Watcher {
        Watcher::new(host.clone(), self.clone(), self.clone(), self.env.clone())
    }
}

#[async_trait]
impl WatchedThreads for Server {
    async fn watched(&self, only: Option<&ThreadId>) -> Vec<Thread> {
        let thread = self.records.lock().unwrap().thread.clone();
        match only {
            Some(only) if *only != thread.id => Vec::new(),
            _ => vec![thread],
        }
    }
}

#[async_trait]
impl Dispatcher for Server {
    async fn dispatch(
        &self,
        command: Command,
        _options: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        self.run(command).await?;
        Ok(Dispatched {
            sequence: 0,
            events: Vec::new(),
            replayed: false,
        })
    }

    async fn lock_thread(&self, thread_id: &ThreadId) -> ThreadGuard {
        KeyedLocks::default().thread(thread_id.clone()).await
    }
}

fn url(number: u64) -> String {
    format!("https://github.com/acme/app/pull/{number}")
}

async fn watching(numbers: &[u64]) -> (Arc<Server>, Arc<Host>, Watcher) {
    let server = Server::new(numbers);
    let host = Arc::new(Host::default());
    for &number in numbers {
        host.set(number, "open", "pending");
        server.watch(number).await;
    }
    let watcher = server.watcher(&host);
    watcher.sweep().await;
    assert_eq!(server.told(), Vec::<String>::new(), "nothing is news yet");
    (server, host, watcher)
}

#[tokio::test]
async fn running_checks_are_read_between_sweeps_where_no_event_tells_of_them() {
    for forge in [true, false] {
        let server = Server::new(&[7]);
        let host = Arc::new(Host::default());
        host.forge.store(forge, Ordering::SeqCst);
        host.set(7, "open", "pending");
        server.watch(7).await;
        let watcher = server.watcher(&host);
        watcher.sweep().await;
        // As last seen: nothing more is read.
        let read = host.asked.lock().unwrap().len();
        watcher.checks().await;
        assert_eq!(host.asked.lock().unwrap().len(), read);
        assert_eq!(server.told(), Vec::<String>::new());

        host.set(7, "open", "failure");
        watcher.checks().await;
        let told = server.told();
        assert_eq!(told.len(), usize::from(forge), "{told:?}");
        // GitHub is never asked for its checks alone.
        let asked = host.check_reads.load(Ordering::SeqCst);
        assert_eq!(asked, if forge { 2 } else { 0 });
        // Nothing runs any more, so nothing is read until the next sweep.
        watcher.checks().await;
        watcher.checks().await;
        assert_eq!(host.check_reads.load(Ordering::SeqCst), asked);
    }
}

#[tokio::test]
async fn a_gitlab_pipeline_is_followed_by_its_fingerprint_between_sweeps() {
    for blind in [false, true] {
        let server = Server::new(&[7]);
        let host = Arc::new(Host::default());
        host.gitlab.store(true, Ordering::SeqCst);
        host.blind.store(blind, Ordering::SeqCst);
        host.set(7, "open", "pending");
        server.watch(7).await;
        let watcher = server.watcher(&host);
        watcher.sweep().await;
        watcher.checks().await;
        assert_eq!(server.told(), Vec::<String>::new());

        host.set(7, "open", "failure");
        watcher.checks().await;
        assert_eq!(server.told().len(), 1);
        // The checks alone are read only where no fingerprint says.
        let asked = host.check_reads.load(Ordering::SeqCst);
        assert_eq!(asked, if blind { 2 } else { 0 });
    }
}

#[tokio::test]
async fn running_checks_are_not_reread_while_a_fingerprint_that_covers_them_stands() {
    for covers in [true, false] {
        let server = Server::new(&[7]);
        let host = Arc::new(Host::default());
        host.covers.store(covers, Ordering::SeqCst);
        host.set(7, "open", "pending");
        server.watch(7).await;
        let watcher = server.watcher(&host);
        watcher.sweep().await;
        // The checks move and the fingerprint does not.
        host.set(7, "open", "failure");
        host.version.store(1, Ordering::SeqCst);
        watcher.sweep().await;
        assert_eq!(server.told().len(), usize::from(!covers));
    }
}

#[tokio::test]
async fn a_change_the_host_tells_of_is_read_at_once() {
    let (server, host, watcher) = watching(&[7]).await;
    let watcher = Arc::new(watcher);
    let (mut feeds, stop) = (Feeds::default(), CancellationToken::new());
    watcher.follow(&mut feeds, &stop).await;
    watcher.follow(&mut feeds, &stop).await;
    until(|| host.feeds.load(Ordering::SeqCst) == 1).await;

    host.set(7, "open", "failure");
    host.news.notify_one();
    until(|| !server.told().is_empty()).await;
    assert_eq!(host.moves.load(Ordering::SeqCst), 1);

    // Merged: the watch ends, and the next sweep ends its feed.
    host.set(7, "merged", "failure");
    watcher.sweep().await;
    assert_eq!(server.watched_numbers(), Vec::<u64>::new());
    watcher.sweep().await;
    watcher.follow(&mut feeds, &stop).await;
    until(|| host.feeds.load(Ordering::SeqCst) == 0).await;
}

#[tokio::test]
async fn a_thread_is_woken_once_for_a_change_and_once_for_several() {
    let (server, host, watcher) = watching(&[7, 8]).await;
    host.set(7, "open", "failure");
    host.set(8, "open", "failure");
    watcher.sweep().await;
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains(&url(7)) && told[0].contains(&url(8)),
        "{told:?}"
    );
    assert_eq!(server.watched_numbers(), [7, 8]);
}

fn comment(id: &str, created: &str) -> Value {
    json!({
        "id": id, "kind": "issue-comment", "body": format!("words of {id}"),
        "author": { "login": "reviewer", "name": null, "avatarUrl": null },
        "createdAt": created, "editedAt": null, "url": null, "path": null,
    })
}

/// Three pages of old remarks, then one that is new on the last.
async fn a_long_conversation(read_at: Option<i64>) -> (Arc<Server>, Arc<Host>, Watcher) {
    let (server, host, watcher) = watching(&[7]).await;
    let old = "2023-11-01T00:00:00.000Z";
    let mut pages: Vec<Vec<Value>> = (0..3)
        .map(|page| vec![comment(&format!("old-{page}"), old)])
        .collect();
    pages[2].push(comment("fresh", "2023-11-14T22:14:00.000Z"));
    *host.pages.lock().unwrap() = pages;
    *host.read_at.lock().unwrap() = read_at;
    host.asked.lock().unwrap().clear();
    host.set(7, "open", "pending");
    (server, host, watcher)
}

#[tokio::test]
async fn a_long_conversation_is_read_on_until_its_end() {
    let (server, host, watcher) = a_long_conversation(Some(NOW + 120_000)).await;
    for _ in 0..2 {
        watcher.sweep().await;
    }
    assert_eq!(server.told(), Vec::<String>::new(), "not at its end yet");
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("words of fresh"), "{told:?}");
    // Then nothing moves, and nothing is asked.
    watcher.sweep().await;
    let asked = host.asked.lock().unwrap().clone();
    let page = |at: &str| Some(at.to_owned());
    assert_eq!(asked, [None, page("1"), page("2")]);
}

#[tokio::test]
async fn without_the_hosts_time_a_second_reading_tells_of_it() {
    let (server, host, watcher) = a_long_conversation(None).await;
    for _ in 0..8 {
        watcher.sweep().await;
    }
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    // Two readings of the three pages, and no third.
    assert_eq!(host.asked.lock().unwrap().len(), 6);
}

#[tokio::test]
async fn a_rerun_has_the_checks_read_again_at_once() {
    let (server, host, watcher) = watching(&[7]).await;
    // The host's cheap read says nothing changed.
    let version = host.version.load(Ordering::SeqCst);
    host.set(7, "open", "failure");
    host.version.store(version, Ordering::SeqCst);
    let thread = server.records.lock().unwrap().thread.clone();
    watcher.read_new(&thread).await;
    assert_eq!(server.told(), Vec::<String>::new(), "not asked for yet");

    let reopen = InternalCommand::ThreadPullRequestWatchChecksReopen {
        command_id: CommandId::new("reopen".to_owned()).unwrap(),
        thread_id: thread.id.clone(),
        after_push: false,
    };
    server.run(reopen.into()).await.unwrap();
    let thread = server.records.lock().unwrap().thread.clone();
    watcher.read_new(&thread).await;
    assert_eq!(server.told().len(), 1, "{:?}", server.told());
}

#[tokio::test]
async fn a_watch_survives_a_restart() {
    let (server, host, watcher) = watching(&[7]).await;
    drop(watcher);
    host.set(7, "open", "failure");
    let after = server.watcher(&host);
    after.sweep().await;
    after.sweep().await;
    assert_eq!(server.told().len(), 1, "{:?}", server.told());
}

#[tokio::test]
async fn a_merge_ends_the_watch_and_says_so() {
    let (server, host, watcher) = watching(&[7]).await;
    host.set(7, "merged", "success");
    watcher.sweep().await;
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("merged"), "{told:?}");
    assert_eq!(server.watched_numbers(), Vec::<u64>::new());
}

#[tokio::test]
async fn a_merge_the_agent_made_wakes_nobody() {
    let (server, host, watcher) = watching(&[7]).await;
    host.set(7, "merged", "success");
    let item: TurnItem = serde_json::from_value(json!({
        "id": "item-1", "threadId": "thread-1", "runId": null, "nodeId": null,
        "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
        "parentItemId": null, "ordinal": 1, "status": "completed", "title": null,
        "startedAt": AT, "completedAt": AT, "updatedAt": AT,
        "type": "command_execution", "input": "gh pr merge 7 --squash", "exitCode": 0,
    }))
    .unwrap();
    watcher.item(&item).await;
    assert_eq!(server.told(), Vec::<String>::new());
    assert_eq!(server.watched_numbers(), Vec::<u64>::new());
}

#[tokio::test]
async fn a_host_that_stays_down_ends_the_watch_with_word_of_it() {
    let (server, host, watcher) = watching(&[7]).await;
    host.set(7, "open", "failure");
    host.broken.store(true, Ordering::SeqCst);
    for _ in 0..7 {
        watcher.sweep().await;
    }
    assert_eq!(server.told(), Vec::<String>::new());
    assert_eq!(server.watched_numbers(), [7]);
    watcher.sweep().await;
    watcher.sweep().await;
    assert_eq!(server.told().len(), 1, "{:?}", server.told());
    assert_eq!(server.watched_numbers(), Vec::<u64>::new());
}

/// A head whose checks are all required, and the required ones it does not
/// list yet.
fn gate(host: &Host, head: &str, checks: &[(&str, &str)], missing: &[&str]) {
    host.set(7, "open", "success");
    let mut details = host.details.lock().unwrap();
    let detail = details.get_mut(&7).unwrap();
    detail["headSha"] = json!(head);
    detail["missingRequiredChecks"] = json!(missing);
    detail["checks"] = checks
        .iter()
        .map(|(name, status)| json!({ "name": name, "status": status, "required": true }))
        .collect();
}

const POLICY: (&str, &str) = ("Agent policy", "success");

/// A watch begun right after a push: "Agent policy" is done, and the job of
/// "Check" does not exist yet.
async fn before_the_required_job() -> (Arc<Server>, Arc<Host>, Watcher) {
    let server = Server::new(&[7]);
    let host = Arc::new(Host::default());
    gate(&host, "aaaaaaa", &[POLICY], &["Check"]);
    server.watch(7).await;
    let watcher = server.watcher(&host);
    watcher.sweep().await;
    assert_eq!(server.told(), Vec::<String>::new());
    (server, host, watcher)
}

async fn minutes(server: &Server, minutes: u64) {
    server
        .clock
        .advance(std::time::Duration::from_secs(minutes * 60))
        .await;
}

#[tokio::test]
async fn a_required_check_that_is_not_listed_yet_is_waited_for() {
    let (server, host, watcher) = before_the_required_job().await;
    gate(&host, "aaaaaaa", &[POLICY, ("Check", "pending")], &[]);
    watcher.sweep().await;
    assert_eq!(server.told(), Vec::<String>::new());
    gate(&host, "aaaaaaa", &[POLICY, ("Check", "success")], &[]);
    watcher.sweep().await;
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("All 2 required checks passed on aaaaaaa."),
        "{told:?}"
    );
}

#[tokio::test]
async fn where_no_required_names_are_known_the_listed_checks_decide() {
    let (server, host, watcher) = watching(&[7]).await;
    gate(&host, "abc1234def", &[POLICY], &[]);
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("All 1 required check passed"), "{told:?}");
}

#[tokio::test]
async fn a_failure_is_told_at_once_while_a_required_check_is_missing() {
    let (server, host, watcher) = before_the_required_job().await;
    gate(&host, "aaaaaaa", &[("Agent policy", "failure")], &["Check"]);
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("Checks failed on aaaaaaa:"), "{told:?}");
}

#[tokio::test]
async fn a_required_check_that_never_reports_is_named_once_a_head() {
    let (server, host, watcher) = before_the_required_job().await;
    // While another check runs, the missing one may yet follow it.
    let lint = |status| [POLICY, ("Lint", status)];
    gate(&host, "aaaaaaa", &lint("pending"), &["Check"]);
    watcher.sweep().await;
    minutes(&server, 30).await;
    watcher.sweep().await;
    gate(&host, "aaaaaaa", &lint("success"), &["Check"]);
    watcher.sweep().await;
    minutes(&server, 14).await;
    watcher.sweep().await;
    assert_eq!(server.told(), Vec::<String>::new());

    // Nothing on the host moves: the time alone has it read again.
    minutes(&server, 1).await;
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("Required check has not reported on aaaaaaa"),
        "{told:?}"
    );
    assert!(told[0].contains("for 15 minutes"), "{told:?}");
    assert!(told[0].contains("  - Check"), "{told:?}");

    // Not said again: not later, not after a restart, not after a rerun.
    minutes(&server, 60).await;
    watcher.sweep().await;
    drop(watcher);
    let watcher = server.watcher(&host);
    watcher.sweep().await;
    let reopen = InternalCommand::ThreadPullRequestWatchChecksReopen {
        command_id: CommandId::new("reopen".to_owned()).unwrap(),
        thread_id: ThreadId::new("thread-1".to_owned()).unwrap(),
        after_push: false,
    };
    server.run(reopen.into()).await.unwrap();
    watcher.sweep().await;
    minutes(&server, 60).await;
    watcher.sweep().await;
    assert_eq!(server.told().len(), 1, "{:?}", server.told());

    // A new head starts anew.
    gate(&host, "bbbbbbb", &[POLICY], &["Check"]);
    watcher.sweep().await;
    minutes(&server, 15).await;
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("on bbbbbbb"), "{told:?}");

    // And if it does come after all, its pass is told.
    gate(&host, "bbbbbbb", &[POLICY, ("Check", "success")], &[]);
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 3, "{told:?}");
    assert!(told[2].contains("All 2 required checks passed"), "{told:?}");
}

#[tokio::test]
async fn who_watches_again_is_told_again_of_a_required_check_that_never_comes() {
    let (server, host, watcher) = before_the_required_job().await;
    minutes(&server, 15).await;
    watcher.sweep().await;
    assert_eq!(server.told().len(), 1, "{:?}", server.told());
    server.set_watching(7, false).await;
    assert_eq!(server.watched_numbers(), Vec::<u64>::new());

    server.watch(7).await;
    gate(&host, "aaaaaaa", &[POLICY], &["Check"]);
    watcher.sweep().await;
    minutes(&server, 15).await;
    watcher.sweep().await;
    let told = server.told();
    assert_eq!(told.len(), 2, "{told:?}");
    assert!(told[1].contains("has not reported on aaaaaaa"), "{told:?}");
}

#[tokio::test]
async fn a_restart_keeps_waiting_for_the_required_check() {
    let (server, host, watcher) = before_the_required_job().await;
    drop(watcher);
    let watcher = server.watcher(&host);
    watcher.sweep().await;
    assert_eq!(server.told(), Vec::<String>::new());
    gate(&host, "aaaaaaa", &[POLICY, ("Check", "success")], &[]);
    watcher.sweep().await;
    assert_eq!(server.told().len(), 1, "{:?}", server.told());
}
