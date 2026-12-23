//! The rest of the usage page: what it keeps of itself, and own prices of models.

use rune::TextEdit;
use talia_native_client::connection::State as Connection;
use talia_native_client::time::Millis;
use talia_native_client::usage::kept::{self, Kept};
use talia_native_client::usage::prices::{self, Change, Draft, RowError, Target};
use talia_native_client::{Call, NOT_REACHED, settings};

use super::Main;
use super::notices::Notice;
use super::pages::Page;
use super::usage::Metric;

/// A field of a row: the model, what it is counted as, or one of the four rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Model,
    Alias,
    Rate(usize),
}

impl Part {
    fn at(self) -> usize {
        match self {
            Self::Model => 0,
            Self::Alias => 1,
            Self::Rate(field) => 2 + field,
        }
    }
}

const PARTS: [Part; 6] = [
    Part::Model,
    Part::Alias,
    Part::Rate(0),
    Part::Rate(1),
    Part::Rate(2),
    Part::Rate(3),
];

/// A line of the table: what its fields hold, and which of them were typed in.
#[derive(Debug)]
pub struct Row {
    pub id: String,
    pub is_new: bool,
    /// To be taken back to the price that is found by itself.
    pub removed: bool,
    model: String,
    fields: [TextEdit; 6],
    /// What each held before the last keystroke.
    last: [String; 6],
    typed: [bool; 6],
}

impl Row {
    fn new(id: String, is_new: bool, model: &str) -> Self {
        let mut row = Self {
            id,
            is_new,
            removed: false,
            model: model.to_owned(),
            fields: std::array::from_fn(|_| TextEdit::new("")),
            last: std::array::from_fn(|_| String::new()),
            typed: [false; 6],
        };
        row.show(Part::Model, model);
        row
    }

    #[must_use]
    pub fn field(&self, part: Part) -> &TextEdit {
        &self.fields[part.at()]
    }

    /// The model it is about.
    #[must_use]
    pub fn model(&self) -> &str {
        if self.is_new {
            self.field(Part::Model).text.trim()
        } else {
            &self.model
        }
    }

    fn show(&mut self, part: Part, words: &str) {
        let at = part.at();
        if self.fields[at].text != words {
            self.fields[at] = TextEdit::new(words);
        }
        words.clone_into(&mut self.last[at]);
    }

    /// What of this row differs from what `targets` have.
    fn draft(&self, targets: &[Target]) -> Draft {
        let model = self.model();
        let edit = |part: Part, saved: Option<prices::Cell>| {
            let at = part.at();
            let text = &self.fields[at].text;
            match saved {
                None => (!text.is_empty()).then(|| text.clone()),
                Some(saved) => {
                    let mixed = saved.placeholder == "Mixed";
                    (self.typed[at] && (mixed || *text != saved.value)).then(|| text.clone())
                }
            }
        };
        let saved = |cell: prices::Cell| (!self.is_new).then_some(cell);
        Draft {
            id: self.id.clone(),
            model: model.to_owned(),
            is_new: self.is_new,
            values: std::array::from_fn(|field| {
                edit(
                    Part::Rate(field),
                    saved(prices::cell(targets, model, field)),
                )
            }),
            alias: edit(Part::Alias, saved(prices::alias_cell(targets, model))),
            removed: self.removed,
        }
    }
}

fn place(row: &Row) -> (bool, &str) {
    (row.is_new, if row.is_new { "" } else { &row.model })
}

/// The dialog "Custom model prices".
#[derive(Debug, Default)]
pub struct Editor {
    rows: Vec<Row>,
    added: u32,
    /// The write that is under way, by its number.
    saving: Option<u64>,
    tried: u64,
    /// The field whose list of model names is open.
    suggesting: Option<(String, Part)>,
    /// What the last save came to.
    said: Option<Said>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Saved,
    Failed(String),
}

impl Editor {
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    #[must_use]
    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    #[must_use]
    pub fn said(&self) -> Option<&Said> {
        self.said.as_ref()
    }

    #[must_use]
    pub fn suggesting(&self, id: &str, part: Part) -> bool {
        { self.suggesting.as_ref() }.is_some_and(|(row, of)| row == id && *of == part)
    }

