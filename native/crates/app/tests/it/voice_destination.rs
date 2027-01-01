//! Where dictation goes, with two servers: one choice for both, the sound carried to the other one
//! and its words back, and the page Voice of the one with the model of the other.

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::dictation_scenes::{self, asked, listed, offered, told};
use talia_native::{SIZE, host_with, scenes, usage_scenes};
use talia_native_client::connection::State;
use talia_native_client::dictation::{
    Ask, Chosen, Destination, Failure, Heard, ModelChange, Provider, Way,
};
use talia_native_client::{Event, Store};

use crate::dictation::{Mic, button, click, draft, label, pick, unfold, woken};
use crate::settle;
use crate::threads::say_to;
use crate::window::{main_of, toasted};

const NEAR: &str = "env-near";
const FAR: &str = "env-far";

fn far(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.scripted_aside(FAR).expect("Far")
}

/// "Near" is shown and sends sound to providers only; "Far" has an engine of its own. Nothing is
/// chosen. `local`: Far runs on this machine.
fn two_servers(local: bool) -> (tempfile::TempDir, Runtime<App>, Mic) {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().to_owned());
    let host = host_with(store, || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let mic = Mic::default();
    dictation_scenes::ready(&mut runtime.state, false);
    runtime.state.put_aside_scripted(FAR);
    dictation_scenes::ready(&mut runtime.state, false);
    runtime.state.name_scripted(NEAR);
    let there = far(&mut runtime);
    there.environment = "Far".to_owned();
    let mut config = dictation_scenes::config();
    config["environment"]["capabilities"]["voiceTranscription"] = serde_json::json!(true);
    there.set_config(&config);
    there.may_write(Some(true));
    there
        .dictation
        .set_up(Some(mic.microphone()), local, Chosen::Nothing);
    offered(there, true, vec![Provider::Openai]);
    let here = runtime.state.main_mut().expect("Near");
    here.environment = "Near".to_owned();
    here.dictation
        .set_up(Some(mic.microphone()), false, Chosen::Nothing);
    settle(&mut runtime);
    woken(&mut runtime);
    (folder, runtime, mic)
}

fn starts(main: &Main) -> Vec<Way> {
    let start = |ask: &&Ask| match ask {
        Ask::Start { way, .. } => Some(*way),
        _ => None,
    };
    asked(main).iter().filter_map(start).collect()
}

#[test]
fn one_choice_holds_for_both_servers_and_is_kept() {
    let (folder, mut runtime, _mic) = two_servers(false);
    let off = "Voice input is off. Turn it on in Settings > Voice.";
    assert_ne!(button(&runtime).as_deref(), Some("Start voice input"));
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    pick(&mut runtime, "voice-destination", "server:env-far");
    let engine = Chosen::Way(Way::Server);
    assert_eq!(main_of(&runtime).voice_choice(), engine);
    assert_eq!(main_of(&runtime).voice_at(), Some(FAR));
    let there = far(&mut runtime);
    assert_eq!((there.voice_choice(), there.voice_at()), (engine, None));
    let kept = Store::new(folder.path().to_owned()).voice_destination();
    let expected = Destination::Server {
        environment: FAR.to_owned(),
        way: Way::Server,
    };
    assert_eq!(kept, Some(expected));

    pick(&mut runtime, "voice-destination", "off");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Off);
    assert_eq!(far(&mut runtime).voice_choice(), Chosen::Off);
    // What does not depend on a destination stays.
    unfold(&mut runtime);
    for key in ["voice-silence", "voice-fillers", "microphone-test"] {
        assert!(runtime.find(key).is_some(), "{key}");
    }
    for key in ["voice-language", "voice-model", "speech-models"] {
        assert!(runtime.find(key).is_none(), "{key}");
    }
    let main = runtime.state.main_mut().expect("Near");
    main.close_settings();
    settle(&mut runtime);
    assert_eq!(button(&runtime).as_deref(), Some(off));
}

