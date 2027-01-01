//! The addresses that a machine tells itself which was paired by its address: each needs a session
//! of its own, which the machine gives over the connection of that pairing
//! ([`crate::connect::ByKey::asks_there`]). So they are had ahead of the time when that address is
//! away: one after the other, and only those that answer. The session of an address that is not in
//! use is renewed once a day, or it would end unused.
//!
//! The paired address may be one that nothing encrypts. Then somebody in between can tell others:
//! only some are taken ([`crate::routes::Found::held`]), and none goes because it is not told.
//!
//! A machine that is reached over SSH is the same, with two differences: what it tells there is sure, and
//! the session over SSH is a plain one that never leaves the tunnel ([`crate::connect::OverSsh`]). What
//! it gives can be taken away: it is not asked for again, and the machine is told that it is over.
//!
//! Upstream uses the one token of the pairing at all of them, encrypted or not.

use std::collections::HashMap;
use std::io;

use tokio::task::JoinHandle;

use super::ways::{LONGEST_SILENCE, LOOK_AFTER};
use super::*;
use crate::connect::{ByKey, Giver, Unlearned, Yes};
use crate::http::{self, HttpError};
use crate::offline::{Keeper, KeptLearned};
use crate::routes::{
    Beside, Found, Kind, MOST_FOUND, Tried, read_in_doubt, read_over_ssh, read_told, same_address,
};
use crate::ssh::over_ssh;
use crate::store::{AfterEnd, Learned, PutAway};

/// What is known of them.
#[derive(Default)]
pub(super) struct Learning {
    /// Those that there is a session for.
    pub(super) ways: Vec<Learned>,
    /// What the person took away.
    pub(super) put_away: PutAway,
    /// Given over SSH, and not taken by the machine. It is asked why before there is another one: one
    /// that a person ended stays away.
    refused: Vec<Refused>,
    /// The machine that is connected gives sessions over SSH.
    pub(super) gives: bool,
    /// What the machine told last over this connection, and the saved way that it goes with.
    told: Vec<Found>,
    told_over: String,
    /// Nobody in between could change that.
    is_sure: bool,
    /// Nothing is done about these addresses for a while.
    wait: HashMap<String, Wait>,
    under_way: Option<Tending>,
    at: Option<Instant>,
}

struct Refused {
    learned: Learned,
    /// It was asked before, and no answer came. That question may be what ended it.
    is_unsure: bool,
}

/// Nothing is done about an address.
struct Wait {
    until: Instant,
    /// How often in a row it did not work.
    failures: u32,
    /// The machine was reached there, and nothing came of it. That stays so when the address goes and
    /// comes back: else a machine that says no is asked at each time.
    stays: bool,
}

/// What is under way for one address. Given up when dropped.
struct Tending {
    saved: String,
    /// The address has gone since: what comes of it says nothing of one that is back.
    is_of_before: bool,
    /// The pairing that is asked for a session, at the saved way. None: it is something else.
    learns: Option<(String, String)>,
    task: JoinHandle<Tended>,
}

impl Drop for Tending {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What came of it.
pub(super) enum Tended {
    Learned(Box<Learned>),
    /// The person took the address away meanwhile.
    Unwanted(Box<Learned>),
    Unlearned(Unlearned),
    Renewed,
    /// The machine does not take the session any more.
    Over,
    /// The machine knows that this one is over, which the person took away.
    Ended,
    Asked(Asked),
    /// It may work later.
    Failed,
    /// The same, of an address that has gone meanwhile.
    FailedBefore,
}

/// What came of asking whether one is over that the machine did not take.
pub(super) enum Asked {
    /// No answer.
    Unanswered,
    /// It was not over before that, or nobody knows. There may be another one.
    WasThere,
    /// A person had ended it.
    Over(AfterEnd),
}

enum Job {
    Learn(Found),
    Renew(Route),
    /// Tells the machine that a session is over, which it calls so.
    End(String),
    /// The same of one that it did not take. The answer says whether it was over. With
    /// [`Refused::is_unsure`].
    Ask(Box<Learned>, bool),
}

impl Learning {
    /// Waits until what is under way is over, and lets go of it then. Never, while there is nothing.
    pub(super) async fn tended(&mut self) -> (String, Tended) {
        let Some(under_way) = &mut self.under_way else {
            return std::future::pending().await;
        };
        let tended = (&mut under_way.task).await;
        let saved = std::mem::take(&mut under_way.saved);
        let is_of_before = under_way.is_of_before;
        self.under_way = None;
        let tended = match tended.unwrap_or(Tended::Failed) {
            Tended::Unlearned(Unlearned::Away) | Tended::Failed if is_of_before => {
                Tended::FailedBefore
            }
            tended => tended,
        };
        (saved, tended)
    }

