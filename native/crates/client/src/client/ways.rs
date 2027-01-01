//! Over which of its ways a server is reached (`checkBetterRoutes` and what is around it in
//! upstream's `connection/supervisor.ts`). An attempt tries them as [`crate::routes`] says. Once it
//! is connected over one that is not the first, those before it are looked at from time to time.
//!
//! Upstream asks whether a better way works, ends the connection and makes a new one. Here the new
//! one is open before the old one ends, and that waits until nothing is under way that could not be
//! asked again: so nothing a person sent is lost or sent twice, and a dictation that is written down
//! while it is said goes on. Plain reads are asked again and hold nothing up. What has a socket of
//! its own begins anew as after a break: the pages of a remote browser, the screens of devices and
//! what is forwarded.
//!
//! Upstream looks at a way that stays silent less and less, down to every half an hour. Here that is so
//! only while the app is hidden, and for an address at home, which comes back with a change of network:
//! else whoever uses it is back on the better way within two minutes, and at once where it was away
//! because Tailscale was off on this computer.

use std::collections::HashMap;

use futures_util::future::join_all;
use tokio::task::JoinHandle;

use super::learned::{Learning, Tended};
use super::silence::Dialed;
use super::*;
use crate::connect::{ByKey, Machine, Yes};
use crate::keys::Landed;
use crate::routes::{Plan, Tried};
use crate::store::Direct;

mod tailscale;

#[cfg(feature = "testing")]
pub use tailscale::tailscale_has;
use tailscale::{READ_EVERY, Tailscale};

/// `BETTER_ROUTE_CHECK_INTERVAL_MS`.
pub(super) const LOOK_AFTER: Duration = Duration::from_secs(60);
/// `SILENT_ROUTE_BACKOFF_MAX_MS`.
pub(super) const LONGEST_SILENCE: Duration = Duration::from_secs(30 * 60);
/// While somebody uses the app no silence is waited out for longer. With a look each minute that is every
/// second one, however long the last took to find nobody.
const LONGEST_IN_USE: Duration = Duration::from_secs(90);
/// Tailscale may have its number a moment before it gets through: so long after a new one it is looked
/// a second time.
const GETS_THROUGH: Duration = Duration::from_secs(15);
/// `BETTER_ROUTE_COOLDOWN_MS`.
const COOL_DOWN: Duration = Duration::from_secs(5 * 60);
/// The way over the account broke again within this time: it may hold for a while each time, and each
/// break costs what was under way. Nothing goes over to it by itself for [`COOL_DOWN`], and for twice as
/// long with each further break, up to [`LONGEST_SILENCE`]. What is tried when there is no connection
/// keeps its order.
const BROKE_AGAIN: Duration = Duration::from_secs(10 * 60);
/// So long is at least between two tries of the way over the account, however often somebody presses
/// or the network changes: each asks the account service.
const ACCOUNT_GAP: Duration = Duration::from_secs(5);
/// A look that the clock makes tries the account so much later, and up to [`SPREAD`] more: after an
/// outage all apps began to count at the same moment. With both the next try is still due at the second
/// look after it.
const NOT_BEFORE: Duration = Duration::from_secs(3);
const SPREAD: Duration = Duration::from_secs(17);
/// `BACKOFF_RESET_AFTER_MS`: a connection that ends sooner says something about its way.
const STABLE_AFTER: Duration = Duration::from_secs(30);
/// While something is under way that must not be cut off, it is looked again this often whether it
/// is over…
const STILL_BUSY: Duration = Duration::from_millis(250);
/// …and the connection that waits for that is kept so long.
const KEPT_READY: Duration = Duration::from_secs(10);

/// There and back in the same house, or the same data centre.
const QUICK: Duration = Duration::from_millis(10);
/// After so many answers one after the other of which none was within [`QUICK`] the line is another now:
/// a socket can live on while the computer goes elsewhere.
const NOT_QUICK: u8 = 20;

/// Over which way a server is reached, or was last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InUse {
    /// The address the way is saved under.
    pub saved: String,
    /// Where the server answers there.
    pub origin: String,
    /// The addresses of the ways on which it does not take this device's sign-in.
    pub refused: Vec<String>,
    /// This device can be paired with the machine's other addresses over it
    /// ([`crate::Action::PairDirectly`]).
    pub pairs: bool,
    /// An answer came back over it within [`QUICK`]: a file is here sooner than a smaller one is made.
    pub quick: bool,
}

/// What came of opening a connection over each of these ways. None: nobody answered there.
type Looked = Vec<(String, Option<Result<Landed, Unopened>>)>;

/// Whether the server is there at each of the addresses that wait for the person's yes.
type There = Vec<(String, bool)>;

