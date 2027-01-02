//! The servers this app knows: which there are, adding one, switching, removing
//! one. A server that was opened keeps its connection and what was written there, so that going back
//! to it is at once and loses nothing.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::app::notices::Notice;
use crate::app::outside::ByHand;
use crate::app::settings::Page;
use crate::ssh_view;
use rune::{Latest, Tx};
use talia_native_client::client::{Action, Event};
use talia_native_client::connect::Heard;
use talia_native_client::machines_map::{Focus, node_id};
use talia_native_client::offline::sweep_later as sweep_copies;
use talia_native_client::pull_talk::Draft;
use talia_native_client::ssh::over_ssh;
use talia_native_client::time::Millis;
use talia_native_client::unsent::Shelf;
use talia_native_client::{Locked, Machine, Opened, Session, Store};

use super::server_ways::Ways;
use super::unwritten::{Change, Gone, Taken, Unnamed, same_place, save_in};
use super::{App, Main, Pairing, Phase, Screen, Server, pull_sharing};

/// An answer that comes sooner is the second press of a double click, which has not read the
/// question.
const READING: Millis = 500;

/// The server and the thread that are shown.
pub(crate) type Place = (Option<String>, Option<String>);

#[derive(Default)]
pub struct State {
    /// Every paired server, without its token. Read from the store when it changes.
    pub known: Vec<Machine>,
    /// The ways to each of them, read with them.
    pub(super) ways: Ways,
    /// Of the settings page "Environments".
    pub map: super::machines_map::State,
    /// The menu of its rows, and what is unfolded in them.
    pub(crate) row: super::machine_menu::State,
    /// The environment whose removal waits to be confirmed.
    pub removing: Option<String>,
    /// What that removal would lose of what was written and not sent, as the question says it.
    pub removing_loses: Option<String>,
    /// The environment of the screen that is shown, unless that is the pairing screen.
    pub current: Option<String>,
    /// The other servers that were opened since the start.
    parked: Vec<(String, Box<Main>)>,
    /// Counts what was chosen to be shown: an answer that comes after a later choice changes
    /// nothing on the screen.
    pub(super) turn: u64,
    /// The sign-ins that were not saved, one for each way to a server: their codes are used up, so
    /// they are held to be saved again.
    unkept: Vec<Unkept>,
    /// How often each server was paired since the start: what was asked of the store for an
    /// earlier pairing leaves a later one alone.
    paired: HashMap<String, u64>,
    /// The server that was shown when "Add environment" was pressed in the settings: once one is
    /// paired the settings are there again.
    pub(super) return_to: Option<String>,
    /// What went wrong while the pairing screen is shown.
    pub(crate) said: Option<String>,
    /// The pairing requests under way, by number. Each one's answer is taken, whether or not the
    /// page that sent it is still there.
    asking: Vec<Request>,
    /// How many were sent since the start.
    asks: u64,
    /// The servers removed since the start, each with how many requests had been sent by then: the
    /// answer to one of those does not bring it back.
    removed: HashMap<String, u64>,
    /// The servers that are switched off, read with the known ones. [`App::is_switched_off`] is
    /// what is asked.
    pub(crate) off: HashSet<String>,
    /// Those that were switched off since the start, each with the number of the pairing requests
    /// by then: the answer to one of those does not switch it on.
    pub(super) off_since: HashMap<String, u64>,
    /// Those whose switch was pressed, until the store has heard that they are off.
    pub(super) going_off: HashSet<String>,
    /// Those that a person paired or added again, until the store has heard that they are on. Each
    /// has a number of its own time, by which the answer of the store knows which one it is about.
    pub(super) on_again: HashMap<String, u64>,
    /// The question before one is switched off.
    pub switching_off: Option<super::switched_off::Asked>,
    /// That not all of the file with the paired servers could be read. The pairing screen says it,
    /// and then the first server's screen.
    pub(crate) damaged: Option<&'static str>,
    /// Why the token of a way to a server was not given when it was last asked for, by the server
    /// and the address of the way.
    pub(super) locked: HashMap<(String, String), Locked>,
    /// What is done with the ways to them.
    pub(super) routes: super::ways_list::State,
    /// The way to a server that is given up for the one that is being taken now.
    pub(super) replaces: Option<(String, String)>,
    /// What was asked of the store to change in the file and is not answered yet, in that order.
    pub(super) unwritten: VecDeque<Change>,
    /// What a server said as it was put aside, until another is shown.
    pub(super) unsaid: Option<String>,
    /// The name of a server that was just paired and lets this device in for an hour only.
    for_an_hour: Option<String>,
    /// The server and the thread last looked at for whether another server's filter hides them.
    pub(super) revealed: Option<(String, String)>,
    /// The server and the thread that is open, and whether the list is still to scroll to its row.
    pub(super) opened_row: Option<(String, String, bool)>,
}

struct Request {
    number: u64,
    answer: Latest<Result<Session, String>>,
    /// Of "Add route": what is paired becomes one more way to its server.
    adds_route: bool,
}

/// A pairing request that is answered.
pub(super) struct Answered {
    pub(super) number: u64,
    pub(super) answer: Result<Session, String>,
    pub(super) adds_route: bool,
}

/// Why the app lets go of a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Goes {
    /// The person removed it, with what was written for it.
    Removed,
    /// The Talia Connect sign-in is over. What was written for it is there when it comes back.
    SignedOut,
    /// It is not in the Talia Connect account any more. What was written for it stays as well.
    Unlisted,
    /// It is switched off, and stays saved with all that is kept for it.
    Off,
}

impl Goes {
    pub(super) fn words(self) -> &'static str {
        match self {
            Self::Removed => "Its server was removed.",
            Self::SignedOut => "The Talia Connect sign-in is over.",
            Self::Unlisted => "It was taken out of your Talia Connect account.",
            Self::Off => "Its server was switched off.",
        }
    }
}

/// What came of a session that was taken to the store.
struct Written {
    saved: std::io::Result<Option<Unnamed>>,
    /// Switching the server on, where it is saved.
    on: std::io::Result<()>,
    /// Naming the one that is shown as the current one again, where it is saved.
    shown: std::io::Result<()>,
}

/// Saves a session, and `shown` is the current one again.
fn write(
    store: &Store,
    session: &Session,
    gone: &Gone,
    turns_on: bool,
    shown: Option<&str>,
    taken: &Taken,
) -> Written {
    let saved = save_in(store, session, gone);
    taken.note(saved.is_ok());
    let on = match saved.is_ok() && turns_on {
        true => switch_on(store, &session.environment_id),
        false => Ok(()),
    };
    let shown = match shown.filter(|_| saved.is_ok()) {
        Some(shown) => store.choose(shown).map(drop),
        None => Ok(()),
    };
    Written { saved, on, shown }
}

/// Switches a server on that was just paired. One that is not switched off needs nothing.
pub(super) fn switch_on(store: &Store, id: &str) -> std::io::Result<()> {
    match store.switch_off(id, false) {
        Err(error) if store.switched_off().contains(id) => Err(error),
        _ => Ok(()),
    }
}

pub(super) struct Unkept {
    session: Session,
    /// The ways that it takes the place of.
    gone: Gone,
    /// Why it was not saved.
    why: String,
    /// "Save again" was pressed while a newer one for the same way, or for one whose place it takes,
    /// was on its way into the store.
    again: bool,
    /// The server on whose screen that was said, and the message's number there.
    told: Option<(String, u64)>,
}

impl State {
    pub(super) fn next_number(&mut self) -> u64 {
        self.asks += 1;
        self.asks
    }

    /// Whether a server was removed after the pairing request with this number was sent.
    pub(super) fn was_removed_since(&self, environment_id: &str, number: u64) -> bool {
        let sent = self.removed.get(environment_id);
        sent.is_some_and(|&sent| number <= sent)
    }

    /// Keeps a pairing request until its answer comes, and gives its number.
    pub(super) fn ask(&mut self, answer: Latest<Result<Session, String>>, adds_route: bool) -> u64 {
        let number = self.next_number();
        self.asking.push(Request {
            number,
            answer,
            adds_route,
        });
        number
    }

    /// A pairing request that is answered, which is then forgotten.
    pub(super) fn answered_pairing(&mut self) -> Option<Answered> {
        let mut asking = self.asking.iter_mut().enumerate();
        let (at, answer) =
            asking.find_map(|(at, one)| one.answer.take().map(|answer| (at, answer)))?;
        let Request {
            number, adds_route, ..
        } = self.asking.remove(at);
        Some(Answered {
            number,
            answer,
            adds_route,
        })
    }

    /// How many pairing requests are not answered yet, for a test.
    #[doc(hidden)]
    #[must_use]
    pub fn asking(&self) -> usize {
        self.asking.len()
    }

    /// What the pairing screen was told went wrong.
    #[must_use]
    pub fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    /// A scene's other server, which was never connected. It takes the place of an earlier one.
    pub(crate) fn hold_screen(&mut self, environment_id: &str, mut main: Box<Main>) {
        main.aside = true;
        self.parked.retain(|(id, _)| id != environment_id);
        self.parked.push((environment_id.to_owned(), main));
    }

    /// The addresses of the ways to a scene's server.
    pub(crate) fn has_ways(&mut self, environment_id: &str, ways: Vec<String>) {
        self.ways.insert(environment_id.to_owned(), ways);
    }

    /// A server waits to be saved again.
    #[must_use]
    pub fn unsaved(&self) -> bool {
        self.held().next().is_some()
    }

    /// The sessions that are held to be saved again, each with the ways that it takes the place of.
    /// One whose server or way is being removed goes with it, and is there again if that fails.
    pub(super) fn held(&self) -> impl DoubleEndedIterator<Item = (&Session, &Gone)> {
        self.still_held().map(|held| (&held.session, &held.gone))
    }

