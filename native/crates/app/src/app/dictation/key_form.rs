//! The provider keys on Settings → Voice: the dialog in which one is typed or removed. What is
//! typed is held only while the dialog is open, and only the server keeps it.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Action;
use talia_native_client::dictation::{
    ApiKey, Ask, Capabilities, Chosen, KeyFailure, Provider, Way,
};
use talia_native_client::tools::managed;

use crate::app::notices::Notice;
use crate::app::settings::Page;
use crate::app::{App, Main};

/// What is said of a change that did not come through, or is not known to have.
fn failed(provider: Provider, environment: &str, remove: bool, why: KeyFailure) -> String {
    let company = provider.name();
    let done = if remove { "removed" } else { "saved" };
    match why {
        KeyFailure::NotSent => {
            format!("No connection to {environment}: the {company} key was not {done}.")
        }
        KeyFailure::NotAllowed => format!(
            "{environment} does not allow this device to change the {company} key. It was not \
             {done}."
        ),
        KeyFailure::Refused => {
            format!("{environment} refused the change. The {company} key was not {done}.")
        }
        KeyFailure::Lost => {
            format!("No answer came from {environment}: the {company} key may have been {done}.")
        }
    }
}

/// The dialog of one provider's key.
pub struct KeyForm {
    pub provider: Provider,
    pub field: TextEdit,
    /// It asks whether the key is to be removed.
    pub remove: bool,
    /// There was no key: saving one also chooses the provider ("Save and enable").
    pub enable: bool,
    /// The number of the save that is on its way.
    pub saving: Option<u64>,
    /// Where sound went when the save was sent.
    was: (Chosen, Option<String>),
    pub error: Option<String>,
}

impl KeyForm {
    /// Whether the dialog's button does anything.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.saving.is_none() && (self.remove || ApiKey::read(&self.field.text).is_some())
    }
}

impl Main {
    /// The server takes provider keys, and has said which it has.
    #[must_use]
    pub fn voice_takes_keys(&self) -> bool {
        let cloud = Capabilities::read(self.settings.config().value()).cloud;
        cloud && self.dictation.offer.is_some()
    }

    /// The saved key is named in a vault of the server's, not kept by it.
    #[must_use]
    pub fn voice_key_is_referred(&self, provider: Provider) -> bool {
        let config = self.settings.config().value();
        matches!(
            config["settings"]["cloudSpeechCredentials"][provider.id()],
            Value::Object(_)
        )
    }

    /// Why this device may not add, change or remove the provider's key; none when it may.
    #[must_use]
    pub fn voice_keys_off(&self, provider: Provider) -> Option<String> {
        self.voice_setting_off(&format!("cloudSpeechCredentials.{}", provider.id()))
    }

    /// Why this setting of the server cannot be changed from here.
    #[must_use]
    pub fn voice_setting_off(&self, path: &str) -> Option<String> {
        let config = self.settings.config().value();
        if let Some(why) = managed(config, path) {
            return Some(why);
        }
        let environment = &self.environment;
        match self.settings_write_answer() {
            Some(true) => None,
            Some(false) => Some(format!(
                "This device is not allowed to change settings on {environment}."
            )),
            None => Some(format!(
                "Not known yet whether this device may change settings on {environment}."
            )),
        }
    }

    #[must_use]
    pub fn key_form(&self) -> Option<&KeyForm> {
        self.dictation.key_form.as_ref()
    }

    /// The field of the open dialog; none while what was typed is on its way.
    pub fn key_field(&mut self) -> Option<&mut TextEdit> {
        let form = self.dictation.key_form.as_mut()?;
        form.saving.is_none().then_some(&mut form.field)
    }

    pub fn open_key_form(&mut self, provider: Provider, remove: bool) {
        if self.voice_keys_off(provider).is_some() {
            return;
        }
        let saved = self.dictation.offer.as_ref();
        let saved = saved.is_some_and(|offer| offer.keys.contains(&provider));
        self.dictation.key_form = Some(KeyForm {
            provider,
            field: TextEdit::new("").secure(),
            remove,
            enable: !saved,
            saving: None,
            was: self.voice_view(),
            error: None,
        });
    }

    /// "Cancel": not while the answer is awaited.
    pub fn close_key_form(&mut self) {
        let form = &self.dictation.key_form;
        if form.as_ref().is_some_and(|form| form.saving.is_none()) {
            self.dictation.key_form = None;
        }
    }

