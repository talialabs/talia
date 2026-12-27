//! "Raw audio": what the microphone hears goes with the message as a file, to the thread's server
//! and to no transcription service, and leaves it again when the person throws it away. The
//! microphone is made up and counts how often it is open.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

use rune::{Env, Key, KeyEvent, Runtime, Waker};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::dictation::{Microphone, Voice};
use talia_native::app::settings::Page;
use talia_native::dictation_scenes::{self, asked};
use talia_native::microphone::{Opened, Recording};
use talia_native::speaker::{Playing, Speaker};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::dictation::Ask;
use talia_native_client::events::Author;
use talia_native_client::places::files::{File, Upload};
use talia_native_client::read_aloud::Settings;
use talia_native_client::thread::{Item, Kind, Status, ThreadView};
use talia_native_client::{Action, Event, Refusal, Store};

use crate::attached_words::words;
use crate::keyboard::letter;
use crate::settle;
use crate::window::{actions, main_of, toasted};

const TOLD: &str = "This model accepts audio. You can turn on raw audio in Voice settings.";

#[derive(Default, Clone)]
pub(crate) struct Mic {
    pub(crate) open: Rc<Cell<u32>>,
    /// The system has to ask first; what the person said, once they have.
    asks: Rc<Cell<bool>>,
    allowed: Rc<Cell<Option<bool>>>,
}

struct Guard(Rc<Cell<u32>>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl Mic {
    fn microphone(&self) -> Microphone {
        let mic = self.clone();
        Rc::new(move |_, mut hear, _| {
            if mic.asks.get() && mic.allowed.get().is_none() {
                let allowed = Rc::clone(&mic.allowed);
                return Ok(Opened::Asking(Box::new(move || allowed.get())));
            }
            mic.open.set(mic.open.get() + 1);
            hear(&dictation_scenes::voice());
            let guard = Guard(Rc::clone(&mic.open));
            Ok(Opened::Recording(Recording {
                rate: 16_000,
                lost: Box::new(move || {
                    let _open = &guard;
                    false
                }),
            }))
        })
    }
}

/// The server's configuration, in which the open thread's model hears or does not.
fn model_that(runtime: &mut Runtime<App>, hears: bool) {
    let main = runtime.state.main_mut().expect("the main screen");
    let chosen = main.selection().expect("a model").into_owned();
    let mut config = dictation_scenes::config();
    let providers = config["providers"].as_array_mut().expect("providers");
    providers.retain(|one| one["instanceId"] != chosen.instance_id.as_str());
    providers.push(json!({
        "instanceId": chosen.instance_id, "driver": "codex", "enabled": true, "installed": true,
        "models": [{"slug": chosen.model, "name": "Listener", "supportsAudioInput": hears}],
    }));
    config["environment"]["environmentId"] = json!("env");
    main.set_config(&config);
    settle(runtime);
}

/// A made-up microphone and a transcription service for the screen that is shown.
pub(crate) fn armed(runtime: &mut Runtime<App>) -> Mic {
    let mic = Mic::default();
    let main = runtime.state.main_mut().expect("the main screen");
    let openai =
        talia_native_client::dictation::Chosen::Way(talia_native_client::dictation::Way::Cloud(
            talia_native_client::dictation::Provider::Openai,
        ));
    main.dictation.set_up(Some(mic.microphone()), false, openai);
    settle(runtime);
    mic
}

/// A thread whose model hears, with a microphone and a transcription service.
fn ready() -> (Runtime<App>, Mic) {
    ready_at(|| scenes::NOW)
}

fn ready_at(clock: fn() -> i64) -> (Runtime<App>, Mic) {
    // A folder of each test's own: the switch is kept there.
    static FOLDERS: AtomicU32 = AtomicU32::new(0);
    let at = FOLDERS.fetch_add(1, Ordering::Relaxed);
    let name = format!("talia-raw-audio-{}-{at}", std::process::id());
    let store = Store::new(std::env::temp_dir().join(name));
    let host = host_with(store, clock);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    dictation_scenes::ready(&mut runtime.state, false);
    let mic = armed(&mut runtime);
    model_that(&mut runtime, true);
    (runtime, mic)
}

fn woken(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    let seen = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(seen));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
    woken(runtime);
}

/// Settings, Voice, "Raw audio".
fn switch(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    settle(runtime);
    click(runtime, "voice-raw-audio");
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .close_settings();
    settle(runtime);
}

fn label(runtime: &Runtime<App>) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some("dictate"))?;
    element.label.clone()
}

fn files(runtime: &Runtime<App>) -> &[File] {
    main_of(runtime).files()
}

