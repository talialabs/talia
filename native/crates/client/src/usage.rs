//! The usage page: the requests, and what their answers mean. The summary of one server is summed
//! as the web app sums it (`usageMerge.ts`) and worded as it words it (`usageFormat.ts`); what the
//! web app's own code says of made-up summaries is in `tests/upstream/expected/usage.json`.

mod credit_locks;
mod credit_refusals;
pub(crate) mod format;
pub mod kept;
pub mod pools;
pub mod prices;

use std::collections::{BTreeMap, HashMap, HashSet};

use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

pub use credit_refusals::not_spent;
pub use format::{
    count, date_time_short, day_short, hour_short, percent, relative_hour, tokens, usd,
};

use crate::time::{Millis, millis};

/// Asks for the sums of a window.
pub const SUMMARY: &str = "server.getUsageSummary";
/// Has the server read the price list anew.
pub const RATES: &str = "server.refreshUsageRates";

/// `USAGE_CONTRACT_VERSION` and the oldest one whose sums still add up.
const CONTRACT: u64 = 6;
const COMPATIBLE: u64 = 4;
const HOUR: Millis = 60 * 60 * 1000;

/// In the web app's order (`PROVIDER_ORDER`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Provider {
    Codex,
    Claude,
    Grok,
    Cursor,
    OpenCode,
    Antigravity,
    Pi,
    Muse,
}

impl Provider {
    pub const ALL: [Self; 8] = [
        Self::Codex,
        Self::Claude,
        Self::Grok,
        Self::Cursor,
        Self::OpenCode,
        Self::Antigravity,
        Self::Pi,
        Self::Muse,
    ];

    /// The driver that runs it.
    #[must_use]
    pub fn driver(self) -> &'static str {
        match self {
            Self::Claude => "claudeAgent",
            other => other.key(),
        }
    }

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Grok => "grok",
            Self::Cursor => "cursor",
            Self::OpenCode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Pi => "pi",
            Self::Muse => "muse",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            // So does the web app name these two (`PROVIDER_DISPLAY_NAMES`).
            Self::Grok => "Grok Build (legacy ACP)",
            Self::Cursor => "Grok Build",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
            Self::Muse => "Muse Code",
        }
    }

    fn of(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.key() == key)
    }
}

/// The days a window can cover.
pub const PERIODS: [(u16, &str); 4] = [
    (1, "Past 24h"),
    (7, "7 days"),
    (30, "30 days"),
    (90, "90 days"),
];

/// Whether the server has figures of some source from its last scan alone, and will have newer ones.
#[must_use]
pub fn refreshing(summary: &Value) -> bool {
    list(&summary["sources"])
        .iter()
        .any(|source| source["refreshing"] == true)
}

/// The span that is asked about (`makeWindow`). One day is counted by the hour, the past 24 of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub days: u16,
    pub since_day: String,
    pub until_day: String,
    pub time_zone: String,
    /// The first and the last instant, when counted by the hour.
    pub hours: Option<(Millis, Millis)>,
}

impl Window {
    #[must_use]
    pub fn new(days: u16, now: Millis, zone: &TimeZone) -> Self {
        let (zone, name) = match zone.iana_name() {
            Some(name) => (zone.clone(), name.to_owned()),
            None => (TimeZone::UTC, "UTC".to_owned()),
        };
        let day = |at: Millis| {
            jiff::Timestamp::from_millisecond(at)
                .map(|at| at.to_zoned_datetime(zone.clone()).date())
                .unwrap_or_default()
        };
        if days == 1 {
            let until = now - now.rem_euclid(60_000);
            let since = until - 24 * HOUR;
            return Self {
                days,
                since_day: day(since).to_string(),
                until_day: day(until).to_string(),
                time_zone: name,
                hours: Some((since, until)),
            };
        }
        let until = day(now);
        let back = jiff::Span::new().days(i64::from(days.saturating_sub(1)));
        let since = until.checked_sub(back).unwrap_or(until);
        Self {
            days,
            since_day: since.to_string(),
            until_day: until.to_string(),
            time_zone: name,
            hours: None,
        }
    }

    /// The system's time zone.
    #[must_use]
    pub fn local(days: u16, now: Millis) -> Self {
        Self::new(days, now, &TimeZone::system())
    }

    #[must_use]
    pub fn zone(&self) -> TimeZone {
        TimeZone::get(&self.time_zone).unwrap_or(TimeZone::UTC)
    }

    /// The payload of [`SUMMARY`], with the server's own filter of models.
    #[must_use]
    pub fn payload(&self, model_filter: Option<&Value>) -> Value {
        let mut payload = Map::new();
        payload.insert("sinceDay".into(), self.since_day.clone().into());
        payload.insert("untilDay".into(), self.until_day.clone().into());
        payload.insert("timeZone".into(), self.time_zone.clone().into());
        let resolution = if self.hours.is_some() { "hour" } else { "day" };
        payload.insert("resolution".into(), resolution.into());
        if let Some((since, until)) = self.hours {
            payload.insert("sinceTime".into(), iso(since).into());
            payload.insert("untilTime".into(), iso(until).into());
        }
        if let Some(filter) = model_filter.filter(|filter| !filter.is_null()) {
            payload.insert("modelFilter".into(), filter.clone());
        }
        Value::Object(payload)
    }

    /// The days, or the hours' starts, in order: the columns of the chart.
    #[must_use]
    pub fn periods(&self) -> Vec<Period> {
        if let Some((since, until)) = self.hours {
            return (0..)
                .map(|hour| since + hour * HOUR)
                .take_while(|&at| at < until)
                .map(Period::Hour)
                .collect();
        }
        let parse = |day: &str| day.parse::<jiff::civil::Date>().ok();
        let (Some(since), Some(until)) = (parse(&self.since_day), parse(&self.until_day)) else {
            return Vec::new();
        };
        std::iter::successors(Some(since), |day| day.tomorrow().ok())
            .take_while(|day| *day <= until)
            .map(|day| Period::Day(day.to_string()))
            .collect()
    }