    fn still_held(&self) -> impl DoubleEndedIterator<Item = &Unkept> {
        self.unkept.iter().filter(|held| {
            let (session, mut waits) = (&held.session, self.unwritten.iter());
            !waits.any(|change| change.removes(&session.environment_id, &session.origin))
        })
    }

    /// Whether a session is on its way into the store.
    pub(super) fn is_saving(&self) -> bool {
        self.unwritten.iter().any(|change| change.saves().is_some())
    }

    /// What the pairing screen says of the servers that wait to be saved again: those with the same
    /// reason together, and each reason once.
    #[must_use]
    pub(crate) fn unsaved_words(&self) -> Option<String> {
        let mut reasons: Vec<(&str, Vec<&str>)> = Vec::new();
        let mut servers: Vec<&str> = Vec::new();
        for held in self.still_held() {
            let (label, why) = (held.session.label.as_str(), held.why.as_str());
            if !servers.contains(&label) {
                servers.push(label);
            }
            match reasons.iter_mut().find(|(one, _)| *one == why) {
                Some((_, names)) if names.contains(&label) => {}
                Some((_, names)) => names.push(label),
                None => reasons.push((why, vec![label])),
            }
        }
        let said = reasons.iter().map(|(why, names)| {
            let mut names: Vec<String> = names.iter().map(|name| format!("“{name}”")).collect();
            let last = names.pop().unwrap_or_default();
            if names.is_empty() {
                format!("{last} was not saved: {why}. ")
            } else {
                format!("{} and {last} were not saved: {why}. ", names.join(", "))
            }
        });
        let said: String = said.collect();
        let them = if servers.len() > 1 { "them" } else { "it" };
        (!said.is_empty())
            .then(|| format!("{said}Save {them} again, or you will have to pair {them} again."))
    }

    /// The words of "Save again", and whether it was pressed and everything waits for the store.
    #[must_use]
    pub(crate) fn save_again_words(&self) -> (&'static str, bool) {
        let saving = self.unsaved() && self.still_held().all(|held| held.again);
        (if saving { "Saving…" } else { "Save again" }, saving)
    }

    /// Whether a way over SSH to this server is held or on its way to the store, other than `but`:
    /// how to get there stays noted for it.
    pub(super) fn awaits_ssh(&self, id: &str, but: Option<&str>) -> bool {
        let held = self.still_held().map(|held| &held.session);
        let held = held.filter(|session| session.environment_id == id);
        let waits = { self.unwritten.iter() }.filter_map(|change| change.writes(id));
        { held.map(|session| session.origin.as_str()) }
            .chain(waits.map(|(way, _)| way))
            .any(|way| over_ssh(way) && Some(way) != but)
    }

    /// The press of "Save again" does not count any more for what is held for this way.
    pub(super) fn forget_save_again(&mut self, id: &str, way: &str) {
        for held in &mut self.unkept {
            held.again &= held.session.environment_id != id || held.session.origin != way;
        }
    }

    /// The first that [`App::save_asked_again`] is to save: its server and way.
    fn next_to_save(&self) -> Option<(String, String)> {
        let found = self.still_held().find(|held| {
            let id = held.session.environment_id.as_str();
            let mut ways = held.gone.iter().chain([&held.session.origin]);
            held.again && !ways.any(|way| self.newer_at(id, way).next().is_some())
        });
        found.map(|held| {
            let session = &held.session;
            (session.environment_id.clone(), session.origin.clone())
        })
    }

    /// What may give this way a newer token at this moment.
    fn newer_at<'a>(&'a self, id: &'a str, way: &'a str) -> impl Iterator<Item = &'a Taken> {
        let waits = self.unwritten.iter();
        waits.filter_map(move |change| change.newer_at(id, way))
    }

    /// The ways whose place the one at `own` takes, without those that may be getting a newer token
    /// by what was asked after it, behind the first `before` of what waits: whoever named them meant
    /// what was there then.
    pub(super) fn without_newer(&self, id: &str, own: &str, gone: &Gone, before: usize) -> Gone {
        let newer = |way: &str| {
            let mut later = self.unwritten.iter().skip(before);
            later.any(|change| change.newer_at(id, way).is_some())
        };
        let stays = gone.iter().filter(|way| *way == own || !newer(way));
        stays.cloned().collect()
    }

    /// A way to this server was paired and is not in the store.
    pub(super) fn waits_to_be_saved(&self, environment_id: &str) -> bool {
        { self.unkept.iter() }.any(|held| held.session.environment_id == environment_id)
    }

    /// Its new pairing is not in the store, or may not be yet.
    pub(super) fn is_being_saved(&self, environment_id: &str) -> bool {
        self.waits_to_be_saved(environment_id) || { self.unwritten.iter() }
            .any(|change| change.saves() == Some(environment_id))
    }

    /// The way to this server that the one being taken now takes the place of, where that was asked.
    pub(super) fn replaced(&self, environment_id: &str) -> Option<&str> {
        let (of, way) = self.replaces.as_ref()?;
        (of == environment_id).then_some(way)
    }

    pub(super) fn times_paired(&self, environment_id: &str) -> u64 {
        self.paired.get(environment_id).copied().unwrap_or(0)
    }

    /// The servers that are not shown.
    pub(super) fn every_parked(&mut self) -> impl Iterator<Item = &mut Main> {
        self.parked.iter_mut().map(|(_, main)| &mut **main)
    }

    /// The screens of the servers that are not shown.
    pub(super) fn parked_screens(&self) -> impl Iterator<Item = &Main> {
        self.parked.iter().map(|(_, main)| &**main)
    }

    /// The servers that are not shown, each with its environment.
    pub(super) fn parked_mut(&mut self) -> impl Iterator<Item = (&str, &mut Main)> {
        self.parked
            .iter_mut()
            .map(|(id, main)| (id.as_str(), &mut **main))
    }

    /// The same, to look at only.
    pub fn every_parked_by_id(&self) -> impl Iterator<Item = (&str, &Main)> {
        self.parked.iter().map(|(id, main)| (id.as_str(), &**main))
    }

    /// The screen of a server that is not shown, for what the list says of it.
    #[must_use]
    pub fn parked(&self, environment_id: &str) -> Option<&Main> {
        let mut parked = self.parked.iter();
        let found = parked.find(|(id, _)| id == environment_id);
        found.map(|(_, main)| &**main)
    }

    /// The screen of a server that is not shown, to do something there.
    pub(super) fn parked_main(&mut self, environment_id: &str) -> Option<&mut Main> {
        let mut parked = self.parked.iter_mut();
        let found = parked.find(|(id, _)| id == environment_id);
        found.map(|(_, main)| &mut **main)
    }

    /// The snoozes of the servers that are not shown that are over by now. True when there was one.
    pub(super) fn wake_parked(&mut self, now: Millis) -> bool {
        let mut woke = false;
        for (_, main) in &mut self.parked {
            woke |= main.wake_due(now);
        }
        woke
    }

    /// The place of a server that is not shown among them.
    pub(super) fn parked_at(&self, environment_id: &str) -> Option<usize> {
        let mut parked = self.parked.iter();
        parked.position(|(id, _)| id == environment_id)
    }

    /// The one at that place.
    pub(super) fn at(&self, at: usize) -> Option<(&str, &Main)> {
        let (id, main) = self.parked.get(at)?;
        Some((id, main))
    }

    pub(super) fn keep_unsaid(&mut self, said: Option<String>) {
        self.unsaid = said.or_else(|| self.unsaid.take());
    }

    /// The shown server and one that is not change places. False when there is no such one.
    pub(super) fn swap(&mut self, id: &str, main: &mut Box<Main>) -> bool {
        let at = self.parked_at(id);
        let Some((at, current)) = at.zip(self.current.as_mut()) else {
            return false;
        };
        std::mem::swap(current, &mut self.parked[at].0);
        std::mem::swap(main, &mut self.parked[at].1);
        true
    }

    /// Takes the screen of a server that is not shown: it was removed, or has another session now.
    pub(super) fn take(&mut self, environment_id: &str) -> Option<Box<Main>> {
        let at = self
            .parked
            .iter()
            .position(|(id, _)| id == environment_id)?;
        Some(self.parked.remove(at).1)
    }
}

impl App {
    pub(super) fn read_machines(&mut self) {
        let read = self.store.machines_by_way();
        self.has_read_machines(read);
    }

    /// Reads them again where what is not there any more has to be known for sure. False, and
    /// nothing is changed, when that cannot be said.
    pub(super) fn read_all_machines(&mut self) -> bool {
        let read = self.store.all_machines_by_way();
        let whole = read.is_some();
        if let Some(read) = read {
            self.has_read_machines(read);
        }
        whole
    }

    fn has_read_machines(&mut self, (mut known, ways): (Vec<Machine>, Ways)) {
        // It is listed also while the store does not have it.
        for Unkept { session, .. } in &self.machines.unkept {
            if !{ known.iter() }.any(|one| one.environment_id == session.environment_id) {
                known.push(Machine {
                    environment_id: session.environment_id.clone(),
                    label: session.label.clone(),
                    origin: session.origin.clone(),
                    current: false,
                });
            }
        }
        self.machines.known = known;
        self.machines.ways = ways;
        // The store hears of one that was just paired by hand, which is on, with its session.
        self.machines.off = { self.store.switched_off().into_iter() }
            .filter(|id| !self.machines.on_again.contains_key(id))
            .collect();
        for (id, _) in self.switched_off() {
            // Else only its connection reads how it is reached.
            if self.place_of_ssh(&id).is_some() && self.ssh.target(&id).is_none() {
                self.ssh_know(&id);
            }
        }
        self.machines.keep_wished_order();
        // A machine that is reached at other addresses is not trusted any more.
        self.tell_sharing();
        self.connect.dropped = self.store.dropped();
    }

