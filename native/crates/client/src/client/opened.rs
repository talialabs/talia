//! The threads that are followed: the open one, those that are shown beside it, and those that may
//! be opened next.
//!
//! A stream that the server ends with a failure, say because this client read too slowly, is asked
//! for again from where it stopped (`rpc/client.ts`); the thread stays as it was meanwhile.

use super::details::Published;
use super::*;
use crate::pictures;

/// A thread that is followed.
pub(super) struct Opened {
    pub(super) fold: ThreadFold,
    /// The server that sent the copy it began with.
    by: Option<Arc<str>>,
    /// Of its rows that are open.
    pub(super) details: Details,
    pub(super) request: Option<RequestId>,
    /// It was asked for on this socket.
    pub(super) asked: bool,
    /// It was on the screen when that was last looked at ([`Worker::brings_pictures`]).
    on_screen: bool,
    /// How often in a row its stream has failed. The problem shown is that failure's.
    pub(super) failed: u32,
    /// When the failed stream is asked for again.
    pub(super) again_at: Option<Instant>,
    /// Made anew when the thread changes, so that the others stay the same.
    shown: Arc<ThreadView>,
    printed: Published,
    /// What came of it over the line while it was only loaded ahead.
    brought: u64,
}

impl Opened {
    fn new(id: String) -> Self {
        let fold = ThreadFold::new(id);
        Self {
            shown: Arc::new(fold.view()),
            fold,
            by: None,
            details: Details::default(),
            request: None,
            asked: false,
            on_screen: false,
            failed: 0,
            again_at: None,
            printed: Published::default(),
            brought: 0,
        }
    }

    /// It begins with what this computer kept of it.
    pub(super) fn keep(&mut self, thread: Kept, keeper: &mut Keeper) {
        (self.fold, self.by) = keeper.go_on(thread);
    }
}

/// How a thread is asked for. What the server answers depends on it.
pub(super) fn subscription(thread: &str) -> Value {
    json!({
        "threadId": thread, "requestCompletionMarker": true,
        // The last ten turns; the ones before come page by page.
        "acceptBoundedSnapshot": true,
        "acceptTextDeltas": true,
        // Each row once, and not again in `turnItems`.
        "acceptCompactTurnItems": true,
        // Of a long thought and of what a subagent was told and said only the beginning: a row that is
        // opened asks for the rest ([`super::details`]). With both it is half as many bytes, fewer than
        // the web app's. Its other forms (`acceptCompactIds` and the like) save nothing once packed.
        "acceptCompactItemBodies": true,
    })
}

/// How long after its stream failed for the `failed`th time in a row it is asked for again.
pub(super) fn ask_again_after(failed: u32) -> Duration {
    let wait = Duration::from_millis(250) * 2_u32.saturating_pow(failed);
    wait.min(Duration::from_secs(30))
}

/// Whether the server says that this may not be asked for: then it is not asked again.
pub(super) fn denied(refusal: &Refusal) -> bool {
    refusal.tag == "EnvironmentAuthorizationError"
}

/// A thread that is shown beside the open one. The fields are those of [`View`].
#[derive(Clone, Debug)]
pub struct Beside {
    pub thread: Arc<ThreadView>,
    pub changes: Option<Changes>,
    pub no_repository: bool,
    pub details: Arc<HashMap<String, Arc<Detail>>>,
}

impl Beside {
    /// Nothing of it is another than it was.
    #[must_use]
    pub fn draws_as(&self, before: &Self) -> bool {
        Arc::ptr_eq(&self.thread, &before.thread)
            && self.changes == before.changes
            && self.no_repository == before.no_repository
            && Arc::ptr_eq(&self.details, &before.details)
    }
}

/// What came over the line for threads that were only loaded ahead ([`Action::Ahead`]), in bytes,
/// as packed as they came.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Brought {
    /// Since the client began, also what still came after a thread was let go.
    pub all: u64,
    /// Of each that is loaded ahead now.
    pub threads: Vec<(String, u64)>,
}

/// So much more is told while a long frame is still coming.
const TOLD_EVERY: u64 = 64 * 1024;

impl Worker {
    /// Counts what came of a request, if it was made for a thread that nobody has opened yet.
    pub(super) fn count_ahead(&mut self, request: Option<RequestId>, bytes: u64) {
        let Some(request) = request.filter(|id| self.asked_ahead.contains(id)) else {
            return;
        };
        let at = { self.threads.iter() }.position(|one| one.request == Some(request));
        if let Some(at) = at {
            if self.is_shown(self.threads[at].fold.id()) {
                self.asked_ahead.remove(&request);
                return;
            }
            self.threads[at].brought += bytes;
        }
        self.brought += bytes;
    }

    /// Tells how much came, where nothing else that came has told it.
    pub(super) fn tell_brought(&self, is_amid: bool) {
        let told = self.publisher.borrow().brought.all;
        let least = if is_amid { TOLD_EVERY } else { 1 };
        if self.brought >= told + least {
            self.publish_threads();
        }
    }