    pub(super) fn when(&self) -> Option<Instant> {
        self.at
    }

    /// A connection is open, and the machine has told nothing over it.
    fn begin_anew(&mut self) {
        self.told.clear();
        self.told_over.clear();
        self.is_sure = false;
    }

    /// The device may be on another network by now.
    pub(super) fn hurry(&mut self) {
        self.wait.clear();
        self.at = self.at.map(|_| Instant::now());
    }

    /// Tailscale is back on this computer. What the machine itself said stays so.
    pub(super) fn hurry_silent(&mut self) {
        self.wait.retain(|_, wait| wait.stays);
        self.at = self.at.map(|_| Instant::now());
    }

    /// Nothing is held against an address that the machine tells no longer, should it come back, but
    /// for what the machine itself said. `there`: whether it is one of the ways all the same.
    pub(super) fn forget_gone(&mut self, there: impl Fn(&str) -> bool) {
        if self.told_over.is_empty() {
            // It told nothing over this connection.
            return;
        }
        let told = &self.told;
        let is_gone = |saved: &str| !there(saved) && !told.iter().any(|one| one.origin == saved);
        self.wait
            .retain(|saved, wait| wait.stays || !is_gone(saved));
        if let Some(under_way) = &mut self.under_way {
            under_way.is_of_before |= is_gone(&under_way.saved);
        }
    }

    fn is_removed(&self, origin: &str) -> bool {
        self.put_away.removed.iter().any(|one| one == origin)
    }

    /// Whether the machine gives this device sessions for what it told last. One that was told over SSH
    /// and is too old says so before it is asked.
    fn may_give(&self) -> bool {
        !over_ssh(&self.told_over) || self.gives
    }

    /// The pairing over SSH that this way goes with: it is the way over SSH, or was given there.
    fn ssh_of(&self, way: &Route) -> Option<String> {
        if !way.is_learned() {
            let giver = way.giver().filter(|_| over_ssh(way.saved()));
            return giver.map(|giver| giver.pairing());
        }
        let mut ways = self.ways.iter();
        let one = ways.find(|one| one.found.origin == way.saved())?;
        over_ssh(&one.own).then(|| one.pairing.clone())
    }

    /// The person took this one away. The machine is to be told.
    fn is_to_end(&mut self, one: &Learned) {
        let ends = &mut self.put_away.ends;
        if let Some(one) = one.to_end()
            && !ends.contains(&one)
        {
            ends.push(one);
        }
    }

    /// Whether the machine tells it for the devices of its account alone: no session of a pairing
    /// counts there.
    fn is_account_only(&self, origin: &str) -> bool {
        { self.told.iter() }.any(|one| one.origin == origin && one.account_only)
    }

    fn has(&self, origin: &str) -> bool {
        self.ways.iter().any(|one| one.found.origin == origin)
    }

    /// Nothing is done about it for a while, and longer each time.
    fn wait(&mut self, saved: &str) {
        self.waits(saved, false);
    }

