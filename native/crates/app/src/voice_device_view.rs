//! The language on Settings → Voice, and the lists that open there.

use rune::{Align, El, ScrollSpec, Side, col, icon, row, text};
use talia_native_client::dictation::{
    AUTO, CLOUD_LANGUAGES, Way, effective_language, language_name,
};
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::At;
use talia_native_parts::select;

use crate::app::dictation::Pick;
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::icons;
use crate::left::{Left as _, Opener};
use crate::look::{Look, SMALL};
use crate::preferences_view::around;
use crate::settings_page::setting;

const LANGUAGE: &str = "voice-language";

/// What sound goes to: the languages it speaks, whether it finds them by itself, and what is said
/// of that. Also before its model is there: it is for the one that is offered.
fn spoken(main: &Main) -> Option<(Vec<String>, bool, String)> {
    match main.voice_kind()? {
        Way::Cloud(_) => {
            let all = CLOUD_LANGUAGES.map(|(code, _)| code.to_owned()).to_vec();
            let about = "The provider detects your language automatically.".to_owned();
            Some((all, true, about))
        }
        Way::Server => {
            let spoken = main.dictation_offer()?.spoken.as_ref()?;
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

/// The button of a list, with what is chosen in it. `off`: nothing can be chosen now.
pub(crate) fn select(
    look: &Look,
    main: &Main,
    pick: Pick,
    (key, name): (&'static str, &str),
    now: &str,
    off: bool,
) -> El {
    let open = main.voice_picking() == Some(pick) && !off;
    let button = select::button(look.paint(), now, open, off)
        .key(key)
        .label(format!("{name}: {now}"));
    if off {
        return button.expanded(false);
    }
    button
        .opens_list(open, "voice-pick", close)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_voice((!open).then_some(pick));
            }
        })
}

fn close(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.pick_voice(None);
    }
}

/// The open list of the [`select`] with the key `anchor`, and what closes it on a press beside it.
pub(crate) fn choices(
    look: &Look,
    (anchor, name): (&'static str, &str),
    rows: impl IntoIterator<Item = El>,
) -> [El; 2] {
    let at = At {
        anchor: anchor.to_owned(),
        side: Side::Bottom,
        align: Align::End,
    };
    let list = menu::menu::<App>(look.paint(), at, 280.0, rows)
        .key("voice-pick")
        .label(name.to_owned())
        .w(240.0)
        .closes_to(close, Opener::Window(anchor));
    [
        crate::floats::scrim("voice-pick-scrim", anchor, close),
        list,
    ]
}

/// A row of [`choices`].
pub(crate) fn choice(
    look: &Look,
    key: String,
    words: &str,
    on: bool,
    press: impl Fn(&mut App) + 'static,
) -> El {
    let row = Row::choice(words, on).build(look.paint());
    row.key(key).on_press(press)
}

/// An entry of a list with a search field, which keeps the keyboard.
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
    let scrim = crate::floats::scrim("voice-pick-scrim", anchor, |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.pick_voice(None);
        }
    });
    let list = col()
        .key("voice-pick")
        .surface("menu")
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

pub(crate) fn language(look: &Look, main: &Main, layers: &mut Vec<El>) -> Option<El> {
    if main.voice_is_asked() {
        let about = "Checking which languages the model supports…";
        return Some(
            setting(look, "Language", about, None, Vec::new()).key("voice-language-asked"),
        );
    }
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
        let mut rows = vec![choice(
            look,
            "language:auto".to_owned(),
            "Auto",
            wanted == AUTO,
            choose(AUTO),
        )];
        rows.extend(named.into_iter().map(|(name, code)| {
            let key = format!("language:{code}");
            choice(look, key, &name, wanted == code, choose(code))
        }));
        let list = (LANGUAGE, "Transcription language");
        layers.extend(choices(look, list, rows));
    }
    let now = said(&languages, detects, wanted);
    let button = select(
        look,
        main,
        Pick::Language,
        (LANGUAGE, "Language"),
        &now,
        false,
    );
    let row = setting(look, "Language", &about, None, vec![button]);
    Some(around(look, main, "speech-language", row))
}
