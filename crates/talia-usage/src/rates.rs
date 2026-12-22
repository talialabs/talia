//! What a model's tokens cost, from LiteLLM's public price list
//! (`usage/usagePricing.ts`).

use std::collections::HashMap;

use indexmap::IndexMap;
use serde_json::{Map, Value};
use talia_contracts::UsageModelPriceOverride;
use talia_contracts_rpc::UsageCostSource;
use talia_prims::js;

use crate::records::{Record, Totals};

/// Dollars a token.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rates {
    input: f64,
    output: f64,
    /// Not every list names it; then it counts as input and saves nothing
    /// that is known.
    cached: Option<f64>,
    created: f64,
    created_1h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Speeds {
    standard: Rates,
    fast: Option<Rates>,
}

/// A model's prices. A request whose prompt is longer than a tier's threshold
/// costs that tier's.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Model {
    base: Speeds,
    /// The highest threshold first.
    tiers: Vec<(u64, Speeds)>,
}

/// Models by the names they go by, lower case.
#[derive(Clone, Debug, Default)]
pub(crate) struct Table(IndexMap<String, Model>);

/// The makers' own APIs, whose price beats a reseller's.
const MAKERS: [&str; 10] = [
    "anthropic",
    "deepseek",
    "gemini",
    "meta",
    "minimax",
    "mistral",
    "moonshot",
    "openai",
    "xai",
    "zai",
];
/// Names that say nothing about which model it was.
const NO_MODEL: [&str; 6] = [
    "<synthetic>",
    "synthetic",
    "opus",
    "sonnet",
    "haiku",
    "fable",
];

impl Rates {
    fn scaled(self, by: f64) -> Self {
        Self {
            input: self.input * by,
            output: self.output * by,
            cached: self.cached.map(|rate| rate * by),
            created: self.created * by,
            created_1h: self.created_1h * by,
        }
    }

    /// `readTokenRates`: what an entry leaves out follows from the prices
    /// without the suffix.
    fn read(entry: &Map<String, Value>, suffix: &str, standard: Option<&Self>) -> Option<Self> {
        let number = |name: &str| entry.get(&format!("{name}{suffix}"))?.as_f64();
        let input = number("input_cost_per_token")?;
        let output = number("output_cost_per_token")?;
        Some(Self::filled(input, output, number, standard))
    }

    fn filled(
        input: f64,
        output: f64,
        number: impl Fn(&str) -> Option<f64>,
        standard: Option<&Self>,
    ) -> Self {
        let standard = standard.filter(|standard| standard.input > 0.0);
        let like = |of: fn(&Self) -> f64| standard.map(|rates| of(rates) / rates.input * input);
        let created = number("cache_creation_input_token_cost")
            .or_else(|| like(|rates| rates.created))
            .unwrap_or(input);
        Self {
            input,
            output,
            cached: number("cache_read_input_token_cost").or_else(|| {
                let standard = standard?;
                Some(standard.cached? / standard.input * input)
            }),
            created,
            created_1h: number("cache_creation_input_token_cost_above_1hr")
                .or_else(|| like(|rates| rates.created_1h))
                .unwrap_or(created),
        }
    }

    /// `mergeTokenRates`: one price, or `None` when the two differ.
    fn merged(&self, other: &Self) -> Option<Self> {
        let same = self.input == other.input
            && self.output == other.output
            && self.cached.unwrap_or(self.input) == other.cached.unwrap_or(other.input)
            && self.created == other.created
            && self.created_1h == other.created_1h;
        same.then(|| Self {
            cached: self.cached.and(other.cached).and(self.cached),
            ..*self
        })
    }
}

impl Speeds {
    fn read(entry: &Map<String, Value>, standard: Rates, suffix: &str) -> Self {
        let multiple = entry
            .get("provider_specific_entry")
            .and_then(|specific| specific.get("fast")?.as_f64())
            .filter(|multiple| *multiple > 0.0);
        let fast = match multiple {
            Some(multiple) => Some(standard.scaled(multiple)),
            None => Rates::read(entry, &format!("{suffix}_priority"), Some(&standard)),
        };
        Self { standard, fast }
    }

    fn merged(&self, other: &Self) -> Option<Self> {
        let fast = match (&self.fast, &other.fast) {
            (Some(own), Some(other)) => Some(own.merged(other)?),
            (own, other) => own.or(*other),
        };
        Some(Self {
            standard: self.standard.merged(&other.standard)?,
            fast,
        })
    }
}

/// `input_cost_per_token_above_<number>k_tokens`, with or without a speed.
fn threshold(key: &str) -> Option<u64> {
    let (number, rest) = key
        .strip_prefix("input_cost_per_token_above_")?
        .split_once("k_tokens")?;
    let known = matches!(rest, "" | "_priority" | "_ultrafast");
    let digits = (1..=7).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit());
    number.parse().ok().filter(|_| known && digits)
}

