//! Adding records up by day or hour, model and folder
//! (`usage/usageAggregation.ts`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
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
        self.hour(at).is_some_and(|hour| {
            let date = self.date(at);
            date.and_then(|date| self.day(date, hour)).is_some()
        })
    }

    /// The hour of the window `at` is in, which only one counted by the hour
    /// has; `None` outside.
    fn hour(&self, at: i64) -> Option<Option<i64>> {
        match self.hours {
            Some((since, until)) if at < since || at >= until => None,
            Some((since, _)) => Some(Some((at - since) / HOUR)),
            None => Some(None),
        }
    }

    fn date(&self, at: i64) -> Option<Date> {
        let parts = self.zone.parts(DateTimeUtc::from_millis(at)?);
        Some((parts.year, parts.month, parts.day))
    }

    /// The day as it is written; `None` outside.
    fn day(&self, (year, month, day): Date, hour: Option<i64>) -> Option<String> {
        let day = format!("{year:04}-{month:02}-{day:02}");
        let inside = hour.is_some() || (day >= self.since_day && day <= self.until_day);
        inside.then_some(day)
    }
}

/// Year, month and day.
type Date = (i64, i64, i64);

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
    fn add(&mut self, record: &Record, (own, listed): Priced<'_>) {
        let price = rates::price(record, own, listed);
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

/// The user's own price of a model, and that of the list.
type Priced<'a> = (Option<&'a Model>, Option<&'a Model>);

/// A record as it was read. It is copied only where it has to differ: there are
/// hundreds of thousands, and copying each took most of the time of an answer.
pub(crate) enum Held<'a> {
    Read(&'a Record),
    Own(Box<Record>),
}

impl Deref for Held<'_> {
    type Target = Record;

    fn deref(&self) -> &Record {
        match self {
            Self::Read(record) => record,
            Self::Own(record) => record,
        }
    }
}

impl<'a> Held<'a> {
    fn own(&mut self) -> &mut Record {
        if let Self::Read(record) = self {
            *self = Self::Own(Box::new(record.clone()));
        }
        match self {
            Self::Own(record) => record,
            Self::Read(_) => unreachable!("made its own above"),
        }
    }

    fn key(&self) -> Option<Cow<'a, str>> {
        match self {
            Self::Read(record) => record.key.as_deref().map(Cow::Borrowed),
            Self::Own(record) => record.key.as_deref().map(|key| Cow::Owned(key.to_owned())),
        }
    }

    /// Most copies of a message say the same as the first.
    fn merge(&mut self, copy: &Record) {
        let same = self.totals == copy.totals && self.cost == copy.cost && self.calls == copy.calls;
        if same {
            return;
        }
        match copy.provider {
            Provider::Grok => self.own().merge_smallest(copy),
            _ => self.own().merge(copy),
        }
    }
}

/// Where the last record went: the next one of a transcript mostly goes there
/// too.
struct Last<'a> {
    date: Date,
    hour: Option<i64>,
    provider: Provider,
    model: Arc<str>,
    folder: &'a str,
    session: Arc<str>,
    bucket: usize,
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
    seen: IndexMap<Cow<'a, str>, (Held<'a>, Option<usize>)>,
    last: Option<Last<'a>>,
    /// The prices of the last model, by its name and the one in the list.
    priced: Option<(Arc<str>, Option<Arc<str>>, Priced<'a>)>,
}

impl<'a> Sum<'a> {
    /// `records` is how many there are at most.
    pub(crate) fn new(
        window: &'a Window,
        rules: &'a Rules,
        table: &'a Table,
        records: usize,
    ) -> Self {
        Self {
            window,
            rules,
            table,
            buckets: IndexMap::new(),
            seen: IndexMap::with_capacity(records),
            last: None,
            priced: None,
        }
    }

    /// Whether the record opens something new inside the window.
    pub(crate) fn add(&mut self, mut record: Held<'a>, folder: &'a str) -> bool {
        if !self.rules.keeps(&record) {
            return false;
        }
        if let Some((held, bucket)) = record.key.as_deref().and_then(|key| self.seen.get_mut(key)) {
            if bucket.is_some() {
                held.merge(&record);
            }
            return false;
        }
        let key = record.key();
        if let Some(name) = self.rules.aliases.get(&*record.model) {
            let record = record.own();
            record.model = name.as_str().into();
            // Priced as the name it now goes by, else as Pi names that one.
            record.priced_as = match (record.provider, self.table.find(name)) {
                (Provider::Pi, None) => name.split_once('/').map(|(_, rate)| rate.into()),
                (Provider::Antigravity, None) => Some(crate::antigravity::rate_model(name).into()),
                _ => None,
            };
        }
        let bucket = self.bucket(&record, folder);
        match (key, bucket) {
            // It counts when all its copies are known.
            (Some(key), _) => {
                self.seen.insert(key, (record, bucket));
            }
            (None, Some(index)) => self.count(&record, index),
            (None, None) => {}
        }
        bucket.is_some()
    }

    /// The bucket the record belongs in; `None` outside the window.
    fn bucket(&mut self, record: &Record, folder: &'a str) -> Option<usize> {
        let hour = self.window.hour(record.at)?;
        let date = self.window.date(record.at)?;
        let last = self.last.as_ref().filter(|last| {
            last.date == date
                && last.hour == hour
                && last.provider == record.provider
                && last.model == record.model
                && last.folder == folder
        });
        if let Some(last) = last
            && last.session == record.session
        {
            return Some(last.bucket);
        }
        let index = match last {
            Some(last) => last.bucket,
            None => {
                let start = self.window.hours.zip(hour).and_then(|((since, _), hour)| {
                    DateTimeUtc::from_millis(since + hour * HOUR).map(DateTimeUtc::format_iso)
                });
                let entry = self.buckets.entry(Key {
                    day: self.window.day(date, hour)?,
                    hour: start.unwrap_or_default(),
                    provider: record.provider,
                    model: Arc::clone(&record.model),
                    folder: folder.to_owned(),
                });
                let index = entry.index();
                entry.or_default();
                index
            }
        };
        if !record.session.is_empty()
            && let Some((_, bucket)) = self.buckets.get_index_mut(index)
        {
            bucket.sessions.insert(Arc::clone(&record.session));
        }
        self.last = Some(Last {
            date,
            hour,
            provider: record.provider,
            model: Arc::clone(&record.model),
            folder,
            session: Arc::clone(&record.session),
            bucket: index,
        });
        Some(index)
    }

