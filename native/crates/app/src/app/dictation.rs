//! Dictating into the message field: the state, and what changes it.
//!
//! One recording at a time, for one thread. The microphone is open exactly while that recording is
//! [`Phase::Recording`]: whatever ends the phase drops the [`Recording`].

use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use rune::TextEdit;
use rune::{Mods, Tx, Waker};
use serde_json::Value;
use talia_native_client::client::Client;
use talia_native_client::dictation::cleanup::cleanup_body;
use talia_native_client::dictation::vocabulary::{Word, vocabulary};
use talia_native_client::dictation::{
    Ask, Capabilities, Capture, Chosen, ChosenMicrophone, Draft, Heard, Models, Offer, Options,
    Shortcut, VoiceDevice, Way, change,
    order::{moved, preferred_id, remember},
    project_words,
};
use talia_native_client::store::Store;
use talia_native_client::time::Millis;
use talia_native_client::{Action, Event, Session, sign_in};

use super::notices::Notice;
use super::quotes::written_before;
use super::{App, Main, Server};
use crate::microphone::{Hear, Opened, REFUSED, Recording};
use crate::speaker::Speaker;

mod comment;
mod destination;
pub(super) use destination::Wish;
mod engines;
mod field;
mod key_form;
mod live_words;
mod mic_test;
mod raw_audio;
mod recording_chip;
mod words;

pub use recording_chip::{Chip, Voice};

use comment::{Note, Then};
pub use engines::{Browser, ModelTest, TryPhase};
pub use field::Press;
pub use key_form::KeyForm;
pub use live_words::{LiveWords, PALE};
pub use mic_test::{MicTest, Played, SECONDS as TEST_SECONDS, Taking, TestPhase};
pub use words::{Book, SHARED as SHARED_WORDS};

/// Opens the microphone of this id, or the system's. The app is given one; tests give their own,
/// and nothing else records.
pub type Microphone = Rc<dyn Fn(Option<&str>, Hear, Option<Waker>) -> Result<Opened, String>>;

/// The microphones of this machine. Only the app itself asks the system.
pub type Microphones = Rc<dyn Fn() -> Vec<ChosenMicrophone>>;

/// Which list of this device is open on the settings page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Language,
    /// Which hardware of the server transcribes.
    Hardware,
    /// When an idle model leaves the server's memory.
    Unload,
    /// The languages the list of models is filtered by.
    Languages,
    /// The order of that list.
    Sort,
}

const LEFT: &str = "Not sent: you left the thread. The words are in its message field.";
const ASKED: &str = "Not sent: something new waits for your answer. The words were kept.";
const UNLISTED: &str = "The thread of this recording is archived or deleted. Your words:";
const UNLISTED_NAME: &str = "The thread of this recording is archived or deleted.";
const LINKED: &str = "Not sent: a link wrote into the message field. The words were kept.";

/// How long "No speech heard" stays.
const QUIET: Millis = 2_500;
/// `HOLD_THRESHOLD_MS`: keys that were down this long meant "while I hold them".
const HELD: Millis = 300;

/// The keys that began a recording and are still down.
struct Keys {
    /// The recording they began.
    number: u64,
    key: String,
    mods: Mods,
    since: Millis,
}

#[derive(Default)]
pub struct State {
    /// None: this app cannot record, and shows nothing of it.
    source: Option<Microphone>,
    list: Option<Microphones>,
    /// What [`Self::list`] said when the settings were last looked at.
    found: Vec<ChosenMicrophone>,
    /// When the user last asked for the microphones, and what came of it.
    looked: Option<(Millis, String)>,
    device: VoiceDevice,
    picking: Option<Pick>,
    /// "Advanced" of the settings page is open.
    advanced: bool,
    /// The microphone being dragged in the settings' order and the place it would be dropped at.
    dragged: Option<(String, usize)>,
    /// The correction cue and the person's own cleanup instructions, as typed.
    cue: TextEdit,
    instructions: TextEdit,
    /// What is typed for the dictionaries, by [`Book`].
    typed: [words::Typed; 2],
    /// The server's shared words as they were last sent, until it has answered, and the sends.
    shared_held: Option<(u64, Vec<Word>)>,
    shared_sends: u64,
    /// The recordings the server was given as files.
    sent: raw_audio::Sent,
    /// The players on the chips of voice messages.
    chips: recording_chip::Chips,
    /// What plays the test of a microphone back.
    speaker: Option<Rc<dyn Speaker>>,
    test: Option<MicTest>,
    key_form: Option<KeyForm>,
    /// A key was saved for the first time: its provider is to be chosen.
    enable: Option<(Way, (Chosen, Option<String>))>,
    /// What came of a key, to be said on the screen that is shown.
    told: Vec<Notice>,
    waker: Option<Waker>,
    environment: String,
    /// The server runs on this machine.
    local: bool,
    chosen: Chosen,
    /// Which server the sound goes to, where it is not this one.
    to: destination::State,
    offer: Option<Offer>,
    /// The number of the last question for the offer, and what the server's settings were then.
    asked: Option<(u64, Capabilities, Value)>,
    /// The server's speech models, and the number of the last question for them.
    models: Option<Result<Models, String>>,
    models_asked: u64,
    /// The model whose deletion waits for the user's word.
    deleting: Option<String>,
    engines: engines::State,
    /// Why the server did not say what it offers.
    problem: Option<String>,
    /// A cloud provider waits for the user's consent on the settings page.
    confirming: Option<Way>,
    run: Option<Run>,
    keys: Option<Keys>,
    /// The message that now holds the transcript, to be sent or queued.
    send_now: Option<Sending>,
    next: u64,
    /// Words still being written when the server was paired again.
    behind: Vec<Behind>,
}

/// A recording of the connection this screen replaced. That connection is kept until its words
/// are there.
struct Behind {
    run: Run,
    client: Option<Client>,
}

/// What the field was for, and what waited.
#[derive(Clone)]
struct Aim {
    /// The request and the question the words answer; none for those of a message.
    asked: Option<(String, String)>,
    approvals: Vec<String>,
}

struct Sending {
    /// What goes is a recording, attached; else words, in the field.
    recorded: bool,
    queue: bool,
    thread: String,
    aim: Aim,
}

const EDIT_GONE: &str = "Not added: the queued message being edited is no longer open.";

fn cleanup_failed(detail: &str) -> String {
    let added = "The original transcript was added.";
    format!("Transcript cleanup failed. {detail} {added}").replace("  ", " ")
}

/// What cleanup was allowed to do when the recording began.
struct Clean {
    /// Of the person's word, which is another one once it is taken back and given again.
    grant: u64,
    words: Vec<Value>,
    own: bool,
    instructions: String,
    cue: String,
}

/// One recording, from the press to its words in the field.
struct Run {
    number: u64,
    /// The other server that writes it down; none for this one.
    at: Option<String>,
    thread: String,
    /// The thread's name as its field last had it: what the pill says once no list has the thread.
    name: Option<String>,
    way: Way,
    aim: Aim,
    /// While the person is asked whether the app may record.
    permission: Option<Box<dyn Fn() -> Option<bool>>>,
    /// The field as it was when the recording began.
    captured: Draft,
    /// The same with each chip as its link, which is what another thread's draft keeps.
    captured_words: Draft,
    phase: Phase,
    open: Option<Open>,
    partial: Option<(String, String)>,
    /// The same as an empty field draws them.
    words: LiveWords,
    /// The levels of the line over the composer, [`LINE`] of them at most, the newest last.
    line: Vec<f32>,
    /// The message is to be sent, or queued, once it has the words.
    send: Option<bool>,
    /// It was to be, and the thread was left.
    left: bool,
    /// The words are for the comment on a quote, not for the message field.
    note: Option<Note>,
    /// The queued message whose edit had the field: the words are for that edit and nothing else.
    edit: Option<String>,
    /// They are for a markdown field of a pull request's page.
    aimed: Option<field::Aimed>,
    /// The dictionary to clean the words with; none when they are not to be cleaned.
    clean: Option<Clean>,
    /// The words as they were heard, while they are being cleaned.
    raw: Option<String>,
    /// "Raw audio": the sound so far, to be attached as a file. None for one that is written down.
    audio: Option<Vec<f32>>,
}

impl Run {
    /// Whether it records on when its thread is left, as the web app's stored drafts do: words
    /// for the message field. A comment's popover and a file to attach end with their thread.
    fn goes_on(&self) -> bool {
        self.note.is_none() && self.audio.is_none() && self.aimed.is_none()
    }

