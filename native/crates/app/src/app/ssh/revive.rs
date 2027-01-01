//! A server that went while the connection to its machine is there. The machine is asked over that
//! connection, without a new sign-in, what became of it (`remote.sh revive`): one that crashed and that
//! this app had started is started again there, one that ended in order stays so, and the person
//! is told. T3 Code starts it in both cases, at each try of its client.
//!
//! The waits are those of [`super::again`], so a server that crashes at each start is started less and
//! less often. A machine whose server was stopped goes on being asked as seldom: somebody may start it
//! there, at another port.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use talia_native_client::connection::{State as Standing, WayOut};
use talia_native_client::failure::{Failure, OverSsh};
use talia_native_client::offline::headline;
use talia_native_client::ssh::{Revived, Saved, SshError};
use talia_native_client::time::Millis;

use super::super::App;
use super::super::notices::Notice;
use super::again::{Told, Tries};

/// How long a server is away before its machine is asked: one that restarts is back by then.
const AWAY: Millis = 5_000;
/// How long one that was started has for its client.
const COMES: Millis = 10_000;
/// One that was reached for so long is well.
const WELL: Millis = 30_000;
/// After an answer by which nothing is started: a service that starts its server again, or another
/// app, has this long until the machine is asked once more.
const PASSES: Millis = 10_000;
/// A press that has to wait counts for so long: from the press, or from the last question that was
/// begun for it, during which it does not run out.
const KEPT: Millis = 300_000;

type Answer = Result<Revived, SshError>;

/// What a press finds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Asked {
    #[default]
    NotKnown,
    /// The answer is on its way, or is asked for once more. `news`: the person was not told so yet.
    Waits {
        news: bool,
    },
    NothingRuns,
}

/// A press on "Retry now" that waits until the machine has said whether anything runs.
#[derive(Clone, Copy)]
struct Press {
    at: Millis,
    /// There was no network then, and the person was told so.
    is_offline: bool,
    /// How many keys had written into a field by then (`State::keys`).
    keys: u64,
}

/// How the machine answered.
#[derive(Clone, Copy)]
enum Heard {
    Words,
    Silence,
}

/// What a press that was kept comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comes {
    ToAStart,
    ToNothing(InVain),
}

/// Why nothing came of a press that was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InVain {
    TooLate,
    NoAnswer,
}

/// What became of the machine while it was asked.
#[derive(Default)]
struct Fate {
    /// It is not held any more: nothing is started for it.
    let_go: AtomicBool,
    /// The person removed it: what was started for it meanwhile is stopped again.
    removed: AtomicBool,
}

pub(super) struct Revival {
    waits: Tries,
    asks: Option<Receiver<Answer>>,
    pressed: Option<Press>,
    fate: Arc<Fate>,
    why: Option<Failure>,
    /// It is not started by itself.
    rests: bool,
    /// The last answer was that nothing is to be started, for a reason that may be over soon.
    doubted: bool,
    /// The person was told.
    told: bool,
}

impl Revival {
    fn new(now: Millis) -> Self {
        Self {
            waits: Tries::from(now + AWAY),
            asks: None,
            pressed: None,
            fate: Arc::default(),
            why: None,
            rests: false,
            doubted: false,
            told: false,
        }
    }

    pub(super) fn is_let_go(&self) {
        self.fate.let_go.store(true, Ordering::SeqCst);
    }

    pub(super) fn is_removed(&self) {
        self.fate.removed.store(true, Ordering::SeqCst);
    }

    /// A press on "Retry now". One that comes while the machine is asked counts once it has answered:
    /// it may be starting the server at that moment, and another connection would only wait for the
    /// same. The question has an end of its own (`Options::patience`), and with a line that is dead
    /// `ssh` ends. Without a network nothing is asked, so it does not count for ever ([`KEPT`]).
    pub(super) fn is_pressed(&mut self, now: Millis, is_offline: bool) -> Asked {
        if self.asks.is_some() || (self.doubted && !self.rests) {
            let press = Press {
                at: now,
                is_offline,
                keys: 0,
            };
            let before = self.pressed.replace(press);
            let news = before.is_none_or(|before| before.is_offline != is_offline);
            Asked::Waits { news }
        } else if self.rests {
            Asked::NothingRuns
        } else {
            Asked::NotKnown
        }
    }

