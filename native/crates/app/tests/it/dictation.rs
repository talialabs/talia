//! Dictating into the message field. The microphone here is made up and counts how often it is
//! open: it must be exactly while the button says so.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, Runtime};
use serde_json::json;
use talia_native::app::dictation::{Book, Microphone};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::dictation_scenes::{self, asked, offered, told};
use talia_native::microphone::{Opened, Recording};
use talia_native::read_aloud_scenes::{Told, speaker};
use talia_native::usage_scenes;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::dictation::Shortcut;
use talia_native_client::dictation::order::Entry;
use talia_native_client::dictation::{
    Ask, Chosen, ChosenMicrophone, Failure, Heard, KeyFailure, ModelChange, Offer, Provider,
    VoiceDevice, Way,
};
use talia_native_client::thread::{Item, Kind, ThreadView};
use talia_native_client::{Action, Event, Session, Store};

use crate::threads::{choose, say_to};
use crate::window::{actions, main_of, stops_of, toasted};
use crate::{FRAME, scene, scene_with, settle};

/// How many recordings are open now, and how many there were.
#[derive(Default, Clone)]
pub(crate) struct Mic {
    pub(crate) open: Rc<Cell<u32>>,
    opened: Rc<Cell<u32>>,
    /// The input has gone away.
    lost: Rc<Cell<bool>>,
    /// The system has to ask first; what the person said, once they have.
    asks: Rc<Cell<bool>>,
    allowed: Rc<Cell<Option<bool>>>,
    /// The input the last recording was opened on.
    asked_for: Rc<RefCell<Option<String>>>,
}

struct Guard(Rc<Cell<u32>>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl Mic {
    pub(crate) fn lose(&self) {
        self.lost.set(true);
    }

    pub(crate) fn open_now(&self) -> u32 {
        self.open.get()
    }

    pub(crate) fn microphone(&self) -> Microphone {
        let mic = self.clone();
        Rc::new(move |device, mut hear, _| {
            *mic.asked_for.borrow_mut() = device.map(str::to_owned);
            if mic.asks.get() && mic.allowed.get().is_none() {
                let allowed = Rc::clone(&mic.allowed);
                return Ok(Opened::Asking(Box::new(move || allowed.get())));
            }
            mic.open.set(mic.open.get() + 1);
            mic.opened.set(mic.opened.get() + 1);
            hear(&dictation_scenes::voice());
            let guard = Guard(Rc::clone(&mic.open));
            let lost = Rc::clone(&mic.lost);
            Ok(Opened::Recording(Recording {
                rate: 16_000,
                lost: Box::new(move || {
                    let _open = &guard;
                    lost.get()
                }),
            }))
        })
    }
}

/// A thread of a server with keys, `OpenAI` chosen, and a microphone that counts.
pub(crate) fn ready() -> (Runtime<App>, Mic) {
    // A folder of each test's own: where sound goes is kept there.
    static FOLDERS: AtomicU32 = AtomicU32::new(0);
    let at = FOLDERS.fetch_add(1, Ordering::Relaxed);
    let name = format!("talia-dictation-{}-{at}", std::process::id());
    ready_in(Store::new(std::env::temp_dir().join(name)))
}

fn ready_in(store: Store) -> (Runtime<App>, Mic) {
    let host = host_with(store, || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    dictation_scenes::ready(&mut runtime.state, false);
    let mic = Mic::default();
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    let main = runtime.state.main_mut().expect("the main screen");
    main.dictation.set_up(Some(mic.microphone()), false, openai);
    settle(&mut runtime);
    (runtime, mic)
}

/// What the app does when something woke it.
pub(crate) fn woken(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

pub(crate) fn click(runtime: &mut Runtime<App>, key: &str) {
    // Page Voice is longer than the window, and its models are in a box that scrolls by itself.
    if key.starts_with("model-") {
        runtime.update(|_, tx| tx.scroll_center("speech-model-list".to_owned()));
        settle(runtime);
    }
    let seen = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(seen));
    settle(runtime);
    runtime.click(key);
    settle(runtime);
    woken(runtime);
}

/// Opens "Advanced" of the page Voice.
pub(crate) fn unfold(runtime: &mut Runtime<App>) {
    if !main_of(runtime).voice_advanced() {
        click(runtime, "voice-advanced");
    }
}

/// Opens the select `key` and takes its first option that begins with `id`.
pub(crate) fn pick(runtime: &mut Runtime<App>, key: &str, id: &str) {
    click(runtime, &format!("{key}-trigger"));
    let wanted = format!("{key}-option-{id}");
    let option = { runtime.elements().into_iter() }
        .filter_map(|one| one.key)
        .find(|key| key.starts_with(&wanted));
    let option = option.expect("the option");
    let seen = option.clone();
    runtime.update(move |_, tx| tx.scroll_into_view(seen));
    settle(runtime);
    runtime.click(&option);
    settle(runtime);
    woken(runtime);
}

pub(crate) fn heard(runtime: &mut Runtime<App>, what: Heard) {
    told(runtime.state.main_mut().expect("the main screen"), what);
    settle(runtime);
    woken(runtime);
}

pub(crate) fn written(runtime: &mut Runtime<App>, words: &str) {
    heard(runtime, Heard::Transcript(words.to_owned()));
}

pub(crate) fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    Some(element.label.clone().unwrap_or_default())
}

pub(crate) fn button(runtime: &Runtime<App>) -> Option<String> {
    label(runtime, "dictate")
}

pub(crate) fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.to_string()
}

pub(crate) fn sent(runtime: &Runtime<App>) -> Vec<String> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Send { message, .. } => Some(message.text.clone()),
            _ => None,
        })
        .collect()
}

pub(crate) fn finished(runtime: &Runtime<App>) -> usize {
    let asks = asked(main_of(runtime));
    asks.iter()
        .filter(|ask| matches!(ask, Ask::Finish { .. }))
        .count()
}

fn cancelled(runtime: &Runtime<App>) -> usize {
    let asks = asked(main_of(runtime));
    asks.iter()
        .filter(|ask| matches!(ask, Ask::Cancel { .. }))
        .count()
}

#[test]
fn there_is_no_button_without_a_microphone_and_a_dimmed_one_without_a_way() {
    // An app that cannot record.
    let runtime = scene("tools");
    assert_eq!(button(&runtime), None);

    let (mut runtime, _) = ready();
    assert_eq!(button(&runtime).as_deref(), Some("Start voice input"));
    // The key is gone from the server.
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    offered(main, false, Vec::new());
    main.close_settings();
    settle(&mut runtime);
    assert_eq!(
        button(&runtime).as_deref(),
        Some("Voice input is not ready on atlas. Check Settings > Voice.")
    );
    // Turned off on this device: said, and a press records nothing.
    runtime.update(|app, _| app.choose_voice(Chosen::Off));
    settle(&mut runtime);
    let off = "Voice input is off. Turn it on in Settings > Voice.";
    assert_eq!(button(&runtime).as_deref(), Some(off));
    let before = asked(main_of(&runtime)).len();
    click(&mut runtime, "dictate");
    assert_eq!(asked(main_of(&runtime)).len(), before);
}

#[test]
fn a_press_records_and_another_writes_the_words_into_the_field() {
    let (mut runtime, mic) = ready();
    runtime.click("message");
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .draft
        .replace_text("Before the release,");
    settle(&mut runtime);
    assert_eq!(mic.opened.get(), 0);

    click(&mut runtime, "dictate");
    assert_eq!((mic.open.get(), mic.opened.get()), (1, 1));
    assert_eq!(button(&runtime).as_deref(), Some("Stop voice input"));
    let asks = asked(main_of(&runtime));
    let start = asks.iter().find_map(|ask| match ask {
        Ask::Start {
            way,
            options,
            pcm16,
            ..
        } => Some((*way, options.hints.clone(), *pcm16)),
        _ => None,
    });
    let (way, hints, pcm16) = start.expect("a recording began");
    assert_eq!((way, pcm16), (Way::Cloud(Provider::Openai), true));
    assert_eq!(hints.len(), 1, "the project's name");
    let samples: usize = asks
        .iter()
        .filter_map(|ask| match ask {
            Ask::Audio { samples, .. } => Some(samples.len()),
            _ => None,
        })
        .sum();
    assert!(samples >= 14_400, "{samples}");

    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 0);
    assert_eq!(finished(&runtime), 1);
    assert_eq!(button(&runtime).as_deref(), Some("Transcribing…"));

    written(&mut runtime, "check the upload");
    assert_eq!(draft(&runtime), "Before the release, check the upload");
    assert_eq!(button(&runtime).as_deref(), Some("Start voice input"));
    assert!(sent(&runtime).is_empty());
    assert_eq!(mic.opened.get(), 1);
}

#[test]
fn a_quote_in_the_field_stays_a_chip() {
    let (mut runtime, _) = ready();
    let link = "[Assistant quote](t3-citation://v1/environment/t1/message-source?text=no&start=0&end=2&prefix=&suffix=)";
    let main = runtime.state.main_mut().expect("the main screen");
    main.draft.insert("See ");
    main.draft.insert_pill(link, "no");
    main.draft.insert(" ");
    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    written(&mut runtime, "and say why.");
    let main = main_of(&runtime);
    assert_eq!(main.draft_words(), format!("See {link} and say why."));
    assert_eq!(main.draft.pills().count(), 1);

    // The same while another thread is on screen by the time the words come.
    let first = main.thread_id().expect("a thread").to_owned();
    let second = main.view.shell.threads.iter().find(|one| one.id != first);
    let second = second.expect("another").id.clone();
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(&second);
    settle(&mut runtime);
    written(&mut runtime, "Today.");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(&first);
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(
        main.draft_words(),
        format!("See {link} and say why. Today.")
    );
    assert_eq!(main.draft.pills().count(), 1);
}

#[test]
fn return_while_recording_stops_and_sends_the_words_with_the_message() {
    let (mut runtime, mic) = ready();
    runtime.click("message");
    click(&mut runtime, "dictate");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert_eq!(finished(&runtime), 1);
    assert!(sent(&runtime).is_empty());

    written(&mut runtime, "Thank you.");
    assert_eq!(sent(&runtime), ["Thank you."]);
    assert_eq!(draft(&runtime), "");
}

/// The open thread's id and another's.
pub(crate) fn two_threads(runtime: &Runtime<App>) -> (String, String) {
    let main = main_of(runtime);
    let first = main.thread_id().expect("a thread").to_owned();
    let second = main.view.shell.threads.iter().find(|one| one.id != first);
    (first, second.expect("another").id.clone())
}

pub(crate) fn open(runtime: &mut Runtime<App>, thread: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(thread);
    settle(runtime);
}

#[test]
fn a_recording_goes_on_when_its_thread_is_left_and_its_words_stay_with_it() {
    let (mut runtime, mic) = ready();
    let (first, second) = two_threads(&runtime);
    let title = main_of(&runtime).view.shell.thread(&first).expect("listed");
    let title = title.title.clone();
    click(&mut runtime, "dictate");
    assert!(runtime.find("dictation-away").is_none());

    open(&mut runtime, &second);
    woken(&mut runtime);
    assert_eq!((mic.open.get(), finished(&runtime)), (1, 0));
    let named = label(&runtime, "dictation-away-open");
    assert_eq!(named.as_deref(), Some(title.as_str()));
    assert_eq!(
        label(&runtime, "dictation-away").as_deref(),
        Some("Stop voice input")
    );
    // At the top of the window, in its middle.
    let pill = drawn(&runtime, "pill").expect("the pill");
    assert!(pill[1] == 8.0 && pill[3] < 44.0, "{pill:?}");
    assert!(
        (pill[0] + pill[2] / 2.0 - SIZE.0 / 2.0).abs() < 1.0,
        "{pill:?}"
    );
    // One recording at a time.
    click(&mut runtime, "dictate");
    assert_eq!(mic.opened.get(), 1);

    click(&mut runtime, "dictation-away");
    assert_eq!((mic.open.get(), finished(&runtime)), (0, 1));
    written(&mut runtime, "For the first one.");
    assert_eq!(draft(&runtime), "");
    assert!(sent(&runtime).is_empty());
    assert!(runtime.find("dictation-away").is_none());
    open(&mut runtime, &first);
    assert_eq!(draft(&runtime), "For the first one.");
}