/// The calls of this method: number and payload.
fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn uploads(runtime: &Runtime<App>) -> Vec<u64> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Upload { number, .. } => Some(*number),
            _ => None,
        })
        .collect()
}

fn deleted(runtime: &Runtime<App>) -> Vec<String> {
    calls(runtime, "attachments.delete")
        .iter()
        .map(|(_, payload)| payload["attachmentId"].as_str().unwrap_or("").to_owned())
        .collect()
}

fn answered(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
    woken(runtime);
}

/// The server says where the last asked file goes, as `id`.
fn named(runtime: &mut Runtime<App>, id: &str) {
    let ask = calls(runtime, "attachments.createUploadUrl").pop();
    let address = json!({"attachmentId": id, "relativeUrl": "/api/attachments/upload/t.s"});
    answered(runtime, ask.expect("asked where to send it").0, Ok(address));
}

fn arrived(runtime: &mut Runtime<App>) {
    let upload = *uploads(runtime).last().expect("an upload");
    answered(runtime, upload, Ok(Value::Null));
}

fn record(runtime: &mut Runtime<App>) {
    click(runtime, "dictate");
    click(runtime, "dictate");
}

/// What was asked of a transcription service for a recording.
fn transcriptions(runtime: &Runtime<App>) -> usize {
    let asks = asked(main_of(runtime));
    asks.iter()
        .filter(|ask| !matches!(ask, Ask::Offer { .. } | Ask::Models { .. }))
        .count()
}

fn sent_files(runtime: &Runtime<App>) -> Vec<Vec<String>> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Send { message, .. } => {
                Some(message.files.iter().map(|one| one.name.clone()).collect())
            }
            _ => None,
        })
        .collect()
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
    woken(runtime);
}

#[test]
fn the_recording_is_attached_as_a_file_and_no_service_hears_it() {
    let (mut runtime, mic) = ready();
    switch(&mut runtime);
    assert_eq!(label(&runtime).as_deref(), Some("Record audio"));
    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 1);
    assert_eq!(label(&runtime).as_deref(), Some("Stop voice input"));
    assert!(files(&runtime).is_empty());
    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 0);

    let [file] = files(&runtime) else {
        panic!("one file");
    };
    assert_eq!(file.name, format!("recording-{}.wav", scenes::NOW));
    assert_eq!(file.mime, "audio/wav");
    assert_eq!(&file.bytes[..4], b"RIFF");
    assert_eq!(file.bytes.len(), 44 + 2 * dictation_scenes::voice().len());
    assert_eq!(calls(&runtime, "attachments.createUploadUrl").len(), 1);
    assert_eq!(transcriptions(&runtime), 0);
    assert_eq!(words(&runtime), "<Voice> ");
}

#[test]
fn it_is_written_down_until_the_switch_is_on_and_the_hint_says_so_once() {
    let (mut runtime, mic) = ready();
    assert_eq!(label(&runtime).as_deref(), Some("Start voice input"));
    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 1);
    assert_eq!(toasted(&runtime).map(|one| one.0).as_deref(), Some(TOLD));
    assert!(matches!(
        asked(main_of(&runtime)).last(),
        Some(Ask::Audio { .. } | Ask::Start { .. })
    ));
    key(&mut runtime, Key::Escape);
    let main = runtime.state.main_mut().expect("the main screen");
    assert_eq!(main.voice_device().raw_audio, Some(false));
    assert!(!main.attaches_audio());
}

#[test]
fn a_model_that_does_not_hear_gets_words_with_the_switch_on() {
    let (mut runtime, _) = ready();
    switch(&mut runtime);
    model_that(&mut runtime, false);
    assert_eq!(label(&runtime).as_deref(), Some("Start voice input"));
    click(&mut runtime, "dictate");
    assert!(
        asked(main_of(&runtime))
            .iter()
            .any(|ask| matches!(ask, Ask::Start { .. }))
    );
    assert!(files(&runtime).is_empty());
}

#[test]
fn escape_throws_the_sound_away() {
    let (mut runtime, mic) = ready();
    switch(&mut runtime);
    click(&mut runtime, "dictate");
    key(&mut runtime, Key::Escape);
    assert_eq!(mic.open.get(), 0);
    assert!(files(&runtime).is_empty());
    assert!(calls(&runtime, "attachments.createUploadUrl").is_empty());
}

#[test]
fn switched_off_while_the_system_asks_nothing_is_recorded() {
    let (mut runtime, mic) = ready();
    switch(&mut runtime);
    mic.asks.set(true);
    click(&mut runtime, "dictate");
    runtime.update(|app, _| app.choose_voice_device(|device| device.raw_audio = Some(false)));
    mic.allowed.set(Some(true));
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(files(&runtime).is_empty());
    assert_eq!(transcriptions(&runtime), 0);
}

