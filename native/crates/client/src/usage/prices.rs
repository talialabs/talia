//! Own prices of models, and models counted as another: what a field may hold, what the table of
//! them says, and what a save sends. As the web app's `usagePriceForm.ts` and `usagePriceTable.ts`
//! have it; what their code says of made-up input is in
//! `tests/upstream/expected/usage-prices.json`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value, json};

/// The four rates, in USD per million tokens: their key in the settings, their name, and whether a
/// blank one is allowed (the input's is then used).
pub const FIELDS: [(&str, &str, bool); 4] = [
    ("inputCostPerMillionTokens", "Input", false),
    ("outputCostPerMillionTokens", "Output", false),
    ("cacheReadCostPerMillionTokens", "Cache read", true),
    ("cacheWriteCostPerMillionTokens", "Cache write", true),
];

/// Input, output, cache read, cache write; the first two are always there.
pub type Price = [Option<f64>; 4];

/// What one server has, and why nothing can be written to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub label: String,
    /// Unknown until its settings are there.
    pub prices: Option<BTreeMap<String, Price>>,
    /// Unknown too on a server that cannot map one model to another.
    pub aliases: Option<BTreeMap<String, String>>,
    pub unavailable: Option<String>,
}

impl Target {
    /// From a server's configuration.
    #[must_use]
    pub fn read(label: &str, config: &Value) -> Self {
        let settings = &config["settings"];
        let prices = settings.is_object().then(|| {
            let all = settings["usagePriceOverrides"].as_object();
            all.into_iter()
                .flatten()
                .map(|(model, price)| {
                    let price = FIELDS.map(|(key, ..)| price[key].as_f64());
                    (model.clone(), price)
                })
                .collect()
        });
        let maps = config["environment"]["capabilities"]["usageModelAliases"] == true;
        let aliases = (maps && settings.is_object()).then(|| {
            let all = settings["usageModelAliases"].as_object();
            all.into_iter()
                .flatten()
                .filter_map(|(model, to)| Some((model.clone(), to.as_str()?.to_owned())))
                .collect()
        });
        Self {
            label: label.to_owned(),
            prices,
            aliases,
            unavailable: None,
        }
    }

    fn price(&self, model: &str) -> Option<&Price> {
        self.prices.as_ref()?.get(model)
    }

    fn alias(&self, model: &str) -> Option<&str> {
        Some(self.aliases.as_ref()?.get(model)?)
    }

    /// The models that have a price or a mapping of their own.
    #[must_use]
    pub fn models(&self) -> BTreeSet<&str> {
        let priced = self.prices.iter().flatten().map(|(model, _)| model);
        let mapped = self.aliases.iter().flatten().map(|(model, _)| model);
        priced.chain(mapped).map(String::as_str).collect()
    }
}

/// A row as it was edited. What is absent keeps what each server has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub id: String,
    pub model: String,
    pub is_new: bool,
    pub values: [Option<String>; 4],
    /// "Map to"; blank removes the mapping.
    pub alias: Option<String>,
    pub removed: bool,
}

impl Draft {
    /// A new row in which nothing was written.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.is_new
            && self.model.trim().is_empty()
            && self.alias.as_deref().unwrap_or_default().trim().is_empty()
            && self
                .values
                .iter()
                .flatten()
                .all(|one| one.trim().is_empty())
    }
}

/// `None` removes the model's own price or mapping.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Price(String, Option<Price>),
    Alias(String, Option<String>),
}

/// Why a row cannot be saved on one server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    ModelId,
    SameModel,
    Invalid,
    Mapped,
    Cycle,
    /// The field, by its place in [`FIELDS`].
    Required(usize),
}

/// What a field of a rate says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rate {
    Blank,
    Bad,
    Value(f64),
}

fn digits(text: &[u8]) -> usize {
    text.iter().take_while(|one| one.is_ascii_digit()).count()
}

/// The length of `12`, `12.`, `12.5` or `.5` at the start; with `comma`, of `12,5` too. Zero when
/// there is no digit.
fn number_at(text: &[u8], comma: bool) -> usize {
    let whole = digits(text);
    let point = matches!(text.get(whole), Some(b'.')) || comma && text.get(whole) == Some(&b',');
    if !point {
        return whole;
    }
    let rest = digits(&text[whole + 1..]);
    if whole == 0 && rest == 0 {
        0
    } else {
        whole + 1 + rest
    }
}