#[test]
fn the_pill_leads_back_to_its_thread_and_its_cross_drops_the_recording() {
    let (mut runtime, mic) = ready();
    let (first, second) = two_threads(&runtime);
    click(&mut runtime, "dictate");
    open(&mut runtime, &second);
    click(&mut runtime, "dictation-away-open");
    assert_eq!(main_of(&runtime).thread_id(), Some(first.as_str()));
    assert!(runtime.find("dictation-away").is_none());
    assert_eq!(button(&runtime).as_deref(), Some("Stop voice input"));
    assert_eq!(mic.open.get(), 1);

    open(&mut runtime, &second);
    click(&mut runtime, "dictation-away-cancel");
    assert_eq!((mic.open.get(), cancelled(&runtime)), (0, 1));
    assert_eq!(finished(&runtime), 0);
    assert!(runtime.find("dictation-away").is_none());
}

// The list does not tell an archived thread from a deleted one: the words must not be lost.
#[test]
fn words_for_a_thread_that_left_the_list_are_kept_for_it_and_shown() {
    let (mut runtime, mic) = ready();
    let (first, second) = two_threads(&runtime);
    click(&mut runtime, "dictate");
    open(&mut runtime, &second);
    let main = runtime.state.main_mut().expect("the main screen");
    let shell = Arc::make_mut(&mut main.view.shell);
    let at = shell.threads.iter().position(|one| one.id == first);
    let row = shell.threads.remove(at.expect("listed"));
    settle(&mut runtime);
    // The pill's name says why it leads nowhere.
    click(&mut runtime, "dictation-away-open");
    let said = toasted(&runtime).expect("said").0;
    assert_eq!(said, "The thread of this recording is archived or deleted.");
    assert_eq!(main_of(&runtime).thread_id(), Some(second.as_str()));

    click(&mut runtime, "dictation-away");
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "Not too late");
    assert_eq!(draft(&runtime), "");
    let said = toasted(&runtime).expect("said");
    let title = "The thread of this recording is archived or deleted. Your words:";
    assert_eq!(said, (title.to_owned(), "Not too late".to_owned()));
    // Unarchived, it has them in its field.
    let main = runtime.state.main_mut().expect("the main screen");
    Arc::make_mut(&mut main.view.shell).threads.push(row);
    open(&mut runtime, &first);
    assert_eq!(draft(&runtime), "Not too late");
}

// Deleted from another client: the list has no row to name it by. The name is the one the thread
// had when its field was left, not only the one at the press.
#[test]
fn the_pill_keeps_the_name_of_a_thread_that_left_the_list() {
    let (mut runtime, mic) = ready();
    let (first, second) = two_threads(&runtime);
    let rename = |runtime: &mut Runtime<App>, title: &str| {
        let main = runtime.state.main_mut().expect("the main screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        let row = shell.threads.iter_mut().find(|one| one.id == first);
        Arc::make_mut(row.expect("listed")).title = title.to_owned();
        settle(runtime);
    };
    let remove = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        let shell = Arc::make_mut(&mut main.view.shell);
        shell.threads.retain(|one| one.id != first);
        settle(runtime);
    };
    let named = |runtime: &Runtime<App>| label(runtime, "dictation-away-open");

    click(&mut runtime, "dictate");
    rename(&mut runtime, "Named since the press");
    open(&mut runtime, &second);
    remove(&mut runtime);
    assert_eq!(named(&runtime).as_deref(), Some("Named since the press"));
    assert_eq!(mic.open.get(), 1);
}

// Deleted while its field was on the screen, and left only after that.
#[test]
fn the_pill_names_a_thread_that_left_the_list_before_its_field_was_left() {
    let (mut runtime, _) = ready();
    let (first, second) = two_threads(&runtime);
    let title = main_of(&runtime).view.shell.thread(&first).expect("listed");
    let title = title.title.clone();
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    let shell = Arc::make_mut(&mut main.view.shell);
    shell.threads.retain(|one| one.id != first);
    open(&mut runtime, &second);
    let named = label(&runtime, "dictation-away-open");
    assert_eq!(named.as_deref(), Some(title.as_str()));
}

#[test]
fn escape_keeps_a_recording_off_the_screen_that_may_be_tried_again() {
    let (mut runtime, _mic) = ready();
    let (_, second) = two_threads(&runtime);
    click(&mut runtime, "dictate");
    open(&mut runtime, &second);
    click(&mut runtime, "dictation-away");
    let failure = Failure {
        message: "The provider did not answer.".to_owned(),
        again: true,
    };
    heard(&mut runtime, Heard::Failed(failure));
    for _ in 0..2 {
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        runtime.click("message");
    }
    assert_eq!(cancelled(&runtime), 0);
    assert_eq!(
        label(&runtime, "dictation-away").as_deref(),
        Some("Retry transcription")
    );
}

#[test]
fn escape_drops_a_recording_off_the_screen_before_it_stops_a_turn() {
    let mut runtime = scene("queue");
    let mic = Mic::default();
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    let main = runtime.state.main_mut().expect("the main screen");
    main.dictation.set_up(Some(mic.microphone()), false, openai);
    main.set_config(&dictation_scenes::config());
    offered(main, false, vec![Provider::Openai]);
    settle(&mut runtime);
    let (running, other) = two_threads(&runtime);
    open(&mut runtime, &other);
    click(&mut runtime, "dictate");
    open(&mut runtime, &running);
    assert_eq!(mic.open.get(), 1);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!((mic.open.get(), cancelled(&runtime)), (0, 1));
    assert!(stops_of(&runtime, &running).is_empty());
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(stops_of(&runtime, &running).len(), 1);
}

/// Speech is recorded for another thread than the open one.
pub(crate) fn records_elsewhere(runtime: &mut Runtime<App>) -> Mic {
    let mic = Mic::default();
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    let main = runtime.state.main_mut().expect("the main screen");
    main.dictation.set_up(Some(mic.microphone()), false, openai);
    main.set_config(&dictation_scenes::config());
    offered(main, false, vec![Provider::Openai]);
    settle(runtime);
    let (asking, other) = two_threads(runtime);
    open(runtime, &other);
    click(runtime, "dictate");
    open(runtime, &asking);
    assert_eq!(mic.open.get(), 1);
    mic
}

#[test]
fn escape_drops_a_recording_off_the_screen_before_it_declines_an_approval() {
    let mut runtime = scene("approval");
    runtime.state.bare_keys_approve = true;
    let mic = records_elsewhere(&mut runtime);
    let escape = |runtime: &mut Runtime<App>| {
        runtime.update(|_, tx| tx.blur());
        settle(runtime);
        runtime.frame(1.0);
        runtime.key(KeyEvent::from(Key::Escape));
        settle(runtime);
    };
    let decided = |runtime: &Runtime<App>| {
        let sent = actions(runtime).iter();
        sent.filter(|one| matches!(one, Action::Decide { .. }))
            .count()
    };
    escape(&mut runtime);
    assert_eq!((mic.open.get(), cancelled(&runtime)), (0, 1));
    assert_eq!(decided(&runtime), 0, "the approval still waits");
    escape(&mut runtime);
    assert_eq!(decided(&runtime), 1);
}

// The welcome covers the app, and was drawn without the pill.
#[test]
fn the_pill_stands_over_the_welcome_opened_from_the_settings() {
    let (mut runtime, mic) = ready();
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Appearance);
    woken(&mut runtime);
    runtime.update(|app, _| app.import_projects());
    settle(&mut runtime);
    woken(&mut runtime);
    assert!(main_of(&runtime).welcome_shown());
    assert_eq!(mic.open.get(), 1);
    assert_eq!(
        label(&runtime, "dictation-away").as_deref(),
        Some("Stop voice input")
    );
    // Its name leaves the welcome for the thread.
    click(&mut runtime, "dictation-away-open");
    assert!(!main_of(&runtime).welcome_shown());
    assert_eq!(button(&runtime).as_deref(), Some("Stop voice input"));
}

#[test]
fn no_pill_stands_over_a_new_threads_own_field() {
    let (mut runtime, mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.new_thread();
    settle(&mut runtime);
    assert!(main_of(&runtime).new_draft().is_some());
    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 1);
    assert_eq!(button(&runtime).as_deref(), Some("Stop voice input"));
    assert!(runtime.find("dictation-away").is_none());
}

/// Words of its own in the field, then the queued message "queued" taken up to be written anew.
fn editing(runtime: &mut Runtime<App>, thread: &str) {
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Text("mine".to_owned())));
    settle(runtime);
    crate::kept_words::queue(runtime, thread, &[("r1", "queued")]);
    edit(runtime, |main| main.edit_queued("r1"));
    assert_eq!(draft(runtime), "queued");
}

fn edit(runtime: &mut Runtime<App>, with: impl FnOnce(&mut Main)) {
    runtime.update(|app, _| with(app.main_mut().expect("the main screen")));
    settle(runtime);
}

#[test]
fn words_for_a_queued_messages_edit_stay_with_it_after_the_thread_is_left() {
    let (mut runtime, _) = ready();
    let (first, second) = two_threads(&runtime);
    editing(&mut runtime, &first);
    click(&mut runtime, "dictate");
    open(&mut runtime, &second);
    click(&mut runtime, "dictation-away");
    written(&mut runtime, "and more.");
    assert_eq!(draft(&runtime), "");
    open(&mut runtime, &first);
    assert_eq!(main_of(&runtime).editing_queued(), Some("r1"));
    assert_eq!(draft(&runtime), "queued and more.");
    edit(&mut runtime, Main::cancel_queued_edit);
    assert_eq!(draft(&runtime), "mine");
}

#[test]
fn words_for_an_edit_that_was_closed_are_not_put_anywhere() {
    let (mut runtime, _) = ready();
    let (first, _) = two_threads(&runtime);
    editing(&mut runtime, &first);
    click(&mut runtime, "dictate");
    edit(&mut runtime, Main::cancel_queued_edit);
    click(&mut runtime, "dictate");
    written(&mut runtime, "Too late");
    assert_eq!(draft(&runtime), "mine");
    let said = toasted(&runtime).expect("said").0;
    let gone = "Not added: the queued message being edited is no longer open.";
    assert_eq!(said, gone);
}

#[test]
fn words_begun_for_the_threads_own_message_stay_out_of_an_edit_taken_up_since() {
    let (mut runtime, _) = ready();
    let (first, _) = two_threads(&runtime);
    crate::kept_words::queue(&mut runtime, &first, &[("r1", "queued")]);
    click(&mut runtime, "dictate");
    edit(&mut runtime, |main| main.edit_queued("r1"));
    click(&mut runtime, "dictate");
    written(&mut runtime, "For me.");
    assert_eq!(draft(&runtime), "queued");
    edit(&mut runtime, Main::cancel_queued_edit);
    assert_eq!(draft(&runtime), "For me.");
}

#[test]
fn escape_drops_a_recording_that_is_off_the_screen() {
    let (mut runtime, mic) = ready();
    let (_, second) = two_threads(&runtime);
    click(&mut runtime, "dictate");
    open(&mut runtime, &second);
    runtime.click("message");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!((mic.open.get(), cancelled(&runtime)), (0, 1));
    assert!(runtime.find("dictation-away").is_none());
}