    /// The dialog's button.
    pub fn save_key(&mut self) {
        let number = self.dictation.number();
        let form = self.dictation.key_form.as_ref();
        let off = form.and_then(|form| self.voice_keys_off(form.provider));
        let chosen = self.voice_view();
        let Some(form) = &mut self.dictation.key_form else {
            return;
        };
        if !form.ready() {
            return;
        }
        if off.is_some() {
            form.error = off;
            return;
        }
        let key = if form.remove {
            None
        } else {
            ApiKey::read(&form.field.text)
        };
        form.saving = Some(number);
        form.was = chosen;
        form.error = None;
        // What was typed is the client's now.
        form.field = TextEdit::new("").secure();
        let provider = form.provider;
        self.act(Action::Voice(Ask::Key {
            number,
            provider,
            key,
        }));
    }

    pub(super) fn key_saved(&mut self, number: u64, done: Result<(), KeyFailure>) {
        // Seen only on the page of the screen that is shown.
        let own = self.own_settings_page() == Some(Page::Voice);
        let looked_at = (!self.aside && own) || self.voice_shown_elsewhere();
        let environment = self.environment.clone();
        let form = self.dictation.key_form.as_mut();
        let Some(form) = form.filter(|form| form.saving == Some(number)) else {
            return;
        };
        let (provider, remove) = (form.provider, form.remove);
        let told = match done {
            Ok(()) => {
                if form.enable && !remove {
                    self.dictation.enable = Some((Way::Cloud(provider), form.was.clone()));
                }
                self.dictation.key_form = None;
                let done = if remove { "removed" } else { "saved" };
                let company = provider.name();
                (!looked_at)
                    .then(|| Notice::success(format!("{company} key {done} on {environment}.")))
            }
            Err(why) => {
                let words = failed(provider, &environment, remove, why);
                form.saving = None;
                if looked_at {
                    form.error = Some(words);
                    None
                } else {
                    self.dictation.key_form = None;
                    Some(Notice::error(words))
                }
            }
        };
        // The app says it on the screen that is shown, whichever server that is of.
        self.dictation.told.extend(told);
        // Which keys there are is read again: a change with no answer may have been made.
        self.ask_voice_again();
        // Reading aloud uses the same keys.
        self.ask_reader_catalog();
    }

    /// The provider that was just given its key, which dictation goes to from now on: not over a
    /// choice made since, and not while something is recorded.
    pub(crate) fn take_voice_enable(&mut self) -> Option<Way> {
        let (way, was) = self.dictation.enable.take()?;
        (self.voice_view() == was && self.dictation.run.is_none()).then_some(way)
    }

    /// A settings page that is not looked at holds nothing of a key. True when something went.
    pub(super) fn forget_typed_key(&mut self) -> bool {
        if self.voice_looked_at() {
            return false;
        }
        let words = self.wipe_words();
        self.wipe_key_form() || words
    }

    /// Lets go of the dialog; of one whose answer is still to come, of what was typed only.
    pub(super) fn wipe_key_form(&mut self) -> bool {
        let Some(form) = &mut self.dictation.key_form else {
            return false;
        };
        if form.saving.is_none() {
            self.dictation.key_form = None;
            return true;
        }
        let typed = !form.field.text.is_empty();
        form.field = TextEdit::new("").secure();
        typed
    }

    /// The server's screen is replaced: what a save was waiting for will not be heard.
    pub(super) fn key_left_behind(old: &mut Self) -> Option<String> {
        let form = old.dictation.key_form.take()?;
        form.saving.map(|_| {
            failed(
                form.provider,
                &old.environment,
                form.remove,
                KeyFailure::Lost,
            )
        })
    }
}

impl App {
    /// Says on the screen that is shown what came of a key on any server.
    pub(crate) fn tell_keys(&mut self) -> bool {
        // While none is shown (another one is being paired) it waits for one that is.
        if self.main_mut().is_none() {
            return false;
        }
        let mut told = Vec::new();
        for main in self.machines.every_parked() {
            told.append(&mut main.dictation.told);
        }
        let Some(main) = self.main_mut() else {
            return false;
        };
        told.append(&mut main.dictation.told);
        let any = !told.is_empty();
        for notice in told {
            main.notify(notice);
        }
        any
    }
}