    /// `Dec 1 – Dec 30`.
    #[must_use]
    pub fn label(&self, hour12: bool) -> String {
        match self.hours {
            Some((since, until)) => {
                let zone = self.zone();
                let at = |time| date_time_short(time, &zone, hour12);
                format!("{} – {}", at(since), at(until))
            }
            None => format!(
                "{} – {}",
                day_short(&self.since_day),
                day_short(&self.until_day)
            ),
        }
    }
}

/// A time as the server writes and reads it.
#[must_use]
pub fn iso(at: Millis) -> String {
    jiff::Timestamp::from_millisecond(at)
        .map(|at| format!("{at:.3}"))
        .unwrap_or_default()
}

/// A column of the chart and a row of the table over time.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Period {
    Day(String),
    Hour(Millis),
}

/// Cost and tokens, of one thing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Amount {
    pub cost: f64,
    pub tokens: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tokens {
    pub uncached_input: f64,
    pub cached_input: f64,
    pub cache_creation: f64,
    pub output: f64,
    pub reasoning: f64,
}

impl Tokens {
    #[must_use]
    pub fn total(&self) -> f64 {
        // `reasoning` is a part of `output`.
        self.uncached_input + self.cached_input + self.cache_creation + self.output
    }

    fn add(&mut self, other: &Self) {
        self.uncached_input += other.uncached_input;
        self.cached_input += other.cached_input;
        self.cache_creation += other.cache_creation;
        self.output += other.output;
        self.reasoning += other.reasoning;
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProviderTotals {
    pub provider: Provider,
    pub cost: f64,
    pub tokens: f64,
    pub sessions: f64,
    pub cost_share: f64,
    pub token_share: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: String,
    pub provider: Provider,
    pub cost: f64,
    pub tokens: Tokens,
    pub records: f64,
    pub unpriced_records: f64,
    pub unpriced_tokens: f64,
    pub cost_share: f64,
    pub token_share: f64,
}

impl Model {
    /// No record of it has a price: the cost is unknown, not zero.
    #[must_use]
    pub fn cost_unknown(&self) -> bool {
        self.records > 0.0 && self.unpriced_records >= self.records
    }

    /// What a million of its priced tokens cost (`costPerMillionTokens`).
    #[must_use]
    pub fn cost_per_million(&self) -> Option<f64> {
        let priced = self.tokens.total() - self.unpriced_tokens;
        (priced > 0.0 && !self.cost_unknown()).then(|| self.cost / priced * 1_000_000.0)
    }

    /// The share of its input that was read from the cache (`cacheHitRate`).
    #[must_use]
    pub fn cache_hit(&self) -> Option<f64> {
        let input =
            self.tokens.uncached_input + self.tokens.cached_input + self.tokens.cache_creation;
        (input > 0.0).then(|| self.tokens.cached_input / input)
    }
}

/// What a day or an hour came to.
#[derive(Clone, Debug, PartialEq)]
pub struct Totals {
    pub period: Period,
    pub all: Amount,
    pub by_provider: BTreeMap<Provider, Amount>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Savings {
    Complete,
    Partial,
    #[default]
    Unavailable,
}

/// A part of a bar of shares.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub label: &'static str,
    pub value: f64,
    /// How much of the ink is mixed into the paper.
    pub ink: u8,
}

/// The sums of a summary.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub cost: f64,
    pub tokens: Tokens,
    pub records: f64,
    pub unpriced_records: f64,
    pub sessions: f64,
    /// Most expensive first.
    pub providers: Vec<ProviderTotals>,
    /// Most expensive first.
    pub models: Vec<Model>,
    /// Oldest first; only those with something.
    pub periods: Vec<Totals>,
    pub cache_savings: f64,
    pub savings: Savings,
    /// Input, cache read, cache write, output.
    pub categories: [f64; 4],
    pub fast_cost: f64,
    pub ultrafast_cost: f64,
    pub speed_premium: f64,
    /// Lines to be read above the figures.
    pub messages: Vec<String>,
    /// No server that answered writes these sums as they are read here, so none are shown.
    pub mismatch: Option<&'static str>,
    /// The servers whose sums are left out for that, by their place in what was merged.
    pub mismatches: Vec<(usize, &'static str)>,
    /// Directories that two servers read, counted once: "server: directory".
    pub duplicates: Vec<String>,
}

/// What one server answered: its environment, what it is called, and its summary.
#[derive(Clone, Copy, Debug)]
pub struct Answer<'a> {
    pub id: &'a str,
    pub label: &'a str,
    pub summary: &'a Value,
}

impl Usage {
    #[must_use]
    pub fn unpriced_share(&self) -> f64 {
        if self.records > 0.0 {
            self.unpriced_records / self.records
        } else {
            0.0
        }
    }

    /// `formatCacheSavings`.
    #[must_use]
    pub fn cache_savings_words(&self) -> String {
        match self.savings {
            Savings::Unavailable => "Unavailable".to_owned(),
            Savings::Complete => usd(self.cache_savings),
            Savings::Partial => format!("{} (partial)", usd(self.cache_savings)),
        }
    }

    /// `tokenTypeSegments`; only the parts there are.
    #[must_use]
    pub fn token_types(&self) -> Vec<Segment> {
        let thinking = self.tokens.output.min(self.tokens.reasoning);
        let other = if thinking > 0.0 {
            "Other output"
        } else {
            "Output"
        };
        segments([
            ("Input", self.tokens.uncached_input, 60),
            ("Cache read", self.tokens.cached_input, 30),
            ("Cache write", self.tokens.cache_creation, 72),
            ("Thinking", thinking, 44),
            (other, self.tokens.output - thinking, 100),
        ])
    }

