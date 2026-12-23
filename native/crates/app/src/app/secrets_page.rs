//! The state of Settings, Secrets: the secret providers of the environment, and what changes them.
//! No secret is here: a provider is a name and an account.

use std::collections::HashSet;

use rune::TextEdit;
use talia_native_client::secrets_page::{self as rules, Draft, Issues, Provider};
use talia_native_client::{Call, attached::Source, usage};

use super::Main;
use super::settings::Page;

/// The dialog that adds a provider or edits one.
pub struct Editor {
    /// Which dialog an answer belongs to.
    session: u64,
    /// The provider being edited; none while one is added.
    pub editing: Option<String>,
    /// The name it was opened with, for the title.
    pub was: String,
    pub name: TextEdit,
    pub account: TextEdit,
    /// A save was asked for: what stops one is said from then on.
    attempted: bool,
    pub saving: bool,
    pub failure: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// Whether this session may change providers; none until the server has said.
    may_change: Option<bool>,
    checking: bool,
    /// The providers whose account is shown.
    revealed: HashSet<String>,
    editor: Option<Box<Editor>>,
    /// The provider that is asked about before it is removed.
    removal: Option<String>,
    last: u64,
}

impl Main {
    fn on_secrets_page(&self) -> bool {
        self.settings_page() == Some(Page::Secrets)
    }

    /// Whether this server has the page in the list at all.
    #[must_use]
    pub fn offers_secrets(&self) -> bool {
        rules::offered(self.server_config().value())
    }

    /// Asks what the page needs, forgets it all when the page goes, and closes a dialog whose
    /// provider is gone.
    pub(super) fn sync_secrets_page(&mut self) {
        if !self.on_secrets_page() {
            let last = self.secrets_page.last;
            self.secrets_page = State {
                last,
                ..State::default()
            };
            return;
        }
        if !self.server_config().loaded() {
            return;
        }
        let providers = self.secret_providers();
        let gone = |id: &String| !providers.iter().any(|one| &one.id == id);
        let page = &mut self.secrets_page;
        page.editor
            .take_if(|one| one.editing.as_ref().is_some_and(gone));
        page.removal.take_if(|id| gone(id));
        if page.may_change.is_none() && !page.checking {
            self.check_may_change_secrets();
        }
    }

    fn check_may_change_secrets(&mut self) {
        self.secrets_page.checking = true;
        self.get_file(
            Source::Own(usage::SESSION.to_owned()),
            |_| None,
            |main, file| {
                main.secrets_page.checking = false;
                // A check that failed says nothing: the next look at the page asks again.
                let may = file
                    .ok()
                    .and_then(|file| serde_json::from_slice(&file.bytes).ok())
                    .map(|session| usage::may_answer(&session));
                main.may_change_secrets(may);
            },
        );
    }

    /// What the server said this session may do. Scenes give their own.
    pub fn may_change_secrets(&mut self, may: Option<bool>) {
        if self.on_secrets_page() {
            self.secrets_page.may_change = may;
        }
    }

    /// Whether the page offers to change anything.
    #[must_use]
    pub fn changes_secrets(&self) -> bool {
        self.secrets_page.may_change == Some(true)
    }

    #[must_use]
    pub fn secret_providers(&self) -> Vec<Provider> {
        rules::providers(self.server_config().settings())
    }

    /// What reads from the provider, a name for each.
    #[must_use]
    pub fn secret_uses(&self, id: &str) -> Vec<String> {
        rules::uses(self.server_config().settings(), id)
    }

    #[must_use]
    pub fn secret_account_shown(&self, id: &str) -> bool {
        self.secrets_page.revealed.contains(id)
    }

    pub fn show_secret_account(&mut self, id: &str) {
        let revealed = &mut self.secrets_page.revealed;
        if !revealed.remove(id) {
            revealed.insert(id.to_owned());
        }
    }