    /// The rows that change something.
    fn drafts(&self, targets: &[Target]) -> Vec<Draft> {
        let drafts = self.rows.iter().map(|row| row.draft(targets));
        drafts
            .filter(|draft| {
                if draft.is_new {
                    !draft.is_empty()
                } else {
                    draft.removed
                        || draft.alias.is_some()
                        || draft.values.iter().any(Option::is_some)
                }
            })
            .collect()
    }

    /// Lines the rows up with what the servers have now. What was typed stays.
    fn sync(&mut self, targets: &[Target]) {
        let custom: std::collections::BTreeSet<String> = { targets.iter() }
            .flat_map(Target::models)
            .map(str::to_owned)
            .collect();
        // A new row that says what is saved by now: its save took, though no answer said so.
        self.rows.retain(|row| {
            let model = row.model();
            let taken = row.is_new
                && custom.contains(model)
                && targets.iter().all(|target| {
                    let mut draft = row.draft(targets);
                    draft.is_new = false;
                    let (changes, errors) = prices::changes(target, &[draft]);
                    changes.is_empty() && errors.is_empty()
                });
            !taken
        });
        let drafts = self.drafts(targets);
        let edited = |id: &str| drafts.iter().any(|draft| draft.id == id);
        self.rows
            .retain(|row| row.is_new || custom.contains(&row.model) || edited(&row.id));
        for model in &custom {
            if !self
                .rows
                .iter()
                .any(|row| !row.is_new && row.model == *model)
            {
                let row = Row::new(format!("model:{model}"), false, model);
                self.rows.push(row);
            }
        }
        // The saved models in their order, the new rows after them as they were added.
        self.rows.sort_by(|a, b| place(a).cmp(&place(b)));
        for row in &mut self.rows {
            if row.is_new {
                continue;
            }
            let model = row.model.clone();
            for part in PARTS {
                if part == Part::Model || row.typed[part.at()] {
                    continue;
                }
                let cell = match part {
                    Part::Rate(field) => prices::cell(targets, &model, field),
                    _ => prices::alias_cell(targets, &model),
                };
                row.show(part, &cell.value);
            }
        }
    }

    fn add_row(&mut self, model: &str) {
        self.added += 1;
        let row = Row::new(format!("new:{}", self.added), true, model);
        self.rows.push(row);
    }
}

impl super::usage::State {
    /// The server was paired again: what was typed goes over to its new screen. An answer that
    /// was waited for cannot come any more.
    pub(crate) fn take_over(&mut self, old: Self) {
        self.prices = old.prices;
        self.prices_open = old.prices_open;
        if let Some(editor) = &mut self.prices
            && editor.saving.take().is_some()
        {
            editor.said = Some(Said::Failed(
                "No answer came; it may have been done.".to_owned(),
            ));
        }
    }
}

/// What the dialog shows of its rows.
pub struct Table {
    pub targets: Vec<Target>,
    pub errors: std::collections::HashMap<String, RowError>,
    /// Something was edited.
    pub changed: bool,
    pub may_save: bool,
}

impl Main {
    /// Where prices can be written, and why not.
    #[must_use]
    pub fn price_targets(&self) -> Vec<Target> {
        let mut target = Target::read(&self.environment, self.server_config().value());
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let why = if !connected {
            Some("Offline")
        } else if target.prices.is_none() {
            Some("Prices not loaded")
        } else {
            match self.usage.may_write {
                None => Some("Checking permissions…"),
                Some(false) => Some("Read-only access"),
                Some(true) => None,
            }
        };
        target.unavailable = why.map(str::to_owned);
        vec![target]
    }

    /// Opens "Custom model prices", with a row for `model` when it has none.
    pub fn open_prices(&mut self, model: Option<&str>) {
        self.usage.picked_closed();
        let targets = self.price_targets();
        let editor = self.usage.prices.get_or_insert_default();
        self.usage.prices_open = true;
        if !editor.saving() {
            editor.said = None;
        }
        editor.sync(&targets);
        if let Some(model) = model
            && !editor.rows.iter().any(|row| row.model() == model)
        {
            editor.add_row(model);
        }
        self.check_session();
    }

