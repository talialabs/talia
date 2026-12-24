//! Dictation as it is seen: the microphone beside the message field, the words as they come, and
//! the settings page where the user says where their sound may go.

use rune::{
    Color, Cycle, El, InlineBox, Key, KeyEvent, PointerPress, ScrollSpec, Span, Tx, col, el, icon,
    row, text,
};
use rune_kit::{Button, ButtonVariant, Dialog, TextAreaMetrics};
use talia_native_client::dictation::{Chosen, Way};

use crate::app::dictation::{Dictating, LINE, Phase};
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::floats::Floats as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::palette_view::keys_of;
use crate::settings_page::heading;
use crate::speech_models_view;
use crate::{
    composer, icons, keys, quotes_view, raw_audio_view, voice_device_view, voice_keys_view,
    voice_words_view,
};

/// The microphone's button; none when this app cannot record or has nowhere to send the sound.
pub fn button(look: &Look, main: &Main, usable: bool) -> Option<El> {
    let shown = main.dictating();
    // "Raw audio" records a file, with no place for the sound to be written down.
    let audio = main.attaches_audio();
    if shown.is_none() && main.voice_way().is_none() && !audio {
        main.thread_id()?;
        if main.voice_needs_model() {
            return Some(set_up(look));
        }
        return main.voice_unavailable().map(|why| unavailable(look, why));
    }
    main.thread_id()?;
    let phase = shown.as_ref().map(|shown| shown.phase);
    // Another thread's cleanup can be skipped from here: it may take long, and it blocks.
    let cleaning = shown.as_ref().is_some_and(|shown| shown.cleaning) || main.cleaning_elsewhere();
    let start = if audio {
        "Record audio"
    } else {
        "Start voice input"
    };
    let (name, said, on) = match phase {
        _ if main.cleaning_elsewhere() => ("Skip cleanup", "Cleaning up another recording…", true),
        Some(Phase::Transcribing) if cleaning => ("Skip cleanup", "Cleaning up…", true),
        Some(Phase::Preparing) => ("Cancel voice input", "Waiting for microphone access", true),
        Some(Phase::Recording) => ("Stop voice input", "Recording", true),
        Some(Phase::Transcribing) => ("Transcribing…", "Transcribing…", false),
        Some(Phase::Failed { message, again }) => {
            let name = if *again && !audio {
                "Retry transcription"
            } else {
                "Record again"
            };
            (name, message.as_str(), usable)
        }
        Some(Phase::Silent { .. }) => (start, "No speech heard", usable),
        None if main.dictating_elsewhere() => {
            (start, "Another voice recording is already active.", false)
        }
        None => (start, "", usable),
    };
    let sign = sign(look, shown.as_ref());
    let button = el()
        .key("dictate")
        .role("button")
        .focusable(true)
        .label(name)
        .aria_disabled(!on)
        // The same in every state: what is beside it, Send, must not come under the pointer.
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .hover_fill(look.hover)
        .child(sign);
    // The shortcut is named where a press of it would do what the button does.
    let keys = keys_of(main, "composer.dictation");
    let button = match (phase, keys) {
        (None, Some(keys)) if on && said.is_empty() => button.help(format!("{name} ({keys})")),
        (Some(Phase::Recording), keys) => {
            let keys = keys.map(|keys| format!(" ({keys})")).unwrap_or_default();
            button.help(format!("{name}{keys}\nEsc discards the recording"))
        }
        _ if said.is_empty() => button.help(name),
        _ => button.help(said.to_owned()),
    };
    let button = if on {
        button.on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                if cleaning {
                    main.skip_cleanup();
                } else {
                    main.press_dictation();
                }
                composer::focus(main, tx);
            }
        })
    } else {
        button
    };
    // The button's name says what a click does; this says what is happening.
    let around = row().key("dictation").child(button).child(status(said));
    // A right click reaches Cancel without a second button. It is heard round the button, which
    // while it takes no press would take no right click either.
    Some(around.on_secondary_press(voice_menu(false)))
}

pub(crate) fn sign(look: &Look, shown: Option<&Dictating<'_>>) -> El {
    match shown.map(|shown| shown.phase) {
        Some(Phase::Recording) => icon(&icons::STOP, 16.0).color(look.failed),
        Some(Phase::Preparing | Phase::Transcribing) => look.spinner(14.0, look.muted),
        Some(Phase::Failed { .. }) => icon(&icons::ERROR, 16.0).color(look.failed),
        Some(Phase::Silent { .. }) => icon(&icons::ERROR, 16.0).color(look.muted),
        None => icon(&icons::MIC, 16.0).color(look.muted),
    }
}

