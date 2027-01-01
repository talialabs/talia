//! The model browser on Settings → Voice (`SpeechModelBrowser`): search, the languages and the
//! order, and what a row says of its model (`ModelBenchmarks`, the badges).

use std::sync::Arc;

use rune::{Align, El, Icon, ScrollSpec, Side, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_client::dictation::browser::{
    Role, Sort, Tier, decimal, language_label, order_languages,
};
use talia_native_client::dictation::{Model, Models};
use talia_native_client::find::lists;
use talia_native_parts::badge::{Badge, Tone};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::menu::{self, Row};
use talia_native_parts::searched::{Choice, Fits, Searched};
use talia_native_parts::values;

use crate::app::dictation::Pick;
use crate::app::{App, Main};
use crate::floats::searched;
use crate::icons;
use crate::left::{Left as _, Opener, and_back};
use crate::look::{Look, SMALL};
use crate::pane_view::own_machine;
use crate::voice_device_view::{choices, close};

const SORTS: [(Sort, &str); 4] = [
    (Sort::Recommended, "Recommended"),
    (Sort::Size, "Smallest"),
    (Sort::Accuracy, "Most accurate"),
    (Sort::Speed, "Fastest"),
];

/// The button of one of the two lists.
fn button(look: &Look, words: &str) -> El {
    Button::new(words.to_owned())
        .variant(Variant::Outline)
        .size(Size::Xs)
        .build(look.paint())
}

/// How wide the button of the languages gets, however many are chosen (`max-w-56`).
const CHOSEN: f32 = 224.0;

/// The languages that the models are chosen by. Several can be, so the list stays open.
fn languages(
    look: &Look,
    app: &App,
    main: &Main,
    listed: &Models,
    chosen: &[String],
    layers: &mut Vec<El>,
) -> El {
    let names = chosen.iter().map(|code| language_label(code));
    let now = if chosen.is_empty() {
        "All languages".to_owned()
    } else {
        names.collect::<Vec<_>>().join(", ")
    };
    let button = button(look, &now)
        .max_w(CHOSEN)
        .label(format!("Filter by language: {now}"));
    let mut spoken: Vec<String> = Vec::new();
    for code in listed.models.iter().flat_map(|model| &model.languages) {
        if !spoken.contains(code) {
            spoken.push(code.clone());
        }
    }
    let all = Row::check("All languages", chosen.is_empty());
    let mut choices = vec![Choice::new(ALL, all).unsearched()];
    let ordered = order_languages(&spoken, &main.preferred_languages());
    choices.extend(ordered.into_iter().map(|code| {
        let row = Row::check(language_label(&code), chosen.contains(&code));
        Choice::new(code.clone(), row).also(code)
    }));
    let server: Arc<str> = app.shown_server().into();
    let of = Arc::clone(&server);
    let list = Searched::new(
        "speech-languages",
        "Browse models by language",
        choices,
        move |app: &mut App| app.model_languages_search(&server),
    )
    .hint("Search languages")
    .none("No languages match.")
    .fits(Fits {
        words: lists::name,
        typed: lists::in_name,
        apart: true,
    })
    .owned(move |row| own_machine(&of, row))
    .wide(240.0)
    .at(Side::Bottom, Align::End)
    .stays()
    .on_take(|app, id, _| {
        if let Some(main) = app.main_mut() {
            main.choose_model_language((id != ALL).then_some(id));
        }
    });
    let search = main.model_browser().language_search();
    searched(look, list, search, button, layers)
}

/// The id of "All languages" between the codes of the languages.
const ALL: &str = "all";

const SORT: &str = "speech-sort";

/// The order of the models, and whether only those are listed that are there.
fn order(look: &Look, main: &Main, chosen: &[String], layers: &mut Vec<El>) -> El {
    let browser = main.model_browser();
    let only = browser.downloaded_only;
    let open = main.voice_picking() == Some(Pick::Sort);
    if open {
        let paint = look.paint();
        let by = chosen.first().map_or("en", String::as_str);
        let mut rows = vec![menu::heading(paint, "Sort by")];
        rows.extend(SORTS.map(|(sort, words)| {
            let said = if sort == Sort::Accuracy {
                format!("Most accurate in {}", language_label(by))
            } else {
                words.to_owned()
            };
            let choose = move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.sort_models(sort);
                    main.pick_voice(None);
                }
            };
            let row = Row::choice(said, browser.sort == sort).ticked();
            row.build(paint)
                .key(format!("{SORT}:{words}"))
                .on_press(and_back(Opener::window(SORT), choose))
        }));
        rows.push(menu::separator(paint));
        // It stays open: this one can go with each order.
        let toggle = |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_downloaded_only();
            }
        };
        let row = Row::check("Downloaded only", only).build(paint);
        rows.push(row.key(format!("{SORT}:downloaded")).on_press(toggle));
        layers.extend(choices(look, (SORT, "Sort by"), rows));
    }
    let found = SORTS.iter().find(|(sort, _)| *sort == browser.sort);
    let now = found.map_or("Recommended", |(_, words)| words);
    let only = if only { ", downloaded only" } else { "" };
    let toggle = move |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.pick_voice((!open).then_some(Pick::Sort));
        }
    };
    button(look, now)
        .key(SORT)
        .label(format!("Sort and filter models: {now}{only}"))
        .opens_menu(open, "voice-pick", toggle, close)
}

