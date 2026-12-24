//! Reading aloud, as it is shown: the button under an answer, the bar above the message field while
//! an answer of the thread is read, and its part of Settings → Voice.

use std::ops::Range;

use rune::{El, Icon, Tx, col, el, icon, row, text};
use rune_kit::markdown::{Case, Highlight, Markdown};
use rune_kit::{Button, ButtonVariant, Dialog};
use talia_native_client::read_aloud::{Mark, Provider, SPEEDS, Settings};

use crate::app::read_aloud::{BARS, Status, WORD};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY_MEDIUM, TITLE};
use crate::settings_page::{card, heading, setting, switch};

/// Under an answer: reads it, stops it, or goes on with it. `state` is how far a reading of this
/// answer is.
pub fn button(look: &Look, id: &str, words: &str, state: Option<Status>) -> El {
    let label = match state {
        None => "Read aloud",
        Some(Status::Preparing | Status::Playing) => "Stop reading",
        Some(Status::Paused) => "Resume reading",
    };
    let ink = if state.is_some() {
        look.text
    } else {
        look.muted
    };
    let (id, words) = (id.to_owned(), words.to_owned());
    el().key("read-answer")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .checked(state.is_some())
        .hover_fill(look.hover)
        .child(icon(&icons::VOLUME, 12.0).color(ink))
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.press_read_aloud(&id, &words);
            }
        })
}

/// A part of the answer that is being read, with what is being said marked as the web app's
/// highlights mark it: the sentence lightly, the word more. `seen` counts the sentence's places
/// from the answer's first part on.
pub fn marked(
    look: &Look,
    markdown: Markdown,
    source: &str,
    mark: &Mark,
    seen: &mut usize,
) -> Markdown {
    let find = |words: &str| rune_kit::markdown::find(source, words, Case::Insensitive);
    let mut found = find(&mark.stretch);
    let before = *seen;
    *seen += found.len();
    if mark.nth < before || mark.nth >= *seen {
        return markdown;
    }
    let stretch = found.swap_remove(mark.nth - before);
    let within = |word: &Vec<Range<usize>>| {
        word.iter().all(|one| {
            let holds = |all: &Range<usize>| all.start <= one.start && one.end <= all.end;
            stretch.iter().any(holds)
        })
    };
    let word = find(&mark.word)
        .into_iter()
        .filter(within)
        .nth(mark.word_nth)
        .unwrap_or_default();
    // The sentence's tint stops where the word's starts: two do not lie on each other.
    let mut around = Vec::new();
    for range in &stretch {
        let mut from = range.start;
        for one in word
            .iter()
            .filter(|one| range.start <= one.start && one.end <= range.end)
        {
            if one.start > from {
                around.push(from..one.start);
            }
            from = one.end;
        }
        if from < range.end {
            around.push(from..range.end);
        }
    }
    let (light, strong) = if look.kit.dark {
        (0.22, 0.55)
    } else {
        (0.09, 0.32)
    };
    let mut highlights = vec![(around, Highlight::new().bg(look.link.alpha(light)))];
    if !word.is_empty() {
        let word_tint = Highlight::new().bg(look.link.alpha(strong));
        highlights.push((word, word_tint.key(WORD)));
    } else if let Some((_, sentence)) = highlights.first_mut() {
        // A word the answer does not show: the sentence is what is followed.
        *sentence = sentence.clone().key(WORD);
    }
    markdown.highlights(highlights)
}

/// Back to the word being read, once the user has scrolled away from it.
fn jump(look: &Look, above: bool) -> El {
    let sign = if above {
        &icons::SEND
    } else {
        &icons::ARROW_DOWN
    };
    small_button(look, "read-jump", "Jump to current", sign).on_press(
        |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.jump_to_reading(tx);
            }
        },
    )
}

fn small_button(look: &Look, key: &str, label: &str, sign: &'static Icon) -> El {
    el().key(key)
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .hover_fill(look.hover)
        .child(icon(sign, 12.0).color(look.text))
}