/// The right press of the microphone, which finishes or gives up without a second button.
fn voice_menu(comment: bool) -> impl Fn(&mut App, PointerPress, &mut Tx) + 'static {
    move |app: &mut App, at, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_voice_menu(comment, at);
        }
    }
}

/// The button while nothing can be recorded from here: dimmed, and says why.
fn unavailable(look: &Look, why: String) -> El {
    let button = el()
        .key("dictate")
        .role("button")
        .focusable(true)
        .label(why.clone())
        .help(why)
        .aria_disabled(true)
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .child(icon(&icons::MIC, 16.0).color(look.faint));
    row().key("dictation").child(button)
}

/// The recording whose thread is off the screen, at the top of the window: its thread's name leads
/// back, its button does what the microphone in the thread does, the cross drops it.
pub fn away(look: &Look, main: &Main) -> Option<El> {
    let (title, shown) = main.dictating_away()?;
    let (name, on) = match shown.phase {
        Phase::Preparing => ("Cancel voice input", true),
        Phase::Recording => ("Stop voice input", true),
        Phase::Transcribing if shown.cleaning => ("Skip cleanup", true),
        Phase::Transcribing => ("Transcribing…", false),
        Phase::Failed { again: true, .. } => ("Retry transcription", true),
        Phase::Failed { .. } => ("Dismiss voice input error", true),
        Phase::Silent { .. } => ("No speech heard", false),
    };
    let said = match shown.phase {
        Phase::Failed { message, .. } => message.clone(),
        _ => name.to_owned(),
    };
    let square = |key: &'static str, label: &'static str| {
        el().key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .help(label)
            .size(28.0, 28.0)
            .radius(14.0)
            .center()
    };
    let open = el()
        .key("dictation-away-open")
        .role("button")
        .focusable(true)
        .label(title.clone())
        .h(28.0)
        .max_w(240.0)
        .px(10.0)
        .radius(14.0)
        .center()
        .hover_fill(look.hover)
        .child(text(title).font(SMALL_MEDIUM).color(look.text).truncate())
        .on_press(|app: &mut App, _: &mut Tx| {
            // A welcome opened from the settings gives way to the thread.
            app.leave_welcome();
            if let Some(main) = app.main_mut() {
                main.open_dictated_thread();
            }
        });
    let mic = square("dictation-away", name)
        .help(said.clone())
        .aria_disabled(!on)
        .child(sign(look, Some(&shown)));
    let mic = if on {
        mic.hover_fill(look.hover)
            .on_press(|app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.press_dictation_away();
                }
            })
    } else {
        mic
    };
    let drop = square("dictation-away-cancel", "Cancel voice input")
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 14.0).color(look.muted))
        .on_press(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.cancel_dictation();
            }
        });
    let pill = row()
        .key("pill")
        .px(2.0)
        .py(2.0)
        .gap(2.0)
        .items_center()
        .radius(16.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        // Its edge, and the microphone when it takes no press: a press there ends here.
        .surface("group")
        .child(open)
        .child(mic)
        .child(drop);
    Some(
        row()
            .key("dictation-away-bar")
            .pin(Some(0.0), Some(8.0), Some(0.0), None)
            .justify_center()
            .raise()
            .modal_exempt(true)
            .child(pill)
            .child(status(&said).key("dictation-away-status")),
    )
}

