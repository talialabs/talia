//! The model browser of Settings → Voice: which models are shown, in which order, and which are
//! recommended (`speechModelBrowser.ts`, `recommendSpeechModels`, `orderSpeechLanguages`).

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::device::{AUTO, effective_language};
use super::models::Model;
use crate::pull_edit::fold;

/// Every language a model of the catalog speaks, with its English name (`Intl.DisplayNames`).
const NAMES: &str = include_str!("language_names.tsv");

/// The languages offered first after the person's own (`commonLanguages`).
const COMMON: [&str; 28] = [
    "en", "zh", "hi", "es", "fr", "bn", "pt", "id", "ur", "ru", "de", "ja", "mr", "vi", "te", "sw",
    "ha", "tr", "tl", "ta", "jw", "ko", "am", "th", "it", "gu", "kn", "yo",
];

/// A language's English name; of one without, its code.
#[must_use]
pub fn language_label(code: &str) -> String {
    let mut lines = NAMES.lines().filter_map(|line| line.split_once('\t'));
    let found = lines.find(|(one, _)| *one == code);
    found.map_or_else(|| code.to_uppercase(), |(_, name)| name.to_owned())
}

/// `preferred` and the common ones first, the rest by name.
#[must_use]
pub fn order_languages(languages: &[String], preferred: &[String]) -> Vec<String> {
    let mut order: Vec<&str> = Vec::new();
    for code in preferred.iter().map(String::as_str).chain(COMMON) {
        if !order.contains(&code) {
            order.push(code);
        }
    }
    let rank = |code: &str| {
        let at = order.iter().position(|one| *one == code);
        at.unwrap_or(order.len())
    };
    let mut ordered = languages.to_vec();
    ordered.sort_by_cached_key(|code| {
        let name = language_label(code);
        (rank(code), fold(&name), name)
    });
    ordered
}

/// What one language was measured at.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Score {
    pub grade: String,
    pub error_percent: f64,
}

/// Which of the reference machines this server is like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Cpu,
    Accelerated,
}

/// Handy's reference measurements of a model, as the server sends them.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(from = "Value")]
pub struct Benchmark {
    pub accuracy: BTreeMap<String, Score>,
    accelerated: Option<f64>,
    /// None: the server says nothing of the processor. Some(None): not measured there.
    cpu: Option<Option<f64>>,
}

// Numbers read from JSON are never NaN.
impl Eq for Benchmark {}

impl From<Value> for Benchmark {
    fn from(value: Value) -> Self {
        let accuracy = value["accuracy"].as_object().into_iter().flatten();
        let accuracy = accuracy
            .filter_map(|(code, one)| {
                let score = Score::deserialize(one).ok()?;
                Some((code.clone(), score))
            })
            .collect();
        let times = &value["secondsPer30s"];
        // A number (or nothing) for the graphics card, the processor's beside it; or both in one.
        let (accelerated, cpu) = if let Some(times) = times.as_object() {
            let cpu = times.get("cpu").map(Value::as_f64);
            (times.get("accelerated").and_then(Value::as_f64), cpu)
        } else {
            let cpu = value.get("cpuSecondsPer30s").map(Value::as_f64);
            (times.as_f64(), cpu)
        };
        Self {
            accuracy,
            accelerated,
            cpu,
        }
    }
}

impl Benchmark {
    /// Seconds for 30 s of speech: none where the server says nothing, `Some(None)` where nobody
    /// measured it.
    #[must_use]
    pub fn seconds(&self, tier: Option<Tier>) -> Option<Option<f64>> {
        match tier? {
            Tier::Cpu => self.cpu,
            Tier::Accelerated => Some(self.accelerated),
        }
    }
}

/// A number as the web app writes a score: at most two decimals, halves up.
#[must_use]
pub fn decimal(value: f64) -> String {
    let written = value.to_string();
    let Some((whole, rest)) = written.split_once('.') else {
        return written;
    };
    let digit = |at: usize| {
        rest.as_bytes()
            .get(at)
            .map_or(0, |one| u64::from(one - b'0'))
    };
    let (Ok(whole), false) = (whole.parse::<u64>(), written.contains('e')) else {
        return written;
    };
    let hundredths = whole * 100 + digit(0) * 10 + digit(1) + u64::from(digit(2) >= 5);
    let fraction = format!("{:02}", hundredths % 100);
    match fraction.trim_end_matches('0') {
        "" => (hundredths / 100).to_string(),
        fraction => format!("{}.{fraction}", hundredths / 100),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Recommended,
    Faster,
    Accurate,
}

/// `speechRecommendationPolicy.json`.
mod policy {
    pub const SPEED_TRADE_ERROR_SHARE: f64 = 0.2;
    pub const ERROR_OFFSET_PERCENT: f64 = 3.0;
    pub const INSTANT_WAIT_SECONDS: f64 = 1.5;
    pub const WORST_LANGUAGE_WEIGHT: f64 = 0.5;
    pub const STREAMING_ERROR_DISCOUNT: f64 = 0.05;
    pub const OVERALL_MAX_WAIT_SECONDS: f64 = 5.0;
    pub const MAX_LANGUAGE_ERROR_PERCENT: f64 = 20.0;
    pub const ACCURATE_MAX_WAIT_SECONDS: f64 = 10.0;
    pub const FAST_MAX_WAIT_SECONDS: f64 = 4.0;
}

struct Measured<'a> {
    id: &'a str,
    error: f64,
    worst: f64,
    wait: f64,
    cost: f64,
}

