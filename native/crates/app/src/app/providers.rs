//! Providers: several accounts, keys and variables, models, installing and updating: the state,
//! and what changes it. So far: the fields of the shown instance, the wizard that adds one and the
//! question before one is removed.
//!
//! A secret lives only in its field (a secure `TextEdit`) and in the request that carries it; the
//! field is emptied as the request leaves. Nothing here is `Debug`.

use std::collections::HashMap;

use rune::TextEdit;
use rune_kit::Hsv;
use serde_json::{Map, Value};
use talia_native_client::providers::{self, Control, Driver, Field, Row, Variable};
use talia_native_client::settings::{self, UPDATE};
use talia_native_client::{Call, Refusal};

use super::Main;
use super::notices::Notice;
use super::settings::Page;

type Entry = Map<String, Value>;

/// Which fields: those of the shown instance, or the wizard's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Detail,
    Add,
}

/// A text field of either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Text {
    /// The display name; in the wizard, the label.
    Name,
    /// The wizard's instance id.
    Id,
    Hex,
    Config(&'static str),
    /// A variable the driver asks for by name, by its place.
    Env(usize),
    RowName(u64),
    RowValue(u64),
}

/// The accent colour and its picker.
pub struct Colour {
    /// Empty is none.
    pub value: String,
    pub open: bool,
    pub hsv: Hsv,
    pub hex: TextEdit,
}

/// What the web app's picker starts on.
const FALLBACK: &str = "#2563eb";

impl Colour {
    fn new(value: &str) -> Self {
        let value = providers::accent(value).unwrap_or_default().to_owned();
        let shown = if value.is_empty() { FALLBACK } else { &value };
        let hsv = Hsv::from_hex(shown).unwrap_or_default();
        Self {
            hex: TextEdit::new(shown),
            open: false,
            hsv,
            value,
        }
    }

    fn take(&mut self, value: &str) {
        let open = self.open;
        *self = Self::new(value);
        self.open = open;
    }
}

fn secret() -> TextEdit {
    TextEdit::new("").secure()
}

fn edit_for(field: &Field, value: &str) -> TextEdit {
    if field.control == Control::Secret {
        secret()
    } else {
        TextEdit::new(value)
    }
}

/// One row of the variables.
pub struct RowDraft {
    pub id: u64,
    pub saved: Option<Variable>,
    pub name: TextEdit,
    pub value: TextEdit,
    pub sensitive: bool,
}

impl RowDraft {
    fn saved(id: u64, variable: Variable) -> Self {
        let value = if variable.sensitive {
            secret()
        } else {
            TextEdit::new(variable.value.clone())
        };
        Self {
            id,
            name: TextEdit::new(variable.name.clone()),
            value,
            sensitive: variable.sensitive,
            saved: Some(variable),
        }
    }

    /// Whether the row holds back every edit of the variables.
    #[must_use]
    pub fn blocks(&self) -> bool {
        providers::blocks(&self.row())
    }

    fn row(&self) -> Row {
        let typed = !self.value.text.is_empty();
        let kept = self.saved.is_some() && self.sensitive && !typed;
        let referenced = self.saved.as_ref().is_some_and(|one| one.from.is_some());
        Row {
            saved: self.saved.as_ref().map(|one| one.name.clone()),
            name: self.name.text.clone(),
            value: (!kept && !referenced).then(|| self.value.text.clone()),
            sensitive: self.sensitive,
        }
    }
}

/// The fields of the instance that is shown.
pub struct Editor {
    pub instance: String,
    pub driver: String,
    /// The entry the fields stand for.
    seen: Entry,
    pub name: TextEdit,
    pub colour: Colour,
    pub fields: Vec<(&'static str, TextEdit)>,
    pub env: Vec<TextEdit>,
    pub rows: Vec<RowDraft>,
}

fn env_of(driver: &str) -> &'static [providers::EnvField] {
    providers::driver(driver).map_or(&[], |one| one.env)
}