    fn shown(&self) -> Dictating<'_> {
        Dictating {
            phase: &self.phase,
            partial: self
                .partial
                .as_ref()
                .map(|(committed, tentative)| (committed.as_str(), tentative.as_str())),
            line: &self.line,
            cleaning: self.raw.is_some(),
        }
    }
}

struct Open {
    /// What the recording thread has heard and nobody has taken yet.
    sound: Arc<Mutex<Vec<f32>>>,
    capture: Capture,
    /// The microphone is closed with this.
    recording: Recording,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The system asks whether the app may record; nothing is open.
    Preparing,
    /// The microphone is open.
    Recording,
    Transcribing,
    Failed {
        message: String,
        /// The recording is kept, to be sent again.
        again: bool,
    },
    /// Nothing was said. The note goes by itself, at `until`.
    Silent {
        until: Option<Millis>,
    },
}

impl Phase {
    /// Words are on their way.
    #[must_use]
    pub fn is_under_way(&self) -> bool {
        matches!(self, Self::Preparing | Self::Recording | Self::Transcribing)
    }
}

/// What a restart would lose of what was dictated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Spoken {
    Nothing,
    /// It is being written down.
    OnItsWay,
    /// That did not work; the recording is there to try it again.
    Kept,
}

/// How many levels the line over the composer shows: one bar for every 4 px of its 192.
pub const LINE: usize = 49;

/// What the composer shows of the open thread's recording.
pub struct Dictating<'a> {
    pub phase: &'a Phase,
    /// The words so far, the sure ones and the rest.
    pub partial: Option<(&'a str, &'a str)>,
    pub line: &'a [f32],
    /// The words are heard and being cleaned.
    pub cleaning: bool,
}

impl State {
    pub(super) fn of(
        session: &Session,
        source: Option<Microphone>,
        waker: Option<Waker>,
        store: &Store,
        list: Option<Microphones>,
    ) -> Self {
        let (chosen, at) = store.voice_chosen(&session.environment_id);
        Self {
            source,
            list,
            device: store.voice_device(),
            waker,
            environment: session.environment_id.clone(),
            local: sign_in::is_local(&session.origin),
            chosen,
            to: destination::State::of(store, at),
            ..Self::default()
        }
    }

    /// The microphones there are to choose from, for scenes and tests.
    pub fn set_microphones(&mut self, list: Microphones, device: VoiceDevice) {
        self.list = Some(list);
        self.device = device;
    }

    /// What plays the test of a microphone back, for the app, scenes and tests.
    pub fn set_speaker(&mut self, speaker: Option<Rc<dyn Speaker>>) {
        self.speaker = speaker;
    }

    /// The thread of the recording, or of the message its words are about to go in.
    pub(in crate::app) fn thread(&self) -> Option<&str> {
        let run = self.run.as_ref().map(|run| run.thread.as_str());
        run.or_else(|| self.send_now.as_ref().map(|send| send.thread.as_str()))
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// The microphone, the server's place and the user's earlier choice, for scenes and tests.
    pub fn set_up(&mut self, source: Option<Microphone>, local: bool, chosen: Chosen) {
        self.source = source;
        self.local = local;
        self.chosen = chosen;
    }
}

impl App {
    /// The language and microphones of this device, for every server.
    pub fn choose_voice_device(&mut self, change: impl FnOnce(&mut VoiceDevice)) {
        // What is on the screen holds the microphones found here; the kept one may not yet.
        let found = self.main_mut().map(|main| main.dictation.found.clone());
        let (device, kept) = self.store.change_voice_device(|device| {
            if let Some(order) = remember(&device.order(), &found.unwrap_or_default()) {
                device.set_order(order);
            }
            change(device);
        });
        let Some(main) = self.main_mut() else {
            return;
        };
        main.dictation.picking = None;
        main.voice_device_is(device, kept);
    }
}

impl App {
    /// Ends the drag of a microphone's row: with `keep` it is moved to where it was shown.
    pub fn drop_microphone(&mut self, keep: bool) {
        let dragged = self
            .main_mut()
            .and_then(|main| main.dictation.dragged.take());
        let Some((key, to)) = dragged.filter(|_| keep) else {
            return;
        };
        self.choose_voice_device(|device| {
            let order = device.order();
            let Some(from) = order.iter().position(|one| one.key() == key) else {
                return;
            };
            let steps = isize::try_from(to).unwrap_or(0) - isize::try_from(from).unwrap_or(0);
            if let Some(order) = moved(&order, &key, steps) {
                device.set_order(order);
            }
        });
    }
}

impl Main {
    /// The microphone being dragged and the place it would be dropped at.
    #[must_use]
    pub fn dragged_microphone(&self) -> Option<(&str, usize)> {
        let (key, to) = self.dictation.dragged.as_ref()?;
        Some((key, *to))
    }

    /// Shows the microphone's row at place `to` while it is dragged there.
    pub fn drag_microphone(&mut self, key: &str, to: usize) {
        self.dictation.dragged = Some((key.to_owned(), to));
    }

    #[must_use]
    pub fn voice_device(&self) -> &VoiceDevice {
        &self.dictation.device
    }

    /// The microphones to choose from.
    #[must_use]
    pub fn microphones(&self) -> &[ChosenMicrophone] {
        &self.dictation.found
    }

    /// What could not be kept holds until the app is closed.
    fn voice_device_is(&mut self, device: VoiceDevice, kept: std::io::Result<()>) {
        self.dictation.device = device;
        if let Err(error) = kept {
            self.notify(Notice::error(format!("Voice choice not saved: {error}")));
        }
    }

    /// Another window or app has chosen.
    pub(super) fn take_up_voice_device(&mut self, store: &Store) {
        self.dictation.device = store.voice_device();
        self.take_up_destination(store);
        self.show_cleanup();
    }

    /// Asks the machine which microphones are there, and puts those never seen into the order
    /// (`rememberMicrophones`).
    pub fn look_for_microphones(&mut self) {
        let Some(list) = self.dictation.list.clone() else {
            return;
        };
        let found = list();
        if remember(&self.dictation.device.order(), &found).is_some() {
            let change = |device: &mut VoiceDevice| {
                if let Some(order) = remember(&device.order(), &found) {
                    device.set_order(order);
                }
            };
            if let Some(store) = self.choices_store() {
                let (device, kept) = store.change_voice_device(change);
                self.voice_device_is(device, kept);
            } else {
                change(&mut self.dictation.device);
            }
        }
        self.dictation.found = found;
    }

    /// Whether there is a way to ask which microphones are there.
    #[must_use]
    pub fn can_look_for_microphones(&self) -> bool {
        self.dictation.list.is_some()
    }

    /// The user's own look, which says what came of it even where nothing changes on the list.
    pub fn refresh_microphones(&mut self, now: Millis) {
        if !self.can_look_for_microphones() {
            return;
        }
        let before = self.dictation.found.clone();
        self.look_for_microphones();
        let found = &self.dictation.found;
        let new: Vec<&str> = found
            .iter()
            .filter(|one| !before.iter().any(|old| old.id == one.id))
            .map(|one| one.name.as_str())
            .collect();
        let words = if found.is_empty() {
            "No microphone found".to_owned()
        } else if new.is_empty() {
            "No other microphone found".to_owned()
        } else {
            format!("Found {}", new.join(", "))
        };
        self.dictation.looked = Some((now, words));
    }

    /// The last look the user asked for: when, and what came of it.
    #[must_use]
    pub fn looked_for_microphones(&self) -> Option<(Millis, &str)> {
        let (at, words) = self.dictation.looked.as_ref()?;
        Some((*at, words))
    }

    /// The input to record from; none for the system's default.
    fn recorded_from(&self) -> Option<String> {
        let order = self.dictation.device.order();
        preferred_id(&order, &self.dictation.found).map(str::to_owned)
    }

    #[must_use]
    pub fn voice_picking(&self) -> Option<Pick> {
        self.dictation.picking
    }

    pub fn pick_voice(&mut self, pick: Option<Pick>) {
        self.dictation.picking = pick;
    }

    /// The app can record.
    #[must_use]
    pub fn has_microphone(&self) -> bool {
        self.dictation.source.is_some()
    }

    #[must_use]
    pub fn voice_offer(&self) -> Option<&Offer> {
        self.dictation.offer.as_ref()
    }

    #[must_use]
    pub fn voice_problem(&self) -> Option<&str> {
        self.dictation.problem.as_deref()
    }

    #[must_use]
    pub fn voice_choice(&self) -> Chosen {
        self.dictation.chosen
    }

    #[must_use]
    pub fn voice_confirming(&self) -> Option<Way> {
        self.dictation.confirming
    }