    /// The open thread, unless another one is named.
    pub(super) fn opened(&mut self, thread: Option<&str>) -> Option<&mut Opened> {
        let id = thread.or(self.front.as_deref())?;
        self.threads.iter_mut().find(|one| one.fold.id() == id)
    }

    pub(super) fn open(&mut self, thread: Option<String>) -> Vec<RequestId> {
        self.front = thread;
        // Opened once more: it may have been refused before.
        if let Some(opened) = self.opened(None) {
            opened.asked &= opened.request.is_some();
            opened.again_at = None;
        }
        self.settle_threads()
    }

    /// These stay followed, whichever thread is open.
    pub(super) fn watch(&mut self, threads: Vec<String>) -> Vec<RequestId> {
        self.watched = threads;
        self.settle_threads()
    }

    /// These may be opened next.
    pub(super) fn load_ahead(&mut self, threads: Vec<String>) -> Vec<RequestId> {
        self.ahead = threads;
        self.settle_threads()
    }

    /// Whether it is on the screen, and not only loaded ahead.
    fn is_shown(&self, thread: &str) -> bool {
        self.front.as_deref() == Some(thread) || self.watched.iter().any(|id| id == thread)
    }

    /// Begins the threads that are wanted and lets the others go. Returns the requests to end.
    fn settle_threads(&mut self) -> Vec<RequestId> {
        let mut wanted: Vec<&String> = Vec::new();
        for id in { self.front.iter() }
            .chain(&self.watched)
            .chain(&self.ahead)
        {
            if !wanted.contains(&id) {
                wanted.push(id);
            }
        }
        let mut ends = Vec::new();
        let gone = |one: &mut Opened| !wanted.iter().any(|id| *id == one.fold.id());
        for mut one in self.threads.extract_if(.., gone) {
            ends.extend(one.request);
            ends.append(&mut one.details.clear());
        }
        for id in wanted {
            if !self.threads.iter().any(|one| one.fold.id() == id) {
                self.threads.push(Opened::new(id.clone()));
            }
        }
        if let Some(kept) = &mut self.kept {
            kept.opened(self.threads.iter().map(|one| one.fold.id()));
        }
        self.publish_threads();
        ends
    }

    /// What changed is drawn: a thread's own part when `thread` names it.
    pub(super) fn publish_thread(&mut self, thread: &str) {
        if let Some(one) = self.opened(Some(thread)) {
            one.shown = Arc::new(one.fold.view());
        }
        self.publish_threads();
    }

    pub(super) fn publish_details(&mut self) {
        let mut changed = false;
        for one in &mut self.threads {
            let printed = one.details.published();
            if one.printed != printed {
                one.printed = printed;
                changed = true;
            }
        }
        if changed {
            self.publish_threads();
        }
    }

    pub(super) fn publish_threads(&self) {
        let mut all: HashMap<String, Beside> = { self.threads.iter() }
            .map(|one| {
                let checkout = self.checkout_of(one.fold.id());
                let shown = Beside {
                    thread: Arc::clone(&one.shown),
                    changes: checkout.and_then(Checkout::changes),
                    no_repository: checkout.is_some_and(|one| one.no_repository),
                    details: Arc::clone(&one.printed),
                };
                (one.fold.id().to_owned(), shown)
            })
            .collect();
        let front = self.front.as_ref().and_then(|id| all.remove(id));
        let folders: HashMap<String, Changes> = { self.checkouts.iter() }
            .filter(|checkout| self.folders.contains(&checkout.cwd))
            .filter_map(|checkout| Some((checkout.cwd.clone(), checkout.changes()?)))
            .collect();
        let ahead = { self.threads.iter() }.filter(|one| !self.is_shown(one.fold.id()));
        let brought = Brought {
            all: self.brought,
            threads: ahead
                .map(|one| (one.fold.id().to_owned(), one.brought))
                .collect(),
        };
        self.publish(|view| {
            view.brought = brought;
            view.no_repository = front.as_ref().is_some_and(|front| front.no_repository);
            let (thread, changes, details) = match front {
                Some(front) => (Some(front.thread), front.changes, front.details),
                None => (None, None, Arc::default()),
            };
            view.thread = thread;
            view.changes = changes;
            view.details = details;
            if *view.folders != folders {
                view.folders = Arc::new(folders);
            }
            if !(all.is_empty() && view.beside.is_empty()) {
                view.beside = Arc::new(all);
            }
        });
    }

    fn cwd_of(&self, thread: &str) -> Option<String> {
        let view = self.publisher.borrow();
        let row = view.shell.thread(thread)?;
        (!row.cwd.is_empty()).then(|| row.cwd.clone())
    }

    fn checkout_of(&self, thread: &str) -> Option<&Checkout> {
        let cwd = self.cwd_of(thread)?;
        self.checkouts.iter().find(|one| one.cwd == cwd)
    }