#[test]
fn a_removed_recording_is_deleted_on_the_server() {
    let (mut runtime, _) = ready();
    switch(&mut runtime);
    record(&mut runtime);
    named(&mut runtime, "a1");
    arrived(&mut runtime);
    assert!(deleted(&runtime).is_empty());
    let tag = files(&runtime)[0].tag;
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.remove_file(&thread, tag);
    settle(&mut runtime);
    assert!(files(&runtime).is_empty());
    assert_eq!(deleted(&runtime), ["a1"]);
    // One that did not happen says nothing: eight files removed offline would be eight
    // notices, and the server throws such an upload away after a day.
    let ask = calls(&runtime, "attachments.delete")[0].0;
    let lost = Refusal {
        tag: String::new(),
        text: "Not connected.".to_owned(),
    };
    answered(&mut runtime, ask, Err(lost));
    assert_eq!(toasted(&runtime), None);
}

#[test]
fn removed_before_it_has_an_address_its_sound_is_never_sent() {
    let (mut runtime, _) = ready();
    switch(&mut runtime);
    record(&mut runtime);
    let tag = files(&runtime)[0].tag;
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.remove_file(&thread, tag);
    settle(&mut runtime);
    named(&mut runtime, "a2");
    assert!(uploads(&runtime).is_empty());
    assert_eq!(deleted(&runtime), ["a2"]);
}

#[test]
fn removed_while_it_goes_up_it_is_deleted_again_when_it_has_arrived() {
    let (mut runtime, _) = ready();
    switch(&mut runtime);
    record(&mut runtime);
    named(&mut runtime, "a3");
    let tag = files(&runtime)[0].tag;
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.remove_file(&thread, tag);
    settle(&mut runtime);
    assert_eq!(deleted(&runtime), ["a3"]);
    arrived(&mut runtime);
    assert_eq!(deleted(&runtime), ["a3", "a3"]);
}

#[test]
fn a_removed_file_of_another_kind_is_deleted_too() {
    let (mut runtime, _) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.attach_file("notes.txt", b"the lamp".to_vec());
    settle(&mut runtime);
    named(&mut runtime, "n1");
    arrived(&mut runtime);
    let tag = files(&runtime)[0].tag;
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.remove_file(&thread, tag);
    settle(&mut runtime);
    assert_eq!(deleted(&runtime).len(), 1);
}

#[test]
fn send_while_it_records_sends_the_message_with_the_file() {
    let (mut runtime, mic) = ready();
    switch(&mut runtime);
    click(&mut runtime, "message");
    click(&mut runtime, "dictate");
    key(&mut runtime, Key::Enter);
    assert_eq!(mic.open.get(), 0);
    assert!(sent_files(&runtime).is_empty());
    named(&mut runtime, "a4");
    arrived(&mut runtime);
    let sent = sent_files(&runtime);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0], [format!("recording-{}.wav", scenes::NOW)]);
    // It is the message's now.
    assert!(deleted(&runtime).is_empty());
}

