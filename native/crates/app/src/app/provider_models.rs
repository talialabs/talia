//! The list of models of the shown provider instance: what is typed over it, and what changes it.
//! An added model is part of the instance's entry and is saved as its other fields are; what is
//! hidden, the order and the favourites are sent one wish at a time, and shown with what is still
//! on its way laid over what the server has.

use std::collections::BTreeMap;

use rune::TextEdit;
use serde_json::{Map, Value};
use talia_native_client::Call;
use talia_native_client::provider_models::{self as rules, Change, Model, Own, Preferences, Row};
use talia_native_client::settings::UPDATE;

use super::Main;
use super::model_editor::Editing;
use super::notices::Notice;

/// What is open over the list. It goes with the instance's fields.
#[derive(Default)]
pub struct Models {
    /// Each model switched since the page was opened: whether it was hidden before. It keeps its
    /// place in the list.
    pub held: BTreeMap<String, bool>,
    pub filter: TextEdit,
    pub adding: Option<NewModel>,
    /// The added model whose name and options are open.
    pub editing: Option<Editing>,
}

impl Models {
    /// Closes the field for a new model once the server has it, and lets it be typed in again
    /// when the server turned it down.
    pub(super) fn heard(&mut self, theirs: &Map<String, Value>, pending: bool) {
        if let Some(editing) = &mut self.editing
            && let Some(saving) = &editing.saving
        {
            if rules::own(theirs).contains(saving) {
                self.editing = None;
            } else if !pending {
                editing.saving = None;
            }
        }
        let Some(slug) = self.adding.as_ref().and_then(|one| one.saving.clone()) else {
            return;
        };
        if rules::own(theirs).iter().any(|one| one.slug == slug) {
            self.adding = None;
            self.filter = TextEdit::default();
        } else if !pending && let Some(adding) = &mut self.adding {
            adding.saving = None;
        }
    }
}

/// The field for a model that is being added.
#[derive(Default)]
pub struct NewModel {
    pub input: TextEdit,
    pub error: Option<String>,
    /// The id that was sent and is waited for.
    pub saving: Option<String>,
}

/// The wishes about lists that were sent and are not yet answered.
#[derive(Default)]
pub(super) struct Choices {
    sent: u64,
    out: Vec<(u64, String, Change)>,
}

impl Main {
    /// What is chosen about an instance's models: what the server has, and what is on its way.
    #[must_use]
    pub fn model_preferences(&self, instance: &str) -> Preferences {
        let mut all = Preferences::read(self.server_config().settings(), instance);
        let out = self.providers.models.out.iter();
        for (_, _, change) in out.filter(|(_, one, _)| one == instance) {
            all.apply(change);
        }
        all
    }

    /// The models of an instance, with those just added.
    #[must_use]
    pub fn instance_models(&self, instance: &str, driver: &str) -> Vec<Model> {
        let entry = self.provider_entry(instance, driver);
        rules::models(self.server_config(), instance, &entry)
    }

    /// The shown instance's models, what is chosen about them and the lines of the list.
    fn shown_models(&self) -> Option<(String, Vec<Model>, Preferences, Vec<Row>)> {
        let editor = self.provider_editor()?;
        let instance = editor.instance.clone();
        let models = self.instance_models(&instance, &editor.driver);
        let chosen = self.model_preferences(&instance);
        let rows = rules::rows(&models, &chosen, &editor.models.held);
        Some((instance, models, chosen, rows))
    }

    fn choose_models(&mut self, instance: &str, change: Change) {
        if !self.may_choose_models() {
            return;
        }
        let choices = &mut self.providers.models;
        choices.sent += 1;
        let number = choices.sent;
        let payload = change.payload(instance);
        let failed = match change {
            Change::Favourites(_) => "Favorites not saved",
            Change::Hidden(_) | Change::Order(_) => "Model preferences not saved",
        };
        choices.out.push((number, instance.to_owned(), change));
        self.settings_trying();
        self.call(Call::change(UPDATE, payload), move |main, answer| {
            main.providers.models.out.retain(|one| one.0 != number);
            match answer {
                Ok(saved) => main.settings_saved(saved),
                Err(refusal) => {
                    main.notify(Notice::error(failed).text(refusal.text));
                }
            }
        });
    }