    /// Connects every saved server that has no screen yet: its list is followed while another one
    /// is shown, and it is there at once when it is chosen. `refused`: the Keychain has just said no.
    pub(super) fn connect_others(&mut self, refused: Option<Locked>) {
        self.read_machines();
        let rest = { self.machines.known.iter().rev() }
            .map(|one| one.environment_id.clone())
            .collect();
        self.connect_next(rest, refused);
    }

    /// One after another, the last first. A Keychain that says no to one is not asked for the rest,
    /// which are connected where that needs no word of its.
    pub(super) fn connect_next(&mut self, mut rest: Vec<String>, refused: Option<Locked>) {
        let id = loop {
            let Some(id) = rest.pop() else {
                return;
            };
            if !self.has_screen(&id) && !self.is_switched_off(&id) {
                break id;
            }
        };
        let made = self.machines.times_paired(&id);
        let asked = id.clone();
        self.keep(
            None,
            move |store| match refused {
                Some(why) => (store.open_unasked(&asked, why.clone()), Some(why)),
                None => (store.open(&asked), None),
            },
            move |app, (opened, mut refused), _| {
                if let Some(Err(unopened)) = &opened {
                    refused = refused.or_else(|| unopened.why.refusal());
                }
                app.put_beside(&id, made, opened);
                app.connect_next(rest, refused);
            },
        );
    }

    /// Connects one that was read from the store when it had been paired `made` times. Says why
    /// where that cannot be.
    fn put_beside(&mut self, id: &str, made: u64, opened: Option<Opened>) -> Option<String> {
        let session = match opened {
            Some(Ok(session)) => session,
            Some(Err(unopened)) if self.has_other_way(&unopened) => self.without_token(unopened),
            Some(Err(unopened)) => return Some(unopened.why.to_string()),
            None => {
                return Some("It is not saved on this device, or cannot be read there.".to_owned());
            }
        };
        // Shown, removed or paired again meanwhile: that has its screen, or none.
        if self.has_screen(id) || self.machines.times_paired(id) != made {
            return None;
        }
        match self.connected(session, true) {
            Ok(mut main) => {
                main.aside = true;
                self.machines.parked.push((id.to_owned(), main));
                self.settle_tabs();
                None
            }
            Err(error) => Some(error.to_string()),
        }
    }

    /// Asks once more for the token of a server that could not be opened, whose tab stays beside
    /// the others. A person waits for this one, so what is in its way is said.
    pub(crate) fn open_beside_again(&mut self, server: &str) {
        if self.is_switched_off(server) {
            self.say_it_is_off(server);
            return;
        }
        let id = server.to_owned();
        let made = self.machines.times_paired(&id);
        let asked = id.clone();
        self.keep(
            None,
            move |store| store.open(&asked),
            move |app, opened, _| {
                let why = app.put_beside(&id, made, opened);
                // Not of one that was removed or paired again while the Keychain was asking.
                let waits = !app.has_screen(&id) && app.machines.times_paired(&id) == made;
                if let Some(why) = why.filter(|_| waits) {
                    let name = { app.name_of(&id) }.unwrap_or_else(|| "This server".to_owned());
                    app.say(format!("Could not open “{name}”. {why}"));
                }
            },
        );
    }

    /// Connects a server that was saved aside and has no screen.
    pub(super) fn connect_aside(&mut self, session: Session) {
        let id = session.environment_id.clone();
        if !self.has_screen(&id)
            && let Ok(mut main) = self.connected(session, true)
        {
            main.aside = true;
            self.machines.parked.push((id, main));
            self.tell_menu_bar();
        }
    }

    pub(crate) fn has_screen(&self, environment_id: &str) -> bool {
        self.machines.current.as_deref() == Some(environment_id)
            || self.machines.parked(environment_id).is_some()
    }

    /// For tests, whose servers are scripted: puts the shown screen aside as server `id`'s.
    #[doc(hidden)]
    pub fn put_aside_scripted(&mut self, environment_id: &str) {
        self.machines.current = Some(environment_id.to_owned());
        self.park();
    }

    /// For tests: the screen that was put aside.
    #[doc(hidden)]
    pub fn scripted_aside(&mut self, environment_id: &str) -> Option<&mut Main> {
        self.machines.parked_main(environment_id)
    }

    /// For tests: the shown screen is server `id`'s.
    #[doc(hidden)]
    pub fn name_scripted(&mut self, environment_id: &str) {
        self.machines.current = Some(environment_id.to_owned());
    }

    /// For tests: another connection takes the place of the shown one, as after pairing again. It
    /// has said nothing yet.
    #[doc(hidden)]
    pub fn replace_scripted(&mut self) {
        let Screen::Main(shown) = &mut self.screen else {
            return;
        };
        let mut new = Box::new(Main::new(Server::Scripted(Vec::new())));
        new.tabs_as_kept_by(shown);
        let old = std::mem::replace(shown, new);
        shown.take_over(*old);
    }

    /// Puts the shown server aside.
    pub(super) fn park(&mut self) {
        let Some(id) = self.machines.current.take() else {
            return;
        };
        self.leave_recordings();
        match std::mem::replace(&mut self.screen, Screen::Pairing(Box::default())) {
            Screen::Main(mut main) => {
                let said = main.put_aside();
                self.machines.keep_unsaid(said);
                self.machines.parked.push((id, main));
                self.sync_forwards();
            }
            screen @ Screen::Pairing(_) => self.screen = screen,
        }
    }

    /// An event of a server that is not shown, for a test.
    #[doc(hidden)]
    pub fn parked_hears(&mut self, environment_id: &str, event: Event) {
        if let Some(main) = self.machines.parked_main(environment_id) {
            main.heard(event);
        }
    }

    /// Shows the server of this session, as it was left or connecting anew.
    pub(super) fn show_machine(&mut self, session: Session, tx: Option<&mut Tx>) {
        if !self.show_parked(&session.environment_id, tx) {
            self.enter(session, true);
            if let Some(main) = self.main_mut() {
                main.go_to_tabs();
            }
            self.settle_tabs();
            self.tell_trouble();
        }
    }

    /// Shows a server that was opened before, as it was left. False when it was not: then only its
    /// session can show it. It needs no token, so none is asked for.
    pub(super) fn show_parked(&mut self, environment_id: &str, tx: Option<&mut Tx>) -> bool {
        let Some(mut main) = self.machines.take(environment_id) else {
            return false;
        };
        if let Some(width) = self.window.width {
            main.drawn_in(width);
            main.list_gives_way(width);
        }
        main.beside.behind = false;
        main.take_up(!self.away, self.time());
        self.screen = Screen::Main(main);
        self.tell_menu_bar();
        self.machines.current = Some(environment_id.to_owned());
        self.settle_tabs();
        self.sync_forwards();
        if let Some(tx) = tx
            && let Some(main) = self.main_mut()
        {
            tx.settle();
            main.show_places(tx);
            crate::composer::focus(main, tx);
        }
        self.tell_trouble();
        true
    }

    /// What a look at another server and back does to this one, for a test that has only one.
    #[doc(hidden)]
    pub fn look_away_and_back(&mut self, tx: &mut Tx) {
        let id = self
            .machines
            .current
            .get_or_insert_with(|| "here".to_owned());
        let id = id.clone();
        self.park();
        self.show_parked(&id, Some(tx));
    }

    pub fn switch_machine(&mut self, environment_id: &str, tx: &mut Tx) {
        if self.is_switched_off(environment_id) {
            return self.say_it_is_off(environment_id);
        }
        self.machines.return_to = None;
        self.machines.removing = None;
        self.machines.said = None;
        self.machines.turn += 1;
        let turn = self.machines.turn;
        let id = environment_id.to_owned();
        if self.machines.current.as_deref() == Some(environment_id) {
            // A switch that is not answered yet would else be what is remembered.
            if self.store.asks() {
                self.keep_change(
                    Change::Choose(id.clone()),
                    Some(tx),
                    move |store| store.choose(&id),
                    |_, _, _| (),
                );
            }
            return;
        }
        if self.machines.parked(environment_id).is_some() {
            self.show_there(environment_id, Some(&mut *tx), |_| ());
            // Which one is shown is remembered for the next start.
            self.keep_change(
                Change::Choose(id.clone()),
                Some(tx),
                move |store| store.choose(&id),
                |app, chosen, _| {
                    if let Err(error) = chosen {
                        app.say(format!("Could not switch: {error}"));
                    }
                    app.read_machines();
                },
            );
            return;
        }
        self.keep_change(
            Change::Choose(id.clone()),
            Some(tx),
            move |store| store.switch(&id),
            move |app, opened, tx| {
                if app.machines.turn != turn {
                    return;
                }
                match opened {
                    Ok(Some(opened)) => {
                        app.park();
                        app.show_opened(opened, tx);
                        app.read_machines();
                    }
                    Ok(None) => app.read_machines(),
                    Err(error) => app.say(format!("Could not switch: {error}")),
                }
            },
        );
    }

    /// Asks once more for the token of a server that could not be opened.
    pub fn try_again(&mut self, environment_id: &str, tx: &mut Tx) {
        if let Screen::Pairing(pairing) = &mut self.screen {
            pairing.phase = Phase::Opening;
        }
        self.machines.said = None;
        self.machines.turn += 1;
        let turn = self.machines.turn;
        let id = environment_id.to_owned();
        self.keep(
            Some(tx),
            move |store| store.open(&id),
            move |app, opened, tx| {
                if app.machines.turn != turn {
                    return;
                }
                if let Some(opened) = opened {
                    app.show_opened(opened, tx);
                } else if let Screen::Pairing(pairing) = &mut app.screen {
                    pairing.phase = Phase::default();
                }
                app.read_machines();
            },
        );
    }

    /// The pairing screen, from which one can go back: for another server, or for the shown one
    /// again. Its session stays in the file until a new one is written over it.
    pub fn add_machine(&mut self) {
        self.machines.return_to = None;
        self.machines.removing = None;
        self.machines.said = None;
        self.machines.turn += 1;
        self.read_machines();
        self.park();
        self.screen = Screen::Pairing(Box::default());
        self.tell_menu_bar();
    }

