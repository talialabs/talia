//! Dictation in made-up states, for pictures and tests. The microphone is made up too: nothing here
//! records.

use std::rc::Rc;

use serde_json::{Value, json};
use talia_native_client::dictation::browser::Benchmark;
use talia_native_client::dictation::{
    Ask, Chosen, ChosenMicrophone, Engine, EngineStatus, Failure, Gpu, Heard, Model, Models, Offer,
    Provider, VoiceDevice, Way, order::Entry,
};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Event};

use crate::app::dictation::Microphone;
use crate::app::settings::Page;
use crate::app::{App, Main, Server};
use crate::microphone::{Opened, Recording};
use crate::{read_aloud_scenes, scenes, settings_scenes, usage_scenes};

/// A second of a made-up voice, loud and soft by turns.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "small numbers")]
pub fn voice() -> Vec<f32> {
    (0..16_000)
        .map(|at| {
            let loud = 0.05 + 0.1 * ((at / 2_400) % 3) as f32;
            if at % 2 == 0 { loud } else { -loud }
        })
        .collect()
}

/// A microphone that has heard [`voice`] by the time it is open.
#[must_use]
pub fn microphone() -> Microphone {
    Rc::new(|_, mut hear, _| {
        hear(&voice());
        Ok(Opened::Recording(Recording {
            rate: 16_000,
            lost: Box::new(|| false),
        }))
    })
}

/// The settings' configuration, of a server that sends sound to providers.
#[must_use]
pub fn config() -> Value {
    let mut config = settings_scenes::config(46);
    config["environment"] = json!({"capabilities": {
        "voiceTranscription": false, "cloudVoiceTranscription": true, "voicePcm16": true}});
    config["settings"]["speechProjectCustomWords"] = json!([]);
    config
}

/// What the app has asked of its dictation, the newest last.
#[must_use]
pub fn asked(main: &Main) -> Vec<&Ask> {
    let Server::Scripted(actions) = &main.server else {
        return Vec::new();
    };
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Voice(ask) => Some(ask),
            _ => None,
        })
        .collect()
}

/// The answer to the last question for the offer.
pub fn offered(main: &mut Main, engine: bool, keys: Vec<Provider>) {
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Offer { number, .. } => Some(*number),
        _ => None,
    });
    let engine = engine.then_some(Engine {
        live: true,
        live_pcm16: true,
    });
    if let Some(number) = number {
        let heard = Heard::Offer(Ok(Offer {
            engine,
            keys,
            no_model: false,
            spoken: None,
        }));
        main.heard(Event::Voice { number, heard });
    }
}

/// Something heard of the recording that runs now.
pub fn told(main: &mut Main, heard: Heard) {
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Start { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Voice { number, heard });
    }
}

/// A thread of a server with a key for `OpenAI`, chosen for this device.
pub fn ready(app: &mut App, dark: bool) {
    settings_scenes::limits(app, dark, 46);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.environment = "atlas".to_owned();
    able(main, microphone());
}

/// Gives the screen a microphone, and `OpenAI` to send what it hears to.
pub fn able(main: &mut Main, microphone: Microphone) {
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    main.dictation.set_up(Some(microphone), false, openai);
    main.set_config(&config());
    offered(main, false, vec![Provider::Openai, Provider::Xai]);
}

