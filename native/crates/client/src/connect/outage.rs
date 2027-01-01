//! While the account service is out: a machine goes on letting this device in at the addresses that
//! it told itself and through its tunnel, for a day after the service last vouched for this device
//! there. Not upstream's; the other half, and all of the limits, are in the machine
//! (`crates/talia-auth/src/outage.rs`).
//!
//! What this keeps is the last session that each address gave for a yes of the service, beside the
//! sign-in and as well guarded ([`crate::store::connect`]). The machine gives the next one for it
//! and for a proof of this device's key, and only when it finds the service out itself. Where the
//! tunnel is only the service says, so its address is kept with its session and goes with it.
//!
//! A clear no counts at once: whatever is kept for the machine goes, and what it gave without the
//! service since is not used any more, also where a connection is open with it. The service says it, or the
//! person. What is at an address of the machine can be another computer by now that calls itself the
//! machine: its no only ends the questions at that address ([`Inner::turned_down`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{oneshot, watch};
use tokio::task::AbortHandle;

use super::account::{Account, Inner, SignIn, lock};
use super::device::TURN;
use super::machine::LONGEST_PAUSE;
use super::reads::Entry;
use super::refusal::{Heard, Refusal};
use crate::store::Store;
use crate::store::connect::{Lasting, Trouble};
use crate::time::Millis;

/// How long after the service's yes a session is of any use. The machine counts it, too.
pub(super) const DAY: Millis = 24 * 60 * 60 * 1000;

/// What the disk has to be told.
#[derive(Clone)]
enum Change {
    Keep(Lasting),
    Forget(String),
    /// These machines are in the account, and no others.
    Only(HashSet<String>),
}

impl Change {
    fn apply(&self, all: &mut Vec<Lasting>) {
        match self {
            Self::Keep(session) => {
                all.retain(|one| !is_for_same(one, session));
                all.push(session.clone());
            }
            Self::Forget(machine) => all.retain(|one| one.environment_id != *machine),
            Self::Only(machines) => all.retain(|one| machines.contains(&one.environment_id)),
        }
    }

    /// Whether nothing is left of `before` once this is done.
    fn covers(&self, before: &Self) -> bool {
        match (self, before) {
            (Self::Keep(session), Self::Keep(before)) => is_for_same(before, session),
            (Self::Forget(machine), Self::Keep(before)) => before.environment_id == *machine,
            (Self::Forget(machine), Self::Forget(before)) => before == machine,
            (Self::Only(machines), Self::Keep(before)) => {
                !machines.contains(&before.environment_id)
            }
            _ => false,
        }
    }
}

/// A machine has one tunnel: the last address that the account gave counts.
fn is_for_same(one: &Lasting, other: &Lasting) -> bool {
    one.environment_id == other.environment_id
        && one.of_account == other.of_account
        && (one.of_account || one.origin == other.origin)
}

/// That a session was given without the service.
#[derive(Clone, Copy)]
pub(super) struct Without {
    /// How many noes there had been before it was asked for.
    pub(super) since: u64,
}

/// What a machine gave at one address without the service.
#[derive(Clone, Copy)]
struct GoesOn {
    /// The end of the day that it can go on for.
    until: Millis,
    /// The end of the session. Had there been another one, it would be known.
    ends: Millis,
}

#[derive(Default)]
struct Seen {
    /// What is not on the disk yet, in turn.
    waits: Vec<Change>,
    /// For which machines the disk has something. None: nobody has looked.
    kept: Option<HashSet<String>>,
    /// Which machines let this device in without the service now, and at which address.
    going_on: HashMap<String, HashMap<String, GoesOn>>,
    noes: u64,
    /// The number of the last no to everything, and to each machine.
    to_all: u64,
    to: HashMap<String, u64>,
    /// Which machine is not asked at which address, until it lets this device in there for a yes of
    /// the service.
    turned_down: HashSet<(String, String)>,
}

impl Seen {
    fn waits(&mut self, change: Change) {
        self.waits.retain(|before| !change.covers(before));
        self.waits.push(change);
    }

    fn no(&mut self, machine: &str) {
        self.noes += 1;
        self.to.insert(machine.to_owned(), self.noes);
        self.going_on.remove(machine);
        self.waits(Change::Forget(machine.to_owned()));
    }

