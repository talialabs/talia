//! When a machine over SSH is tried again after its connection ended or a try failed: the waits and
//! what cuts them short are upstream's (`connection/supervisor.ts`), by the same steps as the
//! client's own ([`talia_native_client::connection::step`]).
//!
//! A sign-in may ask the person something, which upstream's other connections never do. So a
//! failed try that asked anything is the last one until a button is pressed, and one that failed for no
//! known reason is followed by another only where the last connection asked nothing.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Weak};
use std::time::Duration;

use talia_native_client::connection::{Effect, Event, State as Standing, WayOut, step};
use talia_native_client::failure::{Cause, Failure, OverSsh};
use talia_native_client::ssh::{self, Again, Link, SshError};
use talia_native_client::time::Millis;
use talia_native_client::{Signs, Wake};

use super::super::notices::Notice;
use super::super::{App, Main};
use super::revive::{Asked, Revival};
use super::{Behind, Purpose, State};

/// No wait is longer. One that is, is of a clock that was set back.
const LONGEST: Millis = 300_000;
/// A connection over which the server is not reached for so long has had its time: a press makes
/// another one.
const LOST: Millis = 10_000;
/// A look at the window begins no try so soon after the last one: a server that refuses the sign-in
/// may close the connection without saying so, and shuts out who comes too often.
const LOOKED: Millis = 30_000;
/// So long a try has from its own start before a change of the network puts another one in its place.
/// A slow sign-in, or one that waits for a key to be approved outside of the app, gets there; upstream
/// lets every one finish. One that hangs on the way of before would take the ten seconds of `ssh`, or
/// more where a program of the person's settings makes the connection.
const SETUP: Millis = 8_000;

/// How long the server has to answer through a connection from before a sleep (upstream's
/// `SSH_TUNNEL_READY_PROBE_TIMEOUT_MS`), or from before the network changed, which upstream leaves to
/// `ssh`. Both are longer than the client waits for its own answer then.
const AFTER_SLEEP: Duration = Duration::from_secs(5);
const AFTER_NETWORK: Duration = Duration::from_secs(10);

const BACK: &str = "the network, the computer or the person is back";

/// A connection that is asked whether it still is one.
pub(super) struct Look {
    id: String,
    link: Weak<Link>,
    /// Of the machine's client.
    signs: Signs,
    /// What came back: nothing, with the count of the signs at that time, or something.
    answer: Receiver<Option<u64>>,
    /// Nothing came back while the client was connected. That is kept until the client has another
    /// sign (the line is only slow) or falls silent as well (it is dead).
    silent: Option<u64>,
}

impl Look {
    pub(super) fn is_of(&self, environment_id: &str) -> bool {
        self.id == environment_id
    }
}

/// What follows from a connection's silence.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Lives,
    Dead,
    NotKnown,
}

impl Verdict {
    /// By the client that is there `now`. `silent`: the count of `asked`, the client of the question,
    /// when that had no answer.
    fn of(asked: &Signs, silent: Option<u64>, now: &Signs, is_connected: bool) -> Self {
        // One that was started since has yet to try the line, and its count says nothing of the other's.
        if asked != now || silent != Some(now.count()) {
            Self::Lives
        } else if is_connected {
            Self::NotKnown
        } else {
            Self::Dead
        }
    }
}

