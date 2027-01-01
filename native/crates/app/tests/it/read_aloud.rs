//! Reading an answer aloud. The speaker here is made up: nothing makes a sound.

use std::rc::Rc;

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::read_aloud_scenes::{self, Told, asked, recorded, timed, worded};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::read_aloud::{Ask, Catalog, Heard, Provider, Settings};
use talia_native_client::{Action, Event, NOT_REACHED, Refusal};

use crate::dictation::pick;
use crate::threads::say_to;
use crate::window::{actions, main_of, toasted};
use crate::{scene_folder, scene_with, settle};

const ANSWER: &str = "It **works** now. See `src/lamp.rs:12`.";

fn ready(provider: Provider, answer: &str, name: &str) -> (Runtime<App>, Rc<Told>) {
    let folder = std::env::temp_dir().join(format!("talia-read-{name}-{}", std::process::id()));
    let host = host_with(Store::new(folder), || scenes::NOW);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let told = Rc::default();
    read_aloud_scenes::ready(&mut runtime.state, false, &told, provider, answer);
    settle(&mut runtime);
    (runtime, told)
}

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

fn came(runtime: &mut Runtime<App>, answer: Result<&str, &str>) {
    recorded(runtime.state.main_mut().expect("the main screen"), answer);
    settle(runtime);
    woken(runtime);
}

fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let element = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    Some(element.label.clone().unwrap_or_default())
}

fn button(runtime: &Runtime<App>) -> Option<String> {
    label(runtime, "read-answer")
}

fn log(told: &Told) -> Vec<String> {
    std::mem::take(&mut told.log.borrow_mut())
}