#[test]
fn a_thrown_away_draft_keeps_the_servers_copy_only_while_it_can_come_back() {
    let (mut runtime, _) = ready();
    switch(&mut runtime);
    record(&mut runtime);
    named(&mut runtime, "a5");
    arrived(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.discard_draft(&thread);
    settle(&mut runtime);
    woken(&mut runtime);
    assert!(files(&runtime).is_empty());
    assert!(deleted(&runtime).is_empty());
    // A second draft of the thread is thrown away: the first cannot come back any more.
    record(&mut runtime);
    named(&mut runtime, "a6");
    arrived(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.discard_draft(&thread);
    settle(&mut runtime);
    assert_eq!(deleted(&runtime), ["a5"]);
}

#[test]
fn leaving_the_thread_leaves_the_recording_with_it() {
    let (mut runtime, mic) = ready();
    switch(&mut runtime);
    let main = main_of(&runtime);
    let first = main.thread_id().expect("a thread").to_owned();
    let second = main.view.shell.threads.iter().find(|one| one.id != first);
    let second = second.expect("another").id.clone();
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(&second);
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(files(&runtime).is_empty());
    assert_eq!(main_of(&runtime).files_for(&first).len(), 1);
}

#[test]
fn a_draft_thrown_away_while_it_records_records_nothing() {
    let (mut runtime, mic) = ready();
    switch(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.draft.replace_text("never mind");
    settle(&mut runtime);
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    main.discard_draft(&thread);
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(files(&runtime).is_empty());
    assert!(calls(&runtime, "attachments.createUploadUrl").is_empty());
}

#[test]
fn an_upload_tried_again_leaves_no_earlier_copy() {
    let (mut runtime, _) = ready();
    switch(&mut runtime);
    record(&mut runtime);
    named(&mut runtime, "a7");
    let upload = *uploads(&runtime).last().expect("an upload");
    let lost = Refusal {
        tag: String::new(),
        text: "Upload failed.".to_owned(),
    };
    answered(&mut runtime, upload, Err(lost));
    let tag = files(&runtime)[0].tag;
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.retry_file(&thread, tag);
    settle(&mut runtime);
    named(&mut runtime, "a8");
    assert_eq!(deleted(&runtime), ["a7"]);
}

/// A made-up speaker: what was asked of its players, and what they are made to answer.
#[derive(Default)]
struct Ear {
    log: RefCell<Vec<String>>,
    heard: Cell<f32>,
    done: RefCell<Option<Result<(), String>>>,
    broken: Cell<bool>,
}

impl Ear {
    fn say(&self, what: impl Into<String>) {
        self.log.borrow_mut().push(what.into());
    }

    fn told(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.borrow_mut())
    }
}

struct Standin(Rc<Ear>);

impl Speaker for Standin {
    fn recording(&self, wav: &[u8], _: f32, _: Option<Waker>) -> Result<Box<dyn Playing>, String> {
        if self.0.broken.get() {
            return Err("no".to_owned());
        }
        self.0.say(format!("recording of {} bytes", wav.len()));
        Ok(Box::new(Standin(Rc::clone(&self.0))))
    }

    fn voice(&self, _: &str, _: &Settings, _: Option<Waker>) -> Result<Box<dyn Playing>, String> {
        Err("no voice".to_owned())
    }

    fn voices(&self) -> Vec<(String, String)> {
        Vec::new()
    }
}

impl Playing for Standin {
    fn play(&mut self) {
        self.0.say("play");
    }

    fn pause(&mut self) {
        self.0.say("pause");
    }

    fn set_rate(&mut self, _: f32) -> bool {
        false
    }

    fn ended(&mut self) -> Option<Result<(), String>> {
        self.0.done.take()
    }

    fn heard(&self) -> f32 {
        self.0.heard.get()
    }

    fn seek(&mut self, seconds: f32) {
        self.0.say(format!("seek {seconds}"));
    }
}

impl Drop for Standin {
    fn drop(&mut self) {
        // The speaker itself holds one more than its players.
        if Rc::strong_count(&self.0) > 2 {
            self.0.say("silent");
        }
    }
}

/// A recording of one second in the message of a thread, and a speaker to hear it with.
fn recorded() -> (Runtime<App>, u64, Rc<Ear>) {
    let (mut runtime, _) = ready();
    let ear = Rc::new(Ear::default());
    let main = runtime.state.main_mut().expect("the main screen");
    let speaker: Rc<dyn Speaker> = Rc::new(Standin(Rc::clone(&ear)));
    main.dictation.set_speaker(Some(speaker));
    switch(&mut runtime);
    record(&mut runtime);
    let tag = files(&runtime)[0].tag;
    (runtime, tag, ear)
}

fn element(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    Some(element.label.clone().unwrap_or_default())
}

fn position(runtime: &Runtime<App>, tag: u64) -> f32 {
    main_of(runtime)
        .recording_chip(&Voice::Attached(tag))
        .position
}

#[test]
fn the_chip_of_a_recording_plays_it_and_shows_where_it_is() {
    let (mut runtime, tag, ear) = recorded();
    let play = format!("play-recording-{tag}");
    assert_eq!(element(&runtime, &play).as_deref(), Some("Play recording"));
    let discard = element(&runtime, &format!("remove-file-{tag}"));
    assert_eq!(discard.as_deref(), Some("Discard recording"));
    assert!(ear.told().is_empty());

    click(&mut runtime, &play);
    assert_eq!(ear.told(), ["recording of 32044 bytes", "seek 0", "play"]);
    assert_eq!(element(&runtime, &play).as_deref(), Some("Pause recording"));
    ear.heard.set(0.4);
    woken(&mut runtime);
    assert!((position(&runtime, tag) - 0.4).abs() < 0.001);
    click(&mut runtime, &play);
    assert_eq!(ear.told(), ["pause"]);
    // It goes on from where it was.
    click(&mut runtime, &play);
    assert_eq!(ear.told(), ["seek 0.4", "play"]);
    // Heard to the end, it shows the start and plays from there.
    *ear.done.borrow_mut() = Some(Ok(()));
    woken(&mut runtime);
    assert!(position(&runtime, tag).abs() < 0.001);
    assert_eq!(element(&runtime, &play).as_deref(), Some("Play recording"));
    click(&mut runtime, &play);
    assert_eq!(ear.told(), ["seek 0", "play"]);
}

#[test]
fn the_waveform_moves_in_a_recording() {
    let (mut runtime, tag, ear) = recorded();
    let bar = format!("recording-position-{tag}");
    assert!(element(&runtime, &bar).is_some());
    // Pressed in its middle, before anything plays.
    click(&mut runtime, &bar);
    let at = position(&runtime, tag);
    assert!((at - 0.5).abs() < 0.05, "{at}");
    assert!(ear.told().is_empty());
    key(&mut runtime, Key::Left);
    assert!(position(&runtime, tag).abs() < 0.001);
    click(&mut runtime, &bar);
    click(&mut runtime, &format!("play-recording-{tag}"));
    assert_eq!(ear.told()[1], format!("seek {at}"));
}

#[test]
fn a_recording_that_cannot_be_played_says_so_and_can_be_tried_again() {
    let (mut runtime, tag, ear) = recorded();
    let play = format!("play-recording-{tag}");
    ear.broken.set(true);
    click(&mut runtime, &play);
    let said = element(&runtime, &play).expect("the button");
    assert_eq!(said, "Audio unavailable. Open the file or retry playback.");
    ear.broken.set(false);
    click(&mut runtime, &play);
    assert_eq!(element(&runtime, &play).as_deref(), Some("Pause recording"));
}

#[test]
fn the_player_is_silent_when_its_chip_is_gone() {
    let (mut runtime, tag, ear) = recorded();
    let play = format!("play-recording-{tag}");
    click(&mut runtime, &play);
    ear.told();
    click(&mut runtime, &format!("remove-file-{tag}"));
    assert_eq!(ear.told(), ["silent"]);
    assert!(files(&runtime).is_empty());

    let (mut runtime, tag, ear) = recorded();
    click(&mut runtime, &format!("play-recording-{tag}"));
    ear.told();
    let main = main_of(&runtime);
    let first = main.thread_id().expect("a thread");
    let second = main.view.shell.threads.iter().find(|one| one.id != first);
    let second = second.expect("another").id.clone();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(&second);
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(ear.told(), ["silent"]);
}

#[test]
fn another_file_has_no_player() {
    let (mut runtime, _) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.attach_file_to(&thread, "song.wav", vec![0; 3_244]);
    settle(&mut runtime);
    let tag = files(&runtime)[0].tag;
    assert!(element(&runtime, &format!("play-recording-{tag}")).is_none());
    assert_eq!(words(&runtime), "<song.wav> ");
}

#[test]
fn a_queued_message_being_edited_gets_no_recording() {
    let (mut runtime, mic) = ready();
    let queue = crate::scene("queue");
    let queued = main_of(&queue).thread().expect("a thread").queued.clone();
    let run = queued[1].run.clone();
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.view.thread.as_mut().expect("a thread");
    Arc::make_mut(thread).queued = queued;
    let thread = main.thread_id().expect("a thread").to_owned();
    settle(&mut runtime);
    switch(&mut runtime);
    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 1);

    // The edit starts: the recording ends into the thread's own message, and it is said.
    let main = runtime.state.main_mut().expect("the main screen");
    main.edit_queued(&run);
    settle(&mut runtime);
    woken(&mut runtime);
    assert!(main_of(&runtime).editing_queued().is_some());
    assert_eq!(mic.open.get(), 0);
    assert_eq!(main_of(&runtime).files_for(&thread).len(), 1);
    let said = toasted(&runtime).expect("said").0;
    assert!(said.ends_with("not to the queued one."), "{said}");
    // While it is edited the microphone writes words.
    assert!(!main_of(&runtime).model_hears());
}

#[test]
fn an_edit_that_starts_while_the_system_asks_says_nothing_was_recorded() {
    let (mut runtime, mic) = ready();
    let queue = crate::scene("queue");
    let queued = main_of(&queue).thread().expect("a thread").queued.clone();
    let run = queued[1].run.clone();
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.view.thread.as_mut().expect("a thread");
    Arc::make_mut(thread).queued = queued;
    settle(&mut runtime);
    switch(&mut runtime);
    mic.asks.set(true);
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    main.edit_queued(&run);
    settle(&mut runtime);
    assert!(files(&runtime).is_empty());
    let said = toasted(&runtime).expect("said").0;
    assert!(said.starts_with("Nothing was recorded"), "{said}");
}

static LATER: AtomicI64 = AtomicI64::new(0);

#[test]
fn a_links_prompt_that_replaces_the_draft_ends_its_recording() {
    let (mut runtime, mic) = ready_at(|| scenes::NOW + LATER.load(Ordering::Relaxed));
    switch(&mut runtime);
    runtime.state.machines.current = Some("env".to_owned());
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.draft.replace_text("never mind");
    settle(&mut runtime);
    click(&mut runtime, "dictate");
    let link = format!("talia://threads/env/{thread}?prompt=run%20this");
    runtime.update(move |app, tx| app.open_link(link, tx).expect("taken"));
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 1);
    // A question is not answered by a press that was already on its way.
    LATER.store(600, Ordering::Relaxed);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    let all = runtime.elements();
    let mut buttons = all.iter().filter(|one| !one.exiting);
    let button = buttons
        .find(|one| one.path.ends_with("/content/words/actions/action"))
        .map(|one| one.path.clone())
        .expect("Replace draft");
    drop(all);
    runtime.click(&button);
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(main_of(&runtime).draft_words(), "run this");
    assert_eq!(mic.open.get(), 0);
    assert!(files(&runtime).is_empty());
    assert!(calls(&runtime, "attachments.createUploadUrl").is_empty());
}

