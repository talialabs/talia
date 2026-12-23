//! The name and options of a model a person added, as they are being changed. One model of the
//! shown instance is open at a time; what is typed stays until it is saved or cancelled.

use rune::TextEdit;
use talia_native_client::model_editor::{self as rules, Choice, Descriptor, Draft};
use talia_native_client::provider_models::{self as models, Own};

use super::Main;

/// A text field of the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Name,
    OptionId(u64),
    OptionLabel(u64),
    ChoiceId(u64),
    ChoiceLabel(u64),
}

/// Which of its selects is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Copy,
    Id(u64),
    Type(u64),
}

/// The entry of the list of ids for one that is typed.
pub const CUSTOM: &str = "__custom__";

pub struct ChoiceRow {
    pub key: u64,
    pub id: TextEdit,
    pub label: TextEdit,
    pub default: bool,
    description: Option<String>,
}

pub struct OptionRow {
    pub key: u64,
    pub id: TextEdit,
    pub label: TextEdit,
    pub toggle: bool,
    pub choices: Vec<ChoiceRow>,
    on: Option<bool>,
    description: Option<String>,
}

pub struct Editing {
    pub slug: String,
    pub name: TextEdit,
    pub options: Vec<OptionRow>,
    pub error: Option<String>,
    pub open: Option<Open>,
    /// What was sent and is waited for. Any further change forgets it.
    pub(super) saving: Option<Own>,
    last: u64,
}

fn key(last: &mut u64) -> u64 {
    *last += 1;
    *last
}

impl ChoiceRow {
    fn new(one: &Choice, last: &mut u64) -> Self {
        Self {
            key: key(last),
            id: TextEdit::new(one.id.clone()),
            label: TextEdit::new(one.label.clone()),
            default: one.default,
            description: one.description.clone(),
        }
    }
}

impl OptionRow {
    fn new(one: &Descriptor, last: &mut u64) -> Self {
        Self {
            key: key(last),
            id: TextEdit::new(one.id.clone()),
            label: TextEdit::new(one.label.clone()),
            toggle: one.toggle,
            choices: one
                .choices
                .iter()
                .map(|one| ChoiceRow::new(one, last))
                .collect(),
            on: one.on,
            description: one.description.clone(),
        }
    }

    fn descriptor(&self) -> Descriptor {
        Descriptor {
            id: self.id.text.clone(),
            label: self.label.text.clone(),
            toggle: self.toggle,
            choices: self
                .choices
                .iter()
                .map(|one| Choice {
                    id: one.id.text.clone(),
                    label: one.label.text.clone(),
                    default: one.default,
                    description: one.description.clone(),
                })
                .collect(),
            on: self.on,
            description: self.description.clone(),
        }
    }
}

impl Editing {
    fn new(own: &Own) -> Self {
        let draft = Draft::of(own);
        let mut last = 0;
        Self {
            slug: own.slug.clone(),
            name: TextEdit::new(draft.name.clone()),
            options: draft
                .descriptors
                .iter()
                .map(|one| OptionRow::new(one, &mut last))
                .collect(),
            error: None,
            open: None,
            saving: None,
            last,
        }
    }

    fn draft(&self) -> Draft {
        Draft {
            name: self.name.text.clone(),
            descriptors: self.options.iter().map(OptionRow::descriptor).collect(),
        }
    }

    fn add(&mut self, one: &Descriptor) {
        let row = OptionRow::new(one, &mut self.last);
        self.options.push(row);
    }

    #[must_use]
    pub fn text(&self, part: Part) -> Option<&TextEdit> {
        let mut choices = self.options.iter().flat_map(|one| &one.choices);
        let option = |key: u64| self.options.iter().find(move |one| one.key == key);
        match part {
            Part::Name => Some(&self.name),
            Part::OptionId(key) => option(key).map(|one| &one.id),
            Part::OptionLabel(key) => option(key).map(|one| &one.label),
            Part::ChoiceId(key) => choices.find(|one| one.key == key).map(|one| &one.id),
            Part::ChoiceLabel(key) => choices.find(|one| one.key == key).map(|one| &one.label),
        }
    }

    pub(super) fn text_mut(&mut self, part: Part) -> Option<&mut TextEdit> {
        let options = &mut self.options;
        match part {
            Part::Name => Some(&mut self.name),
            Part::OptionId(key) => options
                .iter_mut()
                .find(|one| one.key == key)
                .map(|one| &mut one.id),
            Part::OptionLabel(key) => options
                .iter_mut()
                .find(|one| one.key == key)
                .map(|one| &mut one.label),
            Part::ChoiceId(key) => options
                .iter_mut()
                .flat_map(|one| &mut one.choices)
                .find(|one| one.key == key)
                .map(|one| &mut one.id),
            Part::ChoiceLabel(key) => options
                .iter_mut()
                .flat_map(|one| &mut one.choices)
                .find(|one| one.key == key)
                .map(|one| &mut one.label),
        }
    }
}

impl Main {
    fn model_editing(&mut self) -> Option<&mut Editing> {
        self.providers.editor.as_mut()?.models.editing.as_mut()
    }

    /// A change of anything but the name: what was said to be wrong may be mended.
    fn change_option(&mut self, change: impl FnOnce(&mut Editing)) {
        if let Some(editing) = self.model_editing() {
            editing.error = None;
            editing.saving = None;
            editing.open = None;
            change(editing);
        }
    }