/// Settings, Voice with this device's microphones in their order, one of them away.
pub(crate) fn devices(app: &mut App, dark: bool) {
    ready(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let found =
        [("desk", "Desk microphone"), ("head", "Headset")].map(|(id, name)| ChosenMicrophone {
            id: id.to_owned(),
            name: name.to_owned(),
        });
    let chosen = VoiceDevice {
        language: "de".to_owned(),
        microphone: None,
        microphones: vec![
            Entry::Device {
                id: "studio".to_owned(),
                label: "Studio microphone".to_owned(),
            },
            Entry::Device {
                id: "desk".to_owned(),
                label: "Desk microphone".to_owned(),
            },
            Entry::Default,
        ],
        ..VoiceDevice::default()
    };
    let listed = found.to_vec();
    main.dictation
        .set_microphones(Rc::new(move || listed.clone()), chosen);
    main.open_settings(Page::Voice);
    main.toggle_voice_advanced();
    usage_scenes::session(main);
}

/// The same page with a test recording made, to be heard.
pub(crate) fn mic_test(app: &mut App, dark: bool) {
    devices(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let told = Rc::new(read_aloud_scenes::Told::default());
    main.dictation
        .set_speaker(Some(read_aloud_scenes::speaker(&told)));
    main.record_mic_test();
    main.stop_mic_test();
}

/// The dialog that saves a first key.
pub(crate) fn key(app: &mut App, dark: bool) {
    ready(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_settings(Page::Voice);
    usage_scenes::session(main);
    offered(main, false, vec![Provider::Openai]);
    main.open_key_form(Provider::Xai, false);
}

/// The question before a saved key goes.
pub(crate) fn key_goes(app: &mut App, dark: bool) {
    settings(app, dark);
    if let Some(main) = app.main_mut() {
        usage_scenes::session(main);
        main.open_key_form(Provider::Xai, true);
    }
}

/// The question before a model's file is deleted. None is on its way: until it is there, nothing is
/// deleted.
pub(crate) fn model_goes(app: &mut App, dark: bool) {
    let resting = [
        ("Small", "installed", 0, true),
        ("Large", "downloadable", 0, false),
    ];
    models_of(app, dark, &resting);
    if let Some(main) = app.main_mut() {
        main.confirm_delete_model(Some("small".to_owned()));
    }
}

/// The comment of a quote while it is dictated.
pub(crate) fn comment(app: &mut App, dark: bool) {
    crate::quotes_scenes::comment(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    able(main, microphone());
    main.press_comment_dictation();
    let heard = Heard::Partial {
        committed: "Or also when it is ".to_owned(),
        tentative: "windy".to_owned(),
    };
    told(main, heard);
}

pub fn recording(app: &mut App, dark: bool) {
    ready(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.draft.replace_text("Before the release, ");
    main.press_dictation();
    main.hear_microphone();
    let partial = Heard::Partial {
        committed: "check that the upload keeps".to_owned(),
        tentative: " its retry button".to_owned(),
    };
    told(main, partial);
}

/// The words so far in an empty message field, `ago` milliseconds after they came.
fn into_empty(app: &mut App, dark: bool, words: [&str; 2], ago: Millis) {
    ready(app, dark);
    // Else the fade is over before the picture is taken.
    app.hold_clock(|| scenes::NOW);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.press_dictation();
    main.hear_microphone();
    let [committed, tentative] = words.map(str::to_owned);
    main.note_time(scenes::NOW - ago);
    told(
        main,
        Heard::Partial {
            committed,
            tentative,
        },
    );
    main.note_time(scenes::NOW);
}

const SAID: [&str; 2] = [
    "Before the release, check that the upload keeps",
    " its retry button",
];
const LONG: [&str; 2] = [
    "Rindfleischetikettierungsüberwachungsaufgabenübertragungsgesetz and \
     https://example.com/a/path/that/has/no/space/and/does/not/fit/into/one/line/of/a/narrow/window",
    " are long, and so is what comes after them, which goes on for a few more words than one line holds",
];

/// The microphone and the words in an empty field, each state in the light and in the dark.
pub(crate) const SCENES: &[(&str, scenes::Scene)] = &[
    ("dictation-ready", |app| ready(app, false)),
    ("dictation-ready-dark", |app| ready(app, true)),
    ("dictation-unavailable", |app| no_way(app, false)),
    ("dictation-unavailable-dark", |app| no_way(app, true)),
    ("dictation-preparing", |app| preparing(app, false)),
    ("dictation-preparing-dark", |app| preparing(app, true)),
    ("dictation-words-start", |app| {
        into_empty(app, false, SAID, 0);
    }),
    ("dictation-words-start-dark", |app| {
        into_empty(app, true, SAID, 0);
    }),
    ("dictation-words-middle", |app| {
        into_empty(app, false, SAID, 110);
    }),
    ("dictation-words-middle-dark", |app| {
        into_empty(app, true, SAID, 110);
    }),
    ("dictation-empty", |app| {
        into_empty(app, false, SAID, 5_000);
    }),
    ("dictation-empty-dark", |app| {
        into_empty(app, true, SAID, 5_000);
    }),
    ("dictation-words-long", |app| {
        into_empty(app, false, LONG, 5_000);
    }),
    ("dictation-words-long-dark", |app| {
        into_empty(app, true, LONG, 5_000);
    }),
    ("dictation-transcribing", |app| ended(app, false)),
    ("dictation-transcribing-dark", |app| ended(app, true)),
    ("dictation-failed-dark", |app| failed(app, true)),
];

fn ended(app: &mut App, dark: bool) {
    into_empty(app, dark, SAID, 5_000);
    if let Some(main) = app.main_mut() {
        main.finish_dictation();
    }
}

/// The system asks whether the app may record.
fn preparing(app: &mut App, dark: bool) {
    ready(app, dark);
    if let Some(main) = app.main_mut() {
        able(
            main,
            Rc::new(|_, _, _| Ok(Opened::Asking(Box::new(|| None)))),
        );
        main.press_dictation();
    }
}

/// The server has no key any more.
fn no_way(app: &mut App, dark: bool) {
    settings(app, dark);
    if let Some(main) = app.main_mut() {
        offered(main, false, Vec::new());
        main.close_settings();
    }
}

pub fn transcribing(app: &mut App, dark: bool) {
    recording(app, dark);
    if let Some(main) = app.main_mut() {
        main.finish_dictation();
    }
}

pub fn failed(app: &mut App, dark: bool) {
    transcribing(app, dark);
    if let Some(main) = app.main_mut() {
        let failure = Failure {
            message: "Could not transcribe this recording.".to_owned(),
            again: true,
        };
        told(main, Heard::Failed(failure));
    }
}

pub fn settings(app: &mut App, dark: bool) {
    ready(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_settings(Page::Voice);
        offered(main, false, vec![Provider::Openai, Provider::Xai]);
    }
}

/// The same page with cleanup on, which shows its instructions and its cue.
pub(crate) fn cleanup(app: &mut App, dark: bool) {
    settings(app, dark);
    // The choice is kept, and a second showing of the scene must not switch it off again.
    app.choose_voice_device(|device| {
        if !device.cleanup {
            device.switch_cleanup();
        }
    });
    if let Some(main) = app.main_mut() {
        main.toggle_voice_advanced();
        usage_scenes::session(main);
    }
}

pub fn consent(app: &mut App, dark: bool) {
    settings(app, dark);
    if let Some(main) = app.main_mut() {
        main.confirm_voice(Some(Way::Cloud(Provider::Xai)));
    }
}

/// The engine of a server with one graphics device and a model in memory.
#[must_use]
pub fn engine() -> EngineStatus {
    EngineStatus {
        acceleration: "auto".to_owned(),
        gpu_devices: vec![Gpu {
            id: "0".to_owned(),
            name: "Graphics card".to_owned(),
        }],
        model_unload_timeout: "min_5".to_owned(),
        model_load_state: Some("loaded".to_owned()),
        supports_streaming: true,
        supports_model_linking: true,
        benchmark_tier: "cpu".to_owned(),
        ..EngineStatus::default()
    }
}

/// What the catalog says a listed model can, and how it was measured.
fn measured(name: &str) -> (Vec<String>, Option<Benchmark>) {
    let (languages, error, seconds) = match name {
        "Small" => (&["en", "ru"][..], 8.25, 3.0),
        "Parakeet" => (&["en"][..], 6.0, 1.5),
        _ => (&["en", "de", "ru"][..], 4.0, 12.0),
    };
    let score = |code: &&str| {
        let grade = json!({"grade": "B", "errorPercent": error});
        ((*code).to_owned(), grade)
    };
    let data = json!({
        "accuracy": languages.iter().map(score).collect::<serde_json::Map<_, _>>(),
        "secondsPer30s": seconds / 4.0,
        "cpuSecondsPer30s": seconds,
    });
    let codes = languages.iter().map(|code| (*code).to_owned()).collect();
    (codes, Some(Benchmark::from(data)))
}

/// The answer to the last question for the server's models.
pub fn listed(main: &mut Main, models: &[(&str, &str, u64, bool)]) {
    let number = asked(main).iter().rev().find_map(|ask| match ask {
        Ask::Models { number } => Some(*number),
        _ => None,
    });
    let models = models
        .iter()
        .map(|&(name, state, downloaded, active)| Model {
            id: name.to_lowercase(),
            name: name.to_owned(),
            description: "Writes down speech in many languages.".to_owned(),
            size: 200 * 1024 * 1024,
            state: state.to_owned(),
            downloaded: (downloaded > 0).then_some(downloaded * 1024 * 1024),
            active,
            languages: measured(name).0,
            benchmark: measured(name).1,
            supports_streaming: name == "Small",
            ..Model::default()
        })
        .collect();
    if let Some(number) = number {
        let heard = Heard::Models(Ok(Models {
            unsupported: None,
            models,
            engine: engine(),
        }));
        main.heard(Event::Voice { number, heard });
    }
}

/// The chosen model while what is said to it is heard.
pub fn model_test(app: &mut App, dark: bool) {
    models(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    listed(
        main,
        &[
            ("Small", "installed", 0, true),
            ("Large", "downloadable", 0, false),
        ],
    );
    main.test_speech_model("small");
    let heard = Heard::Partial {
        committed: "Check the upload".to_owned(),
        tentative: " and its retry button".to_owned(),
    };
    told(main, heard);
}

/// The Voice settings of a server with its own engine and no model yet.
pub fn models(app: &mut App, dark: bool) {
    models_of(
        app,
        dark,
        &[
            ("Small", "installed", 0, true),
            ("Parakeet", "downloading", 90, false),
            ("Large", "downloadable", 0, false),
        ],
    );
}

fn models_of(app: &mut App, dark: bool, all: &[(&str, &str, u64, bool)]) {
    ready(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut config = config();
    config["environment"]["capabilities"]["voiceTranscription"] = json!(true);
    main.set_config(&config);
    main.dictation
        .set_up(Some(microphone()), false, Chosen::Way(Way::Server));
    main.open_settings(Page::Voice);
    main.toggle_voice_advanced();
    main.may_write(Some(true));
    main.may_read(Some(true));
    main.set_preferred_languages(vec!["en".to_owned()]);
    offered(main, true, vec![Provider::Openai]);
    listed(main, all);
}