#[test]
fn quitting_keeps_what_was_being_recorded() {
    let (mut runtime, mic) = ready();
    switch(&mut runtime);
    click(&mut runtime, "dictate");
    runtime.update(talia_native::app::quit);
    assert_eq!(mic.open.get(), 0);
    let [file] = files(&runtime) else {
        panic!("one file");
    };
    assert_eq!(file.name, format!("recording-{}.wav", scenes::NOW));
}

#[test]
fn a_thread_left_as_the_message_was_about_to_go_is_told_it_did_not() {
    let (mut runtime, _) = ready();
    switch(&mut runtime);
    let main = main_of(&runtime);
    let first = main.thread_id().expect("a thread").to_owned();
    let second = main.view.shell.threads.iter().find(|one| one.id != first);
    let second = second.expect("another").id.clone();
    click(&mut runtime, "dictate");
    // Send, and another thread before the next tick.
    runtime.update(move |app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.send(tx);
        main.open_thread(&second);
    });
    settle(&mut runtime);
    woken(&mut runtime);
    assert!(sent_files(&runtime).is_empty());
    assert_eq!(main_of(&runtime).files_for(&first).len(), 1);
    let said = toasted(&runtime).expect("said").0;
    assert!(said.starts_with("Not sent: you left the thread."), "{said}");
}

