//! The provider keys on Settings → Voice: which are saved on the server, and the dialog that saves
//! or removes one (the web app's `CloudVoiceConfiguration`).

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, TextInput};
use talia_native_client::dictation::{OPENROUTER_MODEL, Provider};

use crate::app::dictation::KeyForm;
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::opened::opened;

const FIELD: &str = "voice-key-field";

/// What the person agrees to when sound goes to this provider (`cloudSpeechDisclosure`).
pub fn disclosure(provider: Provider, environment: &str) -> String {
    if provider == Provider::Openrouter {
        format!(
            "After you stop, {environment} sends the recording to OpenRouter, to be written down \
             by the model {OPENROUTER_MODEL}. OpenRouter chooses who runs it. The request asks \
             for zero data retention; your OpenRouter account may allow safety retention."
        )
    } else {
        format!(
            "After you stop, {environment} sends your recording and vocabulary hints, including \
             project names, to {}.",
            provider.name()
        )
    }
}

fn act(app: &mut App, what: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        what(main);
    }
}

fn provider_row(
    look: &Look,
    main: &Main,
    provider: Provider,
    saved: bool,
    off: Option<&str>,
) -> El {
    let id = provider.id();
    let name = provider.label();
    let state = match (saved, main.voice_key_is_referred(provider)) {
        (true, true) => "Key from a secret vault",
        (true, false) => "Key saved",
        (false, _) => "No key saved",
    };
    let button = |key: String, words: &str, label: String, remove: bool| {
        let button = Button::new(words.to_owned())
            .variant(ButtonVariant::Outline)
            .disabled(off.is_some())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                act(app, |main| main.open_key_form(provider, remove));
                if !remove {
                    tx.focus_when_shown(FIELD, false);
                }
            })
            .build(&look.kit)
            .key(key)
            .label(label);
        match off {
            Some(why) => button.help(why.to_owned()),
            None => button,
        }
    };
    let change = if saved {
        button(
            format!("key-change-{id}"),
            "Change key…",
            format!("Change the {name} key"),
            false,
        )
    } else {
        button(
            format!("key-add-{id}"),
            "Add key…",
            format!("Add a {name} key"),
            false,
        )
    };
    let remove = saved.then(|| {
        button(
            format!("key-remove-{id}"),
            "Remove key…",
            format!("Remove the {name} key"),
            true,
        )
    });
    row()
        .key(format!("key-row-{id}"))
        .role("group")
        .label(format!("{name}: {state}"))
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(name).font(SMALL_MEDIUM).color(look.text))
                .child(text(state).font(TINY).color(look.muted)),
        )
        .child(change)
        .children(remove)
}

fn dialog(look: &Look, main: &Main, form: &KeyForm, layers: &mut Vec<El>) {
    let provider = form.provider;
    let environment = main.environment.as_str();
    let (name, company) = (provider.label(), provider.name());
    let busy = form.saving.is_some();
    let (title, about, yes) = if form.remove {
        let mut about = format!(
            "Everyone using {name} for dictation or read aloud on {environment} will lose access."
        );
        if main.voice_key_is_referred(provider) {
            about.push_str(
                " It is a reference to a secret vault: the reference is removed, the secret stays \
                 in the vault.",
            );
        }
        (format!("Remove the {company} key?"), about, "Remove key")
    } else if !form.enable {
        (
            format!("Manage {company} key"),
            format!("Anyone with dictation access to {environment} can use this API key."),
            "Save key",
        )
    } else {
        (
            format!("Use {name} for dictation?"),
            disclosure(provider, environment),
            "Save and enable",
        )
    };
    let field = (!form.remove).then(|| {
        let typed = TextInput::new(&form.field)
            .secure()
            .disabled(busy)
            .label(format!("{company} API key"))
            .placeholder("Enter API key")
            .width(None)
            .height(30.0)
            .text_style(SMALL)
            .on_edit(|app: &mut App| match &mut app.screen {
                Screen::Main(main) => match main.key_field() {
                    Some(field) => field,
                    None => &mut app.nowhere,
                },
                Screen::Pairing(_) => &mut app.nowhere,
            })
            .on_submit(|app: &mut App, _: &mut Tx| act(app, Main::save_key))
            .build(&look.kit)
            .key(FIELD);
        // Rune's `autofocus` did not reach this one: the dialog's "close" had the keyboard.
        opened(typed, FIELD)
    });
    let note = |words: String| text(words).font(TINY).color(look.muted).wrap();
    let typed = !form.field.text.trim().is_empty();
    let wrong = (typed && !form.remove && !busy && !form.ready())
        .then(|| note("Enter an API key, not a URL or secret reference.".to_owned()).key("odd"));
    let referred = (!form.remove && main.voice_key_is_referred(provider)).then(|| {
        note("Saving replaces the reference to your secret vault.".to_owned()).key("referred")
    });
    let error = form.error.clone().map(|why| {
        text(why)
            .key("voice-key-error")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    let content = col()
        .gap(8.0)
        .children(field)
        .children(wrong)
        .children(referred)
        .children(error);
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Outline)
        .disabled(busy)
        .on_press(|app: &mut App| act(app, Main::close_key_form))
        .build(&look.kit)
        .key("voice-key-cancel");
    let variant = if form.remove {
        ButtonVariant::Danger
    } else {
        ButtonVariant::Contrast
    };
    let save = Button::new(yes)
        .variant(variant)
        .disabled(!form.ready())
        .on_press(|app: &mut App| act(app, Main::save_key))
        .build(&look.kit)
        .key("voice-key-save");
    Dialog::new("voice-key", title)
        .description(about)
        .body_padded(true)
        .child(content)
        .open(true)
        .width(440.0)
        .fit()
        .on_close(|app: &mut App| act(app, Main::close_key_form))
        .footer(row().gap(8.0).justify_end().child(cancel).child(save))
        .build(&look.kit, layers);
}

/// None when the server takes no keys.
pub fn section(look: &Look, main: &Main, layers: &mut Vec<El>) -> Option<El> {
    if !main.voice_takes_keys() {
        return None;
    }
    let keys = &main.voice_offer()?.keys;
    if let Some(form) = main.key_form() {
        dialog(look, main, form, layers);
    }
    let environment = main.environment.as_str();
    let off = Provider::ALL.map(|provider| main.voice_keys_off(provider));
    let rows = Provider::ALL.into_iter().zip(&off).map(|(provider, off)| {
        let saved = keys.contains(&provider);
        provider_row(look, main, provider, saved, off.as_deref())
    });
    // One line for all of them, or for the first that is off, by its name.
    let said = match &off {
        [first, rest @ ..] if rest.iter().all(|one| one == first) => first.clone(),
        _ => Provider::ALL
            .into_iter()
            .zip(&off)
            .find_map(|(provider, off)| {
                let why = off.as_ref()?;
                Some(format!("{}: {why}", provider.name()))
            }),
    };
    Some(
        col()
            .key("voice-keys")
            .gap(6.0)
            .child(text("API keys").font(TITLE).color(look.text))
            .child(
                text(format!(
                    "Saved on {environment}, which does not show them again."
                ))
                .font(TINY)
                .color(look.muted)
                .wrap(),
            )
            .child(
                col()
                    .padding(4.0)
                    .radius(12.0)
                    .border(1.0, look.line)
                    .children(rows),
            )
            .children(said.map(|why| {
                text(why)
                    .key("voice-keys-off")
                    .font(TINY)
                    .color(look.muted)
                    .wrap()
            })),
    )
}
