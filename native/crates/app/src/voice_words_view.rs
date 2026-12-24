//! The dictionaries and how speech is taken on Settings → Voice.

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, TextArea, TextInput};
use talia_native_client::catalog::{self, Catalog};
use talia_native_client::dictation::vocabulary::{ALIASES, Word, added};
use talia_native_client::dictation::{Provider, Shortcut, VoiceDevice, Way};
use talia_native_client::settings::{self, Config};
use talia_native_client::wire::ModelSelection;

use crate::app::dictation::{Book, SHARED_WORDS};
use crate::app::settings::Choice;
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::preferences_view::around;
use crate::preferences_view::{source, way_back};
use crate::prose::Prose as _;
use crate::settings_page::{card, setting, switch};
use crate::trackers_writing_view::{Own, able, model_row, seed};

fn button(look: &Look, label: &str, off: bool, press: impl Fn(&mut App) + 'static) -> El {
    Button::new(label.to_owned())
        .variant(ButtonVariant::Ghost)
        .disabled(off)
        .build(&look.kit)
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
            .on_edit(move |app: &mut App| match &mut app.screen {
                Screen::Main(main) => match main.alias_field(book) {
                    Some(field) => field,
                    None => &mut app.nowhere,
                },
                Screen::Pairing(_) => &mut app.nowhere,
            })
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

/// A dictionary as a card: what it is, the field of new words, and a row for each word.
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
        .on_edit(move |app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.word_field(book),
            Screen::Pairing(_) => &mut app.nowhere,
        })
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
    card(look, rows).key(format!("voice-{mine}words"))
}

fn own(look: &Look, main: &Main) -> El {
    let locked = main
        .settings_scope()
        .map(|_| "Saved on this device. Select All projects to change it.");
    let about = "Names and terms to spell your way, saved on this device.".to_owned();
    let heading = ("Your dictionary", about);
    dictionary(look, main, Book::Device, heading, Vec::new(), locked)
}

