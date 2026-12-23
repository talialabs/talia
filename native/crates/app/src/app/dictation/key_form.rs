//! The provider keys on Settings → Voice: the dialog in which one is typed or removed. What is
//! typed is held only while the dialog is open, and only the server keeps it.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Action;
use talia_native_client::dictation::{ApiKey, Ask, Capabilities, NO_ANSWER, Provider, Way};

use crate::app::Main;
use crate::app::notices::Notice;
use crate::app::settings::Page;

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
        let saved = self.dictation.offer.as_ref();
        let saved = saved.is_some_and(|offer| offer.keys.contains(&provider));
        self.dictation.key_form = Some(KeyForm {
            provider,
            field: TextEdit::new(""),
            remove,
            enable: !saved,
            saving: None,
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
        let Some(form) = &mut self.dictation.key_form else {
            return;
        };
        if !form.ready() {
            return;
        }
        let key = if form.remove {
            None
        } else {
            ApiKey::read(&form.field.text)
        };
        form.saving = Some(number);
        form.error = None;
        let provider = form.provider;
        self.act(Action::Voice(Ask::Key {
            number,
            provider,
            key,
        }));
    }

    pub(super) fn key_saved(&mut self, number: u64, done: Result<(), String>) {
        let form = self.dictation.key_form.as_mut();
        let Some(form) = form.filter(|form| form.saving == Some(number)) else {
            return;
        };
        match done {
            Ok(()) => {
                if form.enable && !form.remove {
                    self.dictation.enable = Some(Way::Cloud(form.provider));
                }
                self.dictation.key_form = None;
            }
            Err(why) => {
                form.saving = None;
                form.error = Some(why.clone());
                // The dialog was left meanwhile: it is said all the same.
                if self.settings_page() != Some(Page::Voice) {
                    self.dictation.key_form = None;
                    self.notify(Notice::error(why));
                }
            }
        }
        // Which keys there are is read again: a change with no answer may have been made.
        self.ask_voice_again();
    }

    /// The provider that was just given its key, which dictation goes to from now on.
    pub(crate) fn take_voice_enable(&mut self) -> Option<Way> {
        self.dictation.enable.take()
    }

    /// A settings page that is not looked at holds nothing of a key. True when something went.
    pub(super) fn forget_typed_key(&mut self) -> bool {
        if self.settings_page() == Some(Page::Voice) {
            return false;
        }
        let Some(form) = &mut self.dictation.key_form else {
            return false;
        };
        if form.saving.is_none() {
            self.dictation.key_form = None;
            return true;
        }
        // The answer is still to come.
        let typed = !form.field.text.is_empty();
        form.field = TextEdit::new("");
        typed
    }

    /// The server's screen is replaced: what a save was waiting for will not be heard.
    pub(super) fn key_left_behind(old: &mut Self) -> Option<&'static str> {
        let form = old.dictation.key_form.take()?;
        form.saving.map(|_| NO_ANSWER)
    }
}
