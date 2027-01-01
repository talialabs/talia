//! The server's speech engine on Settings → Voice: its models and how it runs them
//! (`useVoiceModels`), and a model tried with one's own voice (`TranscriptionTest`).

use std::sync::{Arc, Mutex, PoisonError};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Action;
use talia_native_client::dictation::browser::Sort;
use talia_native_client::dictation::vocabulary::{Word, vocabulary};
use talia_native_client::dictation::{
    Ask, Capabilities, Capture, Heard, Model, ModelChange, Models, NO_ANSWER, Options, Way,
    project_words,
};
use talia_native_client::time::Millis;
use talia_native_parts::searched::Search;

use super::{App, Main, Notice, Open};
use crate::microphone::{Hear, Opened, REFUSED};

const INTERRUPTED: &str = "Voice recording was interrupted.";
/// How long a test records at most, in milliseconds.
const LONGEST: Millis = 60_000;

/// A model being tried: what was said to it is written under its row.
pub struct ModelTest {
    number: u64,
    /// The model that was chosen when it began.
    model: String,
    pub phase: TryPhase,
    open: Option<Open>,
    /// What a live transcription has so far: the sure part and the rest.
    partial: Option<(String, String)>,
    level: f32,
    /// When the microphone was first seen open.
    since: Option<Millis>,
    /// It was stopped for having lasted so long.
    cut: bool,
}

pub enum TryPhase {
    /// The system asks whether the app may record; nothing is open.
    Asking(Box<dyn Fn() -> Option<bool>>),
    /// The microphone is open.
    Recording,
    Transcribing,
    Done(String),
    Failed(String),
}

impl ModelTest {
    #[must_use]
    pub fn model(&self) -> &str {
        &self.model
    }

    #[must_use]
    pub fn partial(&self) -> Option<(&str, &str)> {
        let partial = self.partial.as_ref();
        partial.map(|(sure, rest)| (sure.as_str(), rest.as_str()))
    }

    /// It was stopped for having lasted so long.
    #[must_use]
    pub fn was_cut(&self) -> bool {
        self.cut
    }

    /// How loud it is, from 0 to 1.
    #[must_use]
    pub fn level(&self) -> f32 {
        self.level
    }
}

/// A change that has no answer yet.
struct Sent {
    number: u64,
    change: ModelChange,
    id: String,
}

/// What the person has asked the list of models for. Gone when the page is left.
#[derive(Default)]
pub struct Browser {
    search: TextEdit,
    /// The open list of languages.
    language_search: Search,
    /// None until the person has chosen: their own language is then taken.
    languages: Option<Vec<String>>,
    pub sort: Sort,
    pub downloaded_only: bool,
}

impl Browser {
    #[must_use]
    pub fn search(&self) -> &TextEdit {
        &self.search
    }

    #[must_use]
    pub fn language_search(&self) -> &Search {
        &self.language_search
    }
}

/// The primary codes of the languages the system's locale names, the first first.
fn system_languages() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|value| !value.is_empty())
        .filter_map(|value| {
            let code = value.split(['_', '-', '.', '@']).next()?.to_lowercase();
            (code.len() > 1 && code != "posix").then_some(code)
        })
        .take(1)
        .collect()
}

#[derive(Default)]
pub(super) struct State {
    browser: Browser,
    /// What the system says the person reads; asked once.
    preferred: Option<Vec<String>>,
    /// The path of a file that is on the server already, as typed.
    path: TextEdit,
    sent: Vec<Sent>,
    test: Option<ModelTest>,
    /// The models are being looked at, so the client may be looking again and again.
    watching: bool,
}

/// What a refusal of this change is a refusal of.
fn title(change: ModelChange) -> &'static str {
    match change {
        ModelChange::Download => "Could not download the model",
        ModelChange::Use => "Could not select the model",
        ModelChange::Cancel => "Could not cancel the download",
        ModelChange::Delete => "Could not delete the model",
        ModelChange::Link => "Could not use a model from that path",
        ModelChange::Unload => "Could not unload the model",
        ModelChange::Hardware => "Could not change transcription hardware",
        ModelChange::UnloadTimeout => "Could not change when the model unloads",
    }
}

impl App {
    /// What the search of the languages over `server`'s models writes.
    pub(crate) fn model_languages_search(&mut self, server: &str) -> &mut Search {
        self.search_on(server, |main| {
            Some(&mut main.dictation.engines.browser.language_search)
        })
    }
}

