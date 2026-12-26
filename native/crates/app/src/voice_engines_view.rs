//! The server's speech engine on Settings → Voice: how it runs a model (`SpeechEngineRows`), a
//! file that is already there (`SpeechModelBrowser`), and a model tried with one's own voice
//! (`TranscriptionTest`).

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::dictation::{EngineStatus, Model, ModelChange};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::dictation::{Pick, TryPhase};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::preferences_view::around;
use crate::settings_page::{setting, switch};
use crate::voice_device_view::{entry, list};

/// `UNLOAD_LABELS`, in the order they are offered in.
const UNLOAD: [(&str, &str); 7] = [
    ("never", "Never"),
    ("immediately", "Immediately"),
    ("min_2", "After 2 minutes"),
    ("min_5", "After 5 minutes"),
    ("min_10", "After 10 minutes"),
    ("min_15", "After 15 minutes"),
    ("hour_1", "After 1 hour"),
];

fn button(look: &Look, key: &str, words: &str, off: bool, press: fn(&mut Main)) -> El {
    Button::new(words.to_owned())
        .variant(Variant::Outline)
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .key(key.to_owned())
        .label(words.to_owned())
}

/// The button of a list, with what is chosen in it.
fn choice(look: &Look, main: &Main, pick: Pick, key: &str, name: &str, now: &str) -> El {
    let open = main.voice_picking() == Some(pick);
    let off = main.speech_controls_off();
    let button = row()
        .key(key.to_owned())
        .role("button")
        .label(format!("{name}: {now}"))
        .expanded(open && !off)
        .h(32.0)
        .px(10.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, look.line)
        .items_center()
        .child(text(now.to_owned()).font(SMALL).color(look.text).nowrap())
        .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted));
    if off {
        return button.disabled(true);
    }
    button
        .focusable(true)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_voice((!open).then_some(pick));
            }
        })
}

/// An entry of the list of one of the engine's settings.
fn chosen(look: &Look, change: ModelChange, value: &str, words: &str, now: &str) -> El {
    let chosen = value.to_owned();
    let key = format!("speech-choice:{value}");
    entry(look, key, words, value == now, move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.pick_voice(None);
            main.change_speech_model(change, &chosen);
        }
    })
}

fn streaming(look: &Look, main: &Main, engine: &EngineStatus) -> El {
    let can = engine.supports_streaming;
    let about = if can {
        "Transcribe while recording for faster results and live words in the composer. Turn off \
         to transcribe after stopping, which may help when transcription falls behind."
    } else {
        "This model doesn’t support native streaming."
    };
    let control = switch(look, main.voice_device().streaming)
        .key("speech-streaming")
        .label("Streaming transcription".to_owned());
    let control = if can {
        control.on_press(|app: &mut App| {
            app.choose_voice_device(|device| device.streaming = !device.streaming);
        })
    } else {
        control.disabled(true)
    };
    setting(look, "Streaming transcription", about, None, vec![control])
}

fn hardware(look: &Look, main: &Main, engine: &EngineStatus, layers: &mut Vec<El>) -> El {
    let chosen_now = engine.acceleration.as_str();
    let now = match chosen_now {
        "auto" => "Auto",
        "cpu" => "CPU",
        other => { engine.gpu_devices.iter() }
            .find(|one| other.strip_prefix("gpu:") == Some(one.id.as_str()))
            .map_or("Selected GPU", |one| one.name.as_str()),
    };
    if main.voice_picking() == Some(Pick::Hardware) && !main.speech_controls_off() {
        let change = ModelChange::Hardware;
        let mut entries = vec![
            chosen(look, change, "auto", "Auto", chosen_now),
            chosen(look, change, "cpu", "CPU", chosen_now),
        ];
        entries.extend(engine.gpu_devices.iter().map(|one| {
            let value = format!("gpu:{}", one.id);
            chosen(look, change, &value, &one.name, chosen_now)
        }));
        layers.extend(list(
            look,
            "speech-hardware",
            "Transcription hardware",
            entries,
        ));
    }
    let name = "Transcription hardware";
    let control = choice(look, main, Pick::Hardware, "speech-hardware", name, now);
    let about = "Auto uses the environment’s GPU when it has one.";
    setting(look, "Hardware", about, None, vec![control])
}

fn unload_after(look: &Look, main: &Main, engine: &EngineStatus, layers: &mut Vec<El>) -> El {
    let chosen_now = engine.model_unload_timeout.as_str();
    let found = UNLOAD.iter().find(|(value, _)| *value == chosen_now);
    let now = found.map_or(chosen_now, |(_, words)| words);
    if main.voice_picking() == Some(Pick::Unload) && !main.speech_controls_off() {
        let entries = UNLOAD.map(|(value, words)| {
            chosen(look, ModelChange::UnloadTimeout, value, words, chosen_now)
        });
        layers.extend(list(
            look,
            "speech-unload",
            "Unload model",
            entries.to_vec(),
        ));
    }
    let control = choice(
        look,
        main,
        Pick::Unload,
        "speech-unload",
        "Unload model",
        now,
    );
    let about = "Release the model’s memory on the environment after it sits idle.";
    setting(look, "Unload model", about, None, vec![control]).key("speech-unload-row")
}

fn memory(look: &Look, main: &Main, state: &str) -> El {
    let about = match state {
        "busy" => "The speech engine is busy.",
        "unloaded" => "No speech model is loaded.",
        "loaded" => "The model reloads the next time you transcribe.",
        _ => "Model memory status is unavailable.",
    };
    let off = main.speech_controls_off() || state != "loaded";
    let unload = button(look, "speech-unload-now", "Unload now", off, |main| {
        main.change_speech_model(ModelChange::Unload, "");
    });
    setting(look, "Model memory", about, None, vec![unload]).key("speech-memory-row")
}

