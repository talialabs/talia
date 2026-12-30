//! The times until a limit is reset go down while they are looked at: those on the usage page and
//! those in the details card. They say minutes, so once a minute is enough. And what is read again
//! when such a time has come, until a reading is newer.

use std::collections::HashMap;
use std::time::Duration;

use rune::{Tx, WakeKey};
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::usage::pools::{self, Overdue, Segment};

use super::pages::Page;
use super::{App, Main};

const WAKE: WakeKey = WakeKey::new(294);
const MINUTE: Millis = 60_000;
/// Between a reading after a reset that brought nothing newer and the next, of a server that does
/// not make up for it itself.
const WAITS: [Millis; 6] = [15_000, 30_000, 60_000, 60_000, 120_000, 300_000];
/// How long a server that does is waited for.
const LEFT_TO_SERVER: Millis = 90_000;
/// Resets nearer to each other than this are one.
const SAME: Millis = 600_000;
/// How far the configuration may come behind the answer to a reading.
const BEHIND: Millis = 1_500;
/// How long it is said that a reading brought nothing.
const TOLD: Millis = 60_000;

/// Until the next full minute.
fn left(now: Millis) -> Duration {
    Duration::from_millis((MINUTE - now.rem_euclid(MINUTE)).unsigned_abs())
}

/// By the time of day, which goes on while the computer sleeps. By the computer's own clock: that of
/// a scene stands still, and would wake at once and again.
fn wake(after: Duration, tx: &mut Tx) {
    let after = Millis::try_from(after.as_millis()).unwrap_or(MINUTE);
    tx.wake_at_unix_key(WAKE, crate::clock() + after);
}

impl App {
    pub(super) fn limits_tick(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let (changed, next) = self.count_limits_down(now, tx.window_visible());
        match next {
            Some(next) => wake(next, tx),
            None => tx.cancel_wake(WAKE),
        }
        changed
    }

    /// A time came into the card, perhaps after the last look at what is due.
    pub(crate) fn limits_time_came(&mut self, tx: &mut Tx) {
        wake(left(self.time()), tx);
    }

    /// Whether a time that is on the screen says something else by now, and how long until it does
    /// again: none while there is no such time, or the window is not `seen`.
    #[doc(hidden)]
    pub fn count_limits_down(&mut self, now: Millis, seen: bool) -> (bool, Option<Duration>) {
        if !seen {
            return (false, None);
        }
        let mut shown = false;
        let mut changed = self.each_on_window(|app| {
            let on = app.main().is_some_and(Main::shows_usage);
            shown |= on;
            on && app.count_page_down(now)
        });
        if self.card_times.get() {
            shown = true;
            changed |= self.now / MINUTE != now / MINUTE;
        }
        let minute = left(now);
        let sooner = self.next_limits_look(now);
        let sooner = sooner.map(|at| Duration::from_millis((at - now).unsigned_abs()));
        let next = sooner.map_or(minute, |sooner| sooner.min(minute));
        (changed, shown.then_some(next))
    }

    fn count_page_down(&mut self, now: Millis) -> bool {
        let Some(main) = self.main_mut() else {
            return false;
        };
        let minute = main.usage.limits_now / MINUTE != now / MINUTE;
        if minute {
            main.usage.limits_now = now;
        }
        if minute || self.limit_screens().any(|main| main.wants_limits(now)) {
            self.ask_after_resets(now);
        }
        self.settle_reads(now) || minute
    }

    /// The screens of the machines the page may show.
    fn limit_screens(&self) -> impl Iterator<Item = &Main> {
        let parked = self.machines.every_parked_by_id().map(|(_, main)| main);
        self.main().into_iter().chain(parked)
    }