fn fields_of(driver: &str) -> &'static [Field] {
    providers::driver(driver).map_or(&[], |one| one.fields)
}

fn text_of<'a>(entry: &'a Entry, key: &str) -> &'a str {
    entry.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl Editor {
    fn new(instance: String, driver: String, entry: Entry, rows: &mut u64) -> Self {
        let mut editor = Self {
            name: TextEdit::new(text_of(&entry, "displayName")),
            colour: Colour::new(text_of(&entry, "accentColor")),
            fields: fields_of(&driver)
                .iter()
                .map(|field| {
                    let value = providers::config_value(&entry, field.key);
                    (field.key, edit_for(field, value))
                })
                .collect(),
            env: env_of(&driver).iter().map(|_| secret()).collect(),
            rows: Vec::new(),
            seen: Entry::new(),
            instance,
            driver,
        };
        editor.variables_of(&entry, rows);
        editor.seen = entry;
        editor
    }

    /// Takes what changed elsewhere, and leaves what somebody is typing.
    fn reseed(&mut self, entry: Entry, rows: &mut u64) {
        if self.seen == entry {
            return;
        }
        if self.name.text == text_of(&self.seen, "displayName") {
            let name = text_of(&entry, "displayName");
            if self.name.text != name {
                self.name = TextEdit::new(name);
            }
        }
        let colour = text_of(&entry, "accentColor");
        if colour != self.colour.value {
            self.colour.take(colour);
        }
        for field in fields_of(&self.driver) {
            let before = providers::config_value(&self.seen, field.key);
            let now = providers::config_value(&entry, field.key);
            let edit = self.fields.iter_mut().find(|(key, _)| *key == field.key);
            if let Some((_, edit)) = edit
                && field.control != Control::Secret
                && edit.text == before
                && before != now
            {
                *edit = TextEdit::new(now);
            }
        }
        self.variables_of(&entry, rows);
        self.seen = entry;
    }

    fn variables_of(&mut self, entry: &Entry, ids: &mut u64) {
        let mut old = std::mem::take(&mut self.rows);
        for variable in providers::variables(entry, env_of(&self.driver)) {
            let at = old.iter().position(|row| match &row.saved {
                Some(saved) => saved.name == variable.name,
                None => row.name.text.trim() == variable.name,
            });
            let Some(at) = at else {
                *ids += 1;
                self.rows.push(RowDraft::saved(*ids, variable));
                continue;
            };
            let before = old.remove(at);
            let mut row = RowDraft::saved(before.id, variable);
            // What is being typed stays.
            let was = before.saved.as_ref().map(|one| one.value.as_str());
            let typed = if row.sensitive {
                before.sensitive && !before.value.text.is_empty()
            } else {
                was.is_some_and(|was| was != before.value.text)
            };
            if typed {
                row.value = before.value;
            }
            self.rows.push(row);
        }
        // A row that was never saved stays; one that was removed elsewhere goes.
        self.rows
            .extend(old.into_iter().filter(|row| row.saved.is_none()));
    }
}

/// What the wizard holds for one driver.
pub struct Draft {
    pub label: TextEdit,
    pub id: TextEdit,
    /// The id was typed, and no longer follows the label.
    overridden: bool,
    pub colour: Colour,
    pub fields: Vec<(&'static str, TextEdit)>,
}

impl Draft {
    fn new(driver: &Driver) -> Self {
        Self {
            label: TextEdit::new(driver.label),
            id: TextEdit::new(""),
            overridden: false,
            colour: Colour::new(""),
            fields: driver
                .fields
                .iter()
                .map(|field| (field.key, edit_for(field, "")))
                .collect(),
        }
    }

