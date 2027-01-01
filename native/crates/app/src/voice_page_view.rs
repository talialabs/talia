//! Settings → Voice (`VoiceSettingsPanel.tsx`): where speech is turned into text, the model that
//! does it, and the rest of it in the web app's order, with what few people change folded away.
//!
//! The page is of one server, and the sound may go to another. What is about that one's engine and
//! keys is drawn from its screen, and what is pressed there is done there (`own_machine`).

use rune::{El, col, icon, row, text};
use rune_kit::{Dialog, SelectOption};
use talia_native_client::dictation::browser::choose_setup;
use talia_native_client::dictation::{Chosen, Model, ModelChange, Models, Provider, Way};
use talia_native_client::preferences::LIVE_WORDS;
use talia_native_parts::button::{Button, IconButton, Size, Variant};
use talia_native_parts::group::Group;
use talia_native_parts::values;

use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};
use crate::pane_view::own_machine;
use crate::preferences_view::around;
use crate::settings_page::{app_select, card, outlined, setting};
use crate::{
    icons, raw_audio_view, speech_models_view, voice_device_view, voice_engines_view,
    voice_keys_view, voice_mic_view, voice_words_view,
};

const DESTINATION: &str = "voice-transcription-destination";
const OFF: &str = "off";
/// The way of an option that is a server's own engine; the others are the providers' ids.
const ENGINE: &str = "server";

/// A server as the page draws it: `at` where it is another one than the page's own.
struct Part<'a> {
    main: &'a Main,
    at: Option<String>,
}

impl Part<'_> {
    /// Draws rows of this server, with what lies over them, and leaves both to it.
    fn draw<T: IntoIterator<Item = El>>(
        &self,
        app: &App,
        layers: &mut Vec<El>,
        draw: impl FnOnce(&Main, &mut Vec<El>) -> T,
    ) -> Vec<El> {
        let at = self.at.as_deref();
        let own = |el: El| match at {
            Some(id) => own_machine(id, el),
            None => el,
        };
        let mut over = Vec::new();
        let drawn = app.of_machine(at, || {
            draw(self.main, &mut over).into_iter().collect::<Vec<El>>()
        });
        layers.extend(over.into_iter().map(own));
        drawn.into_iter().map(own).collect()
    }
}

fn part<'a>(app: &'a App, main: &'a Main, id: &str) -> Option<Part<'a>> {
    if id == app.shown_server() {
        return Some(Part { main, at: None });
    }
    let there = app.server_screen(id)?;
    Some(Part {
        main: there,
        at: Some(id.to_owned()),
    })
}

/// The page, of the server that is drawn.
pub fn page(look: &Look, app: &App, main: &Main, layers: &mut Vec<El>) -> El {
    let way = main.voice_kind();
    let there = app
        .voice_engine_of(app.shown_server())
        .and_then(|id| part(app, main, &id));
    let engine = there.as_ref().filter(|_| way == Some(Way::Server));

    let destination = destination(look, app, main, layers);
    let mut rows = vec![around(look, main, DESTINATION, destination)];
    rows.extend(
        engine
            .into_iter()
            .flat_map(|engine| engine.draw(app, layers, |there, _| summary(look, there))),
    );
    rows.extend(voice_device_view::language(look, main, layers));
    let own = voice_words_view::own(look, main);
    rows.push(around(look, main, "speech-dictionary", own));
    let cleanup = voice_words_view::cleanup(look, main);
    rows.push(around(look, main, "speech-post-processing", cleanup));
    if main.has_microphone() {
        let words = voice_words_view::live(look, main);
        rows.push(around(look, main, LIVE_WORDS, words));
    }
    rows.extend(
        raw_audio_view::row(look, main).map(|row| around(look, main, "voice-raw-audio", row)),
    );
    let open = main.voice_advanced();
    rows.push(advanced(look, open));
    if open {
        rows.extend(groups(look, app, main, engine, layers));
    }

    let mut asks = vec![app.shown_server().to_owned()];
    let engine = there.as_ref().and_then(|there| there.at.clone());
    asks.extend(
        engine
            .into_iter()
            .chain(app.voice_asks_at().map(str::to_owned)),
    );
    let mut drawn = Vec::new();
    asks.retain(|id| {
        let first = !drawn.contains(id);
        drawn.push(id.clone());
        first
    });
    for id in asks {
        if let Some(part) = part(app, main, &id) {
            part.draw(app, layers, |there, over| {
                dialogs(look, there, over);
                None
            });
        }
    }
    let rows = card(look, rows).key("voice-transcription");
    let transcription = Group::new("Transcription", rows)
        .build(look.paint())
        .children(main.dictation_problem().map(|words| {
            text(words.to_owned())
                .key("voice-problem")
                .role("alert")
                .font(TINY)
                .color(look.failed)
                .wrap()
        }));
    col()
        .key("voice-settings")
        .gap(values::GROUP_APART)
        .child(transcription)
        .children(voice_keys_view::section(look, main))
}