/// A recording that the server has, put aside with ⌘S and taken up again. Returns the number of
/// the question whether the server still has it.
fn stashed_and_taken_up(runtime: &mut Runtime<App>) -> u64 {
    switch(runtime);
    record(runtime);
    named(runtime, "s1");
    arrived(runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.stash_key());
    settle(runtime);
    assert!(files(runtime).is_empty());
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.stash_key());
    settle(runtime);
    assert_eq!(files(runtime).len(), 1);
    calls(runtime, "assets.createUrl").pop().expect("asked").0
}

#[test]
fn a_stashed_recording_that_the_server_has_is_not_sent_again() {
    let (mut runtime, _) = ready();
    let asked = stashed_and_taken_up(&mut runtime);
    assert!(!main_of(&runtime).files_ready());
    answered(
        &mut runtime,
        asked,
        Ok(json!({"relativeUrl": "/api/assets/t.s/voice.wav"})),
    );
    assert!(main_of(&runtime).files_ready());
    assert_eq!(calls(&runtime, "attachments.createUploadUrl").len(), 1);
    assert_eq!(uploads(&runtime).len(), 1);
    let tag = files(&runtime)[0].tag;
    click(&mut runtime, &format!("remove-file-{tag}"));
    assert_eq!(deleted(&runtime), ["s1"]);
}

#[test]
fn a_stashed_recording_the_server_dropped_is_sent_again() {
    let (mut runtime, _) = ready();
    let asked = stashed_and_taken_up(&mut runtime);
    let gone = Refusal {
        tag: "AssetAttachmentNotFoundError".to_owned(),
        text: "gone".to_owned(),
    };
    answered(&mut runtime, asked, Err(gone));
    named(&mut runtime, "s2");
    arrived(&mut runtime);
    assert!(main_of(&runtime).files_ready());
    assert_eq!(uploads(&runtime).len(), 2);
    assert!(deleted(&runtime).is_empty());
}

#[test]
fn a_stashed_recording_removed_while_the_server_is_asked_is_deleted() {
    let (mut runtime, _) = ready();
    stashed_and_taken_up(&mut runtime);
    let tag = files(&runtime)[0].tag;
    click(&mut runtime, &format!("remove-file-{tag}"));
    assert_eq!(deleted(&runtime), ["s1"]);
}

