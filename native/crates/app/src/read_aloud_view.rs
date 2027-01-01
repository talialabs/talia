//! Reading aloud, as it is shown: the button under an answer, the bar above the message field while
//! an answer of the thread is read, and its part of Settings → Voice.

use std::ops::Range;
use std::sync::Arc;

use rune::{El, Icon, Tx, el, icon, row, text};
use rune_kit::markdown::{Case, Highlight, Markdown};
use rune_kit::{Dialog, SelectOption};
use talia_native_client::attached::bytes;
use talia_native_client::connection::State as Connection;
use talia_native_client::dictation::Provider as Keyed;
use talia_native_client::find::lists;
use talia_native_client::read_aloud::{Mark, Provider, SPEEDS};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::group::Group;
use talia_native_parts::menu::Row;
use talia_native_parts::searched::{Choice, Fits, Search, Searched};
use talia_native_parts::{select as parts_select, values};

use crate::app::read_aloud::{BARS, Status, WORD};
use crate::app::{App, Main};
use crate::floats::searched;
use crate::look::{Look, SMALL, TINY_MEDIUM};
use crate::pane_view::own_machine;
use crate::settings_page::{app_select, card, outlined, setting, setting_noted, switch};
use crate::voice_keys_view;
use crate::voice_page_view::key_button;
use crate::{icons, rows};

/// Under an answer: reads it, stops it, or goes on with it. `state` is how far a reading of this
/// answer is.
pub fn button(look: &Look, id: &str, words: &str, state: Option<Status>) -> El {
    let label = match state {
        None => "Read aloud",
        Some(Status::Preparing | Status::Playing) => "Stop reading",
        Some(Status::Paused) => "Resume reading",
    };
    let (id, words) = (id.to_owned(), words.to_owned());
    rows::small(label, &icons::VOLUME)
        .help(label)
        .on(state.is_some())
        .build(look.paint())
        .key("read-answer")
        .checked(state.is_some())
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
        .py(5.0)
        .min_h(36.0)
        .gap(6.0)
        .items_center()
        // In a narrow pane the speeds and the button that stops go under the words.
        .flex_wrap()
        .justify_end()
        .radius(values::CARD)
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
                .truncate()
                .grow(1.0)
                .shrink()
                .flex_basis(120.0)
                .min_w(0.0),
        )
        .child(waveform(look, &main.reading_levels(), paused))
        .children(main.reading_left().map(|above| jump(look, above)))
        .child(speeds(look, main.read_aloud_settings().speed))
        .child(stop);
    Some(bar)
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
        .variant(Variant::Outline)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.confirm_reader(None);
            }
        });
    let yes = Button::new(format!("Use {name}"))
        .variant(Variant::Default)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App| app.choose_reader(provider));
    let footer = row()
        .gap(8.0)
        .justify_end()
        .child(cancel.key("reader-cancel"))
        .child(yes.key("reader-use"));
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

/// The company whose key a served voice needs (`CLOUD_SPEECH_PROVIDER_NAMES`).
fn keyed(provider: Provider) -> Option<Keyed> {
    match provider {
        Provider::Off | Provider::System => None,
        Provider::Xai => Some(Keyed::Xai),
        Provider::Openrouter => Some(Keyed::Openrouter),
        Provider::Elevenlabs => Some(Keyed::Elevenlabs),
    }
}

/// The width of the lists of models and voices (`w-64`).
const LIST: f32 = 256.0;

/// One of those lists under its button, for the page of `server`. What is typed finds a model or a voice
/// by its name or by its id, as in the web app; `ids` shows the id under a name that says something else.
struct Offered<'a> {
    key: &'static str,
    name: &'static str,
    hint: &'static str,
    none: &'static str,
    search: &'a Search,
    voice: bool,
    ids: bool,
}