    /// For the press that has just come.
    pub(super) fn notes_keys(&mut self, keys: u64) {
        if let Some(press) = &mut self.pressed {
            press.keys = keys;
        }
    }

    pub(super) fn waits_for_a_press(&self) -> bool {
        self.pressed.is_some()
    }

    /// When the press that waits counts no longer. None while the machine is asked.
    fn press_ends(&self) -> Option<Millis> {
        let press = self.pressed.filter(|_| self.asks.is_none())?;
        Some(press.at + KEPT)
    }

    /// What comes of the press that waits, if that is known by now. `answer`: the machine has just
    /// answered, over SSH or not at all. Nothing while it is asked: that question has an end of its own.
    fn press_comes_to(&mut self, now: Millis, answer: Option<Heard>) -> Option<Comes> {
        // One from the future is of a clock that was set back.
        let is_late = !(0..KEPT).contains(&(now - self.pressed?.at));
        let late = is_late.then_some(Comes::ToNothing(InVain::TooLate));
        if self.asks.is_some() {
            return None;
        }
        // Kept while the machine is to be asked once more.
        let comes = match answer {
            Some(_) if self.rests => late.or(Some(Comes::ToAStart)),
            Some(Heard::Silence) => Some(Comes::ToNothing(InVain::NoAnswer)),
            Some(Heard::Words) if !self.doubted => None,
            Some(Heard::Words) | None => Some(late?),
        };
        self.pressed = None;
        comes
    }

    /// For the server's screen. None where there is no more to say than its client does.
    pub(super) fn told(&self) -> Option<Told> {
        let why = self.why.as_ref()?;
        if !self.rests {
            return Some(self.waits.told(why));
        }
        Some(Told {
            state: Standing::Blocked {
                reason: why.clone(),
                way_out: WayOut::None,
            },
            why: Some(why.clone()),
            at: None,
        })
    }

    fn heard(&mut self) -> Option<Answer> {
        let answer = match self.asks.as_ref()?.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(SshError::Away(
                "The other machine was not asked.".to_owned(),
            )),
        };
        self.asks = None;
        Some(answer)
    }

    /// Takes the answer in. The port to go to, and whether that is a new server.
    fn takes(&mut self, answer: Answer, now: Millis, chance: f64) -> Option<(u16, bool)> {
        self.rests = false;
        // Another app or a service may be starting its server, and one that ends is not gone at once.
        let may_pass = matches!(
            answer,
            Ok(Revived::Stopped | Revived::NotOwn | Revived::Unsure)
        );
        let is_first = !std::mem::replace(&mut self.doubted, may_pass);
        if may_pass && is_first {
            self.why = None;
            let reason = Failure::over_ssh("The server is not reached.", OverSsh::Gone);
            self.waits.failed(reason, now, chance);
            let at = self.waits.at().unwrap_or(now);
            self.waits.again_at(at.max(now + PASSES));
            return None;
        }
        let why = match answer {
            Ok(Revived::Started { port, before }) => {
                let words =
                    format!("It ended without being stopped, and was started again.\n{before}");
                let why = Failure::over_ssh(words.trim_end(), OverSsh::Crashed);
                // Counted as a failure until it was well for a while.
                self.waits.failed(why.clone(), now, chance);
                self.why = Some(why);
                let at = self.waits.at().unwrap_or(now);
                self.waits.again_at(at.max(now + COMES));
                return Some((port, true));
            }
            Ok(Revived::Runs(port)) => {
                // Its client says why it does not get in.
                self.why = None;
                let reason = Failure::over_ssh("The server is not reached.", OverSsh::Gone);
                self.waits.failed(reason, now, chance);
                return Some((port, false));
            }
            Ok(Revived::Stopped) => {
                self.rests = true;
                let words = "It did not crash: it was stopped, or ended by itself. So it is not started again without a press.";
                Failure::over_ssh(words, OverSsh::Stopped)
            }
            Ok(Revived::NotOwn) => {
                self.rests = true;
                let words =
                    "It crashed. This app had not started it, so it does not start it by itself.";
                Failure::over_ssh(words, OverSsh::Gone)
            }
            Ok(Revived::Unsure) => {
                self.rests = true;
                let words = "It cannot be told whether it crashed or was stopped, so it is not started by itself.";
                Failure::over_ssh(words, OverSsh::Gone)
            }
            Err(SshError::Failed(words)) => Failure::over_ssh(words, OverSsh::Crashed),
            Err(error @ (SshError::Updating(_) | SshError::NoProgram(_))) => {
                Failure::over_ssh(error.to_string(), error.kind())
            }
            // The connection: that has its own words when it ends.
            Err(error) => {
                self.why = None;
                self.waits.failed(
                    Failure::over_ssh(error.to_string(), error.kind()),
                    now,
                    chance,
                );
                return None;
            }
        };
        self.waits.failed(why.clone(), now, chance);
        self.why = Some(why);
        None
    }
}