/// Search, the languages and the order.
pub fn toolbar(
    look: &Look,
    app: &App,
    main: &Main,
    listed: &Models,
    chosen: &[String],
    layers: &mut Vec<El>,
) -> El {
    let browser = main.model_browser();
    let field = TextInput::new(browser.search())
        .label("Search transcription models".to_owned())
        .placeholder("Search models".to_owned())
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| app.field(|main| Some(main.model_search_mut())))
        .build(&look.kit)
        .key("speech-model-search");
    let mut search = col().grow(1.0).min_w(0.0).child(field);
    // Escape empties the search before it closes anything.
    if !browser.search().text.is_empty() {
        search = search.on_escape(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.clear_model_search();
            }
        });
    }
    row()
        .key("speech-model-toolbar")
        .gap(8.0)
        .items_center()
        .child(search)
        .child(languages(look, app, main, listed, chosen, layers))
        .child(order(look, main, chosen, layers))
}

/// The rows, in a box that scrolls.
pub fn region(look: &Look, rows: Vec<El>) -> El {
    let none = rows.is_empty().then(|| {
        text("No models match.")
            .font(SMALL)
            .color(look.muted)
            .key("speech-models-none")
    });
    col()
        .key("speech-model-list")
        .role("region")
        .label("Transcription models")
        .max_h(384.0)
        .scroll(ScrollSpec::default())
        .radius(values::CARD)
        .border(1.0, look.line)
        .children(none)
        .children(rows)
}

fn badge(look: &Look, sign: &'static Icon, key: &str, words: &str, means: &str) -> El {
    Badge::new(words)
        .tone(Tone::Outline)
        .icon(sign)
        .help(means)
        .build(look.paint())
        .key(key.to_owned())
        .role("status")
        .label(format!("{words}: {means}"))
}

/// What a model is good for, beside its name.
pub fn badges(look: &Look, model: &Model, role: Option<Role>) -> Vec<El> {
    let mut badges = Vec::new();
    badges.extend(role.map(|role| {
        let (words, means) = match role {
            Role::Recommended => (
                "Recommended",
                "Balanced accuracy and speed for your selected languages on Handy’s reference \
                 benchmarks.",
            ),
            Role::Faster => (
                "Faster",
                "Quicker than Recommended on this reference tier, with useful accuracy.",
            ),
            Role::Accurate => (
                "More accurate",
                "Higher accuracy with a longer reference processing budget for your selected \
                 languages.",
            ),
        };
        badge(look, &icons::STAR, "model-role", words, means)
    }));
    if model.supports_streaming {
        let means = "This model can transcribe speech while you record.";
        let sign = &icons::AUDIO_LINES;
        badges.push(badge(look, sign, "model-streams", "Streaming", means));
    }
    if model.supports_translation {
        let means = "Can write English text from speech in another language. Turn on Translate \
                     to English to use it.";
        let sign = &icons::LANGUAGES;
        badges.push(badge(look, sign, "model-translates", "Translate", means));
    }
    badges
}

/// The scores, then the plain facts (`ModelBenchmarks`).
pub fn facts(model: &Model, languages: &[String], tier: Option<Tier>) -> Vec<String> {
    let mut facts = Vec::new();
    if let Some(data) = &model.benchmark {
        let first = || {
            let measured = model.languages.iter();
            let found = { measured }.find(|code| data.accuracy.contains_key(code.as_str()));
            found.or_else(|| model.languages.first()).cloned()
        };
        let visible = if languages.is_empty() {
            first().into_iter().collect()
        } else {
            languages.to_vec()
        };
        for code in &visible {
            let name = language_label(code);
            facts.push(match data.accuracy.get(code.as_str()) {
                Some(score) => format!(
                    "{name}: {} ({}% error)",
                    score.grade,
                    decimal(score.error_percent)
                ),
                None => format!("{name}: not benchmarked"),
            });
        }
        facts.push(match data.seconds(tier) {
            None => "Speed: update server for this benchmark".to_owned(),
            Some(None) => "Speed: not benchmarked".to_owned(),
            Some(Some(seconds)) => format!("Speed: {} s / 30 s", decimal(seconds)),
        });
    }
    let count = model.languages.len();
    if count > 1 {
        facts.push(format!("{count} languages"));
    } else if model.benchmark.is_none() {
        let only = model.languages.first();
        facts.extend(only.map(|code| language_label(code)));
    }
    facts.push(format!("{} MB", (model.size + 512 * 1024) / (1024 * 1024)));
    facts
}