/// `e`, a sign or none, and digits, from here to the end; `open`: the digits may still be missing.
fn exponent(text: &[u8], open: bool) -> bool {
    let [b'e' | b'E', rest @ ..] = text else {
        return false;
    };
    let rest = match rest {
        [b'+' | b'-', rest @ ..] => rest,
        rest => rest,
    };
    (open || !rest.is_empty()) && digits(rest) == rest.len()
}

/// Whether a field may go from `previous` to `next`: digits of a number as it is typed, and any
/// deletion.
#[must_use]
pub fn is_edit(previous: &str, next: &str) -> bool {
    let text = next.trim().as_bytes();
    let at = number_at(text, true);
    let plain = at == text.len() || matches!(text, [b'.' | b',']);
    if plain || at > 0 && exponent(&text[at..], true) {
        return true;
    }
    let (previous, next): (Vec<char>, Vec<char>) =
        (previous.chars().collect(), next.chars().collect());
    if next.len() >= previous.len() {
        return false;
    }
    let start = { next.iter().zip(&previous) }
        .take_while(|(one, other)| one == other)
        .count();
    next[start..] == previous[previous.len() - (next.len() - start)..]
}

#[must_use]
pub fn parse_rate(text: &str) -> Rate {
    let raw = text.trim().replacen(',', ".", 1);
    if raw.is_empty() {
        return Rate::Blank;
    }
    let bytes = raw.as_bytes();
    let at = number_at(bytes, false);
    if at == 0 || (at < bytes.len() && !exponent(&bytes[at..], false)) {
        return Rate::Bad;
    }
    let Ok(value) = raw.parse::<f64>() else {
        return Rate::Bad;
    };
    let tiny = value == 0.0 && bytes[..at].iter().any(|one| (b'1'..=b'9').contains(one));
    if !value.is_finite() || tiny {
        return Rate::Bad;
    }
    Rate::Value(value)
}

/// A number as `Number.prototype.toString` writes it.
fn written(value: f64) -> String {
    if value != 0.0 && !(1e-6..1e21).contains(&value.abs()) {
        let out = format!("{value:e}");
        return match out.split_once('e') {
            Some((head, power)) if !power.starts_with('-') => format!("{head}e+{power}"),
            _ => out,
        };
    }
    format!("{value}")
}

/// The four fields of a price; blank where there is none.
#[must_use]
pub fn form(price: Option<&Price>) -> [String; 4] {
    std::array::from_fn(|at| {
        let rate = price.and_then(|price| price[at]);
        rate.map(written).unwrap_or_default()
    })
}

/// The price these fields make, when the input and the output are there and all are numbers.
#[must_use]
pub fn parse(model: &str, fields: &[String; 4]) -> Option<Price> {
    if model.trim().is_empty() {
        return None;
    }
    let mut price = [None; 4];
    for (at, field) in fields.iter().enumerate() {
        match parse_rate(field) {
            Rate::Bad => return None,
            Rate::Blank if !FIELDS[at].2 => return None,
            Rate::Blank => {}
            Rate::Value(value) => price[at] = Some(value),
        }
    }
    Some(price)
}

/// What a cell of the table holds and, when it is empty, says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub value: String,
    pub placeholder: &'static str,
}

fn blank(placeholder: &'static str) -> Cell {
    Cell {
        value: String::new(),
        placeholder,
    }
}

/// The "Map to" cell of a model, over the chosen servers.
#[must_use]
pub fn alias_cell(targets: &[Target], model: &str) -> Cell {
    if targets.iter().any(|one| one.aliases.is_none()) {
        return blank("Unavailable");
    }
    let mut values = targets.iter().map(|one| one.alias(model).unwrap_or(""));
    let first = values.next().unwrap_or("");
    if values.any(|one| one != first) {
        return blank("Mixed");
    }
    Cell {
        value: first.to_owned(),
        placeholder: "None",
    }
}

