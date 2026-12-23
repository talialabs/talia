//! The model browser on Settings → Voice (`SpeechModelBrowser`): search, the languages and the
//! order, and what a row says of its model (`ModelBenchmarks`, the badges).

use rune::{El, Icon, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, TextInput};
use talia_native_client::dictation::browser::{
    Role, Sort, Tier, decimal, language_label, order_languages,
};
use talia_native_client::dictation::{Model, Models};
use talia_native_client::pull_edit::fold;

use crate::app::dictation::Pick;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::voice_device_view::{entry, list};

const SORTS: [(Sort, &str); 4] = [
    (Sort::Recommended, "Recommended"),
    (Sort::Size, "Smallest"),
    (Sort::Accuracy, "Most accurate"),
    (Sort::Speed, "Fastest"),
];

/// A button that opens one of the two lists.
fn menu_button(
    look: &Look,
    main: &Main,
    pick: Pick,
    key: &'static str,
    label: String,
    words: &str,
) -> El {
    let open = main.voice_picking() == Some(pick);
    Button::new(words.to_owned())
        .variant(ButtonVariant::Outline)
        .build(&look.kit)
        .key(key)
        .label(label)
        .expanded(open)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_model_menu((!open).then_some(pick));
            }
        })
}

fn language_list(look: &Look, main: &Main, spoken: &[String], chosen: &[String]) -> [El; 2] {
    let browser = main.model_browser();
    let needle = fold(browser.language_search().text.trim());
    let field = TextInput::new(browser.language_search())
        .label("Search languages".to_owned())
        .placeholder("Search languages".to_owned())
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.model_language_search_mut(),
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .build(&look.kit)
        .key("speech-language-search");
    let toggle = |code: Option<&str>| {
        let code = code.map(str::to_owned);
        move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.choose_model_language(code.as_deref());
            }
        }
    };
    let mut entries = vec![field];
    if needle.is_empty() {
        let key = "speech-languages:all".to_owned();
        entries.push(entry(
            look,
            key,
            "All languages",
            chosen.is_empty(),
            toggle(None),
        ));
    }
    let ordered = order_languages(spoken, &main.preferred_languages());
    let shown = ordered.iter().filter_map(|code| {
        let name = language_label(code);
        (needle.is_empty() || code.contains(&needle) || fold(&name).contains(&needle))
            .then_some((code, name))
    });
    let before = entries.len();
    entries.extend(shown.map(|(code, name)| {
        let key = format!("speech-languages:{code}");
        entry(look, key, &name, chosen.contains(code), toggle(Some(code)))
    }));
    if entries.len() == before {
        entries.push(
            text("No languages match.")
                .font(TINY)
                .color(look.muted)
                .key("speech-languages:none"),
        );
    }
    list(
        look,
        "speech-language-filter",
        "Browse models by language",
        entries,
    )
}

fn sort_list(look: &Look, main: &Main, chosen: &[String]) -> [El; 2] {
    let browser = main.model_browser();
    let by = chosen.first().map_or("en", String::as_str);
    let mut entries: Vec<El> = SORTS
        .iter()
        .map(|&(sort, words)| {
            let said = if sort == Sort::Accuracy {
                format!("Most accurate in {}", language_label(by))
            } else {
                words.to_owned()
            };
            let key = format!("speech-sort:{words}");
            entry(
                look,
                key,
                &said,
                browser.sort == sort,
                move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.sort_models(sort);
                        main.open_model_menu(None);
                    }
                },
            )
        })
        .collect();
    let key = "speech-sort:downloaded".to_owned();
    let only = browser.downloaded_only;
    entries.push(entry(
        look,
        key,
        "Downloaded only",
        only,
        |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_downloaded_only();
            }
        },
    ));
    list(look, "speech-sort", "Sort by", entries)
}

/// Search, the languages and the order.
pub fn toolbar(
    look: &Look,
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
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.model_search_mut(),
            Screen::Pairing(_) => &mut app.nowhere,
        })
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
    let mut spoken: Vec<String> = Vec::new();
    for model in &listed.models {
        for code in &model.languages {
            if !spoken.contains(code) {
                spoken.push(code.clone());
            }
        }
    }
    let names = chosen.iter().map(|code| language_label(code));
    let languages = if chosen.is_empty() {
        "All languages".to_owned()
    } else {
        names.collect::<Vec<_>>().join(", ")
    };
    let found = SORTS.iter().find(|(sort, _)| *sort == browser.sort);
    let sort = found.map_or("Recommended", |(_, words)| words);
    let only = if browser.downloaded_only {
        ", downloaded only"
    } else {
        ""
    };
    match main.voice_picking() {
        Some(Pick::Languages) => layers.extend(language_list(look, main, &spoken, chosen)),
        Some(Pick::Sort) => layers.extend(sort_list(look, main, chosen)),
        _ => {}
    }
    row()
        .key("speech-model-toolbar")
        .gap(8.0)
        .items_center()
        .child(search)
        .child(menu_button(
            look,
            main,
            Pick::Languages,
            "speech-language-filter",
            format!("Filter by language: {languages}"),
            &languages,
        ))
        .child(menu_button(
            look,
            main,
            Pick::Sort,
            "speech-sort",
            format!("Sort and filter models: {sort}{only}"),
            sort,
        ))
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
        .radius(12.0)
        .border(1.0, look.line)
        .children(none)
        .children(rows)
}

fn badge(look: &Look, sign: &'static Icon, key: &str, words: &str, means: &str) -> El {
    row()
        .key(key.to_owned())
        .role("status")
        .label(format!("{words}: {means}"))
        .help(means.to_owned())
        .gap(4.0)
        .px(6.0)
        .h(18.0)
        .radius(6.0)
        .border(1.0, look.line)
        .items_center()
        .child(icon(sign, 12.0).color(look.muted))
        .child(text(words.to_owned()).font(TINY).color(look.muted).nowrap())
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
