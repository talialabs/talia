//! When a machine over SSH is tried again after its connection ended or a try failed: the waits and
//! what cuts them short are upstream's (`connection/supervisor.ts`), by the same steps as the
//! client's own ([`talia_native_client::connection::step`]).
//!
//! A sign-in may ask the person something, which upstream's other connections never do. So a
//! failed try that asked anything is the last one until a button is pressed, and one that failed for no
//! known reason is followed by another only where the last connection asked nothing.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Weak};
use std::time::Duration;

use talia_native_client::Wake;
use talia_native_client::connection::{Effect, Event, State as Standing, WayOut, step};
use talia_native_client::failure::{Cause, Failure, OverSsh};
use talia_native_client::ssh::{self, Again, Link, SshError};
use talia_native_client::time::Millis;

use super::super::App;
use super::super::notices::Notice;
use super::{Behind, Purpose, State};

/// No wait is longer. One that is, is of a clock that was set back.
const LONGEST: Millis = 300_000;
/// A connection that is there for so long, with a server that is not reached over it, has had its
/// time: a press makes another one.
const FRESH: Millis = 10_000;

/// How long the server has to answer through a connection from before a sleep (upstream's
/// `SSH_TUNNEL_READY_PROBE_TIMEOUT_MS`), or from before the network changed, which upstream leaves to
/// `ssh`. Both are longer than the client waits for its own answer then.
const AFTER_SLEEP: Duration = Duration::from_secs(5);
const AFTER_NETWORK: Duration = Duration::from_secs(10);

/// A connection that is asked whether it still is one.
pub(super) struct Look {
    id: String,
    link: Weak<Link>,
    /// Whether nothing came back.
    silent: Receiver<bool>,
}

/// How it stands with the connection to one machine, for as long as one is wanted.
pub(super) struct Tries {
    state: Standing,
    /// When the next try comes, while one is waited for.
    at: Option<Millis>,
    /// Since when the connection is there.
    up: Option<Millis>,
    /// Why the last one ended or failed.
    why: Option<Failure>,
    /// The computer woke up, or somebody came back, while a try ran.
    woken: bool,
    /// The last wait was a short one because of that.
    eased: bool,
    /// The person was told of it since it was last there.
    told: bool,
}

/// What a server's screen is told of the connection under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Told {
    pub state: Standing,
    pub why: Option<Failure>,
    pub at: Option<Millis>,
}

impl Tries {
    pub(super) fn new() -> Self {
        Self {
            state: Standing::START,
            at: None,
            up: None,
            why: None,
            woken: false,
            eased: false,
            told: false,
        }
    }

    /// For a scene.
    pub(super) fn assumed(told: &Told) -> Self {
        Self {
            state: told.state.clone(),
            at: told.at,
            why: told.why.clone(),
            ..Self::new()
        }
    }

    fn follow(&mut self, event: Event, now: Millis, chance: f64) {
        self.at = match step(&mut self.state, event, chance) {
            Some(Effect::Wait(wait)) => Some(now + millis(wait)),
            Some(Effect::Connect) | None => None,
        };
        if let Standing::Waiting { reason, .. } | Standing::Blocked { reason, .. } = &self.state {
            self.why = Some(reason.clone());
        }
    }

    pub(super) fn opened(&mut self, now: Millis) {
        self.follow(Event::Opened, now, 0.0);
        *self = Self {
            state: self.state.clone(),
            up: Some(now),
            ..Self::new()
        };
    }

    /// The connection ended. How long it was there.
    fn ended(&mut self, now: Millis, chance: f64) -> Duration {
        let held = now - self.up.take().unwrap_or(now);
        let held = Duration::from_millis(u64::try_from(held).unwrap_or(0));
        let reason = Failure::over_ssh("The SSH connection ended.", OverSsh::Ended);
        let held_for = Some(held);
        self.follow(
            Event::Failed {
                reason,
                held: held_for,
            },
            now,
            chance,
        );
        held
    }