/// The texts that speech was asked for.
fn made(runtime: &Runtime<App>) -> Vec<String> {
    asked(main_of(runtime))
        .iter()
        .filter_map(|ask| match ask {
            Ask::Make { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn cancelled(runtime: &Runtime<App>) -> usize {
    let asked = asked(main_of(runtime));
    let asked = asked.iter();
    asked
        .filter(|ask| matches!(ask, Ask::Cancel { .. }))
        .count()
}

#[test]
fn there_is_no_button_until_a_voice_is_chosen() {
    let (runtime, _) = ready(Provider::Off, ANSWER, "off");
    assert_eq!(button(&runtime), None);
}

#[test]
fn an_answer_is_read_paused_resumed_and_stopped() {
    let (mut runtime, told) = ready(Provider::Xai, ANSWER, "play");
    assert_eq!(button(&runtime).as_deref(), Some("Read aloud"));
    assert_eq!(label(&runtime, "read-bar"), None);
    click(&mut runtime, "read-answer");
    assert_eq!(made(&runtime), ["It works now. See lamp.rs line 12."]);
    assert_eq!(button(&runtime).as_deref(), Some("Stop reading"));
    assert_eq!(log(&told), Vec::<String>::new());
    came(&mut runtime, Ok("one"));
    assert_eq!(log(&told), ["recording one at 1", "play"]);
    click(&mut runtime, "read-pause");
    assert_eq!(log(&told), ["pause"]);
    assert_eq!(button(&runtime).as_deref(), Some("Resume reading"));
    click(&mut runtime, "read-answer");
    assert_eq!(log(&told), ["play"]);
    click(&mut runtime, "speed-1.5");
    assert_eq!(log(&told), ["rate 1.5"]);
    click(&mut runtime, "read-stop");
    assert_eq!(log(&told), ["silent"]);
    assert_eq!(button(&runtime).as_deref(), Some("Read aloud"));
    assert_eq!(label(&runtime, "read-bar"), None);
}

#[test]
fn a_long_answer_is_fetched_a_piece_ahead() {
    let sentence = "The lamp turns every ten seconds. ".repeat(100);
    let (mut runtime, told) = ready(Provider::Xai, &sentence, "long");
    click(&mut runtime, "read-answer");
    assert_eq!(made(&runtime).len(), 1);
    came(&mut runtime, Ok("one"));
    assert_eq!(made(&runtime).len(), 2);
    came(&mut runtime, Ok("two"));
    assert_eq!(log(&told), ["recording one at 1", "play"]);
    told.done.replace(Some(Ok(())));
    woken(&mut runtime);
    assert_eq!(log(&told), ["silent", "recording two at 1", "play"]);
    told.done.replace(Some(Ok(())));
    woken(&mut runtime);
    assert_eq!(button(&runtime).as_deref(), Some("Read aloud"));
    assert_eq!(made(&runtime).len(), 2);
}

#[test]
fn a_refusal_is_said_and_a_late_answer_is_not_heard() {
    let (mut runtime, told) = ready(Provider::Xai, ANSWER, "refused");
    click(&mut runtime, "read-answer");
    click(&mut runtime, "read-answer");
    assert_eq!(cancelled(&runtime), 1);
    came(&mut runtime, Ok("late"));
    assert_eq!(log(&told), Vec::<String>::new());
    click(&mut runtime, "read-answer");
    came(
        &mut runtime,
        Err("Add your Grok TTS API key in Settings → Voice."),
    );
    let (words, _) = toasted(&runtime).expect("a notice");
    assert!(words.contains("Add your Grok TTS API key"), "{words}");
    assert_eq!(button(&runtime).as_deref(), Some("Read aloud"));
}

#[test]
fn reading_ends_when_its_thread_is_not_shown() {
    let (mut runtime, told) = ready(Provider::Xai, ANSWER, "leave");
    click(&mut runtime, "read-answer");
    came(&mut runtime, Ok("one"));
    log(&told);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(log(&told), ["silent"]);
}

#[test]
fn a_system_voice_starts_again_from_its_word_at_another_speed() {
    let (mut runtime, told) = ready(Provider::System, ANSWER, "system");
    click(&mut runtime, "read-answer");
    assert!(made(&runtime).is_empty());
    assert_eq!(
        log(&told),
        ["say It works now. See lamp.rs line 12. at 1", "play"]
    );
    told.word.set(Some(3));
    click(&mut runtime, "speed-1.25");
    assert_eq!(
        log(&told),
        [
            "silent",
            "say works now. See lamp.rs line 12. at 1.25",
            "play"
        ]
    );
}

#[test]
fn the_choice_is_kept_and_another_voice_ends_the_reading() {
    let (mut runtime, told) = ready(Provider::System, ANSWER, "choice");
    click(&mut runtime, "read-answer");
    log(&told);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    woken(&mut runtime);
    log(&told);
    pick(&mut runtime, "reader-voice", "bo");
    let settings = main_of(&runtime).read_aloud_settings();
    assert_eq!(settings.voice, "bo");
    pick(&mut runtime, "reader", "off");
    let settings = main_of(&runtime).read_aloud_settings();
    assert_eq!((settings.provider, &*settings.voice), (Provider::Off, ""));
}

#[test]
fn a_hosted_voice_is_chosen_only_after_the_user_has_read_where_answers_go() {
    let (mut runtime, _) = ready(Provider::Off, ANSWER, "consent");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    pick(&mut runtime, "reader", "xai");
    assert_eq!(
        main_of(&runtime).read_aloud_settings().provider,
        Provider::Off
    );
    click(&mut runtime, "reader-cancel");
    assert!(runtime.find("reader-use").is_none());
    pick(&mut runtime, "reader", "xai");
    say_to(&mut runtime, "reader-use");
    assert_eq!(
        main_of(&runtime).read_aloud_settings().provider,
        Provider::Xai
    );
}

#[test]
fn a_voice_is_tried_in_the_settings_and_stops_with_them() {
    let (mut runtime, told) = ready(Provider::System, ANSWER, "preview");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    let said = [
        "say This is talia. Your agent’s response is ready to read aloud. at 1",
        "play",
    ];
    click(&mut runtime, "reader-preview");
    assert_eq!(log(&told), said);
    assert_eq!(
        label(&runtime, "reader-preview").as_deref(),
        Some("Stop preview")
    );
    click(&mut runtime, "reader-preview");
    assert_eq!(log(&told), ["silent"]);
    // Another voice: what is heard would not be what is chosen.
    click(&mut runtime, "reader-preview");
    log(&told);
    pick(&mut runtime, "reader-voice", "bo");
    assert_eq!(log(&told), ["silent"]);
    click(&mut runtime, "reader-preview");
    log(&told);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    woken(&mut runtime);
    assert_eq!(log(&told), ["silent"]);
}

#[test]
fn a_voice_that_cannot_be_tried_says_why_beside_the_button() {
    let (mut runtime, _) = ready(Provider::Xai, ANSWER, "preview-refused");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    settle(&mut runtime);
    click(&mut runtime, "reader-preview");
    came(&mut runtime, Err("Grok TTS reached a usage limit."));
    let main = main_of(&runtime);
    assert_eq!(
        main.preview_error(),
        Some("Grok TTS reached a usage limit.")
    );
    assert!(!main.previewing());
}

#[test]
fn a_typeset_formula_is_said_in_words() {
    let answer = "The area is $\\pi r^2$ 🎉.";
    let (mut runtime, _) = ready(Provider::Xai, answer, "math");
    click(&mut runtime, "read-answer");
    assert_eq!(made(&runtime), ["The area is $\\pi r^2$ party popper."]);
    click(&mut runtime, "read-answer");
    let setting = talia_native_client::preferences::setting("mathRenderingEnabled");
    runtime
        .state
        .set_setting(setting.expect("the setting"), serde_json::json!(true));
    settle(&mut runtime);
    click(&mut runtime, "read-answer");
    // The server is asked for the formula's words; nothing is made until it has said them.
    assert_eq!(made(&runtime).len(), 1);
    let main = runtime.state.main_mut().expect("the main screen");
    worded(main, &["pi r squared"]);
    settle(&mut runtime);
    assert_eq!(made(&runtime)[1], "The area is pi r squared party popper.");
}

#[test]
fn the_word_being_said_is_marked_and_the_meter_moves() {
    let (mut runtime, told) = ready(Provider::Xai, ANSWER, "marked");
    click(&mut runtime, "read-answer");
    came(&mut runtime, Ok("one"));
    // "It works now. See lamp.rs line 12." with "works" at half a second.
    let main = runtime.state.main_mut().expect("the main screen");
    timed(main, &[(0, 2, 0.0), (3, 8, 0.5)], &[0.5; 10]);
    told.heard.set(0.6);
    woken(&mut runtime);
    let main = main_of(&runtime);
    let mark = main.said_in("answer").expect("a mark");
    assert_eq!(
        (mark.stretch.as_str(), mark.word.as_str()),
        ("It works now. See", "works")
    );
    assert!(main.reading_levels().last().is_some_and(|loud| *loud > 0.0));
    assert!(runtime.find("read-wave").is_some());
    click(&mut runtime, "read-stop");
    assert_eq!(main_of(&runtime).said_in("answer"), None);
}

#[test]
fn a_system_voice_marks_the_word_it_says() {
    let (mut runtime, told) = ready(Provider::System, ANSWER, "marked-system");
    click(&mut runtime, "read-answer");
    told.word.set(Some(9));
    woken(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.said_in("answer").map(|mark| &*mark.word), Some("now"));
}

/// "Jump to current" points up or down: what is read passes the edge within one turn.
#[test]
fn a_row_that_is_read_and_leaves_the_window_asks_for_a_view() {
    let answer = "Another entry of the harbour log.\n\n".repeat(60);
    let (mut runtime, _told) = ready(Provider::System, &answer, "passes");
    let main = runtime.state.main_mut().expect("the main screen");
    let at = *main.navigate.turns.last().expect("a message");
    let (both, second) = (at..at + 2, at + 1..at + 2);
    main.sees_rows(both.clone());
    assert!(!main.sees_rows(second.clone()), "nothing is read");
    let asked = main.rows[at].row.key().to_owned();
    main.press_read_aloud(&asked, "Where is the log?");
    settle(&mut runtime);
    // By hand: from now on the thread does not follow the word.
    runtime.wheel(SIZE.0 / 2.0, SIZE.1 / 2.0, 200.0);
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.sees_rows(both);
    let turn = main.current_turn();
    assert_eq!(main.reading_left(), Some(false));
    assert!(main.sees_rows(second), "it is above now");
    assert_eq!(
        (main.reading_left(), main.current_turn()),
        (Some(true), turn)
    );
}

#[test]
fn the_thread_follows_the_word_until_scrolled_and_jumps_back_when_asked() {
    let answer = (1..=60).fold(String::new(), |all, line| {
        all + &format!("Entry {line} of the harbour log.\n\n")
    });
    let (mut runtime, told) = ready(Provider::System, &answer, "follows");
    // The button under the answer is in the window only while the thread is at its end.
    let at_end = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let button = elements
            .iter()
            .find(|one| one.key.as_deref() == Some("read-answer"));
        button.is_some_and(|one| one.rect[1] > 0.0 && one.rect[1] < SIZE.1)
    };
    click(&mut runtime, "read-answer");
    assert!(at_end(&runtime));
    // The first word is far above what is in sight, and the thread goes to it.
    told.word.set(Some(0));
    woken(&mut runtime);
    woken(&mut runtime);
    assert!(!at_end(&runtime), "the thread did not follow the word");
    assert!(runtime.find("read-jump").is_none());

    runtime.wheel(SIZE.0 / 2.0, SIZE.1 / 2.0, -100_000.0);
    settle(&mut runtime);
    woken(&mut runtime);
    assert!(at_end(&runtime));
    assert_eq!(
        label(&runtime, "read-jump").as_deref(),
        Some("Jump to current")
    );
    told.word.set(Some(6));
    woken(&mut runtime);
    woken(&mut runtime);
    assert!(
        at_end(&runtime),
        "the thread was taken from the user's hand"
    );

    click(&mut runtime, "read-jump");
    settle(&mut runtime);
    assert!(!at_end(&runtime), "the jump did not go to the word");
    assert!(runtime.find("read-jump").is_none());
}

#[test]
fn the_voices_are_searched_by_name() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "search");
    read_aloud_scenes::settings(&mut runtime.state, false);
    settle(&mut runtime);
    runtime.update(|_, tx| tx.scroll_into_view("reader-voice-trigger".to_owned()));
    settle(&mut runtime);
    click(&mut runtime, "reader-voice-trigger");
    for letter in ["r", "e", "x"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    }
    settle(&mut runtime);
    assert!(runtime.find("reader-voice-option-ara").is_none());
    click(&mut runtime, "reader-voice-option-rex");
    assert_eq!(main_of(&runtime).read_aloud_settings().voice, "rex");
}

#[test]
fn the_models_are_searched_by_id_too() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "search-model");
    read_aloud_scenes::settings(&mut runtime.state, false);
    settle(&mut runtime);
    runtime.update(|_, tx| tx.scroll_into_view("reader-model-trigger".to_owned()));
    settle(&mut runtime);
    click(&mut runtime, "reader-model-trigger");
    for letter in ["g", "r", "o", "k", "-"] {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
    }
    settle(&mut runtime);
    assert!(runtime.find("reader-model-option-grok-tts").is_some());
}