/// What was waited for beside the connection.
pub(super) enum Came {
    Looked(Looked, There),
    /// The way over the account was tried.
    Tried(String, Box<Option<Result<Landed, Unopened>>>),
    /// It is time to try it again.
    TryAgain,
    Paired(direct::Paired),
    Tended(String, Tended),
}

/// A way that did not work when it was looked at.
struct Silence {
    since: Instant,
    /// How often in a row.
    failures: u32,
    why: Why,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    Silent,
    /// The machine was there, and no connection came of it: it may just be starting.
    Failed,
    /// It says no, and would again. Each time that is asked anew the sign-in may be sent.
    Refused,
}

impl Why {
    const fn of(why: &Unopened) -> Self {
        match why {
            Unopened::SignIn(_)
            | Unopened::OtherServer
            | Unopened::OtherVersion(_)
            | Unopened::Blocked(..)
            | Unopened::Unapproved(_) => Self::Refused,
            Unopened::Failed(_)
            | Unopened::NothingThere
            | Unopened::OwnPort
            | Unopened::TunnelOff => Self::Failed,
        }
    }
}

impl Silence {
    /// It is not looked at until then: longer each time, but no longer than this unless it was refused.
    fn until(&self, at_most: Duration) -> Instant {
        let wait = LOOK_AFTER * 2_u32.saturating_pow(self.failures);
        let wait = wait.min(LONGEST_SILENCE);
        self.since
            + match self.why {
                Why::Refused => wait,
                Why::Silent | Why::Failed => wait.min(at_most),
            }
    }
}

/// Between 0 and 1.
struct Random(fn() -> f64);

impl Default for Random {
    fn default() -> Self {
        Self(fraction)
    }
}

/// What is known of the ways, by the address they are saved under.
#[derive(Default)]
pub(super) struct Ways {
    /// Tried last until then: a connection over it did not hold.
    cooled: HashMap<String, Instant>,
    silent: HashMap<String, Silence>,
    refused: Vec<String>,
    look_at: Option<Instant>,
    /// When the better ways were last tried.
    looked: Option<Instant>,
    /// Nobody sees the app.
    hidden: bool,
    pub(super) tailscale: Tailscale,
    /// When its numbers are read next.
    read_at: Option<Instant>,
    /// When it is looked a second time after a new one ([`GETS_THROUGH`]).
    second_at: Option<Instant>,
    looking: Option<Looking>,
    trying: Option<Trying>,
    /// When the way over the account was last tried.
    tried: Option<Instant>,
    /// It is tried again then, also when that try is still under way ([`ACCOUNT_GAP`]).
    try_at: Option<Instant>,
    /// It is tried so long after the look that is under way, where that finds no better way.
    try_next: Option<Duration>,
    random: Random,
    broke: Option<Broke>,
    /// It was to be looked while that was under way: what is new by then is looked at after it.
    look_again: bool,
    /// A connection over a better way, and since when it is open.
    ready: Option<(Landed, Instant)>,
    /// The connection took the place of one over another way.
    switched: bool,
    /// The one that worked when the app ran last (`initialPreferredRouteId`). It is tried first until
    /// an attempt with it is over: the ways are told of one after the other at the start.
    hint: Option<String>,
    /// The one that is kept for the next start.
    remembered: Option<String>,
    /// What the machine told of its addresses.
    pub(super) told: Arc<FoundWays>,
    /// See [`Unencrypted`].
    pub(super) unencrypted: Unencrypted,
    /// The same as the addresses have it.
    pub(super) yes: Yes,
    /// What this device was given at addresses that it was paired with directly.
    pub(super) direct: Vec<Direct>,
    /// The machine told nothing over the account in this run that says anything of those that are in
    /// doubt ([`Ways::doubts`]).
    pub(super) checked: bool,
    pub(super) pairing: Option<direct::Pairing>,
    /// Of the pairing that was taken away last.
    pub(super) removed: Option<direct::Removed>,
    /// The machine that is connected can pair its addresses directly.
    pub(super) pairs: bool,
    /// [`InUse::quick`]
    pub(super) quick: bool,
    /// How many answers have come since the last one within [`QUICK`].
    slower: u8,
    /// The addresses that a machine told which was paired by its address.
    pub(super) learning: Learning,
}

/// A try of the way over the account, beside the looks: it can take long, and nothing waits for it.
/// Given up when dropped.
struct Trying {
    saved: String,
    task: JoinHandle<Option<Result<Landed, Unopened>>>,
}