    /// Asks the user before sound goes to a provider.
    pub fn confirm_voice(&mut self, way: Option<Way>) {
        self.dictation.confirming = way;
    }

    /// Where a press of the microphone sends the sound; none when it is not to be shown. As in the
    /// web app: the chosen destination if its server still offers it, and without a choice the
    /// engine of a server on this machine.
    #[must_use]
    pub fn voice_way(&self) -> Option<Way> {
        let state = &self.dictation;
        state.source.as_ref()?;
        // Of another server, what it once offered may still be known.
        if state.to.is_cut_off() {
            return None;
        }
        let offer = self.dictation_offer()?;
        match state.chosen {
            Chosen::Way(way) => offer.ways().contains(&way).then_some(way),
            Chosen::Nothing => {
                (self.voice_default_is_here() && offer.engine.is_some()).then_some(Way::Server)
            }
            Chosen::Off => None,
        }
    }

    /// Why the message field's microphone cannot start although this app can record
    /// (`useSpeechUnavailableReason`): none where it can, or where it offers to set a model up.
    #[must_use]
    pub fn voice_unavailable(&self) -> Option<String> {
        let state = &self.dictation;
        if state.source.is_none() || self.voice_way().is_some() || self.voice_needs_model() {
            return None;
        }
        let (environment, connected, _, problem) = self.voice_server();
        let off = "Voice input is off. Turn it on in Settings > Voice.";
        let way = match state.chosen {
            Chosen::Off => return Some(off.to_owned()),
            Chosen::Way(way) => Some(way),
            Chosen::Nothing => None,
        };
        if !connected {
            return Some(format!(
                "{environment} is not connected. Check Settings > Voice."
            ));
        }
        let Some(offer) = self.dictation_offer() else {
            return Some(problem.unwrap_or("Checking voice input.").to_owned());
        };
        Some(match way {
            None => off.to_owned(),
            Some(Way::Server) if offer.engine.is_none() => format!(
                "{environment} can't transcribe voice. Pick another destination in Settings > \
                 Voice."
            ),
            Some(_) => {
                format!("Voice input is not ready on {environment}. Check Settings > Voice.")
            }
        })
    }

    /// The recording for the open thread's message field.
    #[must_use]
    pub fn dictating(&self) -> Option<Dictating<'_>> {
        let run = self.dictation.run.as_ref()?;
        let mine = run.note.is_none() && Some(run.thread.as_str()) == self.thread_id();
        mine.then(|| self.shown_of(run))
    }