    /// Asks every machine on the page that still reports a window whose reset has passed.
    fn ask_after_resets(&mut self, now: Millis) {
        let Some(main) = self.main() else {
            return;
        };
        let hidden: Vec<&str> = main.usage.hidden().iter().map(|one| one.driver()).collect();
        let overdue: Vec<(String, Vec<Overdue>)> = { self.usage_machines().into_iter() }
            .filter(|one| one.chosen)
            .filter_map(|one| Some((one.id, one.main?.limits_overdue(&hidden, now)?)))
            .collect();
        // A machine that is not chosen is looked at with the next minute after it is.
        if let Some(main) = self.main_mut() {
            main.usage.resets.looked();
        }
        for main in self.machines.every_parked() {
            main.usage.resets.looked();
        }
        for (id, overdue) in overdue {
            if let Some(main) = self.usage_screen(&id) {
                main.follow_resets(&overdue, now);
            }
        }
    }

    /// Follows whether the machines still read their limits. What a reading did not bring is told
    /// a moment after its end, as the configuration comes behind the answer, and for a short while.
    fn settle_reads(&mut self, now: Millis) -> bool {
        let reads = self
            .limit_screens()
            .any(|main| main.usage.limits_refreshing);
        let Some(main) = self.main_mut() else {
            return false;
        };
        let state = &mut main.usage.reads;
        let before = (state.settled, state.by_hand.is_some());
        if reads {
            state.ended = None;
            state.settled = false;
        } else {
            let ended = *state.ended.get_or_insert(now);
            state.settled |= now >= ended + BEHIND;
            if now >= ended + TOLD {
                state.by_hand = None;
            }
        }
        before != (state.settled, state.by_hand.is_some())
    }

    /// Until something other than a time changes on the page by itself.
    fn next_limits_look(&self, now: Millis) -> Option<Millis> {
        let resets = self
            .limit_screens()
            .filter_map(|main| main.usage.resets.due);
        let reads = self.main().and_then(|main| {
            let reads = &main.usage.reads;
            let ended = reads.ended?;
            if !reads.settled {
                Some(ended + BEHIND)
            } else {
                reads.by_hand.is_some().then_some(ended + TOLD)
            }
        });
        resets.chain(reads).filter(|at| *at > now).min()
    }

    /// The network is another one: what could not be read on the old one is read now.
    pub(super) fn limits_on_new_network(&mut self) {
        if let Some(main) = self.main_mut() {
            main.limits_reconnected();
        }
        for main in self.machines.every_parked() {
            main.limits_reconnected();
        }
    }

    /// Whether the last reading that the person asked for brought nothing new of this login.
    /// Not said of a program that tells its limits only with its turns.
    #[must_use]
    pub(crate) fn limits_unread(&self, one: &Segment) -> bool {
        const READ: [&str; 2] = ["claudeAgent", "codex"];
        let Some(reads) = self.main().map(|main| &main.usage.reads) else {
            return false;
        };
        let before = reads.by_hand.as_ref().filter(|_| reads.settled);
        (!one.signed_in || READ.contains(&one.driver.as_str()))
            && before.is_some_and(|all| all.get(&one.login) == Some(&one.read_at))
    }
}

/// What came of the readings the page has asked for.
#[derive(Debug, Default)]
pub(super) struct Reads {
    /// When the last one ended; none while one runs.
    ended: Option<Millis>,
    /// What it brought has arrived.
    pub(super) settled: bool,
    /// When each login was read before the person asked for a new reading.
    pub(super) by_hand: Option<HashMap<String, Millis>>,
}

/// The readings this app has asked one machine for because of a reset. The server sees to that by
/// itself and knows better which one failed; an older one does not.
#[derive(Debug, Default)]
pub(super) struct Resets {
    reset: Millis,
    /// When it was first seen that it has passed without a reading.
    seen: Millis,
    count: usize,
    last: Millis,
    /// The server refuses to read.
    refused: bool,
    /// Something was heard since the last look.
    stirred: bool,
    due: Option<Millis>,
}

impl Resets {
    pub(super) fn refused(&mut self) {
        self.refused = true;
    }

    pub(super) fn stirred(&mut self) {
        self.stirred = true;
    }