    fn entry(&self, driver: &Driver) -> Entry {
        let values: Vec<_> = driver
            .fields
            .iter()
            .filter_map(|field| {
                let edit = self.fields.iter().find(|(key, _)| *key == field.key)?;
                Some((field, edit.1.text.clone()))
            })
            .collect();
        providers::new_entry(driver, &self.label.text, &self.colour.value, &values)
    }
}

/// The wizard that adds a provider.
pub struct Adding {
    pub step: usize,
    pub driver: &'static str,
    pub more: bool,
    drafts: HashMap<&'static str, Draft>,
    /// Somebody tried to go on: what is wrong is said.
    pub attempted: bool,
    pub saving: bool,
}

impl Adding {
    #[must_use]
    pub fn driver(&self) -> &'static Driver {
        providers::driver(self.driver).unwrap_or(&providers::DRIVERS[0])
    }

    /// # Panics
    ///
    /// Never: every driver that can be chosen has a draft.
    #[must_use]
    pub fn draft(&self) -> &Draft {
        &self.drafts[self.driver]
    }

    fn draft_mut(&mut self) -> Option<&mut Draft> {
        self.drafts.get_mut(self.driver)
    }

    fn choose(&mut self, driver: &'static Driver) {
        self.driver = driver.kind;
        self.drafts
            .entry(driver.kind)
            .or_insert_with(|| Draft::new(driver));
        self.attempted = false;
    }

    /// The entry as far as it is filled in: which fields the driver offers depends on it.
    #[must_use]
    pub fn entry(&self) -> Entry {
        self.draft().entry(self.driver())
    }
}

/// The question before an instance is removed or a driver's own set back.
pub struct Asking {
    pub instance: String,
    pub reset: bool,
    pub title: String,
    pub said: String,
    shown: Option<f64>,
}

#[derive(Default)]
pub struct State {
    editor: Option<Editor>,
    adding: Option<Adding>,
    asking: Option<Asking>,
    /// Entries sent and not yet answered, without their secrets: the next change starts from them.
    ahead: HashMap<String, Entry>,
    unanswered: HashMap<String, u32>,
    /// A new instance whose sign-in opens as soon as the server lists it.
    sign_in_next: Option<String>,
    rows: u64,
    open_select: Option<(Scope, &'static str)>,
}

/// A press does not answer a question until a double click would be over, at the least this long.
const DOUBLE_CLICK: f64 = 0.4;

impl Main {
    #[must_use]
    pub fn provider_editor(&self) -> Option<&Editor> {
        self.providers.editor.as_ref()
    }

    #[must_use]
    pub fn adding_provider(&self) -> Option<&Adding> {
        self.providers.adding.as_ref()
    }

    #[must_use]
    pub fn asking_provider(&self) -> Option<&Asking> {
        self.providers.asking.as_ref()
    }

    #[must_use]
    pub fn open_select(&self) -> Option<(Scope, &'static str)> {
        self.providers.open_select
    }

    /// The entry of an instance with what is on its way to the server.
    #[must_use]
    pub fn provider_entry(&self, instance: &str, driver: &str) -> Entry {
        self.providers
            .ahead
            .get(instance)
            .cloned()
            .unwrap_or_else(|| providers::entry(self.server_config(), instance, driver))
    }

    /// Makes the fields those of the shown instance, and drops them when no provider is shown.
    pub(super) fn sync_providers(&mut self) {
        if self.settings_page() != Some(Page::Providers) {
            self.providers.editor = None;
            self.providers.adding = None;
            self.providers.asking = None;
            self.providers.sign_in_next = None;
            self.providers.open_select = None;
            return;
        }
        let picked = self.picked_provider();
        let all = settings::providers(self.server_config());
        let picked = picked.and_then(|id| all.into_iter().find(|one| one.instance == id));
        let Some(picked) = picked else {
            self.providers.editor = None;
            return;
        };
        let entry = self.provider_entry(&picked.instance, &picked.driver);
        let state = &mut self.providers;
        match &mut state.editor {
            Some(editor) if editor.instance == picked.instance => {
                editor.reseed(entry, &mut state.rows);
            }
            _ => {
                state.open_select = None;
                state.editor = Some(Editor::new(
                    picked.instance,
                    picked.driver,
                    entry,
                    &mut state.rows,
                ));
            }
        }
        let next = self.providers.sign_in_next.clone();
        if let Some(id) = next.filter(|id| self.sign_in_subject(id).is_some()) {
            self.providers.sign_in_next = None;
            self.open_sign_in(&id, false);
        }
    }

