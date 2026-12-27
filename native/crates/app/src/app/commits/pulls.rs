//! The pages of the pull requests open in the panel: what was read, and merging.

use crate::app::notices::Notice;
use crate::app::pulls::Chosen;
use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::commits::pulls::{self, Detail, PullRef};
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_sharing::route;
use talia_native_client::pull_talk::{self, Talk};
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, pull_branch, pull_review};

use super::super::Main;
use super::super::pages::Page as Open;
use super::super::right::Surface;

mod watch;

/// A merge is the host's work and can take a while.
const MERGE_WITHIN: Duration = Duration::from_secs(120);
/// How long the merge button asks to be pressed again (`useInlineActionConfirm`).
const ASKS_FOR: Millis = 3_000;
/// What was confirmed is sent within this, or not at all: each question before it, and by the
/// clock on the wall, which a sleeping machine does not stop.
const CONFIRMED_WITHIN: Duration = Duration::from_secs(15);

const REFUSED: &str = "The host refused the merge. Check that you have write access, that the \
checks it requires have passed, and that the branch is not conflicting.";

/// Whether the host has the pull request in a stack, which is then what it merges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stack {
    #[default]
    Unknown,
    Alone,
    Stacked,
    /// The host could not be asked.
    Failed,
}

/// The merge button asks to be pressed again.
#[derive(Debug)]
pub struct Armed {
    at: Millis,
    /// What the first press named, which is what the second sends.
    method: String,
}

/// One pull request's page.
#[derive(Debug, Default)]
pub struct Page {
    pub detail: Option<Detail>,
    pub error: Option<String>,
    pub talk: Option<Talk>,
    /// The comments of long threads that were asked for, which a new read does not have.
    loaded: pull_talk::Loaded,
    pub said_error: Option<String>,
    /// The chosen way of merging, where one was chosen.
    pub method: Option<String>,
    /// While the merge button asks to be pressed again.
    pub armed: Option<Armed>,
    /// The head that was first shown: merges and reviews name this one until the user takes
    /// the newer one.
    seen_head: Option<String>,
    /// The host took a merge: the next read that answers says where that did not merge it.
    report: bool,
    /// The same for auto-merge switched on or off, which the next read says the outcome of.
    report_auto: Option<&'static str>,
    pub merging: bool,
    /// A read is under way.
    pub reading: bool,
    /// The last read succeeded and nothing has put it in doubt since: only then is a merge
    /// offered.
    pub fresh: bool,
    pub stack: Stack,
    /// Of the stack it is in, as the host numbers it.
    pub stack_number: Option<u64>,
    /// The open pull request above it in its stack, whose base is its branch.
    pub above: Option<u64>,
    /// A read of it got no connection to the server: [`Main::lost_on`].
    lost: Option<u64>,
    /// The number of the last read: an answer to an earlier one is dropped.
    number: u64,
    reads: watch::Reads,
}

impl Page {
    /// The head a merge or a review applies to.
    #[must_use]
    pub fn seen_head(&self) -> Option<&str> {
        let read = || self.detail.as_ref()?.head_sha.as_deref();
        self.seen_head.as_deref().or_else(read)
    }

    /// A newer head than the one that applies, of an open one.
    #[must_use]
    pub fn unseen_head(&self) -> Option<&str> {
        let detail = self.detail.as_ref()?;
        let head = detail.head_sha.as_deref()?;
        (detail.state == "open" && self.seen_head() != Some(head)).then_some(head)
    }

    /// Whether the merge button is there.
    #[must_use]
    pub fn offers_merge(&self) -> bool {
        self.fresh
            && self.detail.as_ref().is_some_and(|detail| {
                // Without a head the host cannot be told which commits were seen.
                detail.head_sha.is_some()
                    && !detail.merge_methods().is_empty()
                    && (!detail.may_be_stacked() || self.stack == Stack::Alone)
            })
    }
}

#[derive(Default)]
pub struct State {
    /// By project and tab.
    pages: HashMap<String, Page>,
    /// The number of reads that were begun.
    reads: u64,
    /// The way of merging that was chosen last, on any page.
    last_method: Option<String>,
    /// The clock on the wall, when the server was last heard.
    now: Millis,
    watch: watch::State,
}

impl State {
    /// Stops asking where it has asked long enough. True when something changed.
    pub(super) fn tick(&mut self, now: Millis) -> bool {
        let mut changed = false;
        for page in self.pages.values_mut() {
            if { page.armed.as_ref() }.is_some_and(|armed| armed.at + ASKS_FOR <= now) {
                page.armed = None;
                changed = true;
            }
        }
        changed
    }