    /// Not while a save is under way: its answer belongs to what is on the screen.
    pub fn close_prices(&mut self) {
        if self
            .usage
            .prices
            .as_ref()
            .is_some_and(|editor| editor.saving())
        {
            return;
        }
        self.usage.prices = None;
        self.usage.prices_open = false;
    }

    #[must_use]
    pub fn prices_editor(&self) -> Option<&Editor> {
        self.usage
            .prices
            .as_deref()
            .filter(|_| self.usage.prices_open)
    }

    #[must_use]
    pub fn price_table(&self) -> Option<Table> {
        let editor = self.prices_editor()?;
        let targets = self.price_targets();
        let drafts = editor.drafts(&targets);
        let mut errors = prices::errors(&targets, &drafts);
        let mut awaiting = false;
        for draft in drafts.iter().filter(|draft| draft.is_new) {
            let model = draft.model.trim();
            let twice = editor
                .rows
                .iter()
                .any(|row| row.id != draft.id && row.model() == model);
            let words = if model.is_empty() {
                Some("Enter a model ID.")
            } else if twice {
                Some("This model already has a row. Edit its prices there.")
            } else {
                // A row with only a model is not yet tied to anything: it waits for a price.
                let bare = draft.alias.is_none() && draft.values.iter().all(Option::is_none);
                if bare {
                    awaiting = true;
                    errors.remove(&draft.id);
                }
                None
            };
            if let Some(words) = words {
                let error = RowError {
                    message: words.to_owned(),
                    incomplete: false,
                };
                errors.insert(draft.id.clone(), error);
            }
        }
        let able = targets.iter().any(|one| one.unavailable.is_none());
        let may_save =
            !drafts.is_empty() && errors.is_empty() && !awaiting && able && !editor.saving();
        Some(Table {
            targets,
            errors,
            changed: !drafts.is_empty(),
            may_save,
        })
    }

    /// The text of one field, for the field that is typed in.
    pub fn price_field(&mut self, id: &str, part: Part) -> Option<&mut TextEdit> {
        let editor = self.usage.prices.as_mut()?;
        let row = editor.rows.iter_mut().find(|row| row.id == id)?;
        Some(&mut row.fields[part.at()])
    }

    pub fn price_typed(&mut self, id: &str, part: Part) {
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        let saving = editor.saving();
        let Some(row) = editor.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        let at = part.at();
        let text = row.fields[at].text.clone();
        let rate = matches!(part, Part::Rate(_));
        if saving || rate && !prices::is_edit(&row.last[at], &text) {
            let last = row.last[at].clone();
            row.fields[at] = TextEdit::new(last);
            return;
        }
        row.last[at] = text;
        row.typed[at] = true;
        editor.said = None;
    }

    /// Opens or closes the list of names of one field.
    pub fn suggest_price_names(&mut self, at: Option<(&str, Part)>) {
        if let Some(editor) = &mut self.usage.prices {
            editor.suggesting = at.map(|(id, part)| (id.to_owned(), part));
        }
    }

    /// A name of the list was taken into its field.
    pub fn take_price_name(&mut self, id: &str, part: Part, name: &str) {
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        editor.suggesting = None;
        if editor.saving() {
            return;
        }
        let Some(row) = editor.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        row.show(part, name);
        row.typed[part.at()] = true;
        editor.said = None;
    }

    pub fn add_price_row(&mut self) {
        if let Some(editor) = &mut self.usage.prices
            && !editor.saving()
        {
            editor.said = None;
            editor.add_row("");
        }
    }

    /// A new row goes; a saved one is marked to be taken back, or no more.
    pub fn remove_price_row(&mut self, id: &str) {
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        if editor.saving() {
            return;
        }
        editor.said = None;
        editor.rows.retain(|row| !(row.is_new && row.id == id));
        if let Some(row) = editor.rows.iter_mut().find(|row| row.id == id) {
            row.removed = !row.removed;
        }
    }