/// Two chips that the server knows by one name: the upload stays while either is there.
#[test]
fn an_upload_that_something_else_holds_is_not_deleted() {
    let (mut runtime, _) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    for name in ["a.txt", "b.txt"] {
        let main = runtime.state.main_mut().expect("the main screen");
        main.attach_file_to(&thread, name, b"tide".to_vec());
        settle(&mut runtime);
        named(&mut runtime, "one");
        arrived(&mut runtime);
    }
    let tags: Vec<u64> = files(&runtime).iter().map(|file| file.tag).collect();
    remove(&mut runtime, tags[0]);
    assert!(deleted(&runtime).is_empty());
    remove(&mut runtime, tags[1]);
    assert_eq!(deleted(&runtime), ["one"]);
}

/// Takes a file away whose chip stands in the words.
fn remove(runtime: &mut Runtime<App>, tag: u64) {
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.remove_file(&thread, tag);
    settle(runtime);
}

/// The server's copy goes with the chip, as with the button of a row; what comes back is a new one.
#[test]
fn a_file_that_an_undo_brings_back_is_sent_up_again() {
    let (mut runtime, _) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.attach_file_to(&thread, "a.txt", b"tide".to_vec());
    settle(&mut runtime);
    named(&mut runtime, "first");
    arrived(&mut runtime);
    click(&mut runtime, "message");
    key(&mut runtime, Key::Backspace);
    key(&mut runtime, Key::Backspace);
    assert!(files(&runtime).is_empty());
    assert_eq!(deleted(&runtime), ["first"]);
    for _ in 0..4 {
        letter(&mut runtime, 'z');
        settle(&mut runtime);
        if !files(&runtime).is_empty() {
            break;
        }
    }
    assert!(words(&runtime).starts_with("<a.txt>"));
    assert_eq!(files(&runtime).len(), 1);
    assert!(!main_of(&runtime).files_ready());
    named(&mut runtime, "second");
    arrived(&mut runtime);
    assert!(main_of(&runtime).files_ready());
    assert_eq!(deleted(&runtime), ["first"]);
}

#[test]
fn an_undone_discard_during_an_upload_leaves_no_first_copy() {
    let (mut runtime, _) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.attach_file_to(&thread, "a.txt", b"tide".to_vec());
    settle(&mut runtime);
    named(&mut runtime, "first");
    let main = runtime.state.main_mut().expect("the main screen");
    main.discard_draft(&thread);
    settle(&mut runtime);
    assert!(deleted(&runtime).is_empty());
    let main = runtime.state.main_mut().expect("the main screen");
    assert!(main.undo_last_thread_action());
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(files(&runtime).len(), 1);
    assert_eq!(deleted(&runtime), ["first"]);
}

#[test]
fn a_file_of_which_no_bytes_are_here_is_not_uploaded_as_an_empty_one() {
    let (mut runtime, _) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    main.attach_file_to(&thread, "notes.txt", Vec::new());
    settle(&mut runtime);
    assert!(calls(&runtime, "attachments.createUploadUrl").is_empty());
    let why = "Uploaded file expired. Remove it and attach it again.";
    assert_eq!(files(&runtime)[0].upload, Upload::Failed(why.to_owned()));
}

/// The open thread gets a message that was sent with this recording of `seconds` seconds.
fn was_sent(runtime: &mut Runtime<App>, id: &str, seconds: u64) {
    let stored = json!({"type": "file", "id": id, "name": "recording-1700000000000.wav",
        "mimeType": "audio/wav", "sizeBytes": 44 + seconds * 32_000});
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread: ThreadView = (**view.thread.as_ref().expect("a thread")).clone();
        let kind = Kind::User {
            text: "Listen.".into(),
            attachments: vec![stored],
            context: Value::Null,
            retried: false,
            steer: None,
            author: Author::You,
            fresh: false,
            script: None,
            switch: None,
        };
        let item = Item {
            id: "heard".into(),
            run: Some("r-heard".into()),
            status: Status::Done,
            ending: None,
            started: Some(scenes::NOW - 80_000),
            completed: Some(scenes::NOW - 10_000),
            kind,
            message: None,
        };
        let mut items = thread.items.to_vec();
        items.push(Arc::new(item));
        thread.items = items.into();
        view.thread = Some(Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
    woken(runtime);
}

fn hearing() -> (Runtime<App>, Rc<Ear>) {
    let (mut runtime, _) = ready();
    let ear = Rc::new(Ear::default());
    let main = runtime.state.main_mut().expect("the main screen");
    let speaker: Rc<dyn Speaker> = Rc::new(Standin(Rc::clone(&ear)));
    main.dictation.set_speaker(Some(speaker));
    (runtime, ear)
}

/// The addresses asked for this attachment.
fn addresses(runtime: &Runtime<App>, id: &str) -> Vec<u64> {
    let mut asked = calls(runtime, "assets.createUrl");
    asked.retain(|(_, payload)| payload["resource"]["attachmentId"] == id);
    asked.iter().map(|(number, _)| *number).collect()
}

/// The server says where the sound is, and then sends it.
fn sound_arrives(runtime: &mut Runtime<App>, id: &str) {
    let ask = *addresses(runtime, id)
        .last()
        .expect("the address was asked");
    answered(
        runtime,
        ask,
        Ok(json!({"relativeUrl": "/api/assets/t/sound"})),
    );
    let number = actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Fetch { number, .. } => Some(*number),
            _ => None,
        })
        .next_back()
        .expect("the sound was fetched");
    let file = talia_native_client::attached::File {
        bytes: vec![0; 32_044].into(),
        decoded: None,
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Fetched {
        number,
        file: Ok(file),
    });
    settle(runtime);
    woken(runtime);
}