    /// The field `which` shows.
    #[must_use]
    pub fn provider_text(&self, scope: Scope, which: Text) -> Option<&TextEdit> {
        let named = |fields: &'_ Vec<(&'static str, TextEdit)>, key: &str| {
            fields.iter().position(|(one, _)| *one == key)
        };
        match scope {
            Scope::Detail => {
                let editor = self.providers.editor.as_ref()?;
                match which {
                    Text::Name => Some(&editor.name),
                    Text::Hex => Some(&editor.colour.hex),
                    Text::Config(key) => {
                        let at = named(&editor.fields, key)?;
                        Some(&editor.fields[at].1)
                    }
                    Text::Env(at) => editor.env.get(at),
                    Text::RowName(id) => editor
                        .rows
                        .iter()
                        .find(|one| one.id == id)
                        .map(|one| &one.name),
                    Text::RowValue(id) => editor
                        .rows
                        .iter()
                        .find(|one| one.id == id)
                        .map(|one| &one.value),
                    Text::Id => None,
                }
            }
            Scope::Add => {
                let draft = self.providers.adding.as_ref()?.draft();
                match which {
                    Text::Name => Some(&draft.label),
                    Text::Id => Some(&draft.id),
                    Text::Hex => Some(&draft.colour.hex),
                    Text::Config(key) => {
                        let at = named(&draft.fields, key)?;
                        Some(&draft.fields[at].1)
                    }
                    _ => None,
                }
            }
        }
    }

    pub fn provider_text_mut(&mut self, scope: Scope, which: Text) -> Option<&mut TextEdit> {
        match scope {
            Scope::Detail => {
                let editor = self.providers.editor.as_mut()?;
                match which {
                    Text::Name => Some(&mut editor.name),
                    Text::Hex => Some(&mut editor.colour.hex),
                    Text::Config(key) => editor
                        .fields
                        .iter_mut()
                        .find(|(one, _)| *one == key)
                        .map(|one| &mut one.1),
                    Text::Env(at) => editor.env.get_mut(at),
                    Text::RowName(id) => editor
                        .rows
                        .iter_mut()
                        .find(|one| one.id == id)
                        .map(|one| &mut one.name),
                    Text::RowValue(id) => editor
                        .rows
                        .iter_mut()
                        .find(|one| one.id == id)
                        .map(|one| &mut one.value),
                    Text::Id => None,
                }
            }
            Scope::Add => {
                let draft = self.providers.adding.as_mut()?.draft_mut()?;
                match which {
                    Text::Name => Some(&mut draft.label),
                    Text::Id => Some(&mut draft.id),
                    Text::Hex => Some(&mut draft.colour.hex),
                    Text::Config(key) => draft
                        .fields
                        .iter_mut()
                        .find(|(one, _)| *one == key)
                        .map(|one| &mut one.1),
                    _ => None,
                }
            }
        }
    }

    // The shown instance.

    /// Sends the whole entry of an instance. `failed` is what is said when the server refuses.
    fn save_entry(&mut self, instance: &str, entry: Entry, failed: &'static str) {
        if entry == self.provider_entry(instance, text_of(&entry, "driver")) {
            return;
        }
        let secrets = providers::typed_secrets(&entry);
        let state = &mut self.providers;
        state
            .ahead
            .insert(instance.to_owned(), providers::redacted(&entry));
        *state.unanswered.entry(instance.to_owned()).or_default() += 1;
        let payload = providers::upsert(instance, entry);
        let instance = instance.to_owned();
        self.settings_trying();
        self.call(
            Call::change(UPDATE, payload).private(),
            move |main, answer| {
                main.entry_answered(&instance);
                main.provider_changed(answer, failed, &secrets);
            },
        );
        self.sync_providers();
    }

