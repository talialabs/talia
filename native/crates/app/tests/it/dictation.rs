//! Dictating into the message field. The microphone here is made up and counts how often it is
//! open: it must be exactly while the button says so.

use std::cell::Cell;
use std::rc::Rc;

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::app::dictation::Microphone;
use talia_native::app::settings::Page;
use talia_native::dictation_scenes::{self, asked, offered, told};
use talia_native::microphone::Recording;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::dictation::{Ask, Chosen, Failure, Heard, Provider, Way};
use talia_native_client::{Action, Store};

use crate::window::{actions, main_of};
use crate::{scene, settle};

/// How many recordings are open now, and how many there were.
#[derive(Default, Clone)]
struct Mic {
    open: Rc<Cell<u32>>,
    opened: Rc<Cell<u32>>,
    /// The input has gone away.
    lost: Rc<Cell<bool>>,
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
        Rc::new(move |mut hear, _| {
            mic.open.set(mic.open.get() + 1);
            mic.opened.set(mic.opened.get() + 1);
            hear(&dictation_scenes::voice());
            let guard = Guard(Rc::clone(&mic.open));
            let lost = Rc::clone(&mic.lost);
            Ok(Recording {
                rate: 16_000,
                lost: Box::new(move || {
                    let _open = &guard;
                    lost.get()
                }),
            })
        })
    }
}

/// A thread of a server with keys, `OpenAI` chosen, and a microphone that counts.
fn ready() -> (Runtime<App>, Mic) {
    let folder = std::env::temp_dir().join(format!("talia-dictation-{}", std::process::id()));
    let host = host_with(Store::new(folder), || scenes::NOW);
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
fn woken(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
    woken(runtime);
}

fn heard(runtime: &mut Runtime<App>, what: Heard) {
    told(runtime.state.main_mut().expect("the main screen"), what);
    settle(runtime);
    woken(runtime);
}

fn written(runtime: &mut Runtime<App>, words: &str) {
    heard(runtime, Heard::Transcript(words.to_owned()));
}

fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    Some(element.label.clone().unwrap_or_default())
}

fn button(runtime: &Runtime<App>) -> Option<String> {
    label(runtime, "dictate")
}

fn draft(runtime: &Runtime<App>) -> String {
    main_of(runtime).draft.text.to_string()
}

fn sent(runtime: &Runtime<App>) -> Vec<String> {
    actions(runtime)
        .iter()
        .filter_map(|action| match action {
            Action::Send { message, .. } => Some(message.text.clone()),
            _ => None,
        })
        .collect()
}

fn finished(runtime: &Runtime<App>) -> usize {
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
fn there_is_no_button_without_a_microphone_or_a_way() {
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
    assert_eq!(button(&runtime), None);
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
    assert_eq!(button(&runtime).as_deref(), Some("Finish voice input"));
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
    assert_eq!(button(&runtime).as_deref(), Some("Transcribing"));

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

#[test]
fn another_thread_closes_the_microphone_and_the_words_stay_with_the_first() {
    let (mut runtime, mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    let first = main.thread_id().expect("a thread").to_owned();
    let second = main.view.shell.threads.iter().find(|one| one.id != first);
    let second = second.expect("another").id.clone();
    click(&mut runtime, "dictate");

    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(&second);
    settle(&mut runtime);
    assert_eq!(mic.open.get(), 0);
    assert_eq!(finished(&runtime), 1);
    // One recording at a time.
    click(&mut runtime, "dictate");
    assert_eq!(mic.opened.get(), 1);

    written(&mut runtime, "For the first one.");
    assert_eq!(draft(&runtime), "");
    assert!(sent(&runtime).is_empty());
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(&first);
    settle(&mut runtime);
    assert_eq!(draft(&runtime), "For the first one.");
}

#[test]
fn the_microphone_closes_when_its_button_goes_out_of_sight_and_with_the_window() {
    let (mut runtime, mic) = ready();
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Appearance);
    woken(&mut runtime);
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
    assert_eq!(button(&runtime).as_deref(), Some("Transcribing"));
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
    assert_eq!(button(&runtime).as_deref(), Some("Finish voice input"));
}

#[test]
fn sound_goes_to_a_provider_only_after_the_user_has_read_where() {
    let (mut runtime, mic) = ready();
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    offered(main, false, vec![Provider::Openai, Provider::Xai]);
    settle(&mut runtime);

    click(&mut runtime, "voice:off");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Off);
    assert_eq!(main_of(&runtime).voice_way(), None);

    click(&mut runtime, "voice:xai");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Off);
    assert!(runtime.find("voice-use").is_some());
    click(&mut runtime, "voice-cancel");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Off);

    click(&mut runtime, "voice:xai");
    click(&mut runtime, "voice-use");
    let xai = Chosen::Way(Way::Cloud(Provider::Xai));
    assert_eq!(main_of(&runtime).voice_choice(), xai);
    assert!(runtime.find("voice-use").is_none());
    assert_eq!(mic.opened.get(), 0);
}
