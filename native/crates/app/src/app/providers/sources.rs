//! A variable read from a secret provider (the web app's `SecretSourceInput`): picking the
//! provider, typing the path, and asking whether it resolves. A provider that is picked applies
//! once a path for it is committed.

use rune::TextEdit;
use talia_native_client::providers::{self, Reference};

use super::{Editor, Main, env_of, secret};

/// Which variable a source is picked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceAt {
    /// One the driver asks for by name, by its place.
    Env(usize),
    Row(u64),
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
    pub(super) fn new(committed: Option<&Reference>) -> Self {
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
    pub(super) fn reseed(&mut self, before: Option<&Reference>, now: Option<&Reference>) {
        let typing = self.picked.is_some() || self.reference.text != path_of(before);
        if !typing && self.reference.text != path_of(now) {
            self.reference = TextEdit::new(path_of(now));
        }
    }

    /// Picks `provider`; none is a value typed here.
    fn pick(&mut self, provider: Option<String>, committed: Option<&Reference>) {
        self.invalid = false;
        let own = committed.map(|one| &one.provider) == provider.as_ref();
        let path = if own { path_of(committed) } else { "" };
        self.reference = TextEdit::new(path);
        self.picked = provider.filter(|_| !own);
    }

    /// Takes what is in the field: the new reference of the variable, none inside to take it away.
    /// None when nothing changes.
    fn take(&mut self, known: bool, committed: Option<&Reference>) -> Option<Option<Reference>> {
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

impl Editor {
    /// The draft and the committed reference of one variable.
    fn source_mut(
        &mut self,
        at: SourceAt,
        entry: &super::Entry,
    ) -> Option<(&mut SourceDraft, Option<Reference>)> {
        match at {
            SourceAt::Env(at) => {
                let field = env_of(&self.driver).get(at)?;
                let committed = providers::variable(entry, field.name).and_then(|one| one.from);
                Some((self.env_sources.get_mut(at)?, committed))
            }
            SourceAt::Row(id) => {
                let row = self.rows.iter_mut().find(|one| one.id == id)?;
                let committed = row.from.clone();
                Some((&mut row.source, committed))
            }
        }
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

    /// The select beside a variable. "Value" takes a reference away at once.
    pub fn choose_variable_source(&mut self, at: SourceAt, provider: Option<String>) {
        self.providers.open_source = None;
        let Some(editor) = &self.providers.editor else {
            return;
        };
        let entry = self.composing(&editor.instance, &editor.driver);
        let Some(editor) = &mut self.providers.editor else {
            return;
        };
        let Some((source, committed)) = editor.source_mut(at, &entry) else {
            return;
        };
        let value = provider.is_none();
        source.pick(provider, committed.as_ref());
        // What was typed as a secret and not saved is not kept behind another field.
        match at {
            SourceAt::Env(at) => {
                if let Some(edit) = editor.env.get_mut(at) {
                    *edit = secret();
                }
            }
            SourceAt::Row(id) => {
                let row = editor.rows.iter_mut().find(|one| one.id == id);
                if let Some(row) = row.filter(|row| row.sensitive) {
                    row.value = secret();
                }
            }
        }
        if value && committed.is_some() {
            self.set_reference(at, None);
        }
    }

    /// Return in the field of a path, or leaving it.
    pub fn commit_reference(&mut self, at: SourceAt) {
        let sources = providers::sources(self.server_config().value());
        let Some(editor) = &self.providers.editor else {
            return;
        };
        let entry = self.composing(&editor.instance, &editor.driver);
        let Some(editor) = &mut self.providers.editor else {
            return;
        };
        let Some((source, committed)) = editor.source_mut(at, &entry) else {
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