    fn looked(&mut self) {
        self.stirred = false;
        self.due = None;
    }

    fn wants(&self, now: Millis) -> bool {
        self.stirred || self.due.is_some_and(|at| at <= now)
    }

    fn saw(&mut self, reset: Millis, now: Millis) {
        // A provider may name the same one a little otherwise each time.
        if self.seen == 0 || (reset - self.reset).abs() >= SAME || self.seen > now {
            *self = Self {
                reset,
                seen: now,
                ..Self::default()
            };
        }
    }

    fn asked(&mut self, now: Millis) {
        self.count += 1;
        self.last = now;
    }

    /// When to ask, where the server itself (`by_server`) does so only as a last resort: it does
    /// not while its own periodic checks are off.
    fn next(&self, by_server: bool) -> Option<Millis> {
        match self.count {
            _ if self.refused => None,
            0 if by_server => Some(self.seen + LEFT_TO_SERVER),
            0 => Some(self.seen),
            _ if by_server => None,
            count => Some(self.last + WAITS[count.min(WAITS.len()) - 1]),
        }
    }
}

impl Main {
    /// The page covers the panes whatever they hold, or is a pane's tab.
    fn shows_usage(&self) -> bool {
        let usage = |main: &Self| main.page() == Some(Page::Usage);
        self.settings_page().is_none() && (usage(self) || self.of_panes(usage).contains(&true))
    }

    /// The machine can be asked for its limits, and is not being asked.
    fn may_ask_limits(&self) -> bool {
        !self.usage.limits_refreshing
            && self.server_config().loaded()
            && matches!(self.view.connection, Connection::Connected { .. })
    }

    fn wants_limits(&self, now: Millis) -> bool {
        self.usage.resets.wants(now) && self.may_ask_limits()
    }

    /// The windows whose reset has passed without a reading; none where the machine cannot be asked.
    fn limits_overdue(&self, hidden: &[&str], now: Millis) -> Option<Vec<Overdue>> {
        { self.may_ask_limits() }.then(|| pools::overdue(self.server_config().value(), hidden, now))
    }

    /// The person has asked for a reading that brought nothing, for scenes.
    #[doc(hidden)]
    pub fn limits_not_read(&mut self, now: Millis) {
        self.usage.limits_refreshing = false;
        let place = pools::Place {
            id: "",
            label: "",
            config: self.server_config().value(),
        };
        self.usage.reads = Reads {
            by_hand: Some(pools::read_at(&[place], &[])),
            settled: true,
            ended: Some(now),
        };
    }

    /// Has them read again when it is time for it.
    fn follow_resets(&mut self, overdue: &[Overdue], now: Millis) {
        let Some(reset) = overdue.iter().map(|one| one.reset).max() else {
            return;
        };
        let can = &self.server_config().value()["environment"]["capabilities"];
        let by_server = can["limitsReadAfterReset"] == true;
        self.usage.resets.saw(reset, now);
        let Some(at) = self.usage.resets.next(by_server) else {
            return;
        };
        if at > now {
            self.usage.resets.due = Some(at);
            return;
        }
        // Where it is one account's alone, the others are not read with it.
        let first = overdue[0].instance.clone();
        let alone = first.filter(|_| {
            overdue
                .iter()
                .all(|one| one.instance == overdue[0].instance)
        });
        self.refresh_after_reset(now, alone);
    }

    /// A reading is asked for, whatever for: one of what is overdue counts as such.
    pub(super) fn limits_asked(&mut self, now: Millis) {
        let overdue = pools::overdue(self.server_config().value(), &[], now);
        self.usage.resets.due = None;
        if let Some(reset) = overdue.iter().map(|one| one.reset).max() {
            self.usage.resets.saw(reset, now);
            self.usage.resets.asked(now);
        }
    }

    /// The machine is there again: what is overdue there is not left to wait.
    pub(super) fn limits_reconnected(&mut self) {
        self.usage.resets = Resets {
            stirred: true,
            ..Resets::default()
        };
    }
}