/// What is asked before a provider is used, and the dialog of its key.
fn dialogs(look: &Look, main: &Main, layers: &mut Vec<El>) {
    if let Some(Way::Cloud(provider)) = main.voice_confirming() {
        consent(look, &main.environment, provider, layers);
    }
    if let Some(form) = main.key_form() {
        voice_keys_view::dialog(look, main, form, layers);
    }
}

/// A server that sound can go to.
struct Place {
    id: String,
    name: String,
    /// It has a screen: its engine and its keys can be asked for.
    here: bool,
    /// It sends sound to providers.
    cloud: bool,
}

/// Every server this app knows.
fn places(app: &App, main: &Main) -> Vec<Place> {
    let known = &app.machines.known;
    let mut places: Vec<Place> = { known.iter() }
        .map(|one| {
            let screen = app.server_screen(&one.environment_id);
            Place {
                id: one.environment_id.clone(),
                name: app.machine_name(&one.environment_id, main),
                here: screen.is_some(),
                cloud: screen.is_some_and(Main::voice_takes_providers),
            }
        })
        .collect();
    for (id, screen) in app.every_screen(main) {
        if !places.iter().any(|one| one.id == id) {
            places.push(Place {
                id: id.to_owned(),
                name: screen.environment.clone(),
                here: true,
                cloud: screen.voice_takes_providers(),
            });
        }
    }
    places
}

fn option_id(way: Way, at: &str) -> String {
    match way {
        Way::Server => format!("{ENGINE}:{at}"),
        Way::Cloud(provider) => format!("{}:{at}", provider.id()),
    }
}

/// "Transcribe with".
fn destination(look: &Look, app: &App, main: &Main, layers: &mut Vec<El>) -> El {
    let places = places(app, main);
    let way = main.voice_kind();
    let chosen = main.voice_choice();
    let at = main.voice_at().or(main.voice_place());
    let at = at.unwrap_or(app.shown_server()).to_owned();
    let place = places.iter().find(|one| one.id == at);
    let name = place.map(|one| one.name.as_str());
    let about = match (name, way) {
        (Some(name), Some(Way::Server)) if chosen != Chosen::Nothing && main.voice_cannot() => {
            format!("{name} can’t transcribe audio locally. Choose another destination.")
        }
        (Some(name), Some(_)) if chosen == Chosen::Nothing => {
            format!("Your first dictation uses {name}, so audio stays on this computer.")
        }
        _ => "Where your speech is turned into text.".to_owned(),
    };
    let current = match (chosen, way) {
        (Chosen::Off, _) => Some(OFF.to_owned()),
        (_, way) => way.map(|way| option_id(way, &at)),
    };
    let words = match way {
        None if chosen == Chosen::Off => "Off".to_owned(),
        None => "Not set".to_owned(),
        Some(Way::Server) => name
            .unwrap_or("Chosen environment (unavailable)")
            .to_owned(),
        Some(Way::Cloud(provider)) => {
            let through = name.unwrap_or("unavailable environment");
            format!("{} via {through}", provider.label())
        }
    };
    let mut options = vec![SelectOption::new(OFF, "Off")];
    options.extend(places.iter().map(|one| {
        let option = SelectOption::new(option_id(Way::Server, &one.id), one.name.clone())
            .group("On an environment");
        if one.here {
            option
        } else {
            option.detail("Not connected").disabled(true)
        }
    }));
    for one in places.iter().filter(|one| one.cloud) {
        let group = format!("Cloud via {}", one.name);
        options.extend(Provider::ALL.map(|provider| {
            SelectOption::new(option_id(Way::Cloud(provider), &one.id), provider.label())
                .group(group.clone())
        }));
    }
    let listed = |id: &String| options.iter().any(|one| one.id() == *id);
    if let Some(id) = current.as_ref().filter(|id| !listed(id)) {
        options.push(SelectOption::new(
            id.clone(),
            "Chosen environment (unavailable)",
        ));
    }
    let sign = |id: Option<&str>| {
        let way = id.and_then(|id| id.split_once(':')).map(|(way, _)| way);
        match way {
            None => &icons::MIC_OFF,
            Some(ENGINE) => &icons::MONITOR,
            Some(_) => &icons::CLOUD,
        }
    };
    let muted = look.muted;
    let name = ("voice-destination", "Transcribe with");
    let select = app_select(main, name, options, current.as_deref(), |app, id, _| {
        let Some((way, at)) = id.split_once(':') else {
            app.choose_voice(Chosen::Off);
            return;
        };
        match Provider::ALL.into_iter().find(|one| one.id() == way) {
            None => app.send_voice_to(at, Way::Server),
            Some(provider) => app.ask_for_voice(at, provider),
        }
    })
    .current_label(Some(words))
    .leading(icon(sign(current.as_deref()), 14.0).color(muted))
    .option_leading(move |one| Some(icon(sign(Some(one.id)), 14.0).color(muted)))
    .build(&look.kit, layers);
    let key = match way {
        Some(Way::Cloud(provider)) if place.is_some_and(|one| one.here) => {
            Some(manage_key(look, app, provider, at))
        }
        _ => None,
    };
    let controls = key
        .into_iter()
        .chain([outlined(look, select)])
        .collect::<Vec<_>>();
    let control = row().gap(6.0).items_center().children(controls);
    setting(look, "Transcribe with", &about, None, vec![control])
}