    /// The way of merging that was chosen last.
    pub(crate) fn last_method(&self) -> Option<&str> {
        self.last_method.as_deref()
    }

    pub(super) fn changes_at(&self) -> Option<Millis> {
        { self.pages.values().filter_map(|page| page.armed.as_ref()) }
            .map(|armed| armed.at + ASKS_FOR)
            .min()
    }
}

/// The open tab's pull request.
#[derive(Clone)]
pub(crate) struct Shown {
    /// Of its page.
    pub(crate) key: String,
    project: String,
    pub(crate) number: u64,
    pub(crate) payload: Value,
}

impl Shown {
    fn new(project: &str, host: Option<&str>, repository: &str, number: u64) -> Self {
        Self {
            key: pull_talk::page_key(project, host, repository, number),
            payload: pulls::reference(project, repository, number, host),
            number,
            project: project.to_owned(),
        }
    }
}

/// A merge that was confirmed: what was on the screen when it was, and when that was.
struct Asked {
    method: String,
    head: String,
    base: String,
    /// The checks that were on the page and had not passed, by name and status.
    troubled: Vec<(String, String)>,
    at: Millis,
    /// It was auto-merge that was confirmed. The host may merge at once on that too.
    auto: bool,
}

fn troubled(detail: &Detail) -> impl Iterator<Item = (&str, &str)> {
    let stands = ["failure", "cancelled", "pending", "action-required"];
    { detail.checks.iter() }
        .filter(move |check| stands.contains(&check.status.as_str()))
        .map(|check| (check.name.as_str(), check.status.as_str()))
}

impl Asked {
    /// Whether `detail` still is what the user said yes to. A check that stands in the way now
    /// must have stood so before; one that has passed since takes nothing away.
    fn holds(&self, detail: &Detail) -> bool {
        let mut seen: Vec<(&str, &str)> = { self.troubled.iter() }
            .map(|(name, status)| (name.as_str(), status.as_str()))
            .collect();
        let no_new_trouble = troubled(detail).all(|now| {
            let had = seen.iter().position(|one| *one == now);
            had.map(|at| seen.swap_remove(at)).is_some()
        });
        detail.head_sha.as_deref() == Some(self.head.as_str())
            && detail.base_branch == self.base
            && no_new_trouble
            && detail.merge_methods().contains(&self.method.as_str())
            && (!self.auto || pull_review::can_perform(detail, "enable-auto-merge"))
    }
}

/// What follows a read.
enum Then {
    Show,
    /// Nobody asked for it.
    Update,
    /// A merge was confirmed: it is sent if what is read still is what was asked about.
    Merge(Asked),
}

fn changed(number: u64) -> String {
    format!("Pull request #{number} has changed. Look at it again before merging.")
}

fn not_merged(auto: bool, number: u64, why: &str) -> String {
    let what = if auto {
        "enable auto-merge for"
    } else {
        "merge"
    };
    format!("Could not {what} pull request #{number}. {why}")
}

/// What the read after auto-merge was switched on or off shows.
fn say_auto(action: &str, number: u64, detail: &Detail) -> Notice {
    let armed = detail.merge_queue.is_some() || detail.auto_merge_enabled == Some(true);
    if detail.state == "merged" {
        Notice::success(format!("Pull request #{number} was merged"))
    } else if action == "disable-auto-merge" {
        if armed {
            Notice::warning(format!(
                "The host took it, but pull request #{number} is still set to merge."
            ))
        } else {
            Notice::success("Auto-merge disabled").text(format!("#{number}"))
        }
    } else if detail.merge_queue.is_some() {
        Notice::success(format!("Pull request #{number} is in the merge queue"))
    } else if armed {
        Notice::success("Auto-merge enabled").text(format!("#{number}"))
    } else {
        Notice::warning(format!(
            "The host took it, but auto-merge is not on for pull request #{number}."
        ))
    }
}

impl Main {
    /// The pull request the open thread's card names: the thread's own, else the branch's.
    #[must_use]
    pub fn thread_pull(&self) -> Option<PullRef> {
        let row = self.thread_row()?;
        let branch = self.git().and_then(|status| {
            let here = row.branch.is_none() || row.branch == status.ref_name;
            status.request.as_ref().filter(|_| here)
        });
        let Some(mut pull) = row.pull.clone() else {
            return branch.cloned();
        };
        // The branch's own change request says its title and state.
        if let Some(branch) = branch.filter(|branch| branch.number == pull.number) {
            pull.title = pull.title.or_else(|| branch.title.clone());
            pull.state = pull.state.or_else(|| branch.state.clone());
            pull.host = pull.host.or_else(|| branch.host.clone());
        }
        Some(pull)
    }