    fn failed(&mut self, reason: Failure, now: Millis, chance: f64) {
        let is_later = matches!(self.state, Standing::Connecting { failures } if failures > 0);
        // Once, so that somebody who comes and goes does not take the waits away.
        self.eased = std::mem::take(&mut self.woken) && !self.eased && is_later;
        let event = if self.eased {
            Event::FailedAfterWake { reason }
        } else {
            Event::Failed { reason, held: None }
        };
        self.follow(event, now, chance);
    }

    fn gives_up(&mut self, reason: Failure, now: Millis) {
        self.woken = false;
        let way_out = WayOut::None;
        self.follow(Event::Refused { reason, way_out }, now, 0.0);
    }

    fn is_waiting(&self) -> bool {
        matches!(self.state, Standing::Waiting { .. })
    }

    fn is_due(&self, now: Millis) -> bool {
        self.is_waiting() && { self.at }.is_some_and(|at| at <= now || at - now > LONGEST)
    }
}

fn millis(wait: Duration) -> Millis {
    Millis::try_from(wait.as_millis()).unwrap_or(LONGEST)
}

impl State {
    /// When the next try comes by itself. None while none does.
    #[doc(hidden)]
    #[must_use]
    pub fn next_try(&self, environment_id: &str) -> Option<Millis> {
        self.tries.get(environment_id)?.at
    }

    /// Whether a connection is being asked if it still is one.
    #[doc(hidden)]
    #[must_use]
    pub fn is_looking(&self) -> bool {
        !self.looks.is_empty()
    }

    /// Whether a machine that is not connected is tried again by itself. None where it was not
    /// tried yet or is tried now.
    pub(crate) fn tries_again(&self, environment_id: &str) -> Option<bool> {
        match self.tries.get(environment_id)?.state {
            Standing::Waiting { .. } => Some(true),
            Standing::Blocked { .. } => Some(false),
            Standing::Connecting { .. } | Standing::Connected { .. } => None,
        }
    }
}

impl App {
    /// The system says that there is no network.
    pub(super) fn is_offline(&self) -> bool {
        self.network.is_some_and(|network| !network.online)
    }

    pub(super) fn ssh_notes(&self, environment_id: &str, what: &str) {
        let written = ssh::note(&self.store, self.time(), environment_id, what);
        // The connection does not wait for its log.
        let _ = written;
    }

    /// Its connection ended by itself: it is made again, at once the first time.
    pub(super) fn ssh_ended(&mut self, environment_id: &str) {
        let (now, chance) = (self.time(), (self.ssh.chance.0)());
        let tries = { self.ssh.tries.entry(environment_id.to_owned()) }.or_insert_with(Tries::new);
        let held = tries.ended(now, chance).as_secs();
        self.ssh_notes(environment_id, &format!("ended after {held} s"));
    }

    /// A try for a saved machine failed. `asked`: it had a question for the person.
    pub(super) fn ssh_try_failed(&mut self, id: &str, error: &SshError, asked: bool) {
        let (now, chance) = (self.time(), (self.ssh.chance.0)());
        let again = !asked
            && match error.again() {
                Again::Yes => true,
                Again::Unasked => self.ssh.unasked.contains(id),
                Again::No => false,
            };
        let kind = match error.again() {
            // Another one would ask again, whatever it was that failed.
            Again::Yes | Again::Unasked if asked => OverSsh::Asks,
            _ => error.kind(),
        };
        let why = Failure::over_ssh(error.to_string(), kind);
        let tries = { self.ssh.tries.entry(id.to_owned()) }.or_insert_with(Tries::new);
        if again {
            tries.failed(why.clone(), now, chance);
        } else {
            tries.gives_up(why.clone(), now);
        }
        let next = tries.at.map(|at| (at - now) / 1_000);
        // One for each time that it went, and not for each try.
        let tells = *error != SshError::Cancelled && !std::mem::replace(&mut tries.told, true);
        self.ssh.trouble.insert(id.to_owned(), error.to_string());
        if self.is_ssh_behind(id) {
            self.ssh.behind.insert(id.to_owned(), Behind::Tried);
        }

        let kind = why.stop.cause.map_or("unknown", Cause::wire);
        let reason = ssh::known_reason(&error.to_string());
        let reason = reason.map(|reason| format!(" ({reason})"));
        let then = match next {
            Some(next) => format!("next try in {next} s"),
            None => "not tried again by itself".to_owned(),
        };
        let line = format!("failed: {kind}{}, {then}", reason.unwrap_or_default());
        self.ssh_notes(id, &line);

        if tells {
            let name = self.ssh.name(id).unwrap_or_else(|| "SSH".to_owned());
            let title = format!("{name} is not connected");
            let then = if again {
                "It is tried again by itself."
            } else {
                "It is not tried again by itself."
            };
            match self.main_mut() {
                Some(main) => {
                    main.notify(Notice::error(title).text(format!("{error}\n{then}")));
                }
                None => self.say(format!("{title}: {error}")),
            }
        }
    }

