//! The provider keys on Settings → Voice: which are saved on the server, and the dialog that saves
//! or removes one (the web app's `CloudVoiceConfiguration`).

use rune::{El, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_client::dictation::{OPENROUTER_MODEL, Provider};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::dialog::Dialog;
use talia_native_parts::values;

use crate::app::dictation::KeyForm;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::opened::opened;
use crate::settings_page::group;
use crate::sign_in_view::{asks, takes_away};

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
            .variant(Variant::Outline)
            .size(Size::Xs)
            .disabled(off.is_some())
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                act(app, |main| main.open_key_form(provider, remove));
                if !remove {
                    tx.focus_when_shown(FIELD, false);
                }
            })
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
        .px(values::GROUP_WIDE)
        .py(values::GROUP_HIGH)
        .gap(8.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(name).font(TITLE).color(look.text).wrap())
                .child(text(state).font(TINY).color(look.muted)),
        )
        .child(change)
        .children(remove)
}

pub(crate) fn dialog(look: &Look, main: &Main, form: &KeyForm, layers: &mut Vec<El>) {
    let provider = form.provider;
    let environment = main.environment.as_str();
    let (name, company) = (provider.label(), provider.name());
    let busy = form.saving.is_some();
    if form.remove {
        layers.push(removal(look, main, form));
        return;
    }
    let (title, about, yes) = if !form.enable {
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
    let field = {
        let typed = TextInput::new(&form.field)
            .secure()
            .disabled(busy)
            .label(format!("{company} API key"))
            .placeholder("Enter API key")
            .width(None)
            .height(30.0)
            .text_style(SMALL)
            .on_edit(|app: &mut App| app.field(|main| main.key_field()))
            .on_submit(|app: &mut App, _: &mut Tx| act(app, Main::save_key))
            .build(&look.kit)
            .key(FIELD);
        // Rune's `autofocus` did not reach this one: the dialog's "close" had the keyboard.
        opened(typed, FIELD)
    };
    let note = |words: String| text(words).font(TINY).color(look.muted).wrap();
    let typed = !form.field.text.trim().is_empty();
    let wrong = (typed && !busy && !form.ready())
        .then(|| note("Enter an API key, not a URL or secret reference.".to_owned()).key("odd"));
    let referred = main.voice_key_is_referred(provider).then(|| {
        note("Saving replaces the reference to your secret vault.".to_owned()).key("referred")
    });
    let content = col()
        .gap(8.0)
        .child(field)
        .children(wrong)
        .children(referred);
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .disabled(busy)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::close_key_form))
        .key("voice-key-cancel");
    let save = Button::new(yes)
        .variant(Variant::Default)
        .disabled(!form.ready())
        .busy(busy)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::save_key))
        .key("voice-key-save");
    let close = |app: &mut App| act(app, Main::close_key_form);
    let dialog = Dialog::new("voice-key-backdrop", "voice-key", title, close)
        .words(about)
        .body([content])
        .error(form.error.clone())
        .foot([cancel, save])
        .bare()
        // A key that was typed is not lost by a press beside it.
        .closes_outside(form.field.text.is_empty());
    layers.push(dialog.build(look.paint()));
}

/// The question before a key goes.
fn removal(look: &Look, main: &Main, form: &KeyForm) -> El {
    let provider = form.provider;
    let environment = main.environment.as_str();
    let (name, company) = (provider.label(), provider.name());
    let mut about = format!(
        "Everyone using {name} for dictation or read aloud on {environment} will lose access."
    );
    if main.voice_key_is_referred(provider) {
        about.push_str(
            " It is a reference to a secret vault: the reference is removed, the secret stays \
             in the vault.",
        );
    }
    let busy = form.saving.is_some();
    let no: (&str, fn(&mut Main)) = ("voice-key-cancel", Main::close_key_form);
    asks("voice-key", &format!("Remove the {company} key?"), no)
        .words(about)
        .error(form.error.clone())
        .held(busy)
        .act(takes_away("voice-key-save", "Remove key", Main::save_key).busy(busy))
        .build(look.paint())
}

/// None when the server takes no keys.
pub fn section(look: &Look, main: &Main) -> Option<El> {
    if !main.voice_takes_keys() {
        return None;
    }
    let keys = &main.voice_offer()?.keys;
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
        group(look, "API keys", rows.collect())
            .words(
                look.paint(),
                format!("Saved on {environment}, which does not show them again."),
            )
            .build(look.paint())
            .key("voice-keys")
            .children(said.map(|why| {
                text(why)
                    .key("voice-keys-off")
                    .font(TINY)
                    .color(look.muted)
                    .wrap()
            })),
    )
}
