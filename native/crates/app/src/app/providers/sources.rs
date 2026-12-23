//! A variable read from a secret provider (the web app's `SecretSourceInput`): picking the
//! provider, typing the path, and asking whether it resolves. A provider that is picked applies
//! once a path for it is committed.

use rune::TextEdit;
use talia_native_client::providers::{self, Reference};

use super::{Main, Scope, Text, env_of, secret};

/// Which field a source is picked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceAt {
    /// One the driver asks for by name, by its place.
    Env(usize),
    Row(u64),
    /// A secret field of a driver's configuration.
    Config(Scope, &'static str),
    /// The token of a host on the source control page.
    Forge,
    /// The key of a source of usage that is being added.
    UsageKey,
    /// The API key in the form of a text generator.
    Generator,
    /// The key in the dialog of an Expo or Simlock host.
    Device,
}

/// Whether a committed reference resolves, as the server was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    Checking,
    Resolved,
    Failed(String),
}

/// What stands beside a variable that can be read from a secret provider.
pub struct SourceDraft {
    /// A provider that was picked and has no path yet.
    pub picked: Option<String>,
    pub reference: TextEdit,
    /// What is in the field was not taken.
    pub invalid: bool,
}

fn path_of(committed: Option<&Reference>) -> &str {
    committed.map_or("", |one| &one.reference)
}

impl SourceDraft {
    pub(crate) fn new(committed: Option<&Reference>) -> Self {
        Self {
            picked: None,
            reference: TextEdit::new(path_of(committed)),
            invalid: false,
        }
    }

    /// The provider the variable shows: none for a value of its own.
    #[must_use]
    pub fn provider<'a>(&'a self, committed: Option<&'a Reference>) -> Option<&'a str> {
        let committed = committed.map(|one| one.provider.as_str());
        self.picked.as_deref().or(committed)
    }

    /// Takes a reference that changed, unless somebody is typing one.
    pub(crate) fn reseed(&mut self, before: Option<&Reference>, now: Option<&Reference>) {
        let typing = self.picked.is_some() || self.reference.text != path_of(before);
        if !typing && self.reference.text != path_of(now) {
            self.reference = TextEdit::new(path_of(now));
        }
    }

    /// Picks `provider`; none is a value typed here.
    pub(crate) fn pick(&mut self, provider: Option<String>, committed: Option<&Reference>) {
        self.invalid = false;
        let own = committed.map(|one| &one.provider) == provider.as_ref();
        let path = if own { path_of(committed) } else { "" };
        self.reference = TextEdit::new(path);
        self.picked = provider.filter(|_| !own);
    }

    /// Takes what is in the field: the new reference of the variable, none inside to take it away.
    /// None when nothing changes.
    pub(crate) fn take(
        &mut self,
        known: bool,
        committed: Option<&Reference>,
    ) -> Option<Option<Reference>> {
        let provider = self.provider(committed)?.to_owned();
        if self.reference.text.trim().is_empty() {
            self.invalid = false;
            return (self.picked.is_none() && committed.is_some()).then_some(None);
        }
        let read = providers::parse(known, &provider, &self.reference.text);
        self.invalid = read.is_none();
        let read = read?;
        self.picked = None;
        self.reference = TextEdit::new(read.reference.clone());
        (committed != Some(&read)).then_some(Some(read))
    }
}

impl Main {
    /// Whether the check of a reference was asked for, and what came of it.
    #[must_use]
    pub fn secret_check(&self, reference: &Reference) -> Option<&Check> {
        let key = (reference.provider.clone(), reference.reference.clone());
        self.providers.checks.get(&key)
    }

    #[must_use]
    pub fn open_source(&self) -> Option<SourceAt> {
        self.providers.open_source
    }

    pub fn toggle_source(&mut self, at: SourceAt) {
        let state = &mut self.providers;
        state.open_select = None;
        state.open_source = (state.open_source != Some(at)).then_some(at);
    }

    /// The draft of one field and the reference it has committed.
    fn source_at(&mut self, at: SourceAt) -> Option<(&mut SourceDraft, Option<Reference>)> {
        if at == SourceAt::Forge {
            return self.forge_source();
        }
        if at == SourceAt::UsageKey {
            return self.usage_key_source();
        }
        if at == SourceAt::Generator {
            return self.generator_source();
        }
        if at == SourceAt::Device {
            return self.device_source();
        }
        if let SourceAt::Config(Scope::Add, key) = at {
            let adding = self.providers.adding.as_mut()?;
            return adding.draft_mut()?.source_mut(key);
        }
        let editor = self.providers.editor.as_ref()?;
        let entry = self.composing(&editor.instance, &editor.driver);
        let editor = self.providers.editor.as_mut()?;
        match at {
            SourceAt::Env(at) => {
                let field = env_of(&editor.driver).get(at)?;
                let committed = providers::variable(&entry, field.name).and_then(|one| one.from);
                Some((editor.env_sources.get_mut(at)?, committed))
            }
            SourceAt::Row(id) => {
                let row = editor.rows.iter_mut().find(|one| one.id == id)?;
                let committed = row.from.clone();
                Some((&mut row.source, committed))
            }
            SourceAt::Config(_, key) => {
                let committed = providers::config_reference(&entry, key);
                let one = editor
                    .config_sources
                    .iter_mut()
                    .find(|(one, _)| *one == key);
                Some((&mut one?.1, committed))
            }
            SourceAt::Forge | SourceAt::UsageKey | SourceAt::Generator | SourceAt::Device => None,
        }
    }