impl Drop for Trying {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// How often in a row the way over the account broke, with no longer than [`BROKE_AGAIN`] between.
struct Broke {
    times: u32,
    /// From when it is gone over to again, which is the last break where it was not set aside.
    from: Instant,
}

/// Given up when dropped.
struct Looking {
    /// The addresses that are tried.
    at: Vec<String>,
    task: JoinHandle<(Looked, There)>,
}

impl Drop for Looking {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Ways {
    /// Whether this address is from an app before, and the machine's list was not heard over the
    /// account since. Of what it kept only plain ones at home can be: no other was taken over from it.
    pub(super) fn is_in_doubt(&self, origin: &str) -> bool {
        let direct = self.direct.iter().find(|one| one.found.origin == origin);
        direct.map_or_else(
            || {
                let mut told = self.told.found.iter();
                self.told.from_before
                    && told.any(|one| one.origin == origin && one.stays_from_before())
            },
            |one| !one.sure,
        )
    }

    /// The same, while that list may still come in this run. Until then it is behind the account.
    pub(super) fn doubts(&self, origin: &str) -> bool {
        !self.checked && self.is_in_doubt(origin)
    }

    fn doubts_any(&self) -> bool {
        self.told.all().any(|one| self.doubts(&one.origin))
    }

    /// `failures`: how many attempts there were before.
    pub(super) fn plan(&self, gate: &Gate, failures: u32) -> Plan {
        let now = Instant::now();
        let cooled = { gate.routes().iter().enumerate() }
            .filter(|(_, route)| {
                { self.cooled.get(route.saved()) }.is_some_and(|until| *until > now)
            })
            .map(|(at, _)| at)
            .collect();
        Plan {
            cooled,
            first: { self.hint.as_ref() }
                .filter(|hint| !self.doubts(hint))
                .and_then(|hint| place_of(gate, hint)),
            offset: usize::try_from(failures).unwrap_or(0),
            beside: false,
        }
    }

    /// What was kept at the last run.
    pub(super) fn recall(&mut self, way: Option<String>) {
        self.remembered.clone_from(&way);
        self.hint = way;
    }

    /// Whether nothing is held against looking at it now.
    fn is_ripe(&self, route: &Route, at_most: Duration) -> bool {
        let now = Instant::now();
        let cooled = self.cooled.get(route.saved());
        let silent = self.silent.get(route.saved());
        let at_most = match route.is_at_home() {
            true => LONGEST_SILENCE,
            false => at_most,
        };
        let silent = silent.map(|silence| silence.until(at_most));
        { cooled.copied().into_iter().chain(silent) }.all(|until| until <= now)
    }

    /// The way over the account broke, and is set aside. `cool`: for how long a short connection alone
    /// does that.
    fn account_broke(&mut self, cool: Option<Duration>) {
        let now = Instant::now();
        let before = { self.broke.as_ref() }.filter(|before| now < before.from + BROKE_AGAIN);
        let times = before.map_or(1, |before| before.times + 1);
        let longer = (times > 1).then(|| {
            let longer = COOL_DOWN * 2_u32.saturating_pow(times - 2);
            longer.min(LONGEST_SILENCE)
        });
        let from = now + cool.max(longer).unwrap_or_default();
        self.broke = Some(Broke { times, from });
    }

    /// The device may be on another network by now.
    fn forget_silence(&mut self) {
        self.silent.clear();
        self.learning.hurry();
        // One that has just begun gets its time: else who presses again and again never has an answer.
        match self.tried.map(|at| at + ACCOUNT_GAP) {
            Some(next) if self.trying.is_some() && next > Instant::now() => {
                self.try_at = Some(next);
            }
            _ => self.trying = None,
        }
        self.try_next = None;
        self.looking = None;
        self.look_again = false;
        self.ready = None;
    }

    /// Nothing is held against a way that is not there any more, should it come back. Nor what a look
    /// that is under way would say of it later: that is given up, and whoever calls this looks anew.
    pub(super) fn forget_gone(&mut self, gate: &Gate) {
        let there = |saved: &str| {
            place_of(gate, saved).is_some() || self.told.all().any(|one| one.origin == saved)
        };
        self.cooled.retain(|saved, _| there(saved));
        self.silent.retain(|saved, _| there(saved));
        self.refused.retain(|saved| there(saved));
        let is_gone = |one: &mut Looking| !one.at.iter().all(|saved| there(saved));
        self.looking.take_if(is_gone);
        self.trying.take_if(|one| !there(&one.saved));
        self.learning
            .forget_gone(|saved| place_of(gate, saved).is_some());
    }

    pub(super) fn when(&self) -> Option<Instant> {
        self.look_at
    }

    /// When [`Worker::mind_tailscale`] has something to do.
    pub(super) fn read_when(&self) -> Option<Instant> {
        self.read_at.into_iter().chain(self.second_at).min()
    }

    /// Whether Tailscale came back on this computer since this was last asked.
    pub(super) fn has_tailscale_back(&mut self) -> bool {
        let is_back = self.tailscale.is_new();
        if is_back {
            self.second_at = Some(Instant::now() + GETS_THROUGH);
        }
        is_back
    }