#[test]
fn a_locked_screen_closes_the_microphone_and_keeps_the_words() {
    let (mut runtime, mic) = ready();
    let (first, second) = two_threads(&runtime);
    click(&mut runtime, "dictate");
    open(&mut runtime, &second);
    edit(&mut runtime, Main::close_microphones);
    assert_eq!((mic.open.get(), finished(&runtime)), (0, 1));
    written(&mut runtime, "Kept.");
    open(&mut runtime, &first);
    assert_eq!(draft(&runtime), "Kept.");
}

#[test]
fn a_recording_goes_on_beside_another_pane_and_its_words_go_where_it_was_made() {
    let mut runtime = scene("beside-streaming");
    let mic = Mic::default();
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    let main = runtime.state.main_mut().expect("the main screen");
    main.dictation.set_up(Some(mic.microphone()), false, openai);
    main.set_config(&dictation_scenes::config());
    offered(main, false, vec![Provider::Openai]);
    let (left, right) = (main.pane_of("t1"), main.pane_of("t3"));
    let (left, right) = (left.expect("a pane"), right.expect("a pane"));
    main.press_dictation();
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 1);

    let main = runtime.state.main_mut().expect("the main screen");
    main.focus_pane(right);
    assert!(main.dictating_elsewhere());
    // One recording at a time, and what is opened beside it does not end it.
    main.press_dictation();
    main.open_thread("t4");
    woken(&mut runtime);
    assert_eq!((mic.open.get(), mic.opened.get()), (1, 1));

    written(&mut runtime, "For the first one.");
    let main = main_of(&runtime);
    let words = |pane| &*main.pane_ref(pane).expect("a pane").draft.text;
    assert_eq!((words(left), words(right)), ("For the first one.", ""));
}

#[test]
fn the_microphone_stays_in_sight_over_a_page_and_closes_with_the_window() {
    let (mut runtime, mic) = ready();
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Appearance);
    woken(&mut runtime);
    // It goes on, and the pill over the page is what stops it.
    assert_eq!((mic.open.get(), finished(&runtime)), (1, 0));
    click(&mut runtime, "dictation-away");
    assert_eq!(mic.open.get(), 0);
    assert_eq!(finished(&runtime), 1);

    let (mut runtime, mic) = ready();
    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 1);
    drop(runtime);
    assert_eq!(mic.open.get(), 0);
}

#[test]
fn escape_drops_the_recording_and_closes_the_microphone() {
    let (mut runtime, mic) = ready();
    runtime.click("message");
    click(&mut runtime, "dictate");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert_eq!((finished(&runtime), cancelled(&runtime)), (0, 1));
    assert_eq!(button(&runtime).as_deref(), Some("Start voice input"));
    written(&mut runtime, "too late");
    assert_eq!(draft(&runtime), "");
}

#[test]
fn a_failure_says_why_and_offers_the_same_recording_again() {
    let (mut runtime, mic) = ready();
    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    let failure = Failure {
        message: "Could not transcribe this recording.".to_owned(),
        again: true,
    };
    heard(&mut runtime, Heard::Failed(failure));
    assert_eq!(button(&runtime).as_deref(), Some("Retry transcription"));
    let said = label(&runtime, "dictation-status");
    assert_eq!(
        said.as_deref(),
        Some("Could not transcribe this recording.")
    );

    click(&mut runtime, "dictate");
    let again = asked(main_of(&runtime));
    assert!(matches!(again.last(), Some(Ask::Again { .. })), "{again:?}");
    assert_eq!(button(&runtime).as_deref(), Some("Transcribing…"));
    // Nothing was recorded again.
    assert_eq!((mic.open.get(), mic.opened.get()), (0, 1));
    written(&mut runtime, "at last");
    assert_eq!(draft(&runtime), "at last");
}

#[test]
fn a_failure_while_recording_closes_the_microphone() {
    let (mut runtime, mic) = ready();
    click(&mut runtime, "dictate");
    let failure = Failure {
        message: "Add your OpenAI API key in Settings → Voice.".to_owned(),
        again: false,
    };
    heard(&mut runtime, Heard::Failed(failure));
    assert_eq!(mic.open.get(), 0);
    assert_eq!(button(&runtime).as_deref(), Some("Record again"));
    click(&mut runtime, "dictate");
    assert_eq!((mic.open.get(), mic.opened.get()), (1, 2));
}

#[test]
fn a_microphone_that_goes_away_ends_the_recording() {
    let (mut runtime, mic) = ready();
    click(&mut runtime, "dictate");
    mic.lost.set(true);
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert_eq!((finished(&runtime), cancelled(&runtime)), (0, 1));
    let said = label(&runtime, "dictation-status");
    assert_eq!(said.as_deref(), Some("Voice recording was interrupted."));
}

#[test]
fn silence_is_a_note_that_goes_by_itself() {
    let (mut runtime, _) = ready();
    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    written(&mut runtime, "  ");
    assert_eq!(draft(&runtime), "");
    let said = label(&runtime, "dictation-status");
    assert_eq!(said.as_deref(), Some("No speech heard"));
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.tick_dictation(scenes::NOW + 3_000, tx);
    });
    settle(&mut runtime);
    assert_eq!(label(&runtime, "dictation-status"), Some(String::new()));
}

#[test]
fn words_are_shown_while_they_come() {
    let runtime = scene("dictation");
    let preview = label(&runtime, "dictation-preview");
    assert_eq!(preview.as_deref(), Some("Live transcription"));
    assert_eq!(button(&runtime).as_deref(), Some("Stop voice input"));
}

#[test]
fn sound_goes_to_a_provider_only_after_the_user_has_read_where() {
    let (mut runtime, mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    offered(main, false, vec![Provider::Openai, Provider::Xai]);
    settle(&mut runtime);

    pick(&mut runtime, "voice-destination", "off");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Off);
    assert_eq!(main_of(&runtime).voice_way(), None);

    pick(&mut runtime, "voice-destination", "xai:");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Off);
    assert!(runtime.find("voice-use").is_some());
    click(&mut runtime, "voice-cancel");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Off);

    pick(&mut runtime, "voice-destination", "xai:");
    say_to(&mut runtime, "voice-use");
    let xai = Chosen::Way(Way::Cloud(Provider::Xai));
    assert_eq!(main_of(&runtime).voice_choice(), xai);
    assert!(runtime.find("voice-use").is_none());
    assert_eq!(mic.opened.get(), 0);
}

/// The open thread gets an item of another scene: what an agent asks in between.
fn arrives(runtime: &mut Runtime<App>, from: &str, item: &str) {
    let other = scene(from);
    let thread = main_of(&other).view.thread.clone().expect("a thread");
    let item = thread.items.iter().find(|one| one.id == item);
    let item: Arc<Item> = Arc::clone(item.expect("the item"));
    change_items(runtime, |items| items.push(item));
}

fn change_items(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Vec<Arc<Item>>)) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let thread = view.thread.as_deref().expect("a thread").clone();
    let mut items: Vec<Arc<Item>> = thread.items.to_vec();
    change(&mut items);
    view.thread = Some(Arc::new(ThreadView {
        items: items.into(),
        ..thread
    }));
    main.show_at_once(view);
    settle(runtime);
    woken(runtime);
}

fn waits(runtime: &Runtime<App>, item: &str) -> bool {
    let thread = main_of(runtime).view.thread.as_deref().expect("a thread");
    let item = thread.items.iter().find(|one| one.id == item);
    matches!(
        &item.expect("the item").kind,
        Kind::Question(asked) if asked.waiting.pending
    )
}

/// What the server is told an agent's question or command gets.
fn decided(runtime: &Runtime<App>) -> Vec<String> {
    actions(runtime)
        .iter()
        .map(|action| format!("{action:?}"))
        .filter(|action| action.starts_with("Decide") || action.starts_with("Answer"))
        .collect()
}

#[test]
fn another_server_closes_the_microphone_before_this_one_is_put_aside() {
    for switching in [false, true] {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_owned());
        for id in ["beacon", "atlas"] {
            let session = Session {
                origin: "http://127.0.0.1:1".to_owned(),
                environment_id: id.to_owned(),
                label: id.to_owned(),
                token: "none".into(),
            };
            store.save(&session).expect("kept");
        }
        let (mut runtime, mic) = ready_in(store);
        runtime.state.machines.current = Some("atlas".to_owned());
        runtime.click("message");
        click(&mut runtime, "dictate");
        assert_eq!(mic.open.get(), 1);
        if switching {
            runtime.update(|app, tx| app.switch_machine("beacon", tx));
        } else {
            runtime.update(|app, _| app.add_machine());
        }
        settle(&mut runtime);
        assert_eq!(mic.open.get(), 0, "switching: {switching}");
        let parked = runtime.state.machines.parked("atlas").expect("put aside");
        assert!(!parked.is_recording());
        let asks = asked(parked);
        assert!(asks.iter().any(|ask| matches!(ask, Ask::Finish { .. })));
    }
}

/// "Show words while dictating" turned off: only the final words come into the field.
#[test]
fn words_are_not_shown_while_they_come_when_that_is_off() {
    let (mut runtime, _) = ready();
    runtime.update(|app, _| app.choose_voice_device(|device| device.live_words = false));
    runtime.click("message");
    click(&mut runtime, "dictate");
    let partial = Heard::Partial {
        committed: "Use the".to_owned(),
        tentative: String::new(),
    };
    heard(&mut runtime, partial);
    assert!(main_of(&runtime).live_words().is_none());
    assert!(drawn(&runtime, "dictation-preview").is_none());
}

#[test]
fn words_for_a_message_never_answer_a_question_that_came_meanwhile() {
    for send in [false, true] {
        let (mut runtime, _) = ready();
        runtime.click("message");
        click(&mut runtime, "dictate");
        let partial = Heard::Partial {
            committed: "Use the".to_owned(),
            tentative: String::new(),
        };
        heard(&mut runtime, partial);
        assert!(main_of(&runtime).live_words().is_some());
        if send {
            runtime.key(KeyEvent::from(Key::Enter));
        } else {
            click(&mut runtime, "dictate");
        }
        arrives(&mut runtime, "question", "limit");
        written(&mut runtime, "Use the old one.");
        woken(&mut runtime);
        assert_eq!(main_of(&runtime).answer_field.text, "");
        assert_eq!(decided(&runtime), Vec::<String>::new());
        assert!(waits(&runtime, "limit"));
        let (stays, goes) = match send {
            true => ("", vec!["Use the old one."]),
            false => ("Use the old one.", Vec::new()),
        };
        assert_eq!(draft(&runtime), stays);
        assert_eq!(sent(&runtime), goes);
    }
}

#[test]
fn words_for_an_answer_whose_question_is_gone_join_the_message() {
    let (mut runtime, _) = ready();
    runtime.click("message");
    let main = runtime.state.main_mut().expect("the main screen");
    main.draft.insert("Later:");
    arrives(&mut runtime, "question", "limit");
    crate::stands(&mut runtime);
    click(&mut runtime, "dictate-answer");
    assert!(main_of(&runtime).dictates_answer());
    click(&mut runtime, "dictate-answer");
    change_items(&mut runtime, |items| items.retain(|one| one.id != "limit"));
    written(&mut runtime, "200 metres.");
    woken(&mut runtime);
    assert_eq!(draft(&runtime), "Later:\n\n200 metres.");
    assert!(sent(&runtime).is_empty());
}

/// What is said about something the user has to do stands in its field, and goes when it is sent.
/// Until it is written down "Done" does not go without it.
#[test]
fn words_about_what_is_to_be_done_are_spoken_into_its_field() {
    let (mut runtime, mic) = ready();
    crate::user_action::needs(&mut runtime);
    click(&mut runtime, "dictate-answer");
    assert!(main_of(&runtime).dictates_answer());
    assert_eq!(mic.open.get(), 1);
    click(&mut runtime, "action-done");
    assert!(sent(&runtime).is_empty());
    click(&mut runtime, "dictate-answer");
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "There is no such button.");
    woken(&mut runtime);
    let words = main_of(&runtime).answer_field.text.to_string();
    assert_eq!(words, "There is no such button.");
    assert_eq!(draft(&runtime), "");
    assert!(sent(&runtime).is_empty());
    crate::stands(&mut runtime);
    // A message of this conversation has the key of the button.
    runtime.click("own-answer/answer");
    settle(&mut runtime);
    let about = format!("About: {}\n\n{words}", crate::user_action::MOVE);
    assert_eq!(sent(&runtime), [about]);
}

