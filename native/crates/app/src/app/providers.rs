//! Providers: several accounts, keys and variables, models, installing and updating: the state,
//! and what changes it. So far: the fields of the shown instance, the wizard that adds one and the
//! question before one is removed.
//!
//! A secret lives only in its field (a secure `TextEdit`) and in the request that carries it; the
//! field is emptied as the request leaves. Nothing here is `Debug`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Duration;

use rune::TextEdit;
use rune_kit::Hsv;
use serde_json::{Map, Value};
use talia_native_client::acp_registry::{self, Agent};
use talia_native_client::connection::State as Connection;
use talia_native_client::providers::{self, Control, Driver, Field, Reference, Row, Variable};
use talia_native_client::settings::{self, UPDATE};
use talia_native_client::time::{Millis, age, age_changes_in, millis};
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::acp_registry::Registry;
use super::model_editor;
use super::notices::Notice;
use super::provider_models::{Choices, Models};
use super::settings::Page;
use super::{App, Main};

mod sources;
pub use sources::{Check, SourceAt, SourceDraft};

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
    /// What the list of models is filtered by, and the id of a model that is being added.
    ModelFilter,
    NewModel,
    /// A variable the driver asks for by name, by its place.
    Env(usize),
    RowName(u64),
    RowValue(u64),
    /// A field of an added model's name and options.
    Edited(model_editor::Part),
    /// The path of a secret provider, for either kind of variable.
    EnvRef(usize),
    RowRef(u64),
    /// An argument of a local command.
    Argument(u64),
    /// The same for a secret field of the configuration.
    ConfigRef(&'static str),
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
    /// As the entry that changes are made on has it, what is on its way included.
    pub saved: Option<Variable>,
    /// The server's settings have it.
    pub acked: bool,
    /// The server's settings keep a secret for it.
    pub stored: bool,
    pub name: TextEdit,
    pub value: TextEdit,
    pub sensitive: bool,
    /// Where the value is read from: `saved`'s, until another one is committed.
    pub from: Option<Reference>,
    pub source: SourceDraft,
}

impl RowDraft {
    fn saved(id: u64, variable: Variable, theirs: &[Variable]) -> Self {
        let theirs = theirs.iter().find(|one| one.name == variable.name);
        let value = if variable.sensitive {
            secret()
        } else {
            TextEdit::new(variable.value.clone())
        };
        Self {
            id,
            acked: theirs.is_some(),
            stored: theirs.is_some_and(|one| one.saved_secret),
            name: TextEdit::new(variable.name.clone()),
            value,
            sensitive: variable.sensitive,
            from: variable.from.clone(),
            source: SourceDraft::new(variable.from.as_ref()),
            saved: Some(variable),
        }
    }

    /// Whether the server has it or has been sent it, so that changing it asks the server.
    fn is_known(&self) -> bool {
        self.acked || self.saved.is_some()
    }

    /// Whether something stands typed in it that is not saved. A secret has its own rule.
    fn is_typed(&self) -> bool {
        let Some(saved) = &self.saved else {
            return !self.name.text.trim().is_empty();
        };
        let value = !self.sensitive && self.from.is_none() && self.value.text != saved.value;
        self.name.text != saved.name || value
    }

    /// Whether the row holds back every edit of the variables.
    #[must_use]
    pub fn blocks(&self) -> bool {
        providers::blocks(&self.row())
    }

    fn row(&self) -> Row {
        // A secret field that is empty keeps what there is, but not a reference that was dropped.
        let referenced = self.saved.as_ref().is_some_and(|one| one.from.is_some());
        let dropped = referenced && self.from.is_none();
        let kept = self.sensitive && self.value.text.is_empty() && !dropped;
        Row {
            saved: self.saved.as_ref().map(|one| one.name.clone()),
            name: self.name.text.clone(),
            value: (!kept && self.from.is_none()).then(|| self.value.text.clone()),
            from: self.from.clone(),
            sensitive: self.sensitive,
        }
    }
}

/// The fields of the instance that is shown.
pub struct Editor {
    pub instance: String,
    pub driver: String,
    /// The entry the fields stand for, and the server's own.
    seen: Entry,
    theirs: Entry,
    pub name: TextEdit,
    pub colour: Colour,
    pub fields: Vec<(&'static str, TextEdit)>,
    pub env: Vec<TextEdit>,
    pub env_sources: Vec<SourceDraft>,
    pub config_sources: Vec<(&'static str, SourceDraft)>,
    pub rows: Vec<RowDraft>,
    /// A local command's arguments, one to a row.
    pub arguments: Vec<(u64, TextEdit)>,
    /// What each of those rows held in the list it was last matched with, by the row's id.
    stood: BTreeMap<u64, String>,
    pub models: Models,
}

fn env_of(driver: &str) -> &'static [providers::EnvField] {
    providers::driver(driver).map_or(&[], |one| one.env)
}

fn fields_of(driver: &str) -> &'static [Field] {
    providers::driver(driver).map_or(&[], |one| one.fields)
}

/// The fields that say what the server runs. Escape leaves these as they were, and what stands half
/// typed in them goes only by Return or by leaving the field.
#[must_use]
pub fn is_run(key: &str) -> bool {
    ["binaryPath", "commandPath", "launchArgs", "agentId"].contains(&key)
}

fn secrets_of(driver: &str) -> impl Iterator<Item = &'static Field> {
    let fields = fields_of(driver).iter();
    fields.filter(|field| field.control == Control::Secret)
}