impl Model {
    fn read(entry: &Map<String, Value>) -> Option<Self> {
        let standard = Rates::read(entry, "", None)?;
        let mut thresholds: Vec<u64> = entry.keys().filter_map(|key| threshold(key)).collect();
        thresholds.sort_unstable_by(|left, right| right.cmp(left));
        thresholds.dedup();
        let tiers = thresholds.into_iter().map(|threshold| {
            let suffix = format!("_above_{threshold}k_tokens");
            let number = |name: &str| entry.get(&format!("{name}{suffix}"))?.as_f64();
            let rates = number("input_cost_per_token").map_or(standard, |input| {
                let output = number("output_cost_per_token").unwrap_or(standard.output);
                Rates::filled(input, output, number, Some(&standard))
            });
            (threshold * 1_000, Speeds::read(entry, rates, &suffix))
        });
        Some(Self {
            tiers: tiers.collect(),
            base: Speeds::read(entry, standard, ""),
        })
    }

    fn merged(&self, other: &Self) -> Option<Self> {
        let tiers = match (self.tiers.as_slice(), other.tiers.as_slice()) {
            ([], tiers) | (tiers, []) => tiers.to_vec(),
            (own, other) if own.len() == other.len() => own
                .iter()
                .zip(other)
                .map(|((from, own), (other_from, other))| {
                    Some((*from, own.merged(other).filter(|_| from == other_from)?))
                })
                .collect::<Option<_>>()?,
            _ => return None,
        };
        Some(Self {
            base: self.base.merged(&other.base)?,
            tiers,
        })
    }

    /// Tiers go by one request; a turn that sums several is judged by their
    /// average.
    fn at(&self, fast: bool, totals: &Totals, calls: u64) -> &Rates {
        let prompt = float(totals.prompt()) / float(calls.max(1));
        let tier = self
            .tiers
            .iter()
            .find(|(threshold, _)| prompt > float(*threshold))
            .map(|(_, speeds)| speeds);
        let speed = |speeds: &'_ Speeds| speeds.fast.is_some() && fast;
        match (tier, &self.base) {
            (Some(tier), _) if speed(tier) => tier.fast.as_ref().unwrap_or(&tier.standard),
            (_, base) if speed(base) => base.fast.as_ref().unwrap_or(&base.standard),
            (Some(tier), _) => &tier.standard,
            (None, base) => &base.standard,
        }
    }
}

fn bare(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

fn is_maker(key: &str) -> bool {
    key.split_once('/')
        .is_some_and(|(maker, _)| MAKERS.contains(&maker))
}

impl Table {
    /// `parseRateTable`. A model without a price for input or output is left
    /// out: its cost would be too low.
    pub(crate) fn parse(document: &Value) -> Self {
        let mut table = Self::default();
        let mut aliases: IndexMap<String, String> = IndexMap::new();
        for (name, entry) in document.as_object().into_iter().flatten() {
            let (Some(entry), key) = (entry.as_object(), js::to_lower_case(js::trim(name))) else {
                continue;
            };
            if key.is_empty() {
                continue;
            }
            match (Model::read(entry), entry.get("alias_of")) {
                (Some(model), _) => {
                    table.0.insert(key, model);
                }
                (None, Some(Value::String(target))) => {
                    aliases.insert(key, js::to_lower_case(js::trim(target)));
                }
                _ => {}
            }
        }
        table.add_bare_names();
        let resolved: Vec<_> = aliases
            .keys()
            .filter(|key| !table.0.contains_key(*key))
            .filter_map(|key| {
                let mut target = aliases.get(key)?;
                for _ in 0..=aliases.len() {
                    if let Some(model) = table.0.get(target) {
                        return Some((key.clone(), model.clone()));
                    }
                    target = aliases.get(target)?;
                }
                None
            })
            .collect();
        table.0.extend(resolved);
        table.add_bare_names();
        table
    }

    /// A model goes by its name without the maker's or reseller's, if they all
    /// ask the same for it.
    fn add_bare_names(&mut self) {
        let mut found: IndexMap<&str, (Option<Model>, bool)> = IndexMap::new();
        for (key, model) in &self.0 {
            let name = match key.contains('/') {
                true => bare(key),
                false => key.strip_prefix("anthropic.").unwrap_or(key),
            };
            if name.is_empty() || name == key || self.0.contains_key(name) {
                continue;
            }
            let maker = is_maker(key);
            match found.get_mut(name) {
                Some((_, true)) if !maker => {}
                Some((held, of_maker)) if maker == *of_maker => {
                    *held = held.as_ref().and_then(|held| held.merged(model));
                }
                _ => {
                    found.insert(name, (Some(model.clone()), maker));
                }
            }
        }
        let found: Vec<_> = found
            .into_iter()
            .filter_map(|(name, (model, _))| Some((name.to_owned(), model?)))
            .collect();
        self.0.extend(found);
    }

    /// The prices the user set, by the model's name as it is.
    pub(crate) fn overrides<'a>(
        prices: impl Iterator<Item = (&'a str, &'a UsageModelPriceOverride)>,
    ) -> HashMap<String, Model> {
        prices
            .map(|(model, prices)| {
                let input = prices.input_cost_per_million_tokens.get();
                let of = |price: Option<f64>| price.unwrap_or(input) / 1_000_000.0;
                let created = of(prices.cache_write_cost_per_million_tokens.map(|p| p.get()));
                let standard = Rates {
                    input: input / 1_000_000.0,
                    output: prices.output_cost_per_million_tokens.get() / 1_000_000.0,
                    cached: Some(of(prices
                        .cache_read_cost_per_million_tokens
                        .map(|p| p.get()))),
                    created,
                    created_1h: created,
                };
                let base = Speeds {
                    standard,
                    fast: None,
                };
                let tiers = Vec::new();
                (js::trim(model).to_owned(), Model { base, tiers })
            })
            .collect()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// `None` for a model that is not listed or not named.
    pub(crate) fn find(&self, model: &str) -> Option<&Model> {
        let key = js::to_lower_case(js::trim(model));
        let key = key.split('[').next().unwrap_or_default();
        let name = bare(key);
        match name.is_empty() || NO_MODEL.contains(&name) {
            true => None,
            false => self.0.get(key),
        }
    }

    /// Whether a newer list may have the model.
    pub(crate) fn lacks(&self, model: &str) -> bool {
        let key = js::to_lower_case(js::trim(model));
        let name = bare(key.split('[').next().unwrap_or_default()).to_owned();
        !name.is_empty() && !NO_MODEL.contains(&name.as_str()) && self.find(model).is_none()
    }
}

/// Dollars by what they were spent on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Split {
    pub input: f64,
    pub cached: f64,
    pub created: f64,
    pub output: f64,
}