    /// `costTypeSegments`.
    #[must_use]
    pub fn cost_types(&self) -> Vec<Segment> {
        let [input, read, write, output] = self.categories;
        let rest = (self.cost - input - read - write - output).max(0.0);
        segments([
            ("Input", input, 60),
            ("Cache read", read, 30),
            ("Cache write", write, 72),
            ("Output", output, 100),
            ("Other", if rest >= 0.005 { rest } else { 0.0 }, 44),
        ])
    }

    /// `speedCostSegments`; none unless something ran faster than usual.
    #[must_use]
    pub fn speeds(&self) -> Vec<Segment> {
        if self.fast_cost + self.ultrafast_cost <= 0.0 {
            return Vec::new();
        }
        let standard = (self.cost - self.fast_cost - self.ultrafast_cost).max(0.0);
        segments([
            ("Standard", standard, 34),
            ("Fast", self.fast_cost, 66),
            ("Ultrafast", self.ultrafast_cost, 100),
        ])
    }
}

fn segments<const N: usize>(all: [(&'static str, f64, u8); N]) -> Vec<Segment> {
    all.into_iter()
        .filter(|(_, value, _)| *value > 0.0)
        .map(|(label, value, ink)| Segment { label, value, ink })
        .collect()
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or_default()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A provider and a directory, a bucket's columns: what tells records apart.
type Cell<'a> = (&'a str, &'a str, &'a str, &'a str);

fn cell(bucket: &Value) -> Cell<'_> {
    let of = |key: &'static str| text(&bucket[key]);
    (of("day"), of("hourStart"), of("provider"), of("model"))
}

/// Which directory of transcripts a source is (`sourceIdentity`): two are one when their path on
/// their machine or their physical id matches.
struct Identity(HashMap<String, String>);

impl Identity {
    fn legacy(source: &Value) -> String {
        let print = &source["fingerprint"];
        ["hostId", "provider", "resolvedHomePath", "volumeId"]
            .map(|key| text(&print[key]))
            .join(" ")
    }

    fn find(&self, key: &str) -> String {
        let mut at = key;
        while let Some(next) = self.0.get(at) {
            if next == at {
                break;
            }
            at = next;
        }
        at.to_owned()
    }

    fn new<'a>(sources: impl Iterator<Item = &'a Value>) -> Self {
        let mut all = Self(HashMap::new());
        for source in sources {
            let print = &source["fingerprint"];
            let Some(physical) = print["physicalSourceId"].as_str() else {
                continue;
            };
            let one = all.find(&Self::legacy(source));
            let provider = text(&print["provider"]);
            let other = all.find(&format!("\0{provider}\0{physical}"));
            if one != other {
                all.0.insert(one, other);
            }
        }
        all
    }

    fn of(&self, source: &Value) -> String {
        self.find(&Self::legacy(source))
    }
}

/// One server's answer, without the hidden providers.
struct Read<'a> {
    answer: Answer<'a>,
    at: Millis,
    sources: Vec<&'a Value>,
    buckets: Vec<&'a Value>,
}

impl<'a> Read<'a> {
    /// The buckets of one source (`bucketsForSource`).
    fn of_source(&self, source: &'a Value) -> impl Iterator<Item = (usize, &'a Value)> {
        let provider = &source["fingerprint"]["provider"];
        let path = &source["fingerprint"]["resolvedHomePath"];
        let only = { self.sources.iter() }
            .filter(|one| &one["fingerprint"]["provider"] == provider)
            .count()
            == 1;
        self.buckets
            .iter()
            .copied()
            .enumerate()
            .filter(move |(_, bucket)| {
                &bucket["provider"] == provider
                    && match bucket.get("sourcePath") {
                        Some(of) => of == path,
                        None => only,
                    }
            })
    }
}

/// Who counts what (`claimSources`): each directory of transcripts once over all servers.
struct Claims {
    /// The directory's key, and the server and source that count it.
    owners: HashMap<String, (usize, usize)>,
    sessions: HashMap<String, f64>,
    /// The buckets that only a later, partial reading of a directory has: server and bucket.
    more: HashSet<(usize, usize)>,
    duplicates: Vec<String>,
}

fn claim(all: &[Read<'_>], identity: &Identity) -> Claims {
    let mut claims = Claims {
        owners: HashMap::new(),
        sessions: HashMap::new(),
        more: HashSet::new(),
        duplicates: Vec::new(),
    };
    let mut ordered: Vec<usize> = (0..all.len()).collect();
    ordered.sort_by(|&a, &b| {
        { all[b].at.cmp(&all[a].at) }.then_with(|| all[a].answer.id.cmp(all[b].answer.id))
    });
    for status in ["ok", "partial", "failed"] {
        for &of in &ordered {
            for (number, source) in all[of].sources.iter().enumerate() {
                if source["status"] != status {
                    continue;
                }
                let key = identity.of(source);
                if claims.owners.contains_key(&key) {
                    claims.duplicates.push(format!(
                        "{}: {}",
                        all[of].answer.label,
                        text(&source["fingerprint"]["resolvedHomePath"])
                    ));
                    continue;
                }
                claims.owners.insert(key.clone(), (of, number));
                claims
                    .sessions
                    .insert(key, self::number(&source["distinctSessions"]));
            }
        }
    }
    // What only a newer partial reading has is kept; sums cannot be taken apart further.
    let mut seen: HashMap<String, HashSet<Cell<'_>>> = HashMap::new();
    for &of in &ordered {
        let one = &all[of];
        for source in &one.sources {
            if source["status"] != "partial" {
                continue;
            }
            let key = identity.of(source);
            let Some(&(owner, number)) = claims.owners.get(&key) else {
                continue;
            };
            let owner = &all[owner];
            let Some(counted) = owner.sources.get(number).copied() else {
                continue;
            };
            // A reading under another model filter counts other records.
            if counted["status"] != "ok"
                || one.at <= owner.at
                || one.answer.summary.get("modelFilter") != owner.answer.summary.get("modelFilter")
            {
                continue;
            }
            let seen = seen.entry(key.clone()).or_insert_with(|| {
                owner
                    .of_source(counted)
                    .map(|(_, bucket)| cell(bucket))
                    .collect()
            });
            let mut added = false;
            for (at, bucket) in one.of_source(source) {
                if seen.insert(cell(bucket)) {
                    claims.more.insert((of, at));
                    added = true;
                }
            }
            if added {
                let most = claims.sessions.entry(key).or_default();
                *most = most.max(self::number(&source["distinctSessions"]));
            }
        }
    }
    claims
}

#[derive(Default)]
struct Saved {
    records: bool,
    priced: bool,
    unknown: bool,
    amount: f64,
}

impl Saved {
    fn add(&mut self, bucket: &Value) {
        self.records |= number(&bucket["records"]) > 0.0;
        let cached = number(&bucket["totals"]["cachedInputTokens"]);
        if cached == 0.0 {
            return;
        }
        let savings = number(&bucket["cacheSavingsUsd"]);
        self.amount += savings;
        if let Some(priced) = bucket["pricedCachedInputTokens"].as_f64() {
            self.priced |= priced > 0.0;
            self.unknown |= priced < cached;
            return;
        }
        let category = &bucket["categoryCostUsd"];
        let known = number(&bucket["unpricedRecords"]) == 0.0
            && if category.is_object() {
                let split: f64 = ["input", "cacheRead", "cacheWrite", "output"]
                    .iter()
                    .map(|key| number(&category[*key]))
                    .sum();
                number(&bucket["costUsd"]) - split < 1e-5
            } else {
                bucket["costSource"] == "modelPriced"
            };
        self.priced |= known || savings != 0.0;
        self.unknown |= !known;
    }

    fn status(&self) -> Savings {
        match (self.records, self.unknown, self.priced) {
            (false, ..) => Savings::Unavailable,
            (true, false, _) => Savings::Complete,
            (true, true, true) => Savings::Partial,
            (true, true, false) => Savings::Unavailable,
        }
    }
}

/// Sums what one server answered, without the hidden providers.
#[must_use]
pub fn read(summary: &Value, hidden: &[Provider]) -> Usage {
    merge(&[alone(summary)], hidden)
}

fn alone(summary: &Value) -> Answer<'_> {
    Answer {
        id: "",
        label: "",
        summary,
    }
}

/// Sums what several servers answered (`mergeUsage`), each directory of transcripts once.
#[must_use]
pub fn merge(answers: &[Answer<'_>], hidden: &[Provider]) -> Usage {
    sums(answers, hidden, None)
}

/// The sums of one model of one server's answer.
#[must_use]
pub fn read_model(summary: &Value, provider: Provider, model: &str) -> Usage {
    merge_model(&[alone(summary)], provider, model)
}

/// The sums of one model alone, for its dialog.
#[must_use]
pub fn merge_model(answers: &[Answer<'_>], provider: Provider, model: &str) -> Usage {
    sums(answers, &[], Some((provider, model)))
}

#[expect(clippy::too_many_lines, reason = "one walk over the buckets")]
fn sums(answers: &[Answer<'_>], hidden: &[Provider], only: Option<(Provider, &str)>) -> Usage {
    let mut usage = Usage::default();
    let shown = |provider: &Value| {
        Provider::of(text(provider)).is_some_and(|provider| !hidden.contains(&provider))
    };
    let mut current = Vec::new();
    let mut said = Vec::new();
    for (place, answer) in answers.iter().enumerate() {
        let summary = answer.summary;
        // The warnings are of everything that was read, also of what is left out of the sums.
        said.extend(
            list(&summary["sources"])
                .iter()
                .filter(|source| shown(&source["fingerprint"]["provider"])),
        );
        let version = summary["contractVersion"].as_u64().unwrap_or_default();
        if !(COMPATIBLE..=CONTRACT).contains(&version) {
            let direction = if version < CONTRACT {
                "serverBehind"
            } else {
                "clientBehind"
            };
            usage.mismatches.push((place, direction));
            continue;
        }
        current.push(Read {
            answer: *answer,
            at: millis(text(&summary["readAt"])).unwrap_or_default(),
            sources: list(&summary["sources"])
                .iter()
                .filter(|source| shown(&source["fingerprint"]["provider"]))
                .collect(),
            buckets: list(&summary["buckets"])
                .iter()
                .filter(|bucket| shown(&bucket["provider"]))
                .collect(),
        });
    }
    usage.messages = source_messages(&said);
    if current.is_empty() {
        usage.mismatch = usage.mismatches.first().map(|one| one.1);
        return usage;
    }
    let identity = Identity::new(current.iter().flat_map(|one| one.sources.iter().copied()));
    let claims = claim(&current, &identity);
    usage.duplicates.clone_from(&claims.duplicates);

    let mut totals: Vec<ProviderTotals> = Vec::new();
    let mut saved = Saved::default();
    let mut periods: BTreeMap<Period, (Amount, BTreeMap<Provider, Amount>)> = BTreeMap::new();
    for (of, one) in current.iter().enumerate() {
        let mut owned = HashSet::new();
        let mut owned_paths = HashSet::new();
        for (number, source) in one.sources.iter().enumerate() {
            let key = identity.of(source);
            // By source, not by server: one server can reach a directory twice.
            if source["status"] == "missing" || claims.owners.get(&key) != Some(&(of, number)) {
                continue;
            }
            let print = &source["fingerprint"];
            let Some(provider) = Provider::of(text(&print["provider"])) else {
                continue;
            };
            owned.insert(provider);
            owned_paths.insert((provider, text(&print["resolvedHomePath"])));
            let sessions = (claims.sessions.get(&key).copied()).unwrap_or_default();
            usage.sessions += sessions;
            if sessions > 0.0 {
                totals_of(&mut totals, provider).sessions += sessions;
            }
        }
        for (at, bucket) in one.buckets.iter().enumerate() {
            let Some(provider) = Provider::of(text(&bucket["provider"])) else {
                continue;
            };
            let counts = claims.more.contains(&(of, at))
                || match bucket["sourcePath"].as_str() {
                    Some(path) => owned_paths.contains(&(provider, path)),
                    None => owned.contains(&provider),
                };
            let other = only.is_some_and(|(of, name)| of != provider || bucket["model"] != name);
            if !counts || other {
                continue;
            }
            let of = |key: &str| number(&bucket["totals"][key]);
            let tokens = Tokens {
                uncached_input: of("uncachedInputTokens"),
                cached_input: of("cachedInputTokens"),
                cache_creation: of("cacheCreationTokens"),
                output: of("outputTokens"),
                reasoning: of("reasoningTokens"),
            };
            let cost = number(&bucket["costUsd"]);
            let records = number(&bucket["records"]);
            let unpriced = number(&bucket["unpricedRecords"]);
            usage.cost += cost;
            usage.tokens.add(&tokens);
            usage.records += records;
            usage.unpriced_records += unpriced;
            saved.add(bucket);
            let category = &bucket["categoryCostUsd"];
            for (sum, key) in
                usage
                    .categories
                    .iter_mut()
                    .zip(["input", "cacheRead", "cacheWrite", "output"])
            {
                *sum += number(&category[key]);
            }
            usage.fast_cost += number(&bucket["fastCostUsd"]);
            usage.ultrafast_cost += number(&bucket["ultrafastCostUsd"]);
            usage.speed_premium += number(&bucket["speedPremiumUsd"]);

            let one = totals_of(&mut totals, provider);
            one.cost += cost;
            one.tokens += tokens.total();

            let name = text(&bucket["model"]);
            let at = usage
                .models
                .iter()
                .position(|model| model.provider == provider && model.name == name);
            let at = at.unwrap_or_else(|| {
                usage.models.push(Model {
                    name: name.to_owned(),
                    provider,
                    cost: 0.0,
                    tokens: Tokens::default(),
                    records: 0.0,
                    unpriced_records: 0.0,
                    unpriced_tokens: 0.0,
                    cost_share: 0.0,
                    token_share: 0.0,
                });
                usage.models.len() - 1
            });
            if let Some(model) = usage.models.get_mut(at) {
                model.cost += cost;
                model.tokens.add(&tokens);
                model.records += records;
                model.unpriced_records += unpriced;
                model.unpriced_tokens += match bucket["unpricedTokens"].as_f64() {
                    Some(count) => count,
                    None if records > 0.0 => tokens.total() * unpriced / records,
                    None => 0.0,
                };
            }

            let period = match bucket["hourStart"].as_str() {
                Some(hour) => millis(hour).map(Period::Hour),
                None => Some(Period::Day(text(&bucket["day"]).to_owned())),
            };
            if let Some(period) = period {
                let (all, by) = periods.entry(period).or_default();
                for amount in [all, by.entry(provider).or_default()] {
                    amount.cost += cost;
                    amount.tokens += tokens.total();
                }
            }
        }
    }

    let (cost, all) = (usage.cost, usage.tokens.total());
    let share = |part: f64, whole: f64| if whole == 0.0 { 0.0 } else { part / whole };
    for one in &mut totals {
        one.cost_share = share(one.cost, cost);
        one.token_share = share(one.tokens, all);
    }
    totals.sort_by(|a, b| b.cost.total_cmp(&a.cost));
    for model in &mut usage.models {
        model.cost_share = share(model.cost, cost);
        model.token_share = share(model.tokens.total(), all);
    }
    usage.models.sort_by(|a, b| {
        { b.cost.total_cmp(&a.cost) }.then_with(|| b.tokens.total().total_cmp(&a.tokens.total()))
    });
    usage.providers = totals;
    usage.periods = periods
        .into_iter()
        .map(|(period, (all, by_provider))| Totals {
            period,
            all,
            by_provider,
        })
        .collect();
    usage.cache_savings = saved.amount;
    usage.savings = saved.status();
    usage
}

fn totals_of(all: &mut Vec<ProviderTotals>, provider: Provider) -> &mut ProviderTotals {
    let at = all.iter().position(|one| one.provider == provider);
    let at = at.unwrap_or_else(|| {
        all.push(ProviderTotals {
            provider,
            cost: 0.0,
            tokens: 0.0,
            sessions: 0.0,
            cost_share: 0.0,
            token_share: 0.0,
        });
        all.len() - 1
    });
    &mut all[at]
}

/// What went wrong while the transcripts were read (`usageSourceMessages`). Sources of one server
/// that are one directory are counted once in the warning.
fn source_messages(sources: &[&Value]) -> Vec<String> {
    let mut messages: Vec<String> = Vec::new();
    let mut malformed: HashMap<(&str, &str), u64> = HashMap::new();
    for source in sources {
        let status = text(&source["status"]);
        let provider = text(&source["fingerprint"]["provider"]);
        let records = source["malformedRecords"].as_u64().unwrap_or_default();
        if status != "partial"
            && status != "failed"
            && provider != "cursor"
            && !(status == "missing" && records > 0)
        {
            continue;
        }
        let mut message = text(&source["message"]).to_owned();
        if records > 0 {
            let path = text(&source["fingerprint"]["resolvedHomePath"]);
            let most = malformed.entry((provider, path)).or_default();
            *most = records.max(*most);
            let warning = format!(
                "{records} malformed or inconsistent usage record(s) were skipped; usage may be incomplete."
            );
            if let Some(before) = message.strip_suffix(&warning) {
                message = before.trim().to_owned();
            }
        }
        if !message.is_empty() && !messages.contains(&message) {
            messages.push(message);
        }
    }
    let skipped: u64 = malformed.values().sum();
    if skipped > 0 {
        let (record, was) = if skipped == 1 {
            ("record", "was")
        } else {
            ("records", "were")
        };
        messages.push(format!(
            "{skipped} malformed or inconsistent usage {record} {was} skipped; usage may be incomplete."
        ));
    }
    messages
}

/// A moment as the page writes it, in this machine's time.
#[must_use]
pub fn date_time_local(at: Millis) -> String {
    date_time_short(at, &TimeZone::system(), crate::time::hour12())
}

/// Where the server says what this session may do.
pub const SESSION: &str = "/api/auth/session";

/// Whether this session may say what the agents may read: it needs `providers:manage`
/// (`sessionGrantsScope`).
#[must_use]
pub fn may_answer(session: &Value) -> bool {
    grants(session, "providers:manage")
}

/// Whether it may read this machine's files, so name one of them.
#[must_use]
pub fn may_read_files(session: &Value) -> bool {
    grants(session, "filesystem:read")
}

/// Whether it may write files of the server's machine.
#[must_use]
pub fn may_write_files(session: &Value) -> bool {
    grants(session, "filesystem:write")
}

/// And whether it may write the settings, so own prices of models.
#[must_use]
pub fn may_write_settings(session: &Value) -> bool {
    grants(session, "settings:write")
}

fn grants(session: &Value, scope: &str) -> bool {
    let holds = |key: &str, scope: &str| list(&session[key]).iter().any(|one| one == scope);
    if session["authenticated"] != true {
        return false;
    }
    if session["permissions"].is_array() {
        return holds("permissions", scope);
    }
    // A server without `permissions` gave it with the right to operate.
    holds("scopes", scope)
        || (session["auth"]["serverUpdateScope"].is_null()
            && holds("scopes", "orchestration:operate"))
}

/// An agent whose usage files the server has not been allowed to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub instance: String,
    pub driver: String,
    /// What the user calls it.
    pub name: String,
}

impl Ask {
    /// What access lets the server read (`usageAccessReadsLabel`).
    #[must_use]
    pub fn reads(&self) -> &'static str {
        match self.driver.as_str() {
            "claudeAgent" | "grok" | "antigravity" => "Session history and sign-in",
            "opencode" => "Usage database and Go key",
            "cursor" => "Account usage from Cursor",
            _ => "Session history",
        }
    }
}

/// What turning on usage access lets the server read of a driver's agent, in the words of its card
/// (`UsageAccessReads`); none for an agent whose usage is not read.
#[must_use]
pub fn access_reads(driver: &str) -> Option<&'static str> {
    if !Provider::ALL.iter().any(|one| one.driver() == driver) {
        return None;
    }
    Some(match driver {
        "claudeAgent" => {
            "Reads its session history, and its sign-in to match limits to your account and ask Anthropic for your reset credits."
        }
        "opencode" => {
            "Reads its usage database, and its Go key to ask OpenCode for your Go limits."
        }
        "antigravity" => {
            "Reads its conversation history, and its sign-in to ask Google for your limits."
        }
        "cursor" => "Asks Grok Build for your account's usage, using the API key you gave talia.",
        _ => "Reads its session history.",
    })
}

/// The server may read this login's usage.
#[must_use]
pub fn access_allowed(config: &Value, instance: &str) -> bool {
    config["settings"]["providerInstances"][instance]["usageAccess"] == "allowed"
}

/// The settings say of this login what was asked: allowed, or not.
#[must_use]
pub fn access_is(config: &Value, instance: &str, allowed: bool) -> bool {
    let word = if allowed { "allowed" } else { "denied" };
    config["settings"]["providerInstances"][instance]["usageAccess"] == word
}

/// The settings that came back from a write hold the login without what was said of its access:
/// a server too old for the setting drops it and says nothing (`providerInstanceFieldsDropped`).
#[must_use]
pub fn access_dropped(saved: &Value, instance: &str) -> bool {
    let entry = &saved["providerInstances"][instance];
    entry.is_object() && entry["usageAccess"].is_null()
}

/// The address a signed-in login goes by, where the server says it.
#[must_use]
pub fn login_email<'a>(config: &'a Value, instance: &str) -> Option<&'a str> {
    let provider = list(&config["providers"])
        .iter()
        .find(|one| one["instanceId"] == instance)?;
    let auth = &provider["auth"];
    (auth["status"] == "authenticated")
        .then(|| text(&auth["email"]).trim())
        .filter(|email| !email.is_empty())
}