impl super::State {
    /// Why the server of a machine that is connected is gone, and whether that is tried again by
    /// itself.
    pub(crate) fn server_gone(&self, environment_id: &str) -> Option<(&str, bool)> {
        let one = self.revivals.get(environment_id)?;
        Some((one.why.as_ref()?.words.as_str(), !one.rests))
    }

    /// When the machine is asked next what became of its server.
    #[doc(hidden)]
    #[must_use]
    pub fn next_revival(&self, environment_id: &str) -> Option<Millis> {
        let one = self.revivals.get(environment_id)?;
        one.waits.at().filter(|_| one.asks.is_none())
    }
}

impl App {
    /// Asks the machines that are connected and whose server is not reached, and hears them. When to
    /// look again, and whether there is something new to draw.
    pub(super) fn ssh_revives(&mut self) -> (Option<Millis>, bool) {
        let (now, is_offline) = (self.time(), self.is_offline());
        let linked: Vec<String> = { self.ssh.held.keys() }
            .filter(|id| self.ssh.linked(id))
            .cloned()
            .collect();
        self.ssh.revivals.retain(|id, _| linked.contains(id));
        let (mut due, mut changed, mut pressed) = (None::<Millis>, false, Vec::new());
        let mut in_vain = Vec::new();
        for id in linked {
            let Some(main) = self.screen_of(&id) else {
                continue;
            };
            let is_connected = matches!(main.view.connection, Standing::Connected { .. });
            // One that turns the app away runs.
            let is_refused = matches!(main.view.connection, Standing::Blocked { .. });
            let is_updating = main.server_updating() || self.ssh.replaced.contains_key(&id);
            let known = self.ssh.revivals.remove(&id);
            if is_connected && known.is_none() {
                continue;
            }
            let mut one = known.unwrap_or_else(|| Revival::new(now));
            let mut heard = None;
            if let Some(answer) = one.heard() {
                changed = true;
                heard = Some(match answer {
                    Err(SshError::Away(_)) => Heard::Silence,
                    _ => Heard::Words,
                });
                self.ssh_hears_of_server(&id, &mut one, answer);
            }
            let keys = one.pressed.map_or(0, |press| press.keys);
            match one.press_comes_to(now, heard).filter(|_| !is_connected) {
                Some(Comes::ToAStart) => pressed.push((id.clone(), keys)),
                Some(Comes::ToNothing(why)) => {
                    changed = true;
                    in_vain.push((id.clone(), why));
                }
                None => {}
            }
            if is_connected {
                if one.waits.up().is_none() {
                    one.waits.opened(now);
                }
                (one.rests, one.doubted, one.pressed) = (false, false, None);
                let is_well = one.waits.up().is_some_and(|up| now - up >= WELL);
                if !is_well || one.asks.is_some() {
                    self.ssh.revivals.insert(id, one);
                }
                continue;
            }
            if one.waits.up().is_some() {
                one.waits.ended(now, (self.ssh.chance.0)());
                let at = one.waits.at().map_or(now + AWAY, |at| at.max(now + AWAY));
                one.waits.again_at(at);
            }
            // A line that may be dead gives no answer, and without a network none does.
            let is_doubted = self.ssh.looks.iter().any(|look| look.is_of(&id));
            let may_ask = !is_offline
                && !is_doubted
                && !is_refused
                && !is_updating
                && !self.is_switched_off(&id);
            if may_ask && one.asks.is_none() {
                if one.waits.is_due(now) {
                    one.waits.goes_on(now);
                    one.asks = self.ssh_asks_of_server(&id, &one.fate);
                    if one.asks.is_none() {
                        one.waits.again_at(now + COMES);
                    } else if let Some(press) = &mut one.pressed {
                        press.at = now;
                    }
                    changed = true;
                }
                due = due.into_iter().chain(one.waits.at()).min();
            }
            due = due.into_iter().chain(one.press_ends()).min();
            self.ssh.revivals.insert(id, one);
        }
        for (id, why) in in_vain {
            self.ssh_pressed_in_vain(&id, why);
        }
        for (id, keys) in pressed {
            self.ssh_connect_asked(&id);
            // What was typed since the press counts, not only from now on.
            if let Some(since) = self.ssh.pressed.get_mut(&id) {
                *since = keys;
            }
        }
        (due, changed)
    }