    /// The app is hidden, or seen again.
    pub(super) fn hide(&mut self, hidden: bool) {
        self.hidden = hidden;
        // Tailscale may have come back while nobody saw it.
        let reads = !hidden && self.look_at.is_some();
        self.read_at = reads.then(Instant::now);
    }

    /// No silence is waited out for longer now.
    const fn longest(&self) -> Duration {
        match self.hidden {
            true => LONGEST_SILENCE,
            false => LONGEST_IN_USE,
        }
    }

    /// Waits until the better ways were tried, or an address was paired or not. Never, while neither
    /// is under way. Dropped before that it loses nothing: each is let go of only once it is over.
    pub(super) async fn came(&mut self) -> Came {
        let Self {
            looking,
            trying,
            try_at,
            pairing,
            learning,
            ..
        } = self;
        let again = *try_at;
        tokio::select! {
            (saved, came) = tried(trying) => Came::Tried(saved, Box::new(came)),
            () = at(again) => Came::TryAgain,
            (looked, there) = looked(looking) => Came::Looked(looked, there),
            paired = direct::paired(pairing) => Came::Paired(paired),
            (at, tended) = learning.tended() => Came::Tended(at, tended),
        }
    }
}

async fn tried(trying: &mut Option<Trying>) -> (String, Option<Result<Landed, Unopened>>) {
    let Some(under_way) = trying else {
        return std::future::pending().await;
    };
    let came = (&mut under_way.task).await;
    let saved = std::mem::take(&mut under_way.saved);
    *trying = None;
    (saved, came.unwrap_or_default())
}

async fn looked(looking: &mut Option<Looking>) -> (Looked, There) {
    let Some(under_way) = looking else {
        return std::future::pending().await;
    };
    let looked = (&mut under_way.task).await;
    *looking = None;
    looked.unwrap_or_default()
}

fn place_of(gate: &Gate, saved: &str) -> Option<usize> {
    { gate.routes().iter() }.position(|route| route.saved() == saved)
}

impl Worker {
    /// An attempt came to nothing. The way that worked last had its turn, if it was among them.
    pub(super) fn drop_hint(&mut self) {
        let gate = &self.gate;
        self.ways
            .hint
            .take_if(|hint| place_of(gate, hint).is_some());
    }

    pub(super) fn forget_way(&mut self) {
        self.ways.hint = None;
        self.remember(None);
    }

    fn remember(&mut self, way: Option<String>) {
        if self.ways.remembered == way {
            return;
        }
        if let Some(kept) = &self.kept {
            kept.way(way.clone());
        }
        self.ways.remembered = way;
    }

    /// The next attempt over all ways, or the one that was begun beside a connection that was dead.
    pub(super) fn dial(&mut self) -> impl Future<Output = Dialed> + Send + use<> {
        let failures = match &self.state {
            State::Connecting { failures } | State::Waiting { failures, .. } => *failures,
            State::Connected { .. } | State::Blocked { .. } => 0,
        };
        let begun = self.spares.adopt();
        let fresh = self.gate.connect(self.ways.plan(&self.gate, failures));
        async move {
            match begun {
                Some(begun) => begun.await,
                None => fresh.await,
            }
        }
    }

    /// The ways are these now. Whether that changes what an attempt does.
    pub(super) fn change_ways(&mut self, routes: Vec<Route>) -> bool {
        let before = self.gate.routes().to_vec();
        let had_account = self.account_way().is_some();
        if !self.lay_out(routes) {
            return false;
        }
        if had_account && self.account_way().is_none() {
            self.forget_paired();
        }
        if let Some(kept) = &mut self.kept {
            // The new token is saved: the next start looks for the copy under its name.
            let anew = { self.gate.routes().iter() }
                .find_map(|now| before.iter().find_map(|old| now.paired_anew(old)));
            if let Some((old, new)) = anew {
                kept.goes_by(old, new);
            }
        }
        // What did not hold or was not taken is tried anew where it is another one now.
        self.ways.cooled.clear();
        self.ways.broke = None;
        let now = self.gate.routes();
        let same = |saved: &String| {
            let mut now = now.iter().filter(|one| one.saved() == saved);
            now.any(|one| before.iter().any(|old| old.is_same(one)))
        };
        self.ways.refused.retain(same);
        self.ways.forget_silence();
        // Put in another order: that is what counts from now on, also at the next start
        // (`reorderRoutes`). The way that is used then is remembered once it is gone over to.
        let saved = |routes: &[Route]| -> Vec<String> {
            { routes.iter() }
                .map(|route| route.saved().to_owned())
                .collect()
        };
        let (mut old, mut new) = (saved(&before), saved(self.gate.routes()));
        let moved = old != new;
        old.sort_unstable();
        new.sort_unstable();
        if moved && old == new {
            self.forget_way();
            self.hears_press();
        }
        if self.publisher.borrow().way.is_some() {
            self.publish_way();
        }
        true
    }

