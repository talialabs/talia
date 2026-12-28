//! The open pull request, and the one on the details card, are read again by themselves, at the web
//! app's times (`usePullRequestDetail`, `PullRequestDetailPanel`, `ThreadDetailsPrRow` and
//! `state/pullRequests.ts`): on their clocks,
//! when somebody comes back to the app, when the server says that it may have changed, and over a
//! new connection. What was read stays on the page until the answer is there, and stays when none
//! comes.

use std::collections::HashSet;

use serde_json::Value;
use talia_native_client::commits::pulls::{ACTIVITY, DETAIL, Detail};
use talia_native_client::connection::State as Connection;
use talia_native_client::pull_refresh::{self, Checks, Heard, Told, checks_every};
use talia_native_client::time::Millis;
use talia_native_client::{Call, News, Refusal};

use super::{Page, Shown, Then};
use crate::app::Main;
use crate::app::in_use::{Look, Place};

/// A little more than the server holds it (`refreshIntervalMs`).
const DETAIL_EVERY: Millis = 65_000;
/// The same for the row of the details card (`ThreadDetailsPrRow`), which rests with the user.
const CARD_EVERY: Millis = 10 * 60_000;
/// What is younger is not read again when it comes on the screen (`staleTimeMs`).
const FRESH: Millis = 60_000;
const CHECKS_FRESH: Millis = 45_000;
/// Nor on coming back to the app (`LIVE_REFRESH_MIN_INTERVAL_MS`).
const JUST_READ: Millis = 10_000;

#[derive(Default)]
pub(super) struct State {
    /// During a look. What is asked for between two is as old as the next one says: the last can be
    /// long ago.
    now: Option<Millis>,
    /// What was on the screen at the last look, and whether as a page or on the details card.
    shown: HashSet<(String, Where)>,
    /// Which connection it was at the last look (`Main::handoff`): it can go and come between two.
    connection: Option<u64>,
    following: Option<u64>,
    heard: Heard,
}

/// Where a pull request is on the screen. The card shows neither its conversation nor its stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Where {
    Page,
    Card,
}

/// One of the questions a page is read with.
#[derive(Debug, Default)]
struct Part {
    asked: Option<Millis>,
    waiting: bool,
    /// The server said that it may have changed.
    told: bool,
    /// It could not be read again: once more with the next read of the page.
    missed: bool,
}

impl Part {
    fn ask(&mut self, now: Option<Millis>) {
        *self = Self {
            asked: now,
            waiting: true,
            ..Self::default()
        };
    }

    /// Since it was asked for.
    fn age(&self, now: Millis) -> Millis {
        self.asked.map_or(0, |asked| now - asked)
    }
}

/// When a page was read, by its parts.
#[derive(Debug, Default)]
pub(super) struct Reads {
    /// The pull request, as the server is asked for it.
    of: Value,
    detail: Part,
    activity: Part,
    stack: Part,
    checks: Part,
    /// Since when the thread list says something else of it than when it was read. The server may
    /// hold an older answer for a while, so one read may not be enough.
    listed: Part,
    /// What is on its way is the read that was enough for that, if it comes.
    for_listed: bool,
    /// The change the conversation was last read for.
    talked: Option<String>,
    /// The host does not tell the checks alone.
    no_checks: bool,
    /// The checks that were read alone last.
    alone: Option<Checks>,
}

impl Reads {
    /// All of it is asked for: what is on its way for the page is not heard any more.
    pub(super) fn begin(&mut self, of: &Value) {
        self.of = of.clone();
        self.detail.waiting = false;
        self.activity.waiting = false;
        self.stack.waiting = false;
        self.checks.waiting = false;
        self.listed = Part::default();
        self.for_listed = false;
        self.talked = None;
    }

    /// The server may hold a detail longer than the checks alone.
    pub(super) fn keep_newer_checks(&self, detail: &mut Detail) {
        if let Some(checks) = &self.alone {
            checks.put(detail, false);
        }
    }

    /// The thread list says something else of it now.
    pub(super) fn note_listed(&mut self) {
        self.listed = Part {
            told: true,
            ..Part::default()
        };
    }