impl Offered<'_> {
    fn draw(
        self,
        look: &Look,
        server: Arc<str>,
        all: Vec<(String, String)>,
        current: &str,
        then: fn(&mut App, &str),
        layers: &mut Vec<El>,
    ) -> El {
        let chosen = all.iter().find(|(id, _)| id == current);
        let words = chosen.map_or("", |(_, name)| name.as_str());
        let open = self.search.is_open();
        let button = parts_select::outlined(look.paint(), words, open, false)
            .w(LIST)
            .label(format!("{}: {words}", self.name));
        let choices = { all.iter() }
            .map(|(id, name)| {
                let row = Row::choice(name.clone(), id == current).ticked();
                let row = if self.ids && id != name {
                    row.second(id.clone())
                } else {
                    row
                };
                Choice::new(id.clone(), row).also(id.clone())
            })
            .collect();
        let (voice, now) = (self.voice, current.to_owned());
        let of = Arc::clone(&server);
        let list = Searched::new(self.key, self.name, choices, move |app: &mut App| {
            app.reader_search(&server, voice)
        })
        .fits(Fits {
            words: lists::label,
            typed: lists::in_label,
            apart: true,
        })
        .owned(move |row| own_machine(&of, row))
        .hint(self.hint)
        .none(self.none)
        .wide(LIST)
        .on_take(move |app, id, _| {
            if id != now {
                then(app, id);
            }
        });
        searched(look, list, self.search, button, layers)
    }
}

/// "Speech provider": who reads, with the key that it needs.
fn provider_row(look: &Look, app: &App, main: &Main, layers: &mut Vec<El>) -> El {
    let current = main.read_aloud_settings().provider;
    let environment = &main.environment;
    let company = keyed(current);
    let offer = main.voice_offer();
    let missing = company.filter(|key| offer.is_some_and(|offer| !offer.keys.contains(key)));
    let wrong = match (missing, main.read_aloud_catalog()) {
        (Some(key), _) => Some(format!(
            "{environment} has no {} API key. Add one with the key button.",
            key.name()
        )),
        (None, Some(Err(why))) => Some(why.clone()),
        (None, Some(Ok(catalog))) => catalog.error.clone(),
        (None, None) => None,
    };
    let wrong = wrong.filter(|_| current.served()).map(|why| {
        text(why)
            .key("reader-unavailable")
            .font(SMALL)
            .color(look.failed)
            .wrap()
    });
    let options = Provider::ALL.map(|provider| {
        let option = SelectOption::new(provider.id(), provider.label());
        match provider {
            Provider::Off => option,
            Provider::System => option.group("On this device"),
            _ => option.group(format!("Cloud via {environment}")),
        }
    });
    let sign = |provider: &str| match provider {
        "off" => &icons::VOLUME_OFF,
        "system" => &icons::VOLUME,
        _ => &icons::CLOUD,
    };
    let muted = look.muted;
    let words = if current.served() {
        format!("{} via {environment}", current.label())
    } else {
        current.label().to_owned()
    };
    let name = ("reader", "Read-aloud provider");
    let now = Some(current.id());
    let select = app_select(main, name, options.to_vec(), now, move |app, id, _| {
        let Some(provider) = Provider::ALL.into_iter().find(|one| one.id() == id) else {
            return;
        };
        if provider == current || !provider.served() {
            app.choose_reader(provider);
        } else if let Some(main) = app.main_mut() {
            main.confirm_reader(Some(provider));
        }
    })
    .current_label(Some(words))
    .leading(icon(sign(current.id()), 14.0).color(muted))
    .option_leading(move |one| Some(icon(sign(one.id), 14.0).color(muted)))
    .build(&look.kit, layers);
    let key = company.map(|company| {
        let at = app.shown_server().to_owned();
        let opening = app.opens_voice_key(&at, company, false);
        let (key, name) = ("reader-manage-key", "Manage read-aloud key");
        key_button(look, key, name, opening, move |app| {
            app.manage_voice_key(&at, company, false);
        })
    });
    let controls = key
        .into_iter()
        .chain([outlined(look, select)])
        .collect::<Vec<_>>();
    let control = row().gap(6.0).items_center().children(controls);
    let about = "Read completed replies with the play button beside Copy. Hosted providers \
                 receive the response text through the selected environment.";
    setting_noted(look, "Speech provider", about, wrong, None, vec![control]).key("reader-row")
}