    fn no_to_all(&mut self) {
        self.noes += 1;
        self.to_all = self.noes;
        self.going_on.clear();
        self.turned_down.clear();
        self.waits = vec![Change::Only(HashSet::new())];
    }

    /// False when all that is known of is among `machines`.
    fn only(&mut self, machines: HashSet<String>) -> bool {
        let known = self.kept.iter().flatten().chain(self.going_on.keys());
        let gone: HashSet<String> = known
            .filter(|one| !machines.contains(*one))
            .cloned()
            .collect();
        let waits = self.waits.iter().any(|change| match change {
            Change::Keep(session) => !machines.contains(&session.environment_id),
            _ => false,
        });
        if gone.is_empty() && self.kept.is_some() && !waits {
            return false;
        }
        for machine in &gone {
            self.noes += 1;
            self.to.insert(machine.clone(), self.noes);
            self.going_on.remove(machine);
        }
        self.waits(Change::Only(machines));
        true
    }

    /// Until when the machine lets this device in, by any way that goes on at `now`.
    fn until(&self, machine: &str, now: Millis) -> Option<Millis> {
        let ways = self.going_on.get(machine)?.values();
        let going_on = ways.filter(|way| way.ends > now && way.until > now);
        going_on.map(|way| way.until).max()
    }

    /// When the next of all ways ends that go on at `now`.
    fn next_end(&self, now: Millis) -> Option<Millis> {
        let ways = self.going_on.values().flat_map(HashMap::values);
        let ends = ways.map(|way| way.ends.min(way.until));
        ends.filter(|end| *end > now).min()
    }

    fn goes_on(&mut self, machine: &str, origin: &str, way: Option<GoesOn>) {
        let ways = self.going_on.entry(machine.to_owned()).or_default();
        match way {
            Some(way) => ways.insert(origin.to_owned(), way),
            None => ways.remove(origin),
        };
        if ways.is_empty() {
            self.going_on.remove(machine);
        }
    }

    fn holds(&self, machine: &str, since: u64) -> bool {
        self.to_all <= since && self.to.get(machine).is_none_or(|no| *no <= since)
    }
}

#[derive(Default)]
pub(super) struct Outage {
    seen: Mutex<Seen>,
    /// Held while the disk is read and written: once at a time.
    disk: tokio::sync::Mutex<()>,
    /// There was a no.
    noes: watch::Sender<()>,
    /// Waits for the next end of a way that goes on.
    ending: Mutex<Option<AbortHandle>>,
}

impl Outage {
    /// The sign-in is over, and what was kept with it goes from the disk with it.
    pub(super) fn signed_out(&self) {
        let mut seen = lock(&self.seen);
        seen.no_to_all();
        seen.waits.clear();
        seen.kept = None;
        drop(seen);
        self.noes.send_replace(());
    }

    /// Whether nobody has said no to what `machine` gave without the service.
    pub(super) fn holds(&self, machine: &str, without: Without) -> bool {
        lock(&self.seen).holds(machine, without.since)
    }

    pub(super) fn noes(&self) -> watch::Receiver<()> {
        self.noes.subscribe()
    }
}

/// Makes the changes, and says what there is then.
fn written(
    store: &Store,
    place: &str,
    sign_in: &str,
    now: Millis,
    changes: &[Change],
) -> Result<Vec<Lasting>, Trouble> {
    if changes.is_empty() {
        // Without the lock, which another machine's renewal can hold for as long as the service is
        // silent. The file is there whole at any time.
        let mut all = store.lasting(place, sign_in)?;
        all.retain(|one| one.until > now);
        return Ok(all);
    }
    let held = store.hold_connect(TURN)?;
    let before = store.lasting(place, sign_in)?;
    let mut all = before.clone();
    all.retain(|one| one.until > now);
    for change in changes {
        change.apply(&mut all);
    }
    if all != before {
        held.keep_lasting(place, sign_in, &all)?;
    }
    Ok(all)
}

impl Account {
    /// Until when at most the machine lets this device in although Talia Connect cannot be reached.
    /// None while no way to it goes by that.
    #[must_use]
    pub fn let_in_until(&self, environment_id: &str) -> Option<Millis> {
        let now = self.inner().asker.world.now();
        lock(&self.inner().outage.seen).until(environment_id, now)
    }