    /// After [`Worker::change_ways`] on an open connection. One over a way that went ends at once.
    pub(super) fn go_by_new_ways(&mut self, changed: bool) -> Result<(), Ended> {
        if changed {
            self.spares.give_up();
            if self.gate.at().is_none() {
                return Err(Ended::Stale);
            }
            self.look_at_new_ways();
        }
        Ok(())
    }

    /// The connection is open over this way.
    pub(super) fn went_over(&mut self, tried: Option<&Tried>, switched: bool) {
        let routes = self.gate.routes();
        let saved = |at: &usize| routes.get(*at).map(|route| route.saved().to_owned());
        let not_taken = { tried.into_iter() }.flat_map(|tried| tried.not_taken.iter());
        let not_taken: Vec<_> = not_taken.filter_map(saved).collect();
        for refused in self.lose_refused(not_taken) {
            if !self.ways.refused.contains(&refused) {
                self.ways.refused.push(refused);
            }
        }
        if let Some(active) = self.gate.at().map(|at| self.gate.routes()[at].saved()) {
            self.ways.refused.retain(|refused| refused != active);
            let active = active.to_owned();
            self.remember(Some(active));
        }
        self.ways.switched = switched;
        self.ways.ready = None;
        self.ways.looking = None;
        self.ways.trying = None;
        self.ways.try_at = None;
        self.ways.try_next = None;
        self.ways.looked = Some(Instant::now());
        // From now on it counts what is new. One that came during the attempt may not have got through.
        self.ways.has_tailscale_back();
        self.look_later();
        self.publish_way();
        // It came before better ones, which may be there again.
        let again = std::mem::take(&mut self.ways.look_again);
        if self.ways.hint.take().is_some() || again {
            self.look();
        }
        self.begin_to_learn();
    }

    /// How many ways are better than the one in use. All, where that is one that the machine does
    /// not tell any more.
    fn places_before(&self) -> usize {
        self.gate.at().unwrap_or(self.gate.routes().len())
    }

    /// Whether it is connected over the account to hear which addresses are the machine's, and has not
    /// heard it yet.
    fn waits_for_list(&self) -> bool {
        self.gate.active().account().is_some() && self.ways.doubts_any()
    }

    fn look_later(&mut self) {
        let asks_account = || self.account_way().is_some() && self.ways.doubts_any();
        let better = self.places_before() > 0
            || !self.waiting().is_empty()
            || asks_account()
            || self.waits_for_tailscale();
        let now = Instant::now();
        self.ways.look_at = better.then(|| now + LOOK_AFTER);
        let reads = better && !self.ways.hidden;
        self.ways.read_at = reads.then(|| self.ways.read_at.unwrap_or(now + READ_EVERY));
        self.ways.second_at.take_if(|_| !better);
    }

    /// Looks at once when Tailscale is back on this computer, and once more a moment later.
    pub(super) fn mind_tailscale(&mut self) {
        let now = Instant::now();
        self.ways.read_at = (!self.ways.hidden).then(|| now + READ_EVERY);
        if self.ways.has_tailscale_back() {
            // What began before that says nothing any more.
            self.ways.looking = None;
            self.look_past_silence();
        } else if self.ways.second_at.take_if(|at| *at <= now).is_some()
            && self.ways.looking.is_none()
        {
            self.look_past_silence();
        }
    }

    /// Looks at what did not answer too, but not at what refused. A better way that is open already is
    /// kept.
    fn look_past_silence(&mut self) {
        self.doubt_name();
        self.ways
            .silent
            .retain(|_, silence| silence.why == Why::Refused);
        self.ways.learning.hurry_silent();
        if self.ways.ready.is_none() {
            self.look();
        }
    }

    /// An answer took so long. None is here sooner than the line lets it, however busy both ends are,
    /// so one is enough to know a quick line.
    pub(super) fn answered_after(&mut self, took: Duration) {
        let ways = &mut self.ways;
        ways.slower = if took < QUICK {
            0
        } else {
            ways.slower.saturating_add(1)
        };
        let quick = took < QUICK || (ways.quick && ways.slower < NOT_QUICK);
        if quick != ways.quick {
            ways.quick = quick;
            self.publish_way();
        }
    }

    fn publish_way(&self) {
        let Some(active) = self.gate.at().and_then(|at| self.gate.routes().get(at)) else {
            return;
        };
        let way = Some(InUse {
            saved: active.saved().to_owned(),
            origin: self.gate.keys().origin(),
            refused: self.ways.refused.clone(),
            pairs: self.ways.pairs && active.is_opened_by_account(),
            quick: self.ways.quick,
        });
        if self.publisher.borrow().way != way {
            self.publish(|view| view.way = way);
        }
    }