    /// Begins the tries whose time has come. When to look again.
    pub(super) fn ssh_begins_due(&mut self) -> Option<Millis> {
        // The network says when it is back.
        if self.is_offline() {
            return None;
        }
        let now = self.time();
        for (id, tries) in &mut self.ssh.tries {
            if tries.is_due(now) {
                tries.follow(Event::Due, now, 0.0);
                self.ssh.due.push_back(id.clone());
            }
        }
        { self.ssh.tries.values() }
            .filter(|tries| tries.is_waiting())
            .filter_map(|tries| tries.at)
            .min()
    }

    /// Without a network nothing is begun that nobody asked for. True when this one waits for it.
    pub(super) fn ssh_waits_for_network(&mut self, id: &str) -> bool {
        if !self.is_offline() || self.ssh.wanted.contains(id) {
            return false;
        }
        let now = self.time();
        let tries = { self.ssh.tries.entry(id.to_owned()) }.or_insert_with(Tries::new);
        let failures = match tries.state {
            Standing::Connecting { failures } => failures,
            _ => 0,
        };
        let words = "This device has no network.";
        let reason = Failure::over_ssh(words, OverSsh::NoNetwork);
        tries.state = Standing::Waiting { failures, reason };
        // Due with the first look after the network is back.
        tries.at = Some(now);
        self.ssh_notes(id, "waits for a network");
        true
    }