    fn entry_answered(&mut self, instance: &str) {
        let state = &mut self.providers;
        if let Some(count) = state.unanswered.get_mut(instance) {
            *count -= 1;
            if *count == 0 {
                state.unanswered.remove(instance);
                state.ahead.remove(instance);
            }
        }
    }

    fn provider_changed(
        &mut self,
        answer: Result<Value, Refusal>,
        failed: &str,
        secrets: &[String],
    ) -> bool {
        let done = match answer {
            Ok(saved) => {
                self.settings_saved(saved);
                true
            }
            Err(refusal) => {
                let words = providers::refusal_words(&refusal.text, secrets);
                self.notify(Notice::error(failed).text(words));
                false
            }
        };
        self.sync_providers();
        done
    }

    /// Changes the shown instance's entry.
    fn edit_shown(&mut self, edit: impl FnOnce(&mut Entry, &mut Editor)) {
        let Some(mut editor) = self.providers.editor.take() else {
            return;
        };
        let mut entry = self.provider_entry(&editor.instance, &editor.driver);
        edit(&mut entry, &mut editor);
        let instance = editor.instance.clone();
        self.providers.editor = Some(editor);
        self.save_entry(&instance, entry, "Could not update provider instance");
    }

    pub fn commit_provider_name(&mut self) {
        self.edit_shown(|entry, editor| providers::set_name(entry, &editor.name.text));
    }

    /// The picker changed the colour, in either place.
    pub fn colour_moved(&mut self, scope: Scope, hsv: Hsv) {
        if let Some(colour) = self.colour_mut(scope) {
            colour.hsv = hsv;
        }
    }

    fn colour_mut(&mut self, scope: Scope) -> Option<&mut Colour> {
        match scope {
            Scope::Detail => self.providers.editor.as_mut().map(|one| &mut one.colour),
            Scope::Add => {
                let adding = self.providers.adding.as_mut()?;
                adding.draft_mut().map(|one| &mut one.colour)
            }
        }
    }

    /// The colour that was picked, or none.
    pub fn commit_colour(&mut self, scope: Scope, value: Option<Hsv>) {
        let value = value.map(|hsv| hsv.hex()).unwrap_or_default();
        let value = providers::accent(&value).unwrap_or_default().to_owned();
        if let Some(colour) = self.colour_mut(scope) {
            colour.take(&value);
        }
        if scope == Scope::Detail {
            self.edit_shown(|entry, _| {
                providers::set_accent(entry, &value);
            });
        }
    }

    pub fn toggle_colour(&mut self, scope: Scope) {
        if let Some(colour) = self.colour_mut(scope) {
            colour.open = !colour.open;
        }
    }

    /// Saves one field of the configuration. A secret is sent only when something was typed, and
    /// its field is emptied.
    pub fn commit_config(&mut self, key: &'static str) {
        self.edit_shown(|entry, editor| {
            let field = fields_of(&editor.driver).iter().find(|one| one.key == key);
            let edit = editor.fields.iter_mut().find(|(one, _)| *one == key);
            let Some((field, (_, edit))) = field.zip(edit) else {
                return;
            };
            if field.control != Control::Secret {
                providers::set_field(entry, field, &edit.text);
            } else if !edit.text.trim().is_empty() {
                providers::set_field(entry, field, &std::mem::replace(edit, secret()).text);
            }
        });
    }

    pub fn clear_config(&mut self, key: &'static str) {
        self.edit_shown(|entry, editor| {
            let field = fields_of(&editor.driver).iter().find(|one| one.key == key);
            if let Some(field) = field {
                providers::set_field(entry, field, "");
            }
        });
    }

    pub fn toggle_select(&mut self, scope: Scope, key: &'static str) {
        let open = Some((scope, key));
        let state = &mut self.providers;
        state.open_select = if state.open_select == open {
            None
        } else {
            open
        };
    }