#[test]
fn sound_is_carried_to_the_chosen_server_and_its_words_come_back() {
    let (_folder, mut runtime, mic) = two_servers(false);
    runtime.update(|app, _| app.send_voice_to(FAR, Way::Server));
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(button(&runtime).as_deref(), Some("Start voice input"));
    let main = runtime.state.main_mut().expect("Near");
    main.draft.replace_text("Please ");
    click(&mut runtime, "dictate");
    assert_eq!(mic.open_now(), 1);
    assert_eq!(starts(far(&mut runtime)), [Way::Server]);
    assert!(starts(main_of(&runtime)).is_empty());
    let partial = Heard::Partial {
        committed: "check ".to_owned(),
        tentative: "this".to_owned(),
    };
    told(far(&mut runtime), partial);
    woken(&mut runtime);
    assert!(label(&runtime, "dictation-preview").is_some());

    click(&mut runtime, "dictate");
    assert_eq!(mic.open_now(), 0);
    let there = asked(far(&mut runtime));
    assert!(there.iter().any(|ask| matches!(ask, Ask::Audio { .. })));
    assert!(there.iter().any(|ask| matches!(ask, Ask::Finish { .. })));
    let words = "check this lamp".to_owned();
    told(far(&mut runtime), Heard::Transcript(words));
    woken(&mut runtime);
    assert_eq!(draft(&runtime), "Please check this lamp");
    assert_eq!(far(&mut runtime).draft_words(), "");

    // Given up here: there too.
    click(&mut runtime, "dictate");
    runtime.update(|app, _| app.choose_voice(Chosen::Off));
    woken(&mut runtime);
    assert_eq!(mic.open_now(), 0);
    let last = asked(far(&mut runtime)).into_iter().rev();
    let mut last = last.filter(|ask| !matches!(ask, Ask::Offer { .. } | Ask::ModelsUnseen));
    assert!(matches!(last.next(), Some(Ask::Cancel { .. })));
}

#[test]
fn the_server_on_this_machine_is_ready_and_the_first_press_chooses_it() {
    let (folder, mut runtime, _mic) = two_servers(true);
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Nothing);
    assert_eq!(main_of(&runtime).voice_place(), Some(FAR));
    assert_eq!(button(&runtime).as_deref(), Some("Start voice input"));
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    let about = "Your first dictation uses Far, so audio stays on this computer.";
    let said = { runtime.elements().into_iter() }.any(|one| one.text.as_deref() == Some(about));
    assert!(said);
    let main = runtime.state.main_mut().expect("Near");
    main.close_settings();
    settle(&mut runtime);

    let kept = || Store::new(folder.path().to_owned()).voice_destination();
    assert_eq!(kept(), None);
    click(&mut runtime, "dictate");
    assert_eq!(starts(far(&mut runtime)), [Way::Server]);
    let expected = Destination::Server {
        environment: FAR.to_owned(),
        way: Way::Server,
    };
    assert_eq!(kept(), Some(expected));
}

#[test]
fn the_page_shows_the_chosen_servers_model_and_downloads_it_there() {
    let (_folder, mut runtime, _mic) = two_servers(false);
    runtime.update(|app, _| app.send_voice_to(FAR, Way::Server));
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    woken(&mut runtime);
    let there = far(&mut runtime);
    listed(there, &[("Large", "downloadable", 0, true)]);
    settle(&mut runtime);
    assert_eq!(
        label(&runtime, "voice-model").as_deref(),
        Some("Model: Large · 200 MB · Not downloaded")
    );
    click(&mut runtime, "voice-model-download");
    let changes = |main: &Main| {
        let change = |ask: &&Ask| match ask {
            Ask::Model { change, id, .. } => Some((*change, id.clone())),
            _ => None,
        };
        asked(main).iter().filter_map(change).collect::<Vec<_>>()
    };
    let download = (ModelChange::Download, "large".to_owned());
    assert_eq!(changes(far(&mut runtime)), [download]);
    assert!(changes(main_of(&runtime)).is_empty());

    // The page is left: the other server's list is not looked at any more.
    let main = runtime.state.main_mut().expect("Near");
    main.close_settings();
    settle(&mut runtime);
    woken(&mut runtime);
    let asks = asked(far(&mut runtime));
    assert!(matches!(asks.last(), Some(Ask::ModelsUnseen)));
}

