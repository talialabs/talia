//! Where everything this device dictates goes: one choice for all servers
//! (`useVoiceTranscriptionDestination`). It can be another server than the one a thread is on. A
//! recording stays with its thread's server, which holds the draft and cleans the words; its sound
//! goes to the chosen one and the words come back, carried between the two by the app.

use std::collections::BTreeSet;

use talia_native_client::Action;
use talia_native_client::connection::State as Connection;
use talia_native_client::dictation::{
    Ask, Capabilities, Chosen, Destination, Failure, Heard, Offer, Provider, Way,
};
use talia_native_client::store::Store;

use super::{Phase, Run};
use crate::app::notices::Notice;
use crate::app::settings::Page;
use crate::app::{App, Main};

/// The other server that writes down what is dictated here, as it was last seen.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    id: String,
    name: String,
    connected: bool,
    capabilities: Capabilities,
    offer: Option<Offer>,
    problem: Option<String>,
}

/// A recording of another server that this one writes down.
struct Guest {
    /// Its number here.
    number: u64,
    from: String,
    /// Its number there.
    theirs: u64,
}

/// The rows inside "Advanced" that a search can lead to (`advancedTargetIds`).
const FOLDED: [&str; 11] = [
    "voice-microphone",
    "microphone-test",
    "dictation-shortcut-mode",
    "speech-silence-filtering",
    "remove-filler-words",
    "speech-streaming",
    "speech-hardware",
    "speech-models",
    "speech-project-dictionary",
    "speech-post-processing-model",
    "speech-correction-word",
];

#[derive(Default)]
pub(super) struct State {
    /// The chosen server, where it is another one.
    pub(super) at: Option<String>,
    /// What the store said last; what is chosen changes only when that does.
    kept: Option<Destination>,
    /// The other server that sound goes to, also where nothing is chosen and it runs on this
    /// machine.
    place: Option<Place>,
    /// The microphone was pressed while nothing was chosen, which chooses this machine.
    pressed: bool,
    /// What the other server is asked, until the app has carried it there.
    asks: Vec<(String, Ask)>,
    guests: Vec<Guest>,
    /// What the guests are told, until the app has carried it there.
    answers: Vec<(String, u64, Heard)>,
    /// Its models and keys are on the open settings page, whichever server that page is of.
    looked_at: bool,
}

impl State {
    pub(super) fn of(store: &Store, at: Option<String>) -> Self {
        Self {
            at,
            kept: store.voice_destination(),
            ..Self::default()
        }
    }

    /// Sound goes to another server, which is not connected.
    pub(super) fn is_cut_off(&self) -> bool {
        self.place.as_ref().is_some_and(|place| !place.connected)
    }
}

/// A provider that is to be used, or whose key is to be changed.
#[derive(Clone, Copy, Debug)]
pub(in crate::app) struct Wish {
    provider: Provider,
    /// The dialog of its key, also where it has one.
    manage: bool,
    /// A first key also sends dictation there.
    dictates: bool,
}

fn numbered(ask: Ask, number: u64, pcm16: bool) -> Ask {
    match ask {
        Ask::Start { way, options, .. } => Ask::Start {
            number,
            way,
            options,
            pcm16,
        },
        Ask::Audio { samples, .. } => Ask::Audio { number, samples },
        Ask::Finish { .. } => Ask::Finish { number },
        Ask::Again { .. } => Ask::Again { number },
        _ => Ask::Cancel { number },
    }
}

/// The recording that this is said of; none for what is no recording's.
fn recording(ask: &Ask) -> Option<u64> {
    match ask {
        Ask::Start { number, .. }
        | Ask::Audio { number, .. }
        | Ask::Finish { number }
        | Ask::Again { number }
        | Ask::Cancel { number } => Some(*number),
        _ => None,
    }
}

fn lost(message: String) -> Heard {
    Heard::Failed(Failure {
        message,
        again: false,
    })
}