/// The model and the voice, of what the provider offers.
fn choices(look: &Look, app: &App, main: &Main, layers: &mut Vec<El>) -> Vec<El> {
    let server: Arc<str> = app.shown_server().into();
    let current = main.read_aloud_settings();
    let mut rows = Vec::new();
    let voices = if current.provider.served() {
        let catalog = main.read_aloud_catalog();
        let catalog = catalog.and_then(|answer| answer.as_ref().ok());
        let Some(catalog) = catalog.filter(|catalog| !catalog.models.is_empty()) else {
            return rows;
        };
        let model = catalog.model(current);
        let all = catalog.models.iter().map(|one| {
            let name = if one.name.is_empty() {
                &one.id
            } else {
                &one.name
            };
            (one.id.clone(), name.clone())
        });
        let select = Offered {
            key: "reader-model",
            name: "Read-aloud model",
            hint: "Search speech models",
            none: "No speech model matches.",
            search: main.reader_model_search(),
            voice: false,
            ids: true,
        }
        .draw(
            look,
            Arc::clone(&server),
            all.collect(),
            model.map_or("", |model| model.id.as_str()),
            App::choose_read_model,
            layers,
        );
        let company = keyed(current.provider).map_or("", Keyed::name);
        let about = format!("The {company} model that reads replies aloud.");
        rows.push(setting(look, "Model", &about, None, vec![select]).key("reader-model-row"));
        model.map_or_else(Vec::new, |model| {
            { model.voices.iter() }
                .map(|voice| (voice.clone(), model.voice_name(voice).to_owned()))
                .collect()
        })
    } else {
        main.system_voices()
    };
    if voices.is_empty() {
        return rows;
    }
    let default = [(String::new(), "Default".to_owned())];
    let select = Offered {
        key: "reader-voice",
        name: "Read-aloud voice",
        hint: "Search voices",
        none: "No voice matches.",
        search: main.reader_voice_search(),
        voice: true,
        // A voice's id says nothing to a person.
        ids: false,
    }
    .draw(
        look,
        server,
        default.into_iter().chain(voices).collect(),
        &current.voice,
        App::choose_read_voice,
        layers,
    );
    let about = "An empty value uses the provider’s default voice.";
    rows.push(setting(look, "Voice", about, None, vec![select]).key("reader-voice-row"));
    rows
}

/// Read aloud's part of the Voice page (`ReadAloudSettingsSection`).
pub fn settings(look: &Look, app: &App, main: &Main, layers: &mut Vec<El>) -> El {
    if let Some(provider) = main.reader_confirming() {
        consent(look, main, provider, layers);
    }
    // The page of dictation draws it where there is one.
    if let Some(form) = main.key_form().filter(|_| !main.has_microphone()) {
        voice_keys_view::dialog(look, main, form, layers);
    }
    let mut rows = vec![provider_row(look, app, main, layers)];
    if main.read_aloud_settings().provider != Provider::Off {
        rows.extend(choices(look, app, main, layers));
        let mut played = Vec::from(playing(look, main, layers));
        // Between the speed and what is read.
        if let Some(row) = word_timing(look, main, layers) {
            played.insert(1, row);
        }
        rows.extend(played);
    }
    Group::new("Read aloud", card(look, rows).key("reader-rows"))
        .build(look.paint())
        .key("read-aloud")
}