/// The microphone in the popover of a comment on a quote, and what is happening beside it.
pub fn comment_button(look: &Look, main: &Main) -> Option<El> {
    let shown = main.dictating_comment();
    if shown.is_none() && main.voice_way().is_none() {
        return None;
    }
    let phase = shown.as_ref().map(|shown| shown.phase);
    let cleaning = shown.as_ref().is_some_and(|shown| shown.cleaning);
    let (name, said) = match phase {
        Some(Phase::Preparing) => ("Cancel voice input", "Waiting for microphone access"),
        Some(Phase::Recording) => ("Stop voice input", "Recording"),
        Some(Phase::Transcribing) if cleaning => ("Skip cleanup", "Cleaning up…"),
        Some(Phase::Transcribing) => ("Transcribing…", "Transcribing…"),
        Some(Phase::Failed { message, again }) => {
            let name = if *again {
                "Retry transcription"
            } else {
                "Record again"
            };
            (name, message.as_str())
        }
        Some(Phase::Silent { .. }) => ("Start voice input", "No speech heard"),
        None => ("Start voice input", ""),
    };
    let button = el()
        .key("comment-dictate")
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .child(sign(look, shown.as_ref()))
        .on_secondary_press(voice_menu(true));
    let button = if matches!(phase, Some(Phase::Transcribing)) && !cleaning {
        button.aria_disabled(true)
    } else {
        button.on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.press_comment_dictation();
                tx.focus(quotes_view::COMMENT, false);
            }
        })
    };
    let words = (!said.is_empty()).then(|| {
        text(said.to_owned())
            .key("comment-dictation-status")
            .role("status")
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    Some(
        row()
            .key("comment-dictation")
            .grow(1.0)
            .items_center()
            .gap(6.0)
            .child(button)
            .children(words),
    )
}

/// The words so far, under the comment's field.
pub fn comment_preview(look: &Look, main: &Main) -> Option<El> {
    live(look, main.dictating_comment()?)
}

/// The button while the server has no model: it leads to where one is downloaded.
fn set_up(look: &Look) -> El {
    let button = el()
        .key("dictate")
        .role("button")
        .focusable(true)
        .label("Set up voice input")
        .help("Set up voice input")
        .size(32.0, 32.0)
        .radius(10.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(&icons::MIC, 16.0).color(look.muted))
        .on_press(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_settings(Page::Voice);
            }
        });
    row().key("dictation").child(button)
}

fn status(said: &str) -> El {
    el().key("dictation-status")
        .role("status")
        .label(said.to_owned())
        .size(0.0, 0.0)
}

/// The line of levels that floats over the composer while the microphone is open and, dimmed,
/// while the words are written down (`ComposerDictationLevelPill`).
pub fn level(look: &Look, main: &Main) -> Option<El> {
    let shown = main.dictating()?;
    if !matches!(shown.phase, Phase::Recording | Phase::Transcribing) {
        return None;
    }
    let shade = if *shown.phase == Phase::Recording {
        1.0
    } else {
        0.5
    };
    let silent = LINE - shown.line.len().min(LINE);
    let bars = (0..LINE).map(|bar| {
        let heard = bar.checked_sub(silent).map_or(0.0, |at| shown.line[at]);
        let level = (heard.max(0.0) * 2.5).min(1.0).powf(0.75);
        // 0 at either end, 1 in the middle: the bars shorten toward the capsule's ends.
        let middle = 1.0 - (2.0 * bar as f32 / (LINE - 1) as f32 - 1.0).abs();
        let height = 2.0 + 19.0 * level * (0.33 + 0.67 * middle.max(0.0).sqrt());
        el().w(2.0)
            .h(height)
            .radius(1.0)
            .fill(look.text.alpha((0.28 + 0.72 * level) * shade))
    });
    let pill = row()
        .key("dictation-level")
        .role("img")
        .label("Microphone level")
        .h(32.0)
        .px(5.0)
        .radius(10.0)
        .items_center()
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(
            row()
                .size(192.0, 22.0)
                .gap(94.0 / 48.0)
                .items_center()
                .children(bars),
        );
    // Over "Scroll to end" while that is shown.
    let up = if main.navigate.away && main.navigate.find.is_none() {
        52.0
    } else {
        8.0
    };
    // No height of its own: what is under it stays where it is.
    Some(
        row().key("dictation-level-bar").w_full().h(0.0).child(
            row()
                .pin(Some(0.0), None, Some(0.0), Some(up))
                .justify_center()
                .child(pill),
        ),
    )
}

/// What the empty field says instead of its placeholder while the words so far stand there.
pub fn hint(main: &Main) -> Option<&'static str> {
    main.live_words().map(|_| "")
}

/// The field's own caret, which is not seen while one stands behind the live words.
pub fn caret(look: &Look, main: &Main) -> Color {
    match main.live_words() {
        Some(_) => Color::TRANSPARENT,
        None => look.text,
    }
}

const CARET: Cycle = Cycle {
    period: 1.05,
    phase: 0.0,
    // Ease-in-out between 0.92 and 0.22.
    stops: &[
        (0.0, 0.92),
        (0.125, 0.83),
        (0.25, 0.57),
        (0.375, 0.31),
        (0.5, 0.22),
        (0.625, 0.31),
        (0.75, 0.57),
        (0.875, 0.83),
        (1.0, 0.92),
    ],
    still: 1.0,
    fps: 30.0,
};

