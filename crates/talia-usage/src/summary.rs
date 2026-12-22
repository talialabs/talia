//! Adding records up by day or hour, model and folder
//! (`usage/usageAggregation.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use talia_contracts::{UsageModelFilter, UsageModelSelector};
use talia_contracts_rpc::UsageCostSource;
use talia_prims::collate::locale_compare;
use talia_prims::{DateTimeUtc, Zone, js};

use crate::rates::{self, Model, Split, Table};
use crate::records::{Provider, Record, Speed, Totals};

const HOUR: i64 = 60 * 60 * 1000;

/// What is asked for.
pub(crate) struct Window {
    pub zone: Zone,
    pub since_day: String,
    pub until_day: String,
    /// The exact bounds of a window counted by the hour.
    pub hours: Option<(i64, i64)>,
}

impl Window {
    pub(crate) fn holds(&self, at: i64) -> bool {
        self.place(at).is_some()
    }

    /// The day a record belongs to, and the hour it is in; `None` outside.
    fn place(&self, at: i64) -> Option<(String, Option<i64>)> {
        let hour = match self.hours {
            Some((since, until)) if at < since || at >= until => return None,
            Some((since, _)) => Some((at - since) / HOUR),
            None => None,
        };
        let parts = self.zone.parts(DateTimeUtc::from_millis(at)?);
        let day = format!("{:04}-{:02}-{:02}", parts.year, parts.month, parts.day);
        let inside = hour.is_some() || (day >= self.since_day && day <= self.until_day);
        inside.then_some((day, hour))
    }
}

/// How the user wants models named, priced and left out.
pub(crate) struct Rules {
    pub overrides: HashMap<String, Model>,
    pub aliases: HashMap<String, String>,
    pub filter: Option<UsageModelFilter>,
}

impl Rules {
    /// `resolveModelAliases`: an alias of an alias is followed; a circle
    /// renames nothing.
    pub(crate) fn aliases<'a>(
        given: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> HashMap<String, String> {
        let given: HashMap<&str, &str> = given.collect();
        given
            .keys()
            .filter_map(|model| {
                let mut target = *model;
                for _ in 0..=given.len() {
                    let Some(next) = given.get(target) else {
                        return Some(((*model).to_owned(), target.to_owned()));
                    };
                    target = next;
                }
                None
            })
            .collect()
    }

    /// Asked of the name the provider gave, so that an alias cannot pull a
    /// model in that was left out.
    fn keeps(&self, record: &Record) -> bool {
        let Some(filter) = &self.filter else {
            return true;
        };
        let model = js::trim(&record.model);
        let matches = |selector: &UsageModelSelector| {
            let provider = selector.provider.as_ref().and_then(Option::as_ref);
            selector.model.as_str() == model
                && provider.is_none_or(|provider| provider.as_str() == record.provider.name())
        };
        let any = |list: &Option<Option<Vec<_>>>| {
            let list = list.as_ref().and_then(Option::as_ref)?;
            Some(list.iter().any(matches))
        };
        any(&filter.include).unwrap_or(true) && !any(&filter.exclude).unwrap_or(false)
    }
}

fn selectors(list: &[UsageModelSelector]) -> Vec<UsageModelSelector> {
    let key = |selector: &UsageModelSelector| {
        let provider = selector.provider.as_ref().and_then(Option::as_ref);
        json!([provider, selector.model]).to_string()
    };
    let mut list = list.to_vec();
    list.sort_by_key(key);
    list.dedup_by_key(|selector| key(selector));
    list
}

/// `canonicalModelFilter`: equal filters in one form.
pub(crate) fn canonical(filter: Option<UsageModelFilter>) -> Option<UsageModelFilter> {
    let filter = filter?;
    let include = filter.include.flatten().map(|list| Some(selectors(&list)));
    let exclude = filter
        .exclude
        .flatten()
        .filter(|list| !list.is_empty())
        .map(|list| Some(selectors(&list)));
    (include.is_some() || exclude.is_some()).then_some(UsageModelFilter { include, exclude })
}

#[derive(Default)]
struct Bucket {
    totals: Totals,
    cost: f64,
    saved: f64,
    /// Tokens read from the cache whose saving is known.
    saving: u64,
    split: Option<Split>,
    fast: f64,
    ultrafast: f64,
    premium: f64,
    records: u64,
    unpriced: u64,
    unpriced_tokens: u64,
    reported: u64,
    sessions: HashSet<Arc<str>>,
}

#[allow(clippy::cast_possible_truncation, reason = "kept as a double")]
fn dollars(value: f64) -> f64 {
    // `Math.round(value * 1e6) / 1e6`
    (value * 1e6 + 0.5).floor() / 1e6
}

impl Bucket {
    fn add(&mut self, record: &Record, rules: &Rules, table: &Table) {
        let model = js::trim(&record.model);
        // The list may know the model by another name; the user's own price is
        // under the one that is shown.
        let listed = record
            .priced_as
            .as_deref()
            .and_then(|name| table.find(js::trim(name)))
            .or_else(|| table.find(model));
        let price = rates::price(record, rules.overrides.get(model), listed);
        self.totals.add(&record.totals);
        self.cost += price.cost;
        if let Some(split) = price.split {
            self.split.get_or_insert_default().add(&split);
        }
        match record.speed {
            Speed::Standard => {}
            Speed::Fast => self.fast += price.cost,
            Speed::Ultrafast => self.ultrafast += price.cost,
        }
        self.premium += price.premium;
        if let Some(saved) = price.saved {
            self.saved += saved;
            self.saving += record.totals.cached;
        }
        self.records += 1;
        match price.source {
            UsageCostSource::Unpriced => {
                self.unpriced += 1;
                self.unpriced_tokens += record.totals.all();
            }
            UsageCostSource::ProviderReported => self.reported += 1,
            UsageCostSource::ModelPriced => {}
        }
    }