impl Main {
    /// The other server that sound goes to; none where it is this one, or none.
    #[must_use]
    pub fn voice_place(&self) -> Option<&str> {
        self.dictation.to.place.as_ref().map(|one| one.id.as_str())
    }

    /// The chosen server, where it is another one: it may have no screen any more.
    #[must_use]
    pub fn voice_at(&self) -> Option<&str> {
        self.dictation.to.at.as_deref()
    }

    /// What the server that sound goes to offers.
    #[must_use]
    pub fn dictation_offer(&self) -> Option<&Offer> {
        match &self.dictation.to.place {
            Some(place) => place.offer.as_ref(),
            None => self.dictation.offer.as_ref(),
        }
    }

    /// Its name, whether it is connected, what it can do, and why it did not say what it offers.
    pub(super) fn voice_server(&self) -> (&str, bool, Capabilities, Option<&str>) {
        match &self.dictation.to.place {
            Some(place) => (
                &place.name,
                place.connected,
                place.capabilities,
                place.problem.as_deref(),
            ),
            None => (
                &self.environment,
                matches!(self.view.connection, Connection::Connected { .. }),
                Capabilities::read(self.settings.config().value()),
                self.voice_problem(),
            ),
        }
    }

    /// With nothing chosen sound goes to a server on this machine that has an engine.
    #[must_use]
    pub fn voice_default_is_here(&self) -> bool {
        match &self.dictation.to.place {
            Some(_) => self.dictation.chosen == Chosen::Nothing,
            None => self.dictation.local,
        }
    }

    /// It runs on this machine and can write speech down.
    fn transcribes_here(&self) -> bool {
        self.dictation.local && Capabilities::read(self.settings.config().value()).engine
    }

    /// The way that is chosen, or with nothing chosen the ready one, whether or not it can be gone
    /// now.
    #[must_use]
    pub fn voice_kind(&self) -> Option<Way> {
        let engine = || {
            let offered = self.dictation_offer();
            self.voice_server().2.engine || offered.is_some_and(|offer| offer.engine.is_some())
        };
        match self.dictation.chosen {
            Chosen::Way(way) => Some(way),
            Chosen::Nothing => (self.voice_default_is_here() && engine()).then_some(Way::Server),
            Chosen::Off => None,
        }
    }

    /// The server that sound goes to has said that it has no engine.
    #[must_use]
    pub fn voice_cannot(&self) -> bool {
        self.dictation_offer().is_some_and(|offer| {
            offer.engine.is_none() && !offer.no_model && offer.spoken.is_none()
        })
    }

    /// Its engine is asked what it speaks, and has not answered yet.
    #[must_use]
    pub fn voice_is_asked(&self) -> bool {
        let (_, connected, capabilities, problem) = self.voice_server();
        self.voice_kind() == Some(Way::Server)
            && self.dictation_offer().is_none()
            && (connected && capabilities.engine && problem.is_none())
    }

    /// Why the server that sound goes to did not say what it offers.
    #[must_use]
    pub fn dictation_problem(&self) -> Option<&str> {
        self.voice_server().3
    }

    /// This server sends sound to providers with the keys it keeps.
    #[must_use]
    pub fn voice_takes_providers(&self) -> bool {
        Capabilities::read(self.settings.config().value()).cloud
    }

    /// "Advanced" of the settings page is open.
    #[must_use]
    pub fn voice_advanced(&self) -> bool {
        self.dictation.advanced
    }

    pub fn toggle_voice_advanced(&mut self) {
        self.dictation.advanced = !self.dictation.advanced;
        self.unmark_setting();
    }