    /// The network or the computer is back, or the person: what waits is tried at once, and the waits
    /// begin anew. What was given up stays so.
    pub(in crate::app) fn ssh_woke(&mut self, wake: Wake) {
        if self.is_offline() {
            // The banner says so.
            if let Some(waker) = &self.waker {
                waker();
            }
            return;
        }
        self.ssh_looks(wake);
        let now = self.time();
        let mut begins = Vec::new();
        for (id, tries) in &mut self.ssh.tries {
            match tries.state {
                Standing::Waiting { .. } => {
                    tries.follow(Event::RetryNow, now, 0.0);
                    begins.push(id.clone());
                }
                Standing::Connecting { .. } => {
                    let is_stale = |attempt: &super::Attempt| {
                        attempt.purpose == Purpose::Again(id.clone()) && !attempt.is_on_its_way()
                    };
                    let before = self.ssh.attempts.len();
                    // One that has yet to get there began on the network of before.
                    if matches!(wake, Wake::Slept | Wake::Network) {
                        self.ssh.attempts.retain(|attempt| !is_stale(attempt));
                    }
                    if self.ssh.attempts.len() < before {
                        begins.push(id.clone());
                    } else {
                        tries.woken = true;
                    }
                }
                Standing::Connected { .. } | Standing::Blocked { .. } => {}
            }
        }
        if begins.is_empty() {
            return;
        }
        for id in &begins {
            self.ssh_notes(id, "the network, the computer or the person is back");
        }
        self.ssh.due.extend(begins);
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    /// A computer that slept or has another network may hold connections that are dead, which `ssh`
    /// itself notices only after 45 seconds: the servers are asked through them. Not where a new
    /// connection could ask the person something: there `ssh` decides.
    fn ssh_looks(&mut self, wake: Wake) {
        let patience = match wake {
            Wake::Seen => return,
            Wake::Slept => AFTER_SLEEP,
            Wake::Network => AFTER_NETWORK,
        };
        let patience = self.ssh.silence.unwrap_or(patience);
        for (id, held) in &self.ssh.held {
            let Some(link) = &held.link else {
                continue;
            };
            if !self.ssh.unasked.contains(id) {
                continue;
            }
            let (tell, silent) = channel();
            let (origin, waker) = (held.door.origin(), self.waker.clone());
            std::thread::spawn(move || {
                let told = tell.send(ssh::is_silent(&origin, patience));
                if let (Ok(()), Some(waker)) = (told, waker) {
                    waker();
                }
            });
            // The one of before asked on the network of before.
            self.ssh.looks.retain(|look| look.id != *id);
            self.ssh.looks.push(Look {
                id: id.clone(),
                link: Arc::downgrade(link),
                silent,
            });
        }
    }

    /// The machines whose connection is dead though its `ssh` runs. Not one over which the client hears
    /// its server: that line is only slow.
    pub(super) fn ssh_silent(&mut self) -> Vec<String> {
        let mut silent = Vec::new();
        self.ssh.looks.retain(|look| match look.silent.try_recv() {
            Ok(is_silent) => {
                if is_silent {
                    silent.push((look.id.clone(), look.link.clone()));
                }
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        // Without a network all are silent, and the next one asks again.
        if self.is_offline() {
            return Vec::new();
        }
        silent.retain(|(id, link)| {
            let held = self.ssh.held.get(id).and_then(|held| held.link.as_ref());
            let is_same = held.is_some_and(|held| std::ptr::eq(Arc::as_ptr(held), link.as_ptr()));
            is_same && !self.ssh_is_used(id)
        });
        for (id, _) in &silent {
            self.ssh_notes(id, "let go: nothing comes through it");
        }
        silent.into_iter().map(|(id, _)| id).collect()
    }

    /// Whether the machine's client is connected, or an update there needs the connection.
    fn ssh_is_used(&self, environment_id: &str) -> bool {
        self.screen_of(environment_id).is_none_or(|main| {
            matches!(main.view.connection, Standing::Connected { .. }) || main.server_updating()
        })
    }

    /// "Connect", "Retry now" and "Reconnect": a new try at once, with the waits from the beginning.
    /// One that has a question or is signed in already goes on, as nothing would be gained.
    pub fn ssh_connect_asked(&mut self, environment_id: &str) {
        if self.is_switched_off(environment_id) {
            return self.say_it_is_off(environment_id);
        }
        if self.ssh.linked(environment_id) && !self.ssh_lets_go_of_dead(environment_id) {
            return;
        }
        let id = environment_id.to_owned();
        self.ssh.behind.remove(environment_id);
        self.ssh.trouble.remove(environment_id);
        self.ssh.tries.insert(id.clone(), Tries::new());
        self.ssh_notes(environment_id, "asked for by the person");
        let again = Purpose::Again(id.clone());
        self.ssh
            .attempts
            .retain(|attempt| attempt.purpose != again || attempt.is_on_its_way());
        let mut under_way = self.ssh.attempts.iter_mut();
        if let Some(attempt) = under_way.find(|attempt| attempt.purpose == again) {
            attempt.wanted = true;
            return;
        }
        self.ssh.wanted.insert(id.clone());
        self.ssh.due.retain(|due| *due != id);
        self.ssh.due.push_front(id);
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    /// A connection whose `ssh` still runs, but over which the server was not reached for a while: a
    /// network that went without a word, or a server that ended. False when it is good, or new, or
    /// is needed by an update.
    fn ssh_lets_go_of_dead(&mut self, environment_id: &str) -> bool {
        let up = { self.ssh.tries.get(environment_id) }.and_then(|tries| tries.up);
        let is_new = up.is_none_or(|up| (0..FRESH).contains(&(self.time() - up)));
        if is_new || self.ssh_is_used(environment_id) {
            return false;
        }
        if let Some(held) = self.ssh.held.get_mut(environment_id) {
            held.link = None;
        }
        self.ssh_notes(environment_id, "let go: its server is not reached");
        true
    }

    /// The same buttons on a machine that may have other ways, too. SSH behind one of them has its time
    /// before it asks anybody for a password.
    pub(in crate::app) fn ssh_retry(&mut self, environment_id: &str) {
        let waits = matches!(
            self.ssh.behind.get(environment_id),
            Some(Behind::Good | Behind::Away(_))
        );
        let is_there = self
            .screen_of(environment_id)
            .is_some_and(|main| matches!(main.view.connection, Standing::Connected { .. }));
        if self.place_of_ssh(environment_id).is_some() && !waits && !is_there {
            self.ssh_connect_asked(environment_id);
        }
    }

    /// Tells the screens of the machines that have no other way how it is with SSH: what their client
    /// sees is only the door on this computer. True when one says something else now.
    pub(super) fn ssh_tells(&mut self) -> bool {
        let is_offline = self.is_offline();
        let mut changed = false;
        let ids: Vec<String> = self.ssh.held.keys().cloned().collect();
        for id in ids {
            let is_only = { self.machines.ways.get(&id) }.is_none_or(|ways| ways.len() < 2);
            let tries = self.ssh.tries.get(&id);
            let told = tries
                .filter(|_| is_only && !self.ssh.linked(&id))
                .map(|tries| {
                    let mut told = Told {
                        state: tries.state.clone(),
                        why: tries.why.clone(),
                        at: tries.at,
                    };
                    if let Standing::Waiting { reason, .. } = &mut told.state
                        && is_offline
                    {
                        *reason =
                            Failure::over_ssh("This device has no network.", OverSsh::NoNetwork);
                        told.at = None;
                    }
                    told
                });
            if let Some(main) = self.screen_of_mut(&id) {
                changed |= main.told_of_ssh(told);
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn away() -> Failure {
        Failure::over_ssh("no route", OverSsh::Away)
    }

    /// Upstream's `retryDelayMs`: doubled from a second on, half of it by chance, five minutes at most.
    #[test]
    fn the_waits_are_upstreams() {
        let mut tries = Tries::new();
        tries.opened(0);
        tries.ended(60_000, 1.0);
        assert_eq!(tries.at, Some(60_250));
        let mut now = 60_250;
        let mut waits = Vec::new();
        for _ in 0..10 {
            assert!(tries.is_due(now));
            tries.follow(Event::Due, now, 0.0);
            assert_eq!(tries.at, None);
            tries.failed(away(), now, 1.0);
            let at = tries.at.unwrap();
            waits.push((at - now) / 1_000);
            assert!(!tries.is_due(at - 1));
            now = at;
        }
        assert_eq!(waits, [4, 8, 16, 32, 64, 128, 256, 300, 300, 300]);
        tries.follow(Event::Due, now, 0.0);
        tries.failed(away(), now, 0.0);
        assert_eq!(tries.at, Some(now + 150_000));
        // Set back by an hour, the clock does not hold it up for that long.
        assert!(tries.is_due(now - 3_600_000));
    }

    #[test]
    fn a_wake_during_a_try_shortens_one_wait_and_not_the_next() {
        let mut tries = Tries::new();
        for _ in 0..5 {
            tries.failed(away(), 0, 1.0);
            tries.follow(Event::Due, 0, 0.0);
        }
        tries.woken = true;
        tries.failed(away(), 0, 1.0);
        assert_eq!(tries.at, Some(2_000));
        tries.follow(Event::Due, 0, 0.0);
        tries.woken = true;
        tries.failed(away(), 0, 1.0);
        assert_eq!(tries.at, Some(128_000));
    }

    #[test]
    fn a_connection_that_never_holds_is_tried_less_and_less() {
        let mut tries = Tries::new();
        tries.opened(0);
        for expected in [250, 4_000, 8_000, 16_000] {
            tries.ended(1_000, 1.0);
            assert_eq!(tries.at, Some(1_000 + expected));
            tries.follow(Event::Due, 1_000, 0.0);
            tries.opened(0);
        }
        // This one held.
        tries.ended(30_000, 1.0);
        assert_eq!(tries.at, Some(30_250));
    }
}