impl Main {
    /// The models are asked for under this number.
    pub(super) fn models_watched(&mut self, number: u64) {
        self.dictation.models_asked = number;
        self.dictation.engines.watching = true;
        self.act(Action::Voice(Ask::Models { number }));
    }

    /// The page is left: nothing is looked at again, and nothing records.
    pub fn leave_voice_engines(&mut self) {
        self.close_model_test();
        self.dictation.advanced = false;
        self.dictation.engines.browser = Browser::default();
        if std::mem::take(&mut self.dictation.engines.watching) {
            self.dictation.models_asked = 0;
            self.act(Action::Voice(Ask::ModelsUnseen));
        }
    }

    fn listed_models(&self) -> &[Model] {
        match self.speech_models() {
            Some(Ok(listed)) => &listed.models,
            _ => &[],
        }
    }

    /// The model this app asked to fetch.
    #[must_use]
    pub fn model_requested(&self) -> Option<&str> {
        let mut sent = self.dictation.engines.sent.iter();
        let found = sent.find(|one| one.change == ModelChange::Download);
        found.map(|one| one.id.as_str())
    }

    /// Nothing is to be changed now: a change or a download runs, or this session may not write
    /// the settings (`controlsDisabled`).
    #[must_use]
    pub fn speech_controls_off(&self) -> bool {
        !self.may_write_settings()
            || !self.dictation.engines.sent.is_empty()
            || self.listed_models().iter().any(Model::is_coming)
    }

    /// A download can be stopped while nothing else is being changed.
    #[must_use]
    pub fn speech_cancel_off(&self) -> bool {
        let sent = self.dictation.engines.sent.iter();
        !self.may_write_settings() || { sent }.any(|one| one.change != ModelChange::Download)
    }

    /// Asks the server to change a model or how it runs them. Nothing while another change runs.
    pub fn change_speech_model(&mut self, change: ModelChange, id: &str) {
        let off = if change == ModelChange::Cancel {
            self.speech_cancel_off()
        } else {
            self.speech_controls_off()
        };
        if off {
            return;
        }
        self.dictation.deleting = None;
        let number = self.dictation.number();
        let watched = self.dictation.models_asked;
        let id = id.to_owned();
        self.dictation.engines.sent.push(Sent {
            number,
            change,
            id: id.clone(),
        });
        self.act(Action::Voice(Ask::Model {
            number,
            watched,
            change,
            id,
        }));
    }

    /// The answer to a change.
    pub(super) fn speech_model_changed(&mut self, number: u64, done: Result<(), String>) {
        let engines = &mut self.dictation.engines;
        let at = engines.sent.iter().position(|one| one.number == number);
        let sent = at.map(|at| engines.sent.remove(at));
        match (done, sent) {
            (Err(why), sent) => {
                let notice = match sent {
                    Some(sent) if why != NO_ANSWER => Notice::error(title(sent.change)).text(why),
                    _ => Notice::error(why),
                };
                self.notify(notice);
            }
            (Ok(()), Some(sent)) if sent.change == ModelChange::Link => {
                // Not what was typed since.
                if self.dictation.engines.path.text.trim() == sent.id {
                    self.dictation.engines.path.replace_text("");
                }
            }
            _ => {}
        }
    }

    #[must_use]
    pub fn model_browser(&self) -> &Browser {
        &self.dictation.engines.browser
    }

    pub fn model_search_mut(&mut self) -> &mut TextEdit {
        &mut self.dictation.engines.browser.search
    }

    pub(super) fn close_model_languages(&mut self) {
        self.dictation.engines.browser.language_search.close();
    }

    pub fn clear_model_search(&mut self) {
        self.dictation.engines.browser.search.replace_text("");
    }

    /// The person's own languages, for what is offered first.
    #[must_use]
    pub fn preferred_languages(&self) -> Vec<String> {
        let kept = self.dictation.engines.preferred.clone();
        kept.unwrap_or_else(system_languages)
    }

    pub fn set_preferred_languages(&mut self, languages: Vec<String>) {
        self.dictation.engines.preferred = Some(languages);
    }