    /// The person presses "Retry now" or puts the ways in another order: what was held against the
    /// way over the account does not count any more, and the Keychain may be asked once more.
    pub(super) fn hears_press(&mut self) {
        self.ways.broke = None;
        for machine in self.gate.routes().iter().filter_map(Route::over_account) {
            machine.hears_press();
        }
        for giver in self.gate.routes().iter().filter_map(Route::giver) {
            giver.device().hears_press();
        }
        if let Some(account) = self.account_way().map(str::to_owned) {
            self.ways.cooled.remove(&account);
        }
        // A session for another address may have waited for that.
        self.tend();
    }

    /// Whether the Keychain would be asked again, whichever way is tried.
    pub(super) fn waits_for_a_press(&self) -> bool {
        self.gate.routes().iter().all(|route| {
            let by_account = route.over_account().is_some_and(Machine::waits_for_a_press);
            by_account || route.by_key().is_some_and(ByKey::waits_for_a_press)
        })
    }

    /// Looks whether a better way works, now that something says that it may.
    pub(super) fn look_anew(&mut self) {
        self.doubt_name();
        self.ways.forget_silence();
        self.look();
    }

    /// Somebody sees the window again. What was silent may be back, but not so soon after the last look.
    pub(super) fn look_if_seen(&mut self) {
        let ways = &self.ways;
        let is_due = { ways.looked }.is_none_or(|at| at.elapsed() >= LOOK_AFTER);
        let is_under_way = ways.looking.is_some() || ways.trying.is_some() || ways.ready.is_some();
        if ways.look_at.is_some() && is_due && !is_under_way && !self.waits_for_list() {
            self.look_at_silent(Duration::ZERO, Duration::ZERO);
        }
    }

    /// The ways are others now. Upstream begins anew over the first that opens; here that is tried
    /// beside the connection.
    pub(super) fn look_at_new_ways(&mut self) {
        self.ways.forget_silence();
        self.look();
    }

    /// Tries the ways before the one in use, beside the connection. The account's cannot be checked
    /// before it is tried, which asks the account service and can take long, so it is tried after the
    /// others ([`Worker::try_account`]), and only when none of them is there.
    ///
    /// Upstream leaves the account's out (`unchecked`), and then stays on a way behind it until that
    /// one breaks.
    pub(super) fn look(&mut self) {
        self.look_at_silent(self.ways.longest(), Duration::ZERO);
    }

    /// The same, because it is time and for no other reason.
    fn look_by_the_clock(&mut self) {
        let wait = NOT_BEFORE + SPREAD.mul_f64((self.ways.random.0)());
        self.look_at_silent(self.ways.longest(), wait);
    }

    /// The same, with those too that nobody has answered at for so long. An address at home has the
    /// long waits, and so has one that waits for the person's yes. The way over the account has the
    /// usual ones, as it asks the service, and is tried `wait` after the others.
    fn look_at_silent(&mut self, at_most: Duration, wait: Duration) {
        self.look_later();
        if self.waits_for_list() {
            return;
        }
        if self.ways.looking.is_some() {
            self.ways.look_again = true;
            return;
        }
        self.ways.look_again = false;
        if self.ways.trying.is_none() {
            // This look decides it anew.
            self.ways.try_at = None;
        }
        let at = self.places_before();
        let now = Instant::now();
        let ways = &self.ways;
        let tries: Vec<_> = { self.gate.routes().iter().enumerate().take(at) }
            .filter(|(_, route)| route.account().is_none() && ways.is_ripe(route, at_most))
            .filter(|(_, route)| {
                // One that the machine told can need the Keychain as the account's does.
                { route.over_account() }.is_none_or(|machine| {
                    !machine.waits_for_a_press() && !machine.is_keychain_asked()
                })
            })
            .filter(|(_, route)| {
                // And so can one that is opened with this device's key.
                { route.by_key() }.is_none_or(|by_key| {
                    !by_key.waits_for_a_press() && !by_key.device().is_keychain_asked()
                })
            })
            .map(|(at, route)| (route.saved().to_owned(), self.gate.preflight(at)))
            .collect();
        let ask = |route: Route| (route.saved().to_owned(), self.gate.is_there(&route));
        let asked: Vec<_> = { self.waiting().into_iter() }
            .filter(|route| {
                let silent = ways.silent.get(route.saved());
                silent.is_none_or(|silence| silence.until(LONGEST_SILENCE) <= now)
            })
            .map(ask)
            .collect();
        let at: Vec<String> = { tries.iter().map(|(saved, _)| saved) }
            .chain(asked.iter().map(|(saved, _)| saved))
            .cloned()
            .collect();
        let tries_account = self.may_try_account(at_most.max(LONGEST_IN_USE));
        if at.is_empty() {
            if tries_account {
                self.try_account_after(wait);
            }
        } else {
            self.ways.try_next = tries_account.then_some(wait);
            self.ways.looked = Some(now);
            let tries = tries
                .into_iter()
                .map(|(saved, trying)| async move { (saved, trying.await) });
            let asked = asked
                .into_iter()
                .map(|(saved, there)| async move { (saved, there.await) });
            let (tries, asked) = (join_all(tries), join_all(asked));
            let task = tokio::spawn(async move { tokio::join!(tries, asked) });
            self.ways.looking = Some(Looking { at, task });
        }
    }