    /// The detail is asked for again. What the server holds is no older than `FRESH`.
    fn ask_detail(&mut self, now: Option<Millis>) {
        self.detail.ask(now);
        let enough = now.is_some_and(|now| self.listed.age(now) >= FRESH);
        self.for_listed = self.listed.told && enough;
        self.listed.told &= !enough;
    }

    /// It could not be read. What the thread list said is still to be read, at the next time.
    fn missed_detail(&mut self) {
        self.listed.told |= std::mem::take(&mut self.for_listed);
    }

    /// What was asked for since the last look was asked for now.
    fn date(&mut self, now: Millis) {
        for part in [
            &mut self.detail,
            &mut self.activity,
            &mut self.stack,
            &mut self.checks,
            &mut self.listed,
        ] {
            part.asked.get_or_insert(now);
        }
    }

    /// It may all have changed. What is on its way is asked again on the new connection as it is.
    fn doubt(&mut self) {
        for part in [&mut self.detail, &mut self.activity, &mut self.stack] {
            part.told |= !part.waiting;
        }
    }
}

/// What a page is due for.
#[derive(Default)]
struct Due {
    detail: bool,
    activity: bool,
    stack: bool,
    checks: bool,
    threads: bool,
    /// When to look again.
    next: Millis,
}

impl Page {
    /// `alone`: the server can be asked for the checks alone.
    fn due(&mut self, now: Millis, look: Look, at: Where, appears: bool, alone: bool) -> Due {
        let reads = &mut self.reads;
        let whole = at == Where::Page;
        // On the card one that is over is not looked at again.
        let open = whole || { self.detail.as_ref() }.is_none_or(|read| read.state == "open");
        let every = if whole || reads.listed.told {
            DETAIL_EVERY
        } else {
            CARD_EVERY
        };
        let clock = whole || look.used && (open || reads.listed.told);
        let stale = |age: Millis, fresh: Millis| appears && age >= fresh;
        let returned = |age: Millis| look.came && age >= JUST_READ;
        let age = reads.detail.age(now);
        let idle = !self.reading && !reads.detail.waiting;
        let told = reads.detail.told;
        let late = clock && age >= every;
        let detail = idle && (told || stale(age, FRESH) || open && returned(age) || late);
        let wait = if detail { every } else { every - age };
        let mut due = Due {
            detail,
            threads: whole && idle && told,
            // Past its time and still on its way, its answer is what is waited for.
            next: now + if wait > 0 { wait } else { every },
            ..Due::default()
        };
        let Some(read) = self.detail.as_ref().filter(|_| !self.reading) else {
            return due;
        };
        if whole && !reads.activity.waiting {
            // The first one came along with the page.
            let changed = read.updated_at.clone().unwrap_or_default();
            let moved = *reads.talked.get_or_insert_with(|| changed.clone()) != changed;
            let age = reads.activity.age(now);
            let again = reads.activity.told || reads.activity.missed && detail;
            due.activity = again || moved || stale(age, FRESH);
        }
        if whole && read.may_be_stacked() && !reads.stack.waiting {
            let age = reads.stack.age(now);
            let again = reads.stack.told || reads.stack.missed && detail;
            due.stack = again || stale(age, FRESH);
        }
        // They have a clock of their own, as they change while nothing else does.
        if alone && read.state == "open" && !reads.no_checks {
            let every = checks_every(&read.checks);
            let age = reads.checks.age(now);
            let wanted = stale(age, CHECKS_FRESH) || returned(age) || look.used && age >= every;
            // A page that is read brings them.
            due.checks = wanted && idle && !detail && !reads.checks.waiting;
            if look.used {
                let wait = if age < every { every - age } else { every };
                due.next = due.next.min(now + wait);
            }
        }
        due
    }
}

impl Main {
    /// Reads of the pull requests on the screen what is due. Returns when to look again.
    pub(in crate::app) fn pull_watch_tick(
        &mut self,
        now: Millis,
        look: Look,
        place: Place,
    ) -> Option<Millis> {
        self.commits.pulls.watch.now = Some(now);
        let next = self.read_due_pulls(now, look, place);
        self.commits.pulls.watch.now = None;
        next
    }