/// The speeds, side by side.
fn speeds(look: &Look, current: f32) -> El {
    row()
        .key("speeds")
        .role("radiogroup")
        .label("Read-aloud speed")
        .gap(2.0)
        .children(SPEEDS.into_iter().map(|speed| {
            let on = (speed - current).abs() < 0.01;
            let name = format!("{speed}×");
            let choice = el()
                .key(format!("speed-{speed}"))
                .h(22.0)
                .px(6.0)
                .radius(6.0)
                .center()
                .role("radio")
                .focusable(true)
                .label(name.clone())
                .checked(on)
                .hover_fill(look.hover)
                .child(
                    text(name)
                        .font(TINY_MEDIUM)
                        .color(if on { look.text } else { look.muted }),
                )
                .on_press(move |app: &mut App, _: &mut Tx| app.set_reading_speed(speed));
            if on { choice.fill(look.hover) } else { choice }
        }))
}

/// How loud what is heard is and has just been, as the web app's `VoiceWaveform`: a bar a level,
/// the newest at the right, none lower than a fifth.
fn waveform(look: &Look, levels: &[f32], paused: bool) -> El {
    let quiet = BARS.saturating_sub(levels.len());
    let levels = std::iter::repeat_n(&0.0, quiet).chain(levels);
    row()
        .key("read-wave")
        .size(48.0, 16.0)
        .gap(2.0)
        .items_center()
        .justify_end()
        .children(levels.enumerate().map(|(bar, level)| {
            let level = if paused { 0.0 } else { *level };
            el().key(format!("wave-{bar}"))
                .size(2.0, 16.0 * level.clamp(0.2, 1.0))
                .radius(1.0)
                .fill(look.text.alpha(0.3 + level * 0.55))
        }))
}

fn frame(look: &Look) -> El {
    row()
        .mb(6.0)
        .px(8.0)
        .h(36.0)
        .gap(6.0)
        .items_center()
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
}

/// Above the message field of the thread whose answer is read.
pub fn bar(look: &Look, main: &Main) -> Option<El> {
    let status = main.reading()?;
    let paused = status == Status::Paused;
    let (label, sign) = if paused {
        ("Resume reading", &icons::PLAY)
    } else {
        ("Pause reading", &icons::PAUSE)
    };
    let words = match status {
        Status::Preparing => "Preparing to read",
        Status::Paused => "Paused",
        Status::Playing => "Reading aloud",
    };
    let toggle =
        small_button(look, "read-pause", label, sign).on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                if paused {
                    main.resume_reading();
                } else {
                    main.pause_reading();
                }
            }
        });
    let stop = small_button(look, "read-stop", "Stop reading", &icons::STOP).on_press(
        |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.stop_reading();
            }
        },
    );
    let bar = frame(look)
        .key("read-bar")
        .role("toolbar")
        .label("Read aloud")
        .child(toggle)
        .child(
            text(words)
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .truncate(),
        )
        .child(waveform(look, &main.reading_levels(), paused))
        .children(main.reading_left().map(|above| jump(look, above)))
        .child(speeds(look, main.read_aloud_settings().speed))
        .child(stop);
    Some(bar)
}

fn choice(look: &Look, key: String, name: &str, on: bool) -> El {
    let dot = el()
        .size(14.0, 14.0)
        .radius(7.0)
        .border(1.0, if on { look.text } else { look.line })
        .center()
        .children(on.then(|| el().size(7.0, 7.0).radius(3.5).fill(look.text)));
    row()
        .key(key)
        .role("radio")
        .focusable(true)
        .label(name.to_owned())
        .checked(on)
        .px(16.0)
        .h(36.0)
        .gap(10.0)
        .items_center()
        .hover_fill(look.hover)
        .child(dot)
        .child(text(name.to_owned()).font(SMALL_MEDIUM).color(look.text))
}

fn note(look: &Look, words: &str) -> El {
    text(words.to_owned()).font(SMALL).color(look.muted).wrap()
}

fn named(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .font(TITLE)
        .color(look.text)
        .key(format!("reader-{words}"))
}

/// What is sent away, said before anything is.
fn consent(look: &Look, main: &Main, provider: Provider, layers: &mut Vec<El>) {
    let name = provider.label();
    let what = format!(
        "Replies you play are sent to {name} through {}, which bills its API key. The key is \
         shared with dictation.",
        main.environment
    );
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Outline)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.confirm_reader(None);
            }
        });
    let yes = Button::new(format!("Use {name}"))
        .variant(ButtonVariant::Contrast)
        .on_press(move |app: &mut App| app.choose_reader(provider));
    let footer = row()
        .gap(8.0)
        .justify_end()
        .child(cancel.build(&look.kit).key("reader-cancel"))
        .child(yes.build(&look.kit).key("reader-use"));
    Dialog::new("reader-consent", format!("Read replies aloud with {name}?"))
        .description(what)
        .open(true)
        .width(440.0)
        .fit()
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.confirm_reader(None);
            }
        })
        .footer(footer)
        .build(&look.kit, layers);
}