/// The cell of one rate of a model.
#[must_use]
pub fn cell(targets: &[Target], model: &str, field: usize) -> Cell {
    if targets.iter().any(|one| one.prices.is_none()) {
        return blank("Unavailable");
    }
    let mut values = targets.iter().map(|one| {
        one.price(model)
            .map(|price| form(Some(price))[field].clone())
    });
    let first = values.next().unwrap_or(None);
    if values.any(|one| one != first) {
        return blank("Mixed");
    }
    let placeholder = match &first {
        None => "Automatic",
        Some(_) if FIELDS[field].2 => "Input rate",
        Some(_) => "0.00",
    };
    Cell {
        value: first.unwrap_or_default(),
        placeholder,
    }
}

/// What saving these rows changes on one server, and which rows it cannot.
#[must_use]
pub fn changes(target: &Target, drafts: &[Draft]) -> (Vec<Change>, HashMap<String, Issue>) {
    let mut changes = Vec::new();
    let mut errors = HashMap::new();
    for draft in drafts.iter().filter(|draft| !draft.is_empty()) {
        let model = draft.model.trim();
        let current = target.alias(model);
        let priced = target.price(model);
        if draft.removed {
            if priced.is_some() {
                changes.push(Change::Price(model.to_owned(), None));
            }
            if current.is_some() {
                changes.push(Change::Alias(model.to_owned(), None));
            }
            continue;
        }
        let typed = draft
            .values
            .iter()
            .flatten()
            .any(|one| !one.trim().is_empty());
        let alias = draft.alias.as_deref().or(current).unwrap_or("").trim();
        if !alias.is_empty() {
            if draft.alias.is_none() && typed {
                errors.insert(draft.id.clone(), Issue::Mapped);
            } else if model.is_empty() {
                errors.insert(draft.id.clone(), Issue::ModelId);
            } else if alias == model {
                errors.insert(draft.id.clone(), Issue::SameModel);
            } else {
                if Some(alias) != current {
                    changes.push(Change::Alias(model.to_owned(), Some(alias.to_owned())));
                }
                if priced.is_some() {
                    changes.push(Change::Price(model.to_owned(), None));
                }
            }
            continue;
        }
        if current.is_some() {
            changes.push(Change::Alias(model.to_owned(), None));
        }
        if (current.is_some() || !draft.is_new) && priced.is_none() && !typed {
            continue;
        }
        let original = form(priced);
        let fields: [String; 4] = std::array::from_fn(|at| {
            let typed = draft.values[at].as_ref();
            typed.unwrap_or(&original[at]).clone()
        });
        let Some(price) = parse(model, &fields) else {
            // A typed non-number is said even while another price is blank.
            let missing = (0..4).find(|&at| !FIELDS[at].2 && fields[at].trim().is_empty());
            let numbers = fields.iter().all(|one| parse_rate(one) != Rate::Bad);
            let issue = match missing {
                _ if model.is_empty() => Issue::ModelId,
                Some(at) if numbers => Issue::Required(at),
                _ => Issue::Invalid,
            };
            errors.insert(draft.id.clone(), issue);
            continue;
        };
        if form(Some(&price)) != original {
            changes.push(Change::Price(model.to_owned(), Some(price)));
        }
    }
    // The whole batch is looked at, so that one save can take a mapping away and turn it round.
    let mut aliases: BTreeMap<&str, &str> = { target.aliases.iter().flatten() }
        .map(|(from, to)| (from.as_str(), to.as_str()))
        .collect();
    for change in &changes {
        match change {
            Change::Alias(model, None) => {
                aliases.remove(model.as_str());
            }
            Change::Alias(model, Some(to)) => {
                aliases.insert(model, to);
            }
            Change::Price(..) => {}
        }
    }
    for draft in drafts {
        if draft.removed || errors.contains_key(&draft.id) {
            continue;
        }
        let mut model = draft.model.trim();
        let mut seen = BTreeSet::new();
        while let Some(to) = aliases.get(model) {
            if !seen.insert(model) {
                errors.insert(draft.id.clone(), Issue::Cycle);
                break;
            }
            model = to;
        }
    }
    (changes, errors)
}