    /// See [`Wait::stays`].
    fn waits(&mut self, saved: &str, stays: bool) {
        let before = self.wait.get(saved);
        let failures = before.map_or(0, |wait| wait.failures) + 1;
        let stays = stays || before.is_some_and(|wait| wait.stays);
        let wait = LOOK_AFTER * 2_u32.saturating_pow(failures);
        let wait = Wait {
            until: Instant::now() + wait.min(LONGEST_SILENCE),
            failures,
            stays,
        };
        self.wait.insert(saved.to_owned(), wait);
    }
}

/// The session of the pairing that gave this one, while its way is among these.
fn giver(own: &[Route], learned: &Learned) -> Option<Giver> {
    let way = own.iter().find(|way| way.saved() == learned.own)?;
    way.giver()
        .filter(|giver| giver.pairing() == learned.pairing)
}

fn over_account(own: &[Route]) -> bool {
    own.iter().any(|way| way.account().is_some())
}

impl Worker {
    /// The addresses that go with these ways and need no account: those that there is a session for,
    /// and those about which the person is asked. With an account that is there for the others.
    pub(super) fn beside(&self, own: &[Route]) -> Vec<Beside> {
        let learning = &self.ways.learning;
        let learned = { learning.ways.iter() }.filter(|one| {
            giver(own, one).is_some() && !learning.is_account_only(&one.found.origin)
        });
        let mut all: Vec<Beside> = learned
            .map(|one| Beside {
                found: one.found.clone(),
                own: one.own.clone(),
            })
            .collect();
        if !over_account(own) && learning.may_give() {
            let asked = { learning.told.iter() }.filter(|one| one.asks() && !one.account_only);
            let asked = asked.filter(|found| !learning.is_removed(&found.origin));
            for found in asked.filter(|found| !learning.has(&found.origin)) {
                all.push(Beside {
                    found: found.clone(),
                    own: learning.told_over.clone(),
                });
            }
        }
        all
    }

    /// The way at this address with the session that there is for it.
    pub(super) fn learned_at(&self, own: &[Route], found: &Found) -> Option<Route> {
        let mut learned = self.ways.learning.ways.iter();
        let learned = learned.find(|one| one.found.origin == found.origin)?;
        let session = giver(own, learned)?.learned(learned, &self.ways.yes);
        Some(Route::learned(&learned.found, session))
    }

    /// This address without a session: who is there can be asked, and nothing else.
    pub(super) fn unopened_at(&self, own: &[Route], found: &Found) -> Option<Route> {
        let mut own = own.iter();
        let way = own.find(|way| way.saved() == self.ways.learning.told_over)?;
        let session = way.giver()?.unopened(found, &self.ways.yes);
        Some(Route::learned(found, session))
    }

    /// After the ways changed: what came over a pairing that another one took the place of is over,
    /// and the app is told what there is now.
    pub(super) fn settle_learned(&mut self) {
        let own = self.own_ways();
        let is_over = |one: &Learned| {
            let mut ways = own.iter();
            // One that cannot be begun now may be the same pairing.
            ways.any(|way| way.saved() == one.own && !way.is_shut()) && giver(&own, one).is_none()
        };
        let learning = &mut self.ways.learning;
        // The disk has let go of them already: those that are there now may be of the new pairing.
        learning.ways.retain(|one| !is_over(one));
        learning.refused.retain(|one| !is_over(&one.learned));
        learning.under_way.take_if(|one| {
            let unwanted = |(saved, pairing): &(String, String)| {
                let is_it = |way: &Route| {
                    let giver = way.giver();
                    way.saved() == saved && giver.is_some_and(|giver| giver.pairing() == *pairing)
                };
                over_account(&own) || !own.iter().any(is_it)
            };
            one.learns.as_ref().is_some_and(unwanted)
        });
        let beside = self.beside(&own);
        let (removed, older) = self.of_ssh(&own);
        let told = &self.ways.told;
        if told.beside != beside || told.removed != removed || told.older != older {
            let told = Arc::make_mut(&mut self.ways.told);
            (told.beside, told.removed, told.older) = (beside, removed, older);
            self.publish_told();
        }
        self.tend();
    }

