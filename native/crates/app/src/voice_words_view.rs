//! The dictionaries and how speech is taken on Settings → Voice.

use rune::{El, Tx, col, row, text};
use rune_kit::{SelectOption, TextArea, TextInput};
use talia_native_client::catalog::{self, Catalog};
use talia_native_client::dictation::vocabulary::{ALIASES, Word, added};
use talia_native_client::dictation::{Provider, Shortcut, VoiceDevice, Way};
use talia_native_client::settings::{self, Config};
use talia_native_client::wire::ModelSelection;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::dictation::{Book, SHARED_WORDS};
use crate::app::model_picker::{Job, Offer, Place};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::model_place_view::saves;
use crate::preferences_view::around;
use crate::preferences_view::{source, way_back};
use crate::prose::Prose as _;
use crate::settings_page::{app_select, setting, switch};
use crate::trackers_writing_view::{Own, able, model_row, seed};
use crate::voice_page_view::lines;

fn button(look: &Look, label: &str, off: bool, press: impl Fn(&mut App) + 'static) -> El {
    Button::new(label.to_owned())
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(press)
}

fn field(edit: &rune::TextEdit, label: &str, placeholder: &str) -> TextInput {
    TextInput::new(edit)
        .label(label.to_owned())
        .placeholder(placeholder.to_owned())
        .width(None)
        .height(30.0)
        .text_style(SMALL)
}

/// The element keys of a dictionary, apart from the other's.
fn prefix(book: Book) -> &'static str {
    match book {
        Book::Device => "",
        Book::Shared => "shared-",
    }
}

fn word(look: &Look, main: &Main, book: Book, one: &Word, off: bool) -> El {
    let term = one.term.clone();
    let mine = prefix(book);
    let alias = main.typed_alias(book).filter(|alias| alias.0 == one.term);
    let open = alias.is_some();
    let top = {
        let (opened, removed) = (term.clone(), term.clone());
        row()
            .gap(8.0)
            .items_center()
            .child(
                text(term.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.text)
                    .grow(1.0),
            )
            .children((one.aliases.len() < ALIASES).then(|| {
                button(look, "Alias", off, |_| {})
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            main.alias_word(book, (!open).then(|| opened.clone()));
                            if !open {
                                tx.focus(format!("voice-{mine}alias"), false);
                            }
                        }
                    })
                    .key(format!("{mine}alias:{term}"))
                    .label(format!("Add an alias for {term}"))
            }))
            .child(
                button(look, "Remove", off, move |app| {
                    app.remove_word(book, &removed);
                })
                .key(format!("{mine}remove-word:{term}"))
                .label(format!("Remove {term}")),
            )
    };
    let heard = (!one.aliases.is_empty()).then(|| {
        text(format!("\u{2190} {}", one.aliases.join(", ")))
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    let typing = alias.filter(|_| !off).map(|(_, edit)| {
        field(edit, &format!("Alias for {term}"), "Misspelling")
            .on_edit(move |app: &mut App| app.field(|main| main.alias_field(book)))
            .on_submit(move |app: &mut App, _: &mut Tx| app.add_alias(book))
            .build(&look.kit)
            .key(format!("voice-{mine}alias"))
            .autofocus()
    });
    col()
        .key(format!("{mine}word:{term}"))
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .child(top)
        .children(heard)
        .children(typing)
}

/// A dictionary: what it is, the field of new words, and a row for each word.
/// `from` stands beside its title; `locked` says why nothing of it can be changed now.
fn dictionary(
    look: &Look,
    main: &Main,
    book: Book,
    (title, about): (&str, String),
    from: Vec<El>,
    locked: Option<&'static str>,
) -> El {
    let words = main.dictionary_words(book);
    let mine = prefix(book);
    let typed = main.typed_word(book);
    let off = locked.is_some() || added(&words, &typed.text).is_none();
    let label = match book {
        Book::Device => "Add a word or phrase to your dictionary",
        Book::Shared if main.settings_scope().is_some() => {
            "Add a word or phrase to the project dictionary"
        }
        Book::Shared => "Add a word or phrase to the shared dictionary",
    };
    let entry = field(typed, label, "Add words, separated by commas")
        .on_edit(move |app: &mut App| app.field(|main| Some(main.word_field(book))))
        .on_submit(move |app: &mut App, _: &mut Tx| app.add_words(book))
        .build(&look.kit)
        .key(format!("voice-{mine}word"));
    let add = col()
        .px(16.0)
        .py(14.0)
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    text(title.to_owned())
                        .font(TITLE)
                        .color(look.text)
                        .grow(1.0),
                )
                .children(from),
        )
        .child(text(about).font(TINY).color(look.muted).wrap())
        .children(locked.map(|why| text(why).font(TINY).color(look.muted).wrap()))
        .child(
            row()
                .key(format!("voice-{mine}entry"))
                .gap(8.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(entry))
                .child(
                    button(look, "Add", off, move |app| app.add_words(book))
                        .key(format!("voice-{mine}word-add")),
                ),
        );
    let mut rows = vec![add];
    let locked = locked.is_some();
    rows.extend(words.iter().map(|one| word(look, main, book, one, locked)));
    lines(look, rows).key(format!("voice-{mine}words"))
}

