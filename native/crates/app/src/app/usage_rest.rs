//! The rest of the usage page: what it keeps of itself, and own prices of models.

use std::collections::BTreeSet;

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

/// One machine a price can be written to.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub id: String,
    /// The screen that is shown; what it has is read as it is now.
    pub shown: bool,
    pub target: Target,
}

/// What a write to one machine came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Saving,
    Saved,
    /// Nothing was changed there, and why.
    Failed(String),
    /// Sent, and no answer came.
    Unknown,
}

impl Outcome {
    #[must_use]
    pub fn words(&self) -> &str {
        match self {
            Self::Saving => "Saving…",
            Self::Saved => "Saved",
            Self::Failed(why) => why,
            Self::Unknown => "No answer came; it may have been done.",
        }
    }

    #[must_use]
    pub fn failed(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::Unknown)
    }
}

/// A machine a save went to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub id: String,
    pub label: String,
    pub outcome: Outcome,
}

/// One press of "Save changes", with its retries (`SaveAttempt`).
#[derive(Debug)]
pub struct Attempt {
    /// The number of the last press: an answer to an earlier one counts no more.
    pub(super) number: u64,
    /// What was asked for; a retry asks for the same.
    pub(super) drafts: Vec<Draft>,
    pub(super) destinations: Vec<Destination>,
}

/// The dialog "Custom model prices".
#[derive(Debug, Default)]
pub struct Editor {
    rows: Vec<Row>,
    added: u32,
    /// The machines of the page, none when only the shown one is known.
    pub(super) places: Vec<Place>,
    /// Those taken out of "Apply to".
    pub(super) left_out: BTreeSet<String>,
    /// The list of "Apply to" is open.
    applying: bool,
    pub(super) attempt: Option<Attempt>,
    /// The field whose list of model names is open.
    suggesting: Option<(String, Part)>,
}

impl Editor {
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    #[must_use]
    pub fn saving(&self) -> bool {
        self.destinations()
            .iter()
            .any(|one| one.outcome == Outcome::Saving)
    }