    /// Whether the way over the account is to be tried: it is before the one in use, or wherever it
    /// stands while addresses are in doubt, as over it the machine tells which are its own.
    fn may_try_account(&self, at_most: Duration) -> bool {
        let (ways, active) = (&self.ways, self.gate.at());
        let before = self.places_before();
        let mut all = self.gate.routes().iter().enumerate();
        all.any(|(at, route)| {
            let Some(machine) = route.account() else {
                return false;
            };
            let is_aside = { ways.broke.as_ref() }.is_some_and(|broke| broke.from > Instant::now());
            ways.trying.is_none()
                && (at < before || ways.doubts_any() && active != Some(at))
                && ways.is_ripe(route, at_most)
                && !is_aside
                && !machine.waits_for_a_press()
        })
    }

    fn try_account_after(&mut self, wait: Duration) {
        match wait.is_zero() {
            true => self.try_account(),
            false => self.ways.try_at = Some(Instant::now() + wait),
        }
    }

    fn is_keychain_asked(&self) -> bool {
        let mut all = self.gate.routes().iter().filter_map(Route::account);
        all.any(Machine::is_keychain_asked)
    }

    /// Tries the way over the account beside the connection, and beside the looks at the others.
    fn try_account(&mut self) {
        let now = Instant::now();
        if self.is_keychain_asked() {
            // The person may answer any moment.
            self.ways.try_at = Some(now + ACCOUNT_GAP);
            return;
        }
        let next = self.ways.tried.map(|at| at + ACCOUNT_GAP);
        if let Some(next) = next.filter(|next| *next > now) {
            self.ways.try_at = Some(next);
            return;
        }
        let mut all = self.gate.routes().iter();
        let Some(at) = all.position(|route| route.account().is_some()) else {
            return;
        };
        let saved = self.gate.routes()[at].saved().to_owned();
        let task = tokio::spawn(self.gate.preflight(at));
        self.ways.trying = Some(Trying { saved, task });
        self.ways.tried = Some(now);
        self.ways.looked = Some(now);
        self.ways.try_at = None;
    }

    /// [`Ways::try_at`] has come. What is still under way began before something changed.
    pub(super) fn try_account_again(&mut self) {
        if self.ways.trying.is_some() && self.is_keychain_asked() {
            self.ways.try_at = Some(Instant::now() + ACCOUNT_GAP);
            return;
        }
        self.ways.try_at = None;
        self.ways.trying = None;
        if self.ways.ready.is_none() && self.may_try_account(self.ways.longest()) {
            self.try_account();
        }
    }

    /// What came of [`Worker::try_account`].
    pub(super) fn account_tried(&mut self, saved: String, came: Option<Result<Landed, Unopened>>) {
        if let Some(Ok(landed)) = &came
            && !self.gate.has(&landed.route)
        {
            // Of a sign-in that is over.
            return;
        }
        let is_there = matches!(came, Some(Ok(_)));
        let at = place_of(&self.gate, &saved);
        let is_wanted = at.is_some_and(|at| at < self.places_before()) || self.ways.doubts_any();
        // Another one is there already, or the ways are others now.
        if at.is_none() || is_there && (!is_wanted || self.ways.ready.is_some()) {
            return;
        }
        if is_there {
            self.ways.try_at = None;
        } else if self.ways.try_at.is_some() {
            // It is tried anew in a moment, which says more.
            return;
        }
        self.take_looked(vec![(saved, came)]);
    }

    /// What came of asking the addresses that wait for the person's yes who is there.
    fn take_there(&mut self, there: There) {
        let waiting = self.waiting();
        for (saved, there) in there {
            if !there {
                self.note_silent(saved, Why::Silent);
            } else if self.ways.unencrypted.answers.is_none()
                && waiting.iter().any(|route| route.saved() == saved)
            {
                self.ways.unencrypted.answers = Some(saved.into());
                self.publish_told();
            }
        }
    }