    /// The languages the models are chosen by.
    #[must_use]
    pub fn model_languages(&self, models: &[Model]) -> Vec<String> {
        if let Some(chosen) = &self.dictation.engines.browser.languages {
            return chosen.clone();
        }
        let spoken = |code: &String| models.iter().any(|one| one.languages.contains(code));
        let own = self.preferred_languages().into_iter().find(spoken);
        own.into_iter().collect()
    }

    /// Adds or takes away one language of the filter; none is "All languages".
    pub fn choose_model_language(&mut self, code: Option<&str>) {
        let mut chosen = self.model_languages(self.listed_models());
        match code {
            None => chosen.clear(),
            Some(code) => match chosen.iter().position(|one| one == code) {
                Some(at) => {
                    chosen.remove(at);
                }
                None => chosen.push(code.to_owned()),
            },
        }
        self.dictation.engines.browser.languages = Some(chosen);
    }

    pub fn sort_models(&mut self, sort: Sort) {
        self.dictation.engines.browser.sort = sort;
    }

    pub fn toggle_downloaded_only(&mut self) {
        let browser = &mut self.dictation.engines.browser;
        browser.downloaded_only = !browser.downloaded_only;
    }

    #[must_use]
    pub fn model_path(&self) -> &TextEdit {
        &self.dictation.engines.path
    }

    pub fn model_path_mut(&mut self) -> &mut TextEdit {
        &mut self.dictation.engines.path
    }

    /// Whether the typed path can be sent.
    #[must_use]
    pub fn can_link_models(&self) -> bool {
        let path = self.dictation.engines.path.text.trim();
        !path.is_empty() && path.encode_utf16().count() <= 4096 && !self.speech_controls_off()
    }

    /// "Use existing".
    pub fn link_speech_models(&mut self) {
        if self.can_link_models() {
            let path = self.dictation.engines.path.text.trim().to_owned();
            self.change_speech_model(ModelChange::Link, &path);
        }
    }

    #[must_use]
    pub fn model_test(&self) -> Option<&ModelTest> {
        self.dictation.engines.test.as_ref()
    }

    /// The models as the server has them now: a test of one that is not chosen any more ends.
    pub(super) fn models_listed(&mut self, models: &Result<Models, String>) {
        let Ok(listed) = models else {
            return;
        };
        let Some(test) = &self.dictation.engines.test else {
            return;
        };
        let chosen = listed
            .models
            .iter()
            .any(|one| one.id == test.model && one.active && one.state == "installed");
        if !chosen {
            self.close_model_test();
        }
    }

    /// "Test model": records until it is stopped, and writes it down with the server's model.
    pub fn test_speech_model(&mut self, model: &str) {
        if self.dictation.source.is_none() {
            return;
        }
        // One thing records at a time.
        if self.is_recording() {
            self.finish_dictation();
        }
        self.discard_mic_test();
        self.close_model_test();
        let number = self.dictation.number();
        self.dictation.engines.test = Some(ModelTest {
            number,
            model: model.to_owned(),
            phase: TryPhase::Recording,
            open: None,
            partial: None,
            level: 0.0,
            since: None,
            cut: false,
        });
        self.open_model_test();
    }

    fn open_model_test(&mut self) {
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
        let Some(test) = &mut self.dictation.engines.test else {
            return;
        };
        let recording = match opened {
            Ok(Opened::Recording(recording)) => recording,
            Ok(Opened::Asking(answer)) => {
                test.phase = TryPhase::Asking(answer);
                return;
            }
            Err(message) => {
                test.phase = TryPhase::Failed(message);
                return;
            }
        };
        test.phase = TryPhase::Recording;
        test.open = Some(Open {
            sound,
            capture: Capture::new(recording.rate),
            recording,
        });
        let number = test.number;
        let config = self.settings.config().value();
        let row = self.thread_row();
        let project = row.map_or("", |row| row.project_id.as_str());
        let shared = project_words(config, project);
        let shared: Vec<Word> = serde_json::from_value(shared.into()).unwrap_or_default();
        let device = &self.dictation.device;
        let title = row.map_or("", |row| row.project.as_str());
        let (words, hints) = vocabulary(&shared, &device.words, &["", title]);
        let words: Vec<Value> = words
            .iter()
            .filter_map(|word| serde_json::to_value(word).ok())
            .collect();
        let options = Options {
            language: device.language.clone(),
            words,
            hints,
            translate: device.translate,
            remove_fillers: device.remove_fillers,
            silence_filtering: device.silence_filtering,
            // Cleanup is skipped, so that it shows what the model heard.
            cue: String::new(),
            after_only: !device.streaming,
        };
        let pcm16 = Capabilities::read(config).pcm16;
        self.act(Action::Voice(Ask::Start {
            number,
            way: Way::Server,
            options,
            pcm16,
        }));
    }