    /// "Add environment" of the settings page, which is shown again afterwards, as the web app
    /// stays there. `host` fills the address in.
    pub fn add_environment(&mut self, host: Option<&str>) {
        let by_hand = ByHand::Add(host.map(str::to_owned));
        if self
            .main_mut()
            .is_some_and(|main| main.ask_before_pairing(by_hand))
        {
            return;
        }
        let shown = self.machines.current.clone();
        self.pair_at(host);
        self.machines.return_to = shown;
    }

    /// From the pairing screen to the server that was shown before it.
    pub fn leave_pairing(&mut self, tx: &mut Tx) {
        self.machines.return_to = None;
        self.machines.turn += 1;
        let turn = self.machines.turn;
        // An answer that is still under way no longer turns the screen.
        if let Screen::Pairing(pairing) = &mut self.screen
            && pairing.asked.take().is_some()
        {
            pairing.phase = Phase::Editing;
        }
        let Some(current) = self.current_soon() else {
            // The store names none: the one that waits to be saved, or the last that was shown.
            let held = { self.machines.held().next_back() }.map(|(session, _)| session.clone());
            if let Some(session) = held {
                self.show_machine(session, Some(tx));
            } else if let Some(id) = { self.machines.parked.last() }.map(|(id, _)| id.clone()) {
                self.show_parked(&id, Some(tx));
            }
            return;
        };
        if self.show_parked(&current, Some(&mut *tx)) {
            return;
        }
        self.keep(Some(tx), Store::current, move |app, opened, tx| {
            if let Some(opened) = opened
                && app.machines.turn == turn
            {
                app.show_opened(opened, tx);
            }
        });
    }

    /// Keeps a new session and shows its server, with what was written there before. One that
    /// was added from the settings is kept aside, and the settings are shown again.
    pub(super) fn take_session(&mut self, session: Session) {
        self.is_on_again(&session.environment_id);
        let Some(back) = self.machines.return_to.take() else {
            return self.take_session_shown(session);
        };
        // The one that was shown keeps the window. Where it was paired again itself, or is gone,
        // the new session has it.
        if back != session.environment_id && self.show_parked(&back, None) {
            self.machines.turn += 1;
            self.machines.said = None;
            self.take_session_aside(session.clone());
            self.connect_aside(session);
        } else {
            self.take_session_shown(session);
        }
        if let Some(main) = self.main_mut() {
            main.open_settings(Page::Environments);
        }
    }

    fn take_session_shown(&mut self, session: Session) {
        self.show_session(session.clone());
        self.save(session);
    }

    /// Shows the server of a new session, with what was written there before.
    pub(super) fn show_session(&mut self, session: Session) {
        // What was shown of it has a connection with the old token.
        let id = session.environment_id.clone();
        let mut old = self.machines.take(&id);
        // It writes what it has and no more, before the new screen reads.
        if let Some(old) = &mut old {
            old.stop_keeping();
        }
        self.machines.turn += 1;
        self.machines.said = None;
        *self.machines.paired.entry(id.clone()).or_default() += 1;
        self.enter(session, old.is_none());
        if let Some(main) = self.main_mut() {
            main.go_to_tabs();
        }
        self.settle_tabs();
        match (self.main_mut(), old) {
            (Some(main), Some(old)) => main.take_over(*old),
            (None, Some(mut old)) => {
                old.keep_unsent_of(&self.store, &id, false);
                self.machines.parked.push((id, old));
            }
            (_, None) => {}
        }
        self.tell_trouble();
    }

    /// [`App::take_session`] of a server that is not shown: its screen, where it has one, goes
    /// over to a new one that is put aside as it was. What is shown stays.
    pub(super) fn take_session_aside(&mut self, session: Session) {
        self.hold_session_aside(session.clone());
        self.save(session);
    }

    /// The same for a session that is saved already.
    pub(super) fn hold_session_aside(&mut self, session: Session) {
        let id = session.environment_id.clone();
        *self.machines.paired.entry(id.clone()).or_default() += 1;
        if let Some(mut old) = self.machines.take(&id) {
            old.stop_keeping();
            let screen = std::mem::replace(&mut self.screen, Screen::Pairing(Box::default()));
            let shown = self.machines.current.clone();
            self.enter(session, false);
            match std::mem::replace(&mut self.screen, screen) {
                Screen::Main(mut main) => {
                    main.aside = old.aside;
                    main.beside = std::mem::take(&mut old.beside);
                    main.take_over(*old);
                    self.machines.parked.push((id, main));
                }
                Screen::Pairing(_) => {
                    old.keep_unsent_of(&self.store, &id, false);
                    self.machines.parked.push((id, old));
                }
            }
            self.machines.current = shown;
            self.tell_menu_bar();
        }
    }

    /// What came of a pairing request whose page is gone. Its code is used up and the
    /// server has a client for this app, so the session is kept, as the web app keeps it after its
    /// dialog was closed. What is shown stays.
    pub(super) fn keep_left_pairing(&mut self, answered: Answered) {
        // A refusal left nothing behind, and nobody waits for its words.
        let Ok(session) = answered.answer else {
            return;
        };
        let id = &session.environment_id;
        if self.machines.was_removed_since(id, answered.number) {
            return;
        }
        if answered.adds_route {
            return self.take_way(session, None, (true, answered.number));
        }
        if self.says_it_is_saved(&session) {
            return;
        }
        // It was asked for before the server was switched off.
        if self.is_off_since(id, answered.number) {
            return self.save(session);
        }
        self.is_on_again(&session.environment_id);
        self.keep_left_session(session);
    }

    /// A saved server at another address gets no place unasked, and the page that asks is gone: that
    /// is said. False where nothing is to be asked.
    pub(super) fn says_it_is_saved(&mut self, session: &Session) -> bool {
        let Some(was) = self.gives_way(session, None) else {
            return false;
        };
        self.say(format!(
            "{} says it is the one {}. Nothing was saved. Pair it again to choose.",
            ssh_view::server_at(&session.origin),
            ssh_view::saved_at(&was)
        ));
        true
    }

    /// Keeps the session of a pairing whose page is gone. What is shown stays.
    pub(super) fn keep_left_session(&mut self, session: Session) {
        if self.machines.current.as_deref() == Some(session.environment_id.as_str()) {
            // The shown one, paired again: put aside first, as from the pairing page.
            self.park();
            self.take_session(session);
        } else {
            let mut known = self.machines.known.iter();
            let added = !known.any(|one| one.environment_id == session.environment_id);
            self.take_session_aside(session.clone());
            // It was added after Cancel: it is said, on the screen one comes back to where the
            // pairing page is open again.
            if added {
                let shown = match &mut self.screen {
                    Screen::Main(main) => Some(main),
                    Screen::Pairing(_) => self.machines.parked.last_mut().map(|(_, main)| main),
                };
                if let Some(main) = shown {
                    let words = format!("Paired with “{}”", session.label);
                    main.notify(Notice::success(words));
                }
            }
            self.connect_aside(session);
        }
    }

    /// Keeps a session. One that is not taken is held, to be saved again.
    pub(super) fn save(&mut self, session: Session) {
        let gone = self.gone_for(&session);
        self.save_for(session, gone);
    }

    fn save_for(&mut self, session: Session, gone: Gone) {
        self.note_an_hour(&session);
        let id = session.environment_id.clone();
        // The one that is shown stays the current one, also when another was saved; on the pairing
        // page, the one that was shown before it.
        let shown = { self.machines.current.clone() }
            .or_else(|| self.current_soon())
            .filter(|id| *id != session.environment_id);
        let held = session.clone();
        let instead = gone.clone();
        // Any other session of it is kept without a word on that: it may be switched off by now, here
        // or by another running app.
        let turns_on = self.machines.on_again.get(&id).copied();
        let (taken, way) = (Taken::default(), session.origin.clone());
        let change = Change::Save {
            taken: taken.clone(),
            environment_id: id.clone(),
            origin: session.origin.clone(),
            gone: gone.clone(),
            shown: shown.clone(),
        };
        self.let_go_unkept(|held| change.comes_instead(&held.environment_id, &held.origin));
        self.keep_change(
            change,
            None,
            move |store| {
                let shown = shown.as_deref();
                write(store, &session, &instead, turns_on.is_some(), shown, &taken)
            },
            move |app, Written { saved, on, shown }, _| {
                // Also where it is held from now on: it is the newest at its address.
                app.newer_one_has(&id, &way);
                if saved.is_ok()
                    && on.is_ok()
                    && app.machines.on_again.get(&id).copied() == turns_on
                {
                    app.machines.on_again.remove(&id);
                }
                let unnamed = saved.as_ref().is_ok_and(Option::is_some);
                let stays =
                    { saved.as_ref().ok() }.and_then(|unnamed| unnamed.as_ref()?.stays.clone());
                // Not where a later one comes instead of it.
                let mut later = app.machines.unwritten.iter();
                if let Err(error) = saved
                    && !later.any(|change| change.comes_instead(&id, &held.origin))
                {
                    // The pairing screen says it by itself, for as long as it is so.
                    let on = app.machines.current.clone();
                    let told = app.main_mut().zip(on).map(|(main, on)| {
                        let words =
                            format!("{error}. Save it again, or you will have to pair it again.");
                        let notice = Notice::warning(format!("“{}” was not saved", held.label))
                            .text(words)
                            .action("Save again", |main| main.save_again = true)
                            .stays();
                        (on, main.notify(notice))
                    });
                    app.machines.unkept.push(Unkept {
                        session: held,
                        gone,
                        why: error.to_string(),
                        again: false,
                        told,
                    });
                }
                app.read_machines();
                app.save_asked_again();
                app.say_half_written(&id, on, shown);
                if unnamed {
                    app.say_unnamed(&id, stays.as_deref());
                }
                app.ssh_many_next();
            },
        );
    }