    /// The row of the page Voice that a search for `id` leads to: another one where its own is not
    /// there now (`searchTargetFallbacks`). Opens the fold it is in.
    pub(in crate::app) fn voice_row_of(&mut self, id: &'static str) -> &'static str {
        const DESTINATION: &str = "voice-transcription-destination";
        let way = self.voice_kind();
        let engine = way == Some(Way::Server);
        let cleans = self.dictation.device.cleanup;
        let row = match id {
            "speech-language" if way.is_none() => DESTINATION,
            "speech-models" | "speech-hardware" | "speech-streaming" | "transcription-test"
                if !engine =>
            {
                DESTINATION
            }
            // The test stands on the row of the model in use.
            "transcription-test" => "speech-models",
            "speech-post-processing-model" | "speech-correction-word" if !cleans => {
                "speech-post-processing"
            }
            other => other,
        };
        self.dictation.advanced |= FOLDED.contains(&row);
        row
    }

    /// Something of a recording, to the server that it goes to.
    pub(super) fn ask_voice_at(&mut self, at: Option<String>, ask: Ask) {
        match at {
            Some(at) => {
                self.dictation.to.asks.push((at, ask));
                if let Some(wake) = &self.dictation.waker {
                    wake();
                }
            }
            None => self.act(Action::Voice(ask)),
        }
    }

    /// The microphone is pressed: with nothing chosen, that chooses the server on this machine.
    pub(super) fn voice_pressed(&mut self) {
        self.dictation.to.pressed |= self.dictation.chosen == Chosen::Nothing;
    }

    /// What is chosen, and the other server it is at.
    pub(super) fn voice_view(&self) -> (Chosen, Option<String>) {
        (self.dictation.chosen, self.dictation.to.at.clone())
    }

    fn goes_to(&mut self, environment: &str, destination: Destination) {
        let (chosen, at) = destination.seen_from(environment);
        self.dictation.chosen = chosen;
        self.dictation.to.at = at;
        self.dictation.to.kept = Some(destination);
    }

    /// Another window or app has chosen. A recording for the old destination ends.
    pub(super) fn take_up_destination(&mut self, store: &Store) {
        let kept = store.voice_destination();
        if kept == self.dictation.to.kept {
            return;
        }
        let environment = self.dictation.environment.clone();
        let (chosen, at) = store.voice_chosen(&environment);
        if self.voice_view() != (chosen, at.clone()) {
            self.where_dictated(Self::cancel_dictation);
        }
        self.dictation.chosen = chosen;
        self.dictation.to.at = at;
        self.dictation.to.kept = kept;
    }

    /// Something of a recording of the server `from`, which this one writes down.
    fn ask_of_guest(&mut self, from: &str, ask: Ask) {
        let Some(theirs) = recording(&ask) else {
            return;
        };
        let guests = &self.dictation.to.guests;
        let known = guests
            .iter()
            .position(|one| one.from == from && one.theirs == theirs);
        let number = match known {
            Some(at) => guests[at].number,
            None if matches!(ask, Ask::Start { .. }) => {
                let number = self.dictation.number();
                self.dictation.to.guests.push(Guest {
                    number,
                    from: from.to_owned(),
                    theirs,
                });
                number
            }
            // It is over here.
            None => return,
        };
        if let (Ask::Cancel { .. }, Some(at)) = (&ask, known) {
            self.dictation.to.guests.remove(at);
        }
        let pcm16 = Capabilities::read(self.settings.config().value()).pcm16;
        self.act(Action::Voice(numbered(ask, number, pcm16)));
    }

    /// Keeps what was heard for a guest until the app carries it there. The same back where it is
    /// for nobody else.
    pub(super) fn heard_for_guest(&mut self, number: u64, heard: Heard) -> Option<Heard> {
        let to = &mut self.dictation.to;
        let Some(at) = to.guests.iter().position(|one| one.number == number) else {
            return Some(heard);
        };
        let over = match &heard {
            Heard::Transcript(_) => true,
            Heard::Failed(failure) => !failure.again,
            _ => false,
        };
        let guest = &to.guests[at];
        let answer = (guest.from.clone(), guest.theirs, heard);
        to.answers.push(answer);
        if over {
            to.guests.remove(at);
        }
        None
    }

    /// This screen takes the place of `old`. What is on its way to other servers and from them goes
    /// on; the recordings that the old connection wrote down for others are lost, and they are told.
    pub(super) fn take_over_destination(&mut self, old: &mut Self) {
        self.dictation.to.asks.append(&mut old.dictation.to.asks);
        let name = old.environment.clone();
        let answers = &mut self.dictation.to.answers;
        answers.append(&mut old.dictation.to.answers);
        answers.extend(old.dictation.to.guests.drain(..).map(|guest| {
            let why = format!("{name} was paired again. Please record again.");
            (guest.from, guest.theirs, lost(why))
        }));
    }

    /// Its recordings that wait for the words of a server that is not among `servers` any more.
    fn left_by(&self, servers: &[String]) -> Vec<u64> {
        let waits = |run: &Run| {
            let gone = run.at.as_ref().is_some_and(|at| !servers.contains(at));
            let heard = run.raw.is_some();
            gone && !heard && matches!(run.phase, Phase::Recording | Phase::Transcribing)
        };
        let behind = self.dictation.behind.iter().map(|one| &one.run);
        { self.dictation.run.iter().chain(behind) }
            .filter(|run| waits(run))
            .map(|run| run.number)
            .collect()
    }

    /// Its models and keys are on the open settings page.
    #[must_use]
    pub(super) fn voice_looked_at(&self) -> bool {
        self.dictation.to.looked_at || self.own_settings_page() == Some(Page::Voice)
    }

    /// The same, where the page is of another server.
    pub(in crate::app) fn voice_shown_elsewhere(&self) -> bool {
        self.dictation.to.looked_at
    }

    /// The settings page shows its models and keys, or no longer. True when that is new.
    fn look_at_voice(&mut self, looked: bool) -> bool {
        // Its own page is enough.
        let looked = looked && self.own_settings_page() != Some(Page::Voice);
        if std::mem::replace(&mut self.dictation.to.looked_at, looked) == looked {
            return false;
        }
        if self.own_settings_page() == Some(Page::Voice) {
            return true;
        }
        if looked {
            self.check_session();
            self.ask_voice_again();
        } else {
            self.dictation.confirming = None;
            self.dictation.deleting = None;
            self.dictation.picking = None;
            self.wipe_key_form();
            self.leave_voice_engines();
        }
        true
    }

    /// Its page is not looked at: nothing typed there stays, and no test. True when something went.
    fn leave_voice_page(&mut self) -> bool {
        if self.voice_looked_at() {
            return false;
        }
        self.dictation.test.take().is_some() | self.forget_typed_key()
    }

    /// A question of the settings page is open: the consent to a provider, or its key.
    fn voice_asks(&self) -> bool {
        self.dictation.confirming.is_some() || self.dictation.key_form.is_some()
    }
}

impl App {
    /// Where all sound goes from now on: a way of the server that is shown, or nowhere.
    pub fn choose_voice(&mut self, chosen: Chosen) {
        let here = self.shown_server().to_owned();
        match chosen {
            Chosen::Way(way) => self.send_voice_to(&here, way),
            Chosen::Off | Chosen::Nothing => self.choose_destination(Destination::Off),
        }
    }

