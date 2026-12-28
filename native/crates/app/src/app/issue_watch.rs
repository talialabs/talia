//! Where linked issues stand, read again while they are on the screen. Whatever draws an issue says
//! so ([`Main::sees_issue`]), and one read serves all that show it: the row, its card, the details
//! card, "Linked items", the tab and the open page.
//!
//! The web app reads an issue that comes on the screen and is older than half a minute
//! (`staleTimeMs`, `revalidateOnMount`), and has no clock. Here is one too where the server reads
//! many issues in one request: what stays in sight is looked at each minute, with the web
//! app's brakes for its clocks ([`super::in_use`]).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};

use rune::Waker;
use talia_native_client::glance::Link as Connected;
use talia_native_client::issues::{self, Detail, IssueState, Reference};
use talia_native_client::shell::ThreadRow;
use talia_native_client::time::{Millis, millis};
use talia_native_client::{NOT_REACHED, Refusal};

use super::issues::id as issue_id;
use super::{App, Main};

/// What is younger is not read again when it comes on the screen (`staleTimeMs`).
const FRESH: Millis = 30_000;
const OPEN_EVERY: Millis = 60_000;
/// A closed one can be opened again.
const CLOSED_EVERY: Millis = 600_000;
const LONGEST_WAIT: Millis = 600_000;
const LONGEST_PAUSE: Millis = 3_600_000;

#[derive(Default)]
struct Watched {
    /// What the tracker said last. It stays while a read runs or fails.
    state: Option<IssueState>,
    /// When it was changed last, in the tracker's words: an older answer never replaces a newer.
    updated: Option<Millis>,
    asked: Option<Millis>,
    waiting: bool,
    failures: u32,
    not_before: Millis,
    /// Its question got no answer: a new connection does not wait to ask again.
    lost: bool,
    /// The tracker's last answer was without it: it is asked for as seldom as a closed one.
    missing: bool,
    /// The change for which its text was read again.
    reread: Option<Millis>,
}

#[derive(Clone)]
struct Seen {
    issue: Reference,
    /// With more than its state: its row in the details card or its page.
    full: bool,
}

#[derive(Default)]
pub struct State {
    /// By [`issue_id`].
    issues: HashMap<String, Watched>,
    /// What the frame shows.
    seen: RefCell<BTreeMap<String, Seen>>,
    /// What was on the screen at the last look.
    shown: HashSet<String>,
    /// Until when a tracker that refused for too many requests is left alone, by name and host.
    paused: HashMap<(String, String), Millis>,
    now: Millis,
    waker: Option<Waker>,
    woken: Cell<bool>,
}

impl State {
    fn asked(&mut self, id: &str) {
        let now = self.now;
        let one = self.issues.entry(id.to_owned()).or_default();
        one.asked = Some(now);
        one.waiting = true;
        one.lost = false;
    }

    /// The questions about these came to nothing.
    fn refused(&mut self, of: &Reference, ids: &[String], refusal: &Refusal) {
        let limited = issues::rate_limited(refusal);
        if let Some(until) = limited {
            let until = until.clamp(self.now + OPEN_EVERY, self.now + LONGEST_PAUSE);
            self.paused
                .insert((of.tracker.clone(), of.host.clone()), until);
        }
        for id in ids {
            let one = self.issues.entry(id.clone()).or_default();
            one.waiting = false;
            // As if it came on the screen when the wait ends.
            self.shown.remove(id);
            if limited.is_none() {
                one.lost = refusal.tag == NOT_REACHED;
                let wait = OPEN_EVERY << one.failures.min(4);
                one.failures += 1;
                one.not_before = self.now + wait.min(LONGEST_WAIT);
            }
        }
    }
}

impl Main {
    pub(super) fn set_issue_waker(&mut self, waker: Option<Waker>) {
        self.issue_watch.waker = waker;
    }

    /// An issue is drawn now, with nothing but its state unless `full`.
    pub(crate) fn sees_issue(&self, issue: &Reference, full: bool) {
        let id = issue_id(issue);
        let watch = &self.issue_watch;
        let mut seen = watch.seen.borrow_mut();
        if let Some(one) = seen.get_mut(&id) {
            one.full |= full;
            return;
        }
        if !watch.shown.contains(&id)
            && !watch.woken.replace(true)
            && let Some(waker) = &watch.waker
        {
            waker();
        }
        let issue = issue.clone();
        seen.insert(id, Seen { issue, full });
    }

    /// The same of one that is known by its id alone, as a tab knows it.
    pub(crate) fn sees_issue_of(&self, id: &str) {
        let opened = self
            .issues
            .opened(id)
            .map(|opened| opened.reference.clone());
        let issue = opened.or_else(|| {
            let links = { self.view.shell.threads.iter() }.flat_map(|row| row.issues.iter());
            { links.map(issues::Link::reference) }.find(|issue| issue_id(issue) == id)
        });
        if let Some(issue) = issue {
            self.sees_issue(&issue, false);
        }
    }