    fn read_due_pulls(&mut self, now: Millis, look: Look, place: Place) -> Option<Millis> {
        let connection = self.handoff.connections;
        let pulls = &mut self.commits.pulls;
        for page in pulls.pages.values_mut() {
            page.reads.date(now);
        }
        let before = pulls.watch.connection.replace(connection);
        if before.is_some_and(|before| before != connection) {
            // A page that is being read is read on it already.
            for page in pulls.pages.values_mut().filter(|page| !page.reading) {
                page.reads.doubt();
            }
        }
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return None;
        }
        let before = std::mem::take(&mut pulls.watch.shown);
        if pulls.pages.is_empty() || place == Place::Covered {
            return None;
        }
        let looked = self.of_all_panes(Self::shown_pull);
        let pages = looked.into_iter().flatten().map(|one| (one, Where::Page));
        let card = (place == Place::Front)
            .then(|| self.card_in_sight())
            .flatten();
        let card = card.map(|one| (one, Where::Card));
        let mut shown: Vec<(Shown, Where)> = pages.chain(card).collect();
        // Stable: one that is on the card too is looked after as a page.
        shown.sort_by(|(one, _), (other, _)| one.key.cmp(&other.key));
        shown.dedup_by(|(one, _), (other, _)| one.key == other.key);
        shown.retain(|(one, _)| self.commits.pulls.pages.contains_key(&one.key));
        if shown.is_empty() {
            return None;
        }
        self.follow_pull_refreshes();
        if shown.iter().any(|(_, at)| *at == Where::Page) {
            self.follow_linked_threads();
        }
        let can = &self.server_config().value()["environment"]["capabilities"];
        let alone = can["pullRequestChecks"] == true;
        let keys = shown.iter().map(|(one, at)| (one.key.clone(), *at));
        self.commits.pulls.watch.shown = keys.collect();
        let mut next: Option<Millis> = None;
        for (one, at) in shown {
            let appears = !before.contains(&(one.key.clone(), at));
            let Some(page) = self.commits.pulls.pages.get_mut(&one.key) else {
                continue;
            };
            // The merge reads it.
            if page.merging {
                continue;
            }
            let number = page.number;
            let due = page.due(now, look, at, appears, alone);
            next = Some(next.map_or(due.next, |next| next.min(due.next)));
            if due.threads || at == Where::Page && self.pull_links_changed(&one.key) {
                self.load_pull_threads(&one);
            }
            if due.activity {
                self.ask_activity(&one, number, true);
            }
            if due.stack {
                self.ask_stack(one.clone(), number, None);
            }
            if due.checks {
                self.ask_checks(&one, number);
            }
            if due.detail {
                self.ask_detail_again(one, number);
            }
        }
        next
    }

    /// The pull request on the details card, where that is drawn and has a row for it.
    fn card_in_sight(&self) -> Option<Shown> {
        let row = |main: &Self| main.card_drawn() && main.card_shows("branch");
        let seen = |main: &Self| { main.card_shown() }.filter(|_| row(main));
        self.with_pane(self.card_pane()?, seen)?
    }

    pub(in crate::app) fn follow_pull_refreshes(&mut self) {
        if self.commits.pulls.watch.following.is_some() {
            return;
        }
        let number = self.follow(pull_refresh::follow(), |main, news| match news {
            News::Again => {}
            News::Values(signals) => {
                for signal in signals {
                    if let Some(told) = main.commits.pulls.watch.heard.hear(signal) {
                        main.pulls_told(&told);
                        main.pull_list_told(&told);
                    }
                }
            }
            // A server that does not have it: there are the clocks.
            News::Ended(why) => main.ended_with(why.as_ref(), Self::forget_pull_refreshes),
        });
        self.commits.pulls.watch.following = Some(number);
    }

    fn forget_pull_refreshes(&mut self) {
        self.commits.pulls.watch.following = None;
    }

    /// The server says that these may have changed. One that is not on the screen is read when it
    /// comes there.
    fn pulls_told(&mut self, told: &Told) {
        for page in self.commits.pulls.pages.values_mut() {
            let reads = &mut page.reads;
            if told.covers(&reads.of) {
                reads.detail.told = true;
                reads.activity.told = true;
            }
            reads.stack.told |= told.covers_stack(&reads.of);
        }
    }

    /// The page is asked for by somebody, and says so.
    pub(super) fn note_pull_asked(&mut self, key: &str, number: u64) {
        let now = self.commits.pulls.watch.now;
        if let Some(page) = self.read_page(key, number) {
            page.reads.detail.ask(now);
            page.reads.detail.waiting = false;
            // They come along.
            page.reads.checks.asked = now;
        }
    }

    pub(super) fn note_stack_asked(&mut self, key: &str, number: u64) {
        let now = self.commits.pulls.watch.now;
        if let Some(page) = self.read_page(key, number) {
            page.reads.stack.ask(now);
        }
    }

    pub(super) fn note_stack_heard(page: &mut Page) {
        page.reads.stack.waiting = false;
    }

    pub(super) fn note_stack_missed(page: &mut Page) {
        page.reads.stack.missed = true;
    }

    fn ask_detail_again(&mut self, shown: Shown, number: u64) {
        let now = self.commits.pulls.watch.now;
        let Some(page) = self.read_page(&shown.key, number) else {
            return;
        };
        page.reads.ask_detail(now);
        let mut payload = shown.payload.clone();
        payload["allowStale"] = false.into();
        self.call(Call::read(DETAIL, payload), move |main, answer| {
            main.keeping_spoken(|main| main.read_detail_again(shown, number, answer));
        });
    }

    fn read_detail_again(&mut self, shown: Shown, number: u64, answer: Result<Value, Refusal>) {
        let Some(page) = self.read_page(&shown.key, number) else {
            return;
        };
        page.reads.detail.waiting = false;
        let read = answer.ok().and_then(|answer| {
            let read = serde_json::from_value::<Detail>(answer.clone()).ok()?;
            Some((answer, read))
        });
        let Some((answer, mut read)) = read else {
            page.reads.missed_detail();
            return;
        };
        page.error = None;
        page.lost = None;
        page.reads.keep_newer_checks(&mut read);
        if let Some(held) = &mut page.detail {
            held.observed_at = read.observed_at;
            // Nothing new: what a button asks may still be answered. After a read that failed the
            // stack is not known either.
            if *held == read && page.fresh {
                return;
            }
        }
        self.read_detail(shown, number, Ok(answer), Then::Update);
    }

    fn ask_checks(&mut self, shown: &Shown, number: u64) {
        let now = self.commits.pulls.watch.now;
        let Some(page) = self.read_page(&shown.key, number) else {
            return;
        };
        page.reads.checks.ask(now);
        let key = shown.key.clone();
        let call = pull_refresh::checks(shown.payload.clone());
        self.call(call, move |main, answer| {
            let Some(page) = main.read_page(&key, number) else {
                return;
            };
            page.reads.checks.waiting = false;
            let Ok(answer) = answer else { return };
            if answer.is_null() {
                page.reads.no_checks = true;
                return;
            }
            let Ok(checks) = serde_json::from_value::<Checks>(answer) else {
                return;
            };
            let Some(held) = &mut page.detail else {
                return;
            };
            let mut read = held.clone();
            checks.put(&mut read, true);
            // Known to be so since then, also where nothing is new.
            read.observed_at = read.observed_at.max(checks.seen());
            held.observed_at = read.observed_at;
            page.reads.alone = Some(checks);
            if *held == read {
                return;
            }
            page.detail = Some(read);
            // What a question was asked about may not be so any more.
            page.armed = None;
            main.disarm_pull_branch_of(&key);
            main.pull_checks_read(&key);
        });
    }

    /// Asks for the conversation; `again` when nobody asked for it, and then it is not said that
    /// it could not be read.
    pub(super) fn ask_activity(&mut self, shown: &Shown, number: u64, again: bool) {
        let now = self.commits.pulls.watch.now;
        if let Some(page) = self.read_page(&shown.key, number) {
            page.reads.activity.ask(now);
            let read = page.detail.as_ref().filter(|_| again);
            page.reads.talked = read.map(|read| read.updated_at.clone().unwrap_or_default());
        }
        let call = Call::read(ACTIVITY, shown.payload.clone());
        let key = shown.key.clone();
        self.call(call, move |main, answer| {
            if let Some(page) = main.read_page(&key, number) {
                page.reads.activity.waiting = false;
                page.reads.activity.missed = answer.is_err();
                if again && answer.is_err() && page.talk.is_some() {
                    return;
                }
                main.heard_activity(&key, number, answer);
            }
        });
    }
}