    /// What the machine told over SSH and is not used: the addresses that the person took away, and
    /// whether it has one on Tailscale that it is too old to let this device in at.
    fn of_ssh(&self, own: &[Route]) -> (Vec<Found>, bool) {
        let learning = &self.ways.learning;
        if !over_ssh(&learning.told_over) || over_account(own) {
            return (Vec::new(), false);
        }
        let is_own = |found: &Found| {
            own.iter()
                .any(|way| same_address(way.saved(), &found.origin))
        };
        // Nothing that is given or paired opens one for the account alone, so no hint leads there.
        let told = { learning.told.iter() }.filter(|found| !found.account_only && !is_own(found));
        let is_on_tailscale = told.clone().any(|found| found.kind() == Kind::Tailnet);
        let removed = told.filter(|found| learning.is_removed(&found.origin));
        (
            removed.cloned().collect(),
            is_on_tailscale && !learning.gives,
        )
    }

    /// The person takes this address away, which the machine told over SSH, or has it back. Whether
    /// that changes what an attempt does.
    pub(super) fn use_found(&mut self, origin: &str, yes: bool) -> bool {
        if let Some(kept) = &self.kept {
            let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
            kept.put_learned_away(origin.to_owned(), !yes, move |done| {
                if let Err(error) = done {
                    let reason = format!(
                        "Could not keep that. The route is as it was at the next start: {error}"
                    );
                    // Nobody listens when the app is closing.
                    let _ = events.send(Event::Failed { reason });
                    wake();
                }
            });
        }
        self.uses_found(origin, yes)
    }

    /// The same without writing it down.
    fn uses_found(&mut self, origin: &str, yes: bool) -> bool {
        let learning = &mut self.ways.learning;
        learning.put_away.removed.retain(|one| one != origin);
        learning.wait.remove(origin);
        if !yes {
            learning.put_away.removed.push(origin.to_owned());
            // A session that is being made is waited for, to be ended.
            learning
                .under_way
                .take_if(|one| one.saved == origin && one.learns.is_none());
            for one in self.lose(origin) {
                self.ways.learning.is_to_end(&one);
            }
        }
        if self.change_ways(self.own_ways()) {
            return true;
        }
        self.settle_learned();
        false
    }

    /// The connection is another one now. What the machine tells counts for the one that it came
    /// over.
    pub(super) fn begin_to_learn(&mut self) {
        self.ways.learning.begin_anew();
        self.settle_learned();
    }

    /// The machine tells these now, over this way. Whether that is something else than before. One
    /// that it tells no longer is still used: it may be back soon.
    pub(super) fn hear_beside(&mut self, active: &Route, endpoints: &Value) -> bool {
        let learning = &mut self.ways.learning;
        let own = if active.is_learned() {
            let mut ways = learning.ways.iter();
            let one = ways.find(|one| one.found.origin == active.saved());
            one.map(|one| one.own.clone())
        } else {
            let giver = active.giver().filter(Giver::teaches);
            giver.map(|_| active.saved().to_owned())
        };
        let Some(own) = own else {
            return false;
        };
        let is_ssh = over_ssh(active.saved());
        let is_sure = active.is_sure() || is_ssh;
        let told = match is_sure {
            // Also what it tells at an address that it gave over SSH.
            true if over_ssh(&own) => read_over_ssh(endpoints),
            true => read_told(endpoints),
            false => read_in_doubt(endpoints),
        };
        let is_new = learning.told != told || learning.told_over != own;
        learning.told = told;
        learning.told_over = own;
        learning.is_sure = is_sure;
        // The person is asked about one that is told.
        let asks = |origin: &str| {
            let mut told = learning.told.iter().chain(self.ways.told.found.iter());
            told.any(|one| one.origin == origin && one.asks())
        };
        let answers = &mut self.ways.unencrypted.answers;
        if answers.take_if(|one| !asks(one)).is_some() {
            self.publish_told();
        }
        is_new
    }