    /// Takes what the microphone has heard. True when what is shown changed.
    fn hear_model_test(&mut self) -> bool {
        let Some(test) = &mut self.dictation.engines.test else {
            return false;
        };
        let Some(open) = &mut test.open else {
            return false;
        };
        let broke_off = (open.recording.lost)();
        let samples =
            std::mem::take(&mut *open.sound.lock().unwrap_or_else(PoisonError::into_inner));
        let heard = open.capture.push(&samples, 1);
        if let Some(level) = heard.levels.last() {
            test.level = *level;
        }
        let number = test.number;
        if broke_off {
            test.open = None;
            test.phase = TryPhase::Failed(INTERRUPTED.to_owned());
            self.act(Action::Voice(Ask::Cancel { number }));
            return true;
        }
        let changed = !heard.levels.is_empty();
        for chunk in heard.chunks {
            let samples = chunk.into();
            self.act(Action::Voice(Ask::Audio { number, samples }));
        }
        changed
    }

    /// Closes the microphone and asks for the words.
    pub fn finish_model_test(&mut self) {
        self.hear_model_test();
        let Some(test) = &mut self.dictation.engines.test else {
            return;
        };
        let Some(mut open) = test.open.take() else {
            return;
        };
        test.phase = TryPhase::Transcribing;
        let number = test.number;
        for chunk in open.capture.finish() {
            let samples = chunk.into();
            self.act(Action::Voice(Ask::Audio { number, samples }));
        }
        self.act(Action::Voice(Ask::Finish { number }));
    }

    /// Closes the box, and the microphone with it.
    pub fn close_model_test(&mut self) {
        let Some(test) = self.dictation.engines.test.take() else {
            return;
        };
        if !matches!(test.phase, TryPhase::Done(_) | TryPhase::Failed(_)) {
            self.act(Action::Voice(Ask::Cancel {
                number: test.number,
            }));
        }
    }

    /// Whether this was of the model's test.
    pub(super) fn model_test_heard(&mut self, number: u64, heard: &Heard) -> bool {
        let test = self.dictation.engines.test.as_mut();
        let Some(test) = test.filter(|test| test.number == number) else {
            return false;
        };
        match heard {
            Heard::Partial {
                committed,
                tentative,
            } => test.partial = Some((committed.clone(), tentative.clone())),
            Heard::Transcript(words) => {
                test.phase = TryPhase::Done(words.trim().to_owned());
                test.partial = None;
                test.open = None;
                // The model is in memory now.
                self.ask_models();
            }
            Heard::Failed(failure) => {
                test.phase = TryPhase::Failed(failure.message.clone());
                test.partial = None;
                test.open = None;
                // The recording is not kept for another try.
                self.act(Action::Voice(Ask::Cancel { number }));
            }
            _ => return false,
        }
        true
    }

    /// When a running test is stopped by itself.
    pub(super) fn model_test_changes_at(&self) -> Option<Millis> {
        let test = self.dictation.engines.test.as_ref()?;
        test.open.as_ref()?;
        Some(test.since.map_or(0, |since| since + LONGEST))
    }

    /// True when something changed.
    pub(super) fn tick_model_test(&mut self, now: Millis) -> bool {
        if self.dictation.engines.test.is_none() {
            return false;
        }
        // The microphone is open only while its row is looked at.
        if !self.voice_looked_at() {
            self.close_model_test();
            return true;
        }
        if let Some(ModelTest {
            phase: TryPhase::Asking(answer),
            ..
        }) = &self.dictation.engines.test
        {
            let Some(granted) = answer() else {
                return false;
            };
            if granted {
                self.open_model_test();
            } else if let Some(test) = &mut self.dictation.engines.test {
                test.phase = TryPhase::Failed(REFUSED.to_owned());
            }
            return true;
        }
        if let Some(test) = &mut self.dictation.engines.test
            && test.open.is_some()
            && now - *test.since.get_or_insert(now) >= LONGEST
        {
            test.cut = true;
            self.finish_model_test();
            return true;
        }
        self.hear_model_test()
    }
}