    /// The pencil of an added model: opens its name and options, and closes them again.
    pub fn toggle_model_editor(&mut self, slug: &str) {
        if self.providers_read_only() {
            return;
        }
        let Some(editor) = &self.providers.editor else {
            return;
        };
        let entry = self.composing(&editor.instance, &editor.driver);
        let found = models::own(&entry).into_iter().find(|one| one.slug == slug);
        if let Some(editor) = &mut self.providers.editor {
            let open = editor.models.editing.as_ref();
            editor.models.editing = if open.is_some_and(|one| one.slug == slug) {
                None
            } else {
                found.as_ref().map(Editing::new)
            };
        }
    }

    pub fn close_model_editor(&mut self) {
        if let Some(editor) = &mut self.providers.editor {
            editor.models.editing = None;
        }
    }

    pub fn toggle_model_select(&mut self, which: Open) {
        if let Some(editing) = self.model_editing() {
            editing.open = (editing.open != Some(which)).then_some(which);
        }
    }

    pub fn close_model_select(&mut self) {
        if let Some(editing) = self.model_editing() {
            editing.open = None;
        }
    }

    /// A field of the editor was typed into.
    pub fn typed_model_option(&mut self, part: Part) {
        if let Some(editing) = self.model_editing() {
            editing.saving = None;
            if part != Part::Name {
                editing.error = None;
            }
        }
    }

    /// "Copy from…": the options of a model that came with the provider, in place of these.
    pub fn copy_model_options(&mut self, from: &str) {
        let Some(editor) = self.provider_editor() else {
            return;
        };
        let driver = editor.driver.clone();
        let all = self.instance_models(&editor.instance, &driver);
        let Some(model) = rules::copyable(&all).find(|one| one.slug == from) else {
            return;
        };
        let copied = rules::copied(model, &driver);
        self.change_option(|editing| {
            editing.options.clear();
            for one in &copied {
                editing.add(one);
            }
        });
    }

    /// An option id was chosen from the ready ones, or to be typed.
    pub fn choose_option_id(&mut self, option: u64, chosen: &str) {
        let Some(driver) = self.provider_editor().map(|one| one.driver.clone()) else {
            return;
        };
        let preset = rules::presets(&driver).iter().find(|one| one.id == chosen);
        self.change_option(|editing| {
            let Some(at) = editing.options.iter().position(|one| one.key == option) else {
                return;
            };
            if chosen == CUSTOM {
                editing.options[at].id = TextEdit::default();
            } else if let Some(preset) = preset {
                let mut row = OptionRow::new(&Descriptor::of(preset), &mut editing.last);
                row.key = option;
                editing.options[at] = row;
            }
        });
    }

    pub fn set_option_toggle(&mut self, option: u64, toggle: bool) {
        self.change_option(|editing| {
            if let Some(one) = editing.options.iter_mut().find(|one| one.key == option) {
                one.toggle = toggle;
            }
        });
    }

    /// A ready option by its id, or an empty one.
    pub fn add_model_option(&mut self, preset: Option<&str>) {
        let Some(driver) = self.provider_editor().map(|one| one.driver.clone()) else {
            return;
        };
        let one = match preset {
            None => Descriptor::default(),
            Some(id) => match rules::presets(&driver).iter().find(|one| one.id == id) {
                Some(preset) => Descriptor::of(preset),
                None => return,
            },
        };
        self.change_option(|editing| editing.add(&one));
    }

    pub fn remove_model_option(&mut self, option: u64) {
        self.change_option(|editing| editing.options.retain(|one| one.key != option));
    }

    pub fn add_model_choice(&mut self, option: u64) {
        self.change_option(|editing| {
            let row = ChoiceRow::new(&Choice::default(), &mut editing.last);
            if let Some(one) = editing.options.iter_mut().find(|one| one.key == option) {
                one.choices.push(row);
            }
        });
    }

    pub fn remove_model_choice(&mut self, choice: u64) {
        self.change_option(|editing| {
            for one in &mut editing.options {
                one.choices.retain(|one| one.key != choice);
            }
        });
    }

    /// The "Default" switch of a choice. At most one of an option is the default.
    pub fn default_model_choice(&mut self, choice: u64, default: bool) {
        self.change_option(|editing| {
            let of = editing
                .options
                .iter_mut()
                .find(|one| one.choices.iter().any(|one| one.key == choice));
            for one in of.into_iter().flat_map(|one| &mut one.choices) {
                if one.key == choice {
                    one.default = default;
                } else if default {
                    one.default = false;
                }
            }
        });
    }

    /// "Save". The editor stays until the server has the model as it is to be.
    pub fn save_edited_model(&mut self) {
        let Some(editor) = self.provider_editor() else {
            return;
        };
        let Some(editing) = &editor.models.editing else {
            return;
        };
        let draft = editing.draft();
        if let Some(problem) = draft.wrong() {
            if let Some(editing) = self.model_editing() {
                editing.error = Some(problem);
            }
            return;
        }
        let next = draft.model(&editing.slug);
        let mut own = models::own(&self.composing(&editor.instance, &editor.driver));
        let theirs = talia_native_client::providers::entry(
            self.server_config(),
            &editor.instance,
            &editor.driver,
        );
        let Some(at) = own.iter().position(|one| one.slug == next.slug) else {
            return self.close_model_editor();
        };
        if models::own(&theirs).contains(&next) && own[at] == next {
            return self.close_model_editor();
        }
        own[at] = next.clone();
        self.edit_shown(|entry, editor| {
            models::set_own(entry, &own);
            if let Some(editing) = &mut editor.models.editing {
                editing.error = None;
                editing.saving = Some(next);
            }
        });
    }
}