/// A provider is asked about on the server it is reached through, over the page of another.
#[test]
fn a_provider_of_the_other_server_is_agreed_to_before_sound_goes_there() {
    let (_folder, mut runtime, _mic) = two_servers(false);
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    pick(&mut runtime, "voice-destination", "openai:env-far");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Nothing);
    let named = { runtime.elements().into_iter() }
        .filter_map(|one| one.text)
        .any(|text| text.contains("Far sends your recording"));
    assert!(named);
    say_to(&mut runtime, "voice-use");
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    assert_eq!(main_of(&runtime).voice_choice(), openai);
    assert_eq!(main_of(&runtime).voice_at(), Some(FAR));
    assert!(runtime.find("voice-use").is_none());
}

/// Its first key is asked for as soon as the other server has said that this device may save one,
/// and saving it turns dictation on there.
#[test]
fn a_first_key_saved_on_the_other_server_is_used_there_at_once() {
    let (_folder, mut runtime, _mic) = two_servers(false);
    far(&mut runtime).may_write(None);
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    pick(&mut runtime, "voice-destination", "xai:env-far");
    assert!(runtime.find("voice-key-field").is_none());
    usage_scenes::session_with(far(&mut runtime), &["settings:write"]);
    woken(&mut runtime);
    assert!(runtime.find("voice-key-field").is_some());
    // It has the keyboard as it appears.
    for letter in "made-up-key".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    click(&mut runtime, "voice-key-save");
    assert_eq!(main_of(&runtime).voice_choice(), Chosen::Nothing);
    let there = far(&mut runtime);
    let number = asked(there).into_iter().rev().find_map(|ask| match ask {
        Ask::Key { number, .. } => Some(*number),
        _ => None,
    });
    let number = number.expect("a key for Far");
    there.heard(Event::Voice {
        number,
        heard: Heard::Keyed(Ok(())),
    });
    woken(&mut runtime);
    let xai = Chosen::Way(Way::Cloud(Provider::Xai));
    assert_eq!(main_of(&runtime).voice_choice(), xai);
    assert_eq!(main_of(&runtime).voice_at(), Some(FAR));
}

/// The sound that the other server keeps to be tried again is let go where nobody can ask for it.
#[test]
fn a_recording_kept_there_goes_when_its_own_server_is_paired_again() {
    for tried in [false, true] {
        let (_folder, mut runtime, _mic) = two_servers(false);
        runtime.update(|app, _| app.send_voice_to(FAR, Way::Server));
        woken(&mut runtime);
        click(&mut runtime, "dictate");
        click(&mut runtime, "dictate");
        let failed = || {
            Heard::Failed(Failure {
                message: "Busy.".to_owned(),
                again: true,
            })
        };
        told(far(&mut runtime), failed());
        woken(&mut runtime);
        if tried {
            // Once more, and it fails after the new pairing.
            click(&mut runtime, "dictate");
            let there = asked(far(&mut runtime));
            assert!(there.iter().any(|ask| matches!(ask, Ask::Again { .. })));
        }
        runtime.update(|app, _| app.replace_scripted());
        woken(&mut runtime);
        if tried {
            told(far(&mut runtime), failed());
            woken(&mut runtime);
        }
        let there = asked(far(&mut runtime));
        let gone = there.iter().any(|ask| matches!(ask, Ask::Cancel { .. }));
        assert!(gone, "tried: {tried}");
    }
}