    /// The session is saved, and what belongs to it is not: that is no reason to pair again.
    fn say_half_written(&mut self, id: &str, on: std::io::Result<()>, shown: std::io::Result<()>) {
        let Some(label) = self.name_of(id) else {
            return;
        };
        if let Err(error) = shown {
            let title = format!("The next start may show “{label}” first");
            self.notify_shown(Notice::warning(title).text(error.to_string()));
        }
        // It is on until then ([`State::on_again`]).
        if let Err(error) = on {
            let title = format!("“{label}” will be switched off at the next start");
            self.notify_shown(Notice::warning(title).text(error.to_string()));
        }
    }

    /// A route over SSH was added while the question stood, which so did not name it.
    fn say_unnamed(&mut self, id: &str, stays: Option<&str>) {
        let Some(label) = self.name_of(id) else {
            return;
        };
        let mut words =
            "Another one was added meanwhile. The one saved now took its place".to_owned();
        if let Some(way) = stays {
            words = format!(
                "{words}, and {} stays",
                ssh_view::name_of_way(way).unwrap_or(way)
            );
        }
        let title = format!("“{label}” keeps one route over SSH");
        self.notify_shown(Notice::info(title).text(format!("{words}.")));
    }

    /// Every one that waits for it.
    pub fn save_again(&mut self) {
        let machines = &mut self.machines;
        for held in &mut machines.unkept {
            // None whose server or way is being removed.
            let (session, mut waits) = (&held.session, machines.unwritten.iter());
            held.again |=
                !waits.any(|change| change.removes(&session.environment_id, &session.origin));
        }
        self.save_asked_again();
    }

    /// Those for which "Save again" was pressed. One whose way, or a way whose place it takes, may be
    /// getting a newer token at this moment stays held until that is known: saved behind it, the
    /// older one would take its place.
    pub(super) fn save_asked_again(&mut self) {
        while let Some((id, way)) = self.machines.next_to_save() {
            let same = |held: &Session| held.environment_id == id && held.origin == way;
            for held in self.let_go_unkept(same) {
                self.save_for(held.session, held.gone);
            }
        }
    }

    /// The app closes: what is held until an answer that is not heard any more is saved behind that,
    /// by what the store did by then.
    pub(super) fn save_again_at_last(&mut self) {
        let machines = &self.machines;
        let shown = machines.current.clone().or_else(|| self.current_soon());
        let waits = machines.still_held().filter(|held| held.again).map(|held| {
            let id = held.session.environment_id.as_str();
            let newer = |way: &str| machines.newer_at(id, way).cloned().collect::<Vec<_>>();
            let gone = held.gone.iter().map(|way| (way.clone(), newer(way)));
            let turns_on = machines.on_again.contains_key(id);
            let own = newer(&held.session.origin);
            (
                held.session.clone(),
                own,
                gone.collect::<Vec<_>>(),
                turns_on,
            )
        });
        for (session, own, gone, turns_on) in waits.collect::<Vec<_>>() {
            let shown = shown.clone().filter(|id| *id != session.environment_id);
            let work = move |store: &Store| {
                if own.iter().any(Taken::is) {
                    return;
                }
                let gone = gone
                    .into_iter()
                    .filter(|(_, newer)| !newer.iter().any(Taken::is));
                let gone = gone.map(|(way, _)| way).collect();
                let (shown, taken) = (shown.as_deref(), Taken::default());
                let _ = write(store, &session, &gone, turns_on, shown, &taken);
            };
            self.keep(None, work, |_, (), _| ());
        }
    }

    /// The store has answered whether it took a newer session for this way. If not, an older one that
    /// is held is still good. What was to be saved meanwhile is saved.
    pub(super) fn newer_one_came(&mut self, id: &str, way: &str, is_kept: bool) {
        if is_kept {
            self.newer_one_has(id, way);
        }
        self.save_asked_again();
    }

    /// The one rule for what is held, whoever wrote the newer token: an older one for the same way
    /// goes, and none for another way of that server takes its place any more. That was said of what
    /// was there before. Of two ways over SSH the newer stays, as a server has one.
    fn newer_one_has(&mut self, id: &str, way: &str) {
        self.let_go_unkept(|held| held.environment_id == id && same_place(&held.origin, way));
        for held in &mut self.machines.unkept {
            if held.session.environment_id == id {
                held.gone.retain(|gone| !same_place(gone, way));
            }
        }
    }

    /// Takes the sessions out that are held and that `goes` says, and the message of each where
    /// that still stands.
    pub(super) fn let_go_unkept(&mut self, goes: impl Fn(&Session) -> bool) -> Vec<Unkept> {
        let all = std::mem::take(&mut self.machines.unkept);
        let (mut gone, stay): (Vec<_>, _) = all.into_iter().partition(|held| goes(&held.session));
        self.machines.unkept = stay;
        for held in &mut gone {
            let Some((on, number)) = held.told.take() else {
                continue;
            };
            let main = if self.machines.current.as_deref() == Some(on.as_str()) {
                self.main_mut()
            } else {
                let mut parked = self.machines.parked.iter_mut();
                let found = parked.find(|(id, _)| *id == on);
                found.map(|(_, main)| &mut **main)
            };
            if let Some(main) = main {
                main.dismiss_notice(number);
            }
        }
        gone
    }

    /// The answer to whether a saved server may have the new address.
    pub fn answer_replace(&mut self, replace: bool) {
        let now = self.time();
        let Screen::Pairing(pairing) = &mut self.screen else {
            return;
        };
        if matches!(pairing.phase, Phase::Replace { asked, .. } if (0..READING).contains(&(now - asked)))
        {
            return;
        }
        match std::mem::take(&mut pairing.phase) {
            Phase::Replace { was, session, .. } => {
                **pairing = Pairing::default();
                // What the question named is what goes, whatever the file has by now.
                self.machines.replaces =
                    replace.then(|| (session.environment_id.clone(), was.clone()));
                if !self.ssh_replace(&session, replace) && replace {
                    self.take_session(*session);
                }
                self.machines.replaces = None;
            }
            other => pairing.phase = other,
        }
    }

    /// The server and the thread that are shown: an answer that comes later is for these only.
    #[must_use]
    pub(crate) fn place(&self) -> Place {
        let thread = self.main().and_then(Main::thread_id);
        (self.machines.current.clone(), thread.map(str::to_owned))
    }

    /// A browser that did not open is told of where it was asked for, not on another server's
    /// screen.
    pub(crate) fn browser_did_not_open(&mut self, asked_from: &Place, words: &str) {
        if self.place() == *asked_from
            && let Some(main) = self.main_mut()
        {
            main.sign_in_failed_to(words);
        }
    }

    pub fn ask_to_remove(&mut self, environment_id: Option<&str>) {
        self.machines.switching_off = None;
        self.machines.removing_loses = environment_id.and_then(|id| self.not_sent_of(id));
        self.machines.removing = environment_id.map(str::to_owned);
        if let Some(id) = environment_id {
            self.show_in_details(Some(Focus::Node(node_id(id))));
        }
    }

    /// "Remove" of the question. What would be lost is looked up again: where that is no longer
    /// what the question said, the question says it and waits.
    pub fn answer_removal(&mut self, environment_id: &str, tx: &mut Tx) {
        let loses = self.not_sent_of(environment_id);
        if loses != self.machines.removing_loses {
            self.machines.removing_loses = loses;
            return;
        }
        self.remove_machine(environment_id, tx);
    }

    /// A question about removal that is no longer drawn is not there to be answered later: the
    /// settings were closed on it. True when one was taken away.
    pub(crate) fn drop_unseen_removal(&mut self) -> bool {
        // The pairing screen draws it too.
        let unseen = self.machines.removing.is_some() && { self.main() }
            .is_some_and(|main| main.settings_page() != Some(Page::Environments));
        if unseen {
            self.machines.removing = None;
        }
        unseen
    }

    /// What was written for a server and has not gone to it: removing it drops that.
    fn not_sent_of(&self, environment_id: &str) -> Option<String> {
        let main = self.server_screen(environment_id);
        // One with no screen has it on disk only.
        let all = main.map_or_else(
            || Shelf::open(&self.store, environment_id).1,
            Main::unsent_now,
        );
        let mut threads = Vec::new();
        let (mut new, mut stashed) = (0, 0);
        for one in &all {
            let written = !one.written.is_empty()
                || !one.sending.is_empty()
                || one.asked.iter().next().is_some()
                || one.editing.is_some();
            if one.stashed.is_some() {
                stashed += 1;
            } else if written && one.new.is_some() {
                new += 1;
            } else if written {
                let shell = main.map(|main| main.view.shell.threads.iter());
                let found = shell.and_then(|mut all| all.find(|thread| thread.id == one.thread));
                threads.push(found.map_or_else(
                    || "a thread".to_owned(),
                    |thread| format!("“{}”", thread.title),
                ));
            }
        }
        if new > 0 {
            threads.push(counted(new, "new thread"));
        }
        let mut lost = Vec::new();
        if !threads.is_empty() {
            lost.push(format!("what is written for {}", threads.join(", ")));
        }
        if stashed > 0 {
            lost.push(counted(stashed, "stashed prompt"));
        }
        let pulls = main.map_or_else(
            || self.store.pull_drafts(environment_id),
            Main::pull_drafts_now,
        );
        let reviews = pulls.values().filter(|draft| holds_words(draft)).count();
        if reviews > 0 {
            lost.push(format!("a review of {}", counted(reviews, "pull request")));
        }
        lost.extend(main.into_iter().flat_map(Main::only_on_screen));
        (!lost.is_empty()).then(|| format!("Not sent, and lost: {}", lost.join("; ")))
    }