/// The login is one of the server's: in the list of providers and, unless it is its driver's first,
/// with an entry in the settings. A removal reaches the two apart, and a write for a login that
/// has lost its entry would make a new one.
#[must_use]
pub fn has_login(config: &Value, instance: &str) -> bool {
    let entry = config["settings"]["providerInstances"][instance].is_object();
    list(&config["providers"])
        .iter()
        .any(|one| one["instanceId"] == instance && (entry || one["driver"] == instance))
}

/// The requests of a summary that the server's configuration says are still open
/// (`unansweredUsageAccessRequests`): none until the settings are there.
#[must_use]
pub fn asks(summary: &Value, config: &Value) -> Vec<Ask> {
    let settings = &config["settings"];
    if !settings.is_object() {
        return Vec::new();
    }
    list(&summary["accessRequests"])
        .iter()
        .filter_map(|request| {
            let instance = text(&request["instanceId"]);
            if !settings["providerInstances"][instance]["usageAccess"].is_null() {
                return None;
            }
            let provider = list(&config["providers"])
                .iter()
                .find(|one| one["instanceId"] == instance && one["enabled"] == true)?;
            let driver = text(&request["driver"]).to_owned();
            let name = login_name(instance, &driver, text(&provider["displayName"]));
            Some(Ask {
                instance: instance.to_owned(),
                driver,
                name,
            })
        })
        .collect()
}