    /// The person removed this machine from this device: nothing that opens it stays here.
    pub fn forget_machine(&self, environment_id: &str) {
        let inner = self.inner();
        inner.says_no(inner.turn(), environment_id);
    }
}

impl Inner {
    /// Changes what is known, unless the sign-in it was heard under is over, and has it written.
    fn notes(self: &Arc<Self>, turn: u64, change: impl FnOnce(&mut Seen)) -> bool {
        let noted = self.during(turn, || {
            change(&mut lock(&self.outage.seen));
            true
        });
        if noted {
            let inner = Arc::clone(self);
            self.runs(async move {
                inner.write_lasting().await;
            });
        }
        noted
    }

    /// `session` was given for a yes of the service.
    pub(super) fn vouched(self: &Arc<Self>, turn: u64, session: Lasting) {
        let mut was_shown = false;
        self.notes(turn, |seen| {
            was_shown = seen.going_on.remove(&session.environment_id).is_some();
            let at = (session.environment_id.clone(), session.origin.clone());
            seen.turned_down.remove(&at);
            seen.waits(Change::Keep(session));
        });
        if was_shown {
            (self.wake)();
        }
    }

    /// Whoever is at `origin` and calls itself `machine` does not let this device in. When it is the
    /// machine, it does not at any other address either and says so there.
    pub(super) fn turned_down(&self, turn: u64, machine: &str, origin: &str) {
        self.during(turn, || {
            let at = (machine.to_owned(), origin.to_owned());
            lock(&self.outage.seen).turned_down.insert(at)
        });
        self.ends_at(turn, machine, origin);
    }

    /// The service or the person does not want this device to use the machine.
    pub(super) fn says_no(self: &Arc<Self>, turn: u64, machine: &str) {
        if self.notes(turn, |seen| seen.no(machine)) {
            self.outage.noes.send_replace(());
            (self.wake)();
        }
    }

    /// These are the machines of the account.
    pub(super) fn has_only(self: &Arc<Self>, turn: u64, machines: HashSet<String>) {
        let mut gone = false;
        let is_new = self.during(turn, || {
            gone = lock(&self.outage.seen).only(machines);
            gone
        });
        if is_new && self.notes(turn, |_| {}) {
            self.outage.noes.send_replace(());
            (self.wake)();
        }
    }

    /// What the service refused, about `machine` if it was asked about one.
    pub(super) fn hears(self: &Arc<Self>, turn: u64, machine: Option<&str>, refusal: &Refusal) {
        match (refusal.heard, machine) {
            (Some(Heard::NoToAll), _) => {
                if self.notes(turn, Seen::no_to_all) {
                    self.outage.noes.send_replace(());
                    (self.wake)();
                }
            }
            (Some(Heard::No), Some(machine)) => self.says_no(turn, machine),
            (Some(Heard::No | Heard::Out) | None, _) => {}
        }
    }

    /// The machine lets this device in at `origin` without the service: until when at most, and until
    /// when with what it gave now. Not when there was a no since that was asked for.
    pub(super) fn goes_on(
        self: &Arc<Self>,
        turn: u64,
        (machine, origin): (&str, &str),
        (until, ends): (Millis, Millis),
        without: Without,
    ) {
        let way = GoesOn { until, ends };
        self.shows(turn, machine, origin, Some((way, without)));
        self.wakes_at_ends();
    }

    /// Not at `origin` now. What it lets this device do at another address stays.
    pub(super) fn ends_at(&self, turn: u64, machine: &str, origin: &str) {
        self.shows(turn, machine, origin, None);
    }

    /// Nobody else hears of a session that runs out: whatever is shown of it is looked at again then.
    fn wakes_at_ends(self: &Arc<Self>) {
        let held = Arc::downgrade(self);
        // Held until the new one is there: of two at once the last to begin knows of both ways.
        let mut ending = lock(&self.outage.ending);
        let next = self.spawns(async move {
            let mut end = None;
            loop {
                let Some(inner) = held.upgrade() else {
                    return;
                };
                let now = inner.asker.world.now();
                if end.is_some_and(|end| end <= now) {
                    (inner.wake)();
                }
                end = lock(&inner.outage.seen).next_end(now);
                let Some(end) = end else {
                    return;
                };
                drop(inner);
                let left = Duration::from_millis(u64::try_from(end - now).unwrap_or(0));
                // The time asleep does not count for this wait.
                tokio::time::sleep(left.min(LONGEST_PAUSE)).await;
            }
        });
        let before = std::mem::replace(&mut *ending, next);
        drop(ending);
        if let Some(before) = before {
            before.abort();
            // An end may have passed just now, which the new one does not know of.
            (self.wake)();
        }
    }