/// "Word timing": the server's own model, offered where the provider reports no times.
fn word_timing(look: &Look, main: &Main, layers: &mut Vec<El>) -> Option<El> {
    if !main.read_aloud_settings().provider.served() {
        return None;
    }
    let catalog = main.read_aloud_catalog()?.as_ref().ok()?;
    let install = catalog.word_timing_model.as_ref()?;
    let connected = matches!(main.view.connection, Connection::Connected { .. });
    let off = !connected || !main.may_write_settings();
    let press = |key: &'static str, label: &str, off: bool, cancel: bool| {
        Button::new(label.to_owned())
            .variant(Variant::Outline)
            .size(Size::Xs)
            .disabled(off)
            .build(look.paint())
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.change_word_timing(cancel);
                }
            })
            .key(key)
    };
    let installed = install.state == "installed";
    let size = bytes(install.size);
    if installed && main.word_timing_asking() {
        deletion(look, &size, &main.environment, layers);
    }
    let held = installed && !main.word_timing_deletable();
    let about = match install.state.as_str() {
        "verifying" => "Verifying download…".to_owned(),
        "downloading" => format!("{}% downloaded", install.percent()),
        _ => {
            let about = "Follows each spoken word exactly and starts reading right at the word you \
                         pick. Without it, the highlight is estimated. The model is for \
                         non-commercial use only.";
            if installed {
                let used = if main.word_timing_read() {
                    " Stop reading to delete it."
                } else {
                    ""
                };
                format!("{about} It takes {size}.{used}")
            } else {
                about.to_owned()
            }
        }
    };
    let control = if install.is_coming() {
        press("reader-timing-cancel", "Cancel", off, true).label("Cancel word timing download")
    } else if installed {
        Button::new("Delete")
            .variant(Variant::Outline)
            .size(Size::Xs)
            .disabled(off || held)
            .build(look.paint())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.ask_delete_word_timing(true);
                }
            })
            .key("reader-timing-delete")
            .label("Delete the word timing model")
    } else {
        let words = format!("Download {}", bytes(install.size));
        let requested = main.word_timing_requested();
        press("reader-timing-download", &words, off || requested, false).label(words)
    };
    let wrong = main.word_timing_error().map(|why| {
        text(why.to_owned())
            .key("reader-timing-error")
            .role("alert")
            .font(SMALL)
            .color(look.failed)
            .wrap()
    });
    let row = setting_noted(look, "Word timing", &about, wrong, None, vec![control]);
    Some(row.key("reader-timing-row"))
}

/// Asks before the word timing model is deleted.
fn deletion(look: &Look, size: &str, machine: &str, layers: &mut Vec<El>) {
    let close = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.ask_delete_word_timing(false);
        }
    };
    let cancel = Button::new("Cancel")
        .variant(Variant::Outline)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(close);
    let yes = Button::new("Delete")
        .variant(Variant::Destructive)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.delete_word_timing();
            }
        });
    let footer = row()
        .gap(8.0)
        .justify_end()
        .child(cancel.key("reader-timing-keep"))
        .child(yes.key("reader-timing-remove"));
    let what = format!(
        "This frees {size} on {machine}. The highlight is then estimated. You can download the \
         model again."
    );
    Dialog::new("reader-timing-question", "Delete the word timing model?")
        .description(what)
        .open(true)
        .width(440.0)
        .fit()
        .on_close(close)
        .footer(footer)
        .build(&look.kit, layers);
}

/// How it is read, and a try of it.
fn playing(look: &Look, main: &Main, layers: &mut Vec<El>) -> [El; 3] {
    let current = main.read_aloud_settings();
    let speeds = SPEEDS.map(|speed| SelectOption::new(speed.to_string(), format!("{speed}×")));
    let speed = app_select(
        main,
        ("reader-speed", "Read-aloud speed"),
        speeds.to_vec(),
        Some(&current.speed.to_string()),
        |app, id, _| {
            if let Ok(speed) = id.parse() {
                app.set_reading_speed(speed);
            }
        },
    );
    let speed = outlined(look, speed.build(&look.kit, layers));
    let skip = current.skip_code_blocks;
    let code = switch(look, skip)
        .key("reader-skip-code")
        .label("Skip code blocks when reading")
        .on_press(move |app: &mut App, _: &mut Tx| app.set_read_code(skip));
    let (label, sign) = if main.previewing() {
        ("Stop preview", &icons::STOP)
    } else {
        ("Play preview", &icons::PLAY)
    };
    let preview = Button::new(label)
        .variant(Variant::Outline)
        .size(Size::Xs)
        .icon(sign)
        .icon_size(12.0)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.press_preview();
            }
        });
    let preview = preview.key("reader-preview");
    let sample = "Play a short sample using the selected speech provider.";
    let said = main.preview_error().unwrap_or(sample);
    let about = "Read the prose and inline identifiers without narrating fenced code blocks.";
    [
        setting(look, "Speed", "Playback speed.", None, vec![speed]).key("reader-speed-row"),
        setting(look, "Skip code blocks", about, None, vec![code]).key("reader-code-row"),
        setting(look, "Preview", said, None, vec![preview]).key("reader-preview-row"),
    ]
}