/// The question about this login still stands: it is there, on, and nothing is said of it.
#[must_use]
pub fn still_asked(config: &Value, instance: &str) -> bool {
    config["settings"]["providerInstances"][instance]["usageAccess"].is_null()
        && has_login(config, instance)
        && list(&config["providers"])
            .iter()
            .any(|one| one["instanceId"] == instance && one["enabled"] == true)
}

/// What a login is called (`resolveProviderInstanceDisplayName`): its own name or else, when it is
/// not its driver's first, its id in words, so that two of one agent never read alike.
#[must_use]
pub fn login_name(instance: &str, driver: &str, name: &str) -> String {
    let name = name.trim();
    let known = crate::limits::driver_name(driver);
    let kind = if known != driver || driver == "fx" {
        known.to_owned()
    } else {
        words(driver)
    };
    if !name.is_empty() && name != kind {
        return name.to_owned();
    }
    if instance != driver {
        let words = words(instance);
        if !words.is_empty() {
            return words;
        }
    }
    if name.is_empty() {
        kind
    } else {
        name.to_owned()
    }
}

/// `claude_workAccount` as `Claude Work Account` (`humanizeSlug`).
fn words(slug: &str) -> String {
    let separates = |one: char| matches!(one, '_' | '-');
    let mut spaced = String::new();
    let mut last: Option<char> = None;
    for letter in slug.chars() {
        if separates(letter) {
            // A run of them is one space.
            if !last.is_some_and(separates) {
                spaced.push(' ');
            }
        } else {
            let hump =
                letter.is_ascii_uppercase() && last.is_some_and(|one| one.is_ascii_lowercase());
            if hump {
                spaced.push(' ');
            }
            spaced.push(letter);
        }
        last = Some(letter);
    }
    let mut within = false;
    spaced
        .trim()
        .chars()
        .map(|letter| {
            let first = !within;
            within = letter.is_ascii_alphanumeric() || letter == '_';
            if first {
                letter.to_ascii_uppercase()
            } else {
                letter
            }
        })
        .collect()
}