    /// Where all sound goes from now on: this way of that server.
    pub fn send_voice_to(&mut self, environment: &str, way: Way) {
        self.choose_destination(Destination::Server {
            environment: environment.to_owned(),
            way,
        });
    }

    /// Kept for the next start. A recording for another destination is dropped.
    fn choose_destination(&mut self, destination: Destination) {
        for id in self.all_servers() {
            let Some(main) = self.server_mut(&id) else {
                continue;
            };
            main.dictation.confirming = None;
            if main.voice_view() != destination.seen_from(&id) {
                main.where_dictated(Main::cancel_dictation);
            }
            main.goes_to(&id, destination.clone());
        }
        self.voice_wish = None;
        if let Err(error) = self.store.keep_voice_destination(&destination) {
            // It holds until the app is closed: what the store still says is no news later.
            let kept = self.store.voice_destination();
            for id in self.all_servers() {
                if let Some(main) = self.server_mut(&id) {
                    main.dictation.to.kept.clone_from(&kept);
                }
            }
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error(format!("Voice choice not saved: {error}")));
            }
        }
        self.tend_voice();
    }

    /// A provider was picked on the settings page: nothing goes there before the person has read
    /// what does, and it has a key.
    pub fn ask_for_voice(&mut self, environment: &str, provider: Provider) {
        let wish = Wish {
            provider,
            manage: false,
            dictates: true,
        };
        self.wish_for_voice(environment, wish);
    }

    /// The server of an open question about a provider.
    pub(crate) fn voice_asks_at(&self) -> Option<&str> {
        self.voice_asks.as_deref()
    }

    /// Opens the dialog of a provider's key at that server, or says why it cannot be changed.
    /// `dictates`: a first key also sends dictation there.
    pub fn manage_voice_key(&mut self, environment: &str, provider: Provider, dictates: bool) {
        let wish = Wish {
            provider,
            manage: true,
            dictates,
        };
        self.wish_for_voice(environment, wish);
    }

    /// Whether that dialog was asked for, and the server has not said yet what it needs for it.
    pub(crate) fn opens_voice_key(
        &self,
        environment: &str,
        provider: Provider,
        dictates: bool,
    ) -> bool {
        self.voice_asks.as_deref() == Some(environment)
            && self.voice_wish.is_some_and(|wish| {
                wish.manage && wish.provider == provider && wish.dictates == dictates
            })
    }

    fn wish_for_voice(&mut self, environment: &str, wish: Wish) {
        self.voice_asks = Some(environment.to_owned());
        self.voice_wish = Some(wish);
        if let Some(main) = self.server_mut(environment) {
            main.look_at_voice(true);
            main.check_session();
        }
        self.meet_voice_wish();
    }

    /// Opens what was wished for as soon as the server has said which keys it has and whether they
    /// may be changed from here, or says why not. True when something was opened or said.
    fn meet_voice_wish(&mut self) -> bool {
        let wish = self.voice_wish.take();
        let page = self.main().and_then(Main::settings_page);
        let wish = wish.filter(|_| page == Some(Page::Voice));
        let Some((wish, at)) = wish.zip(self.voice_asks.clone()) else {
            return false;
        };
        let Wish { provider, .. } = wish;
        let Some(main) = self.server_mut(&at) else {
            return true;
        };
        let connected = matches!(main.view.connection, Connection::Connected { .. });
        let keyed = { main.voice_offer() }.map(|offer| offer.keys.contains(&provider));
        if keyed == Some(true) && !wish.manage {
            main.confirm_voice(Some(Way::Cloud(provider)));
            return true;
        }
        let asked = main.settings_write_answer().is_none() && main.checks_session();
        let why = match (keyed, main.voice_problem()) {
            _ if !connected => Some(format!("{} is not connected.", main.environment)),
            (None, Some(problem)) => Some(problem.to_owned()),
            (None, None) => {
                self.voice_wish = Some(wish);
                return false;
            }
            _ if asked => {
                self.voice_wish = Some(wish);
                return false;
            }
            _ => main.voice_keys_off(provider),
        };
        let Some(why) = why else {
            main.open_key_form(provider, false);
            if let Some(form) = &mut main.dictation.key_form {
                form.enable &= wish.dictates;
            }
            return true;
        };
        let title = format!(
            "Could not use {} via {}",
            provider.label(),
            main.environment
        );
        // Said where the page is.
        if let Some(main) = self.main_mut() {
            main.notify(Notice::error(title).text(why));
        }
        true
    }

    /// A provider that was just given its first key takes the dictation from now on, on whichever
    /// server that was: not while something is recorded for any of them.
    pub(crate) fn use_saved_key(&mut self) -> bool {
        let servers = self.all_servers();
        let mut saved = None;
        let mut busy = false;
        for id in servers {
            if let Some(main) = self.server_mut(&id) {
                // What failed for good holds nothing back.
                let run = main.dictation.run.as_ref();
                busy |=
                    run.is_some_and(|run| !matches!(run.phase, Phase::Failed { again: false, .. }));
                saved = main.take_voice_enable().map(|way| (id, way)).or(saved);
            }
        }
        let Some((id, way)) = saved else {
            return false;
        };
        if busy {
            if let Some(main) = self.main_mut() {
                let why = "The key is saved. Finish or dismiss the recording first, then choose \
                           the provider in Settings > Voice.";
                main.notify(Notice::warning("Dictation was not switched").text(why));
            }
            return true;
        }
        self.send_voice_to(&id, way);
        true
    }

    /// The screen is locked, the machine goes to sleep, or another person has the screen.
    pub(crate) fn close_microphones(&mut self) {
        for id in self.all_servers() {
            if let Some(main) = self.server_mut(&id) {
                main.close_microphones();
            }
        }
    }

    /// The server that is shown is about to record a test: nothing of another one records beside
    /// it.
    pub(crate) fn only_this_records(&mut self) {
        let here = self.shown_server().to_owned();
        for id in self.all_servers().iter().filter(|id| **id != here) {
            if let Some(main) = self.server_mut(id) {
                main.close_microphones();
            }
        }
    }

    /// The server whose models the page Voice about `subject` shows: the one sound goes to.
    pub(crate) fn voice_engine_of(&self, subject: &str) -> Option<String> {
        let main = self.server_screen(subject)?;
        match main.voice_at() {
            // Chosen, and not known any more.
            Some(at) if self.server_screen(at).is_none() => None,
            _ => Some(main.voice_place().unwrap_or(subject).to_owned()),
        }
    }

    /// The servers whose parts the open page shows beside that of the server it is about.
    fn voice_parts(&mut self) -> BTreeSet<String> {
        let asks = self.voice_asks.as_ref();
        if self.voice_wish.is_none()
            && !asks.is_some_and(|id| self.server_screen(id).is_some_and(Main::voice_asks))
        {
            self.voice_asks = None;
        }
        let page = self
            .main()
            .filter(|main| main.settings_page() == Some(Page::Voice));
        let Some(main) = page else {
            self.voice_asks = None;
            self.voice_wish = None;
            return BTreeSet::new();
        };
        let here = self.shown_server();
        let subject = main.settings_about().unwrap_or(here).to_owned();
        let engine = self.voice_engine_of(&subject);
        engine.into_iter().chain(self.voice_asks.clone()).collect()
    }

    /// Tells every server which other one writes down what is dictated there, and those whose
    /// models and keys the settings page shows that it does. For every `poll`.
    pub(crate) fn tend_voice(&mut self) -> bool {
        let servers = self.all_servers();
        let here = { servers.iter() }
            .find(|id| self.server_screen(id).is_some_and(Main::transcribes_here))
            .cloned();
        let mut changed = false;
        for id in &servers {
            let Some(main) = self.server_screen(id) else {
                continue;
            };
            let at = match (main.dictation.chosen, main.voice_at()) {
                (Chosen::Way(_), at) => at.map(str::to_owned),
                (Chosen::Nothing, _) if !main.transcribes_here() => here.clone(),
                _ => None,
            };
            let place = at
                .filter(|at| at != id)
                .map(|at| self.voice_place_at(main, at));
            if main.dictation.to.place != place
                && let Some(main) = self.server_mut(id)
            {
                main.dictation.to.place = place;
                changed = true;
            }
        }
        changed |= self.keep_pressed(&servers);
        changed |= self.meet_voice_wish();
        let parts = self.voice_parts();
        for id in &servers {
            let looked = parts.contains(id);
            let ticks = self.on_window(id);
            if let Some(main) = self.server_mut(id) {
                changed |= main.look_at_voice(looked);
                // One off the window that is not looked at hears of nothing any more.
                changed |= !ticks && main.leave_voice_page();
            }
        }
        changed
    }

    fn voice_place_at(&self, main: &Main, id: String) -> Place {
        let name = self.machine_name(&id, main);
        let Some(there) = self.server_screen(&id) else {
            let known = self.machines.known.iter();
            let known = { known }.any(|one| one.environment_id == id);
            let gone = || "The voice destination".to_owned();
            return Place {
                id,
                name: if known { name } else { gone() },
                connected: false,
                capabilities: Capabilities::default(),
                offer: None,
                problem: None,
            };
        };
        Place {
            id,
            name,
            connected: matches!(there.view.connection, Connection::Connected { .. }),
            capabilities: Capabilities::read(there.settings.config().value()),
            offer: there.dictation.offer.clone(),
            problem: there.dictation.problem.clone(),
        }
    }

    /// The first press with nothing chosen has chosen the server on this machine. What earlier
    /// versions kept for single servers is left as it is: this is no choice for all of them.
    fn keep_pressed(&mut self, servers: &[String]) -> bool {
        let mut kept = None;
        for id in servers {
            let Some(main) = self.server_mut(id) else {
                continue;
            };
            if std::mem::take(&mut main.dictation.to.pressed)
                && main.dictation.chosen == Chosen::Nothing
            {
                kept = kept.or_else(|| Some(main.voice_place().unwrap_or(id).to_owned()));
            }
        }
        let Some(environment) = kept.filter(|_| !self.store.has_voice_choice()) else {
            return false;
        };
        let destination = Destination::Server {
            environment,
            way: Way::Server,
        };
        if self.store.keep_voice_destination(&destination).is_err() {
            // Asked again the next time; the recording goes on.
            return false;
        }
        for id in servers {
            if let Some(main) = self.server_mut(id) {
                main.goes_to(id, destination.clone());
            }
        }
        true
    }

    /// Carries sound to the servers that write it down for others, and their words back. True when
    /// something was carried.
    pub(crate) fn relay_voice(&mut self) -> bool {
        let servers = self.all_servers();
        let mut carried = false;
        for from in &servers {
            let asks = self.server_mut(from).map(|main| {
                let asks = std::mem::take(&mut main.dictation.to.asks);
                (asks, main.left_by(&servers))
            });
            let Some((asks, left)) = asks else {
                continue;
            };
            let mut unheard: BTreeSet<u64> = left.into_iter().collect();
            for (to, ask) in asks {
                carried = true;
                match self.server_mut(&to) {
                    Some(there) => there.ask_of_guest(from, ask),
                    None => unheard.extend(recording(&ask)),
                }
            }
            if let Some(main) = self.server_mut(from) {
                for number in unheard {
                    carried = true;
                    let why = "The server that wrote this down was removed. Please record again.";
                    main.voice_heard(number, lost(why.to_owned()));
                }
            }
        }
        for at in &servers {
            let Some(main) = self.server_mut(at) else {
                continue;
            };
            let answers = std::mem::take(&mut main.dictation.to.answers);
            // The server a recording was of was removed: its sound is let go.
            let guests = &main.dictation.to.guests;
            let gone: Vec<(String, u64)> = { guests.iter() }
                .filter(|one| !servers.contains(&one.from))
                .map(|one| (one.from.clone(), one.theirs))
                .collect();
            for (from, number) in gone {
                main.ask_of_guest(&from, Ask::Cancel { number });
            }
            for (from, number, heard) in answers {
                carried = true;
                if let Some(main) = self.server_mut(&from) {
                    main.voice_heard(number, heard);
                }
            }
        }
        carried
    }
}