    /// The select beside a field. "Value" takes a reference away at once.
    pub fn choose_variable_source(&mut self, at: SourceAt, provider: Option<String>) {
        self.providers.open_source = None;
        let Some((source, committed)) = self.source_at(at) else {
            return;
        };
        let value = provider.is_none();
        source.pick(provider, committed.as_ref());
        // What was typed as a secret and not saved is not kept behind another field.
        self.clear_typed(at);
        if value && committed.is_some() {
            self.set_reference(at, None);
        }
    }

    fn clear_typed(&mut self, at: SourceAt) {
        match at {
            SourceAt::Env(at) => {
                let editor = self.providers.editor.as_mut();
                if let Some(edit) = editor.and_then(|one| one.env.get_mut(at)) {
                    *edit = secret();
                }
            }
            SourceAt::Row(id) => {
                let editor = self.providers.editor.as_mut();
                let row = editor.and_then(|one| one.rows.iter_mut().find(|one| one.id == id));
                if let Some(row) = row.filter(|row| row.sensitive) {
                    row.value = secret();
                }
            }
            SourceAt::Config(scope, key) => {
                if let Some(edit) = self.provider_text_mut(scope, Text::Config(key)) {
                    *edit = secret();
                }
            }
            SourceAt::Forge => {
                if let Some(edit) = self.tracker_token_mut() {
                    *edit = secret();
                }
            }
            SourceAt::UsageKey => {
                let field = super::super::usage_sources::Field::Key;
                if let Some(edit) = self.usage_source_mut(field) {
                    *edit = secret();
                }
            }
            SourceAt::Generator => self.clear_generator_key(),
            SourceAt::Device => self.clear_device_key(),
        }
    }

    /// Return in the field of a path, or leaving it.
    pub fn commit_reference(&mut self, at: SourceAt) {
        let sources = providers::sources(self.server_config().value());
        let Some((source, committed)) = self.source_at(at) else {
            return;
        };
        let provider = source.provider(committed.as_ref());
        let known = sources.iter().any(|one| Some(one.id.as_str()) == provider);
        if let Some(reference) = source.take(known, committed.as_ref()) {
            self.set_reference(at, reference);
        }
    }

    fn set_reference(&mut self, at: SourceAt, reference: Option<Reference>) {
        match at {
            SourceAt::Env(at) => self.edit_shown(|entry, editor| {
                if let Some(field) = env_of(&editor.driver).get(at) {
                    providers::set_reference(entry, field, reference.as_ref());
                }
            }),
            SourceAt::Row(id) => {
                let editor = self.providers.editor.as_mut();
                let row = editor.and_then(|one| one.rows.iter_mut().find(|one| one.id == id));
                if let Some(row) = row {
                    row.from = reference;
                    row.sensitive = true;
                    // A bad name holds it back; the row keeps it until the name is good.
                    self.save_variables();
                }
            }
            SourceAt::Config(Scope::Detail, key) => self.edit_shown(|entry, _| {
                providers::set_config_reference(entry, key, reference.as_ref());
            }),
            SourceAt::Config(Scope::Add, key) => {
                let adding = self.providers.adding.as_mut();
                if let Some(draft) = adding.and_then(|one| one.draft_mut()) {
                    draft.set_reference(key, reference);
                }
            }
            SourceAt::Forge => self.set_forge_source(reference),
            SourceAt::UsageKey => self.set_usage_key_source(reference),
            SourceAt::Generator => self.set_generator_source(reference),
            SourceAt::Device => self.set_device_source(reference),
        }
    }

    pub fn check_secret(&mut self, reference: &Reference) {
        let key = (reference.provider.clone(), reference.reference.clone());
        self.providers.checks.insert(key.clone(), Check::Checking);
        self.call(providers::check(reference), move |main, answer| {
            let said = match answer {
                Ok(answer) => providers::failure(&answer).map_or(Check::Resolved, Check::Failed),
                Err(_) => Check::Failed("Could not reach the server".to_owned()),
            };
            let one = main.providers.checks.get_mut(&key);
            if let Some(one) = one.filter(|one| **one == Check::Checking) {
                *one = said;
            }
        });
    }
}