/// Read aloud's part of the Voice page.
pub fn settings(look: &Look, main: &Main, layers: &mut Vec<El>) -> El {
    if let Some(provider) = main.reader_confirming() {
        consent(look, main, provider, layers);
    }
    let current: Settings = main.read_aloud_settings().clone();
    let providers = Provider::ALL.into_iter().map(|provider| {
        let key = format!("reader-{}", provider.id());
        let on = current.provider == provider;
        choice(look, key, provider.label(), on).on_press(move |app: &mut App, _: &mut Tx| {
            if !on && provider.served() {
                if let Some(main) = app.main_mut() {
                    main.confirm_reader(Some(provider));
                }
            } else {
                app.choose_reader(provider);
            }
        })
    });
    let mut parts = vec![
        heading(look, "Read aloud").key("reader-heading"),
        card(look, providers.collect()).key("readers"),
    ];
    if current.provider == Provider::Off {
        return col().key("read-aloud").gap(10.0).children(parts);
    }
    let mut voices = Vec::new();
    if current.provider.served() {
        match main.read_aloud_catalog() {
            None => parts.push(note(look, "Asking the server…").key("reader-asking")),
            Some(Err(why)) => parts.push(note(look, why).key("reader-unavailable")),
            Some(Ok(catalog)) if catalog.error.is_some() => {
                let why = catalog.error.as_deref().unwrap_or_default();
                parts.push(note(look, why).key("reader-unavailable"));
            }
            Some(Ok(catalog)) => {
                if let Some(model) = catalog.model(&current) {
                    if catalog.models.len() > 1 {
                        let models = catalog.models.iter().map(|one| {
                            let id = one.id.clone();
                            let name = if one.name.is_empty() {
                                &one.id
                            } else {
                                &one.name
                            };
                            let key = format!("model-{id}");
                            choice(look, key, name, one.id == model.id).on_press(
                                move |app: &mut App, _: &mut Tx| app.choose_read_model(&id),
                            )
                        });
                        parts.push(named(look, "Model"));
                        parts.push(card(look, models.collect()).key("models"));
                    }
                    voices = model
                        .voices
                        .iter()
                        .map(|voice| (voice.clone(), model.voice_name(voice).to_owned()))
                        .collect();
                }
            }
        }
    } else {
        voices = main.system_voices();
    }
    if !voices.is_empty() {
        let default = [(String::new(), "Default".to_owned())];
        let rows = default.into_iter().chain(voices).map(|(voice, name)| {
            let on = current.voice == voice;
            choice(look, format!("voice-{voice}"), &name, on)
                .on_press(move |app: &mut App, _: &mut Tx| app.choose_read_voice(&voice))
        });
        parts.push(named(look, "Voice"));
        parts.push(card(look, rows.collect()).key("voices"));
    }
    let skip = current.skip_code_blocks;
    let code = switch(look, !skip)
        .key("read-code")
        .label("Read code blocks")
        .on_press(move |app: &mut App, _: &mut Tx| app.set_read_code(skip));
    let rows = vec![
        setting(
            look,
            "Speed",
            "How fast an answer is read.",
            None,
            vec![speeds(look, current.speed)],
        ),
        setting(
            look,
            "Read code blocks",
            "Code is skipped unless this is on.",
            None,
            vec![code],
        ),
    ];
    let (label, sign) = if main.previewing() {
        ("Stop preview", &icons::STOP)
    } else {
        ("Play preview", &icons::PLAY)
    };
    let preview = Button::new(label)
        .variant(ButtonVariant::Outline)
        .leading(icon(sign, 12.0).color(look.text))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.press_preview();
            }
        });
    let mut rows = rows;
    rows.push(setting(
        look,
        "Preview",
        main.preview_error()
            .unwrap_or("Play a short sample using the selected speech provider."),
        None,
        vec![preview.build(&look.kit).key("reader-preview")],
    ));
    parts.push(card(look, rows).key("reader-rows"));
    col().key("read-aloud").gap(10.0).children(parts)
}
