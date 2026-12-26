//! The addresses that a machine tells itself which was paired by its address: each needs a session
//! of its own, which the machine gives over the connection of that pairing
//! ([`crate::connect::ByKey::learns`]). So they are had ahead of the time when that address is away:
//! one after the other, and only those that answer. The session of an address that is not in use is
//! renewed once a day, or it would end unused.
//!
//! Upstream uses the one token of the pairing at all of them, encrypted or not.

use std::collections::HashMap;

use tokio::task::JoinHandle;

use super::ways::{LONGEST_SILENCE, LOOK_AFTER};
use super::*;
use crate::access::{self, Ask};
use crate::connect::{ByKey, Unlearned};
use crate::routes::{Beside, Found, MOST_FOUND, Tried, read_told, same_address};
use crate::store::Learned;

/// What is known of them.
#[derive(Default)]
pub(super) struct Learning {
    /// Those that there is a session for.
    pub(super) ways: Vec<Learned>,
    /// What the machine told last in this run, and the saved way that it goes with.
    told: Vec<Found>,
    told_over: String,
    /// How the machine calls the sessions that it did not take any more, by their address. Each ends
    /// once there is another one: whoever is in between can turn one down that is good.
    refused: HashMap<String, Option<String>>,
    /// Since when it does not tell one of the `ways` any more.
    missing: HashMap<String, Instant>,
    /// Nothing is done about an address until then, and how often in a row it did not work.
    wait: HashMap<String, (Instant, u32)>,
    under_way: Option<Tending>,
    at: Option<Instant>,
}

/// What is under way for one address. Given up when dropped.
struct Tending {
    saved: String,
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
    Unlearned(Unlearned),
    Renewed,
    /// The machine does not take the session any more.
    Over,
    /// It may work later.
    Failed,
    /// The machine was told to end the session.
    Ended,
}

enum Job {
    Learn(Found),
    Renew(Route),
    End(Learned),
}

impl Learning {
    /// Waits until what is under way is over, and lets go of it then. Never, while there is nothing.
    pub(super) async fn tended(&mut self) -> (String, Tended) {
        let Some(under_way) = &mut self.under_way else {
            return std::future::pending().await;
        };
        let tended = (&mut under_way.task).await;
        let saved = std::mem::take(&mut under_way.saved);
        self.under_way = None;
        (saved, tended.unwrap_or(Tended::Failed))
    }

    pub(super) fn when(&self) -> Option<Instant> {
        self.at
    }

    /// The device may be on another network by now.
    pub(super) fn hurry(&mut self) {
        self.wait.clear();
        self.at = self.at.map(|_| Instant::now());
    }

    fn has(&self, origin: &str) -> bool {
        self.ways.iter().any(|one| one.found.origin == origin)
    }

    /// Nothing is done about it for a while, and longer each time.
    fn wait(&mut self, saved: &str) {
        let failures = self.wait.get(saved).map_or(0, |(_, failures)| *failures) + 1;
        let wait = LOOK_AFTER * 2_u32.saturating_pow(failures);
        let until = Instant::now() + wait.min(LONGEST_SILENCE);
        self.wait.insert(saved.to_owned(), (until, failures));
    }
}

/// The session of the pairing that gave this one, while its way is among these.
fn giver<'a>(own: &'a [Route], learned: &Learned) -> Option<&'a ByKey> {
    let way = own.iter().find(|way| way.saved() == learned.own)?;
    way.own_by_key()
        .filter(|by_key| by_key.pairing() == learned.pairing)
}

fn over_account(own: &[Route]) -> bool {
    own.iter().any(|way| way.account().is_some())
}