    /// The socket is gone, and what was under way on it.
    pub(super) fn lose_threads(&mut self) {
        for one in &mut self.threads {
            one.details.forget_requests();
            one.request = None;
            one.asked = false;
            one.again_at = None;
            if one.fold.older_lost() {
                one.shown = Arc::new(one.fold.view());
            }
        }
        for one in &mut self.checkouts {
            one.request = None;
            one.of_before = true;
            // The first status asks for the diff again.
            one.revision.clear();
        }
        self.asked_ahead.clear();
    }

    /// The soonest of the failed streams that are to be asked for again.
    pub(super) fn threads_again_at(&self) -> Option<Instant> {
        self.threads.iter().filter_map(|one| one.again_at).min()
    }

    pub(super) async fn ask_threads_again(&mut self, link: &mut Link) -> Result<(), Ended> {
        let now = Instant::now();
        for one in &mut self.threads {
            if one.again_at.is_some_and(|at| at <= now) {
                one.again_at = None;
                one.asked = false;
            }
        }
        self.subscribe_threads(link).await
    }

    /// Whether a thread that is on the screen since this was last asked has pictures or videos to get,
    /// or may have: nothing is known of one that is not here yet.
    fn brings_pictures(&mut self) -> bool {
        let shown: Vec<bool> = { self.threads.iter() }
            .map(|one| self.is_shown(one.fold.id()))
            .collect();
        let mut brings = false;
        for (one, shown) in self.threads.iter_mut().zip(shown) {
            let was_shown = std::mem::replace(&mut one.on_screen, shown);
            brings |= shown && !was_shown && (!one.shown.loaded || pictures::are_in(&one.shown));
        }
        brings
    }

    /// Asks for those that are not followed yet. They are shown as far as this computer kept them.
    pub(super) async fn subscribe_threads(&mut self, link: &mut Link) -> Result<(), Ended> {
        if self.brings_pictures() {
            self.gate.keys().connect_ahead();
        }
        let mut anew = Vec::new();
        for one in self.threads.iter_mut().filter(|one| !one.asked) {
            if let Some(old) = one.request.take() {
                link.interrupt(old).await?;
            }
            // A copy of another release of the server may lack what this one tells.
            let kept = self.kept.as_ref();
            if one.fold.is_copied() && !kept.is_some_and(|kept| kept.is_by_this(one.by.as_deref()))
            {
                one.fold.forget_place();
            }
            let mut payload = subscription(one.fold.id());
            if let Some(sequence) = one.fold.sequence() {
                payload["afterSequence"] = sequence.into();
                if let Some(log) = one.fold.log() {
                    payload["eventLogId"] = log.into();
                }
            }
            let method = "orchestration.subscribeThread";
            one.request = Some(link.request(method, &payload).await?);
            one.asked = true;
            one.fold.await_sync();
            anew.push(one.fold.id().to_owned());
        }
        for thread in anew {
            if !self.is_shown(&thread) {
                let request = self.opened(Some(&thread)).and_then(|one| one.request);
                self.asked_ahead.extend(request);
            }
            self.publish_thread(&thread);
        }
        Ok(())
    }

    /// Follows the checkouts of the threads and the folders on the screen, each folder once.
    /// Nothing happens while they stay the same.
    pub(super) async fn subscribe_vcs(&mut self, link: &mut Link) -> Result<(), Ended> {
        let mut wanted: Vec<String> = Vec::new();
        for one in { self.threads.iter() }.filter(|one| self.is_shown(one.fold.id())) {
            wanted.extend({ self.cwd_of(one.fold.id()) }.filter(|cwd| !wanted.contains(cwd)));
        }
        for cwd in &self.folders {
            if !cwd.is_empty() && !wanted.contains(cwd) {
                wanted.push(cwd.clone());
            }
        }
        let gone = |one: &mut Checkout| !wanted.contains(&one.cwd);
        let gone: Vec<Checkout> = self.checkouts.extract_if(.., gone).collect();
        let mut changed = !gone.is_empty();
        for request in gone.into_iter().filter_map(|one| one.request) {
            link.interrupt(request).await?;
        }
        for cwd in wanted {
            let known = self.checkouts.iter().position(|one| one.cwd == cwd);
            if known.is_some_and(|at| {
                let one = &self.checkouts[at];
                one.request.is_some() || !one.of_before
            }) {
                continue;
            }
            changed = true;
            // A passive reader: it does not keep the server asking the remote.
            let payload = json!({"cwd": cwd, "includeRemote": false, "omitWorkingTreeFiles": true});
            let request = link.request("subscribeVcsStatus", &payload).await?;
            if let Some(at) = known {
                self.checkouts[at].request = Some(request);
                continue;
            }
            self.checkouts.push(Checkout {
                request: Some(request),
                // Else the first status would show other lines until the diff is there again.
                preview: self.counted.get(&cwd).cloned(),
                cwd,
                revision: String::new(),
                status: None,
                no_repository: false,
                of_before: false,
            });
        }
        if changed {
            self.publish_threads();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