    pub fn choose_config(&mut self, scope: Scope, key: &'static str, value: &str) {
        self.providers.open_select = None;
        let value = value.to_owned();
        match scope {
            Scope::Detail => {
                if let Some(editor) = &mut self.providers.editor
                    && let Some((_, edit)) = editor.fields.iter_mut().find(|(one, _)| *one == key)
                {
                    *edit = TextEdit::new(value);
                }
                self.commit_config(key);
            }
            Scope::Add => {
                if let Some(edit) = self.provider_text_mut(Scope::Add, Text::Config(key)) {
                    *edit = TextEdit::new(value);
                }
            }
        }
    }

    /// Saves a variable the driver asks for by name; the field is emptied.
    pub fn commit_env(&mut self, at: usize) {
        self.edit_shown(|entry, editor| {
            let field = env_of(&editor.driver).get(at);
            let Some((field, edit)) = field.zip(editor.env.get_mut(at)) else {
                return;
            };
            if !edit.text.trim().is_empty() {
                providers::set_env(entry, field, &std::mem::replace(edit, secret()).text);
            }
        });
    }

    pub fn clear_env(&mut self, at: usize) {
        self.edit_shown(|entry, editor| {
            if let Some(field) = env_of(&editor.driver).get(at) {
                providers::set_env(entry, field, "");
            }
        });
    }

    pub fn add_variable(&mut self) {
        self.providers.rows += 1;
        let id = self.providers.rows;
        if let Some(editor) = &mut self.providers.editor {
            editor.rows.push(RowDraft {
                id,
                saved: None,
                name: TextEdit::new(""),
                value: secret(),
                sensitive: true,
            });
        }
    }

    /// Saves the variables; a row that cannot be saved holds all of them back.
    pub fn commit_variables(&mut self) {
        self.edit_shown(|entry, editor| {
            let rows: Vec<Row> = editor.rows.iter().map(RowDraft::row).collect();
            if !providers::set_variables(entry, env_of(&editor.driver), &rows) {
                return;
            }
            for row in &mut editor.rows {
                if row.sensitive {
                    row.value = secret();
                }
            }
        });
    }

    pub fn remove_variable(&mut self, id: u64) {
        if let Some(editor) = &mut self.providers.editor {
            editor.rows.retain(|one| one.id != id);
        }
        self.commit_variables();
    }

    pub fn toggle_sensitive(&mut self, id: u64) {
        if let Some(editor) = &mut self.providers.editor
            && let Some(row) = editor.rows.iter_mut().find(|one| one.id == id)
        {
            row.sensitive = !row.sensitive;
            row.value = if row.sensitive {
                let mut edit = secret();
                edit.insert(&row.value.text);
                edit
            } else {
                // What was typed masked is not shown by taking the mask off.
                TextEdit::new("")
            };
        }
        self.commit_variables();
    }

    // Removing.

    pub fn ask_remove_provider(&mut self, instance: &str, driver: &str, reset: bool) {
        let entry = self.provider_entry(instance, driver);
        let (title, said) = providers::removal_question(&entry, reset);
        self.providers.asking = Some(Asking {
            instance: instance.to_owned(),
            reset,
            title,
            said,
            shown: None,
        });
    }

    pub fn provider_question_shown(&mut self, clock: f64) {
        if let Some(asking) = &mut self.providers.asking {
            asking.shown = Some(clock);
        }
    }

    pub fn keep_provider(&mut self) {
        self.providers.asking = None;
    }