/// The button of a provider's key. `opening`: it was pressed, and the server has not said yet
/// whether the key may be changed from here. It says so until then, and is not pressed again.
pub(crate) fn key_button(
    look: &Look,
    key: &str,
    name: &str,
    opening: bool,
    press: impl Fn(&mut App) + 'static,
) -> El {
    let name = if opening { "Opening the key…" } else { name };
    IconButton::new(&icons::KEY, name)
        .icon_size(14.0)
        .loading(opening)
        .help(name.to_owned())
        .build(look.paint())
        .key(key.to_owned())
        .on_press(press)
}

fn manage_key(look: &Look, app: &App, provider: Provider, at: String) -> El {
    let opening = app.opens_voice_key(&at, provider, true);
    let (key, name) = ("voice-manage-key", "Manage key");
    key_button(look, key, name, opening, move |app| {
        app.manage_voice_key(&at, provider, true);
    })
}

fn megabytes(bytes: u64) -> u64 {
    const MEGABYTE: u64 = 1024 * 1024;
    (bytes + MEGABYTE / 2) / MEGABYTE
}

/// The model that dictation uses, or the one to begin with, and its download
/// (`SpeechModelSummaryRow`). `main` is the server that has it.
fn summary(look: &Look, main: &Main) -> Option<El> {
    let Some(Ok(listed)) = main.speech_models() else {
        return None;
    };
    if let Some(reason) = &listed.unsupported {
        let about = format!("This environment can’t transcribe audio: {reason}.");
        return Some(setting(look, "Model", &about, None, Vec::new()).key("voice-model"));
    }
    let model = summed(main, listed);
    let asked = main.model_requested() == Some(model.id.as_str());
    let state = match model.state.as_str() {
        "downloadable" if asked => "downloading",
        other => other,
    };
    // It can be on the disk while the server still points at a missing one.
    let unused = state == "installed" && !model.active;
    let how = match state {
        "verifying" => Some("Verifying download…".to_owned()),
        "downloading" => Some(format!("{}% downloaded", model.percent().min(99))),
        "downloadable" => Some("Not downloaded".to_owned()),
        _ if unused => None,
        _ => Some("Ready".to_owned()),
    };
    let size = format!("{} MB", megabytes(model.size));
    let said = [Some(model.name.clone()), Some(size), how];
    let said: Vec<String> = said.into_iter().flatten().collect();
    let words = said.join(" \u{b7} ");
    let change = match state {
        "downloadable" => Some(("Download", "voice-model-download", ModelChange::Download)),
        _ if unused => Some(("Use model", "voice-model-use", ModelChange::Use)),
        _ => None,
    };
    let button = change.map(|(name, key, change)| {
        let id = model.id.clone();
        let button = Button::new(name)
            .variant(Variant::Outline)
            .size(Size::Xs)
            .disabled(main.speech_controls_off())
            .build(look.paint())
            .key(key)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.change_speech_model(change, &id);
                }
            });
        // Why it is grey.
        match main.voice_setting_off("speechModelId") {
            Some(why) => button.help(why),
            None => button,
        }
    });
    let row = setting(look, "Model", &words, None, button.into_iter().collect());
    Some(
        row.key("voice-model")
            .role("status")
            .label(format!("Model: {words}")),
    )
}