    /// A recording as it is drawn: without its words where the person wants none before the last.
    fn shown_of<'a>(&self, run: &'a Run) -> Dictating<'a> {
        let mut shown = run.shown();
        shown.partial = shown.partial.filter(|_| self.voice_device().live_words);
        shown
    }

    /// Whether the thread's conversation, with its message field, is on the screen.
    fn shows_field_of(&self, thread: &str) -> bool {
        let shows = |main: &Self| {
            main.thread_id() == Some(thread)
                && main.page().is_none()
                && main.held().is_none()
                && !main.on_new_tab()
        };
        let columns = self.pane_columns();
        let mut panes = columns.iter().flat_map(|column| &column.panes);
        self.settings_page().is_none()
            && !self.welcome_shown()
            && panes.any(|&(pane, _)| self.with_pane(pane, shows) == Some(true))
    }

    /// The recording whose message field is not on the screen, with its thread's name
    /// (`GlobalVoiceInputIndicator`).
    #[must_use]
    pub fn dictating_away(&self) -> Option<(String, Dictating<'_>)> {
        let run = self.dictation.run.as_ref()?;
        if !run.goes_on() || self.shows_field_of(&run.thread) {
            return None;
        }
        // A thread deleted elsewhere keeps the name it had (the web app's pill holds on to it).
        let title = self
            .name_of_thread(&run.thread)
            .or_else(|| run.name.clone());
        Some((
            title.unwrap_or_else(|| "Untitled thread".to_owned()),
            self.shown_of(run),
        ))
    }

    fn name_of_thread(&self, thread: &str) -> Option<String> {
        let listed = self.view.shell.thread(thread).map(|row| &**row);
        let row = listed.or_else(|| self.threads.row(thread));
        let title = row.map(|row| row.title.clone());
        title.filter(|title| !title.is_empty())
    }

    /// Whether Escape, taken by nothing on the screen, drops a recording that is not on it
    /// (`backgroundVoiceInput`): one that runs. An error keeps what may be tried again.
    #[must_use]
    pub fn escape_drops_dictation(&self) -> bool {
        self.dictating_away()
            .is_some_and(|(_, shown)| shown.phase.is_under_way())
    }

    /// Words are on their way into the open thread's message field (`voiceInputActive`).
    #[must_use]
    pub fn dictation_under_way(&self) -> bool {
        { self.dictating() }.is_some_and(|shown| shown.phase.is_under_way())
    }

    /// Whether what the open thread's field holds now is what the words are for: the message or
    /// that queued message. The answer to a question has a field of its own.
    #[must_use]
    pub fn dictation_is_for_the_field(&self) -> bool {
        self.dictating().is_some()
            && self.dictation.run.as_ref().is_some_and(|run| {
                run.aim.asked.is_none() && run.edit.as_deref() == self.editing_queued()
            })
    }

    /// The recording is for the question the pill asks, or for one it asked before.
    #[must_use]
    pub fn dictates_answer(&self) -> bool {
        let run = self.dictation.run.as_ref();
        self.dictating().is_some() && run.is_some_and(|run| run.aim.asked.is_some())
    }

    /// The words are still on their way into the answer: nothing goes past it before they are
    /// there.
    #[must_use]
    pub fn dictating_answer(&self) -> bool {
        self.dictates_answer() && self.dictation_under_way()
    }

    /// The answer's field goes out of sight, and with it the button that stops: what was said so
    /// far is written down.
    pub(super) fn finish_answer_dictation(&mut self) {
        if self.dictating_answer() {
            self.finish_dictation();
        }
    }

    /// The microphone beside the answer.
    pub fn press_answer_dictation(&mut self) {
        let had = std::mem::replace(&mut self.pill.answering, true);
        self.press_dictation();
        self.pill.answering = had;
    }

    /// Words are on their way into what the field holds now, so there is something to send
    /// (`hasSendableContent`): the button that sends stops the recording and waits for them.
    #[must_use]
    pub fn dictation_can_send(&self) -> bool {
        self.dictation_under_way() && self.dictation_is_for_the_field()
    }

    /// The pill's name: back to the thread the recording is for.
    pub fn open_dictated_thread(&mut self) {
        let Some(thread) = self.dictation.thread().map(str::to_owned) else {
            return;
        };
        let listed = self.has_thread(&thread);
        if !listed && self.thread_id() != Some(thread.as_str()) {
            self.notify(Notice::info(UNLISTED_NAME));
            return;
        }
        if self.settings_page().is_some() {
            self.close_settings();
        }
        self.leave_usage();
        if listed {
            self.open_thread(&thread);
        }
    }

    /// The pill's microphone: what the one in the thread would do, except that nothing new is
    /// recorded from here.
    pub fn press_dictation_away(&mut self) {
        let Some(run) = &mut self.dictation.run else {
            return;
        };
        match run.phase {
            Phase::Preparing => self.cancel_dictation(),
            Phase::Recording => self.finish_dictation(),
            Phase::Transcribing if run.raw.is_some() => self.skip_cleanup(),
            Phase::Failed { again: true, .. } => {
                run.phase = Phase::Transcribing;
                let (number, at) = (run.number, run.at.clone());
                self.ask_voice_at(at, Ask::Again { number });
            }
            Phase::Failed { .. } => self.cancel_dictation(),
            Phase::Transcribing | Phase::Silent { .. } => {}
        }
    }

    /// Something is recorded, or a recording is still being written down.
    pub(super) fn is_dictated_to(&self) -> bool {
        self.dictation.run.as_ref().is_some_and(Run::is_busy)
    }

    /// Another thread or a comment is recorded, or its recording is still being written down.
    #[must_use]
    pub fn dictating_elsewhere(&self) -> bool {
        self.dictation.run.as_ref().is_some_and(|run| {
            run.is_busy() && (run.note.is_some() || Some(run.thread.as_str()) != self.thread_id())
        })
    }

    /// The words of another thread, or of a comment, are being cleaned.
    #[must_use]
    pub fn cleaning_elsewhere(&self) -> bool {
        let run = self.dictation.run.as_ref();
        self.dictating_elsewhere() && run.is_some_and(|run| run.raw.is_some())
    }

    /// The microphone is open.
    #[must_use]
    pub fn is_recording(&self) -> bool {
        let run = self.dictation.run.as_ref();
        run.is_some_and(|run| run.open.is_some())
    }

    /// The server's configuration changed, or the voice settings are looked at.
    pub(super) fn watch_voice(&mut self) {
        if self.dictation.source.is_none() {
            return;
        }
        let config = self.settings.config().value();
        let capabilities = Capabilities::read(config);
        let keys = config["settings"]["cloudSpeechCredentials"].clone();
        if let Some((_, was, had)) = &self.dictation.asked
            && (*was, had) == (capabilities, &keys)
        {
            return;
        }
        self.ask_voice(capabilities, keys);
    }

    /// Asks again what the server offers: keys can have been saved from elsewhere.
    pub(super) fn ask_voice_again(&mut self) {
        self.dictation.confirming = None;
        self.dictation.deleting = None;
        self.dictation.asked = None;
        self.dictation.picking = None;
        if self.voice_looked_at() {
            // Whether it may change a key on this server.
            self.check_session();
            self.look_for_microphones();
            self.show_cleanup();
        }
        if self.settings.config().loaded() {
            self.watch_voice();
            self.ask_models();
        }
    }

    /// What was asked without a connection was answered "Not connected.", so it is asked again.
    pub(super) fn voice_reconnected(&mut self) {
        self.ask_voice_again();
        self.ask_reader_catalog();
    }

    /// Asks for the server's speech models, while their settings are looked at.
    fn ask_models(&mut self) {
        let shown = self.voice_looked_at();
        let config = self.settings.config().value();
        if !shown || !Capabilities::read(config).engine {
            return;
        }
        let number = self.dictation.number();
        self.models_watched(number);
    }

    #[must_use]
    pub fn speech_models(&self) -> Option<&Result<Models, String>> {
        self.dictation.models.as_ref()
    }

    /// The server could write speech down, has no model for it, and the person has not chosen
    /// another way: the microphone's button leads to where one is downloaded.
    #[must_use]
    pub fn voice_needs_model(&self) -> bool {
        let state = &self.dictation;
        state.source.is_some()
            && self.dictation_offer().is_some_and(|offer| offer.no_model)
            && match state.chosen {
                Chosen::Way(way) => way == Way::Server,
                Chosen::Nothing => self.voice_default_is_here(),
                Chosen::Off => false,
            }
    }

    #[must_use]
    pub fn deleting_model(&self) -> Option<&str> {
        self.dictation.deleting.as_deref()
    }

    /// Asks the user before a model's file is deleted.
    pub fn confirm_delete_model(&mut self, id: Option<String>) {
        self.dictation.deleting = id;
    }

    fn ask_voice(&mut self, capabilities: Capabilities, keys: Value) {
        let number = self.dictation.number();
        self.dictation.asked = Some((number, capabilities, keys));
        self.act(Action::Voice(Ask::Offer {
            number,
            capabilities,
        }));
    }

    /// The message field's microphone.
    pub fn press_message_dictation(&mut self) {
        self.pill.answering = false;
        self.press_dictation();
    }

    /// The microphone's button: record, stop, or try again.
    pub fn press_dictation(&mut self) {
        let mine = Some(self.thread_id().unwrap_or_default().to_owned());
        let run = self.dictation.run.as_mut();
        match run.filter(|run| run.note.is_none() && Some(&run.thread) == mine.as_ref()) {
            Some(run) if run.phase == Phase::Preparing => self.cancel_dictation(),
            Some(run) if run.phase == Phase::Recording => self.finish_dictation(),
            Some(run) if run.phase == Phase::Transcribing => {}
            Some(run) if matches!(run.phase, Phase::Failed { again: true, .. }) => {
                run.phase = Phase::Transcribing;
                let (number, at) = (run.number, run.at.clone());
                self.ask_voice_at(at, Ask::Again { number });
            }
            _ => self.start_dictation(),
        }
    }

    /// `composer.dictation`: a recording begins, or the one that runs is written down. False where
    /// there is nothing to dictate with.
    pub(super) fn dictation_by_key(&mut self) -> bool {
        // In a field of a pull request's page it is that field's.
        if let Some(field) = self.speaking_field() {
            self.press_field_dictation(field);
            return true;
        }
        match self.dictation.run.as_ref().map(|run| &run.phase) {
            Some(Phase::Recording) => self.finish_dictation(),
            Some(Phase::Preparing | Phase::Transcribing) => {}
            _ => {
                let before = self.dictation.next;
                self.start_dictation();
                // The key is used up where it is refused: it must not reach the field.
                return self.dictation.next != before || self.types_a_secret();
            }
        }
        true
    }

    /// Changes when a recording begins.
    pub(super) fn recordings_begun(&self) -> u64 {
        self.dictation.next
    }

    /// The keys that just began a recording are down (`beginHold`).
    pub(super) fn hold_dictation_keys(&mut self, key: Option<String>, mods: Mods, since: Millis) {
        // "Toggle": letting go says nothing.
        if self.dictation.device.shortcut == Shortcut::Toggle {
            self.dictation.keys = None;
            return;
        }
        let number = self.dictation.run.as_ref().map(|run| run.number);
        self.dictation.keys = number.zip(key).map(|(number, key)| Keys {
            number,
            key,
            mods,
            since,
        });
    }

    /// One of the keys came up, or the window lost the keyboard: what was held long enough is
    /// written down. A short press leaves the recording running unless the mode is "hold".
    fn let_dictation_go(&mut self, now: Millis) {
        let Some(keys) = self.dictation.keys.take() else {
            return;
        };
        let run = self.dictation.run.as_ref();
        let held = self.dictation.device.shortcut == Shortcut::Hold || now - keys.since >= HELD;
        if run.is_some_and(|run| run.number == keys.number) && held {
            self.finish_dictation();
        }
    }

    /// A key came up.
    pub(crate) fn dictation_key_up(&mut self, key: Option<&str>, now: Millis) {
        let held = self.dictation.keys.as_ref();
        if held.is_some_and(|held| key.is_some_and(|key| key.eq_ignore_ascii_case(&held.key))) {
            self.let_dictation_go(now);
        }
    }

    /// The modifiers held changed: letting one of the keys' go ends the hold too.
    pub(crate) fn dictation_modifiers(&mut self, mods: Mods, now: Millis) {
        let gone = self.dictation.keys.as_ref().is_some_and(|keys| {
            let held = keys.mods;
            held.cmd && !mods.cmd
                || held.ctrl && !mods.ctrl
                || held.shift && !mods.shift
                || held.alt && !mods.alt
                || held.logo && !mods.logo
        });
        if gone {
            self.let_dictation_go(now);
        }
    }

    /// The window lost the keyboard: what was held is heard of no more.
    pub(crate) fn dictation_unheld(&mut self, now: Millis) {
        self.let_dictation_go(now);
    }

    /// Whether the keyboard is in a card that asks for a secret, in any pane: in a side chat's,
    /// the key for dictation is run for the thread's.
    fn types_a_secret(&self) -> bool {
        let panes = self.of_all_panes(|main| main.secrets.has_keyboard());
        panes.into_iter().any(|has| has)
    }

    fn start_dictation(&mut self) {
        if self.dictating_elsewhere() {
            return;
        }
        // A file needs no place to send sound to be written down.
        let answers = self.pill.answering && self.asks().is_some();
        let audio = !answers && self.next_attaches_audio();
        let way = if audio {
            Some(Way::Server)
        } else {
            self.voice_way()
        };
        let (Some(way), Some(thread)) = (way, self.thread_id().map(str::to_owned)) else {
            return;
        };
        if self.dictation.source.is_none() || (audio && !self.room_for(&thread)) {
            return;
        }
        // What is said here would be written into the message.
        if self.types_a_secret() {
            self.notify(Notice::error("Dictation is off while a secret is typed."));
            return;
        }
        if !audio {
            self.tell_of_raw_audio();
        }
        self.cancel_dictation();
        self.close_model_test();
        if answers {
            let field = &self.answer_field;
            let (start, end) = field.range();
            let captured = Draft {
                text: field.text.to_string(),
                start,
                end,
            };
            self.begin(thread, way, captured.clone(), captured, None, None);
            return;
        }
        let (start, end) = self.draft.range();
        let captured = Draft {
            text: self.draft.text.to_string(),
            start,
            end,
        };
        let captured_words = Draft {
            text: self.draft_words(),
            start: written_before(&self.draft, start).len(),
            end: written_before(&self.draft, end).len(),
        };
        self.begin(thread, way, captured, captured_words, None, None);
    }

    fn begin(
        &mut self,
        thread: String,
        way: Way,
        captured: Draft,
        captured_words: Draft,
        note: Option<Note>,
        aimed: Option<field::Aimed>,
    ) {
        // The words of a comment are written down: a file cannot go with them.
        let words = note.is_some() || aimed.is_some();
        let answers = !words && self.pill.answering;
        let audio = (!words && !answers && self.next_attaches_audio()).then(Vec::new);
        let number = self.dictation.number();
        let aim = self.aim(answers);
        let edited = note.is_none() && aim.asked.is_none();
        let edit = edited.then(|| self.editing_queued()).flatten();
        let edit = edit.map(str::to_owned);
        let name = self.name_of_thread(&thread);
        // A file stays here.
        let at = if audio.is_none() {
            self.voice_pressed();
            self.voice_place().map(str::to_owned)
        } else {
            None
        };
        self.dictation.run = Some(Run {
            number,
            at,
            thread,
            name,
            way,
            aim,
            permission: None,
            captured,
            captured_words,
            phase: Phase::Preparing,
            open: None,
            partial: None,
            words: LiveWords::default(),
            line: Vec::new(),
            send: None,
            left: false,
            note,
            edit,
            aimed,
            clean: None,
            raw: None,
            audio,
        });
        self.open_microphone();
    }

    /// `answers`: the words are for the question in the pill, not for the message.
    fn aim(&self, answers: bool) -> Aim {
        let request = self.asking.clone().filter(|_| answers);
        Aim {
            asked: request.zip(self.current_question()),
            approvals: { self.approvals() }
                .map(|approval| approval.request.clone())
                .collect(),
        }
    }

    /// Opens the microphone for the run that waits for it, or asks whether it may.
    fn open_microphone(&mut self) {
        let Some(source) = self.dictation.source.clone() else {
            return;
        };
        let sound = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&sound);
        let hear: Hear = Box::new(move |more| {
            let mut sound = heard.lock().unwrap_or_else(PoisonError::into_inner);
            sound.extend_from_slice(more);
        });
        self.look_for_microphones();
        let device = self.recorded_from();
        let opened = source(device.as_deref(), hear, self.dictation.waker.clone());
        let Some(run) = &mut self.dictation.run else {
            return;
        };
        let recording = match opened {
            Ok(Opened::Recording(recording)) => recording,
            Ok(Opened::Asking(answer)) => {
                run.permission = Some(answer);
                return;
            }
            Err(message) => {
                run.phase = Phase::Failed {
                    message,
                    again: false,
                };
                return;
            }
        };
        run.phase = Phase::Recording;
        run.open = Some(Open {
            sound,
            capture: Capture::new(recording.rate),
            recording,
        });
        // Nothing hears a file: no transcription is asked for.
        if run.audio.is_some() {
            return;
        }
        let (number, way, at) = (run.number, run.way, run.at.clone());
        let cleans = self.dictation.device.cleanup;
        let config = self.settings.config().value();
        let row = self.thread_row();
        // A pull request's field has its project's words.
        let run = self.dictation.run.as_ref();
        let aimed = run.and_then(|run| run.aimed.as_ref());
        let aimed = aimed.map(|aimed| aimed.project.clone());
        let project =
            (aimed.as_deref()).unwrap_or_else(|| row.map_or("", |row| row.project_id.as_str()));
        let shared = project_words(config, project);
        let shared: Vec<Word> = serde_json::from_value(shared.into()).unwrap_or_default();
        let device = &self.dictation.device;
        let title = match &aimed {
            Some(id) => (self.view.shell.projects.iter())
                .find(|one| one.id == *id)
                .map_or("", |one| one.title.as_str()),
            None => row.map_or("", |row| row.project.as_str()),
        };
        let cue = if cleans { device.cue.trim() } else { "" }.to_owned();
        let (words, hints) = vocabulary(&shared, &device.words, &[&cue, title]);
        let words_sent: Vec<Value> = words
            .iter()
            .filter_map(|word| serde_json::to_value(word).ok())
            .collect();
        let pcm16 = self.voice_server().2.pcm16;
        let language = device.language.clone();
        if cleans && let Some(run) = &mut self.dictation.run {
            run.clean = Some(Clean {
                grant: device.cleanup_grant,
                words: words_sent.clone(),
                own: device.own_instructions,
                instructions: device.instructions.clone(),
                cue: cue.clone(),
            });
        }
        let (translate, remove_fillers) = (device.translate, device.remove_fillers);
        let (silence_filtering, after_only) = (device.silence_filtering, !device.streaming);
        let start = Ask::Start {
            number,
            way,
            options: Options {
                language,
                words: words_sent,
                hints,
                translate,
                remove_fillers,
                silence_filtering,
                cue,
                after_only,
            },
            pcm16,
        };
        self.ask_voice_at(at, start);
    }

    /// The person has said whether the app may record.
    fn hear_permission(&mut self) -> bool {
        let Some(run) = &mut self.dictation.run else {
            return false;
        };
        let Some(granted) = run.permission.as_ref().and_then(|answer| answer()) else {
            return false;
        };
        run.permission = None;
        // "Raw audio" was switched off while the system asked.
        if run.audio.is_some() && self.dictation.device.raw_audio != Some(true) {
            self.dictation.run = None;
            return true;
        }
        if granted {
            self.open_microphone();
        } else {
            run.phase = Phase::Failed {
                message: REFUSED.to_owned(),
                again: false,
            };
        }
        true
    }

    /// Takes what the microphone has heard, and says so to the client. True when there was any.
    pub fn hear_microphone(&mut self) -> bool {
        let Some(run) = &mut self.dictation.run else {
            return false;
        };
        let Some(open) = &mut run.open else {
            return false;
        };
        // Asked before the sound is taken, so that none that came before the end stays behind.
        let broke_off = (open.recording.lost)();
        let samples =
            std::mem::take(&mut *open.sound.lock().unwrap_or_else(PoisonError::into_inner));
        let heard = open.capture.push(&samples, 1);
        run.line.extend(&heard.levels);
        run.line.drain(..run.line.len().saturating_sub(LINE));
        let (number, at) = (run.number, run.at.clone());
        let audio = run.audio.is_some();
        if broke_off {
            run.open = None;
            // The sound of a recording that broke off is not kept.
            if let Some(audio) = &mut run.audio {
                *audio = Vec::new();
            }
            run.phase = Phase::Failed {
                message: "Voice recording was interrupted.".to_owned(),
                again: false,
            };
            if !audio {
                self.ask_voice_at(at, Ask::Cancel { number });
            }
            return true;
        }
        let changed = !heard.levels.is_empty();
        if let Some(audio) = &mut run.audio {
            audio.extend(heard.chunks.into_iter().flatten());
            return changed;
        }
        for chunk in heard.chunks {
            let samples = chunk.into();
            self.ask_voice_at(at.clone(), Ask::Audio { number, samples });
        }
        changed
    }

    /// Closes the microphone and asks for the words.
    pub fn finish_dictation(&mut self) {
        self.hear_microphone();
        // Nothing is recorded yet: there is nothing to write down, and nothing to open later.
        if matches!(&self.dictation.run, Some(run) if run.phase == Phase::Preparing) {
            self.cancel_dictation();
        }
        let Some(run) = &mut self.dictation.run else {
            return;
        };
        let Some(mut open) = run.open.take() else {
            return;
        };
        run.phase = Phase::Transcribing;
        if let Some(audio) = &mut run.audio {
            audio.extend(open.capture.finish().into_iter().flatten());
            drop(open);
            self.attach_recording();
            return;
        }
        let (number, at) = (run.number, run.at.clone());
        for chunk in open.capture.finish() {
            let samples = chunk.into();
            self.ask_voice_at(at.clone(), Ask::Audio { number, samples });
        }
        self.ask_voice_at(at, Ask::Finish { number });
    }

    /// Before the app restarts by itself: ends the recording and answers what became of its words.
    /// To be asked until there is nothing on its way.
    pub(super) fn end_dictation(&mut self) -> Spoken {
        self.where_dictated(Self::finish_dictation);
        match self.dictation.run.as_ref().map(|run| &run.phase) {
            Some(Phase::Failed { again: true, .. }) => Spoken::Kept,
            Some(Phase::Preparing | Phase::Recording | Phase::Transcribing) => Spoken::OnItsWay,
            _ if !self.dictation.behind.is_empty() => Spoken::OnItsWay,
            _ => Spoken::Nothing,
        }
    }

    /// The keyboard has gone into a card that asks for a secret: what is said from now on is not
    /// for the message or the answer. What was said before is written down.
    pub(super) fn stop_dictating_for_a_secret(&mut self) {
        let run = self.dictation.run.as_ref();
        if run.is_some_and(|run| {
            run.note.is_none()
                && run.aimed.is_none()
                && matches!(run.phase, Phase::Preparing | Phase::Recording)
        }) {
            self.finish_dictation();
        }
    }

    /// Closes the microphone and forgets the recording.
    pub fn cancel_dictation(&mut self) {
        let aimed = self.dictation.run.as_mut();
        if let Some(offer) = aimed.and_then(|run| run.aimed.as_mut()?.take_offer()) {
            self.dismiss_notice(offer);
        }
        if let Some(run) = self.dictation.run.take()
            && !matches!(run.phase, Phase::Silent { .. })
            && run.audio.is_none()
        {
            let number = run.number;
            // Its words are cleaned here, wherever they were written down.
            let at = run.at.filter(|_| run.raw.is_none());
            self.ask_voice_at(at, Ask::Cancel { number });
        }
    }

    /// Escape: true when there was something of this thread's to put away.
    pub fn escape_dictation(&mut self) -> bool {
        let shown = self.dictating().is_some();
        if shown {
            self.cancel_dictation();
        }
        shown
    }

    /// A message is sent while it is being dictated: it goes once it has the words.
    pub(super) fn dictation_takes_send(&mut self, queue: bool) -> bool {
        // A message sent while the system still asks goes as it is, and nothing comes after it.
        if self
            .dictating()
            .is_some_and(|shown| *shown.phase == Phase::Preparing)
        {
            self.cancel_dictation();
        }
        let thread = self.selected.clone();
        let editing = self.editing_queued().map(str::to_owned);
        // What waits now has been seen by the one who presses: only what comes later stops it.
        let seen = self.aim(false).approvals;
        let Some(run) = &mut self.dictation.run else {
            return false;
        };
        if run.note.is_some()
            || Some(&run.thread) != thread.as_ref()
            // Those of an answer are not the message's.
            || run.aim.asked.is_some()
            || run.edit != editing
            || !matches!(run.phase, Phase::Recording | Phase::Transcribing)
        {
            return false;
        }
        run.send = Some(queue);
        // Asked for again, here: what was dropped when the thread was left is not told.
        run.left = false;
        run.aim.approvals = seen;
        self.finish_dictation();
        true
    }

    /// Return where no control takes it: it is the recording's, and approves nothing.
    pub fn dictation_takes_return(&mut self, tx: &mut Tx) -> bool {
        match self.dictating().map(|shown| shown.phase) {
            Some(Phase::Preparing) => true,
            Some(Phase::Recording) if self.dictates_answer() => {
                self.finish_dictation();
                true
            }
            Some(Phase::Transcribing) if self.dictates_answer() => true,
            Some(Phase::Recording | Phase::Transcribing) => {
                self.send_as(tx, false);
                true
            }
            _ => self.comment_takes_return(tx),
        }
    }

    /// Another thread is opened: the recording ends, and its words are for the thread it began in.
    pub(super) fn dictation_leaves(&mut self) {
        // One in another pane goes on.
        if self.dictation.thread() != self.thread_id() {
            return;
        }
        let name = self
            .thread_id()
            .and_then(|thread| self.name_of_thread(thread));
        if let Some(run) = &mut self.dictation.run {
            run.name = name.or_else(|| run.name.take());
            run.left |= run.send.take().is_some();
            if let Some(note) = &mut run.note
                && note.then == Then::Send
            {
                note.then = Then::Save;
                run.left = true;
            }
        }
        // Ended but not yet gone: it does not go now.
        if let Some(send) = self.dictation.send_now.take() {
            let why = if send.recorded {
                raw_audio::NOT_SENT
            } else {
                LEFT
            };
            self.notify(Notice::error(why));
        }
        if !self.dictation.run.as_ref().is_some_and(Run::goes_on) {
            self.finish_dictation();
        }
    }

    /// The screen is locked, the machine goes to sleep, or another person has the screen: nothing
    /// shows or stops a microphone then, so none stays open.
    pub fn close_microphones(&mut self) {
        self.where_dictated(Self::finish_dictation);
        self.dictation.test = None;
        self.close_model_test();
    }

    /// The server is put aside: whichever pane records stops.
    pub(super) fn dictation_parks(&mut self) {
        self.field_server_left();
        self.stop_recording_player(None);
        self.close_full_player();
        self.pause_players(false);
        self.where_dictated(|main| {
            main.dictation_leaves();
            // Nothing of a server that is put aside is shown or ticked.
            main.finish_dictation();
        });
        self.wipe_key_form();
        self.wipe_words();
        self.dictation.test = None;
        self.leave_voice_engines();
    }

    /// The server is shown again: its models are looked at once more where their page is open.
    pub(super) fn dictation_returns(&mut self) {
        self.ask_models();
    }

    /// The screen of the same server takes the place of `old`: what was still being written down
    /// comes over, with the connection that writes it. A recording that had failed cannot: said.
    pub(super) fn take_over_dictation(&mut self, old: &mut Main) -> Option<&'static str> {
        self.dictation.next = self.dictation.next.max(old.dictation.next);
        self.dictation.behind = std::mem::take(&mut old.dictation.behind);
        // The files come over, so what the server calls them does.
        self.dictation.sent = std::mem::take(&mut old.dictation.sent);
        if let Some(words) = Self::key_left_behind(old) {
            self.notify(Notice::error(words));
        }
        self.dictation.told.append(&mut old.dictation.told);
        self.dictation.enable = old.dictation.enable.take();
        self.take_over_destination(old);
        let mut run = old.dictation.run.take()?;
        // What offered to try it again would press on nothing.
        if let Some(offer) = run.aimed.as_mut().and_then(field::Aimed::take_offer) {
            old.dismiss_notice(offer);
        }
        // A Send pressed before the new pairing does not go out on the new connection.
        let field_send = run.aimed.as_mut().is_some_and(field::Aimed::forget_send);
        if run.send.take().is_some() || field_send {
            self.notify(Notice::error("Not sent: the server was paired again."));
        }
        match run.phase {
            Phase::Transcribing => {
                // Another server writes it down: that connection is not the one that ends.
                let elsewhere = run.at.is_some() && run.raw.is_none();
                let old_server = std::mem::replace(&mut old.server, Server::Scripted(Vec::new()));
                let client = match old_server {
                    Server::Live(client) if !elsewhere => Some(client),
                    server => {
                        old.server = server;
                        None
                    }
                };
                self.dictation.behind.push(Behind { run, client });
                None
            }
            Phase::Failed { again: true, .. } => {
                // Another server keeps it to be tried again.
                if let Some(at) = run.at.take() {
                    self.ask_voice_at(Some(at), Ask::Cancel { number: run.number });
                }
                Some(
                    "The recording that was not written down was dropped: the server was paired \
                     again.",
                )
            }
            _ => None,
        }
    }

    /// What the replaced connections heard. True when something changed.
    pub(super) fn hear_behind(&mut self) -> bool {
        let mut events = Vec::new();
        for behind in &mut self.dictation.behind {
            if let Some(client) = &mut behind.client {
                events.extend(std::iter::from_fn(|| client.event()));
            }
        }
        let changed = !events.is_empty();
        for event in events {
            match event {
                Event::Voice { number, heard } => self.voice_heard(number, heard),
                event @ (Event::Sent { .. }
                | Event::NotSent { .. }
                | Event::Taken { .. }
                | Event::NotAnswered { .. }) => self.heard(event),
                _ => {}
            }
        }
        changed
    }

    /// An answer for a recording of a replaced connection. False when it is none of those.
    fn heard_behind(&mut self, number: u64, heard: &Heard) -> bool {
        let behind = &self.dictation.behind;
        let Some(at) = behind.iter().position(|one| one.run.number == number) else {
            return false;
        };
        if !matches!(
            heard,
            Heard::Transcript(_) | Heard::Cleaned(_) | Heard::Failed(_)
        ) {
            return true;
        }
        let Behind { mut run, client } = self.dictation.behind.remove(at);
        // It cannot be tried again from here, so the other server need not keep it.
        if let (Heard::Failed(failure), Some(at)) = (heard, run.at.take())
            && failure.again
        {
            self.ask_voice_at(Some(at), Ask::Cancel { number });
        }
        // One that was being cleaned when its connection was replaced.
        if let (Heard::Cleaned(Err(detail)), true) = (heard, run.raw.is_some()) {
            self.notify(Notice::error(cleanup_failed(detail)));
        }
        // One whose words were not there yet cannot be cleaned by the server it left: said.
        if let Heard::Transcript(words) = heard
            && !words.trim().is_empty()
            && let Some(clean) = run.clean.take()
            && self.dictation.device.cleanup
            && clean.grant == self.dictation.device.cleanup_grant
        {
            self.notify(Notice::error(cleanup_failed(
                "The server was paired again.",
            )));
        }
        let heard = match (heard, run.raw.take()) {
            (Heard::Cleaned(cleaned), Some(raw)) => {
                &Heard::Transcript(cleaned.clone().unwrap_or(raw))
            }
            _ => heard,
        };
        if let Some(client) = client {
            client.act(Action::Close);
            self.closing = Some(client);
        }
        let pane = self.pane_of(&run.thread).unwrap_or_else(|| self.pane());
        self.in_pane(pane, |main| match heard {
            Heard::Transcript(words) if run.note.is_some() => main.comment_dictated(run, words),
            Heard::Transcript(words) if run.aimed.is_some() => {
                // Never into `dictation.run`: another recording may be in it by now.
                if let Some(Run {
                    phase: Phase::Failed { message, .. },
                    ..
                }) = main.field_dictated(run, words)
                {
                    main.notify(Notice::error(message));
                }
            }
            Heard::Transcript(words) if !words.trim().is_empty() => {
                main.dictated_aside(&run, words);
                if run.left {
                    main.notify(Notice::error(LEFT));
                }
            }
            Heard::Failed(failure) => {
                let message = &failure.message;
                main.notify(Notice::error(format!("Voice input was lost: {message}")));
            }
            _ => {}
        });
        true
    }

    /// Runs in the pane whose thread the recording is of, if one shows it.
    pub(super) fn where_dictated<T>(&mut self, run: impl FnOnce(&mut Self) -> T) -> Option<T> {
        // A pull request's field is in the pane it was recorded in, while that one is there.
        let field = self.field_pane().filter(|pane| self.panes().contains(pane));
        let thread = self.dictation.thread();
        let pane = field.or_else(|| thread.and_then(|thread| self.pane_of(thread)));
        // The pane that is worked for is always there.
        let pane = pane.unwrap_or_else(|| self.pane());
        self.in_pane(pane, run)
    }

    pub(super) fn voice_heard(&mut self, number: u64, heard: Heard) {
        let Some(heard) = self.heard_for_guest(number, heard) else {
            return;
        };
        if self.heard_behind(number, &heard) {
            return;
        }
        self.where_dictated(|main| main.heard_voice(number, heard));
    }

    fn heard_voice(&mut self, number: u64, heard: Heard) {
        if self.model_test_heard(number, &heard) {
            return;
        }
        match heard {
            Heard::Models(models) => {
                // A look that failed takes no list away.
                let had = matches!(self.dictation.models, Some(Ok(_)));
                if number == self.dictation.models_asked && !(had && models.is_err()) {
                    self.models_listed(&models);
                    self.dictation.models = Some(models);
                }
                return;
            }
            Heard::Keyed(done) => {
                self.key_saved(number, done);
                return;
            }
            Heard::Changed(done) => {
                self.speech_model_changed(number, done);
                // What can be dictated with changed with it.
                self.ask_voice_again();
                return;
            }
            _ => {}
        }
        if let Heard::Offer(offer) = heard {
            if (self.dictation.asked.as_ref()).is_some_and(|(asked, ..)| *asked == number) {
                match offer {
                    Ok(offer) => {
                        self.dictation.offer = Some(offer);
                        self.dictation.problem = None;
                    }
                    Err(problem) => self.dictation.problem = Some(problem),
                }
            }
            return;
        }
        let now = self.time_noted();
        let Some(run) = &mut self.dictation.run else {
            return;
        };
        if run.number != number {
            return;
        }
        match heard {
            Heard::Offer(_) | Heard::Models(_) | Heard::Changed(_) | Heard::Keyed(_) => {}
            Heard::Partial {
                committed,
                tentative,
            } => {
                run.words.hear(&committed, &tentative, now);
                run.partial = Some((committed, tentative));
            }
            Heard::Transcript(transcript) => self.transcribed(transcript),
            Heard::Cleaned(cleaned) => self.cleaned(cleaned),
            Heard::Failed(failure) => {
                run.open = None;
                run.send = None;
                run.phase = Phase::Failed {
                    message: failure.message.clone(),
                    again: failure.again,
                };
                if run.aimed.is_some() {
                    self.field_dictation_failed(&failure.message);
                } else if let Some(note) = &mut run.note {
                    note.then = Then::Stay;
                    // No popover to say it, and none to try again from.
                    if self.dictating_comment().is_none() {
                        self.cancel_dictation();
                        let message = failure.message;
                        self.notify(Notice::error(format!("Voice input was lost: {message}")));
                    }
                }
            }
        }
    }

    /// The words are heard: to be cleaned first where the person had said so when the recording
    /// began and has not taken it back since. What goes with them is the draft of that moment,
    /// never what the field holds now.
    fn transcribed(&mut self, transcript: String) {
        let device = &self.dictation.device;
        let grant = device.cleanup.then_some(device.cleanup_grant);
        if let Some(run) = &mut self.dictation.run
            && !transcript.trim().is_empty()
            && let Some(clean) = run.clean.take()
            && grant == Some(clean.grant)
        {
            let draft = &run.captured_words;
            let body = cleanup_body(
                &transcript,
                &draft.text,
                (draft.start, draft.end),
                &clean.words,
                (clean.own, &clean.instructions),
                &clean.cue,
            );
            let number = run.number;
            run.open = None;
            run.phase = Phase::Transcribing;
            run.raw = Some(transcript);
            self.act(Action::Voice(Ask::Clean { number, body }));
            return;
        }
        self.dictated(&transcript);
    }

    fn cleaned(&mut self, cleaned: Result<String, String>) {
        let run = self.dictation.run.as_mut();
        let Some(raw) = run.and_then(|run| run.raw.take()) else {
            return;
        };
        match cleaned {
            Ok(text) => self.dictated(&text),
            Err(detail) => {
                self.notify(Notice::error(cleanup_failed(&detail)));
                self.dictated(&raw);
            }
        }
    }

    /// "Skip cleanup": the words go in as they were heard.
    pub fn skip_cleanup(&mut self) {
        // Pressed from another thread too: the words go to the pane that shows theirs.
        self.where_dictated(Self::skip_here);
    }

    fn skip_here(&mut self) {
        let Some(run) = self.dictation.run.as_mut() else {
            return;
        };
        let number = run.number;
        if let Some(raw) = run.raw.take() {
            // The request is given up, not only its answer.
            self.act(Action::Voice(Ask::Cancel { number }));
            self.dictated(&raw);
        }
    }

    /// Puts the words where the web app puts them.
    fn dictated(&mut self, transcript: &str) {
        let Some(mut run) = self.dictation.run.take() else {
            return;
        };
        // The words can only come after the recording; a server that answers before has none.
        run.open = None;
        if run.note.is_some() {
            self.comment_dictated(run, transcript);
            return;
        }
        if run.aimed.is_some() {
            self.dictation.run = self.field_dictated(run, transcript);
            return;
        }
        if transcript.trim().is_empty() {
            if run.send.take().is_some() || run.left {
                self.notify(Notice::error("Not sent: no speech was heard."));
            }
            run.phase = Phase::Silent { until: None };
            self.dictation.run = Some(run);
            return;
        }
        let here = self.thread_id() == Some(run.thread.as_str());
        // The recording went on after its thread was left, and the thread is in no list now.
        // The list does not say whether it was archived or deleted, so the words are kept for
        // it and the message holds them too. What this app deleted took its recording along.
        if !here && !self.has_thread(&run.thread) {
            self.dictated_aside(&run, transcript);
            let said = Notice::error(UNLISTED).text(transcript).stays();
            self.notify(said);
            return;
        }
        // Spoken into a queued message's edit that does not have the field now.
        if run.edit.is_some() && !(here && self.editing_queued() == run.edit.as_deref()) {
            self.dictated_aside(&run, transcript);
            if run.left {
                self.notify(Notice::error(LEFT));
            }
            return;
        }
        // An answer's words stay with their question, also where the pill asks another one now.
        if run.aim.asked.is_some() {
            if !(here && run.aim.asked == self.aim(true).asked) {
                self.dictated_aside(&run, transcript);
                return;
            }
            let (start, end) = self.answer_field.range();
            let text = self.answer_field.text.to_string();
            let current = Draft { text, start, end };
            let Some(change) = change(&run.captured, &current, transcript, "auto") else {
                self.answer_field.set_caret(current.text.len());
                self.answer_field.insert(&appended("", transcript));
                return;
            };
            let (from, to) = (change.replaced.start, change.replaced.end);
            self.answer_field.set_selection(from, to);
            self.answer_field.insert(&change.inserted);
            self.answer_field.set_selection(change.start, change.end);
            return;
        }
        // The thread's own words may stand beside the field: a queued message was taken up since.
        let in_field = here && self.editing_queued() == run.edit.as_deref();
        let (captured, current) = if in_field {
            let (start, end) = self.draft.range();
            let text = self.draft.text.to_string();
            (&run.captured, Draft { text, start, end })
        } else {
            let kept = if here {
                self.own_words_while_editing()
            } else {
                self.drafts.get(&run.thread).map(String::as_str)
            };
            let text = kept.unwrap_or_default().to_owned();
            let (start, end) = (text.len(), text.len());
            (&run.captured_words, Draft { text, start, end })
        };
        let Some(change) = change(captured, &current, transcript, "auto") else {
            run.send = None;
            run.phase = Phase::Failed {
                message: "The draft changed while voice input was running. The transcript was \
                          not added."
                    .to_owned(),
                again: false,
            };
            self.dictation.run = Some(run);
            return;
        };
        if in_field {
            // Only what was said goes in: the chips beside it stay.
            self.draft
                .set_selection(change.replaced.start, change.replaced.end);
            self.draft.insert(&change.inserted);
            self.draft.set_selection(change.start, change.end);
            if run.left {
                self.notify(Notice::error(LEFT));
            }
            self.dictation.send_now = run.send.map(|queue| Sending {
                recorded: false,
                queue,
                thread: run.thread,
                aim: run.aim,
            });
        } else {
            let mut words = current.text;
            words.replace_range(change.replaced, &change.inserted);
            if !here {
                self.drafts.insert(run.thread, words);
            } else if let Some(kept) = self.kept_while_editing() {
                *kept = words;
            }
            if run.left || run.send.is_some() {
                self.notify(Notice::error(LEFT));
            }
        }
    }

    /// Words whose place is not in the field now. They are never sent from here.
    fn dictated_aside(&mut self, run: &Run, transcript: &str) {
        if let Some(edit) = &run.edit {
            let add = |words: &str| appended(words, transcript);
            if !self.change_queued_edit(&run.thread, edit, add) {
                self.notify(Notice::error(EDIT_GONE));
            }
            return;
        }
        if let Some((request, question)) = &run.aim.asked
            && let Some(ask) = self.asks.get_mut(request)
            && !ask.responding
        {
            let answer = ask.answers.entry(question.clone()).or_default();
            answer.custom = appended(&answer.custom, transcript);
            return;
        }
        if self.thread_id() != Some(run.thread.as_str()) {
            let kept = self.drafts.entry(run.thread.clone()).or_default();
            *kept = appended(kept, transcript);
        } else {
            self.append_to_draft(transcript.trim());
        }
    }

    /// When the note of a silent recording goes.
    #[must_use]
    pub(super) fn dictation_changes_at(&self) -> Option<Millis> {
        let silent = match self.dictation.run.as_ref().map(|run| &run.phase) {
            Some(&Phase::Silent { until }) => until,
            _ => None,
        };
        let players = [
            self.mic_test_changes_at(),
            self.model_test_changes_at(),
            self.recording_player_changes_at(),
        ];
        silent
            .into_iter()
            .chain(players.into_iter().flatten())
            .min()
    }

    /// What happens by itself: sound is taken, the microphone closes when its button is out of
    /// sight, a dictated message goes, a note leaves. True when something changed.
    pub fn tick_dictation(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let forgot = self.forget_typed_key();
        let tested = self.tick_mic_test(now) | self.tick_model_test(now);
        self.field_pane_left();
        let listened = self.tick_recording_player(now);
        let changed = self.where_dictated(|main| main.dictation_tick(now, tx));
        forgot || tested || listened || changed.unwrap_or(false)
    }

    fn dictation_tick(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let mut changed = self.hear_permission();
        changed |= self.hear_microphone();
        changed |= self.end_a_long_recording();
        changed |= self.move_live_words(now, tx);
        // Nothing records that the open screen does not show.
        let opening = self.dictation.run.as_ref();
        let opening = opening.is_some_and(|run| run.permission.is_some());
        let shown = self.dictating().is_some() || self.dictating_comment().is_some();
        let unseen = self.settings_page().is_some() || self.page().is_some() || !shown;
        // One for a message field goes on: the pill at the top shows it (`dictating_away`).
        let goes_on = self.dictation.run.as_ref().is_some_and(Run::goes_on);
        let run = self.dictation.run.as_ref();
        if run.is_some_and(|run| run.aimed.is_some()) {
            // A pull request's field that is gone takes no words.
            let lost = (run.and_then(|run| run.aimed.as_ref())).is_some_and(|one| one.lost);
            if self.field_recording_hidden() && !lost && !self.field_server_was_left() {
                if !self.field_ends_kept() {
                    self.field_send_dropped("the field you were dictating into is gone.");
                    self.cancel_dictation();
                }
                changed = true;
            }
        } else if (self.is_recording() || opening) && unseen && !goes_on {
            self.finish_dictation();
            changed = true;
        }
        if let Some(send) = self.dictation.send_now.take() {
            let now = self.aim(false);
            let answered = |request| send.aim.approvals.contains(request);
            if self.thread_id() != Some(send.thread.as_str()) {
                self.notify(Notice::error(LEFT));
            // A message declines what waits, and the person has not seen what came since.
            } else if !now.approvals.iter().all(answered) {
                self.notify(Notice::error(ASKED));
            } else if self.holds_linked() {
                // Nor are a link's words sent, which may have come while the person spoke.
                self.notify(Notice::error(LINKED));
            } else if self.feedback_typed() {
                // The press came before these words did: what goes to OpenAI takes its own.
                let why = "Press Send again.";
                self.notify(Notice::warning("Feedback not sent").text(why));
            } else {
                self.send_as(tx, send.queue);
                self.waits_for_spoken_words();
            }
            changed = true;
        }
        if let Some(run) = &mut self.dictation.run
            && let Phase::Silent { until } = &mut run.phase
        {
            match until {
                None => *until = Some(now + QUIET),
                Some(until) if *until <= now => self.dictation.run = None,
                Some(_) => return changed,
            }
            changed = true;
        }
        changed
    }
}