    #[must_use]
    pub fn secret_editor(&self) -> Option<&Editor> {
        self.secrets_page.editor.as_deref()
    }

    pub fn secret_editor_mut(&mut self) -> Option<&mut Editor> {
        self.secrets_page.editor.as_deref_mut()
    }

    /// "Add provider", and "Edit" of the one with this id.
    pub fn open_secret_provider(&mut self, id: Option<&str>) {
        if !self.changes_secrets() {
            return;
        }
        let held = match id {
            Some(id) => {
                let found = self.secret_providers().into_iter().find(|one| one.id == id);
                let Some(found) = found.filter(|one| one.account.is_some()) else {
                    return;
                };
                Some(found)
            }
            None => None,
        };
        let held = held.as_ref();
        let name = held.map_or("", |one| one.label.as_str());
        let account = held.and_then(|one| one.account.as_deref()).unwrap_or("");
        self.secrets_page.last += 1;
        self.secrets_page.editor = Some(Box::new(Editor {
            session: self.secrets_page.last,
            editing: held.map(|one| one.id.clone()),
            was: name.to_owned(),
            name: TextEdit::new(name),
            account: TextEdit::new(account),
            attempted: false,
            saving: false,
            failure: None,
        }));
    }

    pub fn close_secret_provider(&mut self) {
        self.secrets_page.editor = None;
    }

    /// What is wrong with the dialog, once a save was asked for.
    #[must_use]
    pub fn secret_provider_issues(&self) -> Issues {
        let Some(editor) = self.secret_editor().filter(|one| one.attempted) else {
            return Issues::default();
        };
        let draft = Draft {
            name: &editor.name.text,
            account: &editor.account.text,
        };
        rules::entry(draft, &self.secret_providers(), editor.editing.as_deref())
            .err()
            .unwrap_or_default()
    }

    pub fn save_secret_provider(&mut self) {
        let providers = self.secret_providers();
        let may = self.changes_secrets();
        let Some(editor) = self.secret_editor_mut().filter(|one| may && !one.saving) else {
            return;
        };
        editor.attempted = true;
        let draft = Draft {
            name: &editor.name.text,
            account: &editor.account.text,
        };
        let Ok(entry) = rules::entry(draft, &providers, editor.editing.as_deref()) else {
            return;
        };
        editor.saving = true;
        editor.failure = None;
        let session = editor.session;
        self.clear_settings_problem();
        self.call(rules::save(&entry), move |main, answer| {
            let open = main
                .secret_editor_mut()
                .filter(|one| one.session == session);
            match answer {
                Ok(settings) => {
                    if open.is_some() {
                        main.close_secret_provider();
                    }
                    main.settings_saved(settings);
                }
                Err(refusal) => match open {
                    Some(editor) => {
                        editor.saving = false;
                        editor.failure = Some(refusal.text);
                    }
                    // The dialog was closed: the page says it.
                    None => main.settings_failed(refusal.text),
                },
            }
        });
    }

    #[must_use]
    pub fn secret_removal(&self) -> Option<&str> {
        self.secrets_page.removal.as_deref()
    }

    /// "Remove" of a row: asks first.
    pub fn ask_remove_secret_provider(&mut self, id: &str) {
        if self.changes_secrets() && self.secret_providers().iter().any(|one| one.id == id) {
            self.secrets_page.removal = Some(id.to_owned());
        }
    }

    pub fn keep_secret_provider(&mut self) {
        self.secrets_page.removal = None;
    }

    /// "Remove provider", of the question.
    pub fn remove_secret_provider(&mut self) {
        let Some(id) = self.secrets_page.removal.take() else {
            return;
        };
        self.clear_settings_problem();
        let call: Call = rules::remove(&id);
        self.call(call, |main, answer| match answer {
            Ok(settings) => main.settings_saved(settings),
            Err(refusal) => main.settings_failed(refusal.text),
        });
    }
}