impl Split {
    fn of(totals: &Totals, rates: &Rates) -> Self {
        let hour = totals.created_1h.min(totals.created);
        Self {
            input: float(totals.input) * rates.input,
            cached: float(totals.cached) * rates.cached.unwrap_or(rates.input),
            created: float(totals.created - hour) * rates.created + float(hour) * rates.created_1h,
            output: float(totals.output) * rates.output,
        }
    }

    fn sum(&self) -> f64 {
        self.input + self.cached + self.created + self.output
    }

    fn scaled(self, by: f64) -> Self {
        Self {
            input: self.input * by,
            cached: self.cached * by,
            created: self.created * by,
            output: self.output * by,
        }
    }

    pub(crate) fn add(&mut self, other: &Self) {
        self.input += other.input;
        self.cached += other.cached;
        self.created += other.created;
        self.output += other.output;
    }
}

#[allow(clippy::cast_precision_loss, reason = "JavaScript counts in doubles")]
fn float(count: u64) -> f64 {
    count as f64
}

pub(crate) struct Price {
    pub cost: f64,
    pub source: UsageCostSource,
    pub split: Option<Split>,
    /// What the higher speed cost on top.
    pub premium: f64,
    /// What reading from the cache saved, where the list says.
    pub saved: Option<f64>,
}

/// `priceUsageWithCacheSavings`. A price the user set beats what the CLI says,
/// which beats the list.
pub(crate) fn price(record: &Record, own: Option<&Model>, listed: Option<&Model>) -> Price {
    let reported = record.cost.filter(|cost| own.is_none() && *cost >= 0.0);
    let unsplit = |saved| Price {
        cost: reported.unwrap_or(0.0),
        source: match reported {
            Some(_) => UsageCostSource::ProviderReported,
            None => UsageCostSource::Unpriced,
        },
        split: None,
        premium: 0.0,
        saved,
    };
    let Some(model) = own.or(listed) else {
        return unsplit(None);
    };
    let totals = &record.totals;
    let rates = model.at(record.fast, totals, record.calls);
    let saved = rates
        .cached
        .map(|cached| float(totals.cached) * (rates.input - cached));
    let split = Split::of(totals, rates);
    let list = split.sum();
    if reported.is_some() && list <= 0.0 {
        return unsplit(saved);
    }
    let premium = match record.fast {
        true => list - Split::of(totals, model.at(false, totals, record.calls)).sum(),
        false => 0.0,
    };
    let scale = reported.map_or(1.0, |reported| reported / list);
    Price {
        cost: reported.unwrap_or(list),
        source: match reported {
            Some(_) => UsageCostSource::ProviderReported,
            None => UsageCostSource::ModelPriced,
        },
        split: Some(split.scaled(scale)),
        premium: premium * scale,
        saved,
    }
}