    /// What goes with the screen of a server although its drafts are kept: what is on that screen
    /// and nowhere else.
    pub(super) fn lost_with_screen(&self, environment_id: &str) -> Option<String> {
        let main = self.screen_of(environment_id)?;
        let mut lost = main.unsaved_files();
        lost.extend(main.only_on_screen());
        for secret in main.unkept_secrets().iter().map(|name| secret_of(name)) {
            // Typed again while the one before it is on its way.
            if !lost.contains(&secret) {
                lost.push(secret);
            }
        }
        if main.attachments_too_large() {
            lost.push("an attachment that is too large to be kept".to_owned());
        }
        (!lost.is_empty()).then(|| lost.join("; "))
    }

    /// Forgets the server and its token on this device.
    pub fn remove_machine(&mut self, environment_id: &str, tx: &mut Tx) {
        self.machines.removing = None;
        self.machines.said = None;
        let sent = self.machines.asks;
        (self.machines.removed).insert(environment_id.to_owned(), sent);
        // Trust goes with the press, whatever comes of the removal: paired again meanwhile or not.
        self.drop_pull_sharing(environment_id);
        if let Some(account) = self.connect_account() {
            account.forget_machine(environment_id);
        }
        let id = environment_id.to_owned();
        let removed = id.clone();
        let made = self.machines.times_paired(&id);
        // Its projects' icons are kept under where it is.
        let place = { self.screen_of(&id) }.map(|main| pull_sharing::address(main).to_owned());
        let mut known = self.machines.known.iter();
        let place = place.or_else(|| {
            { known.clone() }
                .find(|one| one.environment_id == id)
                .map(|one| one.origin.clone())
        });
        let label = known
            .find(|one| one.environment_id == id)
            .map_or_else(|| "it".to_owned(), |one| format!("“{}”", one.label));
        let sign_in = self.removed_by_person(&id);
        self.keep_change(
            Change::Remove(id.clone()),
            Some(tx),
            move |store| {
                let given = store.given_over_ssh(&removed);
                store.remove(&removed)?;
                // At worst a machine of the account comes back, and is removed again.
                let _ = store.note_removed(&removed, sign_in.as_deref());
                Ok::<_, std::io::Error>(given)
            },
            move |app, result, tx| {
                // What is held by now was paired before the removal was asked for.
                if result.is_ok() {
                    app.let_go_unkept(|held| held.environment_id == id);
                } else {
                    // "Save again" was pressed before.
                    app.save_asked_again();
                }
                // Paired again meanwhile: the removal was of what there was before.
                if app.machines.times_paired(&id) != made {
                    app.read_machines();
                    return;
                }
                match result {
                    Ok(given) => app.ssh_is_to_end(&id, given),
                    Err(error) => {
                        app.say(format!("Could not remove {label}: {error}"));
                        app.read_machines();
                        return;
                    }
                }
                app.forget(&id, Goes::Removed, tx);
                if let Some(place) = place {
                    app.icons.change_kept(|all| all.forget(&place));
                }
            },
        );
    }

    /// Lets go of a machine whose Talia Connect sign-in is over. The drafts for it are still there
    /// when it comes back. What else was on its screen is told, unless the person knew.
    pub(super) fn forget_signed_out(&mut self, environment_id: &str, tx: Option<&mut Tx>) {
        self.forget_of_account(environment_id, Goes::SignedOut, tx);
    }

    /// The same, or it is not in the account any more. That was done on another device, so it is told.
    pub(super) fn forget_of_account(
        &mut self,
        environment_id: &str,
        goes: Goes,
        tx: Option<&mut Tx>,
    ) {
        let over = goes.words();
        let known = goes == Goes::SignedOut || self.connect.took_out(environment_id);
        let lost = self
            .lost_with_screen(environment_id)
            .filter(|_| !self.connect.let_go(environment_id));
        let screen = self.screen_of(environment_id);
        let name = screen.map(|main| main.environment.clone());
        // One that is switched off has no screen.
        let name = name.or_else(|| {
            let mut known = self.machines.known.iter();
            { known.find(|one| one.environment_id == environment_id) }.map(|one| one.label.clone())
        });
        self.forget(environment_id, goes, tx);
        let Some(name) = name else {
            return;
        };
        let title = format!("“{name}” is gone from this device");
        if let Some(lost) = lost {
            let words = format!("{over} Not saved or sent, and lost: {lost}");
            self.notify_shown(Notice::warning(title).text(words).stays());
        } else if !known {
            let words = format!("{over} It comes back when it is linked again, with its drafts.");
            self.notify_shown(Notice::info(title).text(words));
        }
    }

    /// Lets go of the screen of a server and of its connections, and of all else that is here of one
    /// that is not saved any more.
    pub(super) fn forget(&mut self, environment_id: &str, goes: Goes, tx: Option<&mut Tx>) {
        let (why, drafts, is_off) = (goes.words(), goes == Goes::Removed, goes == Goes::Off);
        if !is_off {
            self.let_go_unkept(|held| held.environment_id == environment_id);
        }
        self.connect.forgets(environment_id);
        self.machines
            .locked
            .retain(|(of, _), _| of != environment_id);
        if is_off {
            self.keep_copy_of(environment_id);
        } else {
            self.machines.on_again.remove(environment_id);
            self.machines.routes.forget(environment_id);
            self.machines.row.forget(environment_id);
        }
        let parked = self.machines.take(environment_id);
        let mut lost = Vec::new();
        if let Some(mut main) = parked {
            if !drafts {
                main.stop_keeping();
            }
            self.recorded.extend(main.leave_all_recordings());
            lost = main.tidy_let_go(why);
            lost.extend(main.adding_lost());
        }
        if is_off {
            self.ssh_rest(environment_id);
        } else {
            self.ssh_drop(environment_id);
            sweep_copies(&self.store);
            self.unpin_forgotten(environment_id);
        }
        let shown = self.machines.current.as_deref() == Some(environment_id);
        // Removed on the settings page, the person stays there.
        // Who went on to another page while the Keychain asked does not land on the next
        // server's page of that name.
        let page = self.main().filter(|_| shown).and_then(Main::settings_page);
        let page = page.filter(|page| matches!(page, Page::Environments | Page::Connect));
        if shown {
            self.leave_recordings();
        }
        // Said while there is still a connection to say it on.
        if shown && let Some(main) = self.main_mut() {
            main.leave_file_pages();
        }
        let asked_about = matches!(&self.screen, Screen::Pairing(pairing)
            if matches!(&pairing.phase, Phase::Unopened { environment_id: id, .. } if id == environment_id));
        let let_go = shown || asked_about;
        let neighbour = self.window_forgets(environment_id);
        self.window.trail.forget(environment_id);
        if let_go {
            if shown && let Screen::Main(main) = &mut self.screen {
                if !drafts {
                    main.stop_keeping();
                }
                lost.extend(main.tidy_let_go(why));
                lost.extend(main.adding_lost());
            }
            self.machines.current = None;
            self.screen = Screen::Pairing(Box::default());
        }
        // What kept its drafts has ended with its screen, so nothing is written behind this.
        let forgotten = if drafts {
            let forgotten = self.store.forget_unsent(environment_id);
            let forgotten = forgotten.and(self.store.forget_pull_drafts(environment_id));
            forgotten.and(
                self.store
                    .keep_stacks_sent(environment_id, &Default::default()),
            )
        } else {
            Ok(())
        };
        if let_go {
            self.tell_menu_bar();
            match (neighbour.filter(|_| shown), tx) {
                // What was beside it is what is left on the window.
                (Some(next), Some(tx)) => self.switch_machine(&next, tx),
                (Some(next), None) => {
                    self.show_parked(&next, None);
                }
                (None, Some(tx)) => self.leave_pairing(tx),
                (None, None) => {}
            }
            if let Some(page) = page
                && let Some(main) = self.main_mut()
            {
                main.open_settings(page);
            }
        } else {
            self.settle_tabs();
        }
        if let Err(error) = forgotten {
            self.say(format!("Its drafts could not be removed: {error}"));
        }
        self.read_machines();
        if is_off {
            self.remember_shown();
        } else {
            // Paired again it starts untrusted.
            self.drop_pull_sharing(environment_id);
            self.removed_here(environment_id);
            // What somebody did on another device deletes nothing here: it goes with the sign-in.
            if goes != Goes::Unlisted {
                self.forgets_pages_of(environment_id);
            }
            self.start_here();
        }
        self.sync_forwards();
        // A redemption sent from there is not waited for any more.
        self.credit_bind();
        for notice in lost {
            self.notify_shown(notice);
        }
    }

    /// Notes that the person has to pair a server again, once that is so.
    pub(super) fn note_an_hour(&mut self, session: &Session) {
        if session.ends_in_an_hour() {
            self.machines.for_an_hour = Some(session.label.clone());
        }
    }

    /// Says so over the screen of a server, once there is one. True when it did.
    pub(super) fn tell_of_an_hour(&mut self) -> bool {
        let Screen::Main(main) = &mut self.screen else {
            return false;
        };
        let Some(label) = self.machines.for_an_hour.take() else {
            return false;
        };
        let label: Vec<&str> = label.split_whitespace().collect();
        let title = format!("Pair {} again in an hour", label.join(" "));
        let words = "It gave this device a sign-in for one hour only. After that, pair it again \
                     with a new code.";
        main.notify(Notice::info(title).text(words).naming_servers().stays());
        true
    }

    /// Says something over the shown server's screen, or on the pairing screen.
    pub(super) fn notify_shown(&mut self, notice: Notice) {
        match &mut self.screen {
            Screen::Main(main) => {
                main.notify(notice);
            }
            Screen::Pairing(_) => {
                let text = notice.text.unwrap_or_default();
                self.machines.said = Some(format!("{}: {text}", notice.title));
            }
        }
    }

    /// Where something went wrong: a message over the server's screen, or words on the pairing
    /// screen.
    pub(super) fn say(&mut self, notice: String) {
        match &mut self.screen {
            Screen::Main(main) => {
                main.notify(Notice::error(notice));
            }
            Screen::Pairing(_) => self.machines.said = Some(notice),
        }
    }