    fn count(&mut self, record: &Record, index: usize) {
        let priced = self.priced(record);
        if let Some((_, bucket)) = self.buckets.get_index_mut(index) {
            bucket.add(record, priced);
        }
    }

    fn priced(&mut self, record: &Record) -> Priced<'a> {
        if let Some((model, name, priced)) = &self.priced
            && *model == record.model
            && *name == record.priced_as
        {
            return *priced;
        }
        let (rules, table) = (self.rules, self.table);
        let model = js::trim(&record.model);
        // The list may know the model by another name; the user's own price is
        // under the one that is shown.
        let listed = record
            .priced_as
            .as_deref()
            .and_then(|name| table.find(js::trim(name)))
            .or_else(|| table.find(model));
        let priced = (rules.overrides.get(model), listed);
        let names = (Arc::clone(&record.model), record.priced_as.clone());
        self.priced = Some((names.0, names.1, priced));
        priced
    }

    pub(crate) fn finish(mut self) -> Vec<Value> {
        for (record, bucket) in std::mem::take(&mut self.seen).values() {
            if let Some(index) = bucket {
                self.count(record, *index);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(key: Option<&str>, at: i64, model: &str, session: &str, output: u64) -> Record {
        Record {
            provider: Provider::Claude,
            at,
            model: model.into(),
            priced_as: None,
            session: session.into(),
            totals: Totals {
                output,
                ..Totals::default()
            },
            cost: None,
            speed: Speed::Standard,
            calls: 0,
            key: key.map(Into::into),
            unresolved: None,
        }
    }

    fn rules(aliases: &[(&str, &str)]) -> Rules {
        Rules {
            overrides: HashMap::new(),
            aliases: Rules::aliases(aliases.iter().copied()),
            filter: None,
        }
    }

    fn window(since: &str, until: &str) -> Window {
        Window {
            zone: Zone::utc(),
            since_day: since.to_owned(),
            until_day: until.to_owned(),
            hours: None,
        }
    }

    const DAY: i64 = 24 * HOUR;

    /// An answer over files that did not change took five times upstream's, as
    /// each of their records was copied.
    #[test]
    fn a_record_is_copied_only_where_a_copy_of_its_message_says_more() {
        let read: Vec<_> = (0..100)
            .flat_map(|at| {
                let key = format!("message {at}");
                let more = if at == 7 { 9 } else { 5 };
                [5, more, 5].map(|output| record(Some(&key), at, "a", "one", output))
            })
            .collect();
        let (window, rules, table) = (
            window("1970-01-01", "1970-01-02"),
            rules(&[]),
            Table::default(),
        );
        let mut sum = Sum::new(&window, &rules, &table, read.len());
        for record in &read {
            sum.add(Held::Read(record), "/a");
        }
        let own: Vec<_> = sum
            .seen
            .iter()
            .filter(|(key, (held, _))| matches!(held, Held::Own(_)) || matches!(key, Cow::Owned(_)))
            .map(|(key, _)| &**key)
            .collect();
        assert_eq!(own, ["message 7"]);
        let buckets = sum.finish();
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0]["records"], 100);
        assert_eq!(buckets[0]["totals"]["outputTokens"], 99 * 5 + 9);
    }

    /// The place of the record before is only taken for one that belongs there.
    #[test]
    fn records_that_take_turns_go_each_to_its_own_bucket() {
        let read = [
            record(None, 0, "a", "one", 1),
            record(None, 1, "a", "two", 2),
            record(None, 2, "b", "one", 4),
            record(None, DAY, "a", "one", 8),
            record(None, 3, "a", "one", 16),
            record(None, 9 * DAY, "a", "one", 32),
            record(None, 4, "old", "", 64),
            record(None, 5, "a", "one", 128),
        ];
        let (window, rules, table) = (
            window("1970-01-01", "1970-01-02"),
            rules(&[("old", "a")]),
            Table::default(),
        );
        let mut sum = Sum::new(&window, &rules, &table, read.len());
        let counted: Vec<_> = read
            .iter()
            .map(|record| sum.add(Held::Read(record), "/a"))
            .collect();
        assert_eq!(counted, [true, true, true, true, true, false, true, true]);
        assert!(sum.add(Held::Read(&read[0]), "/b"));
        let rows: Vec<_> = sum
            .finish()
            .iter()
            .map(|bucket| {
                let of = |name: &str| bucket[name].as_str().unwrap_or_default().to_owned();
                (
                    [of("day"), of("model"), of("sourcePath")].join(" "),
                    bucket["totals"]["outputTokens"].as_u64(),
                    bucket["sessions"].as_u64(),
                )
            })
            .collect();
        let row = |name: &str, output, sessions| (name.to_owned(), Some(output), Some(sessions));
        assert_eq!(
            rows,
            [
                row("1970-01-01 a /a", 1 + 2 + 16 + 64 + 128, 2),
                row("1970-01-01 a /b", 1, 1),
                row("1970-01-01 b /a", 4, 1),
                row("1970-01-02 a /a", 8, 1),
            ]
        );
    }
}