    pub fn remove_provider(&mut self, clock: f64, double_click: f64) {
        let shown = self.providers.asking.as_ref().and_then(|one| one.shown);
        if !shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK)) {
            return;
        }
        let Some(asking) = self.providers.asking.take() else {
            return;
        };
        let failed = if asking.reset {
            "Could not reset provider instance"
        } else {
            "Could not delete provider instance"
        };
        let payload = providers::remove(&asking.instance);
        self.settings_trying();
        self.call(Call::change(UPDATE, payload), move |main, answer| {
            let done = main.provider_changed(answer, failed, &[]);
            if done && !asking.reset && main.shown_provider() == Some(&asking.instance) {
                main.forget_provider();
                main.sync_providers();
            }
        });
    }

    // Adding.

    pub fn open_add_provider(&mut self) {
        let mut adding = Adding {
            step: 0,
            driver: providers::DRIVERS[0].kind,
            more: false,
            drafts: HashMap::new(),
            attempted: false,
            saving: false,
        };
        adding.choose(&providers::DRIVERS[0]);
        self.providers.open_select = None;
        self.providers.adding = Some(adding);
        self.follow_label();
    }

    pub fn close_add_provider(&mut self) {
        self.providers.adding = None;
        self.providers.open_select = None;
    }

    pub fn choose_driver(&mut self, driver: &'static Driver) {
        if let Some(adding) = &mut self.providers.adding {
            adding.choose(driver);
            self.follow_label();
        }
    }

    pub fn show_more_drivers(&mut self) {
        if let Some(adding) = &mut self.providers.adding {
            adding.more = !adding.more;
        }
    }

    /// The id that goes with the label, while nobody has typed one.
    pub fn follow_label(&mut self) {
        let taken = providers::taken(self.server_config());
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        let driver = adding.driver();
        if let Some(draft) = adding.draft_mut()
            && !draft.overridden
        {
            let id = providers::offered_id(driver, &draft.label.text, &taken);
            if draft.id.text != id {
                draft.id = TextEdit::new(id);
            }
        }
    }

    pub fn typed_id(&mut self) {
        if let Some(draft) = self.providers.adding.as_mut().and_then(Adding::draft_mut) {
            draft.overridden = true;
        }
    }

    /// What is wrong with the id in the wizard.
    #[must_use]
    pub fn new_id_error(&self) -> Option<String> {
        let adding = self.providers.adding.as_ref()?;
        let taken = providers::taken(self.server_config());
        providers::id_error(&adding.draft().id.text, &taken)
    }

    /// Goes to a step of the wizard; past the identity only with an id that can be used.
    pub fn go_to_step(&mut self, step: usize) {
        let wrong = self.new_id_error().is_some();
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        if adding.saving {
            return;
        }
        if wrong && adding.step <= 1 && step > 1 {
            adding.attempted = true;
            adding.step = 1;
        } else {
            adding.step = step.min(2);
        }
        self.providers.open_select = None;
    }

    /// Adds the instance. With `sign_in` its sign-in opens when the server lists it.
    pub fn add_provider(&mut self, sign_in: bool) {
        let wrong = self.new_id_error().is_some();
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        if adding.saving {
            return;
        }
        adding.attempted = true;
        if wrong {
            adding.step = 1;
            return;
        }
        adding.saving = true;
        let driver = adding.driver();
        let id = adding.draft().id.text.clone();
        let entry = adding.entry();
        // The secrets are in the entry now; their fields are emptied.
        if let Some(draft) = adding.draft_mut() {
            for field in driver.fields {
                if field.control == Control::Secret {
                    let edit = draft.fields.iter_mut().find(|(key, _)| *key == field.key);
                    if let Some((_, edit)) = edit {
                        *edit = secret();
                    }
                }
            }
        }
        let secrets = providers::typed_secrets(&entry);
        let payload = providers::create(&id, entry);
        self.settings_trying();
        self.call(
            Call::change(UPDATE, payload).private(),
            move |main, answer| {
                if !main.provider_changed(answer, "Could not add provider instance", &secrets) {
                    if let Some(adding) = &mut main.providers.adding {
                        adding.saving = false;
                    }
                    return;
                }
                main.providers.adding = None;
                if main.settings_page() == Some(Page::Providers) {
                    main.show_provider(&id);
                }
                if sign_in {
                    main.providers.sign_in_next = Some(id);
                    main.sync_providers();
                } else {
                    let said = format!("{} instance '{id}' was added.", driver.label);
                    main.notify(Notice::success("Provider instance added").text(said));
                }
            },
        );
    }
}