    /// Writes what the screens that are not shown still have to write.
    pub(super) fn flush_parked(&mut self) {
        for (_, main) in &mut self.machines.parked {
            main.flush_unsent();
            main.keep_pull_talk();
        }
    }

    /// What the servers that are not shown have said. True when the list shows something else.
    pub(super) fn hear_parked(&mut self) -> bool {
        let mut changed = false;
        let now = self.time();
        // Those on the window are heard as the one with the keyboard is.
        let drawn = matches!(self.screen, Screen::Main(_));
        for (_, main) in &mut self.machines.parked {
            if drawn && !main.aside {
                continue;
            }
            // A merge that was confirmed there is not sent late either.
            main.note_time(now);
            main.note_access_time(now);
            changed |= main.hear_while_away();
            main.resume_unseen();
            main.gone_while_away();
            changed |= main.hear_pictures();
            main.hear_pages(now);
            main.own_page_tick(now);
            // Its rows are in the list of the window.
            changed |= main.config_wait_tick(now);
        }
        changed
    }
}

fn secret_of(provider: &str) -> String {
    format!("the typed secret of {provider}")
}

impl Main {
    /// What a quit, "Remove" and the end of a sign-in all name before they take it. Something new
    /// that can be left unsaved belongs here, but for files of a project, which are asked about by
    /// their own rule. `sends` as in [`Main::typed_secrets`].
    pub(super) fn unsaved_work(&self, sends: bool) -> Vec<String> {
        let file = self.definition_file().filter(|_| self.definition_dirty());
        let secrets = self.typed_secrets(sends).into_iter();
        // Words in a box on lines of a diff that were not added: no file has them.
        let comments = self.open_comments().into_iter();
        { file.map(|open| open.name.clone()).into_iter() }
            .chain(secrets.map(|name| secret_of(&name)))
            .chain(comments.map(|at| format!("the comment on {at}")))
            .collect()
    }

    /// What stands on this screen and is kept nowhere else, but for files. More than a quit asks
    /// about: that loses a rewritten title without a word, as the web app does.
    pub(super) fn only_on_screen(&self) -> Vec<String> {
        let mut lost = self.unsaved_work(false);
        let issues = self.issues_written_on();
        if issues > 0 {
            lost.push(format!("what is written on {}", counted(issues, "issue")));
        }
        let rewritten = self.pulls_rewritten();
        if rewritten > 0 {
            let many = counted(rewritten, "pull request");
            lost.push(format!("a new title or description for {many}"));
        }
        // Half-typed secrets and the other cards and dialogs that are wiped with the screen.
        if let Some(card) = self.being_written_anywhere() {
            lost.push(format!("what is typed into {card}"));
        }
        let marks = |main: &Self| {
            let comment = main.mark_field();
            comment.is_some_and(|field| !field.text.trim().is_empty())
        };
        let typed = [
            (self.has_typed_voice(), "the new word for dictation"),
            (self.binding_edit().is_some(), "the changed shortcut"),
            (self.writes_a_reason(), "the reason for a workflow"),
            (
                // It stays open when its page is left, also while it is empty.
                { self.definition_naming() }.is_some_and(|name| !name.text.trim().is_empty()),
                "the name of a new workflow",
            ),
            (
                self.of_panes(marks).contains(&true),
                "the comment on a page",
            ),
        ];
        let typed = typed.into_iter().filter(|(is, _)| *is);
        lost.extend(typed.map(|(_, what)| what.to_owned()));
        lost
    }

    /// What was written and attached on the screen this one takes the place of.
    pub(super) fn take_over(&mut self, mut old: Main) {
        // What its connections have said by now goes over with the rest.
        old.hear_while_away();
        // Among it can be a code that has to be ended.
        self.link_errands.take_over(&mut old.link_errands);
        self.take_over_keyboard(&mut old);
        // A recording that still runs ends here, so that its words come with the rest.
        old.close_microphones();
        old.hear_closing();
        old.hear_behind();
        old.hear_pictures();
        let untold = old.tidy_let_go("The connection was replaced.");
        // The tabs of the last time bring back what was shown. Without them a file's thread is
        // where its text can be found again.
        let open = old.selected.clone().or_else(|| {
            let of = old.thread_id().filter(|_| !self.has_tabs());
            of.map(str::to_owned)
        });
        old.stop_writing();
        old.close_live_pages();
        old.stop_own_pages();
        old.each_pane(|old| {
            // An answer in the field stays with its question; the message comes back.
            old.park();
            // A queued message being edited gives the field back to the thread's own words.
            old.put_queued_edits_aside();
            old.leave_quotes();
            if let Some(open) = old.selected.take()
                && !old.draft.text.is_empty()
            {
                let words = old.draft_words();
                old.drafts.insert(open, words);
            }
        });
        let side = old.side_leftovers();
        let unanswered = old.handoffs_unanswered();
        // A pane that shows something else has its edits beside it.
        for pane in old.panes() {
            old.in_pane(pane, Self::put_queued_edits_aside);
        }
        self.take_over_files(&mut old);
        self.take_over_app_sends(&mut old.mcp_frame);
        self.take_over_undos(&mut old);
        self.take_over_records(&mut old);
        let lost = self.take_over_dictation(&mut old);
        self.drafts = old.drafts;
        self.readings = old.readings;
        self.take_over_keys(std::mem::take(&mut old.pasted));
        // What happened in between is told against what was seen.
        self.alerts = old.alerts;
        self.doubts = old.doubts;
        self.came_back = old.came_back;
        // What the chips of those drafts point at.
        self.review = old.review;
        self.browser_mark.take_over(&mut old.browser_mark);
        self.shelf = old.shelf;
        self.shapes = old.shapes;
        // With what is still being read or made ready, which goes on.
        self.field = old.field;
        self.field.unanswered();
        self.places.take_over(old.places);
        self.threads.take_over(old.threads);
        self.many.take_over(old.many);
        self.credit.take_over(old.credit);
        self.unsent.take_over(old.unsent);
        self.started = old.started;
        self.take_over_reports(old.report_box);
        self.on_its_way = old.on_its_way;
        self.no_retry_sets_access();
        self.issues.take_over(old.issues);
        self.take_over_updates(old.updates);
        self.rewind.take_over(old.rewind);
        let talk_on_its_way = self.pull_talk.take_over(old.pull_talk);
        self.pull_edit.take_over(old.pull_edit);
        self.pull_guide.take_over(old.pull_guide);
        // What the list's rows sent goes unanswered with the old connection.
        let branch_on_its_way = old.pull_review.on_their_way()
            | self.pull_branch.take_over(&old.pull_branch)
            | self.pull_head.take_over(&old.pull_head)
            | self
                .pull_stack
                .take_over(std::mem::take(&mut old.pull_stack));
        self.pull_code.take_over(old.pull_code);
        self.workflows.take_over(old.workflows);
        self.browser_extras.take_over(old.browser_extras);
        self.browser.take_over(old.browser);
        self.usage.take_over(old.usage);
        // Before anything is said here: going to a thread puts away what was said.
        if let Some(open) = open {
            self.switch(&open);
        }
        self.connect_switch.take_over(old.connect_switch);
        self.take_over_errors(&mut old.notices);
        if let Some(lost) = lost {
            self.notify(Notice::error(lost));
        }
        if branch_on_its_way {
            self.notify(
                Notice::warning("A change to a pull request was on its way")
                    .text("It may have been done. Look at the pull request before trying again."),
            );
        }
        if talk_on_its_way {
            self.notify(
                Notice::warning("A comment or review was on its way").text(
                    "It may have been done. Look at the pull request before sending it again.",
                ),
            );
        }
        for notice in untold.into_iter().chain(unanswered) {
            self.notify(notice);
        }
        self.trackers_taken_over(&old.trackers);
        self.return_launches();
        self.return_started();
        self.publish_lost(old.publish.lost());
        self.return_rounds();
        self.side_take_over(side);
        // What was on its way comes back from the closed connection as not arrived.
        self.decided = old.decided;
        self.asks = old.asks;
        self.all_answer_files_back();
        for ask in self.asks.values_mut() {
            ask.responding = false;
        }
        if let Server::Live(client) = old.server {
            client.act(Action::Close);
            self.closing = Some(client);
        }
    }

    /// What a replaced connection gives back. True when there was something.
    pub(super) fn hear_closing(&mut self) -> bool {
        let told = self.hear_link_behind();
        // Each goes before what is in the field: the last first keeps their order.
        let back = std::mem::take(&mut self.returned);
        let heard = !back.is_empty();
        for event in back.into_iter().rev() {
            self.heard(event);
        }
        heard | told
    }

    /// What a replaced connection tells of the work on the machine's link, which goes on without
    /// it. That is heard whatever is open; the rest waits for [`Main::hear_closing`].
    pub(super) fn hear_link_behind(&mut self) -> bool {
        let Some(client) = &mut self.closing else {
            return false;
        };
        let events: Vec<_> = std::iter::from_fn(|| client.event()).collect();
        let mut told = false;
        for event in events {
            match event {
                // How the machine stands is asked on the new one.
                Event::Connect {
                    number,
                    heard: heard @ Heard::Told(_),
                } => {
                    self.connect_heard(number, heard);
                    told = true;
                }
                Event::Sent { .. }
                | Event::NotSent { .. }
                | Event::Taken { .. }
                | Event::NotAnswered { .. } => {
                    self.returned.push(event);
                }
                _ => {}
            }
        }
        told
    }