    /// Begins with the next thing that there is to do, or says when there may be one.
    pub(super) fn tend(&mut self) {
        self.ways.learning.at = None;
        let is_up = matches!(self.state, State::Connected { .. }) && self.gate.at().is_some();
        if !is_up || self.ways.learning.under_way.is_some() {
            return;
        }
        self.note_renewed();
        if self.makes_room() {
            // That began with the next thing.
            return;
        }
        let now = Instant::now();
        // The day of a renewal ends while nothing else happens.
        let idle = (!self.ways.learning.ways.is_empty()).then(|| now + LONGEST_SILENCE);
        let mut soonest = idle;
        for (saved, job) in self.to_tend() {
            let until = self.ways.learning.wait.get(&saved).map(|wait| wait.until);
            match until.filter(|until| *until > now) {
                Some(until) => soonest = Some(soonest.map_or(until, |at| at.min(until))),
                None => return self.begin_with(saved, job),
            }
        }
        self.ways.learning.at = soonest;
    }

    /// Writes down once a day that a session was renewed: unused it ends at the machine.
    fn note_renewed(&mut self) {
        for route in self.gate.routes().iter().filter(|way| way.is_learned()) {
            let Some(by_key) = route.by_key() else {
                continue;
            };
            let mut ways = self.ways.learning.ways.iter_mut();
            if let Some(one) = ways.find(|one| one.found.origin == route.saved())
                && let Some(renewed) = by_key.renewed()
                && renewed > one.last
                && by_key.is_day_since(one.last)
            {
                one.last = renewed;
                if let Some(kept) = &self.kept {
                    kept.note_learned(one.clone());
                }
            }
        }
    }

    /// The addresses that a session can be had for now. Only the person's own way teaches, and an
    /// account opens them without that.
    pub(super) fn to_learn(&self) -> Vec<&Found> {
        let (active, own) = (self.gate.active(), self.own_ways());
        let learning = &self.ways.learning;
        // One needs this device's key, for which the Keychain would ask the person once more.
        let teaches = { active.giver() }
            .is_some_and(|giver| giver.teaches() && !giver.device().waits_for_a_press());
        if !teaches || !self.ways.pairs || !learning.may_give() || over_account(&own) {
            return Vec::new();
        }
        let is_own = |origin: &str| own.iter().any(|way| same_address(way.saved(), origin));
        let waits = |found: &Found| found.asks() && !self.ways.unencrypted.allowed;
        { learning.told.iter() }
            .filter(|found| !waits(found) && !found.account_only)
            .filter(|found| !learning.has(&found.origin) && !is_own(&found.origin))
            .filter(|found| !learning.is_removed(&found.origin))
            .filter(|found| {
                let mut refused = learning.refused.iter();
                refused.all(|one| one.learned.found.origin != found.origin)
            })
            .collect()
    }

    /// Whether there may be a session for an address on Tailscale once that is on at this computer: it is
    /// a better way that is none yet.
    pub(super) fn waits_for_tailscale(&self) -> bool {
        let wait = &self.ways.learning.wait;
        let says_no = |found: &Found| wait.get(&found.origin).is_some_and(|wait| wait.stays);
        let mut all = self.to_learn().into_iter();
        all.any(|found| found.kind() == Kind::Tailnet && !says_no(found))
    }

    /// There are as many as there may be, and another one could be had: one goes that the machine has
    /// ended as nobody used it, or that it does not tell any more, where nobody in between could have
    /// changed what it tells. Its session ends unused. Whether one went.
    fn makes_room(&mut self) -> bool {
        let learning = &self.ways.learning;
        let now = Instant::now();
        let is_due = |found: &&Found| {
            let wait = learning.wait.get(&found.origin);
            wait.is_none_or(|wait| wait.until <= now)
        };
        if learning.ways.len() < MOST_FOUND || !self.to_learn().iter().any(is_due) {
            return false;
        }
        let active = self.gate.active();
        let Some(giver) = active.giver() else {
            return false;
        };
        let is_told = |one: &Learned| {
            learning
                .told
                .iter()
                .any(|told| told.origin == one.found.origin)
        };
        let goes = |one: &&Learned| {
            giver.has_ended(one.last)
                || (learning.is_sure && one.own == active.saved() && !is_told(one))
        };
        let mut all = learning.ways.iter().filter(goes).collect::<Vec<_>>();
        all.sort_by_key(|one| one.last);
        let Some(origin) = all.first().map(|one| one.found.origin.clone()) else {
            return false;
        };
        for lost in self.lose(&origin) {
            if let Some(kept) = &self.kept {
                kept.forget_learned(lost);
            }
        }
        self.lay_out(self.own_ways());
        true
    }