/// The one with the lowest score; of equals the first.
fn lowest<'a, 'b>(
    models: impl IntoIterator<Item = &'a Measured<'b>>,
    score: impl Fn(&Measured<'b>) -> f64,
) -> Option<&'a Measured<'b>>
where
    'b: 'a,
{
    models.into_iter().reduce(
        |best, one| {
            if score(one) < score(best) { one } else { best }
        },
    )
}

fn measured<'a>(model: &'a Model, wanted: &[&str], tier: Tier) -> Option<Measured<'a>> {
    if !wanted
        .iter()
        .all(|language| model.languages.iter().any(|one| one == language))
    {
        return None;
    }
    let benchmark = model.benchmark.as_ref()?;
    let wait = benchmark.seconds(Some(tier)).flatten()?;
    let errors = wanted
        .iter()
        .map(|language| benchmark.accuracy.get(*language))
        .map(|score| score.map(|score| score.error_percent))
        .collect::<Option<Vec<f64>>>()?;
    let right = |number: &f64| number.is_finite() && *number >= 0.0;
    if !right(&wait) || !errors.iter().all(right) {
        return None;
    }
    #[expect(clippy::cast_precision_loss, reason = "a few languages")]
    let count = errors.len() as f64;
    let error = (errors.iter().map(|one| one.ln()).sum::<f64>() / count).exp();
    let worst = errors.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    // A model three times as fast may make that share more errors.
    let blended =
        (1.0 - policy::WORST_LANGUAGE_WEIGHT) * error + policy::WORST_LANGUAGE_WEIGHT * worst;
    let accuracy = if model.supports_streaming {
        blended * (1.0 - policy::STREAMING_ERROR_DISCOUNT)
    } else {
        blended
    };
    let speed_weight = (1.0 / (1.0 - policy::SPEED_TRADE_ERROR_SHARE)).ln() / 3.0_f64.ln();
    let cost = (accuracy + policy::ERROR_OFFSET_PERCENT).ln()
        + speed_weight * wait.max(policy::INSTANT_WAIT_SECONDS).ln();
    Some(Measured {
        id: &model.id,
        error,
        worst,
        wait,
        cost,
    })
}

/// Reference picks for the chosen languages; none without one, or without complete measurements.
#[must_use]
pub fn recommend(
    models: &[Model],
    languages: &[String],
    tier: Option<Tier>,
) -> Vec<(String, Role)> {
    let mut wanted: Vec<&str> = Vec::new();
    for language in languages {
        if !wanted.contains(&language.as_str()) {
            wanted.push(language);
        }
    }
    let Some(tier) = tier.filter(|_| !wanted.is_empty()) else {
        return Vec::new();
    };
    let scored: Vec<Measured> = models
        .iter()
        .filter_map(|model| measured(model, &wanted, tier))
        .collect();
    let useful: Vec<&Measured> = scored
        .iter()
        .filter(|one| one.worst < policy::MAX_LANGUAGE_ERROR_PERCENT)
        .collect();
    let usable = !useful.is_empty();
    let pool: Vec<&Measured> = if usable {
        useful
    } else {
        scored.iter().collect()
    };
    let within = |seconds: f64| pool.iter().copied().filter(move |one| one.wait <= seconds);
    let quickest = |one: &Measured| one.wait + one.error / 1000.0;
    let best = if usable {
        lowest(within(policy::OVERALL_MAX_WAIT_SECONDS), |one| one.cost)
            .or_else(|| lowest(within(policy::ACCURATE_MAX_WAIT_SECONDS), |one| one.cost))
            .or_else(|| lowest(pool.iter().copied(), quickest))
    } else {
        lowest(pool.iter().copied(), |one| one.worst + one.error / 1000.0)
    };
    let Some(best) = best else {
        return Vec::new();
    };
    let quicker = || pool.iter().copied().filter(|one| one.wait < best.wait);
    let fast = usable
        .then(|| {
            let soon = quicker().filter(|one| one.wait <= policy::FAST_MAX_WAIT_SECONDS);
            lowest(soon, |one| one.error).or_else(|| lowest(quicker(), quickest))
        })
        .flatten();
    let accurate = usable
        .then(|| {
            let better =
                within(policy::ACCURATE_MAX_WAIT_SECONDS).filter(|one| one.error < best.error);
            lowest(better, |one| one.error)
        })
        .flatten();
    let mut roles: Vec<(String, Role)> = Vec::new();
    let picks = [
        (Some(best), Role::Recommended),
        (fast, Role::Faster),
        (accurate, Role::Accurate),
    ];
    for (model, role) in picks {
        if let Some(model) = model
            && !roles.iter().any(|(id, _)| id == model.id)
        {
            roles.push((model.id.to_owned(), role));
        }
    }
    roles
}

