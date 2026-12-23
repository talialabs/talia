//! "Raw audio": what the microphone hears goes with the message as a file, to the thread's server
//! and to no transcription service, and leaves it again when the person throws it away. The
//! microphone is made up and counts how often it is open.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::dictation::Microphone;
use talia_native::app::settings::Page;
use talia_native::dictation_scenes::{self, asked};
use talia_native::microphone::{Opened, Recording};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::dictation::Ask;
use talia_native_client::places::files::File;
use talia_native_client::{Action, Event, Refusal, Store};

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
    let chosen = main.selection().expect("a model").clone();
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
    assert_eq!(label(&runtime).as_deref(), Some("Finish voice input"));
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
    assert!(main_of(&runtime).draft.text.is_empty());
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
    // A delete that did not happen is said.
    let ask = calls(&runtime, "attachments.delete")[0].0;
    let lost = Refusal {
        tag: String::new(),
        text: "Not connected.".to_owned(),
    };
    answered(&mut runtime, ask, Err(lost));
    let said = toasted(&runtime).expect("a notice").0;
    assert_eq!(
        said,
        "The server did not confirm that the removed recording was deleted."
    );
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
fn another_file_that_is_removed_asks_for_no_deletion() {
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
    assert!(deleted(&runtime).is_empty());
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