    fn to_tend(&self) -> Vec<(String, Job)> {
        let active = self.gate.active();
        let learning = &self.ways.learning;
        let mut jobs = Vec::new();
        // The machine takes it over SSH, or from another one that it gave there. An older one, run on the same
        // data again, would take it for the whole device and end all that this one has.
        if learning.gives
            && let Some(pairing) = learning.ssh_of(&active)
        {
            let ends = learning.put_away.ends.iter();
            for one in ends.filter(|one| one.pairing == pairing) {
                jobs.push((one.session.clone(), Job::End(one.session.clone())));
            }
            let refused = learning.refused.iter();
            for one in refused.filter(|one| one.learned.pairing == pairing) {
                if let Some(given) = &one.learned.given {
                    let job = Job::Ask(Box::new(one.learned.clone()), one.is_unsure);
                    jobs.push((given.session.clone(), job));
                }
            }
        }
        if learning.ways.len() < MOST_FOUND {
            for found in self.to_learn() {
                jobs.push((found.origin.clone(), Job::Learn(found.clone())));
            }
        }
        for route in self.gate.routes() {
            let teaches = learning.ways.iter().any(|one| one.own == route.saved());
            if (route.is_learned() || teaches)
                && !route.is_same(&active)
                && route.by_key().is_some_and(ByKey::is_due)
            {
                jobs.push((route.saved().to_owned(), Job::Renew(route.clone())));
            }
        }
        jobs
    }

    fn begin_with(&mut self, saved: String, job: Job) {
        let keys = self.gate.keys().pinned();
        let mut learns = None;
        let task = match job {
            Job::Learn(found) => {
                let active = self.gate.active();
                let Some(giver) = active.giver() else {
                    return;
                };
                learns = Some((active.saved().to_owned(), giver.pairing()));
                let yes = self.ways.yes.clone();
                let kept = { self.kept.as_ref() }.map(|kept| {
                    let now = giver.now();
                    let may = kept.may_learn(active.saved().to_owned(), giver.pairing(), now);
                    (may, kept.made_none(now), kept.keep_learned())
                });
                tokio::spawn(async move {
                    { learn(&giver, &keys, &found, &yes, kept).await }
                        .unwrap_or_else(Tended::Unlearned)
                })
            }
            Job::Renew(route) => {
                let renewing = self.gate.renew(&route);
                tokio::spawn(async move {
                    match renewing.await {
                        Ok(()) => Tended::Renewed,
                        Err(Unopened::SignIn(_)) => Tended::Over,
                        Err(_) => Tended::Failed,
                    }
                })
            }
            Job::End(session) => tokio::spawn(async move {
                // Also where there is none any more.
                { end(&keys, session).await }.map_or(Tended::Failed, |_| Tended::Ended)
            }),
            Job::Ask(one, is_unsure) => {
                let keep = self.kept.as_ref().map(Keeper::put_ended_away);
                let session = saved.clone();
                tokio::spawn(async move { ask(&keys, session, *one, is_unsure, keep).await })
            }
        };
        self.ways.learning.under_way = Some(Tending {
            saved,
            is_of_before: false,
            learns,
            task,
        });
    }