    /// A session that may not manage providers may still choose with `settings:write`.
    #[must_use]
    pub fn may_choose_models(&self) -> bool {
        !self.providers_read_only() || self.may_write_settings()
    }

    /// The switch of a model: whether the model picker offers it.
    pub fn show_model(&mut self, slug: &str, shown: bool) {
        let Some((instance, _, chosen, _)) = self.shown_models() else {
            return;
        };
        let Some(change) = chosen.show(slug, shown) else {
            return;
        };
        if let Some(editor) = &mut self.providers.editor {
            // It was hidden exactly when it is now to be shown.
            editor.models.held.entry(slug.to_owned()).or_insert(shown);
        }
        self.choose_models(&instance, change);
    }

    pub fn star_model(&mut self, slug: &str) {
        if let Some((instance, _, chosen, _)) = self.shown_models() {
            self.choose_models(&instance, chosen.star(slug));
        }
    }

    pub fn order_model(&mut self, slug: &str, down: bool) {
        if let Some((instance, _, _, rows)) = self.shown_models()
            && let Some(change) = rules::moved(&rows, slug, down)
        {
            self.choose_models(&instance, change);
        }
    }

    /// "Enable all" or "Disable all". The list is grouped anew.
    pub fn show_all_models(&mut self) {
        let Some((instance, models, chosen, _)) = self.shown_models() else {
            return;
        };
        if let Some((_, change)) = rules::all_at_once(&models, &chosen) {
            if let Some(editor) = &mut self.providers.editor {
                editor.models.held.clear();
            }
            self.choose_models(&instance, change);
        }
    }

    pub fn start_adding_model(&mut self) {
        if self.providers_read_only() {
            return;
        }
        if let Some(editor) = &mut self.providers.editor
            && rules::takes_own(&editor.driver)
        {
            editor.models.adding.get_or_insert_default();
        }
    }

    /// Closes the field. What was sent stays sent.
    pub fn cancel_adding_model(&mut self) {
        if let Some(editor) = &mut self.providers.editor {
            editor.models.adding = None;
        }
    }

    /// The typed id changed: what was wrong with the last one no longer holds.
    pub fn typed_model(&mut self) {
        let form = self.providers.editor.as_mut();
        if let Some(form) = form.and_then(|one| one.models.adding.as_mut()) {
            form.error = None;
        }
    }

    /// Adds the typed model to the instance. The field stays until the server has it.
    pub fn add_model(&mut self) {
        if self.providers_read_only() {
            return;
        }
        let Some(editor) = self.provider_editor() else {
            return;
        };
        let form = editor.models.adding.as_ref();
        let Some(form) = form.filter(|one| one.saving.is_none()) else {
            return;
        };
        let typed = form.input.text.clone();
        let entry = self.composing(&editor.instance, &editor.driver);
        let models = rules::models(self.server_config(), &editor.instance, &entry);
        let checked = rules::checked(&typed, &models, &rules::own(&entry));
        match checked {
            Err(error) => {
                let form = self.providers.editor.as_mut();
                if let Some(form) = form.and_then(|one| one.models.adding.as_mut()) {
                    form.error = Some(error);
                }
            }
            Ok(slug) => self.edit_shown(|entry, editor| {
                let mut own = rules::own(entry);
                own.push(Own::new(&slug));
                rules::set_own(entry, &own);
                if let Some(form) = &mut editor.models.adding {
                    form.error = None;
                    form.saving = Some(slug);
                }
            }),
        }
    }

    /// Takes an added model away, with its place in the order and its star.
    pub fn remove_model(&mut self, slug: &str) {
        if self.providers_read_only() {
            return;
        }
        let Some(editor) = self.provider_editor() else {
            return;
        };
        let instance = editor.instance.clone();
        let entry = self.composing(&instance, &editor.driver);
        let mut own = rules::own(&entry);
        let before = own.len();
        own.retain(|one| one.slug != slug);
        if own.len() == before {
            return;
        }
        let changes = self.model_preferences(&instance).forget(slug);
        self.edit_shown(|entry, editor| {
            rules::set_own(entry, &own);
            if editor
                .models
                .editing
                .as_ref()
                .is_some_and(|one| one.slug == slug)
            {
                editor.models.editing = None;
            }
            if let Some(form) = &mut editor.models.adding {
                form.error = None;
            }
        });
        for change in changes {
            self.choose_models(&instance, change);
        }
    }
}