    /// [`Main::take_news`] of a server that is not on the screen: nothing scrolls or takes the
    /// keyboard. Without it what it says would pile up.
    fn hear_while_away(&mut self) -> bool {
        let Server::Live(client) = &mut self.server else {
            return false;
        };
        let news = client.news();
        let mut events: Vec<_> = std::iter::from_fn(|| client.event()).collect();
        // Nobody sees in how many frames a turn ends here.
        let news = self.whole_ends(news, self.time_noted(), true);
        let heard = news.is_some() || !events.is_empty();
        let mut changed = !events.is_empty();
        if let Some(mut view) = news {
            events = self.hear_refused(&view, events);
            let before = self.view.clone();
            let waits = self.has_queued();
            self.wake_in(&mut view);
            self.show_at_once(view);
            changed |= waits || !self.draws_as(&before);
        }
        self.gather();
        for event in events {
            self.heard(event);
        }
        self.part_together();
        if heard {
            self.keep_unsent();
            self.keep_pull_talk();
        }
        changed
    }
}

/// Whether words wait in it: a chosen verdict alone is none.
fn holds_words(draft: &Draft) -> bool {
    let written = |words: &str| !words.trim().is_empty();
    written(&draft.text)
        || draft.summary.as_deref().is_some_and(written)
        || !draft.comments.is_empty()
        || !draft.replies.is_empty()
        || !draft.edits.is_empty()
}

/// "1 new thread", "2 new threads".
fn counted(many: usize, what: &str) -> String {
    let ending = if many == 1 { "" } else { "s" };
    format!("{many} {what}{ending}")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::TextEdit;
    use talia_native_client::Store;
    use talia_native_client::thread::Queued;

    use super::*;
    use crate::app::Ask;

    #[test]
    fn a_typed_answer_goes_over_and_can_be_sent_again() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        let ask = Ask {
            responding: true,
            index: 1,
            ..Ask::default()
        };
        old.asks.insert("request".into(), ask);
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        let ask = &new.asks["request"];
        assert!(!ask.responding);
        assert_eq!(ask.index, 1);
    }

    #[test]
    fn what_was_typed_since_stays_also_where_the_thread_is_closed() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.drafts.insert("t".into(), "typed since".into());
        main.put_back("t", "sent before".into());
        assert_eq!(main.drafts["t"], "sent before\n\ntyped since");
    }

    #[test]
    fn the_threads_own_words_go_over_while_a_queued_message_is_edited() {
        let mut thread = crate::scenes::thread_of(Vec::new(), &[]);
        let queued = Queued {
            message: String::new(),
            run: "run".into(),
            text: "queued words".into(),
            attachments: Vec::new(),
            editable: true,
            held: false,
            joins: None,
        };
        thread.queued = vec![queued].into();
        let id = thread.id.clone();
        let mut old = Main::new(Server::Scripted(Vec::new()));
        old.selected = Some(id);
        old.view.thread = Some(Arc::new(thread));
        old.draft.replace_text("my own words");
        old.edit_queued("run");
        assert_eq!(&*old.draft.text, "queued words");
        old.set_draft_words("written anew");
        let thread = old.view.thread.clone();
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        assert_eq!(new.draft_words(), "my own words");
        // The queue is here again: the message is edited on.
        new.view.thread = thread;
        new.watch_queued_edit(None);
        assert_eq!(new.editing_queued(), Some("run"));
        assert_eq!(new.draft_words(), "written anew");
    }

    #[test]
    fn a_draft_thrown_away_comes_back_on_the_screen_paired_again() {
        let folder = std::env::temp_dir().join("talia-native-undo-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        crate::scenes::tools(&mut app, false);
        let Screen::Main(mut old) = app.screen else {
            unreachable!("the main screen")
        };
        let thread = old.thread_id().expect("an open thread").to_owned();
        old.draft.replace_text("my own words");
        old.discard_draft(&thread);
        assert_eq!(old.draft_words(), "");
        let view = old.view.clone();
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(*old);
        new.show_at_once(view);
        assert!(new.undo_last_thread_action());
        assert_eq!(new.draft_words(), "my own words");
    }

    #[test]
    fn unsaved_text_of_a_file_goes_over_to_the_screen_paired_again() {
        use talia_native_client::{Action, Event};
        let folder = std::env::temp_dir().join("talia-native-review-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        crate::scenes::tools(&mut app, false);
        let Screen::Main(mut old) = app.screen else {
            unreachable!("the main screen")
        };
        old.open_surface(crate::app::right::Surface::File("notes.txt".into()));
        let Server::Scripted(actions) = &old.server else {
            unreachable!("a script")
        };
        let number = actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == "projects.readFile" => Some(*number),
            _ => None,
        });
        let answer = Ok(serde_json::json!({"contents": "one\n", "truncated": false}));
        old.heard(Event::Answered {
            number: number.expect("a read"),
            answer,
        });
        old.file_editor_mut("notes.txt").expect("the editor").text = "one two\n".into();
        old.write_file_now("notes.txt");
        assert!(old.editing("notes.txt").expect("the editor").is_unsaved());
        let view = old.view.clone();
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(*old);
        new.show_at_once(view);
        assert!(new.thread_row().is_some_and(|row| !row.cwd.is_empty()));
        assert_eq!(
            new.editing("notes.txt")
                .map(|one| one.edit.text.clone())
                .as_deref(),
            Some("one two\n")
        );
    }

    #[test]
    fn a_server_that_is_put_aside_starts_its_writes() {
        use talia_native_client::{Action, Event};
        let folder = std::env::temp_dir().join("talia-native-review-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        crate::scenes::tools(&mut app, false);
        app.machines.current = Some("one".into());
        let main = app.main_mut().expect("the main screen");
        main.open_surface(crate::app::right::Surface::File("notes.txt".into()));
        let reads = |main: &Main| {
            let Server::Scripted(actions) = &main.server else {
                unreachable!("a script")
            };
            let read = |action: &Action| match action {
                Action::Call { number, call } if call.method == "projects.readFile" => {
                    Some(*number)
                }
                _ => None,
            };
            actions.iter().filter_map(read).collect::<Vec<_>>()
        };
        let number = *reads(main).last().expect("a read");
        let answer = Ok(serde_json::json!({"contents": "one\n", "truncated": false}));
        main.heard(Event::Answered { number, answer });
        main.file_editor_mut("notes.txt").expect("the editor").text = "one two\n".into();
        let before = reads(main).len();
        app.add_machine();
        let parked = app.machines.parked("one").expect("put aside");
        assert_eq!(reads(parked).len(), before + 1);
        assert_eq!(app.unsaved_files_of("one"), ["notes.txt"]);
    }

    #[test]
    fn a_form_with_a_key_is_gone_when_another_machine_was_shown() {
        let folder = std::env::temp_dir().join("talia-native-review-no-session");
        let mut app = App::new(Store::new(folder), || 0);
        crate::scenes::tools(&mut app, false);
        app.machines.current = Some("one".into());
        let main = app.main_mut().expect("the main screen");
        main.open_usage_source(talia_native_client::usage_sources::Kind::Hub);
        main.open_generator_form(None);
        let (key, label) = talia_native_client::text_generators::TASKS[0];
        let place = crate::text_generators_view::task_model(key, label);
        main.toggle_place(
            &std::rc::Rc::new(place),
            crate::app::model_picker::Part::Model,
        );
        assert!(main.usage_sources.form.is_some() && main.generators.wizard.is_some());
        assert!(main.settings.picking.is_some());
        app.add_machine();
        let parked = app.machines.parked("one").expect("put aside");
        assert!(parked.usage_sources.form.is_none() && parked.generators.wizard.is_none());
        assert!(parked.settings.picking.is_none(), "the list in the form");
    }

    #[test]
    fn an_unsent_issue_comment_goes_over() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        old.write_comment("issue");
        old.issues.comment = TextEdit::new("half a comment");
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        new.write_comment("issue");
        assert_eq!(&*new.issues.comment.text, "half a comment");
    }

    #[test]
    fn a_browser_that_did_not_open_is_told_of_only_where_it_was_asked_for() {
        let folder = std::env::temp_dir().join("talia-native-no-session-here");
        let mut app = App::new(Store::new(folder), || 0);
        app.screen = Screen::Main(Box::new(Main::new(Server::Scripted(Vec::new()))));
        app.machines.current = Some("one".into());
        let asked_from = app.place();
        app.machines.current = Some("other".into());
        app.browser_did_not_open(&asked_from, "no browser");
        assert!(
            app.main()
                .is_some_and(|main| main.sign_in_problem().is_none())
        );
        app.machines.current = Some("one".into());
        app.browser_did_not_open(&asked_from, "no browser");
        let said = app.main().and_then(Main::sign_in_problem);
        assert_eq!(said, Some("no browser"));
    }

    #[test]
    fn the_page_of_a_file_does_not_run_on_at_a_server_that_is_put_aside() {
        use talia_native_client::Action;
        let folder = std::env::temp_dir().join("talia-native-page-aside");
        let mut app = App::new(Store::new(folder), || 0);
        let mut scenes = crate::file_tools_scenes::ALL.iter();
        let (_, draw) = scenes
            .find(|(name, _)| *name == "file-page")
            .expect("the scene");
        draw(&mut app);
        let asked = |main: &Main, method: &str| {
            let Server::Scripted(actions) = &main.server else {
                unreachable!("a script")
            };
            { actions.iter() }
                .filter(
                    |action| matches!(action, Action::Call { call, .. } if call.method == method),
                )
                .count()
        };
        app.machines.current = Some("one".into());
        app.park();
        let main = app.machines.parked_mut().map(|(_, main)| main).next();
        let main = main.expect("put aside");
        assert_eq!(main.file_page("site/index.html"), None);
        // Also when something there is looked at again.
        let drawn = asked(main, "assets.createUrl");
        main.sync_file_page();
        assert_eq!(asked(main, "assets.createUrl"), drawn);
        assert!(app.show_parked("one", None));
        let main = app.main_mut().expect("the main screen");
        main.sync_file_page();
        assert_eq!(asked(main, "assets.createUrl"), drawn + 1);
    }
}