impl Worker {
    /// The addresses that go with these ways and need no account: those that there is a session for,
    /// and those about which the person is asked. With an account that is there for the others.
    pub(super) fn beside(&self, own: &[Route]) -> Vec<Beside> {
        let learning = &self.ways.learning;
        let learned = { learning.ways.iter() }.filter(|one| giver(own, one).is_some());
        let mut all: Vec<Beside> = learned
            .map(|one| Beside {
                found: one.found.clone(),
                own: one.own.clone(),
            })
            .collect();
        if !over_account(own) {
            let asked = learning.told.iter().filter(|found| found.asks());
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
        let session = way.own_by_key()?.unopened(found, &self.ways.yes);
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
        let (over, ways) = { std::mem::take(&mut learning.ways).into_iter() }.partition(is_over);
        learning.ways = ways;
        learning.under_way.take_if(|one| {
            let unwanted = |(saved, pairing): &(String, String)| {
                let is_it = |way: &Route| {
                    let by_key = way.own_by_key();
                    way.saved() == saved
                        && by_key.is_some_and(|by_key| by_key.pairing() == *pairing)
                };
                over_account(&own) || !own.iter().any(is_it)
            };
            one.learns.as_ref().is_some_and(unwanted)
        });
        self.forget_on_disk(over);
        let beside = self.beside(&own);
        if self.ways.told.beside != beside {
            Arc::make_mut(&mut self.ways.told).beside = beside;
            self.publish_told();
        }
        self.tend();
    }

    fn forget_on_disk(&self, ways: Vec<Learned>) {
        if let Some(kept) = &self.kept {
            for way in ways {
                kept.forget_learned(way);
            }
        }
    }

    /// The machine tells these now, over this way. Whether that is something else than before. One
    /// that it tells no longer is still used: it may be back soon.
    pub(super) fn hear_beside(&mut self, active: &Route, endpoints: &Value) -> bool {
        let Some(by_key) = active.by_key() else {
            return false;
        };
        let learning = &mut self.ways.learning;
        let own = if by_key.is_learned() {
            let mut ways = learning.ways.iter();
            let one = ways.find(|one| one.found.origin == active.saved());
            one.map(|one| one.own.clone())
        } else {
            by_key.teaches().then(|| active.saved().to_owned())
        };
        let Some(own) = own else {
            return false;
        };
        let told = read_told(endpoints);
        let is_told = |origin: &str| told.iter().any(|one| one.origin == origin);
        let missing = &mut learning.missing;
        missing.retain(|origin, _| !is_told(origin));
        for one in { learning.ways.iter() }.filter(|one| one.own == own) {
            let origin = &one.found.origin;
            if !is_told(origin) && !missing.contains_key(origin) {
                missing.insert(origin.clone(), Instant::now());
            }
        }
        let is_new = learning.told != told || learning.told_over != own;
        learning.told = told;
        learning.told_over = own;
        is_new
    }

    /// Begins with the next thing that there is to do, or says when there may be one.
    pub(super) fn tend(&mut self) {
        self.ways.learning.at = None;
        let is_up = matches!(self.state, State::Connected { .. }) && self.gate.at().is_some();
        if !is_up || self.ways.learning.under_way.is_some() {
            return;
        }
        let now = Instant::now();
        // The day of a renewal ends while nothing else happens.
        let idle = (!self.ways.learning.ways.is_empty()).then(|| now + LONGEST_SILENCE);
        let mut soonest = idle;
        for (saved, job) in self.to_tend(now) {
            let until = self.ways.learning.wait.get(&saved).map(|(until, _)| *until);
            match until.filter(|until| *until > now) {
                Some(until) => soonest = Some(soonest.map_or(until, |at| at.min(until))),
                None => return self.begin_with(saved, job),
            }
        }
        self.ways.learning.at = soonest;
    }

    fn to_tend(&self, now: Instant) -> Vec<(String, Job)> {
        let (active, own) = (self.gate.active(), self.own_ways());
        let learning = &self.ways.learning;
        // Only the person's own way teaches, and an account opens them without that.
        let teaches = active.own_by_key().is_some_and(ByKey::teaches);
        let mut jobs = Vec::new();
        if teaches && self.ways.pairs && !over_account(&own) {
            let is_own = |origin: &str| own.iter().any(|way| same_address(way.saved(), origin));
            for found in &learning.told {
                let waits = found.asks() && !self.ways.unencrypted.allowed;
                if !waits && !learning.has(&found.origin) && !is_own(&found.origin) {
                    jobs.push((found.origin.clone(), Job::Learn(found.clone())));
                }
            }
        }
        // Then one has to make room first.
        let is_full = !jobs.is_empty() && learning.ways.len() >= MOST_FOUND;
        if is_full {
            jobs.clear();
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
        if teaches {
            for one in { learning.ways.iter() }.filter(|one| one.own == active.saved()) {
                let since = learning.missing.get(&one.found.origin);
                if since
                    .is_some_and(|since| is_full || now.duration_since(*since) >= LONGEST_SILENCE)
                {
                    jobs.push((one.found.origin.clone(), Job::End(one.clone())));
                }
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
                let Some(by_key) = active.own_by_key().cloned() else {
                    return;
                };
                learns = Some((active.saved().to_owned(), by_key.pairing()));
                let yes = self.ways.yes.clone();
                let keep = self.kept.as_ref().map(Keeper::keep_learned);
                let before = self.ways.learning.refused.get(&saved).cloned().flatten();
                tokio::spawn(async move {
                    let learned = match by_key.learns(&keys, &found, &yes).await {
                        Ok(learned) => learned,
                        Err(why) => return Tended::Unlearned(why),
                    };
                    let one = learned.clone();
                    let kept = match keep {
                        Some(keep) => tokio::task::spawn_blocking(move || keep(&one)).await,
                        None => Ok(Ok(true)),
                    };
                    // What nobody has any more is not to stay in the machine's list.
                    if matches!(kept, Ok(Ok(true))) {
                        end(&keys, before).await;
                        Tended::Learned(Box::new(learned))
                    } else {
                        end(&keys, learned.session).await;
                        Tended::Unlearned(Unlearned::Later)
                    }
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
            Job::End(learned) => tokio::spawn(async move {
                match end(&keys, learned.session).await {
                    true => Tended::Ended,
                    false => Tended::Failed,
                }
            }),
        };
        self.ways.learning.under_way = Some(Tending {
            saved,
            learns,
            task,
        });
    }

    /// Whether that changes what an attempt does.
    pub(super) fn take_tended(&mut self, saved: String, tended: Tended) -> bool {
        let mut changed = false;
        match tended {
            Tended::Learned(learned) => {
                self.ways.learning.refused.remove(&saved);
                self.ways.learning.ways.push(*learned);
                changed = self.lay_out(self.own_ways());
                if matches!(self.state, State::Connected { .. }) {
                    self.look(false);
                }
            }
            Tended::Unlearned(Unlearned::Later) | Tended::Failed => self.ways.learning.wait(&saved),
            // It would say the same for each.
            Tended::Unlearned(Unlearned::NotLet) => {
                let learning = &mut self.ways.learning;
                for one in learning.told.clone() {
                    learning.wait(&one.origin);
                }
            }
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
                    self.ways.learning.wait(&own);
                    self.note_refused(own);
                }
                changed = self.gate.routes().len() != routes;
            }
            Tended::Ended => {
                let lost = self.lose(&saved);
                self.forget_on_disk(lost);
                changed = self.lay_out(self.own_ways());
            }
        }
        self.tend();
        changed
    }

    /// The session for this address is not used any more, if there is one.
    fn lose(&mut self, origin: &str) -> Vec<Learned> {
        let learning = &mut self.ways.learning;
        let (lost, ways) = { std::mem::take(&mut learning.ways).into_iter() }
            .partition::<Vec<_>, _>(|one| one.found.origin == origin);
        learning.ways = ways;
        learning.missing.remove(origin);
        lost
    }

    /// The machine does not take this device's sign-in at these. What it gave by itself is not used
    /// again in this run, and another one is asked for after a while. On the disk it stays until
    /// then: nothing is forgotten because of an answer. Gives those that the person paired.
    pub(super) fn lose_refused(&mut self, refused: Vec<String>) -> Vec<String> {
        let mut own = Vec::new();
        let before = self.ways.learning.ways.len();
        for one in refused {
            let Some(lost) = self.lose(&one).pop() else {
                own.push(one);
                continue;
            };
            self.ways.learning.wait(&one);
            self.ways.learning.refused.insert(one, lost.session);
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

/// Has the machine end a session of this device's. False when it is not known whether it did.
async fn end(keys: &Keys, session: Option<String>) -> bool {
    let Some(session_id) = session else {
        return true;
    };
    access::ask(keys, &Ask::RevokeClient { session_id })
        .await
        .is_ok()
}