/// The model in use, else the one a first setup offers, else the one the server points at.
fn summed(main: &Main, listed: &Models) -> Model {
    let engine = &listed.engine;
    let missing = engine.state == "missing-model";
    let of = |id: &str| listed.models.iter().find(|one| one.id == id);
    let offered = || {
        let intent = main.voice_device().language.as_str();
        let own = main.preferred_languages();
        let tier = engine.tier();
        missing
            .then(|| choose_setup(&listed.models, &engine.model_id, intent, &own, tier))
            .flatten()
    };
    let found = { listed.models.iter() }
        .find(|one| one.active)
        .or_else(offered)
        .or_else(|| of(&engine.model_id));
    found.cloned().unwrap_or_else(|| Model {
        id: engine.model_id.clone(),
        name: engine.model.clone(),
        size: engine.size,
        state: if missing { "downloadable" } else { "installed" }.to_owned(),
        active: !missing,
        ..Model::default()
    })
}

/// The row that shows and hides what few people change (`AdvancedSettings`).
fn advanced(look: &Look, open: bool) -> El {
    let sign = if open {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON
    };
    row()
        .key("voice-advanced")
        .role("button")
        .focusable(true)
        .label("Advanced")
        .expanded(open)
        .min_h(40.0)
        .px(16.0)
        .gap(6.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
        .child(text("Advanced").font(SMALL).color(look.muted))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_voice_advanced();
            }
        })
}

/// A titled run of rows inside Advanced.
fn group(look: &Look, title: &str, rows: Vec<El>) -> Option<El> {
    if rows.is_empty() {
        return None;
    }
    let name = text(title.to_owned()).font(SMALL).color(look.muted);
    Some(
        col()
            .key(format!("voice-group-{title}"))
            .role("group")
            .label(title.to_owned())
            .child(row().px(16.0).pt(14.0).pb(2.0).child(name))
            .child(lines(look, rows)),
    )
}

/// Rows with a line between two, and no frame of their own.
pub(crate) fn lines(look: &Look, rows: Vec<El>) -> El {
    let rows = rows.into_iter().enumerate().map(|(at, one)| {
        if at == 0 {
            one
        } else {
            one.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        }
    });
    col().children(rows.collect::<Vec<_>>())
}

fn groups(
    look: &Look,
    app: &App,
    main: &Main,
    engine: Option<&Part>,
    layers: &mut Vec<El>,
) -> Vec<El> {
    let mut microphone = voice_mic_view::rows(look, main);
    microphone.push(voice_words_view::shortcut(look, main, layers));

    let mut recognition = voice_words_view::recognition(look, main);
    recognition.extend(engine.into_iter().flat_map(|engine| {
        engine.draw(app, layers, |there, over| {
            voice_engines_view::rows(look, main, there, over)
        })
    }));

    let models = engine.map(|engine| {
        engine.draw(app, layers, |there, over| {
            { speech_models_view::section(look, app, there, over) }
                .map(|part| around(look, main, "speech-models", part.px(16.0).py(12.0)))
        })
    });

    let shared = voice_words_view::shared(look, main)
        .map(|part| around(look, main, "speech-project-dictionary", part));
    [
        ("Microphone", microphone),
        ("Recognition", recognition),
        ("Models", models.unwrap_or_default()),
        ("Dictionary", shared.into_iter().collect()),
        ("Cleanup", voice_words_view::cleaning(look, main, layers)),
    ]
    .into_iter()
    .filter_map(|(title, rows)| group(look, title, rows))
    .collect()
}

/// What leaves the machine, said before anything does.
fn consent(look: &Look, environment: &str, provider: Provider, layers: &mut Vec<El>) {
    let name = provider.label();
    let way = Way::Cloud(provider);
    let what = voice_keys_view::disclosure(provider, environment);
    let cancel = Button::new("Cancel")
        .variant(Variant::Outline)
        .size(Size::Xs)
        .build(look.paint())
        .key("voice-cancel")
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.confirm_voice(None);
            }
        });
    // Done at the server that asks, which is the one the sound goes to.
    let consent = Button::new(format!("Use {name}"))
        .variant(Variant::Default)
        .size(Size::Xs)
        .build(look.paint())
        .key("voice-use")
        .on_press(move |app: &mut App| {
            app.choose_voice(Chosen::Way(way));
        });
    let footer = row().gap(8.0).justify_end().child(cancel).child(consent);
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
