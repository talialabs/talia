//! This device on Settings → Voice: which language is spoken, and which microphones
//! record.

use rune::{Align, El, ScrollSpec, Side, col, el, icon, row, text};
use talia_native_client::dictation::{
    AUTO, CLOUD_LANGUAGES, Way, effective_language, language_name,
};

use crate::app::dictation::Pick;
use crate::app::{App, Main};
use crate::icons;
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::preferences_view::around;
use crate::voice_mic_view;

/// What a press would send sound to: the languages it speaks, whether it finds them by itself,
/// and what is said of that.
fn spoken(main: &Main) -> Option<(Vec<String>, bool, String)> {
    match main.voice_way()? {
        Way::Cloud(_) => {
            let all = CLOUD_LANGUAGES.map(|(code, _)| code.to_owned()).to_vec();
            let about = "The provider detects your language automatically.".to_owned();
            Some((all, true, about))
        }
        Way::Server => {
            let spoken = main.voice_offer()?.spoken.as_ref()?;
            let model = if spoken.model.is_empty() {
                "This model"
            } else {
                &spoken.model
            };
            let about = if spoken.detects {
                format!("{model} detects the language automatically.")
            } else {
                format!("{model} uses one fixed language.")
            };
            Some((spoken.languages.clone(), spoken.detects, about))
        }
    }
}

/// What the language button says (`SpeechLanguageSelect`).
fn said(languages: &[String], detects: bool, wanted: &str) -> String {
    let means = effective_language(languages, detects, wanted);
    let name = if means == AUTO {
        "Auto-detect".to_owned()
    } else {
        language_name(means)
    };
    if wanted != AUTO && wanted != means {
        format!("{name} ({} unavailable)", language_name(wanted))
    } else if wanted == AUTO && means != AUTO {
        format!("Auto ({name})")
    } else {
        name
    }
}

/// A row with its name, what it means and the button that opens its list.
fn setting(
    look: &Look,
    main: &Main,
    pick: Pick,
    key: &'static str,
    name: &str,
    about: String,
    now: String,
) -> El {
    let open = main.voice_picking() == Some(pick);
    let button = row()
        .key(key)
        .role("button")
        .focusable(true)
        .label(format!("{name}: {now}"))
        .opens_list(open, "voice-pick", |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_voice(None);
            }
        })
        .h(32.0)
        .px(10.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, look.line)
        .items_center()
        .hover_fill(look.hover)
        .child(text(now).font(SMALL).color(look.text).nowrap())
        .child(icon(&icons::CHEVRON_DOWN, 14.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_voice((!open).then_some(pick));
            }
        });
    row()
        .key(format!("{key}-setting"))
        .items_center()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text(name.to_owned()).font(TITLE).color(look.text))
                .child(text(about).font(TINY).color(look.muted).wrap()),
        )
        .child(button)
}

pub(crate) fn entry(
    look: &Look,
    key: String,
    words: &str,
    on: bool,
    press: impl Fn(&mut App) + 'static,
) -> El {
    row()
        .key(key)
        .role("menuitemradio")
        .focusable(true)
        .label(words.to_owned())
        .checked(on)
        .h(30.0)
        .px(10.0)
        .gap(8.0)
        .radius(6.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            text(words.to_owned())
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .nowrap(),
        )
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .on_press(press)
}

/// The open list, under its button, and what closes it on a press beside it.
pub(crate) fn list(look: &Look, anchor: &'static str, label: &str, entries: Vec<El>) -> [El; 2] {
    let scrim = el()
        .key("voice-pick-scrim")
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .anchored_backdrop(anchor)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_voice(None);
            }
        });
    let list = col()
        .key("voice-pick")
        .role("menu")
        .label(label.to_owned())
        .anchored(anchor, Side::Bottom, Align::End, 4.0)
        .w(240.0)
        .max_h(280.0)
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .scroll(ScrollSpec::default())
        .closes(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_voice(None);
            }
        })
        .children(entries);
    [scrim, list]
}

fn language(look: &Look, main: &Main, layers: &mut Vec<El>) -> Option<El> {
    let (languages, detects, about) = spoken(main)?;
    let wanted = main.voice_device().language.as_str();
    if main.voice_picking() == Some(Pick::Language) {
        let choose = |code: &str| {
            let code = code.to_owned();
            move |app: &mut App| app.choose_voice_device(|device| device.language.clone_from(&code))
        };
        let mut named: Vec<(String, &str)> = { languages.iter() }
            .map(|code| (language_name(code), code.as_str()))
            .collect();
        named.sort();
        let mut entries = vec![entry(
            look,
            "language:auto".to_owned(),
            "Auto",
            wanted == AUTO,
            choose(AUTO),
        )];
        entries.extend(named.into_iter().map(|(name, code)| {
            let key = format!("language:{code}");
            entry(look, key, &name, wanted == code, choose(code))
        }));
        layers.extend(list(
            look,
            "voice-language",
            "Transcription language",
            entries,
        ));
    }
    Some(setting(
        look,
        main,
        Pick::Language,
        "voice-language",
        "Language",
        about,
        said(&languages, detects, wanted),
    ))
}

/// The language and the microphones; none when this app cannot record.
pub fn section(look: &Look, main: &Main, layers: &mut Vec<El>) -> Option<El> {
    main.has_microphone().then(|| {
        col()
            .key("voice-device")
            .gap(12.0)
            .children(
                language(look, main, layers)
                    .map(|part| around(look, main, "speech-language", part)),
            )
            .child(voice_mic_view::section(look, main))
    })
}