    /// Opens the page of the thread's pull request in the panel.
    pub fn open_pull(&mut self) {
        let Some(pull) = self.thread_pull() else {
            return;
        };
        self.open_surface(Surface::PullRequest {
            project: None,
            host: pull.host,
            repository: pull.repository,
            number: pull.number,
        });
    }

    /// The one beside the list of all pull requests while that page is open, else the one of the
    /// thread's tab.
    pub(crate) fn shown_pull(&self) -> Option<Shown> {
        if self.page() == Some(Open::Pulls) {
            let one = self.pulls.chosen()?;
            return Some(Shown::new(
                &one.project,
                Some(&one.host),
                &one.repository,
                one.number,
            ));
        }
        if let Some(one) = self.issues_page_pull() {
            return Some(Shown::new(
                &one.project,
                Some(&one.host),
                &one.repository,
                one.number,
            ));
        }
        // On the workflows page no panel is in sight: only what a run links to.
        if self.page() == Some(Open::Workflows) {
            let one = self.workflow_beside()?.pull()?;
            return Some(Shown::new(
                &one.project,
                one.host.as_deref(),
                &one.repository,
                one.number,
            ));
        }
        let Some(Surface::PullRequest {
            project,
            host,
            repository,
            number,
        }) = self.surface()
        else {
            return None;
        };
        let project = match project {
            Some(project) => project,
            None => &self.thread_row()?.project_id,
        };
        Some(Shown::new(project, host.as_deref(), repository, *number))
    }

    /// The pull request the open thread's card names, as a page is read for it.
    pub(crate) fn card_shown(&self) -> Option<Shown> {
        if self.page().is_some() {
            return None;
        }
        let pull = self.thread_pull()?;
        let project = &self.thread_row()?.project_id;
        Some(Shown::new(
            project,
            pull.host.as_deref(),
            &pull.repository,
            pull.number,
        ))
    }

    /// The page read for the card's pull request.
    pub(crate) fn card_pull_page(&self) -> Option<&Page> {
        let shown = self.card_shown()?;
        self.commits.pulls.pages.get(&shown.key)
    }

    /// The page kept under this key.
    pub(crate) fn pull_page_of(&self, key: &str) -> Option<&Page> {
        self.commits.pulls.pages.get(key)
    }

    /// What was last read of this pull request of the project, if that still holds.
    pub(crate) fn read_of(
        &self,
        project: &str,
        host: &str,
        repository: &str,
        number: u64,
    ) -> Option<&Detail> {
        let pages = &self.commits.pulls.pages;
        let page = [Some(host), None]
            .into_iter()
            .find_map(|host| pages.get(&Shown::new(project, host, repository, number).key))?;
        page.detail.as_ref().filter(|_| page.fresh)
    }

    /// Reads it, or reads it again from the host, unless it is being read or merged.
    pub(crate) fn read_shown(&mut self, shown: Shown, again: bool) {
        let page = self.commits.pulls.pages.get(&shown.key);
        let lost = page.is_some_and(|page| self.reached_since(page.lost));
        if page.is_some_and(|page| page.merging || (!lost && (!again || page.reading))) {
            return;
        }
        self.read_pull(shown, again || lost, Then::Show);
    }

    /// The thread list says something new of it.
    pub(crate) fn note_pull_listed(&mut self, key: &str) {
        if let Some(page) = self.commits.pulls.pages.get_mut(key) {
            page.reads.note_listed();
        }
    }

    /// Reads it from the host after something was written on it, shown or not.
    pub(crate) fn reread_pull(&mut self, shown: Shown) {
        let page = self.commits.pulls.pages.get(&shown.key);
        if page.is_some_and(|page| !page.merging) {
            self.read_pull(shown, true, Then::Show);
        }
    }

    /// Something was written on it: no merge is offered until it has been read again.
    pub(crate) fn doubt_pull_page(&mut self, key: &str) {
        if let Some(page) = self.commits.pulls.pages.get_mut(key) {
            page.fresh = false;
        }
    }

    /// How many reads of pull requests were begun.
    pub(crate) fn pull_reads(&self) -> u64 {
        self.commits.pulls.reads
    }