/// The name and the id are asked each by itself, as in the web app.
#[test]
fn what_is_typed_is_in_the_name_or_in_the_id_of_a_model_and_not_across_them() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "search-apart");
    read_aloud_scenes::settings(&mut runtime.state, false);
    settle(&mut runtime);
    for (typed, finds) in [("grok-", true), ("tts g", false)] {
        runtime.update(|_, tx| tx.scroll_into_view("reader-model-trigger".to_owned()));
        settle(&mut runtime);
        click(&mut runtime, "reader-model-trigger");
        for letter in typed.chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        settle(&mut runtime);
        let found = runtime.find("reader-model-option-grok-tts").is_some();
        assert_eq!(found, finds, "{typed}");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
    }
}

/// The voice is this device's, so every machine reads with it. What goes wrong is said of the machine
/// whose page it is: the rows are made later than the page, and still are that one's.
#[test]
fn a_voice_chosen_on_the_page_of_a_second_machine_is_that_of_both() {
    const TOWER: &str = "env-tower";
    let folder = scene_folder();
    let kept = folder.join("read-aloud.json");
    let clock = || scenes::NOW;
    let mut runtime = scene_with(folder, "settings-everywhere-threads", SIZE, clock);
    let told = Rc::default();
    let reads = |main: &mut Main| {
        let settings = Settings {
            provider: Provider::System,
            ..Settings::default()
        };
        let speaker = read_aloud_scenes::speaker(&told);
        main.read_aloud.set_up(Some(speaker), settings);
    };
    reads(runtime.state.main_mut().expect("the desk"));
    reads(runtime.state.scripted_aside(TOWER).expect("the tower"));
    runtime.update(|app, _| app.open_settings_of(TOWER, Page::Voice));
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).settings_about(), Some(TOWER));
    let voices = |runtime: &mut Runtime<App>| {
        let voice = |main: &Main| main.read_aloud_settings().voice.clone();
        let here = voice(main_of(runtime));
        let there = runtime.state.scripted_aside(TOWER).expect("the tower");
        (here, voice(there))
    };
    let said = |runtime: &Runtime<App>| {
        let said = main_of(runtime).notices_said().into_iter();
        said.map(|(_, title, of)| (title, of)).collect::<Vec<_>>()
    };
    let choose = |runtime: &mut Runtime<App>, id: &str| {
        runtime.update(|_, tx| tx.scroll_into_view("reader-voice-trigger".to_owned()));
        settle(runtime);
        pick(runtime, "reader-voice", id);
    };
    choose(&mut runtime, "bo");
    assert_eq!(voices(&mut runtime), ("bo".to_owned(), "bo".to_owned()));
    assert_eq!(said(&runtime), []);
    // Nothing can be written over a folder.
    std::fs::remove_file(&kept).expect("the kept choice");
    std::fs::create_dir(&kept).expect("in the way");
    choose(&mut runtime, "ada");
    assert_eq!(voices(&mut runtime), ("ada".to_owned(), "ada".to_owned()));
    let said = said(&runtime);
    let [(title, of)] = &said[..] else {
        panic!("one message: {said:?}");
    };
    assert!(title.starts_with("Read aloud choice not saved"), "{title}");
    assert_eq!(of.as_deref(), Some("Tower"));
}