    fn json(&self, key: &Key) -> Value {
        let mut out = Map::new();
        let mut set = |name: &str, value: Value| out.insert(name.to_owned(), value);
        set("day", json!(key.day));
        if !key.hour.is_empty() {
            set("hourStart", json!(key.hour));
        }
        set("provider", json!(key.provider.name()));
        set("model", json!(&*key.model));
        set("sourcePath", json!(key.folder));
        set(
            "totals",
            json!({
                "uncachedInputTokens": self.totals.input,
                "cachedInputTokens": self.totals.cached,
                "cacheCreationTokens": self.totals.created,
                "outputTokens": self.totals.output,
                "reasoningTokens": self.totals.reasoning,
            }),
        );
        set("costUsd", json!(self.cost));
        set("cacheSavingsUsd", json!(self.saved));
        if self.totals.cached > 0 {
            set("pricedCachedInputTokens", json!(self.saving));
        }
        if let Some(split) = &self.split {
            set(
                "categoryCostUsd",
                json!({
                    "input": dollars(split.input),
                    "cacheRead": dollars(split.cached),
                    "cacheWrite": dollars(split.created),
                    "output": dollars(split.output),
                }),
            );
        }
        for (name, value) in [
            ("fastCostUsd", self.fast),
            ("ultrafastCostUsd", self.ultrafast),
            ("speedPremiumUsd", self.premium),
        ] {
            let value = dollars(value);
            if value != 0.0 {
                set(name, json!(value));
            }
        }
        let source = if self.unpriced == self.records {
            UsageCostSource::Unpriced
        } else if self.reported == self.records {
            UsageCostSource::ProviderReported
        } else {
            UsageCostSource::ModelPriced
        };
        set("costSource", json!(source));
        set("records", json!(self.records));
        set("unpricedRecords", json!(self.unpriced));
        set("unpricedTokens", json!(self.unpriced_tokens));
        set("sessions", json!(self.sessions.len()));
        Value::Object(out)
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    day: String,
    /// When the hour starts; empty for a whole day.
    hour: String,
    provider: Provider,
    model: Arc<str>,
    folder: String,
}

/// Adds records up. A resumed or forked session's transcript repeats those of
/// the one before, so a message counts once over all of them.
pub(crate) struct Sum<'a> {
    window: &'a Window,
    rules: &'a Rules,
    table: &'a Table,
    buckets: IndexMap<Key, Bucket>,
    /// Each message by its key, with the bucket of its first copy; none if
    /// that was outside the window.
    seen: IndexMap<Box<str>, (Record, Option<usize>)>,
}

impl<'a> Sum<'a> {
    pub(crate) fn new(window: &'a Window, rules: &'a Rules, table: &'a Table) -> Self {
        Self {
            window,
            rules,
            table,
            buckets: IndexMap::new(),
            seen: IndexMap::new(),
        }
    }

    /// Whether the record opens something new inside the window.
    pub(crate) fn add(&mut self, record: &Record, folder: &str) -> bool {
        if !self.rules.keeps(record) {
            return false;
        }
        if let Some((held, bucket)) = record.key.as_ref().and_then(|key| self.seen.get_mut(key)) {
            if bucket.is_some() {
                match record.provider {
                    Provider::Grok => held.merge_smallest(record),
                    _ => held.merge(record),
                }
            }
            return false;
        }
        let mut record = record.clone();
        if let Some(name) = self.rules.aliases.get(&*record.model) {
            record.model = name.as_str().into();
            // Priced as the name it now goes by, else as Pi names that one.
            record.priced_as = match (record.provider, self.table.find(name)) {
                (Provider::Pi, None) => name.split_once('/').map(|(_, rate)| rate.into()),
                (Provider::Antigravity, None) => Some(crate::antigravity::rate_model(name).into()),
                _ => None,
            };
        }
        let bucket = self.window.place(record.at).map(|(day, hour)| {
            let hour = self.window.hours.zip(hour).and_then(|((since, _), hour)| {
                DateTimeUtc::from_millis(since + hour * HOUR).map(DateTimeUtc::format_iso)
            });
            let entry = self.buckets.entry(Key {
                day,
                hour: hour.unwrap_or_default(),
                provider: record.provider,
                model: Arc::clone(&record.model),
                folder: folder.to_owned(),
            });
            let index = entry.index();
            let bucket = entry.or_default();
            if !record.session.is_empty() {
                bucket.sessions.insert(Arc::clone(&record.session));
            }
            // One with a key counts when all its copies are known.
            if record.key.is_none() {
                bucket.add(&record, self.rules, self.table);
            }
            index
        });
        if let Some(key) = record.key.clone() {
            self.seen.insert(key, (record, bucket));
        }
        bucket.is_some()
    }

    pub(crate) fn finish(mut self) -> Vec<Value> {
        for (record, bucket) in self.seen.values() {
            let bucket = bucket.and_then(|index| self.buckets.get_index_mut(index));
            if let Some((_, bucket)) = bucket {
                bucket.add(record, self.rules, self.table);
            }
        }
        self.buckets.sort_by(|left, _, right, _| {
            (&left.day, &left.hour)
                .cmp(&(&right.day, &right.hour))
                .then_with(|| locale_compare(left.provider.name(), right.provider.name()))
                .then_with(|| locale_compare(&left.model, &right.model))
        });
        self.buckets
            .iter()
            .map(|(key, bucket)| bucket.json(key))
            .collect()
    }
}