    fn shows(&self, turn: u64, machine: &str, origin: &str, way: Option<(GoesOn, Without)>) {
        let now = self.asker.world.now();
        let news = self.during(turn, || {
            let mut seen = lock(&self.outage.seen);
            // Under the lock that a no needs, so that none comes between.
            if way.is_some_and(|(_, without)| !seen.holds(machine, without.since)) {
                return false;
            }
            let before = seen.until(machine, now);
            seen.goes_on(machine, origin, way.map(|(way, _)| way));
            before != seen.until(machine, now)
        });
        if news {
            (self.wake)();
        }
    }

    /// The last session that the machine gave at `origin` for a yes of the service, to the key with
    /// this thumbprint, and how many noes there had been before this looked. Without an `origin` it is
    /// that of the tunnel, which says where that is.
    pub(super) async fn lasting(
        self: &Arc<Self>,
        turn: u64,
        machine: &str,
        (origin, key): (Option<&str>, &str),
    ) -> Option<(Lasting, u64)> {
        let is_turned_down = |seen: &Seen, origin: &str| {
            let at = (machine.to_owned(), origin.to_owned());
            seen.turned_down.contains(&at)
        };
        let since = {
            let seen = lock(&self.outage.seen);
            if origin.is_some_and(|origin| is_turned_down(&seen, origin)) {
                return None;
            }
            seen.noes
        };
        let (tell, told) = oneshot::channel();
        let inner = Arc::clone(self);
        self.runs(async move {
            let _ = tell.send(inner.write_lasting().await);
        });
        let all = told.await.ok()??;
        self.same(turn).ok()?;
        let mut all = all.into_iter();
        let is_there = |one: &Lasting| match origin {
            Some(origin) => !one.of_account && one.origin == origin,
            None => one.of_account,
        };
        let one =
            all.find(|one| one.environment_id == machine && is_there(one) && one.key == key)?;
        // An address that the account may give, whatever has become of the file.
        let is_usable = origin.is_some()
            || (self.asker.place.machine(&one.origin).as_ref() == Some(&one.origin)
                && !is_turned_down(&lock(&self.outage.seen), &one.origin));
        is_usable.then_some((one, since))
    }