fn text_of<'a>(entry: &'a Entry, key: &str) -> &'a str {
    entry.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl Editor {
    fn new(instance: String, driver: String, entry: Entry, theirs: Entry, rows: &mut u64) -> Self {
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
            env_sources: env_of(&driver)
                .iter()
                .map(|field| {
                    let from = providers::variable(&entry, field.name).and_then(|one| one.from);
                    SourceDraft::new(from.as_ref())
                })
                .collect(),
            config_sources: secrets_of(&driver)
                .map(|field| {
                    let from = providers::config_reference(&entry, field.key);
                    (field.key, SourceDraft::new(from.as_ref()))
                })
                .collect(),
            rows: Vec::new(),
            arguments: Vec::new(),
            stood: BTreeMap::new(),
            models: Models::default(),
            seen: Entry::new(),
            theirs: Entry::new(),
            instance,
            driver,
        };
        editor.variables_of(&entry, &theirs, rows);
        editor.arguments_of(&providers::arguments(&entry), rows);
        editor.seen = entry;
        editor.theirs = theirs;
        editor
    }

    /// Takes what changed elsewhere, and leaves what somebody is typing.
    fn reseed(&mut self, entry: Entry, theirs: Entry, rows: &mut u64) {
        if self.seen == entry && self.theirs == theirs {
            return;
        }
        // A field that changes stays the same field: a new one would lose the caret.
        if self.name.text == text_of(&self.seen, "displayName") {
            let name = text_of(&entry, "displayName");
            if self.name.text != name {
                self.name.replace_text(name);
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
                edit.replace_text(now);
            }
        }
        for (field, source) in env_of(&self.driver).iter().zip(&mut self.env_sources) {
            let of =
                |entry: &Entry| providers::variable(entry, field.name).and_then(|one| one.from);
            source.reseed(of(&self.seen).as_ref(), of(&entry).as_ref());
        }
        for (key, source) in &mut self.config_sources {
            let of = |entry: &Entry| providers::config_reference(entry, key);
            source.reseed(of(&self.seen).as_ref(), of(&entry).as_ref());
        }
        self.variables_of(&entry, &theirs, rows);
        self.arguments_of(&providers::arguments(&entry), rows);
        self.seen = entry;
        self.theirs = theirs;
    }

    /// The rows of a local command's arguments. A row is matched by what it held, not by its
    /// place, so that one being typed in neither drops nor doubles an argument when the list
    /// changes elsewhere. When what it held is not there any more, or is there fewer times than
    /// it was, nothing says where its text belongs: it is let go, as in the web app.
    fn arguments_of(&mut self, now: &[String], ids: &mut u64) {
        let stood = std::mem::take(&mut self.stood);
        let mut slots: Vec<Option<(u64, TextEdit)>> = now.iter().map(|_| None).collect();
        let mut free = Vec::new();
        for (id, edit) in std::mem::take(&mut self.arguments) {
            let held = stood.get(&id).unwrap_or(&edit.text);
            let typed = *held != edit.text;
            let lost = stood.values().filter(|one| *one == held).count()
                > now.iter().filter(|one| *one == held).count();
            if typed && lost {
                continue;
            }
            let at = (0..now.len()).find(|&at| slots[at].is_none() && now[at] == *held);
            match at {
                Some(at) => slots[at] = Some((id, edit)),
                None => free.push((id, edit)),
            }
        }
        // A row whose value changed stays the same field, or the caret would be lost.
        let mut free = free.into_iter();
        for (slot, value) in slots.into_iter().zip(now) {
            let row = slot.unwrap_or_else(|| match free.next() {
                Some((id, mut edit)) => {
                    edit.replace_text(value.clone());
                    (id, edit)
                }
                None => {
                    *ids += 1;
                    (*ids, TextEdit::new(value.clone()))
                }
            });
            self.stood.insert(row.0, value.clone());
            self.arguments.push(row);
        }
    }

    fn variables_of(&mut self, entry: &Entry, theirs: &Entry, ids: &mut u64) {
        let theirs = providers::variables(theirs, env_of(&self.driver));
        let mut old = std::mem::take(&mut self.rows);
        for variable in providers::variables(entry, env_of(&self.driver)) {
            let at = old.iter().position(|row| match &row.saved {
                Some(saved) => saved.name == variable.name,
                None => row.name.text.trim() == variable.name,
            });
            let Some(at) = at else {
                *ids += 1;
                self.rows.push(RowDraft::saved(*ids, variable, &theirs));
                continue;
            };
            let before = old.remove(at);
            let mut row = RowDraft::saved(before.id, variable, &theirs);
            // What is being typed stays. So do the fields themselves, also the empty ones: the
            // caret may be in one while the answer to the field left before it arrives.
            let sent_as = before.saved.as_ref().map(|one| one.name.as_str());
            let typed = sent_as.is_some_and(|name| before.name.text.trim() != name);
            let name = std::mem::replace(&mut row.name, before.name);
            if !typed && row.name.text != name.text {
                row.name.replace_text(name.text.clone());
            }
            let was = before.saved.as_ref().map(|one| one.value.as_str());
            let typed = if row.sensitive {
                before.sensitive
            } else {
                was.is_some_and(|was| was != before.value.text)
            };
            if typed {
                row.value = before.value;
            } else if !row.sensitive && !before.sensitive {
                let value = std::mem::replace(&mut row.value, before.value);
                if row.value.text != value.text {
                    row.value.replace_text(value.text.clone());
                }
            }
            // So does a reference that could not be sent, and a path that is being typed.
            let committed = before.saved.as_ref().and_then(|one| one.from.as_ref());
            row.source = before.source;
            if before.from.as_ref() != committed {
                row.from = before.from;
            } else {
                row.source.reseed(committed, row.from.as_ref());
            }
            self.rows.push(row);
        }
        // A row the server never had stays, also after it refused it; one that was removed
        // elsewhere goes.
        let unsent = old.into_iter().filter(|row| !row.acked);
        self.rows.extend(unsent.map(|row| RowDraft {
            saved: None,
            stored: false,
            ..row
        }));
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
    pub sources: Vec<(&'static str, SourceDraft)>,
    /// The fields that are read from a secret provider.
    pub references: Vec<(&'static str, Reference)>,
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
            sources: secrets_of(driver.kind)
                .map(|field| (field.key, SourceDraft::new(None)))
                .collect(),
            references: Vec::new(),
        }
    }

    #[must_use]
    pub fn reference(&self, key: &str) -> Option<&Reference> {
        let found = self.references.iter().find(|(one, _)| *one == key);
        found.map(|one| &one.1)
    }

    fn source_mut(&mut self, key: &str) -> Option<(&mut SourceDraft, Option<Reference>)> {
        let committed = self.reference(key).cloned();
        let one = self.sources.iter_mut().find(|(one, _)| *one == key);
        Some((&mut one?.1, committed))
    }

    fn set_reference(&mut self, key: &'static str, from: Option<Reference>) {
        self.references.retain(|one| one.0 != key);
        self.references.extend(from.map(|from| (key, from)));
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
        let mut entry = providers::new_entry(driver, &self.label.text, &self.colour.value, &values);
        for (key, from) in &self.references {
            providers::set_config_reference(&mut entry, key, Some(from));
        }
        entry
    }
}

/// The wizard that adds a provider.
pub struct Adding {
    /// Which opening of the wizard this is: an answer for an earlier one closes nothing.
    pub(super) number: u64,
    pub step: usize,
    pub driver: &'static str,
    pub more: bool,
    drafts: HashMap<&'static str, Draft>,
    /// Somebody tried to go on: what is wrong is said.
    pub attempted: bool,
    pub saving: bool,
    pub registry: Registry,
    /// The agent's settings are typed instead of picked by the search.
    pub manual: bool,
    /// A local command's arguments, one to a row.
    pub arguments: Vec<(u64, TextEdit)>,
}