/// `words` after what is there.
fn appended(there: &str, words: &str) -> String {
    let at = Draft {
        text: there.to_owned(),
        start: there.len(),
        end: there.len(),
    };
    let Some(change) = change(&at, &at, words, "auto") else {
        return at.text;
    };
    let mut text = at.text;
    text.replace_range(change.replaced, &change.inserted);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_still_written_go_over_when_the_server_is_paired_again() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        old.selected = Some("t".to_owned());
        let empty = Draft {
            text: String::new(),
            start: 0,
            end: 0,
        };
        old.dictation.next = 4;
        old.dictation.run = Some(Run {
            number: 4,
            at: None,
            thread: "t".to_owned(),
            name: None,
            way: Way::Server,
            aim: Aim {
                asked: None,
                approvals: Vec::new(),
            },
            permission: None,
            captured: empty.clone(),
            captured_words: empty,
            phase: Phase::Transcribing,
            open: None,
            partial: None,
            words: LiveWords::default(),
            line: Vec::new(),
            send: None,
            left: false,
            note: None,
            edit: None,
            aimed: None,
            clean: None,
            raw: None,
            audio: None,
        });
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        // A new recording cannot be taken for the old one.
        assert_eq!(new.dictation.number(), 5);
        new.voice_heard(5, Heard::Transcript("not these".to_owned()));
        new.voice_heard(4, Heard::Transcript("the words".to_owned()));
        assert_eq!(new.draft_words(), "the words");
    }

    #[test]
    fn a_recording_that_still_runs_when_the_server_is_paired_again_is_written_down() {
        let mut old = Main::new(Server::Scripted(Vec::new()));
        crate::dictation_scenes::able(&mut old, crate::dictation_scenes::microphone());
        old.selected = Some("t".to_owned());
        old.press_dictation();
        assert!(old.is_recording());
        let number = old.dictation.next;
        let mut new = Main::new(Server::Scripted(Vec::new()));
        new.take_over(old);
        assert!(!new.is_recording());
        new.voice_heard(number, Heard::Transcript("the words".to_owned()));
        assert_eq!(new.draft_words(), "the words");
    }
}
