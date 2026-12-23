//! "Your dictionary" and how speech is taken on Settings → Voice.

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, TextArea, TextInput};
use talia_native_client::dictation::vocabulary::{ALIASES, Word, added};
use talia_native_client::dictation::{Provider, Shortcut, Way};

use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::settings_page::{card, setting, switch};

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

fn word(look: &Look, main: &Main, one: &Word) -> El {
    let term = one.term.clone();
    let alias = main.typed_alias().filter(|alias| alias.0 == one.term);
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
                button(look, "Alias", false, |_| {})
                    .on_press(move |app: &mut App, tx: &mut Tx| {
                        if let Some(main) = app.main_mut() {
                            main.alias_word((!open).then(|| opened.clone()));
                            if !open {
                                tx.focus("voice-alias", false);
                            }
                        }
                    })
                    .key(format!("alias:{term}"))
                    .label(format!("Add alias for {term}"))
            }))
            .child(
                button(look, "Remove", false, move |app| app.remove_word(&removed))
                    .key(format!("remove-word:{term}"))
                    .label(format!("Remove {term}")),
            )
    };
    let heard = (!one.aliases.is_empty()).then(|| {
        text(format!("Also heard as: {}", one.aliases.join(", ")))
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    let typing = alias.map(|(_, edit)| {
        field(edit, &format!("Alias of {term}"), "How it is heard")
            .on_edit(|app: &mut App| match &mut app.screen {
                Screen::Main(main) => match main.alias_field() {
                    Some(field) => field,
                    None => &mut app.nowhere,
                },
                Screen::Pairing(_) => &mut app.nowhere,
            })
            .on_submit(|app: &mut App, _: &mut Tx| app.add_alias())
            .build(&look.kit)
            .key("voice-alias")
            .autofocus()
    });
    col()
        .key(format!("word:{term}"))
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .child(top)
        .children(heard)
        .children(typing)
}

fn dictionary(look: &Look, main: &Main) -> El {
    let words = &main.voice_device().words;
    let typed = main.typed_word();
    let off = added(words, &typed.text).is_none();
    let entry = field(
        typed,
        "Add words to your dictionary",
        "Add words, separated by commas",
    )
    .on_edit(|app: &mut App| match &mut app.screen {
        Screen::Main(main) => main.word_field(),
        Screen::Pairing(_) => &mut app.nowhere,
    })
    .on_submit(|app: &mut App, _: &mut Tx| app.add_words())
    .build(&look.kit)
    .key("voice-word");
    let add = col()
        .px(16.0)
        .py(14.0)
        .gap(8.0)
        .child(text("Your dictionary").font(TITLE).color(look.text))
        .child(
            text("Names and terms to spell your way, saved on this device.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(entry))
                .child(button(look, "Add", off, App::add_words).key("voice-word-add")),
        );
    let mut rows = vec![add];
    rows.extend(words.iter().map(|one| word(look, main, one)));
    card(look, rows).key("voice-words")
}

fn toggle(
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
        rows.push(setting(
            look,
            "Silence filtering",
            "OpenAI handles silence itself.",
            None,
            Vec::new(),
        ));
    } else {
        rows.push(toggle(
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
        ));
    }
    rows.push(toggle(
        look,
        "voice-fillers",
        "Remove filler words",
        "Drop “um” and “uh” from transcripts.",
        device.remove_fillers,
        |app| app.choose_voice_device(|device| device.remove_fillers = !device.remove_fillers),
    ));
    Some(card(look, rows).key("voice-recognition"))
}

/// "Clean up transcripts": the person's word for it.
fn cleanup(look: &Look, main: &Main) -> El {
    let row = toggle(
        look,
        "voice-cleanup",
        "Clean up transcripts",
        "Off by default. Sends the transcript and nearby draft text, never audio, to the cleanup \
         model.",
        main.voice_device().cleanup,
        |app| app.choose_voice_device(|device| device.cleanup = !device.cleanup),
    );
    let mut rows = vec![row];
    if main.voice_device().cleanup {
        rows.push(instructions(look, main));
        rows.push(cue(look, main));
    }
    card(look, rows).key("voice-cleanup-card")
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
            .on_change(|app: &mut App, _: &mut Tx| app.keep_cleanup_text())
            .build(&look.kit)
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
        .on_change(|app: &mut App, _: &mut Tx| app.keep_cleanup_text())
        .build(&look.kit)
        .key("voice-cue");
    setting(
        look,
        "Correction cue",
        "A word you say to mark a correction.",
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
    card(look, vec![row]).key("voice-shortcut")
}

pub fn section(look: &Look, main: &Main) -> Option<El> {
    main.has_microphone().then(|| {
        col()
            .key("voice-taking")
            .gap(12.0)
            .child(shortcut(look, main))
            .child(dictionary(look, main))
            .children(recognition(look, main))
            .child(cleanup(look, main))
    })
}