impl Adding {
    #[must_use]
    pub fn driver(&self) -> &'static Driver {
        if self.of_registry() {
            return &providers::REGISTRY;
        }
        providers::driver(self.driver).unwrap_or(&providers::DRIVERS[0])
    }

    /// Whether a secret field of what is being added has something typed in it.
    fn holds_typed_secret(&self) -> bool {
        let fields = self.driver().fields.iter();
        let mut secrets = fields.filter(|one| one.control == Control::Secret);
        let typed = |key: &str| {
            let mut drafted = self.draft().fields.iter();
            drafted.any(|(one, edit)| *one == key && !edit.text.trim().is_empty())
        };
        secrets.any(|field| typed(field.key))
    }

    /// Whether an agent of the registry is being added.
    #[must_use]
    pub fn of_registry(&self) -> bool {
        self.driver == providers::REGISTRY.kind
    }

    /// Whether what is being added runs an installed program.
    #[must_use]
    pub fn of_local_command(&self) -> bool {
        self.manual
            && self.of_registry()
            && providers::is_local(&providers::REGISTRY, &self.entry())
    }

    /// What is missing before an agent can be added.
    #[must_use]
    pub fn selection_error(&self) -> Option<&'static str> {
        if !self.of_registry() {
            return None;
        }
        let entry = self.entry();
        let missing = |key| providers::config_value(&entry, key).trim().is_empty();
        if self.of_local_command() {
            return missing("commandPath").then_some("Executable is required.");
        }
        let named = if self.manual {
            !missing("agentId")
        } else {
            self.registry.picked.is_some()
        };
        (!named).then_some("Select an ACP or configure one manually.")
    }

    /// The agent's settings instead of the search, empty or for an installed program.
    fn type_agent(&mut self, local: bool) {
        let kind = providers::REGISTRY.kind;
        let colour = self.drafts.remove(kind).map(|draft| draft.colour);
        let mut draft = Draft::new(&providers::REGISTRY);
        draft.label = TextEdit::new(if local { "Local ACP" } else { "" });
        let source = draft.fields.iter_mut().find(|(key, _)| *key == "source");
        if local && let Some((_, source)) = source {
            *source = TextEdit::new("local");
        }
        if let Some(colour) = colour {
            draft.colour = colour;
        }
        self.drafts.insert(kind, draft);
        self.driver = kind;
        self.manual = true;
        self.registry.picked = None;
        self.arguments.clear();
        self.attempted = false;
    }

    /// Goes on to the identity of the prepared agent, under its name and an id of its own.
    pub(crate) fn take_agent(&mut self, agent: Agent, taken: &BTreeSet<String>) {
        let kind = providers::REGISTRY.kind;
        let colour = self.drafts.remove(kind).map(|draft| draft.colour);
        let mut draft = Draft::new(&providers::REGISTRY);
        draft.label = TextEdit::new(agent.name.as_str());
        draft.id = TextEdit::new(acp_registry::instance_id(&agent.name, taken));
        draft.overridden = true;
        if let Some(colour) = colour {
            draft.colour = colour;
        }
        self.drafts.insert(kind, draft);
        self.driver = kind;
        self.registry.picked = Some(agent);
        self.manual = false;
        self.arguments.clear();
        self.attempted = false;
        self.step = 1;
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
        self.manual = false;
        self.drafts
            .entry(driver.kind)
            .or_insert_with(|| Draft::new(driver));
        self.attempted = false;
    }

    /// The entry as far as it is filled in: which fields the driver offers depends on it.
    #[must_use]
    pub fn entry(&self) -> Entry {
        let mut entry = self.draft().entry(self.driver());
        if self.of_registry()
            && !self.manual
            && let Some(agent) = &self.registry.picked
        {
            entry.insert("config".to_owned(), agent.config());
        }
        if self.of_registry() && self.manual {
            if providers::is_local(&providers::REGISTRY, &entry) {
                let typed = self.arguments.iter().map(|one| one.1.text.clone());
                providers::set_arguments(&mut entry, typed.collect());
            }
            // Only what was typed: an empty agent id is not one that was emptied.
            if let Some(config) = entry.get_mut("config").and_then(Value::as_object_mut)
                && config.get("agentId").and_then(Value::as_str) == Some("")
            {
                config.remove("agentId");
            }
        }
        entry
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
    pub(super) editor: Option<Editor>,
    pub(super) adding: Option<Adding>,
    asking: Option<Asking>,
    /// Entries sent and not yet answered, without their secrets: the next change starts from them.
    ahead: HashMap<String, Entry>,
    unanswered: HashMap<String, u32>,
    /// Instances with an unanswered change that carries a typed secret: the next one waits.
    secret_out: HashSet<String>,
    /// The names of those whose secret a server did not take, since a quit began.
    not_kept: BTreeSet<String>,
    waiting: HashMap<String, Waiting>,
    /// Instances whose removal is unanswered: nothing is sent for them.
    removing: HashSet<String>,
    wizards: u64,
    /// "Refresh provider status" was pressed and is not answered.
    refreshing: bool,
    /// When it was last answered, and what the server then said of its own last look.
    refreshed: Option<(Millis, Option<String>)>,
    /// A new instance whose sign-in opens as soon as the server lists it.
    pub(super) sign_in_next: Option<String>,
    rows: u64,
    open_select: Option<(Scope, &'static str)>,
    open_source: Option<SourceAt>,
    may_not_check: bool,
    checks: HashMap<(String, String), Check>,
    pub(super) models: Choices,
}

/// A change that waits for the answer to one with a secret.
struct Waiting {
    /// The entry it was first made on, without secrets.
    base: Entry,
    /// What it is to be, typed secrets included.
    mine: Entry,
    said: Said,
}

/// Where a change that was refused says so.
#[derive(Clone, Copy)]
enum Said {
    /// A message of this title over the window.
    Notice(&'static str),
    /// The line at the head of the settings page.
    Page,
}

const UPDATE_FAILED: &str = "Could not update provider instance";

/// A press does not answer a question until a double click would be over, at the least this long.
const DOUBLE_CLICK: f64 = 0.4;

/// Whether a secret stands typed in a field of the card, not yet sent.
fn holds_typed_secret(editor: &Editor) -> bool {
    let fields = fields_of(&editor.driver);
    let secret = |key: &str| {
        let mut all = fields.iter();
        all.any(|one| one.control == Control::Secret && one.key == key)
    };
    let typed = |edit: &TextEdit| !edit.text.trim().is_empty();
    let mut config = editor.fields.iter();
    config.any(|(key, edit)| secret(key) && typed(edit))
        || editor.env.iter().any(typed)
        || (editor.rows.iter()).any(|row| row.sensitive && !row.value.text.is_empty())
}

/// Writes what stands typed in the secret fields into the entry and empties those fields. False
/// when a variable's name holds the typed rows back.
fn write_typed_secrets(entry: &mut Entry, editor: &mut Editor) -> bool {
    let fields = fields_of(&editor.driver);
    for (key, edit) in &mut editor.fields {
        let secrets = fields.iter().filter(|one| one.control == Control::Secret);
        let field = { secrets }.find(|one| one.key == *key);
        if let Some(field) = field.filter(|_| !edit.text.trim().is_empty()) {
            providers::set_field(entry, field, &std::mem::replace(edit, secret()).text);
        }
    }
    for (field, edit) in env_of(&editor.driver).iter().zip(&mut editor.env) {
        if !edit.text.trim().is_empty() {
            providers::set_env(entry, field, &std::mem::replace(edit, secret()).text);
        }
    }
    let typed = |row: &RowDraft| row.sensitive && !row.value.text.is_empty();
    !editor.rows.iter().any(typed) || send_rows(entry, editor)
}

/// Writes the variables into the entry and empties the secret fields that went. False, with
/// nothing written, when a row cannot be saved.
fn send_rows(entry: &mut Entry, editor: &mut Editor) -> bool {
    let rows: Vec<Row> = editor.rows.iter().map(RowDraft::row).collect();
    let sent = providers::set_variables(entry, env_of(&editor.driver), &rows);
    if sent {
        for row in &mut editor.rows {
            if row.sensitive && !row.value.text.is_empty() {
                row.value.replace_text("");
            }
        }
    }
    sent
}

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

    /// The entry of an instance with what is on its way to the server, without secrets.
    #[must_use]
    pub fn provider_entry(&self, instance: &str, driver: &str) -> Entry {
        providers::redacted(&self.composing(instance, driver))
    }

    /// The entry the next change is made on: what waits, else what was sent, else the server's.
    pub(super) fn composing(&self, instance: &str, driver: &str) -> Entry {
        let state = &self.providers;
        let waiting = state.waiting.get(instance).map(|one| &one.mine);
        waiting
            .or_else(|| state.ahead.get(instance))
            .cloned()
            .unwrap_or_else(|| providers::entry(self.server_config(), instance, driver))
    }

    /// Whether the instance is being removed, and so cannot be changed.
    #[must_use]
    pub fn removing_provider(&self, instance: &str) -> bool {
        self.providers.removing.contains(instance)
    }

    /// Makes the fields those of the shown instance, and drops them when no provider is shown.
    pub(super) fn sync_providers(&mut self) {
        // The welcome adds a provider too, with the settings closed.
        let welcome = self.welcome_shown();
        if self.settings_page().is_none() && !welcome {
            // A typed secret still goes once the one before it is answered. Any other change is
            // sent only while the settings are open; over the window it is said.
            let waiting = &mut self.providers.waiting;
            let before = waiting.len();
            waiting.retain(|_, one| !providers::typed_secrets(&one.mine).is_empty());
            if waiting.len() < before {
                let why = "Your last change was not sent.";
                self.say_unsent(Said::Notice(UPDATE_FAILED), why);
            }
        }
        if self.own_settings_page() != Some(Page::Providers) {
            self.providers.editor = None;
            self.providers.asking = None;
            if !welcome {
                self.providers.sign_in_next = None;
                self.providers.adding = None;
                self.providers.open_select = None;
            }
            // The source control page has a select of its own, and checks of its own.
            if self.providers.open_source != Some(SourceAt::Forge) {
                self.providers.open_source = None;
            }
            if self.own_settings_page() != Some(Page::SourceControl) {
                self.providers.checks.clear();
            }
            self.leave_generators();
            self.leave_usage_sources();
            // An agent that the welcome added goes on to its sign-in there.
            self.open_next_sign_in();
            return;
        }
        let picked = self.picked_provider();
        let all = settings::providers(self.server_config());
        let picked = picked.and_then(|id| all.into_iter().find(|one| one.instance == id));
        let picked = picked.filter(|one| !self.removing_provider(&one.instance));
        // The shown card goes away by itself: what was typed in it is not left behind.
        let shown = self.providers.editor.as_ref().map(|one| &one.instance);
        if shown.is_some_and(|shown| picked.as_ref().is_none_or(|one| one.instance != *shown)) {
            self.leave_card();
        }
        let Some(picked) = picked else {
            self.providers.editor = None;
            return;
        };
        let entry = self.provider_entry(&picked.instance, &picked.driver);
        let theirs = providers::entry(self.server_config(), &picked.instance, &picked.driver);
        let state = &mut self.providers;
        match &mut state.editor {
            Some(editor) if editor.instance == picked.instance => {
                let pending = state.ahead.contains_key(&picked.instance)
                    || state.waiting.contains_key(&picked.instance);
                editor.models.heard(&theirs, pending);
                editor.reseed(entry, theirs, &mut state.rows);
            }
            _ => {
                state.open_select = None;
                state.open_source = None;
                state.checks.clear();
                state.editor = Some(Editor::new(
                    picked.instance,
                    picked.driver,
                    entry,
                    theirs,
                    &mut state.rows,
                ));
            }
        }
        self.open_next_sign_in();
    }

    /// The sign-in of an agent that was just added, once the server tells of it and no other
    /// sign-in is open.
    pub(super) fn open_next_sign_in(&mut self) {
        if self.sign_in_dialog().is_some() {
            return;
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
                    Text::Argument(id) => editor
                        .arguments
                        .iter()
                        .find(|one| one.0 == id)
                        .map(|one| &one.1),
                    Text::ModelFilter => Some(&editor.models.filter),
                    Text::NewModel => editor.models.adding.as_ref().map(|one| &one.input),
                    Text::Edited(part) => editor.models.editing.as_ref()?.text(part),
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
                    Text::EnvRef(at) => editor.env_sources.get(at).map(|one| &one.reference),
                    Text::RowRef(id) => editor
                        .rows
                        .iter()
                        .find(|one| one.id == id)
                        .map(|one| &one.source.reference),
                    Text::ConfigRef(key) => {
                        let mut all = editor.config_sources.iter();
                        all.find(|(one, _)| *one == key).map(|one| &one.1.reference)
                    }
                    Text::Id => None,
                }
            }
            Scope::Add => {
                let adding = self.providers.adding.as_ref()?;
                let draft = adding.draft();
                match which {
                    Text::Argument(id) => adding
                        .arguments
                        .iter()
                        .find(|one| one.0 == id)
                        .map(|one| &one.1),
                    Text::Name => Some(&draft.label),
                    Text::Id => Some(&draft.id),
                    Text::Hex => Some(&draft.colour.hex),
                    Text::Config(key) => {
                        let at = named(&draft.fields, key)?;
                        Some(&draft.fields[at].1)
                    }
                    Text::ConfigRef(key) => {
                        let mut all = draft.sources.iter();
                        all.find(|(one, _)| *one == key).map(|one| &one.1.reference)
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
                    Text::Argument(id) => editor
                        .arguments
                        .iter_mut()
                        .find(|one| one.0 == id)
                        .map(|one| &mut one.1),
                    Text::ModelFilter => Some(&mut editor.models.filter),
                    Text::NewModel => editor.models.adding.as_mut().map(|one| &mut one.input),
                    Text::Edited(part) => editor.models.editing.as_mut()?.text_mut(part),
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
                    Text::EnvRef(at) => {
                        editor.env_sources.get_mut(at).map(|one| &mut one.reference)
                    }
                    Text::RowRef(id) => editor
                        .rows
                        .iter_mut()
                        .find(|one| one.id == id)
                        .map(|one| &mut one.source.reference),
                    Text::ConfigRef(key) => editor
                        .config_sources
                        .iter_mut()
                        .find(|(one, _)| *one == key)
                        .map(|one| &mut one.1.reference),
                    Text::Id => None,
                }
            }
            Scope::Add => {
                let adding = self.providers.adding.as_mut()?;
                if let Text::Argument(id) = which {
                    let row = adding.arguments.iter_mut().find(|one| one.0 == id);
                    return row.map(|one| &mut one.1);
                }
                let draft = adding.draft_mut()?;
                match which {
                    Text::Name => Some(&mut draft.label),
                    Text::Id => Some(&mut draft.id),
                    Text::Hex => Some(&mut draft.colour.hex),
                    Text::Config(key) => draft
                        .fields
                        .iter_mut()
                        .find(|(one, _)| *one == key)
                        .map(|one| &mut one.1),
                    Text::ConfigRef(key) => draft
                        .sources
                        .iter_mut()
                        .find(|(one, _)| *one == key)
                        .map(|one| &mut one.1.reference),
                    _ => None,
                }
            }
        }
    }

    // The shown instance.

    /// Sends the whole entry of an instance, or holds it until a secret on its way is answered.
    /// Saves a change of an instance that was made elsewhere on its page.
    pub(super) fn save_provider(&mut self, instance: &str, entry: Entry) {
        self.settings_trying();
        self.save_entry(instance, entry, Said::Page);
    }

    fn save_entry(&mut self, instance: &str, entry: Entry, said: Said) {
        let driver = text_of(&entry, "driver").to_owned();
        if self.removing_provider(instance) || entry == self.composing(instance, &driver) {
            return;
        }
        let waits = self.providers.waiting.contains_key(instance);
        if waits || self.providers.secret_out.contains(instance) {
            let base = self.provider_entry(instance, &driver);
            let waiting = &mut self.providers.waiting;
            let one = waiting.entry(instance.to_owned()).or_insert(Waiting {
                base,
                mine: Entry::new(),
                said,
            });
            one.mine = entry;
            one.said = said;
        } else {
            self.send_entry(instance, entry, said);
        }
        self.sync_providers();
    }

    fn send_entry(&mut self, instance: &str, entry: Entry, said: Said) {
        let driver = text_of(&entry, "driver").to_owned();
        let secrets = providers::typed_secrets(&entry);
        let on = |entry: &Entry| entry.get("enabled") != Some(&Value::Bool(false));
        let turned_off = !on(&entry) && on(&self.composing(instance, &driver));
        let mut payload = providers::upsert(instance, entry.clone());
        if turned_off {
            // Also what goes with switching it off.
            let off = settings::enable(self.server_config(), instance, &driver, false);
            payload["patch"] = off["patch"].clone();
        }
        let state = &mut self.providers;
        state
            .ahead
            .insert(instance.to_owned(), providers::redacted(&entry));
        *state.unanswered.entry(instance.to_owned()).or_default() += 1;
        let secret = !secrets.is_empty();
        if secret {
            state.secret_out.insert(instance.to_owned());
        }
        let instance = instance.to_owned();
        self.settings_trying();
        self.call(
            Call::change(UPDATE, payload).private(),
            move |main, answer| {
                let lost = broke(&answer);
                main.entry_answered(&instance);
                if secret {
                    main.providers.secret_out.remove(&instance);
                    if answer.is_err() {
                        main.secret_not_kept(&instance);
                    }
                }
                main.provider_changed(answer, said, &secrets);
                if secret {
                    main.send_waiting(&instance, lost);
                }
            },
        );
    }

    /// Makes the change that waited, on the entry the server has now. After a broken connection it
    /// is not sent at all.
    fn send_waiting(&mut self, instance: &str, lost: bool) {
        // Its removal decides first.
        if self.removing_provider(instance) {
            return;
        }
        let Some(waiting) = self.providers.waiting.remove(instance) else {
            return;
        };
        let driver = text_of(&waiting.mine, "driver").to_owned();
        let gone = instance != driver && !providers::is_saved(self.server_config(), instance);
        // With the settings closed there is no page to say it on.
        let said = match waiting.said {
            Said::Page if self.own_settings_page().is_none() => Said::Notice(UPDATE_FAILED),
            said => said,
        };
        if (lost || gone) && !providers::typed_secrets(&waiting.mine).is_empty() {
            self.secret_not_kept(instance);
        }
        if lost {
            let why = "The connection broke, so your last change was not sent.";
            self.say_unsent(said, why);
        } else if gone {
            self.say_unsent(said, "Your last change was not sent.");
        } else {
            let theirs = providers::entry(self.server_config(), instance, &driver);
            let entry = providers::rebase(&waiting.base, &waiting.mine, &theirs);
            self.save_entry(instance, entry, said);
        }
        self.sync_providers();
    }

    fn say_unsent(&mut self, said: Said, why: &str) {
        match said {
            Said::Notice(title) => {
                self.notify(Notice::error(title).text(why.to_owned()));
            }
            Said::Page => self.settings_failed(why.to_owned()),
        }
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
        said: Said,
        secrets: &[String],
    ) -> bool {
        let done = match answer {
            Ok(saved) => {
                self.settings_saved(saved);
                true
            }
            Err(refusal) => {
                let words = providers::refusal_words(&refusal.text, secrets);
                match said {
                    Said::Notice(title) => {
                        self.notify(Notice::error(title).text(words));
                    }
                    Said::Page => self.settings_failed(words),
                }
                false
            }
        };
        self.sync_providers();
        done
    }

    /// The switch of an instance in the list.
    pub fn enable_provider(&mut self, instance: &str, driver: &str, on: bool) {
        let mut entry = self.composing(instance, driver);
        entry.insert("enabled".to_owned(), on.into());
        self.save_entry(instance, entry, Said::Page);
    }

    /// Changes the shown instance's entry.
    pub(super) fn edit_shown(&mut self, edit: impl FnOnce(&mut Entry, &mut Editor)) {
        let Some(mut editor) = self.providers.editor.take() else {
            return;
        };
        let mut entry = self.composing(&editor.instance, &editor.driver);
        edit(&mut entry, &mut editor);
        let instance = editor.instance.clone();
        self.providers.editor = Some(editor);
        self.save_entry(&instance, entry, Said::Notice(UPDATE_FAILED));
    }

    pub fn commit_arguments(&mut self) {
        self.edit_shown(|entry, editor| {
            let rows = editor.arguments.iter();
            editor.stood = rows.map(|one| (one.0, one.1.text.clone())).collect();
            let typed = editor.arguments.iter().map(|one| one.1.text.clone());
            providers::set_arguments(entry, typed.collect());
        });
    }

    /// The argument rows of the shown card, which saves them, or of the wizard.
    fn argument_rows(&mut self, scope: Scope) -> Option<&mut Vec<(u64, TextEdit)>> {
        let state = &mut self.providers;
        match scope {
            Scope::Detail => state.editor.as_mut().map(|one| &mut one.arguments),
            Scope::Add => state.adding.as_mut().map(|one| &mut one.arguments),
        }
    }

    pub fn add_argument(&mut self, scope: Scope) {
        self.providers.rows += 1;
        let id = self.providers.rows;
        if let Some(rows) = self.argument_rows(scope) {
            rows.push((id, TextEdit::new("")));
        }
        if scope == Scope::Detail {
            self.commit_arguments();
        }
    }

    pub fn remove_argument(&mut self, scope: Scope, id: u64) {
        if let Some(rows) = self.argument_rows(scope) {
            rows.retain(|one| one.0 != id);
        }
        if scope == Scope::Detail {
            self.commit_arguments();
        }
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

    /// Puts the saved text back into a field that was being written in. False when it has it.
    pub fn revert_config(&mut self, key: &'static str) -> bool {
        let Some(editor) = &self.providers.editor else {
            return false;
        };
        let entry = self.composing(&editor.instance, &editor.driver);
        let saved = providers::config_value(&entry, key).to_owned();
        let editor = self.providers.editor.as_mut();
        let edit = editor.and_then(|one| one.fields.iter_mut().find(|(one, _)| *one == key));
        match edit {
            Some((_, edit)) if edit.text != saved => {
                *edit = TextEdit::new(saved);
                true
            }
            _ => false,
        }
    }

    /// The same for a row of the arguments.
    pub fn revert_argument(&mut self, id: u64) -> bool {
        let Some(editor) = &mut self.providers.editor else {
            return false;
        };
        let Some(saved) = editor.stood.get(&id) else {
            return false;
        };
        match editor.arguments.iter_mut().find(|one| one.0 == id) {
            Some((_, edit)) if edit.text != *saved => {
                *edit = TextEdit::new(saved.clone());
                true
            }
            _ => false,
        }
    }

    pub fn clear_config(&mut self, key: &'static str) {
        self.edit_shown(|entry, editor| {
            let field = fields_of(&editor.driver).iter().find(|one| one.key == key);
            if let Some(field) = field {
                providers::set_field(entry, field, "");
            }
        });
    }

    /// What stands beside a secret field of the configuration.
    #[must_use]
    pub fn config_source(&self, scope: Scope, key: &str) -> Option<&SourceDraft> {
        let sources = match scope {
            Scope::Detail => &self.providers.editor.as_ref()?.config_sources,
            Scope::Add => &self.providers.adding.as_ref()?.draft().sources,
        };
        let found = sources.iter().find(|(one, _)| *one == key);
        found.map(|one| &one.1)
    }

    /// Asks what this session may do with a secret's check.
    pub(super) fn read_secret_rights(&mut self) {
        self.with_session(|main, session| {
            // Not knowing leaves the press: the server refuses what it must.
            let may = session.is_none_or(|session| providers::may_check(&session));
            main.providers.may_not_check = !may;
        });
    }

    #[must_use]
    pub fn may_check_secrets(&self) -> bool {
        !self.providers.may_not_check
    }

    pub fn set_may_check_secrets(&mut self, may: bool) {
        self.providers.may_not_check = !may;
    }

    pub fn toggle_select(&mut self, scope: Scope, key: &'static str) {
        let open = Some((scope, key));
        let state = &mut self.providers;
        state.open_source = None;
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

    /// Sends what stands typed in the secret fields of the card, as one change. For the ways out
    /// that do not leave the field first: another page or provider, the settings closed, the app
    /// quit. A field with nothing in it keeps what is stored.
    pub(super) fn commit_typed_secrets(&mut self) {
        let mut blocked = false;
        self.edit_shown(|entry, editor| blocked = !write_typed_secrets(entry, editor));
        if blocked {
            self.say_typed_lost();
        }
    }

    /// Sends what stands typed anywhere in the card, but for what the server runs (`is_run`, and
    /// the arguments): the settings go, by Escape too, and its field was not left first.
    pub(super) fn commit_provider_fields(&mut self) {
        // Before the secrets: what comes after one waits for its answer.
        for at in self.sources_of_card() {
            self.commit_reference(at);
        }
        let mut blocked = false;
        self.edit_shown(|entry, editor| {
            // The variables go once: a secret that went is no longer in its field.
            let secret = |row: &RowDraft| row.sensitive && !row.value.text.is_empty();
            let with_secrets = editor.rows.iter().any(secret);
            let typed = editor.rows.iter().any(RowDraft::is_typed);
            blocked = !write_typed_secrets(entry, editor);
            if typed && !with_secrets {
                blocked |= !send_rows(entry, editor);
            }
            if editor.name.text != text_of(&editor.seen, "displayName") {
                providers::set_name(entry, &editor.name.text);
            }
            let fields = fields_of(&editor.driver).iter();
            for field in fields.filter(|one| one.control == Control::Text && !is_run(one.key)) {
                let edit = editor.fields.iter().find(|(key, _)| *key == field.key);
                let saved = providers::config_value(&editor.seen, field.key);
                if let Some((_, edit)) = edit.filter(|(_, edit)| edit.text != saved) {
                    providers::set_field(entry, field, &edit.text);
                }
            }
        });
        if blocked {
            self.say_typed_lost();
        }
    }

    /// The paths to secrets that the card has.
    fn sources_of_card(&self) -> Vec<SourceAt> {
        let Some(editor) = &self.providers.editor else {
            return Vec::new();
        };
        let env = (0..editor.env_sources.len()).map(SourceAt::Env);
        let config = { editor.config_sources.iter() };
        let config = config.map(|(key, _)| SourceAt::Config(Scope::Detail, key));
        let rows = editor.rows.iter().map(|row| SourceAt::Row(row.id));
        env.chain(config).chain(rows).collect()
    }

    /// The shown card is taken down, its instance no longer the shown one. What stands typed in
    /// its secret fields was not finished: it is not sent over what is stored, and that is said.
    fn leave_card(&mut self) {
        let Some(editor) = self.providers.editor.take() else {
            return;
        };
        if self.removing_provider(&editor.instance) || !holds_typed_secret(&editor) {
            return;
        }
        let instance = &editor.instance;
        let gone =
            *instance != editor.driver && !providers::is_saved(self.server_config(), instance);
        let name = providers::instance_name(&editor.seen);
        let why = if gone {
            format!("{name} is no longer there.")
        } else {
            format!("It was typed for {name} and not finished.")
        };
        self.notify(Notice::error("The typed value was not saved").text(why));
    }

    fn say_typed_lost(&mut self) {
        let blocked = Notice::error("Fix the variable name first");
        self.notify(blocked.text("The typed value was not saved."));
    }

    /// A quit begins: what stands typed in the card's secret fields goes, and from now on what
    /// a server does not take is remembered.
    pub(super) fn send_typed_secrets(&mut self) {
        self.providers.not_kept.clear();
        self.commit_typed_secrets();
    }

    /// Whether a secret was sent and is not answered.
    pub(super) fn secrets_on_their_way(&self) -> bool {
        !self.providers.secret_out.is_empty() || !self.providers.waiting.is_empty()
    }

    /// The providers whose typed secret a quit would lose now: not answered, held back by one that
    /// is not, or not taken since the quit began.
    pub(super) fn unkept_secrets(&self) -> BTreeSet<String> {
        let state = &self.providers;
        let waiting = state.waiting.keys();
        let open = state.secret_out.iter().chain(waiting);
        let named = |id: &String| providers::instance_name(&self.provider_entry(id, id));
        open.map(named)
            .chain(state.not_kept.iter().cloned())
            .collect()
    }

    fn secret_not_kept(&mut self, instance: &str) {
        let entry = self.provider_entry(instance, instance);
        let name = providers::instance_name(&entry);
        self.providers.not_kept.insert(name);
    }

    /// The providers whose typed secret goes with the screen. A quit sends (`sends`) what it can
    /// first: then only one in the wizard, which sends nothing by itself, one with no connection to
    /// go over, and one whose row is held back by a variable's name.
    pub(super) fn typed_secrets(&self, sends: bool) -> Vec<String> {
        let adding = self.providers.adding.as_ref();
        let adding = adding.filter(|one| one.holds_typed_secret());
        let mut named: Vec<String> = (adding.iter())
            .map(|adding| providers::instance_name(&adding.entry()))
            .collect();
        let Some(editor) = self.providers.editor.as_ref() else {
            return named;
        };
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let held = (editor.rows.iter()).any(|row| row.sensitive && !row.value.text.is_empty())
            && editor.rows.iter().any(RowDraft::blocks);
        if held || !(sends && connected) && holds_typed_secret(editor) {
            let entry = self.composing(&editor.instance, &editor.driver);
            named.push(providers::instance_name(&entry));
        }
        named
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
                acked: false,
                stored: false,
                name: TextEdit::new(""),
                value: secret(),
                sensitive: true,
                from: None,
                source: SourceDraft::new(None),
            });
        }
    }

    /// Saves the variables. False when a row that cannot be saved holds all of them back.
    pub fn commit_variables(&mut self) -> bool {
        let mut sent = true;
        self.edit_shown(|entry, editor| sent = send_rows(entry, editor));
        sent
    }

    /// Return or "Save" in a row: says why nothing was saved.
    pub fn save_variables(&mut self) {
        if !self.commit_variables() {
            self.say_blocked();
        }
    }

    fn say_blocked(&mut self) {
        self.notify(Notice::error("Fix the variable name first"));
    }

    /// The cross of a row. When that cannot be sent the row is put back: it is still saved.
    pub fn remove_variable(&mut self, id: u64) {
        let Some(editor) = &mut self.providers.editor else {
            return;
        };
        let Some(at) = editor.rows.iter().position(|one| one.id == id) else {
            return;
        };
        let row = editor.rows.remove(at);
        if self.commit_variables() || !row.is_known() {
            return;
        }
        if let Some(editor) = &mut self.providers.editor {
            editor.rows.insert(at, row);
        }
        self.say_blocked();
    }

    /// The lock of a row. When that cannot be sent it is put back.
    pub fn toggle_sensitive(&mut self, id: u64) {
        let Some(editor) = &mut self.providers.editor else {
            return;
        };
        let Some(row) = editor.rows.iter_mut().find(|one| one.id == id) else {
            return;
        };
        // One that is stored, or on its way, is not unmasked: its field is empty, and that would
        // be sent in its place. The press that left the field has just sent it.
        if row.saved.as_ref().is_some_and(|one| one.saved_secret) {
            return;
        }
        row.sensitive = !row.sensitive;
        row.source = SourceDraft::new(None);
        let value = if row.sensitive {
            let mut edit = secret();
            edit.insert(&row.value.text);
            edit
        } else {
            // What was typed masked is not shown by taking the mask off.
            TextEdit::new("")
        };
        let before = std::mem::replace(&mut row.value, value);
        let known = row.is_known();
        if self.commit_variables() || !known {
            return;
        }
        let editor = self.providers.editor.as_mut();
        if let Some(row) = editor.and_then(|one| one.rows.iter_mut().find(|one| one.id == id)) {
            row.sensitive = !row.sensitive;
            row.value = before;
        }
        self.say_blocked();
    }

    // Removing.

    pub fn ask_remove_provider(&mut self, instance: &str, driver: &str, reset: bool) {
        if self.providers_read_only() {
            return;
        }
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

    /// Whether the question has stood for longer than a double click.
    pub(crate) fn is_provider_question_read(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.providers.asking.as_ref().and_then(|one| one.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    pub fn remove_provider(&mut self, clock: f64, double_click: f64) {
        if self.providers_read_only() || !self.is_provider_question_read(clock, double_click) {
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
        self.providers.removing.insert(asking.instance.clone());
        self.settings_trying();
        self.call(Call::change(UPDATE, payload), move |main, answer| {
            let lost = broke(&answer);
            main.providers.removing.remove(&asking.instance);
            let done = main.provider_changed(answer, Said::Notice(failed), &[]);
            if !done {
                main.send_waiting(&asking.instance, lost);
                return;
            }
            main.providers.waiting.remove(&asking.instance);
            if !asking.reset && main.shown_provider() == Some(&asking.instance) {
                main.forget_provider();
                main.sync_providers();
            }
        });
        self.sync_providers();
    }

    // Adding.

    pub fn open_add_provider(&mut self) {
        if self.providers_read_only() {
            return;
        }
        self.providers.wizards += 1;
        let mut adding = Adding {
            number: self.providers.wizards,
            step: 0,
            driver: providers::DRIVERS[0].kind,
            more: false,
            drafts: HashMap::new(),
            attempted: false,
            saving: false,
            registry: Registry::default(),
            manual: false,
            arguments: Vec::new(),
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

    /// Nothing that was begun to add an agent comes back once the settings or the welcome it
    /// stood on are gone. A wizard of the settings, open over the welcome, stays.
    pub(super) fn drop_adding(&mut self) {
        if self.settings_page().is_some() {
            return;
        }
        self.close_add_provider();
        self.providers.sign_in_next = None;
    }

    pub fn choose_driver(&mut self, driver: &'static Driver) {
        if let Some(adding) = &mut self.providers.adding
            && adding.registry.preparing.is_none()
        {
            adding.choose(driver);
            self.follow_label();
        }
    }

    /// "Enter manually" and "Local ACP command": the agent is typed in instead of searched for.
    pub fn configure_agent(&mut self, local: bool) {
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        if adding.registry.preparing.is_some() {
            return;
        }
        adding.type_agent(local);
        self.providers.open_select = None;
        self.follow_label();
    }

    /// "Search registry", the way back from typing an agent in.
    pub fn search_agents(&mut self) {
        if let Some(adding) = &mut self.providers.adding {
            adding.manual = false;
            adding.attempted = false;
            self.providers.open_select = None;
        }
    }

    pub fn show_more_drivers(&mut self) {
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        adding.more = !adding.more;
        if adding.more {
            self.search_registry(false);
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
        if adding.saving || adding.registry.preparing.is_some() {
            return;
        }
        if step > 0 && adding.selection_error().is_some() {
            adding.attempted = true;
            adding.step = 0;
            return;
        }
        // The registry's agents have no configuration step: past the identity they are added,
        // and one of the registry itself is then signed in to.
        if adding.of_registry() && step > 1 {
            let sign_in = !adding.of_local_command();
            self.add_provider(sign_in);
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
        if self.providers_read_only() {
            return;
        }
        let wrong = self.new_id_error().is_some();
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        if adding.saving {
            return;
        }
        adding.attempted = true;
        // A path that is still being typed is taken as it stands.
        let kind = adding.driver().kind;
        let missing = adding.selection_error().is_some();
        for field in secrets_of(kind) {
            self.commit_reference(SourceAt::Config(Scope::Add, field.key));
        }
        let Some(adding) = &mut self.providers.adding else {
            return;
        };
        if wrong || missing {
            adding.step = usize::from(!missing);
            return;
        }
        adding.saving = true;
        let number = adding.number;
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
        let secret = !secrets.is_empty();
        if secret {
            self.providers.secret_out.insert(id.clone());
        }
        self.settings_trying();
        self.call(
            Call::change(UPDATE, payload).private(),
            move |main, answer| {
                let lost = broke(&answer);
                if secret {
                    main.providers.secret_out.remove(&id);
                    if answer.is_err() {
                        main.secret_not_kept(&id);
                    }
                }
                let said = Said::Notice("Could not add provider instance");
                let done = main.provider_changed(answer, said, &secrets);
                if done && main.welcome_shown() {
                    main.welcome_added_provider(driver.kind);
                }
                // The wizard may have been closed, and another opened.
                let open = main.providers.adding.as_mut();
                let open = open.filter(|one| one.number == number);
                let own = open.is_some();
                if done && own {
                    main.providers.adding = None;
                    if main.own_settings_page() == Some(Page::Providers) {
                        main.show_provider(&id);
                    }
                } else if let Some(adding) = open {
                    adding.saving = false;
                }
                if done && own && sign_in {
                    main.providers.sign_in_next = Some(id.clone());
                    main.sync_providers();
                } else if done {
                    let said = format!("{} instance '{id}' was added.", driver.label);
                    main.notify(Notice::success("Provider instance added").text(said));
                }
                if secret {
                    main.send_waiting(&id, lost);
                }
            },
        );
    }
}

/// The connection went before the server answered, or there was none.
fn broke(answer: &Result<Value, Refusal>) -> bool {
    matches!(answer, Err(refusal) if refusal.tag == NOT_REACHED)
}

impl Main {
    /// The server's newest look at one of its providers, as it says it.
    fn providers_looked_at(&self) -> Option<&str> {
        let providers = self.server_config().value()["providers"].as_array()?;
        let each = providers.iter().filter_map(|one| one["checkedAt"].as_str());
        each.max()
    }

    /// The same, or when the person had them looked at, where the server did not move its own
    /// (`createProviderLastCheckedAtAtom`).
    fn providers_checked_at(&self) -> Option<Millis> {
        let looked = self.providers_looked_at()?;
        let server = millis(looked)?;
        Some(match &self.providers.refreshed {
            Some((at, then)) if then.as_deref() == Some(looked) => server.max(*at),
            _ => server,
        })
    }

    /// "Checked 5m ago"; none before the server has named a provider.
    pub(crate) fn providers_checked(&self, now: Millis) -> Option<String> {
        self.providers_looked_at()?;
        Some(match self.providers_checked_at() {
            None => "Checked unavailable".to_owned(),
            Some(at) => match age(at, now).as_str() {
                "now" => "Checked just now".to_owned(),
                past => format!("Checked {past} ago"),
            },
        })
    }

    /// When that reads differently.
    pub(crate) fn providers_checked_changes_at(&self, now: Millis) -> Option<Millis> {
        let at = self.providers_checked_at()?;
        Some(now + age_changes_in(at, now))
    }

    pub(crate) fn refreshing_providers(&self) -> bool {
        self.providers.refreshing
    }

    /// "Refresh provider status": status, versions and models are asked for anew.
    fn refresh_providers(&mut self, clock: fn() -> Millis) {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        if self.providers.refreshing || !connected {
            return;
        }
        self.providers.refreshing = true;
        let payload = serde_json::json!({"refreshModels": true, "reloadSecrets": true});
        // Once for a press: each one has the server read its secrets and ask every provider.
        let call = Call::change("server.refreshProviders", payload).within(REFRESH);
        self.call(call, move |main, answer| {
            main.providers.refreshing = false;
            match answer {
                Ok(_) => {
                    let looked = main.providers_looked_at().map(str::to_owned);
                    main.providers.refreshed = Some((clock(), looked));
                }
                Err(refusal) => {
                    main.notify(Notice::error(refusal.text));
                }
            }
        });
    }
}

/// The steps of a check can each take a minute or more, and one still waited for must not be asked
/// again.
const REFRESH: Duration = Duration::from_secs(5 * 60);

impl App {
    pub(crate) fn refresh_providers(&mut self) {
        let clock = self.clock;
        if let Some(main) = self.main_mut() {
            main.refresh_providers(clock);
        }
    }
}