    /// Forgets the pages of these pull requests but `keep`, so that each is read afresh where it
    /// is opened next. One in sight is not emptied: it stays, as stale, and is read again. One
    /// that is being merged stays.
    pub(crate) fn forget_pull_pages_of(&mut self, repository: &str, numbers: &[u64], keep: &str) {
        let ends: Vec<String> = { numbers.iter() }
            .map(|number| format!("/{repository}#{number}").to_lowercase())
            .collect();
        let touched = |key: &str| {
            let key_lower = key.to_lowercase();
            key != keep && ends.iter().any(|end| key_lower.ends_with(end))
        };
        // In every pane: one that shows a pull request in a thread's tab has no conversation.
        let looked = self.of_all_panes(|main| [main.shown_pull(), main.card_shown()]);
        let mut in_sight: Vec<Shown> = looked.into_iter().flatten().flatten().collect();
        in_sight.retain(|shown| touched(&shown.key));
        in_sight.sort_by(|one, other| one.key.cmp(&other.key));
        in_sight.dedup_by(|one, other| one.key == other.key);
        self.commits.pulls.pages.retain(|key, page| {
            !touched(key) || page.merging || in_sight.iter().any(|shown| shown.key == *key)
        });
        for shown in in_sight {
            self.doubt_pull_page(&shown.key);
            self.reread_pull(shown);
        }
    }

    /// The page of the tab that is shown.
    #[must_use]
    pub fn pull_page(&self) -> Option<&Page> {
        let shown = self.shown_pull()?;
        self.commits.pulls.pages.get(&shown.key)
    }

    /// The state of this one and whether it is a draft, once its page was read.
    pub(crate) fn read_pull_state(&self, one: &Chosen) -> Option<(&str, bool)> {
        let shown = Shown::new(&one.project, Some(&one.host), &one.repository, one.number);
        let detail = self.commits.pulls.pages.get(&shown.key)?.detail.as_ref()?;
        Some((&detail.state, detail.is_draft))
    }

    /// No page asks to be pressed again any more: what is in front of the user has changed, or
    /// the user looked elsewhere. True when one did.
    pub(crate) fn disarm_pulls(&mut self) -> bool {
        self.disarm_pull_approval()
            | self.disarm_pull_branch()
            | self.disarm_merge()
            | self.close_pull_methods()
            | self.drop_stack_question()
            | self.disarm_row_merge()
    }

    /// The same for one page's merge button alone: a press anywhere but on it.
    pub(crate) fn disarm_merge_of(&mut self, key: &str) {
        if let Some(page) = self.commits.pulls.pages.get_mut(key) {
            page.armed = None;
        }
    }

    /// Every page's merge button.
    pub(crate) fn disarm_merge(&mut self) -> bool {
        let mut any = false;
        for page in self.commits.pulls.pages.values_mut() {
            any |= page.armed.take().is_some();
        }
        any
    }

    /// The clock on the wall, before what the server has said is taken.
    pub(crate) fn note_time(&mut self, now: Millis) {
        self.commits.pulls.now = now;
        self.updates.now = now;
    }

    /// The time last noted.
    pub(crate) fn time_noted(&self) -> Millis {
        self.commits.pulls.now
    }

    /// Whether what was pressed at `pressed` may no longer be sent: what had to be read first can
    /// have waited through the computer's sleep.
    pub(crate) fn pressed_too_long_ago(&self, pressed: Millis) -> bool {
        self.time_noted() - pressed > route::SEND_WITHIN
    }

    /// Reads the shown pull request, unless it is read or being read.
    pub fn load_shown_pull(&mut self) {
        self.check_pull_session();
        let Some(shown) = self.shown_pull() else {
            return;
        };
        let page = self.commits.pulls.pages.get(&shown.key);
        // One that was lost with the connection is read once more when it is shown.
        let lost = page.is_some_and(|page| !page.merging && self.reached_since(page.lost));
        if page.is_none() || lost {
            self.commits
                .pulls
                .pages
                .entry(shown.key.clone())
                .or_default();
            self.read_pull(shown, lost, Then::Show);
        }
    }