pub(crate) fn own(look: &Look, main: &Main) -> El {
    let locked = main
        .settings_scope()
        .map(|_| "Saved on this device. Select All projects to change it.");
    let about = "Names and terms to spell your way, saved on this device.".to_owned();
    let heading = ("Your dictionary", about);
    dictionary(look, main, Book::Device, heading, Vec::new(), locked)
}

/// The words everyone dictates with on this server, or in the project whose settings these are.
/// Not drawn while they are not read.
pub(crate) fn shared(look: &Look, main: &Main) -> Option<El> {
    main.shared_words()?;
    let project = main.settings_scope().map(|id| {
        let found = main.view.shell.projects.iter().find(|one| one.id == id);
        found.map_or("this project", |one| one.title.as_str())
    });
    let (title, about) = match project {
        Some(name) => (
            "Project dictionary",
            format!("Used by everyone who dictates in {name}."),
        ),
        None => (
            "Shared dictionary",
            "Used by everyone who dictates on this environment.".to_owned(),
        ),
    };
    let locked = (!main.can_change_words(Book::Shared))
        .then_some("Reconnect the selected environment to change this setting.");
    // Where a project's list comes from, and the way back from its own.
    let reset = (SHARED_WORDS, "Reset to inherited value");
    let back = way_back(
        look,
        main,
        "speech-project-dictionary",
        reset,
        false,
        |_| {},
    );
    let from = source(look, main, SHARED_WORDS).into_iter().chain(back);
    let heading = (title, about);
    let from = from.collect();
    Some(dictionary(look, main, Book::Shared, heading, from, locked))
}

pub(crate) fn toggle(
    look: &Look,
    key: &'static str,
    title: &str,
    about: &str,
    on: bool,
    press: impl Fn(&mut App) + 'static,
) -> El {
    let control = switch(look, on).key(key).label(title.to_owned());
    setting(look, title, about, None, vec![control.on_press(press)])
}