    /// Whether that changes what an attempt does.
    pub(super) fn take_tended(&mut self, saved: String, tended: Tended) -> bool {
        let mut changed = false;
        match tended {
            Tended::Unwanted(learned) => {
                let learning = &mut self.ways.learning;
                if !learning.is_removed(&learned.found.origin) {
                    learning.put_away.removed.push(learned.found.origin.clone());
                }
                learning.is_to_end(&learned);
                self.settle_learned();
            }
            Tended::Learned(learned) => changed = self.take_learned(*learned),
            Tended::Unlearned(Unlearned::Away) | Tended::Failed => {
                self.ways.learning.wait(&saved);
            }
            Tended::FailedBefore => {}
            Tended::Unlearned(Unlearned::Later | Unlearned::Lost) => {
                self.ways.learning.waits(&saved, true);
            }
            // It would say the same for each.
            Tended::Unlearned(Unlearned::NotLet) => {
                let learning = &mut self.ways.learning;
                for one in learning.told.clone() {
                    learning.waits(&one.origin, true);
                }
                // It may be gone for the moment.
                if !learning.told.iter().any(|one| one.origin == saved) {
                    learning.waits(&saved, true);
                }
            }
            Tended::Ended => {
                let ends = &mut self.ways.learning.put_away.ends;
                ends.retain(|one| one.session != saved);
                self.ways.learning.wait.remove(&saved);
                if let Some(kept) = &self.kept {
                    kept.has_ended_learned(saved);
                }
            }
            Tended::Asked(asked) => changed = self.take_asked(&saved, asked),
            Tended::Renewed => {
                let mut routes = self.gate.routes().iter();
                let route = routes.find(|route| route.saved() == saved);
                let is_due = route.and_then(Route::by_key).is_some_and(ByKey::is_due);
                self.ways.learning.wait.remove(&saved);
                if is_due {
                    // It is good for its first hour, and the machine did not renew it.
                    self.ways.learning.wait(&saved);
                }
            }
            Tended::Over => {
                let routes = self.gate.routes().len();
                for own in self.lose_refused(vec![saved]) {
                    self.ways.learning.waits(&own, true);
                    self.note_refused(own);
                }
                changed = self.gate.routes().len() != routes;
            }
        }
        self.tend();
        changed
    }

    /// There is this session now. Whether that changes what an attempt does.
    fn take_learned(&mut self, learned: Learned) -> bool {
        if self.ways.learning.is_removed(&learned.found.origin) {
            self.ways.learning.is_to_end(&learned);
            return false;
        }
        self.begins_anew(&learned.found.origin);
        self.ways.learning.ways.push(learned);
        let changed = self.lay_out(self.own_ways());
        if matches!(self.state, State::Connected { .. }) {
            self.look();
        }
        changed
    }

    /// What became of the refused one that the machine calls `session`. Whether that changes what an
    /// attempt does.
    fn take_asked(&mut self, session: &str, asked: Asked) -> bool {
        let learning = &mut self.ways.learning;
        let is_it = |one: &Refused| {
            let given = one.learned.given.as_ref();
            given.is_some_and(|given| given.session == session)
        };
        let Some(at) = learning.refused.iter().position(is_it) else {
            // It went with its pairing meanwhile.
            return false;
        };
        if matches!(asked, Asked::Unanswered) {
            learning.refused[at].is_unsure = true;
            learning.wait(session);
            return false;
        }
        learning.wait.remove(session);
        let origin = learning.refused.remove(at).learned.found.origin;
        match asked {
            Asked::Unanswered | Asked::WasThere | Asked::Over(AfterEnd::Nothing) => false,
            Asked::Over(AfterEnd::Removed) => self.uses_found(&origin, false),
            Asked::Over(AfterEnd::Another(learned)) => self.take_learned(*learned),
        }
    }

    /// The session for this address is not used any more, if there is one.
    fn lose(&mut self, origin: &str) -> Vec<Learned> {
        let learning = &mut self.ways.learning;
        let (lost, ways) = { std::mem::take(&mut learning.ways).into_iter() }
            .partition::<Vec<_>, _>(|one| one.found.origin == origin);
        learning.ways = ways;
        lost
    }

    /// The machine does not take this device's sign-in at these. What it gave by itself is not used
    /// again in this run, and another one is asked for after a while. On the disk it stays until
    /// then: nothing is forgotten because of an answer. Gives those that the person paired.
    pub(super) fn lose_refused(&mut self, refused: Vec<String>) -> Vec<String> {
        let mut own = Vec::new();
        let before = self.ways.learning.ways.len();
        for one in refused {
            let lost = self.lose(&one);
            if lost.is_empty() {
                own.push(one);
            } else {
                self.ways.learning.waits(&one, true);
                let given = lost.into_iter().filter(|one| one.given.is_some());
                let given = given.map(|learned| Refused {
                    learned,
                    is_unsure: false,
                });
                self.ways.learning.refused.extend(given);
            }
        }
        if self.ways.learning.ways.len() < before {
            self.lay_out(self.own_ways());
        }
        own
    }