/// `Intl.ListFormat`'s "and" for English.
fn conjunction(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [one, other] => format!("{one} and {other}"),
        [head @ .., last] => format!("{}, and {last}", head.join(", ")),
    }
}

/// `targets` names the servers an issue is limited to; none means every chosen one.
#[must_use]
pub fn words(issue: Issue, targets: &[String]) -> String {
    let target = conjunction(targets);
    match issue {
        Issue::ModelId => "Enter a model ID.".to_owned(),
        Issue::SameModel => "Map to a different model.".to_owned(),
        Issue::Invalid => "Use non-negative numbers for prices.".to_owned(),
        Issue::Required(at) if targets.is_empty() => format!("{} is required.", FIELDS[at].1),
        Issue::Required(at) => format!("{} is required on {target}.", FIELDS[at].1),
        Issue::Cycle if targets.is_empty() => "Model mappings cannot form a cycle.".to_owned(),
        Issue::Cycle => format!("Model mappings cannot form a cycle on {target}."),
        Issue::Mapped if targets.len() == 1 => format!(
            "{target} maps this model. Remove it from \"Apply to\" or clear its mapping first."
        ),
        Issue::Mapped => format!(
            "{target} map this model. Remove them from \"Apply to\" or clear their mappings first."
        ),
    }
}

/// What a row says is wrong with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowError {
    pub message: String,
    /// Only prices are still missing, as while the row is being filled in.
    pub incomplete: bool,
}

/// Every server checks for itself; a row gets one message that covers all of them.
#[must_use]
pub fn errors(targets: &[Target], drafts: &[Draft]) -> HashMap<String, RowError> {
    let checked: Vec<&Target> = { targets.iter() }
        .filter(|one| one.unavailable.is_none() && one.prices.is_some())
        .collect();
    let mut found: HashMap<String, Vec<(Issue, Vec<String>)>> = HashMap::new();
    for target in &checked {
        for (id, issue) in changes(target, drafts).1 {
            let issues = found.entry(id).or_default();
            match issues.iter_mut().find(|(one, _)| *one == issue) {
                Some((_, labels)) => labels.push(target.label.clone()),
                None => issues.push((issue, vec![target.label.clone()])),
            }
        }
    }
    found
        .into_iter()
        .map(|(id, issues)| {
            let incomplete =
                { issues.iter() }.all(|(issue, _)| matches!(issue, Issue::Required(_)));
            let message: Vec<String> = issues
                .into_iter()
                .map(|(issue, labels)| {
                    // A mapping lives on particular servers, so its message always says which.
                    let all = issue != Issue::Mapped && labels.len() == checked.len();
                    words(issue, if all { &[] } else { &labels })
                })
                .collect();
            let error = RowError {
                message: message.join(" "),
                incomplete,
            };
            (id, error)
        })
        .collect()
}

/// As `JSON.stringify` writes it: a whole number without a point.
#[expect(clippy::cast_possible_truncation, reason = "whole and small")]
fn number(rate: f64) -> Value {
    if rate.fract() == 0.0 && rate.abs() < 9e15 {
        json!(rate as i64)
    } else {
        json!(rate)
    }
}

/// The payload of `server.updateSettings` that makes these changes; none for none.
#[must_use]
pub fn patch(changes: &[Change]) -> Option<Value> {
    let (mut prices, mut aliases) = (Map::new(), Map::new());
    for change in changes {
        match change {
            Change::Price(model, price) => {
                let price = price.map_or(Value::Null, |price| {
                    let rates = { FIELDS.iter().zip(price) }
                        .filter_map(|(field, rate)| Some((field.0.to_owned(), number(rate?))));
                    Value::Object(rates.collect())
                });
                prices.insert(model.clone(), price);
            }
            Change::Alias(model, to) => {
                aliases.insert(model.clone(), json!(to));
            }
        }
    }
    let mut patch = Map::new();
    if !prices.is_empty() {
        patch.insert("usagePriceOverrides".into(), prices.into());
    }
    if !aliases.is_empty() {
        patch.insert("usageModelAliases".into(), aliases.into());
    }
    (!patch.is_empty()).then(|| json!({ "patch": patch }))
}

#[cfg(test)]
mod tests;