/// The message field, and over it while it is empty the words so far. They are no part of it, take
/// no press and are not read out; the field is as high as they are.
pub fn in_field(look: &Look, main: &Main, field: El) -> Vec<El> {
    let Some(words) = main.live_words() else {
        return vec![field];
    };
    let TextAreaMetrics { style, padding } =
        (look.field.metrics.text_area).unwrap_or_else(|| TextAreaMetrics::kit(&look.field));
    let shades = main.live_words_now().into_iter();
    let spans = shades.map(|(range, strength)| {
        let color = look.text.alpha(look.text.a * strength);
        Span::new(range.start, range.end).color(color)
    });
    let high = style.size * 1.12;
    let slot = InlineBox::new(2.5, high)
        .baseline(high - style.size * 0.18)
        .keep_with_prev(true);
    let bar = el()
        .w(1.5)
        .h(high)
        .radius(1.0)
        .fill(look.text)
        .a11y_hidden()
        .cycle(CARET);
    let written = text(words.text().to_owned())
        .font(style)
        .color(look.text)
        .spans(spans.collect::<Vec<_>>())
        .w_full()
        .wrap_anywhere()
        .inline(words.text().len(), slot, row().justify_end().child(bar));
    let shown = col()
        .key("dictation-words")
        .a11y_hidden()
        .w_full()
        .padding(padding)
        .child(
            col()
                .key("dictation-words-seen")
                .w_full()
                .max_h(FIELD_ROWS * style.line_px())
                .scroll(ScrollSpec { stick_bottom: true })
                .child(written),
        );
    vec![field.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)), shown]
}

/// How many lines the message field grows to.
const FIELD_ROWS: f32 = 10.0;

/// The words so far, over a field that has text of its own.
pub fn preview(look: &Look, main: &Main) -> Option<El> {
    if main.live_words().is_some() {
        return None;
    }
    live(look, main.dictating()?).map(|words| words.mx(12.0).mt(10.0))
}

pub(crate) fn live(look: &Look, shown: Dictating<'_>) -> Option<El> {
    let Dictating { phase, partial, .. } = shown;
    if !matches!(phase, Phase::Recording | Phase::Transcribing) {
        return None;
    }
    let (committed, tentative) =
        partial.filter(|(one, other)| !one.is_empty() || !other.is_empty())?;
    let words = format!("{committed}{tentative}");
    let unsure = Span::new(committed.len(), words.len()).color(look.muted);
    Some(
        col()
            .key("dictation-preview")
            .role("group")
            .label("Live transcription")
            .px(12.0)
            .py(8.0)
            .max_h(128.0)
            .radius(10.0)
            .fill(look.code)
            .border(1.0, look.line)
            .scroll(ScrollSpec { stick_bottom: true })
            .child(
                text(words)
                    .spans(vec![unsure])
                    .font(SMALL.lh(20.0))
                    .color(look.text)
                    .wrap(),
            ),
    )
}

/// Escape drops the recording, wherever the keyboard is.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let enter =
        event.key == Key::Enter && tx.focused().is_none() && !(mods.cmd || mods.alt || mods.shift);
    if event.key != Key::Escape && !enter {
        return false;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    // Behind a page Escape is the page's.
    if main.settings_page().is_some() || main.page().is_some() {
        return false;
    }
    if enter {
        let records = |main: &Main| {
            let phase = main.dictating().map(|shown| shown.phase);
            matches!(phase, Some(Phase::Recording | Phase::Transcribing))
        };
        if !records(main) {
            return main.dictation_takes_return(tx);
        }
        // It ends the recording and sends its words.
        keys::uncovered(tx, move |app, tx| {
            if let Some(main) = app.main_mut().filter(|main| records(main)) {
                main.dictation_takes_return(tx);
            }
        });
        return true;
    }
    main.escape_dictation()
}