#[test]
fn the_word_timing_model_is_downloaded_and_its_download_stopped() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "timing");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    main.may_write(Some(true));
    settle(&mut runtime);
    offered(&mut runtime, "downloadable");
    click(&mut runtime, "reader-timing-download");
    // A second press while the first is under way asks nothing.
    click(&mut runtime, "reader-timing-download");
    assert_eq!(
        posted(&runtime),
        ["/api/voice/synthesis/local/models/download"]
    );
    offered(&mut runtime, "downloading");
    click(&mut runtime, "reader-timing-cancel");
    assert_eq!(
        posted(&runtime),
        [
            "/api/voice/synthesis/local/models/download",
            "/api/voice/synthesis/local/models/cancel"
        ]
    );
}

/// The paths that were posted to.
fn posted(runtime: &Runtime<App>) -> Vec<&'static str> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.is_posted() => Some(call.method),
            _ => None,
        })
        .collect()
}

/// The provider's catalog comes again, with the word timing model in this state.
fn offered(runtime: &mut Runtime<App>, state: &str) {
    // The page asks once by itself, and again only after a change or in a while.
    let main = runtime.state.main_mut().expect("the main screen");
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Catalog { number, .. } => Some(*number),
        _ => None,
    });
    let catalog: Catalog = serde_json::from_value(serde_json::json!({
        "defaultModel": "grok-tts",
        "models": [{"id": "grok-tts", "name": "Grok TTS", "voices": ["ara"]}],
        "wordTimingModel": {"state": state, "size": 205_171_744, "downloaded": 1_000_000},
    }))
    .expect("a catalog");
    let number = number.expect("the catalog was asked");
    let heard = Heard::Catalog(Ok(catalog));
    main.heard(Event::ReadAloud { number, heard });
    settle(runtime);
    woken(runtime);
}