    /// The machines a save did not reach, to be tried again.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.destinations().iter().any(|one| one.outcome.failed())
    }

    /// Nothing is edited while a save runs or waits to be tried again.
    #[must_use]
    pub fn locked(&self) -> bool {
        self.saving() || self.failed()
    }

    /// Where the last save went.
    #[must_use]
    pub fn destinations(&self) -> &[Destination] {
        { self.attempt.as_ref() }.map_or(&[], |one| one.destinations.as_slice())
    }

    #[must_use]
    pub fn places(&self) -> &[Place] {
        &self.places
    }

    #[must_use]
    pub fn chosen(&self, id: &str) -> bool {
        !self.left_out.contains(id)
    }

    #[must_use]
    pub fn applying(&self) -> bool {
        self.applying
    }

    /// "Apply to" is not changed once something is written for the machines chosen.
    #[must_use]
    pub fn bound(&self, targets: &[Target]) -> bool {
        self.saving()
            || self.drafts(targets).iter().any(|draft| {
                !draft.is_new || draft.alias.is_some() || draft.values.iter().any(Option::is_some)
            })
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
    /// The server was paired again: what was typed goes over to its new screen. A write that was
    /// waited for has no record there, so it is said to be unanswered.
    pub(crate) fn take_over(&mut self, old: Self) {
        self.prices = old.prices;
        self.prices_open = old.prices_open;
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
    /// Where prices are to be written: the machines of "Apply to".
    #[must_use]
    pub fn price_targets(&self) -> Vec<Target> {
        let editor = self.usage.prices.as_ref();
        let Some(editor) = editor.filter(|editor| !editor.places.is_empty()) else {
            return vec![self.own_price_target()];
        };
        { editor.places.iter() }
            .filter(|place| editor.chosen(&place.id))
            .map(|place| {
                if place.shown {
                    self.own_price_target()
                } else {
                    place.target.clone()
                }
            })
            .collect()
    }

    /// Whether prices can be written to this machine, and why not.
    #[must_use]
    pub fn own_price_target(&self) -> Target {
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
        target
    }

    /// Opens "Custom model prices", with a row for `model` when it has none.
    pub fn open_prices(&mut self, model: Option<&str>) {
        self.usage.picked_closed();
        let targets = self.price_targets();
        let editor = self.usage.prices.get_or_insert_default();
        self.usage.prices_open = true;
        if !editor.locked() {
            editor.attempt = None;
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
            !drafts.is_empty() && errors.is_empty() && !awaiting && able && !editor.locked();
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
        let locked = editor.locked();
        let Some(row) = editor.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        let at = part.at();
        let text = row.fields[at].text.clone();
        let rate = matches!(part, Part::Rate(_));
        if locked || rate && !prices::is_edit(&row.last[at], &text) {
            let last = row.last[at].clone();
            row.fields[at] = TextEdit::new(last);
            return;
        }
        row.last[at] = text;
        row.typed[at] = true;
        editor.attempt = None;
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
        if editor.locked() {
            return;
        }
        let Some(row) = editor.rows.iter_mut().find(|row| row.id == id) else {
            return;
        };
        row.show(part, name);
        row.typed[part.at()] = true;
        editor.attempt = None;
    }

    /// Returns the row's id, where one was added.
    pub fn add_price_row(&mut self) -> Option<String> {
        let editor = self.usage.prices.as_mut()?;
        if editor.locked() {
            return None;
        }
        editor.attempt = None;
        editor.add_row("");
        editor.rows.last().map(|row| row.id.clone())
    }

    /// A new row goes; a saved one is marked to be taken back, or no more.
    pub fn remove_price_row(&mut self, id: &str) {
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        if editor.locked() {
            return;
        }
        editor.attempt = None;
        editor.rows.retain(|row| !(row.is_new && row.id == id));
        if let Some(row) = editor.rows.iter_mut().find(|row| row.id == id) {
            row.removed = !row.removed;
        }
    }

    pub fn discard_prices(&mut self) {
        if let Some(editor) = &self.usage.prices
            && !editor.saving()
        {
            let kept = Editor {
                places: editor.places.clone(),
                left_out: editor.left_out.clone(),
                ..Editor::default()
            };
            self.usage.prices = Some(Box::new(kept));
            self.open_prices(None);
        }
    }

    /// The machines "Apply to" offers are known. `left_out`: those the dialog begins without.
    pub(super) fn price_places(&mut self, places: Vec<Place>, left_out: Option<BTreeSet<String>>) {
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        editor.places = places;
        if let Some(left_out) = left_out {
            editor.left_out = left_out;
        }
        let targets = self.price_targets();
        if let Some(editor) = &mut self.usage.prices
            && !editor.locked()
        {
            editor.sync(&targets);
        }
    }

    /// Notes what a press of "Save changes" goes to: its number, what it asks, and the machines.
    pub(super) fn begin_price_save(
        &mut self,
        origin: &str,
    ) -> Option<(u64, Vec<Draft>, Vec<String>)> {
        let table = self.price_table()?;
        let editor = self.usage.prices.as_ref()?;
        let number = self.usage.price_tries + 1;
        let (drafts, destinations) =
            if let Some(attempt) = editor.attempt.as_ref().filter(|_| editor.failed()) {
                if editor.saving() {
                    return None;
                }
                (attempt.drafts.clone(), attempt.destinations.clone())
            } else {
                if !table.may_save {
                    return None;
                }
                let chosen: Vec<(String, String)> = if editor.places.is_empty() {
                    vec![(origin.to_owned(), self.environment.clone())]
                } else {
                    { editor.places.iter() }
                        .filter(|one| editor.chosen(&one.id))
                        .map(|one| (one.id.clone(), one.target.label.clone()))
                        .collect()
                };
                let destinations = chosen.into_iter().map(|(id, label)| Destination {
                    id,
                    label,
                    outcome: Outcome::Saving,
                });
                (editor.drafts(&table.targets), destinations.collect())
            };
        let mut destinations: Vec<Destination> = destinations;
        let mut ids = Vec::new();
        for one in &mut destinations {
            if one.outcome != Outcome::Saved {
                one.outcome = Outcome::Saving;
                ids.push(one.id.clone());
            }
        }
        self.usage.price_tries = number;
        self.usage.prices.as_mut()?.attempt = Some(Attempt {
            number,
            drafts: drafts.clone(),
            destinations,
        });
        Some((number, drafts, ids))
    }

    /// Machines of the save answered.
    pub(super) fn heard_price_writes(&mut self, news: &[(String, Outcome)], now: Millis) {
        let editor = self.usage.prices.as_mut();
        let Some(attempt) = editor.and_then(|editor| editor.attempt.as_mut()) else {
            return;
        };
        for (id, outcome) in news {
            for one in attempt.destinations.iter_mut().filter(|one| one.id == *id) {
                one.outcome = outcome.clone();
            }
        }
        if (attempt.destinations.iter()).all(|one| one.outcome != Outcome::Saving) {
            self.prices_settled(now);
        }
    }

    /// "Apply to" opens or closes.
    pub fn show_price_places(&mut self, open: bool) {
        if let Some(editor) = &mut self.usage.prices {
            editor.applying = open;
        }
    }

    /// Takes `left_out` out of "Apply to".
    pub(super) fn leave_out_of_prices(&mut self, left_out: BTreeSet<String>) {
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        if editor.saving() {
            return;
        }
        editor.left_out = left_out;
        editor.attempt = None;
        let targets = self.price_targets();
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        let custom: BTreeSet<&str> = targets.iter().flat_map(Target::models).collect();
        // A row opened for a model only goes when the machines chosen now have one for it.
        editor.rows.retain(|row| {
            let draft = row.draft(&targets);
            !(row.is_new
                && draft.alias.is_none()
                && draft.values.iter().all(Option::is_none)
                && custom.contains(row.model()))
        });
        editor.sync(&targets);
    }

    /// Writes one machine's share of a save, over its own connection. What comes of it is kept here
    /// for the screen `origin`, which asked.
    pub(super) fn write_prices(&mut self, origin: &str, number: u64, drafts: &[Draft]) {
        let target = self.own_price_target();
        let (changes, errors) = prices::changes(&target, drafts);
        let issue = errors.into_values().next();
        let maps = changes.iter().any(|one| matches!(one, Change::Alias(..)));
        let why = if let Some(why) = &target.unavailable {
            Some(why.clone())
        } else if maps && target.aliases.is_none() {
            Some("Update server to map models".to_owned())
        } else {
            issue.map(|issue| prices::words(issue, std::slice::from_ref(&target.label)))
        };
        let outcome = match (&why, prices::patch(&changes)) {
            (Some(why), _) => Outcome::Failed(format!("Not saved: {why}")),
            (None, None) => Outcome::Saved,
            (None, Some(patch)) => {
                let origin = origin.to_owned();
                (self.usage.price_writes).insert(origin.clone(), (number, Outcome::Saving));
                let call = Call::change(settings::UPDATE, patch);
                self.call(call, move |main, answer| {
                    let outcome = match answer {
                        Ok(saved) => {
                            let took = took(&saved, &changes);
                            main.settings_saved(saved);
                            if took {
                                Outcome::Saved
                            } else {
                                Outcome::Failed(super::usage::UNSUPPORTED.to_owned())
                            }
                        }
                        Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                            Outcome::Unknown
                        }
                        Err(refusal) => Outcome::Failed(format!("Not saved: {}", refusal.text)),
                    };
                    let write = main.usage.price_writes.get_mut(&origin);
                    if let Some(write) = write.filter(|write| write.0 == number) {
                        write.1 = outcome;
                    }
                });
                return;
            }
        };
        (self.usage.price_writes).insert(origin.to_owned(), (number, outcome));
    }

    /// Every machine of a save has answered. `now`: the figures are counted again.
    pub(super) fn prices_settled(&mut self, now: Millis) {
        let targets = self.price_targets();
        let Some(editor) = &mut self.usage.prices else {
            return;
        };
        let failed: Vec<String> = { editor.destinations().iter() }
            .filter(|one| one.outcome.failed())
            .map(|one| format!("{}: {}", one.label, one.outcome.words()))
            .collect();
        let saved = editor
            .destinations()
            .iter()
            .any(|one| one.outcome == Outcome::Saved);
        if failed.is_empty() {
            editor.rows.clear();
        }
        editor.sync(&targets);
        if !failed.is_empty() && (self.page() != Some(Page::Usage) || !self.usage.prices_open) {
            self.notify(Notice::error(format!("Model prices: {}", failed.join(" "))));
        }
        if saved {
            self.load_usage(now);
        }
    }

    /// The settings were read anew.
    pub(crate) fn prices_settings_arrived(&mut self) {
        if self.usage.prices.is_none() {
            return;
        }
        let targets = self.price_targets();
        if let Some(editor) = &mut self.usage.prices
            && !editor.locked()
        {
            editor.sync(&targets);
        }
    }

    /// The page is opened: what was typed and not saved is still there.
    pub(crate) fn prices_opened_page(&mut self) {
        let kept = self.usage.prices.as_ref().is_some_and(|editor| {
            editor.locked() || !editor.drafts(&self.price_targets()).is_empty()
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