    /// Where an issue stands, by its [`issue_id`], once somebody has said.
    #[must_use]
    pub fn issue_state(&self, id: &str) -> Option<&IssueState> {
        let watched = { self.issue_watch.issues.get(id) }.and_then(|one| one.state.as_ref());
        watched.or_else(|| {
            let opened = self.issues.opened(id)?;
            let read = opened.detail.as_ref().map(|detail| &detail.entry);
            Some(&read.or(opened.seed.as_ref())?.state)
        })
    }

    /// A question about one issue goes out.
    pub(super) fn issue_asked(&mut self, id: &str) {
        self.issue_watch.asked(id);
    }

    /// One read by itself came to nothing. Where the server reads many together, that read says the
    /// state too and can go well when the other did not: it goes out at once and does not wait.
    pub(super) fn issue_unread(&mut self, of: &Reference, refusal: &Refusal) {
        let id = issue_id(of);
        if issues::rate_limited(refusal).is_none() && self.read_together(&of.tracker) != Some(false)
        {
            let one = self.issue_watch.issues.entry(id.clone()).or_default();
            one.waiting = false;
            one.asked = None;
            self.issue_watch.shown.remove(&id);
            return;
        }
        self.issue_watch.refused(of, &[id], refusal);
    }

    /// Whether the server reads many issues of this tracker in one request. `None`: it has not said
    /// yet what it can.
    fn read_together(&self, tracker: &str) -> Option<bool> {
        let config = self.server_config().value();
        let can = &config["environment"]["capabilities"];
        let name = match tracker {
            "gitlab" => "gitLabIssueSummaries",
            "github" => "gitHubIssueSummaries",
            _ => return Some(false),
        };
        (!config.is_null()).then(|| can[name] == true)
    }

    /// The tracker said where an issue stands: all that show it say the same from now on.
    pub(super) fn issue_read(&mut self, id: &str, state: IssueState, updated: Option<Millis>) {
        let one = self.issue_watch.issues.entry(id.to_owned()).or_default();
        one.waiting = false;
        one.missing = false;
        one.failures = 0;
        one.not_before = 0;
        let older = (updated.zip(one.updated)).is_some_and(|(said, held)| said < held);
        if !older || one.state.is_none() {
            one.state = Some(state);
            one.updated = updated.or(one.updated);
        }
        if let Some(state) = one.state.clone() {
            self.issues.stands(id, &state);
        }
    }

    /// The connection is there anew: what got no answer is asked again.
    pub(super) fn issues_reconnected(&mut self) {
        for one in self.issue_watch.issues.values_mut() {
            if std::mem::take(&mut one.lost) {
                one.asked = None;
                one.not_before = 0;
            }
        }
    }

    /// Reads what is on the screen and is due, while somebody is there to see it
    /// ([`super::in_use`]). Returns when to look again.
    pub fn issue_watch_tick(&mut self, now: Millis, looked_at: bool) -> Option<Millis> {
        self.issue_watch.now = now;
        self.issue_watch.woken.set(false);
        let there = self.view.shell.loaded && Connected::of(&self.view.connection).is_none();
        if there {
            self.read_changed_links();
        }
        if !looked_at || !there {
            // All of it comes on the screen when somebody is back.
            self.issue_watch.shown.clear();
            return None;
        }
        let seen = self.issue_watch.seen.borrow().clone();
        let mut next: Option<Millis> = None;
        let mut wake = |at: Millis| next = Some(next.map_or(at, |next| next.min(at)));
        let mut shown = HashSet::new();
        // By project, tracker, host and scope: whether one of them is due, and all that may go along.
        let mut together: BTreeMap<[String; 4], (bool, Vec<Reference>)> = BTreeMap::new();
        let mut alone: Vec<(String, Reference)> = Vec::new();
        let mut changed: Vec<String> = Vec::new();
        for (id, Seen { issue, full }) in seen {
            // Before the server has said what it can, it waits: else each would be read by itself.
            let Some(grouped) = self.read_together(&issue.tracker) else {
                continue;
            };
            let watch = &mut self.issue_watch;
            let appears = !watch.shown.contains(&id);
            let of = (issue.tracker.clone(), issue.host.clone());
            let paused = watch.paused.get(&of).copied().unwrap_or_default();
            let one = watch.issues.entry(id.clone()).or_default();
            let from = paused.max(one.not_before);
            if from > now {
                wake(from);
                if !appears {
                    shown.insert(id);
                }
                continue;
            }
            shown.insert(id.clone());
            if one.waiting {
                continue;
            }
            // Asked before the first look at the clock: that was now.
            if one.asked == Some(0) {
                one.asked = Some(now);
            }
            let detail = { self.issues.opened(&id) }.and_then(|opened| opened.detail.as_ref());
            let read = detail.and_then(|detail| millis(&detail.entry.updated_at));
            if full && one.updated > read && read.is_some() && one.reread != one.updated {
                one.reread = one.updated;
                changed.push(id);
                continue;
            }
            let age = one.asked.map_or(Millis::MAX, |at| now - at);
            let closed = one.state.as_ref().is_some_and(|it| it.category != "open");
            let every = if closed || one.missing {
                CLOSED_EVERY
            } else {
                OPEN_EVERY
            };
            let due = (appears && age >= FRESH) || (grouped && age >= every);
            if !grouped {
                if due || one.asked.is_none() {
                    alone.push((id, issue));
                }
                continue;
            }
            wake(now + if due { every } else { every - age });
            if age >= FRESH {
                let key = [
                    issue.project_id.clone(),
                    issue.tracker.clone(),
                    issue.host.clone(),
                    issue.scope.clone(),
                ];
                let group = together.entry(key).or_default();
                group.0 |= due;
                group.1.push(issue);
            }
        }
        self.issue_watch.shown = shown;
        for id in changed {
            // Its comments and who has it may be others too.
            self.read_issue(&id, true, true);
        }
        for (id, issue) in alone {
            self.read_issue_alone(id, issue);
        }
        for (due, group) in together.into_values() {
            if due {
                for batch in group.chunks(issues::SUMMARY_BATCH) {
                    self.read_issues_together(batch);
                }
            }
        }
        next
    }