/// The model that is offered to begin with (`chooseSetupSpeechModel`): the `selected` one if it
/// writes down what the person speaks, else the one the measurements recommend, else any that does.
/// `intent` is the language that is set, `preferred` those of the system.
#[must_use]
pub fn choose_setup<'a>(
    models: &'a [Model],
    selected: &str,
    intent: &str,
    preferred: &[String],
    tier: Option<Tier>,
) -> Option<&'a Model> {
    let automatic = intent == AUTO;
    if automatic && preferred.is_empty() {
        return models.iter().find(|one| one.id == selected);
    }
    let own = [intent.to_owned()];
    let wanted = if automatic { preferred } else { &own };
    wanted.iter().find_map(|language| {
        let speaks = |model: &&Model| {
            let detects = model.supports_language_detection;
            let means = effective_language(&model.languages, detects, intent);
            means == *language || (means == AUTO && model.languages.contains(language))
        };
        let capable: Vec<&Model> = models.iter().filter(speaks).collect();
        let of = |id: &str| capable.iter().copied().find(|one| one.id == id);
        let measured: Vec<Model> = capable.iter().copied().cloned().collect();
        let best = recommend(&measured, std::slice::from_ref(language), tier);
        of(selected)
            .or_else(|| best.first().and_then(|(id, _)| of(id)))
            .or_else(|| capable.first().copied())
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Recommended,
    Size,
    Accuracy,
    Speed,
}

/// What the person has asked the list for.
#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    pub search: &'a str,
    /// Only models that speak every one of these.
    pub languages: &'a [String],
    pub downloaded_only: bool,
    pub sort: Sort,
    pub tier: Option<Tier>,
}

impl Query<'_> {
    /// The language "Most accurate" ranks by.
    #[must_use]
    pub fn accuracy_language(&self) -> &str {
        self.languages.first().map_or("en", String::as_str)
    }
}

fn sort_order(model: &Model) -> u8 {
    if model.active {
        0
    } else if model.state == "installed" {
        1
    } else if model.is_coming() {
        2
    } else {
        3
    }
}

fn matches(model: &Model, search: &str) -> bool {
    let query = fold(search.trim());
    if query.is_empty() {
        return true;
    }
    let mut said = vec![model.name.clone(), model.description.clone()];
    for code in &model.languages {
        said.push(code.clone());
        said.push(language_label(code));
    }
    fold(&said.join(" ")).contains(&query)
}

/// The models that are shown, in their order.
#[must_use]
pub fn filtered<'a>(models: &'a [Model], query: &Query) -> Vec<&'a Model> {
    let recommended = recommend(models, query.languages, query.tier);
    let score = |model: &Model| -> f64 {
        let benchmark = model.benchmark.as_ref();
        match query.sort {
            #[expect(clippy::cast_precision_loss, reason = "sizes of files")]
            Sort::Size => model.size as f64,
            Sort::Accuracy => benchmark
                .and_then(|one| one.accuracy.get(query.accuracy_language()))
                .map_or(f64::INFINITY, |score| score.error_percent),
            Sort::Speed => benchmark
                .and_then(|one| one.seconds(query.tier).flatten())
                .unwrap_or(f64::INFINITY),
            Sort::Recommended => {
                let at = recommended.iter().position(|(id, _)| *id == model.id);
                let rank = u8::try_from(at.unwrap_or(3)).unwrap_or(3);
                f64::from(sort_order(model) * 4 + rank)
            }
        }
    };
    let speaks = |model: &Model, language: &String| model.languages.contains(language);
    let mut shown: Vec<&Model> = models
        .iter()
        .filter(|model| {
            query.languages.iter().all(|one| speaks(model, one))
                && (!query.downloaded_only || model.state == "installed")
                && matches(model, query.search)
        })
        .collect();
    shown.sort_by(|left, right| {
        let by_score = score(left).partial_cmp(&score(right));
        by_score
            .unwrap_or(Ordering::Equal)
            .then_with(|| sort_order(left).cmp(&sort_order(right)))
    });
    shown
}