    fn ssh_asks_of_server(&self, id: &str, fate: &Arc<Fate>) -> Option<Receiver<Answer>> {
        let link = Arc::clone(self.ssh.held.get(id)?.link.as_ref()?);
        let launcher = Saved::launcher(&self.store).ok()?;
        let (fate, waker) = (Arc::clone(fate), self.waker.clone());
        let (tell, asks) = channel();
        std::thread::spawn(move || {
            if fate.let_go.load(Ordering::SeqCst) {
                return;
            }
            let answer = link.revive(&launcher);
            let is_new = matches!(answer, Ok(Revived::Started { .. }));
            if is_new && fate.removed.load(Ordering::SeqCst) {
                // Nobody is left to be told.
                let _ = link.stop_server(&launcher);
                return;
            }
            let _ = tell.send(answer);
            if let Some(waker) = waker {
                waker();
            }
        });
        Some(asks)
    }

    /// A press that begins nothing new.
    pub(super) fn ssh_says_it_waits(&mut self, id: &str) {
        let Some(main) = self.screen_of(id) else {
            return;
        };
        let name = &main.environment;
        let (title, words) = match self.is_offline() {
            true => (
                format!("talia on {name} is not started yet"),
                "This device has no network, so its machine cannot be asked now. If the network is \
                 back within five minutes, the server is started then where that is needed.",
            ),
            false => (
                format!("Looking after talia on {name}"),
                "Its machine is asked over SSH what became of the server, and starts it where \
                 that is needed. This can take a minute.",
            ),
        };
        if let Some(main) = self.main_mut() {
            main.notify(Notice::info(title).text(words));
        }
    }

    /// Nothing came of a press, and it does not count any more.
    fn ssh_pressed_in_vain(&mut self, id: &str, why: InVain) {
        let what = match why {
            InVain::TooLate => "a press came to nothing: too long ago",
            InVain::NoAnswer => "a press came to nothing: no answer over SSH",
        };
        self.ssh_notes(id, what);
        let is_offline = self.is_offline();
        let Some(main) = self.screen_of(id) else {
            return;
        };
        let title = format!("talia on {} was not started", main.environment);
        let words = match why {
            InVain::TooLate if is_offline => "This device has no network.",
            InVain::TooLate => "Its machine did not say in five minutes what became of the server.",
            InVain::NoAnswer => "Its machine did not answer over SSH.",
        };
        let notice =
            Notice::error(title).text(format!("{words}\nPress the button once more to try again."));
        if let Some(main) = self.main_mut() {
            main.notify(notice);
        }
    }