    /// Reads it again, from the host.
    pub fn refresh_pull(&mut self) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        if self.pull_page().is_some_and(|page| !page.merging) {
            self.stale_pull_artifacts();
            self.read_pull(shown, true, Then::Show);
        }
        self.load_pull_guide();
    }

    /// `from_host`: past what the server keeps.
    fn read_pull(&mut self, shown: Shown, from_host: bool, then: Then) {
        self.commits.pulls.reads += 1;
        // What a button asked about may not be so after this.
        self.disarm_pull_branch();
        self.load_pull_threads(&shown);
        let number = self.commits.pulls.reads;
        let page = self
            .commits
            .pulls
            .pages
            .entry(shown.key.clone())
            .or_default();
        page.number = number;
        page.reads.begin(&shown.payload);
        page.reading = true;
        page.armed = None;
        page.error = None;
        page.said_error = None;
        page.lost = None;
        // Asked again for every read: what it was may be so no longer.
        page.stack = Stack::Unknown;
        page.stack_number = None;
        page.above = None;
        if !from_host {
            self.ask_pull(shown, number, then);
            return;
        }
        let payload = json!({ "reference": shown.payload });
        let mut call = Call::change(pulls::INVALIDATE, payload);
        if matches!(then, Then::Merge(_)) {
            call = call.within(CONFIRMED_WITHIN);
        }
        self.call(call, move |main, answer| {
            if main.read_page(&shown.key, number).is_none() {
                return;
            }
            // A server that was not reached is not asked to merge later.
            if let (Then::Merge(_), Err(refusal)) = (&then, &answer)
                && refusal.tag == NOT_REACHED
            {
                let words = refusal_words(refusal);
                let lost = main.lost_on(refusal);
                if let Some(page) = main.read_page(&shown.key, number) {
                    page.fresh = false;
                    page.error = Some(words.clone());
                    page.lost = lost;
                }
                let auto = matches!(&then, Then::Merge(asked) if asked.auto);
                let words = not_merged(auto, shown.number, &words);
                main.drop_merge(&shown, words);
                return;
            }
            // Forgotten or not, the read says what the host has.
            main.ask_pull(shown, number, then);
        });
    }

    /// Something was done with this one elsewhere: the page that shows it reads again, and one
    /// that is not shown is read afresh when it is.
    pub(crate) fn forget_pull_page(&mut self, entry: &Entry) {
        let shown = Shown::new(
            &entry.project_id,
            Some(&entry.host),
            &entry.repository,
            entry.number,
        );
        if self.shown_pull().is_some_and(|one| one.key == shown.key) {
            self.refresh_pull();
        } else {
            // One that was confirmed and not yet sent goes with its page.
            if { self.commits.pulls.pages.get(&shown.key) }.is_some_and(|page| page.merging) {
                self.pull_branch_unsent(&shown.key);
            }
            self.commits.pulls.pages.remove(&shown.key);
        }
    }

    /// The read that follows says what became of auto-merge. False where there is no page.
    pub(crate) fn report_auto_merge(&mut self, key: &str, action: &'static str) -> bool {
        let page = self.commits.pulls.pages.get_mut(key);
        page.map(|page| page.report_auto = Some(action)).is_some()
    }

    /// The page, while read `number` of it is still the last one.
    fn read_page(&mut self, key: &str, number: u64) -> Option<&mut Page> {
        let page = self.commits.pulls.pages.get_mut(key)?;
        (page.number == number).then_some(page)
    }

    /// A confirmed merge that is not sent.
    fn drop_merge(&mut self, shown: &Shown, why: String) {
        self.notify(Notice::error(why));
        let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) else {
            return;
        };
        page.merging = false;
        page.reading = false;
        // Auto-merge that was not sent runs no more.
        self.pull_branch_unsent(&shown.key);
        let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) else {
            return;
        };
        // The read before a merge leaves the conversation out, and took the place of one that
        // may have been asking for it.
        if page.talk.is_none() {
            let number = page.number;
            self.ask_activity(shown, number, false);
        }
    }

    fn heard_activity(&mut self, key: &str, number: u64, answer: Result<Value, Refusal>) {
        let lost = answer.as_ref().err().and_then(|one| self.lost_on(one));
        let Some(page) = self.read_page(key, number) else {
            return;
        };
        page.lost = page.lost.or(lost);
        match answer {
            Ok(mut answer) => {
                page.said_error = None;
                page.loaded.put(&mut answer);
                self.keeping_spoken(|main| {
                    if let Some(page) = main.commits.pulls.pages.get_mut(key) {
                        page.talk = Some(pull_talk::read(&answer));
                    }
                    main.pull_talk.read_back(key);
                    main.hear_pull_activity(key, &answer);
                    main.settle_pull_link(key);
                });
                self.hear_pull_verdicts(key, &answer);
                self.reach_pull_rewrite(key);
            }
            Err(refusal) => page.said_error = Some(refusal_words(&refusal)),
        }
    }

    /// What was asked for of long threads on this page.
    pub(crate) fn pull_loaded(&mut self, key: &str) -> Option<&mut pull_talk::Loaded> {
        let page = self.commits.pulls.pages.get_mut(key);
        page.map(|page| &mut page.loaded)
    }

    /// The conversation was added to: the page draws it from the new activity.
    pub(crate) fn retalk_pull(&mut self, key: &str, activity: &Value) {
        if let Some(page) = self.commits.pulls.pages.get_mut(key) {
            page.talk = Some(pull_talk::read(activity));
        }
        self.hear_pull_activity(key, activity);
    }

    fn ask_pull(&mut self, shown: Shown, number: u64, then: Then) {
        let mut payload = shown.payload.clone();
        payload["allowStale"] = false.into();
        let merges = matches!(then, Then::Merge(_));
        self.note_pull_asked(&shown.key, number);
        // A read is asked again on a new connection, however late that is. Not this one.
        let call = if merges {
            Call::change(pulls::DETAIL, payload).within(CONFIRMED_WITHIN)
        } else {
            Call::read(pulls::DETAIL, payload)
        };
        let asked = shown.clone();
        self.call(call, move |main, answer| {
            main.keeping_spoken(|main| main.read_detail(shown, number, answer, then));
        });
        if !merges {
            self.ask_activity(&asked, number, false);
        }
    }

    fn read_detail(
        &mut self,
        shown: Shown,
        number: u64,
        answer: Result<Value, Refusal>,
        then: Then,
    ) {
        let lost = answer.as_ref().err().and_then(|one| self.lost_on(one));
        if self.read_page(&shown.key, number).is_some() {
            // What a question was asked about may not be so any more.
            self.disarm_pull_branch_of(&shown.key);
        }
        let Some(page) = self.read_page(&shown.key, number) else {
            return;
        };
        page.reading = false;
        page.armed = None;
        page.lost = page.lost.or(lost);
        let read = match answer {
            Ok(answer) => {
                serde_json::from_value::<Detail>(answer).map_err(|error| error.to_string())
            }
            Err(refusal) => Err(refusal_words(&refusal)),
        };
        let detail = match read {
            Ok(mut detail) => {
                page.reads.keep_newer_checks(&mut detail);
                detail
            }
            Err(words) => {
                page.fresh = false;
                page.error = Some(words.clone());
                if std::mem::take(&mut page.report) {
                    self.notify(Notice::warning(format!(
                        "Pull request #{} may not be merged yet; it could not be read to check.",
                        shown.number
                    )));
                }
                let asked = self
                    .read_page(&shown.key, number)
                    .and_then(|page| page.report_auto.take());
                if let Some(action) = asked {
                    let what = if action == "disable-auto-merge" {
                        "may still be set to merge"
                    } else {
                        "may have been merged"
                    };
                    self.notify(Notice::warning(format!(
                        "Pull request #{} {what}; it could not be read to check.",
                        shown.number
                    )));
                }
                if let Then::Merge(asked) = &then {
                    let why = not_merged(asked.auto, shown.number, &words);
                    self.drop_merge(&shown, why);
                }
                // The stack is read after the page, so it is not read either.
                self.heard_stack(&shown.key, number, None);
                return;
            }
        };
        let open = detail.state == "open";
        // What was on the page before this read is what was shown.
        let shown_head = page.detail.as_ref().and_then(|one| one.head_sha.clone());
        page.seen_head = { page.seen_head.take() }
            .or(shown_head)
            .or_else(|| detail.head_sha.clone());
        let report = std::mem::take(&mut page.report);
        let stacked = detail.may_be_stacked();
        let holds = match &then {
            Then::Merge(asked) => asked.holds(&detail),
            _ => true,
        };
        let queued = detail.merge_queue.is_some();
        let armed = detail.auto_merge_enabled == Some(true);
        // A method the host is newly set to merge by wins over one chosen before.
        let before = { page.detail.as_ref() }.and_then(|one| one.auto_merge_method.as_deref());
        if detail.auto_merge_method.is_some() && detail.auto_merge_method.as_deref() != before {
            page.method = None;
        }
        let said = { page.report_auto.take() }.map(|one| say_auto(one, shown.number, &detail));
        page.detail = Some(detail);
        page.fresh = true;
        let page_stack = page.stack;
        self.pull_head_read(&shown.key);
        self.pull_checks_read(&shown.key);
        // Commits pushed since the Code tab was read are read now, not at the next change of
        // the view.
        self.follow_pull_code();
        if report && open {
            let number = shown.number;
            self.notify(Notice::warning(if queued {
                format!("Not merged yet: pull request #{number} is queued.")
            } else if armed {
                format!("Not merged yet: auto-merge is on for pull request #{number}.")
            } else {
                format!("Not merged yet: pull request #{number} is still open.")
            }));
        }
        if let Some(said) = said {
            self.notify(said);
        }
        // The stack has times of its own, once it is known.
        let known = matches!(page_stack, Stack::Alone | Stack::Stacked);
        let stacked = stacked && !(known && matches!(then, Then::Update));
        let merge = match then {
            Then::Merge(asked) if holds => Some(asked),
            Then::Merge(_) => {
                self.drop_merge(&shown, changed(shown.number));
                None
            }
            Then::Show | Then::Update => None,
        };
        match merge {
            Some(asked) if !stacked => self.run_merge(shown, asked),
            merge if stacked => self.ask_stack(shown, number, merge),
            _ => {}
        }
    }

    /// `merge`: what is sent if the host has the pull request in no stack.
    fn ask_stack(&mut self, shown: Shown, number: u64, merge: Option<Asked>) {
        self.note_stack_asked(&shown.key, number);
        let payload = shown.payload.clone();
        let call = if merge.is_some() {
            Call::change(pulls::STACK, payload).within(CONFIRMED_WITHIN)
        } else {
            Call::read(pulls::STACK, payload)
        };
        self.call(call, move |main, answer| {
            if main.read_page(&shown.key, number).is_none() {
                return;
            }
            main.heard_stack(&shown.key, number, answer.as_ref().ok());
            let lost = answer.as_ref().err().and_then(|one| main.lost_on(one));
            let Some(page) = main.read_page(&shown.key, number) else {
                return;
            };
            Self::note_stack_heard(page);
            let known = matches!(page.stack, Stack::Alone | Stack::Stacked);
            if answer.is_err() && known && merge.is_none() {
                // It could not be read again: it is what it was.
                Self::note_stack_missed(page);
                return;
            }
            page.lost = page.lost.or(lost);
            page.stack_number = answer.as_ref().ok().and_then(|one| one["number"].as_u64());
            let layers = answer
                .as_ref()
                .ok()
                .and_then(|one| one["layers"].as_array());
            page.above = layers.and_then(|layers| {
                let mine = |layer: &Value| layer["number"].as_u64() == Some(shown.number);
                let mut above = layers.iter().skip_while(|layer| !mine(layer)).skip(1);
                above.find(|layer| layer["state"] == "open")?["number"].as_u64()
            });
            page.stack = match &answer {
                Ok(Value::Null) => Stack::Alone,
                Ok(_) => Stack::Stacked,
                Err(_) => Stack::Failed,
            };
            let Some(asked) = merge else { return };
            match answer {
                Ok(Value::Null) => main.run_merge(shown, asked),
                Ok(_) => main.drop_merge(&shown, changed(shown.number)),
                Err(refusal) => {
                    let why = not_merged(asked.auto, shown.number, &refusal_words(&refusal));
                    main.drop_merge(&shown, why);
                }
            }
        });
    }

    /// The way the merge button merges.
    #[must_use]
    pub fn merge_method(&self) -> Option<String> {
        let shown = self.shown_pull()?;
        let page = self.commits.pulls.pages.get(&shown.key)?;
        let allowed = page.detail.as_ref()?.merge_methods();
        let config = self.settings.config().value();
        let wanted = [
            // Where the host is already going to merge it, the way it was told.
            { page.method.as_deref() }.or(page.detail.as_ref()?.auto_merge_method.as_deref()),
            pulls::default_method(config, &shown.project),
            self.commits.pulls.last_method.as_deref(),
        ];
        pulls::preselected(&allowed, wanted).map(str::to_owned)
    }

    pub fn choose_merge_method(&mut self, method: &str) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        self.commits.pulls.last_method = Some(method.to_owned());
        if let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) {
            page.method = Some(method.to_owned());
            page.armed = None;
        }
        self.disarm_pull_branch();
    }

    /// "Load new commits": from now on merges and reviews apply to `head`.
    pub fn load_pull_commits(&mut self, page: &str, head: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        if let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) {
            page.seen_head = Some(head.to_owned());
            page.armed = None;
        }
        self.refresh_pull();
    }

    pub(crate) fn merge_asked(&self) -> Option<Millis> {
        { self.pull_page().and_then(|page| page.armed.as_ref()) }.map(|armed| armed.at)
    }

    /// The first press asks, a second one while it asks merges.
    pub fn merge_pull(&mut self, now: Millis) {
        if !self.pull_may_write() {
            return;
        }
        let (Some(shown), Some(method)) = (self.shown_pull(), self.merge_method()) else {
            return;
        };
        self.note_time(now);
        let running = self.pull_branch_running().is_some();
        self.disarm_pull_branch();
        let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) else {
            return;
        };
        if page.merging || page.reading || !page.offers_merge() || running {
            return;
        }
        let asking = { page.armed.as_ref() }.filter(|armed| now < armed.at + ASKS_FOR);
        let Some(armed) = asking else {
            // Marked as chosen, whatever the settings come to say.
            page.method = Some(method.clone());
            page.armed = Some(Armed { at: now, method });
            return;
        };
        let method = armed.method.clone();
        self.confirm_merge(shown, method, false, now);
    }

    /// A merge or auto-merge was confirmed: the pull request is read again, and it is sent if
    /// what is read still is what was on the screen.
    pub(crate) fn confirm_merge(&mut self, shown: Shown, method: String, auto: bool, now: Millis) {
        if self.pull_stack_holds(&shown) {
            return;
        }
        let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) else {
            return;
        };
        let head = page.seen_head().map(str::to_owned);
        let (Some(detail), Some(head)) = (&page.detail, head) else {
            return;
        };
        let asked = Asked {
            method,
            head,
            base: detail.base_branch.clone(),
            troubled: troubled(detail)
                .map(|(name, status)| (name.to_owned(), status.to_owned()))
                .collect(),
            at: now,
            auto,
        };
        page.merging = true;
        self.notice = None;
        self.read_pull(shown, true, Then::Merge(asked));
    }

    fn run_merge(&mut self, shown: Shown, asked: Asked) {
        if self.pressed_too_long_ago(asked.at) {
            let why = "Reading it again took more than 15 seconds. Nothing was sent.";
            self.drop_merge(&shown, not_merged(asked.auto, shown.number, why));
            return;
        }
        if asked.auto {
            if let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) {
                page.merging = false;
            }
            let payload = pull_branch::payload(
                shown.payload.clone(),
                "enable-auto-merge",
                Some(&asked.method),
                None,
                Some(&asked.head),
            );
            self.send_pull_branch(shown, "enable-auto-merge", payload, None);
            return;
        }
        let payload = pulls::merge_payload(
            shown.payload.clone(),
            &asked.method,
            Some(asked.head.as_str()),
        );
        let call = Call::change(pulls::RUN_ACTION, payload)
            .within(MERGE_WITHIN)
            .since(asked.at);
        self.call(call, move |main, answer| {
            let number = shown.number;
            if let Some(page) = main.commits.pulls.pages.get_mut(&shown.key) {
                page.merging = false;
                // Whatever was answered, what is on the page is from before it.
                page.fresh = false;
            }
            // The list beside it is of before the merge.
            if main.shows_page(Open::Pulls) {
                main.refresh_pulls();
            }
            let refusal = match answer {
                // "Merge" may have queued it or switched on auto-merge, also after the user left.
                Ok(_) => {
                    if let Some(page) = main.commits.pulls.pages.get_mut(&shown.key) {
                        page.report = true;
                    }
                    return main.read_pull(shown, true, Then::Show);
                }
                Err(refusal) => refusal,
            };
            let words = refusal_words(&refusal);
            // No answer, or the server's words for a host that did not answer in time: the
            // merge may have arrived there all the same.
            let unanswered = pull_review::unsure(&refusal);
            main.notify(Notice::error(if refusal.never_sent() {
                not_merged(false, number, &words)
            } else if refusal.tag == NOT_REACHED {
                format!("No answer came; pull request #{number} may have been merged")
            } else if unanswered {
                format!("{words} Pull request #{number} may have been merged.")
            } else {
                let words = if words.is_empty() { REFUSED } else { &words };
                not_merged(false, number, words)
            }));
            // Merged or not, the host may have something new to say.
            if main.shown_pull().is_some_and(|one| one.key == shown.key) {
                main.refresh_pull();
            } else {
                main.commits.pulls.pages.remove(&shown.key);
            }
        });
    }
}