    /// It is not looked at for a while ([`Silence::until`]). The count begins anew once it answers.
    fn note_silent(&mut self, saved: String, why: Why) {
        let before = self.ways.silent.get(&saved);
        let before = before.filter(|before| before.why != Why::Silent || why == Why::Silent);
        let silence = Silence {
            since: Instant::now(),
            failures: before.map_or(0, |silence| silence.failures) + 1,
            why,
        };
        self.ways.silent.insert(saved, silence);
    }

    /// There is another session for this address. What was held against the one before is over.
    pub(super) fn begins_anew(&mut self, saved: &str) {
        self.ways.silent.remove(saved);
        self.ways.refused.retain(|refused| refused != saved);
        self.publish_way();
    }

    /// The server does not take this device's sign-in there.
    pub(super) fn note_refused(&mut self, saved: String) {
        if !self.ways.refused.contains(&saved) {
            self.ways.refused.push(saved);
            self.publish_way();
        }
    }

    /// A look is over. One that was to be made meanwhile is made now, unless a better way is there.
    pub(super) fn looked(&mut self, mut looked: Looked, there: There) {
        // One that went meanwhile, or whose session did: that says nothing of the next one there.
        looked.retain(|(saved, _)| place_of(&self.gate, saved).is_some());
        self.take_looked(looked);
        self.take_there(there);
        let next = self.ways.try_next.take();
        if self.ways.ready.is_some() {
            return;
        }
        if self.ways.look_again {
            self.look();
        } else if let Some(wait) = next
            && self.may_try_account(self.ways.longest())
        {
            self.try_account_after(wait);
        }
    }

    /// What came of [`Worker::look`].
    fn take_looked(&mut self, looked: Looked) {
        let now = Instant::now();
        for (saved, came) in looked {
            if let Some(Ok(landed)) = came {
                self.ways.silent.remove(&saved);
                if self.ways.ready.is_none() {
                    self.ways.ready = Some((landed, now));
                    self.ways.look_at = Some(now);
                }
                continue;
            }
            let why = match &came {
                Some(Err(why)) => Why::of(why),
                Some(Ok(_)) | None => Why::Silent,
            };
            self.note_silent(saved.clone(), why);
            if let Some(Err(Unopened::SignIn(_))) = came {
                for saved in self.lose_refused(vec![saved]) {
                    self.note_refused(saved);
                }
            }
        }
    }

    /// Goes over to the better way if it is there and nothing is cut off, else looks at the better
    /// ways again.
    pub(super) fn switch_or_look(&mut self, link: &Link) -> Result<(), Ended> {
        if self.waits_for_list() {
            // It tells none, or nobody asks for its configuration. The next start tries it again.
            self.ways.checked = true;
            self.gate.change(self.with_found(self.own_ways()));
        }
        let now = Instant::now();
        let ready = self.ways.ready.take();
        // A way that was found may be gone since.
        let ready = ready.filter(|(landed, _)| self.gate.has(&landed.route));
        let Some((landed, since)) = ready else {
            // While the app is hidden this is all that notices it.
            match self.ways.has_tailscale_back() {
                true => self.look_past_silence(),
                false => self.look_by_the_clock(),
            }
            return Ok(());
        };
        // One that waited for longer may be dead.
        let fresh = now.duration_since(since) < KEPT_READY;
        match (self.is_asking(link), fresh) {
            (false, true) => return Err(Ended::Switch(Box::new(landed))),
            (false, false) => self.look_by_the_clock(),
            (true, true) => {
                self.ways.ready = Some((landed, since));
                self.ways.look_at = Some(now + STILL_BUSY);
            }
            // Whatever it is may take long: no new connection every few seconds until then.
            (true, false) => self.look_later(),
        }
        Ok(())
    }

    /// Something is under way that a new connection would cut off, or a change that it would ask for
    /// a second time.
    fn is_asking(&self, link: &Link) -> bool {
        let run = self.run.as_ref();
        !self.commands.iter().all(Command::is_read)
            || self.dictation.is_live()
            || link.out.busy()
            || self.followed.iter().any(Followed::is_once)
            || run.is_some_and(|run| run.request.is_some() && !run.opened)
            || Arc::strong_count(&self.posting) > 1
    }

    /// The connection broke. A way over which it does not hold goes behind the others for a while.
    pub(super) fn way_broke(&mut self, held: Duration, failures: u32) {
        let again = std::mem::take(&mut self.ways.switched) || failures > 0;
        if self.gate.routes().len() < 2 {
            return;
        }
        let Some(at) = self.gate.at() else {
            return;
        };
        let route = &self.gate.routes()[at];
        let (saved, is_account) = (route.saved().to_owned(), route.account().is_some());
        let cool = (held < STABLE_AFTER && again).then_some(COOL_DOWN);
        if is_account {
            self.ways.account_broke(cool);
        }
        if let Some(cool) = cool {
            self.ways.cooled.insert(saved, Instant::now() + cool);
        }
    }
}

#[cfg(test)]
mod tests;