/// Escape drops a recording whose field is off the screen, once nothing on it has taken the key.
pub fn escape_away(app: &mut App, event: &KeyEvent) -> bool {
    let mods = event.mods;
    if event.key != Key::Escape || mods.cmd || mods.ctrl || mods.alt || mods.shift {
        return false;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    let away = main.escape_drops_dictation();
    if away {
        main.cancel_dictation();
    }
    away
}

/// The settings page "Voice".
pub fn page(look: &Look, main: &Main, layers: &mut Vec<El>) -> El {
    let environment = main.environment.as_str();
    let offer = main.voice_offer();
    let chosen = main.voice_choice();
    let ways = offer.map(|offer| offer.ways()).unwrap_or_default();
    let unset = chosen == Chosen::Nothing;
    let local = main.voice_is_local() && ways.contains(&Way::Server);
    // The chosen server has no engine of its own (`chosenUnsupported`).
    let cannot =
        chosen == Chosen::Way(Way::Server) && offer.is_some_and(|offer| offer.engine.is_none());
    let about = if cannot {
        format!("{environment} can’t transcribe audio locally. Choose another destination.")
    } else if unset && local {
        format!("Your first dictation uses {environment}, so audio stays on this computer.")
    } else {
        "Where your speech is turned into text.".to_owned()
    };
    // What a press would do now.
    let now = match chosen {
        Chosen::Nothing if !local => None,
        Chosen::Nothing => Some(Chosen::Way(Way::Server)),
        chosen => Some(chosen),
    };
    let mut options = vec![option(
        look,
        "off",
        "Off",
        now == Some(Chosen::Off),
        |app| {
            app.choose_voice(Chosen::Off);
        },
    )];
    for way in &ways {
        let on = now == Some(Chosen::Way(*way));
        options.push(match *way {
            Way::Server => option(look, "server", environment, on, |app| {
                app.choose_voice(Chosen::Way(Way::Server));
            }),
            Way::Cloud(provider) => {
                let words = format!("{} via {environment}", provider.label());
                let way = *way;
                option(look, provider.id(), &words, on, move |app| {
                    if let Some(main) = app.main_mut() {
                        main.confirm_voice(Some(way));
                    }
                })
            }
        });
    }
    let waiting = offer.is_none() && main.voice_problem().is_none();
    let note = |words: String| text(words).font(TINY).color(look.muted).wrap();
    if let Some(Way::Cloud(provider)) = main.voice_confirming() {
        consent(look, environment, provider, layers);
    }
    col()
        .key("voice-settings")
        .gap(10.0)
        .child(heading(look, "Transcription"))
        .child(
            col()
                .gap(3.0)
                .child(text("Transcribe with").font(TITLE).color(look.text))
                .child(note(about)),
        )
        .child(
            col()
                .role("radiogroup")
                .label("Transcribe with")
                .padding(4.0)
                .radius(12.0)
                .border(1.0, look.line)
                .children(options),
        )
        .children(waiting.then(|| note("Loading…".to_owned())))
        .children(speech_models_view::section(look, main, layers))
        .children(voice_device_view::section(look, main, layers))
        .children(voice_words_view::section(look, main, layers))
        .children(raw_audio_view::section(look, main))
        .children(main.voice_problem().map(|words| {
            text(words.to_owned())
                .role("alert")
                .font(TINY)
                .color(look.failed)
                .wrap()
        }))
        .children(voice_keys_view::section(look, main, layers))
}

fn option(look: &Look, key: &str, words: &str, on: bool, press: impl Fn(&mut App) + 'static) -> El {
    row()
        .key(format!("voice:{key}"))
        .role("radio")
        .focusable(true)
        .label(words.to_owned())
        .checked(on)
        .h(34.0)
        .px(10.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            text(words.to_owned())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .grow(1.0),
        )
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
        .on_press(move |app: &mut App, _: &mut Tx| press(app))
}

/// What leaves the machine, said before anything does.
fn consent(
    look: &Look,
    environment: &str,
    provider: talia_native_client::dictation::Provider,
    layers: &mut Vec<El>,
) {
    let name = provider.label();
    let way = Way::Cloud(provider);
    let what = voice_keys_view::disclosure(provider, environment);
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Outline)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.confirm_voice(None);
            }
        });
    let consent = Button::new(format!("Use {name}"))
        .variant(ButtonVariant::Contrast)
        .on_press(move |app: &mut App| {
            app.choose_voice(Chosen::Way(way));
        });
    let footer = row()
        .gap(8.0)
        .justify_end()
        .child(cancel.build(&look.kit).key("voice-cancel"))
        .child(consent.build(&look.kit).key("voice-use"));
    Dialog::new("voice-consent", format!("Use {name} for dictation?"))
        .description(what)
        .open(true)
        .width(440.0)
        .fit()
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.confirm_voice(None);
            }
        })
        .footer(footer)
        .build(&look.kit, layers);
}