/// The switches of how a recording is taken (the web app's "Recognition").
pub(crate) fn recognition(look: &Look, main: &Main) -> Vec<El> {
    let device = main.voice_device();
    let way = main.voice_kind();
    let spoken = main.dictation_offer();
    let spoken = spoken.and_then(|offer| offer.spoken.as_ref());
    let mut rows = Vec::new();
    if way == Some(Way::Server) && spoken.is_some_and(|spoken| spoken.translates) {
        let row = toggle(
            look,
            "voice-translate",
            "Translate to English",
            "Speak any language and get English text.",
            device.translate,
            |app| app.choose_voice_device(|device| device.translate = !device.translate),
        );
        rows.push(row.key("voice-translate-row"));
    }
    let filtering = "Silence filtering";
    let silence = switch(look, device.silence_filtering)
        .key("voice-silence")
        .label(filtering);
    let (about, silence) = if way == Some(Way::Cloud(Provider::Openai)) {
        ("OpenAI handles silence itself.", silence.disabled(true))
    } else {
        let silence = silence.on_press(|app: &mut App| {
            app.choose_voice_device(|device| {
                device.silence_filtering = !device.silence_filtering;
            });
        });
        (
            "Skip silence and background noise before transcribing.",
            silence,
        )
    };
    let silence = setting(look, filtering, about, None, vec![silence]);
    rows.push(around(look, main, "speech-silence-filtering", silence));
    let fillers = toggle(
        look,
        "voice-fillers",
        "Remove filler words",
        "Drop “um” and “uh” from transcripts.",
        device.remove_fillers,
        |app| app.choose_voice_device(|device| device.remove_fillers = !device.remove_fillers),
    );
    rows.push(around(look, main, "remove-filler-words", fillers));
    rows
}

/// "Show words while dictating".
pub(crate) fn live(look: &Look, main: &Main) -> El {
    toggle(
        look,
        "voice-live-words",
        "Show words while dictating",
        "Show words in the composer as you speak with a streaming model.",
        main.voice_device().live_words,
        |app| app.choose_voice_device(|device| device.live_words = !device.live_words),
    )
}

/// "Clean up transcripts": the person's word for it.
pub(crate) fn cleanup(look: &Look, main: &Main) -> El {
    toggle(
        look,
        "voice-cleanup",
        "Clean up transcripts",
        "Off by default. Sends the transcript and nearby draft text, never audio, to the cleanup \
         model.",
        main.voice_device().cleanup,
        |app| app.choose_voice_device(VoiceDevice::switch_cleanup),
    )
}

/// How transcripts are cleaned; nothing while they are not.
pub(crate) fn cleaning(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    if !main.voice_device().cleanup {
        return Vec::new();
    }
    let mut rows = vec![instructions(look, main, layer)];
    rows.extend(
        model(look, main, layer).map(|row| around(look, main, "speech-post-processing-model", row)),
    );
    let cue = cue(look, main);
    rows.push(around(look, main, "speech-correction-word", cue));
    rows
}

/// The server's model for cleanup, when it is not the one that writes other text.
fn model(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    const KEY: &str = "speechPostProcessingModelSelection";
    if !main.server_config().loaded() {
        return None;
    }
    let config = main.scoped_config();
    let catalog = able(&config, Job::Writes);
    let config = cleaning_with(main, config, &catalog, KEY);
    let start = seed(
        &catalog,
        &[&config.settings()["textGenerationModelSelection"]],
    );
    let own = Own {
        id: "speech-post-processing-model",
        key: KEY,
        title: "Cleanup model",
        about: "Model for transcript cleanup, such as a cheaper or faster one. When off, the text \
                generation model of the Threads page cleans.",
        reset: "Reset cleanup model to default",
        label: "Use a separate cleanup model",
        place: Place {
            options: Some("cleanup-effort"),
            shared: Some(Job::Writes),
            ..Place::new(
                "cleanup-model",
                "Cleanup model",
                |main| {
                    let config = main.scoped_config();
                    let catalog = able(&config, Job::Writes);
                    let config = cleaning_with(main, config, &catalog, KEY);
                    let chosen = settings::selection(&config.settings()[KEY]);
                    Offer { catalog, chosen }
                },
                saves(KEY),
            )
        },
        locked: main.voice_setting_off(KEY),
    };
    Some(model_row(look, main, layer, &config, &catalog, start, own))
}