    /// Reads the threads linked to the open issues on the screen, where links have changed. Our own
    /// server knows them, so it does not matter whether somebody is there.
    fn read_changed_links(&mut self) {
        let seen = self.issue_watch.seen.borrow();
        let open = |(id, one): &(&String, &Seen)| one.full && self.issues.opened(id).is_some();
        let open: Vec<String> = { seen.iter() }
            .filter(open)
            .map(|(id, _)| id.clone())
            .collect();
        drop(seen);
        if !open.is_empty() {
            self.follow_linked_threads();
        }
        for id in open {
            if self.issues.links_changed(&id) {
                self.load_linked_threads(&id);
            }
        }
    }

    /// As the web app reads a linked issue: whole.
    fn read_issue_alone(&mut self, id: String, issue: Reference) {
        if self.issues.opened(&id).is_some() {
            self.read_issue(&id, false, true);
            return;
        }
        self.issue_watch.asked(&id);
        self.call(
            issues::detail(&issue, false),
            move |main, answer| match answer.map(Detail::read) {
                Ok(Ok(read)) => {
                    let updated = millis(&read.entry.updated_at);
                    main.issue_read(&id, read.entry.state, updated);
                }
                Ok(Err(why)) => {
                    let (tag, text) = (String::new(), why);
                    main.issue_unread(&issue, &Refusal { tag, text });
                }
                Err(refusal) => main.issue_unread(&issue, &refusal),
            },
        );
    }

    /// One read for the issues of one tracker project. One that is not in the answer stays as it
    /// was.
    fn read_issues_together(&mut self, batch: &[Reference]) {
        let Some(first) = batch.first().cloned() else {
            return;
        };
        let keys: Vec<String> = batch.iter().map(|one| one.key.clone()).collect();
        let ids: Vec<String> = batch.iter().map(issue_id).collect();
        for id in &ids {
            self.issue_watch.asked(id);
        }
        let call = issues::summaries(&first, &keys);
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                for id in &ids {
                    if let Some(one) = main.issue_watch.issues.get_mut(id) {
                        one.waiting = false;
                        one.missing = true;
                    }
                }
                for (key, state, updated) in issues::read_summaries(&answer) {
                    if let Some(at) = keys.iter().position(|one| *one == key) {
                        main.issue_read(&ids[at], state, updated);
                    }
                }
            }
            Err(refusal) => main.issue_watch.refused(&first, &ids, &refusal),
        });
    }
}

impl App {
    /// A frame begins: what it shows is said again by whatever draws it.
    pub(crate) fn look_at_issues_anew(&self) {
        self.sight.begin();
        let shown = self.front_main().into_iter();
        for main in shown.chain(self.machines.parked_screens()) {
            main.issue_watch.seen.borrow_mut().clear();
        }
    }

    /// A row of the list with this thread is drawn: beyond the list's edge nobody sees it.
    pub(crate) fn sees_issues_of(&self, main: &Main, row: &ThreadRow) {
        if row.issues.is_empty() || !self.sight.sees_linked() {
            return;
        }
        for link in row.issues.iter() {
            main.sees_issue(&link.reference(), false);
        }
    }
}