#[test]
fn a_waiting_send_does_not_decline_what_came_after_it() {
    let (mut runtime, _) = ready();
    runtime.click("message");
    click(&mut runtime, "dictate");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    arrives(&mut runtime, "approval", "delete");
    written(&mut runtime, "Go on.");
    woken(&mut runtime);
    assert!(sent(&runtime).is_empty());
    assert_eq!(decided(&runtime), Vec::<String>::new());
    assert_eq!(draft(&runtime), "Go on.");
    let (said, _) = toasted(&runtime).expect("a notice");
    assert!(said.starts_with("Not sent:"), "{said}");
}

#[test]
fn what_the_person_saw_when_they_pressed_return_does_not_stop_the_send() {
    let (mut runtime, _) = ready();
    runtime.click("message");
    click(&mut runtime, "dictate");
    arrives(&mut runtime, "approval", "delete");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    written(&mut runtime, "Go on.");
    woken(&mut runtime);
    // It goes, and as a message does, it declines what waits.
    assert_eq!(draft(&runtime), "");
    assert_eq!(toasted(&runtime), None);
}

#[test]
fn a_send_that_waited_for_silence_says_it_was_not_sent() {
    let (mut runtime, _) = ready();
    runtime.click("message");
    click(&mut runtime, "dictate");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    written(&mut runtime, "  ");
    let (said, _) = toasted(&runtime).expect("a notice");
    assert_eq!(said, "Not sent: no speech was heard.");
}

#[test]
fn return_while_recording_approves_nothing() {
    let (mut runtime, mic) = ready();
    arrives(&mut runtime, "approval", "delete");
    click(&mut runtime, "dictate");
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(decided(&runtime), Vec::<String>::new());
    assert_eq!((mic.open.get(), finished(&runtime)), (0, 1));
    // And while the words are awaited.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(decided(&runtime), Vec::<String>::new());
}

#[test]
fn removing_the_last_project_closes_the_microphone() {
    let (mut runtime, mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let row = main.thread_id().expect("a thread").to_owned();
    let mut view = main.view.clone();
    let project = view.shell.threads.iter().find(|one| one.id == row);
    let project = project.expect("its row").project_id.clone();
    let shell = Arc::make_mut(&mut view.shell);
    shell.projects.retain(|one| one.id == project);
    shell.threads.retain(|one| one.project_id == project);
    main.show_at_once(view);
    settle(&mut runtime);
    click(&mut runtime, "dictate");
    assert_eq!(mic.open.get(), 1);

    let main = runtime.state.main_mut().expect("the main screen");
    main.ask_removal(&project, scenes::NOW);
    main.remove_project();
    settle(&mut runtime);
    let number = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { number, call } if call.method == "projects.mutate" => Some(*number),
            _ => None,
        });
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number: number.expect("the removal"),
        answer: Ok(serde_json::json!({})),
    });
    assert_eq!(main_of(&runtime).thread_id(), None);
    assert_eq!(mic.open.get(), 0);
}

#[test]
fn recording_is_said_only_once_the_person_has_allowed_it() {
    let (mut runtime, mic) = ready();
    mic.asks.set(true);
    click(&mut runtime, "dictate");
    assert_eq!(mic.opened.get(), 0);
    assert_eq!(button(&runtime).as_deref(), Some("Cancel voice input"));
    let said = label(&runtime, "dictation-status");
    assert_eq!(said.as_deref(), Some("Waiting for microphone access"));
    let began = |runtime: &Runtime<App>| {
        let asks = asked(main_of(runtime));
        asks.iter().any(|ask| matches!(ask, Ask::Start { .. }))
    };
    assert!(!began(&runtime));

    mic.allowed.set(Some(true));
    woken(&mut runtime);
    assert_eq!((mic.open.get(), mic.opened.get()), (1, 1));
    assert_eq!(button(&runtime).as_deref(), Some("Stop voice input"));
    assert!(began(&runtime));
}

#[test]
fn a_refusal_or_a_change_of_mind_opens_nothing() {
    let (mut runtime, mic) = ready();
    mic.asks.set(true);
    click(&mut runtime, "dictate");
    mic.allowed.set(Some(false));
    woken(&mut runtime);
    assert_eq!(mic.opened.get(), 0);
    let said = label(&runtime, "dictation-status").expect("why");
    assert!(said.starts_with("Microphone access is required"), "{said}");

    // Pressed again while the system asks, or left for another thread.
    for leaving in [false, true] {
        let (mut runtime, mic) = ready();
        mic.asks.set(true);
        click(&mut runtime, "dictate");
        if leaving {
            let main = runtime.state.main_mut().expect("the main screen");
            let open = main.thread_id().expect("a thread").to_owned();
            let second = main.view.shell.threads.iter().find(|one| one.id != open);
            let second = second.expect("another").id.clone();
            main.open_thread(&second);
            woken(&mut runtime);
        } else {
            click(&mut runtime, "dictate");
        }
        mic.allowed.set(Some(true));
        woken(&mut runtime);
        // Given up: nothing is opened. Left: it goes on, with the pill to see and stop it.
        assert_eq!(mic.opened.get(), u32::from(leaving), "leaving: {leaving}");
        let pill = label(&runtime, "dictation-away");
        assert_eq!(pill.as_deref(), leaving.then_some("Stop voice input"));
    }
}

#[test]
fn the_consent_names_the_model() {
    let (mut runtime, _) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    offered(main, false, vec![Provider::Openrouter]);
    settle(&mut runtime);
    pick(&mut runtime, "voice-destination", "openrouter:");
    let named = { runtime.elements().into_iter() }
        .filter_map(|one| one.text)
        .any(|text| text.contains("openai/whisper-large-v3-turbo"));
    assert!(named);
}

/// The last change is answered: it worked.
fn heard_change(runtime: &mut Runtime<App>) {
    let number = { asked(main_of(runtime)).into_iter().rev() }
        .find_map(|ask| match ask {
            Ask::Model { number, .. } => Some(*number),
            _ => None,
        })
        .expect("a change");
    let main = runtime.state.main_mut().expect("the main screen");
    let heard = Heard::Changed(Ok(()));
    main.heard(Event::Voice { number, heard });
    // The server is asked again what it offers, and for its models.
    main.may_write(Some(true));
    settle(runtime);
}