#[test]
fn a_model_tried_on_the_other_server_ends_what_is_recorded_here() {
    let (_folder, mut runtime, mic) = two_servers(false);
    runtime.update(|app, _| app.send_voice_to(FAR, Way::Server));
    woken(&mut runtime);
    click(&mut runtime, "dictate");
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    woken(&mut runtime);
    listed(far(&mut runtime), &[("Small", "installed", 0, true)]);
    settle(&mut runtime);
    assert_eq!(mic.open_now(), 1, "it goes on behind the settings");
    unfold(&mut runtime);
    click(&mut runtime, "model-test");
    assert_eq!(mic.open_now(), 1);
    assert!(runtime.find("model-test-stop").is_some());
    let there = asked(far(&mut runtime));
    assert!(there.iter().any(|ask| matches!(ask, Ask::Finish { .. })));
}

/// The models on the page are those of the other server, so its list is filtered and not one here.
#[test]
fn the_languages_over_the_models_of_the_other_server_are_picked_there() {
    let (_folder, mut runtime, _mic) = two_servers(false);
    runtime.update(|app, _| app.send_voice_to(FAR, Way::Server));
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    main.set_preferred_languages(Vec::new());
    settle(&mut runtime);
    woken(&mut runtime);
    let there = far(&mut runtime);
    there.set_preferred_languages(vec!["en".to_owned()]);
    listed(there, &[("Large", "installed", 0, true)]);
    settle(&mut runtime);
    unfold(&mut runtime);
    click(&mut runtime, "speech-languages-trigger");
    // A row, which is made after the page, and Return in the field.
    click(&mut runtime, "speech-languages-option-de");
    for letter in ["r", "u"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    }
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(
        far(&mut runtime)
            .model_browser()
            .language_search()
            .is_open()
    );
    assert_eq!(
        far(&mut runtime).model_languages(&[]),
        ["en", "de", "ru"].map(str::to_owned)
    );
    let here = main_of(&runtime);
    assert!(here.model_languages(&[]).is_empty());
    assert!(!here.model_browser().language_search().is_open());
}

#[test]
fn a_chosen_server_that_is_not_connected_is_said_before_anything_is_recorded() {
    let (_folder, mut runtime, mic) = two_servers(false);
    runtime.update(|app, _| app.send_voice_to(FAR, Way::Server));
    let there = far(&mut runtime);
    let mut view = there.view.clone();
    view.connection = State::Connecting { failures: 1 };
    there.show_at_once(view);
    woken(&mut runtime);
    let why = "Far is not connected. Check Settings > Voice.";
    assert_eq!(button(&runtime).as_deref(), Some(why));
    click(&mut runtime, "dictate");
    assert_eq!(mic.open_now(), 0);
}

/// A recording that waits to be tried again is not thrown away for a new provider, and it is said.
#[test]
fn a_saved_key_does_not_drop_a_recording_that_waits() {
    let (_folder, mut runtime, _mic) = two_servers(false);
    runtime.update(|app, _| app.send_voice_to(FAR, Way::Server));
    woken(&mut runtime);
    click(&mut runtime, "dictate");
    click(&mut runtime, "dictate");
    let failure = Failure {
        message: "Busy.".to_owned(),
        again: true,
    };
    told(far(&mut runtime), Heard::Failed(failure));
    woken(&mut runtime);
    let main = runtime.state.main_mut().expect("Near");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    pick(&mut runtime, "voice-destination", "xai:env-far");
    for letter in "made-up-key".chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(&mut runtime);
    click(&mut runtime, "voice-key-save");
    let there = far(&mut runtime);
    let number = asked(there).into_iter().rev().find_map(|ask| match ask {
        Ask::Key { number, .. } => Some(*number),
        _ => None,
    });
    let number = number.expect("a key for Far");
    there.heard(Event::Voice {
        number,
        heard: Heard::Keyed(Ok(())),
    });
    woken(&mut runtime);
    let engine = Chosen::Way(Way::Server);
    assert_eq!(main_of(&runtime).voice_choice(), engine);
    let (title, _) = toasted(&runtime).expect("said");
    assert!(title.contains("Dictation was not switched"), "{title}");
    let there = asked(far(&mut runtime));
    assert!(!there.iter().any(|ask| matches!(ask, Ask::Cancel { .. })));
}