    /// Writes down what waits, and says what the disk has then. None when that is not known: then
    /// nothing of it is used, and what waits is written at the next occasion. Only on the account's
    /// own thread, so that it is not cut off.
    async fn write_lasting(&self) -> Option<Vec<Lasting>> {
        let _one = self.outage.disk.lock().await;
        let turn = self.turn();
        let mut found = None;
        self.during(turn, || {
            if let SignIn::In { id, .. } = self.shown_now() {
                let changes = std::mem::take(&mut lock(&self.outage.seen).waits);
                found = Some((id, changes));
            }
            true
        });
        let (sign_in, changes) = found?;
        let (store, place) = (self.store.clone(), self.asker.place.name());
        let now = self.asker.world.now();
        let device = self.device.clone();
        let done = tokio::task::spawn_blocking(move || {
            let reads = device.reads();
            let all = match changes.is_empty() && reads.is_open() {
                // The person is being asked for something else already.
                true => Err(Trouble::Busy),
                false => reads.read(&store, Entry::Sessions, || {
                    written(&store, &place, &sign_in, now, &changes)
                }),
            };
            (changes, all)
        });
        let (mut changes, all) = done.await.ok()?;
        self.during(turn, || {
            let mut seen = lock(&self.outage.seen);
            if let Ok(all) = &all {
                let machines = all.iter().map(|one| one.environment_id.clone());
                seen.kept = Some(machines.collect());
            } else {
                changes.append(&mut seen.waits);
                seen.waits = changes;
            }
            true
        });
        all.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(machine: &str, origin: &str, until: Millis) -> Lasting {
        Lasting {
            environment_id: machine.to_owned(),
            origin: origin.to_owned(),
            of_account: false,
            key: "a key".to_owned(),
            token: "made-up".into(),
            until,
        }
    }

    fn after(changes: &[Change]) -> Vec<(String, String, Millis)> {
        let mut all = Vec::new();
        for change in changes {
            change.apply(&mut all);
        }
        all.into_iter()
            .map(|one| (one.environment_id, one.origin, one.until))
            .collect()
    }

    #[test]
    fn what_waits_is_no_more_than_is_needed_and_comes_to_the_same() {
        let only = |all: &[&str]| Change::Only(all.iter().map(|one| (*one).to_owned()).collect());
        let changes = [
            Change::Keep(session("a", "one", 1)),
            Change::Keep(session("a", "two", 1)),
            Change::Keep(session("b", "one", 1)),
            Change::Keep(session("a", "one", 2)),
            Change::Forget("a".to_owned()),
            Change::Keep(session("a", "two", 3)),
            Change::Keep(session("c", "one", 1)),
            only(&["a", "c"]),
            Change::Forget("a".to_owned()),
            Change::Keep(session("a", "one", 4)),
        ];
        for count in 0..=changes.len() {
            let mut seen = Seen::default();
            for change in &changes[..count] {
                seen.waits(change.clone());
            }
            assert_eq!(after(&seen.waits), after(&changes[..count]), "{count}");
            assert!(seen.waits.len() <= 5, "{count}");
        }
    }

    #[test]
    fn a_machine_has_one_tunnel_beside_the_addresses_it_told() {
        let tunnel = |origin: &str, until| {
            Change::Keep(Lasting {
                of_account: true,
                ..session("a", origin, until)
            })
        };
        let kept = after(&[
            Change::Keep(session("a", "one", 1)),
            tunnel("old", 2),
            Change::Keep(session("a", "two", 3)),
            tunnel("new", 4),
        ]);
        let left = [("one", 1), ("two", 3), ("new", 4)];
        let left = left.map(|(origin, until)| ("a".to_owned(), origin.to_owned(), until));
        assert_eq!(kept, left);
        assert_eq!(after(&[tunnel("one", 1), Change::Forget("a".into())]), []);
    }

    #[test]
    fn a_no_ends_what_was_asked_for_before_it_and_nothing_later() {
        let mut seen = Seen::default();
        let before = seen.noes;
        assert!(seen.holds("a", before));
        seen.no("a");
        assert!(!seen.holds("a", before) && seen.holds("b", before));
        let between = seen.noes;
        assert!(seen.holds("a", between));
        seen.no_to_all();
        assert!(!seen.holds("a", between) && !seen.holds("b", between));
        assert!(seen.holds("a", seen.noes));
    }

    #[test]
    fn a_list_that_has_all_of_them_changes_nothing() {
        let list = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect();
        let mut seen = Seen::default();
        // Nobody has looked at the disk.
        assert!(seen.only(list(&["a"])));
        seen.waits.clear();
        seen.kept = Some(list(&["a"]));
        assert!(!seen.only(list(&["a", "b"])));
        assert!(seen.waits.is_empty());
        let since = seen.noes;
        let way = GoesOn { until: 1, ends: 1 };
        seen.goes_on("a", "one", Some(way));
        assert!(seen.only(list(&["b"])));
        assert!(!seen.holds("a", since) && seen.going_on.is_empty());
    }

    #[test]
    fn a_machine_lets_this_device_in_while_any_way_to_it_goes_on() {
        let way = |until, ends| Some(GoesOn { until, ends });
        let mut seen = Seen::default();
        seen.goes_on("a", "one", way(100, 10));
        seen.goes_on("a", "two", way(90, 20));
        assert_eq!(seen.until("a", 0), Some(100));
        assert_eq!(seen.until("b", 0), None);
        // Nobody asked for the next session at the first.
        assert_eq!(seen.until("a", 10), Some(90));
        assert_eq!(seen.until("a", 20), None);
        seen.goes_on("a", "one", None);
        assert_eq!(seen.until("a", 0), Some(90));
        seen.goes_on("a", "two", None);
        assert!(seen.until("a", 0).is_none() && seen.going_on.is_empty());
    }
}