/// The switches and choices of the engine of `main`, on a page of `page`. None until it has said.
pub fn rows(look: &Look, page: &Main, main: &Main, layers: &mut Vec<El>) -> Vec<El> {
    let engine = match main.speech_models() {
        Some(Ok(listed)) if listed.unsupported.is_none() => &listed.engine,
        _ => return Vec::new(),
    };
    let hardware = hardware(look, main, engine, layers);
    let mut rows = vec![
        around(
            look,
            page,
            "speech-streaming",
            streaming(look, main, engine),
        ),
        around(look, page, "speech-hardware", hardware),
        unload_after(look, main, engine, layers),
    ];
    let state = engine.model_load_state.as_deref();
    rows.extend(state.map(|state| memory(look, main, state)));
    rows
}

/// The path of a model that is on the server's disk already, where one can be used.
pub fn link_form(look: &Look, main: &Main, engine: &EngineStatus) -> Option<El> {
    if !engine.supports_model_linking || !main.may_read_files() {
        return None;
    }
    let field = TextInput::new(main.model_path())
        .label("Path to a model file or folder already on this environment".to_owned())
        .placeholder("Already downloaded elsewhere? Paste the model file or folder path".to_owned())
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| app.field(|main| Some(main.model_path_mut())))
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.link_speech_models();
            }
        })
        .build(&look.kit)
        .key("speech-model-path");
    let off = !main.can_link_models();
    let used = button(look, "speech-model-link", "Use existing", off, |main| {
        main.link_speech_models();
    });
    Some(
        row()
            .key("speech-model-existing")
            .gap(8.0)
            .items_center()
            .child(col().grow(1.0).min_w(0.0).child(field))
            .child(used),
    )
}

/// "Test model", on the row of the chosen one.
pub fn test_button(look: &Look, main: &Main, model: &Model) -> Option<El> {
    let chosen = model.active && model.state == "installed";
    if !chosen || !main.has_microphone() {
        return None;
    }
    let running = main.model_test().is_some_and(|test| {
        matches!(
            test.phase,
            TryPhase::Asking(_) | TryPhase::Recording | TryPhase::Transcribing
        )
    });
    let words = format!("Test {}", model.name);
    let id = model.id.clone();
    Some(
        Button::new("Test model".to_owned())
            .variant(Variant::Outline)
            .size(Size::Xs)
            .disabled(running)
            .build(look.paint())
            .on_press(move |app: &mut App| {
                app.only_this_records();
                if let Some(main) = app.main_mut() {
                    main.test_speech_model(&id);
                }
            })
            .key("model-test")
            .label(words),
    )
}

fn level(look: &Look, level: f32) -> El {
    let part = level.clamp(0.0, 1.0);
    row()
        .key("model-test-level")
        .w(64.0)
        .h(4.0)
        .radius(2.0)
        .fill(look.line)
        .child(el().w(64.0 * part).h(4.0).radius(2.0).fill(look.text))
}

/// What the model heard, under its row.
pub fn test_box(look: &Look, main: &Main, model: &Model) -> Option<El> {
    let test = main.model_test().filter(|test| test.model() == model.id)?;
    let note = |words: &str, color: Color| {
        text(words.to_owned())
            .font(TINY)
            .color(color)
            .wrap()
            .key("model-test-note")
    };
    let said = |sure: &str, rest: &str| {
        let words = format!("{sure}{rest}");
        col()
            .key("model-test-words")
            .role("status")
            .label(format!("Test transcript: {words}"))
            .child(
                text(words.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .wrap(),
            )
    };
    let mut about = col().grow(1.0).min_w(0.0).gap(6.0);
    let mut buttons = Vec::new();
    match &test.phase {
        TryPhase::Asking(_) => {
            about = about.child(note("Waiting for access to the microphone…", look.muted));
        }
        TryPhase::Recording => {
            about = match test.partial() {
                Some((sure, rest)) => about.child(said(sure, rest)),
                None => about.child(note(
                    "Say a sentence. Cleanup is skipped, so you see exactly what the model heard.",
                    look.muted,
                )),
            };
            about = about.child(level(look, test.level()));
            buttons.push(button(look, "model-test-stop", "Stop", false, |main| {
                main.finish_model_test();
            }));
        }
        TryPhase::Transcribing => {
            if let Some((sure, rest)) = test.partial() {
                about = about.child(said(sure, rest));
            }
            about = about.child(note("Transcribing…", look.muted));
        }
        TryPhase::Done(words) if words.is_empty() => {
            about = about.child(said("No speech recognized. Try again.", ""));
        }
        TryPhase::Done(words) => about = about.child(said(words, "")),
        TryPhase::Failed(why) => {
            about = about.child(note(why, look.failed).role("alert"));
        }
    }
    if test.was_cut() {
        let words = "Stopped after 60 seconds.";
        about = about.child(
            text(words)
                .font(TINY)
                .color(look.muted)
                .role("status")
                .label(words)
                .key("model-test-cut"),
        );
    }
    buttons.push(button(
        look,
        "model-test-close",
        "Close model test",
        false,
        Main::close_model_test,
    ));
    Some(
        row()
            .key("model-test-box")
            .px(12.0)
            .py(10.0)
            .gap(10.0)
            .items_center()
            .child(about)
            .children(buttons),
    )
}