/// How it stands with the connection to one machine, for as long as one is wanted.
pub(super) struct Tries {
    state: Standing,
    /// When the next try comes, while one is waited for.
    at: Option<Millis>,
    /// When the last try began, or failed.
    tried: Option<Millis>,
    /// Since when the connection is there.
    up: Option<Millis>,
    /// Since when its server is not reached over the connection that is there.
    lost: Option<Millis>,
    /// Why the last one ended or failed.
    why: Option<Failure>,
    /// The computer woke up, or somebody came back, while a try ran.
    woken: bool,
    /// The last wait was a short one because of that.
    eased: bool,
    /// The network changed while the try runs: when another one takes its place, if it has not got
    /// there by then.
    anew: Option<Millis>,
    /// That has happened since one last ended by itself or got there: the next one has all the time it
    /// needs, so that one that takes longer gets there too, however often the network changes.
    replaced: bool,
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
            tried: None,
            up: None,
            lost: None,
            why: None,
            woken: false,
            eased: false,
            anew: None,
            replaced: false,
            told: false,
        }
    }

    /// The first try is at that time.
    pub(super) fn from(at: Millis) -> Self {
        let reason = Failure::over_ssh("The server is not reached.", OverSsh::Gone);
        Self {
            state: Standing::Waiting {
                failures: 0,
                reason,
            },
            at: Some(at),
            ..Self::new()
        }
    }

    /// Another try at that time, which is no failure.
    pub(super) fn again_at(&mut self, at: Millis) {
        let failures = match self.state {
            Standing::Connecting { failures }
            | Standing::Connected { failures }
            | Standing::Waiting { failures, .. } => failures,
            Standing::Blocked { .. } => 0,
        };
        *self = Self::from(at);
        if let Standing::Waiting { failures: now, .. } = &mut self.state {
            *now = failures;
        }
    }

    /// The time of the next try has come.
    pub(super) fn goes_on(&mut self, now: Millis) {
        self.follow(Event::Due, now, 0.0);
        self.tried = Some(now);
    }

    pub(super) fn up(&self) -> Option<Millis> {
        self.up
    }

    pub(super) fn at(&self) -> Option<Millis> {
        self.at
    }

    /// As it stands, with this for the reason.
    pub(super) fn told(&self, why: &Failure) -> Told {
        let mut state = self.state.clone();
        if let Standing::Waiting { reason, .. } = &mut state {
            *reason = why.clone();
        }
        Told {
            state,
            why: Some(why.clone()),
            at: self.at,
        }
    }

    /// From the beginning, for the same end of the connection.
    pub(super) fn after(before: Option<&Self>) -> Self {
        Self {
            why: before.and_then(|before| before.why.clone()),
            told: before.is_some_and(|before| before.told),
            replaced: before.is_some_and(|before| before.replaced),
            ..Self::new()
        }
    }

    pub(super) fn begins(&mut self, now: Millis) {
        self.tried = Some(now);
        self.anew = None;
    }

    /// For a scene. Without its time, and as if tried just now: nothing is to begin in one, also not
    /// because its window is seen.
    pub(super) fn assumed(told: &Told, now: Millis) -> Self {
        Self {
            tried: Some(now),
            state: told.state.clone(),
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
    pub(super) fn ended(&mut self, now: Millis, chance: f64) -> Duration {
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

    pub(super) fn failed(&mut self, reason: Failure, now: Millis, chance: f64) {
        self.tried = Some(now);
        (self.anew, self.replaced) = (None, false);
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
        (self.woken, self.anew, self.replaced) = (false, None, false);
        let way_out = WayOut::None;
        self.follow(Event::Refused { reason, way_out }, now, 0.0);
    }

    fn is_waiting(&self) -> bool {
        matches!(self.state, Standing::Waiting { .. })
    }

    pub(super) fn is_due(&self, now: Millis) -> bool {
        self.is_waiting() && { self.at }.is_some_and(|at| has_come(at, now))
    }

    /// The network changed while it is tried.
    fn network_changed(&mut self, is_pressed_for: bool) {
        // If it fails by itself, the next one begins soon.
        self.woken = true;
        if !self.replaced && !is_pressed_for {
            self.anew = self.tried.map(|at| at + SETUP);
        }
    }

    fn is_stale(&self, now: Millis) -> bool {
        matches!(self.state, Standing::Connecting { .. }) && { self.anew }
            .is_some_and(|at| has_come(at, now))
    }
}

fn has_come(at: Millis, now: Millis) -> bool {
    at <= now || at - now > LONGEST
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
        self.looks.iter().any(|look| look.silent.is_none())
    }

    /// Whether a connection gave no answer, and its client has yet to say whether it lives.
    #[doc(hidden)]
    #[must_use]
    pub fn is_doubted(&self, environment_id: &str) -> bool {
        { self.looks.iter() }.any(|look| look.id == environment_id && look.silent.is_some())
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
    pub(in crate::app) fn is_offline(&self) -> bool {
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
        let mut stale = Vec::new();
        for (id, tries) in &mut self.ssh.tries {
            if tries.is_stale(now) {
                tries.replaced = true;
                stale.push(id.clone());
            }
        }
        self.ssh_begins_anew(Vec::new(), stale);
        { self.ssh.tries.values() }
            .filter_map(|tries| match tries.state {
                Standing::Waiting { .. } => tries.at,
                Standing::Connecting { .. } => tries.anew,
                _ => None,
            })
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

    /// The network or the computer is back: what waits is tried at once, and the waits begin anew. When
    /// it is the person who is back it is tried, too, but the waits go on. What was given up stays so.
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
        let pressed_for: HashSet<String> = { self.ssh.attempts.iter() }
            .filter(|attempt| attempt.wanted)
            .filter_map(|attempt| match &attempt.purpose {
                Purpose::Again(id) => Some(id.clone()),
                _ => None,
            })
            .collect();
        let gives_way: HashSet<String> = { self.ssh.tries.keys() }
            .filter(|id| self.ssh_gives_way(id))
            .cloned()
            .collect();
        let (mut begins, mut stale, mut behind) = (Vec::new(), Vec::new(), Vec::new());
        for (id, tries) in &mut self.ssh.tries {
            let since = tries.tried.map(|at| now - at);
            let is_within = |time: Millis| since.is_some_and(|since| (0..time).contains(&since));
            match tries.state {
                // Somebody who comes and goes is no reason to think that the machine is back.
                Standing::Waiting { .. } if wake == Wake::Seen => {
                    if !is_within(LOOKED) && !gives_way.contains(id) {
                        tries.follow(Event::Due, now, 0.0);
                        begins.push(id.clone());
                    }
                }
                Standing::Waiting { .. } if gives_way.contains(id) => behind.push(id.clone()),
                Standing::Waiting { .. } => {
                    tries.follow(Event::RetryNow, now, 0.0);
                    begins.push(id.clone());
                }
                Standing::Connecting { .. } if wake == Wake::Seen => {}
                // Its time may be over: that is looked at below.
                Standing::Connecting { .. } if wake == Wake::Network => {
                    tries.network_changed(pressed_for.contains(id));
                }
                // A computer that slept: what began before that is dead.
                Standing::Connecting { .. } => stale.push(id.clone()),
                Standing::Connected { .. } | Standing::Blocked { .. } => {}
            }
        }
        for id in &begins {
            self.ssh_notes(id, BACK);
        }
        self.ssh.due.extend(begins);
        self.ssh_begins_anew(behind, stale);
        // The next frame asks when to look at those again ([`Self::ssh_begins_due`]).
        if let Some(waker) = &self.waker
            && self.ssh.tries.values().any(|tries| tries.anew.is_some())
        {
            waker();
        }
    }

    /// What may ask for a password gives the other ways to the machine their time first.
    fn ssh_gives_way(&self, id: &str) -> bool {
        self.is_ssh_behind(id) && !self.ssh.unasked.contains(id)
    }

    /// Another try in the place of each that is `stale`: it has yet to get there and began on the
    /// network of before, or before a sleep. Where somebody pressed for that one, the next is theirs
    /// too. Those that are `behind`, and of the others those that may ask for something, wait for the
    /// other ways.
    fn ssh_begins_anew(&mut self, mut behind: Vec<String>, stale: Vec<String>) {
        for id in stale {
            let again = Purpose::Again(id.clone());
            let mut dropped = None;
            self.ssh.attempts.retain(|attempt| {
                let is_stale = attempt.purpose == again && !attempt.is_on_its_way();
                if is_stale {
                    dropped = Some((attempt.wanted, attempt.since));
                }
                !is_stale
            });
            match dropped {
                None => {
                    if let Some(tries) = self.ssh.tries.get_mut(&id) {
                        (tries.woken, tries.anew) = (true, None);
                    }
                }
                Some((false, _)) if self.ssh_gives_way(&id) => behind.push(id),
                Some((wanted, since)) => {
                    let since = since.map(|since| (id.clone(), since));
                    self.ssh.pressed.extend(since);
                    if wanted {
                        self.ssh.wanted.insert(id.clone());
                    }
                    let tries = Tries::after(self.ssh.tries.get(&id));
                    self.ssh.tries.insert(id.clone(), tries);
                    self.ssh_notes(&id, BACK);
                    self.ssh.due.push_back(id);
                }
            }
        }
        if let Some(waker) = &self.waker
            && !(self.ssh.due.is_empty() && behind.is_empty())
        {
            waker();
        }
        for id in behind {
            self.ssh_notes(
                &id,
                "something is back: the other ways have their time first",
            );
            let tries = Tries::after(self.ssh.tries.get(&id));
            self.ssh.tries.insert(id.clone(), tries);
            self.ssh.behind.insert(id, Behind::Good);
        }
    }

    /// A machine that is reached another way needs none of the tries that nobody pressed for, nor an
    /// answer to what one of them asks. One that is signed in goes on, and one whose answer is being
    /// typed: the rest of a password would go somewhere else.
    pub(super) fn ssh_drops_unneeded(&mut self) {
        let is_idle = |attempt: &&super::Attempt| {
            let is_typed = { attempt.asked.as_ref() }.is_some_and(|it| !it.answer.text.is_empty());
            !attempt.wanted && !is_typed && !attempt.signed_in.load(Ordering::Relaxed)
        };
        let tried =
            { self.ssh.attempts.iter() }
                .filter(is_idle)
                .filter_map(|attempt| match &attempt.purpose {
                    Purpose::Again(id) => Some(id),
                    _ => None,
                });
        let due = { self.ssh.due.iter() }.filter(|id| !self.ssh.wanted.contains(*id));
        let unneeded: Vec<String> = tried
            .chain(due)
            .filter(|id| self.is_ssh_behind(id) && self.is_carried_without_ssh(id))
            .cloned()
            .collect();
        for id in unneeded {
            let again = Purpose::Again(id.clone());
            self.ssh.attempts.retain(|attempt| attempt.purpose != again);
            self.ssh.due.retain(|due| *due != id);
            self.ssh.tries.remove(&id);
            self.ssh_notes(&id, "given up: the machine is reached another way");
            self.ssh.behind.insert(id, Behind::Good);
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
            let (tell, answer) = channel();
            let (origin, waker) = (held.door.origin(), self.waker.clone());
            let signs = { self.screen_of(id) }.map_or_else(Signs::default, Main::signs);
            let counted = signs.clone();
            std::thread::spawn(move || {
                let is_silent = ssh::is_silent(&origin, patience);
                let told = tell.send(is_silent.then(|| counted.count()));
                if let (Ok(()), Some(waker)) = (told, waker) {
                    waker();
                }
            });
            // The one of before asked on the network of before, also when its answer is kept.
            self.ssh.looks.retain(|look| look.id != *id);
            self.ssh.looks.push(Look {
                id: id.clone(),
                link: Arc::downgrade(link),
                signs,
                answer,
                silent: None,
            });
        }
    }

    /// The machines whose connection is dead though its `ssh` runs. Not one over which the client hears
    /// its server: that line is only slow.
    pub(super) fn ssh_silent(&mut self) -> Vec<String> {
        let mut dead = Vec::new();
        for mut look in std::mem::take(&mut self.ssh.looks) {
            let is_new = look.silent.is_none();
            if is_new {
                match look.answer.try_recv() {
                    Ok(Some(signs)) => look.silent = Some(signs),
                    Ok(None) | Err(TryRecvError::Disconnected) => continue,
                    Err(TryRecvError::Empty) => {
                        self.ssh.looks.push(look);
                        continue;
                    }
                }
            }
            match self.ssh_verdict(&look) {
                Verdict::Lives => {}
                Verdict::Dead => {
                    self.ssh_notes(&look.id, "let go: nothing comes through it");
                    dead.push(look.id);
                }
                Verdict::NotKnown => {
                    if is_new {
                        self.ssh_notes(&look.id, "no answer in time: its client decides");
                    }
                    self.ssh.looks.push(look);
                }
            }
        }
        dead
    }

    /// What the silence of a connection means by now. In doubt it lives: `ssh` itself notices the end.
    fn ssh_verdict(&self, look: &Look) -> Verdict {
        let held = self.ssh.held.get(&look.id);
        let link = held.and_then(|held| held.link.as_ref());
        let is_same = link.is_some_and(|link| std::ptr::eq(Arc::as_ptr(link), look.link.as_ptr()));
        // Without a network all are silent, and the next one asks again.
        if !is_same || self.is_offline() {
            return Verdict::Lives;
        }
        let Some(main) = self.screen_of(&look.id) else {
            return Verdict::Lives;
        };
        // What its client hears over another way says nothing of this one.
        if main.server_updating() || self.is_carried_without_ssh(&look.id) {
            return Verdict::Lives;
        }
        let is_connected = matches!(main.view.connection, Standing::Connected { .. });
        Verdict::of(&look.signs, look.silent, &main.signs(), is_connected)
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
            (attempt.wanted, attempt.since) = (true, Some(self.ssh.keys));
            return;
        }
        self.ssh_is_pressed_for(environment_id);
        self.ssh.wanted.insert(id.clone());
        self.ssh.due.retain(|due| *due != id);
        self.ssh.due.push_front(id);
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    /// A connection whose `ssh` still runs, but over which the server was not reached for a while: a
    /// network that went without a word, or a server that ended. False when that is not long ago (the
    /// client alone tries again then), or an update needs it.
    fn ssh_lets_go_of_dead(&mut self, environment_id: &str) -> bool {
        let lost = { self.ssh.tries.get(environment_id) }.and_then(|tries| tries.lost);
        let now = self.time();
        let is_new = lost.is_none_or(|lost| (0..LOST).contains(&(now - lost)));
        // Its machine is being asked, or has said that nothing runs there.
        let is_offline = self.is_offline();
        let known = self.ssh.revivals.get_mut(environment_id);
        let keys = self.ssh.keys;
        let asked = known.map(|one| {
            let asked = one.is_pressed(now, is_offline);
            one.notes_keys(keys);
            asked
        });
        let waits = match asked.unwrap_or_default() {
            Asked::Waits { news } => {
                if news {
                    self.ssh_says_it_waits(environment_id);
                }
                true
            }
            Asked::NothingRuns => false,
            Asked::NotKnown => is_new,
        };
        if waits || self.ssh_is_used(environment_id) {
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
        let (is_offline, now) = (self.is_offline(), self.time());
        let mut changed = false;
        let ids: Vec<String> = self.ssh.held.keys().cloned().collect();
        for id in ids {
            let is_lost = self.ssh.linked(&id) && !self.ssh_is_used(&id);
            if let Some(tries) = self.ssh.tries.get_mut(&id) {
                tries.lost = is_lost.then(|| tries.lost.unwrap_or(now));
            }
            let is_only = { self.machines.ways.get(&id) }.is_none_or(|ways| ways.len() < 2);
            let tries = self.ssh.tries.get(&id);
            let is_linked = self.ssh.linked(&id);
            let of_server = { self.ssh.revivals.get(&id) }
                .filter(|_| is_only && is_lost && !is_offline)
                .and_then(Revival::told);
            let told = tries
                .filter(|_| is_only && !is_linked)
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
                })
                .or(of_server);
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

    #[test]
    fn a_client_that_was_started_since_does_not_end_the_connection() {
        let (asked, new) = (Signs::default(), Signs::default());
        for is_connected in [false, true] {
            // Neither has heard anything: their counts are the same.
            let verdict = Verdict::of(&asked, Some(0), &new, is_connected);
            assert_eq!(verdict, Verdict::Lives);
        }
        let same = asked.clone();
        assert_eq!(Verdict::of(&asked, Some(0), &same, false), Verdict::Dead);
        assert_eq!(Verdict::of(&asked, Some(0), &same, true), Verdict::NotKnown);
        // It has heard something since.
        assert_eq!(Verdict::of(&asked, Some(1), &same, false), Verdict::Lives);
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