    /// The same after an attempt that came to nothing.
    pub(super) fn lose_not_taken(&mut self, tried: &Tried) {
        let routes = self.gate.routes();
        let refused = { tried.not_taken.iter() }.filter_map(|at| routes.get(*at));
        let refused = refused.filter(|route| route.is_learned());
        let refused = refused.map(|route| route.saved().to_owned()).collect();
        self.lose_refused(refused);
    }
}

/// Tells the machine that the session which it calls so is over. Whether it was not before.
async fn end(keys: &Keys, session: String) -> Result<bool, HttpError> {
    let what = json!({"sessionId": session});
    let said = http::own_json(keys, "/api/auth/clients/revoke", Some(what)).await?;
    let said = serde_json::from_slice::<Value>(&said);
    let said = said.map_err(|error| HttpError::Unreadable(error.to_string()))?;
    let was_there = said["revoked"].as_bool();
    was_there.ok_or_else(|| HttpError::Unreadable("It does not say so.".to_owned()))
}

/// Asks whether `one` was over, which the machine calls so and did not take. If it was, that is kept: none
/// that was given over SSH is over before that one unless a person ended it.
async fn ask(
    keys: &Keys,
    session: String,
    one: Learned,
    is_unsure: bool,
    keep: Option<impl FnOnce(&Learned) -> io::Result<AfterEnd> + Send + 'static>,
) -> Tended {
    let was_there = match end(keys, session).await {
        Ok(was_there) => was_there,
        Err(HttpError::NotSent(_)) => return Tended::Failed,
        // The machine may have ended it all the same.
        Err(_) => return Tended::Asked(Asked::Unanswered),
    };
    if was_there || is_unsure {
        return Tended::Asked(Asked::WasThere);
    }
    let Some(keep) = keep else {
        return Tended::Asked(Asked::Over(AfterEnd::Removed));
    };
    match tokio::task::spawn_blocking(move || keep(&one)).await {
        Ok(Ok(after)) => Tended::Asked(Asked::Over(after)),
        // It is asked again, and says the same.
        _ => Tended::Failed,
    }
}

/// Has a session for this address, and writes it down. With what is `kept`: whether one may be asked
/// for, that none came of it, and the session itself.
async fn learn(
    giver: &Giver,
    keys: &Keys,
    found: &Found,
    yes: &Yes,
    kept: Option<(
        impl FnOnce() -> io::Result<bool> + Send + 'static,
        impl FnOnce() -> io::Result<()> + Send + 'static,
        impl FnOnce(&Learned) -> io::Result<KeptLearned> + Send + 'static,
    )>,
) -> Result<Tended, Unlearned> {
    let teaching = giver.asks_there(keys.trust(), found, yes).await?;
    let Some((may, made_none, keep)) = kept else {
        let learned = teaching.learns(keys).await?;
        return Ok(Tended::Learned(Box::new(learned)));
    };
    if !matches!(tokio::task::spawn_blocking(may).await, Ok(Ok(true))) {
        return Err(Unlearned::Later);
    }
    let learned = teaching.learns(keys).await;
    if matches!(learned, Err(Unlearned::Later | Unlearned::NotLet)) {
        // At worst it counts all the same.
        let _ = tokio::task::spawn_blocking(made_none).await;
    }
    let learned = learned?;
    let one = learned.clone();
    match tokio::task::spawn_blocking(move || keep(&one)).await {
        Ok(Ok(KeptLearned::Written)) => Ok(Tended::Learned(Box::new(learned))),
        Ok(Ok(KeptLearned::Removed)) => Ok(Tended::Unwanted(Box::new(learned))),
        // Its session ends unused.
        _ => Err(Unlearned::Lost),
    }
}