#[test]
fn the_word_timing_model_is_deleted_only_after_a_yes() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "timing-delete");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    main.may_write(Some(true));
    settle(&mut runtime);
    offered(&mut runtime, "installed");
    click(&mut runtime, "reader-timing-delete");
    click(&mut runtime, "reader-timing-keep");
    assert!(posted(&runtime).is_empty());

    click(&mut runtime, "reader-timing-delete");
    say_to(&mut runtime, "reader-timing-remove");
    assert_eq!(
        posted(&runtime),
        ["/api/voice/synthesis/local/models/remove"]
    );
    let number = (actions(&runtime).iter().rev())
        .find_map(|action| match action {
            Action::Call { number, call } if call.is_posted() => Some(*number),
            _ => None,
        })
        .expect("the removal");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(Refusal {
            tag: "EnvironmentRequestInvalidError".to_owned(),
            text: "speech_busy".to_owned(),
        }),
    });
    settle(&mut runtime);
    // It is still there, which does not say that it was deleted.
    offered(&mut runtime, "installed");
    assert!(runtime.find("reader-timing-error").is_some());
    offered(&mut runtime, "downloadable");
    assert!(runtime.find("reader-timing-error").is_none());
    assert!(runtime.find("reader-timing-download").is_some());
}

#[test]
fn the_word_timing_model_is_not_deleted_while_something_is_read() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "timing-held");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    main.may_write(Some(true));
    settle(&mut runtime);
    offered(&mut runtime, "installed");
    click(&mut runtime, "reader-preview");
    let button = (runtime.elements().into_iter())
        .find(|element| element.key.as_deref() == Some("reader-timing-delete"));
    assert!(button.expect("the button").disabled);
    let main = runtime.state.main_mut().expect("the main screen");
    main.delete_word_timing();
    assert!(posted(&runtime).is_empty());
}