    pub fn discard_prices(&mut self) {
        if let Some(editor) = &self.usage.prices
            && !editor.saving()
        {
            self.usage.prices = Some(Box::default());
            self.open_prices(None);
        }
    }

    /// Writes what was edited. `now`: the figures are counted again once it is saved.
    pub fn save_prices(&mut self, now: Millis) {
        let Some(table) = self.price_table() else {
            return;
        };
        if !table.may_save {
            return;
        }
        let Some(target) = table.targets.first() else {
            return;
        };
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        let (changes, _) = prices::changes(target, &editor.drafts(&table.targets));
        let Some(patch) = prices::patch(&changes) else {
            editor.rows.clear();
            editor.sync(&table.targets);
            return;
        };
        editor.tried += 1;
        editor.saving = Some(editor.tried);
        editor.said = None;
        let number = editor.tried;
        let call = Call::change(settings::UPDATE, patch);
        self.call(call, move |main, answer| {
            let mine = main
                .usage
                .prices
                .as_ref()
                .is_some_and(|one| one.saving == Some(number));
            if !mine {
                return;
            }
            let said = match answer {
                Ok(saved) => {
                    let took = took(&saved, &changes);
                    main.settings_saved(saved);
                    if took {
                        Said::Saved
                    } else {
                        Said::Failed(super::usage::UNSUPPORTED.to_owned())
                    }
                }
                Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                    Said::Failed("No answer came; it may have been done.".to_owned())
                }
                Err(refusal) => Said::Failed(format!("Not saved: {}", refusal.text)),
            };
            let saved = said == Said::Saved;
            let targets = main.price_targets();
            if let Some(editor) = &mut main.usage.prices {
                editor.saving = None;
                if saved {
                    editor.rows.clear();
                }
                editor.sync(&targets);
                editor.said = Some(said.clone());
            }
            if let Said::Failed(words) = said
                && (main.page() != Some(Page::Usage) || !main.usage.prices_open)
            {
                main.notify(Notice::error(format!("Model prices: {words}")));
            }
            if saved {
                main.load_usage(now);
            }
        });
    }

    /// The settings were read anew.
    pub(crate) fn prices_settings_arrived(&mut self) {
        if self.usage.prices.is_none() {
            return;
        }
        let targets = self.price_targets();
        if let Some(editor) = &mut self.usage.prices
            && !editor.saving()
        {
            editor.sync(&targets);
        }
    }

    /// The page is opened: what was typed and not saved is still there.
    pub(crate) fn prices_opened_page(&mut self) {
        let kept = self.usage.prices.as_ref().is_some_and(|editor| {
            editor.saving() || !editor.drafts(&self.price_targets()).is_empty()
        });
        if !kept {
            self.usage.prices = None;
            self.usage.prices_open = false;
        }
    }

    /// What the page showed last, on this device.
    pub(crate) fn recall_usage_view(&mut self) {
        let Some(kept) = self.kept_choice(kept::KEY) else {
            return;
        };
        let kept = Kept::read(&kept);
        self.usage.metric = match kept.metric {
            "cost" => Metric::Cost,
            "tokens" => Metric::Tokens,
            _ => Metric::Limits,
        };
        self.usage.set_days(kept.days);
        if kept.hidden != self.usage.hidden() {
            self.hide_usage_providers(kept.hidden);
        }
    }

    pub(crate) fn keep_usage_view(&mut self) {
        let kept = Kept {
            metric: match self.usage.metric {
                Metric::Cost => "cost",
                Metric::Tokens => "tokens",
                Metric::Limits => "limits",
            },
            days: self.usage.days(),
            hidden: self.usage.hidden().to_vec(),
        };
        self.keep_preference(kept::KEY, kept.value());
    }
}

/// The settings that came back say what was written. A server too old for it drops it and says
/// nothing.
fn took(saved: &serde_json::Value, changes: &[Change]) -> bool {
    changes.iter().all(|change| match change {
        Change::Price(model, price) => {
            saved["usagePriceOverrides"][model].is_object() == price.is_some()
        }
        Change::Alias(model, to) => saved["usageModelAliases"][model].as_str() == to.as_deref(),
    })
}