/// What the app asked to change, of which model.
fn changes(runtime: &Runtime<App>) -> Vec<(ModelChange, String)> {
    asked(main_of(runtime))
        .iter()
        .filter_map(|ask| match ask {
            Ask::Model { change, id, .. } => Some((*change, id.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_model_is_downloaded_used_and_deleted_only_after_a_question() {
    let mut runtime = scene("speech-models");
    assert!(runtime.find("model-cancel").is_some());
    // Nothing else is changed while one is on its way.
    click(&mut runtime, "model-download");
    click(&mut runtime, "model-cancel");
    heard_change(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    let resting = [
        ("Small", "installed", 0, true),
        ("Large", "downloadable", 0, false),
    ];
    dictation_scenes::listed(main, &resting);
    settle(&mut runtime);
    click(&mut runtime, "model-download");
    heard_change(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::listed(main, &resting);
    settle(&mut runtime);
    click(&mut runtime, "model-delete");
    assert_eq!(changes(&runtime).len(), 2);
    click(&mut runtime, "model-keep");
    assert!(runtime.find("model-delete-yes").is_none());
    click(&mut runtime, "model-delete");
    say_to(&mut runtime, "model-delete-yes");
    let expected = [
        (ModelChange::Cancel, "parakeet".to_owned()),
        (ModelChange::Download, "large".to_owned()),
        (ModelChange::Delete, "small".to_owned()),
    ];
    assert_eq!(changes(&runtime), expected);
    heard(
        &mut runtime,
        Heard::Changed(Err("The server is busy with another model.".to_owned())),
    );
}

#[test]
fn without_a_model_the_microphone_leads_to_the_settings() {
    let (mut runtime, mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.dictation
        .set_up(Some(mic.microphone()), true, Chosen::Nothing);
    let number = asked(main)
        .iter()
        .rev()
        .find_map(|ask| match ask {
            Ask::Offer { number, .. } => Some(*number),
            _ => None,
        })
        .expect("asked");
    let offer = Offer {
        no_model: true,
        spoken: None,
        ..Offer::default()
    };
    let heard = Heard::Offer(Ok(offer));
    main.heard(Event::Voice { number, heard });
    settle(&mut runtime);
    assert_eq!(button(&runtime).as_deref(), Some("Set up voice input"));
    click(&mut runtime, "dictate");
    assert_eq!(main_of(&runtime).settings_page(), Some(Page::Voice));
    assert_eq!(mic.opened.get(), 0);
}

/// The popover of a quote's comment, "Only on calm ones?" with the caret at its end.
pub(crate) fn commenting() -> (Runtime<App>, Mic) {
    commenting_of(scene("cite-comment"))
}

fn commenting_of(mut runtime: Runtime<App>) -> (Runtime<App>, Mic) {
    let mic = Mic::default();
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, mic.microphone());
    settle(&mut runtime);
    (runtime, mic)
}

fn said_of(runtime: &Runtime<App>) -> Option<String> {
    let editor = main_of(runtime).quotes.editor.as_ref()?;
    Some(editor.comment.text.to_string())
}

fn chip(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft_words()
}

#[test]
fn a_comment_is_dictated_into_its_field() {
    let (mut runtime, mic) = commenting();
    click(&mut runtime, "comment-dictate");
    assert_eq!(mic.open.get(), 1);
    assert_eq!(
        label(&runtime, "comment-dictate").as_deref(),
        Some("Stop voice input")
    );
    // The message field's button is not the one that records.
    assert_eq!(button(&runtime).as_deref(), Some("Start voice input"));
    // The field holds still.
    let before = said_of(&runtime);
    runtime.key(KeyEvent::from(Key::Text("z".to_owned())));
    settle(&mut runtime);
    assert_eq!(said_of(&runtime), before);

    click(&mut runtime, "comment-dictate");
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "and on still ones");
    assert_eq!(
        said_of(&runtime).as_deref(),
        Some("Only on calm ones? and on still ones")
    );
    assert!(sent(&runtime).is_empty());
}

#[test]
fn return_saves_the_comment_once_it_has_the_words() {
    let (mut runtime, mic) = commenting();
    click(&mut runtime, "comment-dictate");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(said_of(&runtime).is_some(), "it waits for the words");
    written(&mut runtime, "Too late");
    assert!(said_of(&runtime).is_none(), "{:?}", said_of(&runtime));
    assert!(chip(&runtime).contains("Too"), "{}", chip(&runtime));
    assert!(sent(&runtime).is_empty());
}

#[test]
fn save_and_send_sends_after_the_words() {
    let (mut runtime, _mic) = commenting();
    click(&mut runtime, "comment-dictate");
    click(&mut runtime, "citation-send");
    assert!(sent(&runtime).is_empty());
    written(&mut runtime, "Too late");
    woken(&mut runtime);
    let sent = sent(&runtime);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("Too"), "{}", sent[0]);
}

#[test]
fn a_press_beside_the_popover_waits_for_the_words() {
    let (mut runtime, mic) = commenting();
    click(&mut runtime, "comment-dictate");
    runtime.pointer_down(10.0, 10.0);
    runtime.pointer_up(10.0, 10.0);
    settle(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(runtime.find("citation").is_some());
    written(&mut runtime, "Too late");
    assert!(runtime.find("citation").is_none());
    assert!(chip(&runtime).contains("Too"), "{}", chip(&runtime));
}

#[test]
fn escape_in_the_popover_drops_the_recording_and_keeps_the_popover() {
    let (mut runtime, mic) = commenting();
    click(&mut runtime, "comment-dictate");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(runtime.find("citation").is_some());
    assert_eq!(cancelled(&runtime), 1);
    written(&mut runtime, "Too late");
    assert_eq!(said_of(&runtime).as_deref(), Some("Only on calm ones?"));
}

#[test]
fn words_for_a_comment_follow_its_chip_when_the_thread_is_left() {
    let (mut runtime, mic) = commenting();
    click(&mut runtime, "comment-dictate");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread("t2");
    });
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "Too late");
    assert_eq!(chip(&runtime), "", "nothing goes into the other thread");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread("t1");
    });
    settle(&mut runtime);
    let words = chip(&runtime);
    assert!(words.contains("Too+late"), "{words}");
    assert_eq!(words.matches("](t3-citation:").count(), 1, "{words}");
}

#[test]
fn a_microphone_is_dragged_up_the_order_and_escape_puts_it_back() {
    let folder = std::env::temp_dir().join(format!("talia-voice-drag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let (mut runtime, _mic) = ready_in(Store::new(folder.clone()));
    let main = runtime.state.main_mut().expect("the main screen");
    let found = vec![ChosenMicrophone {
        id: "head".to_owned(),
        name: "Headset".to_owned(),
    }];
    main.dictation
        .set_microphones(Rc::new(move || found.clone()), VoiceDevice::default());
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    unfold(&mut runtime);
    runtime.update(|_, tx| tx.scroll_center("microphone-grip:device:head".to_owned()));
    settle(&mut runtime);

    let kept = || Store::new(folder.clone()).voice_device().order()[0].key();
    let grip = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let key = "microphone-grip:device:head";
        let grip = { elements.into_iter() }.find(|element| element.key.as_deref() == Some(key));
        let rect = grip.expect("its grip").rect;
        (rect[0] + 8.0, rect[1] + 14.0)
    };
    let (x, y) = grip(&runtime);
    let drag = |runtime: &mut Runtime<App>| {
        runtime.pointer_down(x, y);
        runtime.frame(FRAME);
        runtime.pointer_move(x, y - 36.0);
        settle(runtime);
    };

    drag(&mut runtime);
    assert!(grip(&runtime).1 < y, "shown where it would go");
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.pointer_up(x, y - 36.0);
    settle(&mut runtime);
    assert!((grip(&runtime).1 - y).abs() < 0.5);
    assert_eq!(kept(), "default");

    drag(&mut runtime);
    runtime.pointer_up(x, y - 36.0);
    settle(&mut runtime);
    assert_eq!(kept(), "device:head");
    let _ = std::fs::remove_dir_all(&folder);
}

/// As in the web app: the arrows open it too, at the language that is chosen, and the keyboard is
/// back on the button after a choice.
#[test]
fn the_language_is_chosen_with_the_keys_alone() {
    let (mut runtime, _mic) = ready();
    runtime.update(|app, _| {
        app.choose_voice_device(|device| device.language = "uk".to_owned());
        app.main_mut().expect("a screen").open_settings(Page::Voice);
    });
    settle(&mut runtime);
    let held = |runtime: &Runtime<App>| {
        let held = runtime.elements().into_iter().find(|one| one.focused);
        held.and_then(|one| one.key).unwrap_or_default()
    };
    let in_sight = |runtime: &Runtime<App>| {
        let shown = runtime.elements();
        let of = |key: &str| {
            let one = shown.iter().find(|one| one.key.as_deref() == Some(key));
            one.unwrap_or_else(|| panic!("{key}")).rect
        };
        let ([_, y, _, high], [_, top, _, tall]) = (of("voice-pick"), of("language:uk"));
        top >= y && top + tall <= y + high
    };
    let stroke = |runtime: &mut Runtime<App>, key: Key| {
        runtime.key(KeyEvent::from(key));
        settle(runtime);
    };
    // The mouse opens and closes it, and leaves the keyboard on the button.
    click(&mut runtime, "voice-language");
    assert!(in_sight(&runtime));
    click(&mut runtime, "voice-language");
    for open in [Key::Down, Key::Up, Key::Text(" ".to_owned()), Key::Enter] {
        stroke(&mut runtime, open.clone());
        assert_eq!(held(&runtime), "language:uk", "{open:?}");
        assert!(in_sight(&runtime), "{open:?}");
        stroke(&mut runtime, Key::Enter);
        assert!(runtime.find("voice-pick").is_none(), "{open:?}");
        assert_eq!(held(&runtime), "voice-language", "{open:?}");
    }
    for key in [Key::Down, Key::Down, Key::Enter] {
        stroke(&mut runtime, key);
    }
    let now = label(&runtime, "voice-language");
    assert_eq!(now.as_deref(), Some("Language: Urdu"));
    assert_eq!(held(&runtime), "voice-language");
}

#[test]
fn the_language_and_microphone_of_this_device_are_used() {
    let folder = std::env::temp_dir().join(format!("talia-voice-device-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let (mut runtime, mic) = ready_in(Store::new(folder.clone()));
    let main = runtime.state.main_mut().expect("the main screen");
    let found: Vec<ChosenMicrophone> = [("desk", "Desk microphone"), ("head", "Headset")]
        .map(|(id, name)| ChosenMicrophone {
            id: id.to_owned(),
            name: name.to_owned(),
        })
        .to_vec();
    let listed = found.clone();
    main.dictation
        .set_microphones(Rc::new(move || listed.clone()), VoiceDevice::default());
    main.open_settings(Page::Voice);
    settle(&mut runtime);

    // Found ones stand below the system's default until they are moved above it.
    unfold(&mut runtime);
    click(&mut runtime, "microphone-up:device:head");
    click(&mut runtime, "microphone-up:device:head");
    click(&mut runtime, "voice-language");
    click(&mut runtime, "language:bg");
    assert_eq!(
        label(&runtime, "voice-language").as_deref(),
        Some("Language: Bulgarian")
    );
    let kept = Store::new(folder.clone()).voice_device();
    assert_eq!(kept.language, "bg");
    let head = Entry::Device {
        id: found[1].id.clone(),
        label: found[1].name.clone(),
    };
    assert_eq!(kept.order()[0], head);

    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_settings();
    });
    settle(&mut runtime);
    click(&mut runtime, "dictate");
    assert_eq!(mic.asked_for.borrow().as_deref(), Some("head"));
    let languages: Vec<String> = asked(main_of(&runtime))
        .iter()
        .filter_map(|ask| match ask {
            Ask::Start { options, .. } => Some(options.language.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(languages, ["bg"]);
    let _ = std::fs::remove_dir_all(folder);
}

fn key_asks(runtime: &Runtime<App>) -> Vec<(u64, Provider, bool)> {
    asked(main_of(runtime))
        .iter()
        .filter_map(|ask| match ask {
            Ask::Key {
                number,
                provider,
                key,
            } => Some((*number, *provider, key.is_some())),
            _ => None,
        })
        .collect()
}

/// Settings, Voice of a server with keys for `OpenAI` and xAI.
fn key_settings() -> (Runtime<App>, Mic) {
    let (mut runtime, mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    usage_scenes::session(main);
    offered(main, false, vec![Provider::Openai, Provider::Xai]);
    settle(&mut runtime);
    (runtime, mic)
}

fn saved(runtime: &mut Runtime<App>, number: u64, done: Result<(), KeyFailure>) {
    let main = runtime.state.main_mut().expect("the main screen");
    let heard = Heard::Keyed(done);
    main.heard(Event::Voice { number, heard });
    settle(runtime);
    woken(runtime);
}

/// Everything the window says of itself.
fn shown(runtime: &Runtime<App>) -> String {
    format!("{:?}", runtime.elements())
}

#[test]
fn a_first_key_is_typed_saved_and_enables_its_provider() {
    let (mut runtime, _mic) = key_settings();
    click(&mut runtime, "key-add-openrouter");
    assert!(shown(&runtime).contains("sends the recording to OpenRouter"));
    for letter in "sk-not-real".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    assert!(!shown(&runtime).contains("sk-not-real"), "it is not shown");
    click(&mut runtime, "voice-key-save");
    click(&mut runtime, "voice-key-save");
    let asks = key_asks(&runtime);
    assert_eq!(asks.len(), 1, "sent once: {asks:?}");
    assert_eq!((asks[0].1, asks[0].2), (Provider::Openrouter, true));
    let printed = format!("{:?}", actions(&runtime));
    assert!(!printed.contains("sk-not-real"), "{printed}");
    saved(&mut runtime, asks[0].0, Ok(()));
    assert!(runtime.find("voice-key-save").is_none());
    let chosen = Chosen::Way(Way::Cloud(Provider::Openrouter));
    assert_eq!(main_of(&runtime).voice_choice(), chosen);
}

#[test]
fn the_button_of_a_key_says_that_it_opens_until_the_server_has_answered() {
    let (mut runtime, _mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    offered(main, false, vec![Provider::Openai, Provider::Xai]);
    settle(&mut runtime);
    let named = |runtime: &Runtime<App>| label(runtime, "voice-manage-key");
    assert_eq!(named(&runtime).as_deref(), Some("Manage key"));
    for _ in 0..2 {
        click(&mut runtime, "voice-manage-key");
        assert_eq!(named(&runtime).as_deref(), Some("Opening the key…"));
        assert!(main_of(&runtime).key_form().is_none());
    }
    usage_scenes::session(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    woken(&mut runtime);
    assert!(main_of(&runtime).key_form().is_some());
    assert_eq!(named(&runtime).as_deref(), Some("Manage key"));
}

#[test]
fn a_key_with_no_answer_stays_to_be_tried_again_and_is_not_sent_by_itself() {
    let (mut runtime, _mic) = key_settings();
    click(&mut runtime, "key-change-xai");
    for letter in "xai-not-real".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    let number = key_asks(&runtime)[0].0;
    let form = main_of(&runtime).key_form().expect("the dialog");
    assert_eq!(&*form.field.text, "", "gone once it is sent");
    saved(&mut runtime, number, Err(KeyFailure::Lost));
    assert!(shown(&runtime).contains("No answer came from atlas: the xAI key may have been"));
    assert_eq!(key_asks(&runtime).len(), 1);
    // "Cancel" forgets what was typed.
    click(&mut runtime, "voice-key-cancel");
    click(&mut runtime, "key-change-xai");
    let form = main_of(&runtime).key_form().expect("the dialog");
    assert_eq!(&*form.field.text, "");
    // A changed key does not change where sound goes.
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    assert_eq!(main_of(&runtime).voice_choice(), openai);
}

#[test]
fn a_key_is_removed_only_after_the_question_and_leaving_forgets_what_was_typed() {
    let (mut runtime, _mic) = key_settings();
    click(&mut runtime, "key-remove-openai");
    assert!(shown(&runtime).contains("will lose access"));
    assert!(key_asks(&runtime).is_empty());
    say_to(&mut runtime, "voice-key-save");
    let asks = key_asks(&runtime);
    assert_eq!((asks[0].1, asks[0].2), (Provider::Openai, false));
    saved(&mut runtime, asks[0].0, Ok(()));

    click(&mut runtime, "key-add-elevenlabs");
    runtime.key(KeyEvent::from(Key::Text("s".to_owned())));
    settle(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_settings();
    });
    settle(&mut runtime);
    woken(&mut runtime);
    assert!(main_of(&runtime).key_form().is_none());
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn no_key_is_changed_without_the_right_or_against_the_policy() {
    for locked in [false, true] {
        let (mut runtime, _mic) = ready();
        let main = runtime.state.main_mut().expect("the main screen");
        if locked {
            let mut config = dictation_scenes::config();
            config["managedPolicy"] = json!({"organization": "Acme",
                "lockedSettings": ["cloudSpeechCredentials"]});
            main.set_config(&config);
        }
        main.open_settings(Page::Voice);
        let scopes: &[&str] = if locked { &["settings:write"] } else { &[] };
        usage_scenes::session_with(main, scopes);
        offered(main, false, vec![Provider::Openai]);
        settle(&mut runtime);
        let why = if locked {
            "Managed by Acme."
        } else {
            "not allowed to change settings"
        };
        assert!(shown(&runtime).contains(why), "{why}");
        for key in ["key-change-openai", "key-remove-openai", "key-add-xai"] {
            click(&mut runtime, key);
            assert!(main_of(&runtime).key_form().is_none(), "{key}");
        }
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_key_form(Provider::Openai, true);
        main.save_key();
        assert!(key_asks(&runtime).is_empty());
    }
}

#[test]
fn a_refusal_is_said_as_one() {
    for (why, words) in [
        (KeyFailure::NotAllowed, "does not allow this device"),
        (KeyFailure::Refused, "atlas refused the change"),
        (KeyFailure::NotSent, "No connection to atlas"),
    ] {
        let (mut runtime, _mic) = key_settings();
        click(&mut runtime, "key-remove-openai");
        assert!(shown(&runtime).contains("dictation or read aloud"));
        say_to(&mut runtime, "voice-key-save");
        let number = key_asks(&runtime)[0].0;
        saved(&mut runtime, number, Err(why));
        assert!(shown(&runtime).contains(words), "{words}");
        assert!(!shown(&runtime).contains("No answer"));
    }
}

#[test]
fn a_switch_during_a_save_still_says_what_came_of_it() {
    for done in [Ok(()), Err(KeyFailure::Lost)] {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_owned());
        for id in ["beacon", "atlas"] {
            let session = Session {
                origin: "http://127.0.0.1:1".to_owned(),
                environment_id: id.to_owned(),
                label: id.to_owned(),
                token: "none".into(),
            };
            store.save(&session).expect("kept");
        }
        let (mut runtime, _mic) = ready_in(store);
        runtime.state.machines.current = Some("atlas".to_owned());
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_settings(Page::Voice);
        usage_scenes::session(main);
        offered(main, false, vec![Provider::Openai]);
        settle(&mut runtime);
        click(&mut runtime, "key-add-xai");
        typed(&mut runtime, "xai-not-real");
        click(&mut runtime, "voice-key-save");
        let number = key_asks(&runtime)[0].0;
        runtime.update(|app, tx| app.switch_machine("beacon", tx));
        settle(&mut runtime);
        let lost = done.is_err();
        let heard = Heard::Keyed(done);
        runtime.update(|app, _| app.parked_hears("atlas", Event::Voice { number, heard }));
        woken(&mut runtime);
        let (title, _) = toasted(&runtime).expect("said on the screen that is shown");
        let words = if lost {
            "No answer came from atlas: the xAI key may have been saved."
        } else {
            "xAI key saved on atlas."
        };
        assert_eq!(title, words);
    }
}

#[test]
fn what_came_of_a_key_waits_while_another_server_is_paired() {
    let (mut runtime, _mic) = key_settings();
    runtime.state.machines.current = Some("atlas".to_owned());
    click(&mut runtime, "key-remove-openai");
    say_to(&mut runtime, "voice-key-save");
    let number = key_asks(&runtime)[0].0;
    runtime.update(|app, _| app.add_machine());
    let heard = Heard::Keyed(Err(KeyFailure::Refused));
    runtime.update(|app, _| app.parked_hears("atlas", Event::Voice { number, heard }));
    woken(&mut runtime);
    runtime.update(App::leave_pairing);
    woken(&mut runtime);
    let (title, _) = toasted(&runtime).expect("said once a server is shown");
    assert!(
        title.starts_with("atlas refused the change. The OpenAI key"),
        "{title}"
    );
}

#[test]
fn a_lock_on_one_provider_leaves_the_other_keys() {
    let (mut runtime, _mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = dictation_scenes::config();
    config["managedPolicy"] = json!({"organization": "Acme",
        "lockedSettings": ["cloudSpeechCredentials.openai"]});
    main.set_config(&config);
    main.open_settings(Page::Voice);
    usage_scenes::session(main);
    offered(main, false, vec![Provider::Openai]);
    settle(&mut runtime);
    assert!(shown(&runtime).contains("Managed by Acme."));
    click(&mut runtime, "key-change-openai");
    assert!(main_of(&runtime).key_form().is_none());
    click(&mut runtime, "key-add-xai");
    assert!(main_of(&runtime).key_form().is_some());
}

#[test]
fn a_late_yes_does_not_undo_a_newer_choice_or_end_a_recording() {
    for recording in [false, true] {
        let (mut runtime, mic) = key_settings();
        click(&mut runtime, "key-add-openrouter");
        typed(&mut runtime, "sk-not-real");
        click(&mut runtime, "voice-key-save");
        let number = key_asks(&runtime)[0].0;
        runtime.update(|app, _| {
            app.main_mut().expect("the main screen").close_settings();
        });
        settle(&mut runtime);
        if recording {
            runtime.click("message");
            click(&mut runtime, "dictate");
        } else {
            runtime.update(|app, _| app.choose_voice(Chosen::Off));
        }
        let before = main_of(&runtime).voice_choice();
        saved(&mut runtime, number, Ok(()));
        assert_eq!(main_of(&runtime).voice_choice(), before);
        assert_eq!(mic.open.get(), u32::from(recording));
    }
}

/// Settings, Voice with a clock of the test's own, a microphone that counts and a made-up speaker.
fn mic_tested(name: &str) -> (Runtime<App>, Mic, Rc<Told>) {
    let folder = std::env::temp_dir().join(format!("talia-mic-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let host = host_with(Store::new(folder), || NOW.with(Cell::get));
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    dictation_scenes::ready(&mut runtime.state, false);
    let mic = Mic::default();
    let told = Rc::new(Told::default());
    let main = runtime.state.main_mut().expect("the main screen");
    main.dictation
        .set_up(Some(mic.microphone()), false, Chosen::Off);
    main.dictation.set_speaker(Some(speaker(&told)));
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    unfold(&mut runtime);
    (runtime, mic, told)
}

#[test]
fn a_test_of_the_microphone_is_recorded_and_played_here_only() {
    let (mut runtime, mic, told) = mic_tested("play");
    let before = asked(main_of(&runtime)).len();
    click(&mut runtime, "microphone-test");
    assert_eq!(mic.open.get(), 1);
    click(&mut runtime, "microphone-test");
    assert_eq!(mic.open.get(), 0, "stopped");
    click(&mut runtime, "microphone-play");
    click(&mut runtime, "microphone-play");
    let log = told.log.borrow().clone();
    assert!(log[0].starts_with("recording RIFF"), "a WAV file");
    assert_eq!(&log[1..], ["play", "pause"]);
    click(&mut runtime, "microphone-test-discard");
    assert!(runtime.find("microphone-test-panel").is_none());
    assert_eq!(told.log.borrow().last().map(String::as_str), Some("silent"));
    assert_eq!(asked(main_of(&runtime)).len(), before, "nothing is sent");
}

#[test]
fn a_test_of_the_microphone_ends_by_itself_and_never_keeps_it_open() {
    let (mut runtime, mic, _told) = mic_tested("ends");
    click(&mut runtime, "microphone-test");
    NOW.with(|now| now.set(now.get() + 10_000));
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0, "ten seconds");
    assert!(runtime.find("microphone-play").is_some());

    click(&mut runtime, "microphone-test");
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_settings();
    });
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0, "the page was left");

    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_settings(Page::Voice);
    });
    settle(&mut runtime);
    unfold(&mut runtime);
    click(&mut runtime, "microphone-test");
    mic.lost.set(true);
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(shown(&runtime).contains("The microphone disconnected."));

    mic.lost.set(false);
    mic.asks.set(true);
    click(&mut runtime, "microphone-test");
    assert!(shown(&runtime).contains("Opening microphone"));
    mic.allowed.set(Some(false));
    woken(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert!(runtime.find("microphone-play").is_none());
}

thread_local! {
    static NOW: Cell<i64> = const { Cell::new(scenes::NOW) };
}

/// `mod+shift+d`, the default of `composer.dictation`.
pub(crate) fn dictation_keys() -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    KeyEvent {
        key: Key::Command('d'),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            shift: true,
            ..Mods::default()
        },
    }
}

#[test]
fn the_keys_of_dictation_record_and_write_down_and_may_be_held() {
    let folder = std::env::temp_dir().join(format!("talia-dictation-keys-{}", std::process::id()));
    let host = host_with(Store::new(folder), || NOW.with(Cell::get));
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    dictation_scenes::ready(&mut runtime.state, false);
    let mic = Mic::default();
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    let main = runtime.state.main_mut().expect("the main screen");
    main.dictation.set_up(Some(mic.microphone()), false, openai);
    settle(&mut runtime);
    runtime.click("message");
    settle(&mut runtime);
    let press = |runtime: &mut Runtime<App>| {
        runtime.key(dictation_keys());
        settle(runtime);
        woken(runtime);
    };
    let up = |runtime: &mut Runtime<App>| {
        runtime.key_up(dictation_keys());
        settle(runtime);
        woken(runtime);
    };
    let later = |millis| NOW.with(|now| now.set(now.get() + millis));
    let mode = |runtime: &mut Runtime<App>, mode| {
        runtime.update(|app, _| app.choose_voice_device(|device| device.shortcut = mode));
        settle(runtime);
    };

    // "Hold": even a short press ends when let go.
    mode(&mut runtime, Shortcut::Hold);
    press(&mut runtime);
    later(100);
    up(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "short");

    // "Toggle": letting go after any time says nothing.
    mode(&mut runtime, Shortcut::Toggle);
    press(&mut runtime);
    later(900);
    up(&mut runtime);
    assert_eq!(mic.open.get(), 1);
    press(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "long");
    mode(&mut runtime, Shortcut::Auto);

    // A short press: it records until the keys are pressed again.
    press(&mut runtime);
    assert_eq!(mic.open.get(), 1);
    later(100);
    up(&mut runtime);
    assert_eq!(mic.open.get(), 1);
    press(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "first");

    // Held: letting go ends it, of the letter or of a modifier.
    press(&mut runtime);
    assert_eq!(mic.open.get(), 1);
    later(400);
    up(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    written(&mut runtime, "second");

    press(&mut runtime);
    later(400);
    for mods in [dictation_keys().mods, Mods::default()] {
        let held = PhysicalInput::Modifiers(mods);
        runtime.physical_key_input_with_modifier(held, None, None, None);
    }
    settle(&mut runtime);
    assert_eq!(mic.open.get(), 0);
}

#[test]
fn the_dictionary_is_kept_and_goes_with_a_recording() {
    let folder = std::env::temp_dir().join(format!("talia-voice-words-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let (mut runtime, _mic) = ready_in(Store::new(folder.clone()));
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_settings(Page::Voice);
    });
    settle(&mut runtime);

    let typed = |runtime: &mut Runtime<App>, words: &str| {
        for letter in words.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        runtime.key(KeyEvent::from(Key::Enter));
        settle(runtime);
    };
    click(&mut runtime, "voice-word");
    typed(&mut runtime, "Talia, Rune");
    click(&mut runtime, "alias:Talia");
    typed(&mut runtime, "tall ya");
    click(&mut runtime, "remove-word:Rune");
    unfold(&mut runtime);
    click(&mut runtime, "voice-fillers");

    let kept = Store::new(folder.clone()).voice_device();
    assert_eq!(kept.words.len(), 1);
    assert_eq!(kept.words[0].term, "Talia");
    assert_eq!(kept.words[0].aliases, ["tall ya"]);
    assert!(!kept.remove_fillers);
    assert!(kept.silence_filtering);

    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_settings();
    });
    settle(&mut runtime);
    click(&mut runtime, "dictate");
    let sent = asked(main_of(&runtime))
        .iter()
        .find_map(|ask| match ask {
            Ask::Start { options, .. } => Some(options.value()),
            _ => None,
        })
        .expect("a recording begun");
    assert_eq!(sent["speechRemoveFillerWords"], false);
    assert_eq!(sent["speechCustomWords"][0]["term"], "Talia");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn the_shortcut_does_what_its_mode_says() {
    let folder = std::env::temp_dir().join(format!("talia-voice-keys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let (mut runtime, _mic) = ready_in(Store::new(folder.clone()));
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_settings(Page::Voice);
    });
    settle(&mut runtime);
    unfold(&mut runtime);
    pick(&mut runtime, "voice-shortcut", "toggle");
    assert_eq!(
        Store::new(folder.clone()).voice_device().shortcut,
        Shortcut::Toggle
    );
    pick(&mut runtime, "voice-shortcut", "hold");
    assert_eq!(
        Store::new(folder.clone()).voice_device().shortcut,
        Shortcut::Hold
    );
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn words_are_cleaned_only_on_the_persons_word() {
    let folder = std::env::temp_dir().join(format!("talia-voice-clean-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let (mut runtime, _mic) = ready_in(Store::new(folder.clone()));
    let cleans = |runtime: &Runtime<App>| {
        asked(main_of(runtime))
            .iter()
            .filter_map(|ask| match ask {
                Ask::Clean { number, body } => Some((*number, body.clone())),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    written(&mut runtime, "as it is");
    assert!(cleans(&runtime).is_empty(), "off until the person says so");

    let settings = |runtime: &mut Runtime<App>, open: bool| {
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            if open {
                main.open_settings(Page::Voice);
            } else {
                main.close_settings();
            }
        });
        settle(runtime);
    };
    settings(&mut runtime, true);
    click(&mut runtime, "voice-cleanup");
    unfold(&mut runtime);
    click(&mut runtime, "voice-cue");
    for letter in "sorry".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    pick(&mut runtime, "voice-instructions-kind", "custom");
    let kept = Store::new(folder.clone()).voice_device();
    assert!(kept.cleanup && kept.own_instructions);
    assert_eq!(kept.cue, "sorry");
    click(&mut runtime, "voice-cue");
    for _ in 0..60 {
        runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    }
    settle(&mut runtime);
    let typed = main_of(&runtime).typed_cue().text.to_string();
    assert_eq!(typed.len(), 50, "{typed}");
    for _ in 0..45 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    settle(&mut runtime);
    assert_eq!(Store::new(folder.clone()).voice_device().cue, "sorry");
    assert!(!kept.instructions.is_empty());
    settings(&mut runtime, false);
    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    written(&mut runtime, "um so");
    let asked_for = cleans(&runtime);
    assert_eq!(asked_for.len(), 1);
    assert_eq!(asked_for[0].1["transcript"], "um so");
    assert_eq!(asked_for[0].1["draft"]["text"], "as it is");
    assert_eq!(asked_for[0].1["options"]["speechCorrectionWord"], "sorry");
    assert_eq!(
        asked_for[0].1["options"]["speechPostProcessingPrompt"]["mode"],
        "custom"
    );
    assert_eq!(label(&runtime, "dictate").as_deref(), Some("Skip cleanup"));
    heard(&mut runtime, Heard::Cleaned(Ok("So.".to_owned())));
    let draft = main_of(&runtime).draft.text.to_string();
    assert!(draft.ends_with("So."), "{draft}");

    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    written(&mut runtime, "kept raw");
    click(&mut runtime, "dictate");
    let draft = main_of(&runtime).draft.text.to_string();
    assert!(draft.ends_with("kept raw"), "{draft}");
    let _ = std::fs::remove_dir_all(folder);
}

/// A screen that has the person's word for cleanup, and a message field one can dictate into.
fn cleaning(folder: &tempfile::TempDir) -> Runtime<App> {
    let (mut runtime, _) = ready_in(Store::new(folder.path().to_owned()));
    runtime.update(|app, _| app.choose_voice_device(VoiceDevice::switch_cleanup));
    settle(&mut runtime);
    runtime.click("message");
    runtime
}

fn clean_bodies(runtime: &Runtime<App>) -> Vec<serde_json::Value> {
    asked(main_of(runtime))
        .iter()
        .filter_map(|ask| match ask {
            Ask::Clean { body, .. } => Some(body.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn cleanup_is_sent_the_draft_of_when_the_recording_began() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = cleaning(&folder);
    let insert = |runtime: &mut Runtime<App>, words: &str| {
        runtime
            .state
            .main_mut()
            .expect("the main screen")
            .draft
            .insert(words);
    };
    insert(&mut runtime, "Before.");
    click(&mut runtime, "dictate");
    insert(&mut runtime, " a-key-typed-later");
    click(&mut runtime, "dictate");
    written(&mut runtime, "um so");
    let bodies = clean_bodies(&runtime);
    assert_eq!(bodies.len(), 1);
    assert_eq!(bodies[0]["draft"]["text"], "Before.");

    // A question arrives, and the field now holds a half-typed answer.
    heard(&mut runtime, Heard::Cleaned(Ok("So.".to_owned())));
    click(&mut runtime, "dictate");
    arrives(&mut runtime, "question", "limit");
    insert(&mut runtime, "an answer, half typed");
    click(&mut runtime, "dictate");
    written(&mut runtime, "and more");
    let bodies = clean_bodies(&runtime);
    assert!(
        !bodies[1].to_string().contains("half typed"),
        "{}",
        bodies[1]
    );
}

#[test]
fn cleanup_taken_back_and_given_again_does_not_clean_a_running_recording() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = cleaning(&folder);
    click(&mut runtime, "dictate");
    for _ in 0..2 {
        runtime.update(|app, _| app.choose_voice_device(VoiceDevice::switch_cleanup));
    }
    settle(&mut runtime);
    click(&mut runtime, "dictate");
    written(&mut runtime, "as heard");
    assert!(clean_bodies(&runtime).is_empty());
    assert_eq!(draft(&runtime), "as heard");
}

#[test]
fn a_dictated_comment_is_cleaned_with_the_comment_as_its_draft() {
    let folder = tempfile::tempdir().expect("a folder");
    let kept = folder.path().to_owned();
    let scene = scene_with(kept, "cite-comment", SIZE, || scenes::NOW);
    let (mut runtime, _) = commenting_of(scene);
    runtime.update(|app, _| app.choose_voice_device(VoiceDevice::switch_cleanup));
    settle(&mut runtime);
    click(&mut runtime, "comment-dictate");
    click(&mut runtime, "comment-dictate");
    written(&mut runtime, "um on still ones");
    let bodies = clean_bodies(&runtime);
    assert_eq!(bodies[0]["draft"]["text"], "Only on calm ones?");
    assert_eq!(
        label(&runtime, "comment-dictate").as_deref(),
        Some("Skip cleanup")
    );
    click(&mut runtime, "comment-dictate");
    assert_eq!(
        said_of(&runtime).as_deref(),
        Some("Only on calm ones? um on still ones")
    );
    let cancelled = asked(main_of(&runtime))
        .iter()
        .any(|ask| matches!(ask, Ask::Cancel { .. }));
    assert!(cancelled, "the request is given up");
}

/// The patch of the last change of the server's settings, and the number of the call.
fn changed(runtime: &Runtime<App>) -> (u64, serde_json::Value) {
    let last = { actions(runtime).iter().rev() }.find_map(|action| match action {
        Action::Call { number, call } if call.method == "server.updateSettings" => {
            Some((*number, call.payload["patch"].clone()))
        }
        _ => None,
    });
    last.expect("a change of the settings")
}

#[test]
fn the_shared_words_are_the_servers_and_a_project_keeps_its_own() {
    let folder = std::env::temp_dir().join(format!("talia-shared-words-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let (mut runtime, _mic) = ready_in(Store::new(folder.clone()));
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .open_settings(Page::Voice);
    });
    settle(&mut runtime);
    let press = |runtime: &mut Runtime<App>, key: &str| {
        runtime.update(|_, tx| tx.scroll_center(key.to_owned()));
        settle(runtime);
        click(runtime, key);
    };
    let typed = |runtime: &mut Runtime<App>, words: &str| {
        for letter in words.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        runtime.key(KeyEvent::from(Key::Enter));
        settle(runtime);
    };
    let word = |term: &str| json!({ "term": term, "aliases": [] });

    unfold(&mut runtime);
    press(&mut runtime, "voice-shared-word");
    typed(&mut runtime, "Talia, Rune");
    assert_eq!(
        changed(&runtime).1["speechProjectCustomWords"],
        json!([word("Talia"), word("Rune")])
    );
    // The next change builds on it before the server has answered.
    press(&mut runtime, "shared-remove-word:Rune");
    assert_eq!(
        changed(&runtime).1["speechProjectCustomWords"],
        json!([word("Talia")])
    );
    // The device's own are untouched.
    assert!(Store::new(folder.clone()).voice_device().words.is_empty());

    // A project starts from the server's list and keeps its own.
    let project = main_of(&runtime).view.shell.projects[0].id.clone();
    let scoped = project.clone();
    runtime.update(move |app, _| {
        app.main_mut()
            .expect("the main screen")
            .set_settings_scope(Some(scoped));
    });
    settle(&mut runtime);
    let why = "Saved on this device. Select All projects to change it.";
    let says = |one: &Option<String>| one.as_deref() == Some(why);
    let elements = runtime.elements();
    assert!(
        elements
            .iter()
            .any(|one| says(&one.text) || says(&one.label))
    );
    press(&mut runtime, "voice-shared-word");
    typed(&mut runtime, "Nix");
    let entry = changed(&runtime).1["projectSettingsOverrides"][&project].clone();
    assert_eq!(
        entry["speechProjectCustomWords"],
        json!([word("Talia"), word("Nix")])
    );
    // The way back to the server's list, which the project's was made from.
    press(&mut runtime, "reset-speech-project-dictionary");
    let entry = changed(&runtime).1["projectSettingsOverrides"][&project].clone();
    assert!(entry["speechProjectCustomWords"].is_null(), "{entry}");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn shared_words_that_were_not_read_are_never_replaced() {
    let (mut runtime, _mic) = ready();
    let sent = |runtime: &Runtime<App>| {
        let all = actions(runtime).iter();
        all.filter(|action| {
            matches!(action, Action::Call { call, .. } if call.method == "server.updateSettings")
        })
        .count()
    };
    let unreadable = json!([{ "term": "Talia", "aliases": [] }, "Rune"]);
    // Settings without the key, then a list with one entry of an unknown shape.
    for list in [None, Some(unreadable)] {
        let mut config = dictation_scenes::config();
        let settings = config["settings"].as_object_mut().expect("the settings");
        settings.remove("speechProjectCustomWords");
        if let Some(list) = list {
            settings.insert("speechProjectCustomWords".to_owned(), list);
        }
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            main.set_config(&config);
            main.open_settings(Page::Voice);
        });
        settle(&mut runtime);
        unfold(&mut runtime);
        assert!(runtime.find("voice-words").is_some());
        assert!(runtime.find("voice-shared-words").is_none());
        let before = sent(&runtime);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            *main.word_field(Book::Shared) = rune::TextEdit::new("Nix");
            app.add_words(Book::Shared);
            app.remove_word(Book::Shared, "Talia");
        });
        settle(&mut runtime);
        assert_eq!(sent(&runtime), before);
    }
}

#[test]
fn a_cleanup_can_be_skipped_from_another_thread() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = cleaning(&folder);
    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    written(&mut runtime, "as heard");
    let main = runtime.state.main_mut().expect("the main screen");
    let first = main.thread_id().expect("a thread").to_owned();
    let second = main.view.shell.threads.iter().find(|one| one.id != first);
    let second = second.expect("another").id.clone();
    main.open_thread(&second);
    settle(&mut runtime);
    assert_eq!(label(&runtime, "dictate").as_deref(), Some("Skip cleanup"));
    click(&mut runtime, "dictate");
    assert_eq!(
        label(&runtime, "dictate").as_deref(),
        Some("Start voice input")
    );
}

#[test]
fn a_model_of_its_own_for_cleanup_is_a_setting_of_the_server() {
    let key = "speechPostProcessingModelSelection";
    let switch = "own-speech-post-processing-model";
    // A connection that may not change settings shows the switch and takes no press.
    for may in [false, true] {
        let folder = tempfile::tempdir().expect("a folder");
        let (mut runtime, _) = ready_in(Store::new(folder.path().to_owned()));
        runtime.update(|app, _| {
            app.choose_voice_device(VoiceDevice::switch_cleanup);
            let main = app.main_mut().expect("the main screen");
            main.open_settings(Page::Voice);
        });
        settle(&mut runtime);
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the main screen");
            let scopes: &[&str] = if may { &["settings:write"] } else { &[] };
            talia_native::usage_scenes::session_with(main, scopes);
        });
        settle(&mut runtime);
        unfold(&mut runtime);
        runtime.update(|_, tx| tx.scroll_center(switch.to_owned()));
        settle(&mut runtime);
        let before = actions(&runtime).len();
        click(&mut runtime, switch);
        if may {
            let patch = changed(&runtime).1;
            assert!(patch[key]["model"].is_string(), "{patch}");
        } else {
            assert_eq!(actions(&runtime).len(), before);
        }
    }
}

/// What the server cleans with is what the row says: not a model whose provider is gone.
#[test]
fn a_cleanup_model_whose_provider_is_gone_gives_way_to_the_text_model() {
    let folder = tempfile::tempdir().expect("a folder");
    let (mut runtime, _) = ready_in(Store::new(folder.path().to_owned()));
    let mut config = dictation_scenes::config();
    let provider = config["providers"][0].clone();
    let model = provider["models"][0].clone();
    config["settings"]["textGenerationModelSelection"] =
        json!({"instanceId": provider["instanceId"], "model": model["slug"]});
    config["settings"]["speechPostProcessingModelSelection"] =
        json!({"instanceId": "gone-away", "model": "ghost-model"});
    runtime.update(move |app, _| {
        app.choose_voice_device(VoiceDevice::switch_cleanup);
        let main = app.main_mut().expect("the main screen");
        main.set_config(&config);
        main.open_settings(Page::Voice);
    });
    settle(&mut runtime);
    unfold(&mut runtime);
    let elements = runtime.elements();
    let says = |words: &str| {
        let has = |one: &Option<String>| one.as_deref().is_some_and(|one| one.contains(words));
        elements.iter().any(|one| has(&one.text) || has(&one.label))
    };
    // A Claude model's button leaves out the "Claude" of its name.
    let name = model["name"].as_str().expect("a name");
    let name = name.strip_prefix("Claude ").unwrap_or(name);
    assert!(!says("ghost-model"));
    assert!(says(name), "{name}");
}

#[test]
fn a_transcript_is_cleaned_by_a_text_generator_and_by_no_model_that_writes_none() {
    let key = "speechPostProcessingModelSelection";
    let folder = tempfile::tempdir().expect("a folder");
    let (mut runtime, _) = ready_in(Store::new(folder.path().to_owned()));
    let mut config = dictation_scenes::config();
    config["settings"]["textGenerators"] = json!({"openai": {"kind": "openaiCompatible",
        "baseUrl": "https://api.openai.com/v1", "apiKey": "", "enabled": true}});
    let reef = json!({"instanceId": "reef", "driver": "pi", "displayName": "Reef",
        "enabled": true, "installed": true, "status": "ready", "models": [
            {"slug": "reef-tide", "name": "Tide", "supportsTextGeneration": false},
            {"slug": "reef-buoy", "name": "Buoy"}]});
    let providers = config["providers"].as_array_mut().expect("providers");
    providers.push(reef);
    config["settings"][key] = json!({"instanceId": "reef", "model": "reef-tide"});
    let given = config.clone();
    runtime.update(move |app, _| {
        app.choose_voice_device(VoiceDevice::switch_cleanup);
        let main = app.main_mut().expect("the main screen");
        main.set_config(&given);
        main.open_settings(Page::Voice);
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        talia_native::usage_scenes::session_with(main, &["settings:write"]);
    });
    settle(&mut runtime);
    unfold(&mut runtime);
    let models = json!({"models": [{"id": "wave-1", "name": "Wave"}]});
    crate::report_box::answer(&mut runtime, "server.listTextGeneratorModels", Ok(models));
    let says = |runtime: &Runtime<App>, words: &str| {
        let all = runtime.elements().into_iter();
        { all }.any(|one| one.text.as_deref() == Some(words))
    };
    assert!(says(&runtime, "Buoy") && !says(&runtime, "Tide"));
    runtime.update(|_, tx| tx.scroll_center("cleanup-model-trigger".to_owned()));
    settle(&mut runtime);
    click(&mut runtime, "cleanup-model-trigger");
    assert!(!says(&runtime, "Tide"));
    crate::setting_models::take_model(&mut runtime, "openai", "wave-1");
    let wave = json!({"instanceId": "openai", "model": "wave-1"});
    assert_eq!(changed(&runtime).1, json!({key: wave}));
    config["settings"][key] = wave;
    runtime.update(move |app, _| {
        app.main_mut().expect("the main screen").set_config(&config);
    });
    settle(&mut runtime);
    assert!(says(&runtime, "Wave"));
}

#[test]
fn every_look_for_microphones_says_what_came_of_it() {
    let folder = tempfile::tempdir().expect("a folder");
    let host = host_with(Store::new(folder.path().to_owned()), || NOW.with(Cell::get));
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    dictation_scenes::ready(&mut runtime.state, false);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    unfold(&mut runtime);
    let said = |runtime: &Runtime<App>| label(runtime, "microphone-looked").unwrap_or_default();

    // Without a way to look the button is off and says why.
    assert!(said(&runtime).contains("no list of microphones"));
    let elements = runtime.elements();
    let button = { elements.into_iter() }
        .find(|element| element.key.as_deref() == Some("microphone-refresh"))
        .expect("the button");
    assert!(button.disabled && button.help.is_some());
    crate::dimmed_once(&runtime, "microphone-refresh");

    let found = Rc::new(RefCell::new(Vec::new()));
    let listed = found.clone();
    let main = runtime.state.main_mut().expect("the main screen");
    let list = Rc::new(move || listed.borrow().clone());
    main.dictation.set_microphones(list, VoiceDevice::default());
    click(&mut runtime, "microphone-refresh");
    let first = said(&runtime);
    assert!(
        first.starts_with("No microphone found · looked at "),
        "{first}"
    );

    // A second look, with nothing new, is seen too.
    NOW.with(|now| now.set(now.get() + 1_000));
    click(&mut runtime, "microphone-refresh");
    let second = said(&runtime);
    assert!(second.starts_with("No microphone found · "), "{second}");
    assert_ne!(first, second);

    found.borrow_mut().push(ChosenMicrophone {
        id: "head".to_owned(),
        name: "Headset".to_owned(),
    });
    click(&mut runtime, "microphone-refresh");
    assert!(said(&runtime).starts_with("Found Headset · "));
    click(&mut runtime, "microphone-refresh");
    assert!(said(&runtime).starts_with("No other microphone found · "));
}

/// Where the element with this key is drawn: x, y, width and height.
pub(crate) fn drawn(runtime: &Runtime<App>, key: &str) -> Option<[f32; 4]> {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
    found.map(|one| one.rect)
}

pub(crate) fn right_click_microphone(runtime: &mut Runtime<App>) {
    let [x, y, w, h] = drawn(runtime, "dictate").expect("the microphone");
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
}

/// What the open menu offers.
pub(crate) fn offers(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    let entries = elements.filter(|one| one.role == "menuitem");
    entries
        .filter_map(|one| Some(one.accessible_name?.to_string()))
        .collect()
}

#[test]
fn a_right_click_on_the_microphone_finishes_or_drops_the_recording() {
    let (mut runtime, mic) = ready();
    // Nothing to cancel, no menu.
    right_click_microphone(&mut runtime);
    assert!(offers(&runtime).is_empty());

    click(&mut runtime, "dictate");
    woken(&mut runtime);
    right_click_microphone(&mut runtime);
    assert_eq!(offers(&runtime), ["Stop voice input", "Cancel voice input"]);
    choose(&mut runtime, "Stop voice input");
    assert_eq!((mic.open.get(), finished(&runtime)), (0, 1));

    // While the words are written down only Cancel is left, on a button that takes no press.
    right_click_microphone(&mut runtime);
    assert_eq!(offers(&runtime), ["Cancel voice input"]);
    choose(&mut runtime, "Cancel voice input");
    assert_eq!(cancelled(&runtime), 1);
    assert_eq!(button(&runtime).as_deref(), Some("Start voice input"));
}

#[test]
fn the_line_of_levels_floats_from_the_first_word_to_the_last_one_written() {
    let (mut runtime, _mic) = ready();
    assert!(drawn(&runtime, "dictation-level").is_none());
    let before = drawn(&runtime, "dictate").expect("the microphone");

    click(&mut runtime, "dictate");
    woken(&mut runtime);
    let line = drawn(&runtime, "dictation-level").expect("the line");
    assert!(line[2] > 192.0 && line[3] == 32.0, "{line:?}");
    // It takes no room: the composer stays where it was.
    let button_now = drawn(&runtime, "dictate").expect("the microphone");
    assert_eq!(button_now[1], before[1]);
    assert!(line[1] + line[3] < before[1], "{line:?} over {before:?}");

    click(&mut runtime, "dictate");
    assert!(drawn(&runtime, "dictation-level").is_some());
    written(&mut runtime, "Heard.");
    assert!(drawn(&runtime, "dictation-level").is_none());
}

/// The caret is in the comment of a pull request's page, and the conversation of that page's
/// thread is in the pane beside.
#[test]
fn the_keys_of_dictation_speak_into_a_comment_beside_its_conversation() {
    let mut runtime = crate::scene_in("pull-help-right", (2800.0, 2400.0), || scenes::NOW);
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    let page = talia_native::comment_help_scenes::page_pane(main).expect("the page");
    let talk = main
        .in_pane(page, |main| main.talk_pane())
        .expect("the pane");
    assert_ne!(talk, page, "the conversation is beside the page");
    settle(&mut runtime);
    click(&mut runtime, "pull-draft");
    runtime.key(dictation_keys());
    settle(&mut runtime);
    heard(&mut runtime, Heard::Transcript("Heard.".to_owned()));
    let main = runtime.state.main_mut().expect("the main screen");
    let comment = main.in_pane(page, |main| main.pull_draft().text.to_string());
    let message = main.in_pane(talk, |main| main.draft_words());
    assert_eq!(
        [comment.as_deref(), message.as_deref()],
        [Some("Heard."), Some("")]
    );
}

#[test]
fn a_comment_keeps_its_words_in_the_field_while_it_is_dictated_into() {
    let shown = |runtime: &Runtime<App>| {
        let nodes = runtime.accessibility_tree().nodes;
        let comment = nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some("Comment on selected text"));
        let (_, node) = comment.expect("the comment's field");
        node.value().map(str::to_owned)
    };
    let (mut runtime, _mic) = commenting();
    click(&mut runtime, "comment-dictate");
    // An empty field would draw "Add an optional comment..." over the words.
    assert_eq!(shown(&runtime).as_deref(), Some("Only on calm ones?"));
    // And nothing typed gets in while the words are recorded.
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    settle(&mut runtime);
    assert_eq!(said_of(&runtime).as_deref(), Some("Only on calm ones?"));
}