/// The payload of `server.updateSettings` that records an answer (`withProviderUsageAccess`).
#[must_use]
pub fn answer(config: &Value, ask: &Ask, allowed: bool) -> Value {
    let mut entry = match &config["settings"]["providerInstances"][&ask.instance] {
        Value::Object(entry) => entry.clone(),
        _ => Map::from_iter([("driver".to_owned(), ask.driver.clone().into())]),
    };
    let access = if allowed { "allowed" } else { "denied" };
    entry.insert("usageAccess".into(), access.into());
    json!({
        "patch": {},
        "providerInstanceMutation":
            {"operation": "upsert", "instanceId": ask.instance, "instance": entry},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said() -> Value {
        serde_json::from_str(include_str!("../tests/upstream/expected/usage.json"))
            .expect("expectations")
    }

    fn close(mine: f64, theirs: &Value, what: &str) {
        let theirs = theirs.as_f64().expect("a number");
        assert!((mine - theirs).abs() < 1e-9, "{what}: {mine} {theirs}");
    }

    #[test]
    fn a_login_is_called_as_the_web_app_calls_it() {
        let cases = said()["logins"].as_array().expect("cases").clone();
        assert!(!cases.is_empty());
        for case in cases {
            let (instance, driver) = (text(&case[0]), text(&case[1]));
            let mine = login_name(instance, driver, text(&case[2]));
            assert_eq!(mine, text(&case[3]), "{case}");
        }
    }

    #[test]
    fn two_logins_without_a_name_of_their_own_do_not_read_alike() {
        let summary = json!({"accessRequests": [
            {"instanceId": "claudeAgent", "driver": "claudeAgent"},
            {"instanceId": "claude_spare", "driver": "claudeAgent"},
        ]});
        let provider = |instance: &str| {
            json!({"instanceId": instance, "driver": "claudeAgent", "enabled": true,
                "displayName": "Claude"})
        };
        let config = json!({"settings": {"providerInstances": {}},
            "providers": [provider("claudeAgent"), provider("claude_spare")]});
        let names: Vec<_> = asks(&summary, &config)
            .into_iter()
            .map(|one| one.name)
            .collect();
        assert_eq!(names, ["Claude", "Claude Spare"]);
    }

    #[test]
    fn the_sums_are_the_web_apps() {
        let said = said();
        for (name, case) in said["summaries"].as_object().expect("cases") {
            alike(name, &read(&case["summary"], &[]), &case["usage"]);
        }
        for (name, case) in said["together"].as_object().expect("cases") {
            let answers: Vec<Answer<'_>> = list(&case["answers"])
                .iter()
                .map(|one| Answer {
                    id: text(&one["id"]),
                    label: text(&one["label"]),
                    summary: &one["summary"],
                })
                .collect();
            let mine = merge(&answers, &[]);
            let theirs = &case["usage"];
            alike(name, &mine, theirs);
            let duplicates: Vec<&str> = list(&theirs["duplicates"]).iter().map(text).collect();
            assert_eq!(mine.duplicates, duplicates, "{name}");
            let mismatches: Vec<(&str, &str)> = (mine.mismatches.iter())
                .map(|&(at, direction)| (answers[at].id, direction))
                .collect();
            let wanted: Vec<(&str, &str)> = list(&theirs["mismatches"])
                .iter()
                .map(|one| (text(&one[0]), text(&one[1])))
                .collect();
            assert_eq!(mismatches, wanted, "{name}");
        }
    }

    fn alike(name: &str, mine: &Usage, theirs: &Value) {
        let first = mine.mismatches.first().map(|one| one.1);
        assert_eq!(first, theirs["mismatch"].as_str(), "{name}: mismatch");
        if mine.mismatch.is_some() {
            return;
        }
        close(mine.cost, &theirs["cost"], name);
        close(mine.tokens.total(), &theirs["tokens"], name);
        close(mine.sessions, &theirs["sessions"], name);
        close(mine.unpriced_share(), &theirs["unpriced"], name);
        close(mine.cache_savings, &theirs["savings"][0], name);
        let status = match mine.savings {
            Savings::Complete => "complete",
            Savings::Partial => "partial",
            Savings::Unavailable => "unavailable",
        };
        assert_eq!(theirs["savings"][1], status, "{name}");
        assert_eq!(
            mine.providers.len(),
            list(&theirs["providers"]).len(),
            "{name}"
        );
        for (one, other) in mine.providers.iter().zip(list(&theirs["providers"])) {
            assert_eq!(other[0], one.provider.key(), "{name}");
            for (mine, at) in [
                one.cost,
                one.tokens,
                one.sessions,
                one.cost_share,
                one.token_share,
            ]
            .into_iter()
            .zip(1..)
            {
                close(mine, &other[at], name);
            }
        }
        let models: Vec<_> = mine.models.iter().map(|one| one.name.as_str()).collect();
        let wanted: Vec<_> = list(&theirs["models"])
            .iter()
            .map(|one| text(&one[1]))
            .collect();
        assert_eq!(models, wanted, "{name}");
        let periods: Vec<f64> = mine.periods.iter().map(|one| one.all.cost).collect();
        let hourly = list(&theirs["hourly"]);
        let wanted = if hourly.is_empty() {
            list(&theirs["daily"])
        } else {
            hourly
        };
        assert_eq!(periods.len(), wanted.len(), "{name}");
        for (mine, other) in periods.into_iter().zip(wanted) {
            close(mine, &other[1], name);
        }
        for (&mine, at) in mine.categories.iter().zip(0..) {
            close(mine, &theirs["categories"][at], name);
        }
        close(mine.fast_cost, &theirs["fast"], name);
        let messages: Vec<_> = list(&theirs["messages"]).iter().map(text).collect();
        assert_eq!(mine.messages, messages, "{name}");
    }

    #[test]
    fn numbers_read_as_in_the_web_app() {
        let said = said();
        type Way = fn(f64) -> String;
        let ways: [(&str, Way); 4] = [
            ("usd", usd),
            ("count", count),
            ("tokens", tokens),
            ("percent", percent),
        ];
        for (name, write) in ways {
            for case in list(&said[name]) {
                let value = case[0].as_f64().expect("a number");
                assert_eq!(write(value), text(&case[1]), "{name} of {value}");
            }
        }
    }

    #[test]
    fn a_window_is_asked_as_the_web_app_asks_it() {
        let said = said();
        let zone = TimeZone::get(text(&said["zone"])).expect("a zone");
        for case in list(&said["windows"]) {
            let now = case["now"].as_i64().expect("a time");
            let days = u16::try_from(case["days"].as_u64().expect("days")).expect("days");
            let window = Window::new(days, now, &zone);
            assert_eq!(
                window.payload(None),
                case["payload"],
                "{days} days at {now}"
            );
            let periods: Vec<Value> = window
                .periods()
                .into_iter()
                .map(|period| match period {
                    Period::Day(day) => json!(day_short(&day)),
                    Period::Hour(at) => json!([
                        hour_short(at, &zone, crate::time::hour12()),
                        date_time_short(at, &zone, crate::time::hour12())
                    ]),
                })
                .collect();
            assert_eq!(json!(periods), case["periods"], "{days} days at {now}");
        }
    }

    #[test]
    fn access_is_asked_only_for_what_has_no_answer() {
        let summary = json!({"accessRequests": [
            {"instanceId": "claudeAgent", "driver": "claudeAgent", "provider": "claude", "paths": []},
            {"instanceId": "codex", "driver": "codex", "provider": "codex", "paths": []},
            {"instanceId": "gone", "driver": "pi", "provider": "pi", "paths": []},
        ]});
        let config = json!({
            "providers": [
                {"instanceId": "claudeAgent", "enabled": true},
                {"instanceId": "codex", "enabled": true},
            ],
            "settings": {"providerInstances": {"codex": {"driver": "codex", "usageAccess": "denied"}}},
        });
        let open = asks(&summary, &config);
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].name, "Claude");
        assert_eq!(
            answer(&config, &open[0], true)["providerInstanceMutation"]["instance"],
            json!({"driver": "claudeAgent", "usageAccess": "allowed"})
        );
        assert_eq!(asks(&summary, &Value::Null), []);
    }

    #[test]
    fn only_a_session_that_manages_providers_may_answer() {
        let session = |more: Value| {
            let mut session = json!({"authenticated": true, "auth": {}});
            for (key, value) in more.as_object().expect("a map") {
                session[key] = value.clone();
            }
            may_answer(&session)
        };
        assert!(session(
            json!({"permissions": ["providers:manage"], "scopes": []})
        ));
        assert!(!session(json!({"permissions": ["orchestration:read"],
            "scopes": ["providers:manage"]})));
        assert!(session(json!({"scopes": ["orchestration:operate"]})));
        assert!(!session(json!({"scopes": ["orchestration:operate"],
            "auth": {"serverUpdateScope": "environment:maintain"}})));
        assert!(!session(json!({"scopes": ["orchestration:read"]})));
        assert!(!session(
            json!({"authenticated": false, "scopes": ["providers:manage"]})
        ));
    }
}