/// The words everyone dictates with on this server, or in the project whose settings these are.
/// Not drawn while they are not read.
fn shared(look: &Look, main: &Main) -> Option<El> {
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
fn recognition(look: &Look, main: &Main) -> Option<El> {
    let way = main.voice_way()?;
    let device = main.voice_device();
    let spoken = main.voice_offer().and_then(|offer| offer.spoken.as_ref());
    let openai = way == Way::Cloud(Provider::Openai);
    let mut rows = Vec::new();
    if way == Way::Server && spoken.is_some_and(|spoken| spoken.translates) {
        rows.push(toggle(
            look,
            "voice-translate",
            "Translate to English",
            "Speak any language and get English text.",
            device.translate,
            |app| app.choose_voice_device(|device| device.translate = !device.translate),
        ));
    }
    if openai {
        let said = "OpenAI handles silence itself.";
        let row = setting(look, "Silence filtering", said, None, Vec::new());
        rows.push(around(look, main, "speech-silence-filtering", row));
    } else {
        let row = toggle(
            look,
            "voice-silence",
            "Silence filtering",
            "Skip silence and background noise before transcribing.",
            device.silence_filtering,
            |app| {
                app.choose_voice_device(|device| {
                    device.silence_filtering = !device.silence_filtering;
                });
            },
        );
        rows.push(around(look, main, "speech-silence-filtering", row));
    }
    let fillers = toggle(
        look,
        "voice-fillers",
        "Remove filler words",
        "Drop “um” and “uh” from transcripts.",
        device.remove_fillers,
        |app| app.choose_voice_device(|device| device.remove_fillers = !device.remove_fillers),
    );
    rows.push(around(look, main, "remove-filler-words", fillers));
    Some(card(look, rows).key("voice-recognition"))
}

/// "Clean up transcripts": the person's word for it.
fn cleanup(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let row = toggle(
        look,
        "voice-cleanup",
        "Clean up transcripts",
        "Off by default. Sends the transcript and nearby draft text, never audio, to the cleanup \
         model.",
        main.voice_device().cleanup,
        |app| app.choose_voice_device(VoiceDevice::switch_cleanup),
    );
    let mut rows = vec![around(look, main, "speech-post-processing", row)];
    if main.voice_device().cleanup {
        rows.push(instructions(look, main));
        rows.extend(
            model(look, main, layer)
                .map(|row| around(look, main, "speech-post-processing-model", row)),
        );
        rows.push(around(
            look,
            main,
            "speech-correction-word",
            cue(look, main),
        ));
    }
    card(look, rows).key("voice-cleanup-card")
}

/// The server's model for cleanup, when it is not the one that writes other text.
fn model(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    const KEY: &str = "speechPostProcessingModelSelection";
    if !main.server_config().loaded() {
        return None;
    }
    let config = main.scoped_config();
    let catalog = able(&config, false);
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
        model: (Choice::CleanupModel, "cleanup-model", "Cleanup model"),
        effort: (Choice::CleanupEffort, "cleanup-effort"),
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
fn instructions(look: &Look, main: &Main) -> El {
    let own = main.voice_device().own_instructions;
    let choice = |mine: bool, key: &'static str, name: &str| {
        Button::new(name.to_owned())
            .variant(if mine == own {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .build(&look.kit)
            .key(key)
            .checked(mine == own)
            .on_press(move |app: &mut App| app.choose_instructions(mine))
    };
    let about = if own {
        "Your own instructions for cleanup."
    } else {
        "Fix punctuation, numbers, lists, and spoken corrections."
    };
    let buttons = vec![
        choice(false, "voice-instructions-default", "Built-in"),
        choice(true, "voice-instructions-custom", "Custom"),
    ];
    let typed = own.then(|| {
        TextArea::new(main.typed_instructions())
            .label("Cleanup instructions")
            .width(None)
            .rows(6)
            .on_edit(|app: &mut App| match &mut app.screen {
                Screen::Main(main) => main.instructions_field(),
                Screen::Pairing(_) => &mut app.nowhere,
            })
            .on_change(|app: &mut App, _: &mut Tx| app.keep_instructions())
            .build(&look.kit)
            .prose()
            .key("voice-instructions")
    });
    col()
        .key("voice-instructions-row")
        .child(setting(look, "Instructions", about, None, buttons))
        .children(typed.map(|typed| col().px(16.0).py(8.0).child(typed)))
}

fn cue(look: &Look, main: &Main) -> El {
    let entry = field(main.typed_cue(), "Correction cue", "sorry")
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => main.cue_field(),
            Screen::Pairing(_) => &mut app.nowhere,
        })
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
fn shortcut(look: &Look, main: &Main) -> El {
    let now = main.voice_device().shortcut;
    let (about, modes) = (
        match now {
            Shortcut::Auto => "Hold to talk, or tap to start and tap again to stop.",
            Shortcut::Hold => "Records while you hold it.",
            Shortcut::Toggle => "Press to start and again to stop.",
        },
        [
            (Shortcut::Auto, "voice-shortcut-auto", "Auto"),
            (Shortcut::Hold, "voice-shortcut-hold", "Hold"),
            (Shortcut::Toggle, "voice-shortcut-toggle", "Toggle"),
        ],
    );
    let buttons = modes.map(|(mode, key, name)| {
        Button::new(name.to_owned())
            .variant(if mode == now {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Ghost
            })
            .build(&look.kit)
            .key(key)
            .checked(mode == now)
            .on_press(move |app: &mut App| {
                app.choose_voice_device(|device| device.shortcut = mode);
            })
    });
    let row = setting(look, "Dictation shortcut", about, None, buttons.to_vec());
    let part = card(look, vec![row]).key("voice-shortcut");
    around(look, main, "dictation-shortcut-mode", part)
}

pub fn section(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    main.has_microphone().then(|| {
        col()
            .key("voice-taking")
            .gap(12.0)
            .child(shortcut(look, main))
            .child(around(look, main, "speech-dictionary", own(look, main)))
            .children(
                shared(look, main)
                    .map(|part| around(look, main, "speech-project-dictionary", part)),
            )
            .children(recognition(look, main))
            .child(cleanup(look, main, layer))
    })
}
