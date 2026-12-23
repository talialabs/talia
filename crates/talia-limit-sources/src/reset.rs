//! When the accounts behind a hub can work again (`hubPoolResetAt`, with
//! `hubRoutes` and `windowLimitsModel` of `shared/usageLimits.ts`). A hub
//! says that a limit is reached only when every account it gives the model to
//! is spent.

use std::collections::BTreeSet;

use serde_json::Value;
use talia_prims::datetime::date_parse_in;
use talia_prims::{DateTimeUtc, Zone, js};

/// What the id of a weekly allowance of one model starts with.
const SCOPED: &str = "seven_day_";

/// `windowLimitsModel`: a weekly allowance of one model holds back only that
/// model; a model that is not known is not held back.
fn limits_model(window: &str, model: Option<&str>) -> bool {
    let Some(scope) = window.strip_prefix(SCOPED) else {
        return true;
    };
    model.is_some_and(|model| {
        let mut token = String::new();
        for char in js::to_lower_case(model).chars() {
            if char.is_ascii_lowercase() || char.is_ascii_digit() {
                token.push(char);
            } else if !token.ends_with('_') {
                token.push('_');
            }
        }
        token.contains(scope)
    })
}

/// Without the suffix that asks Claude Code for its long context, which is not
/// part of the model a hub routes.
fn without_long_context(model: &str) -> &str {
    let end = model.len().checked_sub("[1m]".len());
    match end.and_then(|end| Some((end, model.get(end..)?))) {
        Some((end, suffix)) if suffix.eq_ignore_ascii_case("[1m]") => &model[..end],
        _ => model,
    }
}

/// Without a thinking suffix such as `(high)`.
fn without_thinking(model: &str) -> &str {
    let Some(inner) = model.strip_suffix(')') else {
        return model;
    };
    // The first `(` after which no other `)` comes.
    let from = inner.rfind(')').map_or(0, |at| at + 1);
    match inner[from..].find('(') {
        Some(at) => &model[..from + at],
        None => model,
    }
}

fn lists(account: &Value, model: Option<&str>) -> bool {
    model.is_some_and(|model| {
        { account["models"].as_array() }.is_some_and(|all| all.iter().any(|it| it == model))
    })
}

/// The accounts that serve a model: those that list it, else every account of
/// the driver.
fn routed<'a>(sources: &'a [Value], driver: &str, model: Option<&str>) -> Vec<&'a Value> {
    let accounts: Vec<&Value> = { sources.iter() }
        .filter_map(|source| source["accounts"].as_array())
        .flatten()
        .collect();
    let full = model.map(without_long_context);
    let base = full.map(without_thinking);
    let slug = if accounts.iter().any(|account| lists(account, base)) {
        base
    } else {
        full
    };
    let serving: BTreeSet<&str> = { accounts.iter() }
        .filter(|account| lists(account, slug))
        .filter_map(|account| account["driver"].as_str())
        .collect();
    let routes = |account: &&Value| {
        let of = account["driver"].as_str().unwrap_or_default();
        let models = account["models"].as_array();
        if serving.is_empty() {
            // A name no hub lists, such as an alias.
            of == driver && models.is_none_or(|models| !models.is_empty())
        } else if models.is_some() {
            lists(account, slug)
        } else {
            // An account whose models could not be read may serve it too.
            serving.contains(of) || of == driver
        }
    };
    accounts.iter().copied().filter(routes).collect()
}

/// The first moment, in ISO, at which one of the accounts that `sources` give
/// `model` to can work again. `None` when one of them has room left, could not
/// be read or does not say.
pub(crate) fn pool_reset_at(
    sources: &[Value],
    driver: &str,
    model: Option<&str>,
    now: i64,
) -> Option<String> {
    let mut earliest: Option<i64> = None;
    for account in routed(sources, driver, model) {
        let limits = &account["usageLimits"];
        // An account that could not be read may be the one still in the way.
        if limits.get("unavailable").is_some() {
            return None;
        }
        let resets: Option<Vec<i64>> = { limits["windows"].as_array() }
            .into_iter()
            .flatten()
            .filter(|window| {
                window["usedPercent"].as_f64().is_some_and(|it| it >= 100.0)
                    && limits_model(window["id"].as_str().unwrap_or_default(), model)
            })
            .map(|window| date_parse_in(window["resetsAt"].as_str()?, &Zone::utc()))
            .collect();
        // Of the spent windows the last to open counts; with none there is room.
        let recovers = resets?.into_iter().max()?;
        if recovers <= now {
            return None;
        }
        earliest = Some(earliest.map_or(recovers, |known| known.min(recovers)));
    }
    DateTimeUtc::from_millis(earliest?).map(DateTimeUtc::format_iso)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// `tests/oracle/resets.mjs`
    #[test]
    fn a_pool_s_reset_is_as_upstream_has_it() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/fixtures/resets.json")).unwrap();
        let now = recorded["now"].as_i64().unwrap();
        for case in recorded["cases"].as_array().unwrap() {
            let found = pool_reset_at(
                case["sources"].as_array().unwrap(),
                case["driver"].as_str().unwrap(),
                case["model"].as_str(),
                now,
            );
            assert_eq!(
                found.as_deref(),
                case["expected"].as_str(),
                "{}",
                case["name"]
            );
        }
    }
}