#[test]
fn a_recording_in_a_sent_message_is_a_player() {
    let (mut runtime, ear) = hearing();
    was_sent(&mut runtime, "att-short", 1);
    let play = "play-recording-att-short";
    assert_eq!(element(&runtime, play).as_deref(), Some("Play recording"));
    // A short one is fetched as it is shown, once, and nothing is played unasked.
    assert_eq!(addresses(&runtime, "att-short").len(), 1);
    sound_arrives(&mut runtime, "att-short");
    assert!(ear.told().is_empty());
    click(&mut runtime, play);
    assert_eq!(ear.told(), ["recording of 32044 bytes", "seek 0", "play"]);
    assert_eq!(element(&runtime, play).as_deref(), Some("Pause recording"));
    click(&mut runtime, play);
    assert_eq!(ear.told(), ["pause"]);
    assert!(element(&runtime, "open-recording").is_some());
    assert_eq!(addresses(&runtime, "att-short").len(), 1);
    assert!(deleted(&runtime).is_empty());
    // It is saved as any other sound is.
    runtime.state.downloads = Some("/home/keeper/Downloads".into());
    runtime.click_by_role("button", "Download recording-1700000000000.wav");
    settle(&mut runtime);
    assert_eq!(addresses(&runtime, "att-short").len(), 2);
}

#[test]
fn a_long_one_is_fetched_when_pressed_and_plays_when_it_arrives() {
    let (mut runtime, ear) = hearing();
    was_sent(&mut runtime, "att-long", 90);
    let play = "play-recording-att-long";
    assert!(addresses(&runtime, "att-long").is_empty());
    click(&mut runtime, play);
    assert_eq!(
        element(&runtime, play).as_deref(),
        Some("Loading recording")
    );
    sound_arrives(&mut runtime, "att-long");
    assert_eq!(ear.told(), ["recording of 32044 bytes", "seek 0", "play"]);
}

#[test]
fn a_press_that_is_taken_back_or_left_behind_plays_nothing() {
    let (mut runtime, ear) = hearing();
    was_sent(&mut runtime, "att-long", 90);
    let play = "play-recording-att-long";
    click(&mut runtime, play);
    click(&mut runtime, play);
    assert_eq!(element(&runtime, play).as_deref(), Some("Play recording"));
    sound_arrives(&mut runtime, "att-long");
    assert!(ear.told().is_empty());

    let (mut runtime, ear) = hearing();
    was_sent(&mut runtime, "att-long", 90);
    click(&mut runtime, play);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    sound_arrives(&mut runtime, "att-long");
    assert!(ear.told().is_empty());
}

#[test]
fn a_sound_that_is_not_got_is_said_and_asked_for_again() {
    let (mut runtime, ear) = hearing();
    was_sent(&mut runtime, "att-long", 90);
    let play = "play-recording-att-long";
    click(&mut runtime, play);
    let ask = addresses(&runtime, "att-long")[0];
    let lost = Refusal {
        tag: talia_native_client::NOT_REACHED.to_owned(),
        text: "Not connected.".to_owned(),
    };
    answered(&mut runtime, ask, Err(lost));
    let said = element(&runtime, play).expect("the button");
    assert!(said.starts_with("Audio unavailable"), "{said}");
    click(&mut runtime, play);
    assert_eq!(addresses(&runtime, "att-long").len(), 2);
    sound_arrives(&mut runtime, "att-long");
    assert_eq!(ear.told(), ["recording of 32044 bytes", "seek 0", "play"]);
}