/// The configuration as the row reads it: the server cleans with the text generation model while
/// the chosen model's provider is off or gone (`resolveSpeechPostProcessingModelSelection`), and
/// the transcript goes where that one is.
fn cleaning_with(main: &Main, config: Config, catalog: &Catalog, key: &str) -> Config {
    let generators = main.generators();
    let usable = |one: &ModelSelection| {
        let id = one.instance_id.as_str();
        let providers = config.value()["providers"].as_array();
        let gone = (providers.into_iter().flatten()).any(|provider| {
            provider["instanceId"] == id && provider["availability"] == "unavailable"
        });
        match generators.iter().find(|generator| generator.id == id) {
            Some(generator) => generator.enabled(),
            None => !gone && catalog.provider(id).is_some(),
        }
    };
    let kept = config.settings();
    if settings::selection(&kept[key]).is_none_or(|one| usable(&one)) {
        return config;
    }
    let other = &kept["textGenerationModelSelection"];
    let other = settings::selection(other)
        .filter(|one| usable(one))
        .or_else(|| seed(catalog, &[other]));
    let Some(other) = other else {
        return config;
    };
    let mut shown = kept.clone();
    shown[key] = catalog::selection(&other);
    config.with_settings(shown)
}

/// Built-in instructions, or the person's own.
fn instructions(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let own = main.voice_device().own_instructions;
    let about = if own {
        "Your own instructions for cleanup."
    } else {
        "Fix punctuation, numbers, lists, and spoken corrections."
    };
    let options = vec![
        SelectOption::new("default", "Built-in"),
        SelectOption::new("custom", "Custom"),
    ];
    let now = if own { "custom" } else { "default" };
    let name = ("voice-instructions-kind", "Cleanup instructions");
    let select = app_select(main, name, options, Some(now), |app, id, _| {
        app.choose_instructions(id == "custom");
    });
    let select = select.build(&look.kit, layer);
    let typed = own.then(|| {
        TextArea::new(main.typed_instructions())
            .label("Custom cleanup instructions")
            .width(None)
            .rows(6)
            .on_edit(|app: &mut App| app.field(|main| Some(main.instructions_field())))
            .on_change(|app: &mut App, _: &mut Tx| app.keep_instructions())
            .build(&look.kit)
            .prose()
            .key("voice-instructions")
    });
    col()
        .key("voice-instructions-row")
        .child(setting(look, "Instructions", about, None, vec![select]))
        .children(typed.map(|typed| col().px(16.0).py(8.0).child(typed)))
}

fn cue(look: &Look, main: &Main) -> El {
    let entry = field(main.typed_cue(), "Correction cue", "sorry")
        .on_edit(|app: &mut App| app.field(|main| Some(main.cue_field())))
        .on_change(|app: &mut App, _: &mut Tx| app.keep_cue())
        .build(&look.kit)
        .key("voice-cue");
    setting(
        look,
        "Correction cue",
        "The phrase you say to fix a mistake, like “scratch that”.",
        None,
        vec![col().w(180.0).child(entry)],
    )
}

/// What the dictation shortcut does (`voiceShortcutMode`).
const MODES: [(Shortcut, &str, &str, &str); 3] = [
    (
        Shortcut::Auto,
        "auto",
        "Auto",
        "Tap to toggle, hold to talk",
    ),
    (Shortcut::Hold, "hold", "Hold", "Record while held"),
    (
        Shortcut::Toggle,
        "toggle",
        "Toggle",
        "Tap to start, tap to stop",
    ),
];

pub(crate) fn shortcut(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let now = main.voice_device().shortcut;
    let (_, id, _, hint) = { MODES.into_iter() }
        .find(|(mode, ..)| *mode == now)
        .unwrap_or(MODES[0]);
    let options = MODES.map(|(_, id, name, hint)| SelectOption::new(id, name).detail(hint));
    let name = ("voice-shortcut", "Dictation shortcut mode");
    let select = app_select(main, name, options.to_vec(), Some(id), |app, id, _| {
        if let Some((mode, ..)) = MODES.into_iter().find(|(_, one, ..)| *one == id) {
            app.choose_voice_device(|device| device.shortcut = mode);
        }
    });
    let select = select.build(&look.kit, layer);
    let about = format!("{hint}.");
    let row = setting(look, "Dictation shortcut", &about, None, vec![select]);
    around(look, main, "dictation-shortcut-mode", row)
}
