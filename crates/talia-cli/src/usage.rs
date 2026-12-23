//! `talia usage limits, tokens, cost` (`cli/usage.ts`): what the running server
//! knows about subscription limits and token use, as JSON.

mod limits;

use std::ops::ControlFlow;

use serde_json::{Map, Value, json};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::DateTimeUtc;

use crate::Around;
use crate::failure::Failure;
use crate::rpc;
use crate::server::{self, Purpose};
use crate::spec::Line;

const QUERY: &str = "orchestrationProtocol=2&clientCapabilities=httpUsageLimitSources";

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    let name = line.path.get(1).copied().unwrap_or_default();
    let now = DateTimeUtc::from_millis(around.env.clock.now_millis())
        .ok_or_else(|| Failure::new("The clock is out of range."))?
        .format_iso();
    let today = now.get(..10).unwrap_or_default().to_owned();
    let day = |flag: &str| line.get(flag).map_or_else(|| today.clone(), str::to_owned);
    let (since, until) = (day("since"), day("until"));
    if name != "limits" && since > until {
        return Err(Failure::new("--since must not be after --until."));
    }
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let Some(running) = server::running(&base_dir) else {
        return Err(Failure::new(
            "Usage requires a running talia server. Start talia or select its --base-dir.",
        ));
    };
    let (method, payload, scope) = match name {
        "limits" => (
            "subscribeServerConfig",
            json!({ "usageLimitSources": true }),
            Scope::OrchestrationRead,
        ),
        _ => (
            "server.getUsageSummary",
            json!({ "sinceDay": since, "untilDay": until, "timeZone": "UTC" }),
            Scope::DiagnosticsRead,
        ),
    };
    let scopes = [scope];
    let purpose = Purpose::Client("talia usage cli", &scopes);
    let answer = server::signed_in(around, &base_dir, purpose, |token, mut stop| async move {
        let clock = &*around.env.clock;
        let mut config = None;
        let take = |value: Value| match name {
            "limits" => limits::follow(&mut config, value),
            _ => ControlFlow::Break(value),
        };
        let called = rpc::call(clock, &running.origin, QUERY, &token, method, payload, take);
        stop.or(async {
            called.await.map_err(|_| {
                Failure::new(
                    "Could not read usage from the running talia server. \
                     Check that it is running and up to date.",
                )
            })
        })
        .await
    })
    .await?;
    let report = match name {
        "limits" => limits::report(&answer, &now),
        "tokens" => tokens(answer),
        _ => cost(answer),
    };
    crate::print(&talia_json::stringify(&report));
    Ok(())
}

fn buckets(summary: &Value) -> &[Value] {
    summary["buckets"].as_array().map_or(&[], Vec::as_slice)
}

fn count(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

fn extended(summary: Value, more: Vec<(&str, Value)>) -> Value {
    let mut all = match summary {
        Value::Object(all) => all,
        _ => Map::new(),
    };
    for (name, value) in more {
        all.insert(name.to_owned(), value);
    }
    Value::Object(all)
}

fn tokens(summary: Value) -> Value {
    const COUNTS: [&str; 5] = [
        "uncachedInputTokens",
        "cachedInputTokens",
        "cacheCreationTokens",
        "outputTokens",
        "reasoningTokens",
    ];
    let mut sums = [0.0; 5];
    for bucket in buckets(&summary) {
        for (sum, name) in sums.iter_mut().zip(COUNTS) {
            *sum += count(&bucket["totals"][name]);
        }
    }
    let totals: Map<String, Value> = COUNTS
        .iter()
        .zip(sums)
        .map(|(name, sum)| ((*name).to_owned(), json!(sum)))
        .collect();
    let [uncached, cached, created, output, _] = sums;
    let total = uncached + cached + created + output;
    extended(
        summary,
        vec![("totals", totals.into()), ("totalTokens", json!(total))],
    )
}

/// `CacheSavings` of `usageMerge.ts`.
#[derive(Default)]
struct Savings {
    records: bool,
    priced: bool,
    unknown: bool,
    amount: f64,
}

impl Savings {
    fn add(&mut self, bucket: &Value) {
        self.records |= count(&bucket["records"]) > 0.0;
        let cached = count(&bucket["totals"]["cachedInputTokens"]);
        if cached == 0.0 {
            return;
        }
        let saved = count(&bucket["cacheSavingsUsd"]);
        self.amount += saved;
        if let Some(priced) = bucket["pricedCachedInputTokens"].as_f64() {
            self.priced |= priced > 0.0;
            self.unknown |= priced < cached;
            return;
        }
        // Older summaries price savings only for records split by category.
        let category = bucket["categoryCostUsd"].as_object();
        let known = count(&bucket["unpricedRecords"]) == 0.0
            && category.map_or_else(
                || bucket["costSource"].as_str() == Some("modelPriced"),
                |category| {
                    let part = |name: &str| category.get(name).and_then(Value::as_f64);
                    let split: f64 = ["input", "cacheRead", "cacheWrite", "output"]
                        .iter()
                        .filter_map(|name| part(name))
                        .sum();
                    count(&bucket["costUsd"]) - split < 1e-5
                },
            );
        self.priced |= known || saved != 0.0;
        self.unknown |= !known;
    }

    fn status(&self) -> &'static str {
        match (self.records, self.unknown, self.priced) {
            (false, ..) => "unavailable",
            (true, false, _) => "complete",
            (true, true, true) => "partial",
            (true, true, false) => "unavailable",
        }
    }
}

fn cost(summary: Value) -> Value {
    let mut savings = Savings::default();
    let (mut spent, mut unpriced) = (0.0, 0.0);
    for bucket in buckets(&summary) {
        savings.add(bucket);
        spent += count(&bucket["costUsd"]);
        unpriced += count(&bucket["unpricedRecords"]);
    }
    let more = vec![
        ("costKind", json!("api-equivalent")),
        ("costUsd", json!(spent)),
        ("cacheSavingsUsd", json!(savings.amount)),
        ("cacheSavingsStatus", json!(savings.status())),
        ("unpricedRecords", json!(unpriced)),
    ];
    extended(summary, more)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `tests/oracle/usage.mjs` recorded of upstream's own functions.
    fn recorded(text: &str) -> Value {
        talia_json::parse(text).expect("JSON")
    }

    #[test]
    fn limits_are_reported_as_upstream_reports_them() {
        let case = recorded(include_str!("../tests/fixtures/limits.json"));
        let read_at = case["readAt"].as_str().expect("a time");
        let report = limits::report(&case["config"], read_at);
        let expected = case["report"].as_str().expect("a report");
        assert_eq!(talia_json::stringify(&report), expected);
    }

    #[test]
    fn tokens_and_cost_are_added_up_as_upstream_adds_them() {
        let cases = recorded(include_str!("../tests/fixtures/usage.json"));
        for case in cases.as_array().expect("cases") {
            let added = |report: Value| talia_json::stringify(&report);
            let summary = case["summary"].clone();
            let name = &case["name"];
            assert_eq!(added(tokens(summary.clone())), case["tokens"], "{name}");
            assert_eq!(added(cost(summary)), case["cost"], "{name}");
        }
    }
}