    fn ssh_hears_of_server(&mut self, id: &str, one: &mut Revival, answer: Answer) {
        let what = match &answer {
            Ok(Revived::Runs(_)) => "its server runs, and is not reached",
            Ok(Revived::Started { .. }) => "its server had crashed: started again",
            Ok(Revived::Stopped) => "its server ended in order: left so",
            Ok(Revived::NotOwn) => "its server crashed, and is not of this app: left so",
            Ok(Revived::Unsure) => "its server is gone, not known why: left so",
            Err(SshError::Updating(_)) => "its server is being updated",
            Err(SshError::Failed(_)) => "its server had crashed, and did not start",
            Err(_) => "its machine did not say what became of its server",
        };
        self.ssh_notes(id, what);
        let (now, chance) = (self.time(), (self.ssh.chance.0)());
        let is_failure = matches!(answer, Err(SshError::Failed(_)));
        if let Some((port, is_new)) = one.takes(answer, now, chance) {
            let is_elsewhere = { self.ssh.held.get(id) }.is_some_and(|held| {
                let moved = held.door.leads_to() != Some(port);
                if let Some(link) = held.link.as_ref().filter(|_| moved) {
                    link.lead(&held.door, port);
                }
                moved
            });
            if is_new || is_elsewhere {
                self.connect_now(id);
            }
            return;
        }
        if !(one.rests || is_failure) || one.told {
            return;
        }
        let Some(why) = &one.why else {
            return;
        };
        let Some(main) = self.screen_of(id) else {
            return;
        };
        one.told = true;
        let title = headline(&main.environment, why);
        let then = match one.rests {
            true => "Press Reconnect to start it.",
            false => "It is tried again by itself.",
        };
        let notice = Notice::error(title).text(format!("{}\n{then}", why.words));
        if let Some(main) = self.main_mut() {
            main.notify(notice);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crashed() -> Answer {
        Err(SshError::Failed("It did not start.".to_owned()))
    }

    fn started() -> Answer {
        let before = "panicked".to_owned();
        Ok(Revived::Started { port: 1, before })
    }

    #[test]
    fn a_server_that_never_starts_is_started_less_and_less() {
        let mut one = Revival::new(0);
        let mut now = one.waits.at().unwrap();
        assert_eq!(now, AWAY);
        let mut waits = Vec::new();
        for _ in 0..10 {
            assert!(one.waits.is_due(now));
            one.waits.goes_on(now);
            assert_eq!(one.takes(crashed(), now, 1.0), None);
            let at = one.waits.at().unwrap();
            waits.push((at - now) / 1_000);
            now = at;
        }
        assert_eq!(waits, [2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
        let told = one.told().unwrap();
        assert!(matches!(told.state, Standing::Waiting { .. }));
        assert_eq!(told.why.unwrap().words, "It did not start.");
    }

    /// It is reached for a moment each time.
    #[test]
    fn nor_is_one_that_crashes_soon_after_each_start_started_for_ever_at_once() {
        let mut one = Revival::new(0);
        let mut now = AWAY;
        let mut waits = Vec::new();
        for _ in 0..9 {
            one.waits.goes_on(now);
            assert_eq!(one.takes(started(), now, 1.0), Some((1, true)));
            assert!(one.waits.at().unwrap() >= now + COMES);
            one.waits.opened(now);
            now += 1_000;
            one.waits.ended(now, 1.0);
            let at = one.waits.at().unwrap();
            waits.push(at - now);
            now = at;
        }
        assert!(waits.is_sorted(), "{waits:?}");
        assert_eq!(waits.last(), Some(&300_000));
        let why = one.told().unwrap().why.unwrap();
        assert!(why.words.contains("panicked"), "{}", why.words);
    }

    /// Its client never gets in before it crashes again.
    #[test]
    fn nor_is_one_that_is_never_reached() {
        let mut one = Revival::new(0);
        let mut now = AWAY;
        for _ in 0..9 {
            one.waits.goes_on(now);
            one.takes(started(), now, 1.0);
            now = one.waits.at().unwrap();
        }
        one.waits.goes_on(now);
        one.takes(started(), now, 1.0);
        assert_eq!(one.waits.at(), Some(now + 300_000));
    }

    /// Another app starts it at the same time.
    #[test]
    fn a_server_of_another_app_has_a_moment_before_it_is_called_gone() {
        let mut one = Revival::new(0);
        one.waits.goes_on(AWAY);
        assert_eq!(one.takes(Ok(Revived::NotOwn), AWAY, 1.0), None);
        assert!(one.told().is_none());
        assert_eq!(one.waits.at(), Some(AWAY + PASSES));
        // A press is kept until then.
        assert_eq!(one.is_pressed(AWAY, false), Asked::Waits { news: true });
        assert_eq!(one.is_pressed(AWAY, false), Asked::Waits { news: false });
        let now = one.waits.at().unwrap();
        one.waits.goes_on(now);
        assert_eq!(one.takes(Ok(Revived::Runs(2)), now, 1.0), Some((2, false)));
        assert!(one.told().is_none());
    }

    #[test]
    fn a_press_counts_for_a_few_minutes_and_what_is_said_of_it_is_so() {
        let mut one = Revival::new(0);
        one.takes(Ok(Revived::Stopped), 0, 1.0);
        assert_eq!(one.is_pressed(0, false), Asked::Waits { news: true });
        // The network went meanwhile: nothing is asked any more.
        assert_eq!(one.is_pressed(1_000, true), Asked::Waits { news: true });
        assert_eq!(one.is_pressed(2_000, true), Asked::Waits { news: false });
        // It counts from the last one.
        assert_eq!(one.press_ends(), Some(2_000 + KEPT));
        let too_late = Some(Comes::ToNothing(InVain::TooLate));
        assert_eq!(one.press_comes_to(2_000 + KEPT - 1, None), None);
        assert_eq!(one.press_comes_to(2_000 + KEPT, None), too_late);
        assert_eq!(
            one.press_comes_to(2_000 + KEPT, None),
            None,
            "it is said once"
        );
        assert_eq!(one.press_ends(), None);
    }

    /// The computer slept while the machine was asked.
    #[test]
    fn an_answer_that_comes_after_a_sleep_is_read_before_the_press_is_over() {
        let late = AWAY + 10 * KEPT;
        for (answers, comes) in [
            (vec![started()], None),
            (vec![Ok(Revived::Runs(1))], None),
            // Nothing is started for a press of hours ago.
            (
                vec![Ok(Revived::Stopped), Ok(Revived::Stopped)],
                Some(Comes::ToNothing(InVain::TooLate)),
            ),
        ] {
            let mut one = Revival::new(0);
            let (_tell, asks) = channel();
            one.asks = Some(asks);
            assert_eq!(one.is_pressed(AWAY, false), Asked::Waits { news: true });
            assert_eq!(one.press_comes_to(late, None), None);
            assert_eq!(one.press_ends(), None);
            one.asks = None;
            for answer in answers {
                one.takes(answer, late, 1.0);
            }
            assert_eq!(one.press_comes_to(late, Some(Heard::Words)), comes);
            assert!(one.pressed.is_none());
        }
    }

    #[test]
    fn what_was_stopped_rests_and_a_press_starts_it() {
        for answer in [Revived::Stopped, Revived::NotOwn, Revived::Unsure] {
            let mut one = Revival::new(0);
            assert_eq!(one.is_pressed(AWAY, false), Asked::NotKnown);
            one.takes(Ok(answer.clone()), AWAY, 1.0);
            assert_eq!(one.takes(Ok(answer), AWAY, 1.0), None);
            let told = one.told().unwrap();
            assert!(matches!(told.state, Standing::Blocked { .. }));
            assert_eq!(one.is_pressed(AWAY, false), Asked::NothingRuns);
        }
    }
}