#[test]
fn a_lost_answer_is_not_a_failed_download_once_the_server_says_it_comes() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "timing-lost");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    main.may_write(Some(true));
    settle(&mut runtime);
    offered(&mut runtime, "downloadable");
    click(&mut runtime, "reader-timing-download");
    let number = (actions(&runtime).iter().rev())
        .find_map(|action| match action {
            Action::Call { number, call } if call.is_posted() => Some(*number),
            _ => None,
        })
        .expect("the download");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "The connection broke.".to_owned(),
        }),
    });
    settle(&mut runtime);
    assert!(runtime.find("reader-timing-error").is_some());
    offered(&mut runtime, "downloading");
    assert!(runtime.find("reader-timing-error").is_none());
}

#[test]
fn a_failed_look_does_not_take_the_reason_of_a_failed_download() {
    let (mut runtime, _told) = ready(Provider::Xai, ANSWER, "timing-kept");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::Voice);
    main.may_write(Some(true));
    settle(&mut runtime);
    offered(&mut runtime, "downloadable");
    click(&mut runtime, "reader-timing-download");
    offered(&mut runtime, "downloading");
    let number = (actions(&runtime).iter().rev())
        .find_map(|action| match action {
            Action::Call { number, call } if call.is_posted() => Some(*number),
            _ => None,
        })
        .expect("the download");
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered {
        number,
        answer: Err(Refusal {
            tag: "SpeechError".to_owned(),
            text: "Not enough disk space.".to_owned(),
        }),
    });
    let number = (asked(main).iter().rev())
        .find_map(|ask| match ask {
            Ask::Catalog { number, .. } => Some(*number),
            _ => None,
        })
        .expect("the catalog was asked");
    let heard = Heard::Catalog(Err("The connection broke.".to_owned()));
    main.heard(Event::ReadAloud { number, heard });
    settle(&mut runtime);
    assert!(runtime.find("reader-timing-error").is_some());
}
