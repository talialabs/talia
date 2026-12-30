//! What `/usage-limits` shows over the message field: the limits of every account the thread's
//! provider may use (`collectProviderUsageLimits`, `ComposerUsageLimits.tsx`). Recorded from
//! upstream's own code by `tests/upstream/limits_panel.mjs`.

use std::cmp::Reverse;
use std::collections::HashSet;

use serde_json::{Value, json};

use super::{Choice, Keys, Place, choices, compare, hub_name, list, providers, report, some, text};
use crate::limits::{self, Checks, Window};
use crate::time::Millis;

/// The command's name, without its slash.
pub const COMMAND: &str = "usage-limits";
pub const DESCRIPTION: &str = "Show this provider's usage limits";

/// Whether the whole message is the command.
#[must_use]
pub fn is_command(words: &str) -> bool {
    { words.trim().strip_prefix('/') }.is_some_and(|name| name.eq_ignore_ascii_case(COMMAND))
}

/// One account and what is left of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: String,
    pub driver: String,
    /// What it is called: its own name, or at a hub its address.
    pub label: String,
    /// The label is an address, which is shown only once it is asked for.
    pub private: bool,
    pub plan: Option<String>,
    pub accent: Option<String>,
    /// The hub that reports it.
    pub source: Option<String>,
    /// It has no subscription, such as an API key.
    pub unsupported: bool,
    /// Why it has no windows to show.
    pub notice: Option<String>,
    pub windows: Vec<Window>,
    /// The provider's own page about its usage.
    pub manage: Option<String>,
    pub credits: Vec<Choice>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub accounts: Vec<Account>,
    pub notices: Vec<String>,
}

impl Report {
    /// The window with the least left, and whose provider's it is (`tightestReportWindow`).
    #[must_use]
    pub fn tightest(&self) -> Option<(&str, &Window)> {
        { self.accounts.iter() }
            .filter(|one| one.notice.is_none())
            .flat_map(|one| {
                one.windows
                    .iter()
                    .map(|window| (one.driver.as_str(), window))
            })
            .min_by_key(|(_, window)| limits::left(window))
    }

    /// `Codex at 82% of the weekly window`: how much of the tightest window is spent. None where
    /// no account has a window.
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        let (driver, window) = self.tightest()?;
        if window.passed {
            let name = limits::driver_name(driver);
            let label = window.label.to_lowercase();
            return Some(format!(
                "{name} {label}: {}",
                limits::after_reset(window.checks)
            ));
        }
        Some(format!(
            "{} at {}% of the {} window",
            limits::driver_name(driver),
            100 - limits::left(window),
            window.label.to_lowercase()
        ))
    }
}

fn hubs(config: &Value) -> &[Value] {
    list(config, "usageLimitSources")
}

/// A hub that could not be read may route any provider.
fn unreadable(source: &Value) -> bool {
    source["kind"] == "cliproxy"
        && source["error"].is_string()
        && list(source, "accounts").is_empty()
}

/// Whether anything is known of the limits of this program's accounts (`hasProviderUsageLimits`).
#[must_use]
pub fn offered(config: &Value, driver: &str) -> bool {
    providers(config, &[]).any(|one| one["driver"] == driver)
        || hubs(config).iter().any(|source| {
            unreadable(source)
                || list(source, "accounts")
                    .iter()
                    .any(|one| one["driver"] == driver)
        })
}

/// The same for the program of `instance`, which may itself report nothing and have no models to
/// choose, as with an API key or without a sign-in.
#[must_use]
pub fn offered_to(config: &Value, instance: &str) -> bool {
    let selected = { list(config, "providers").iter() }.find(|one| one["instanceId"] == instance);
    selected.is_some_and(|one| offered(config, text(one, "driver")))
}

fn checked(value: &Value) -> Option<Millis> {
    report(value).map(|one| one.limits.checked_at)
}

/// The windows of an account, in the provider's order.
fn windows(driver: &str, value: &Value, now: Millis, checks: bool) -> Vec<Window> {
    let mut windows = report(value).map_or_else(Vec::new, |one| {
        let windows = one.limits.windows.into_iter();
        windows.map(|one| one.drawn(now, checks)).collect()
    });
    if driver == "antigravity" {
        windows.sort_by(|a, b| compare(driver, a, b));
    }
    windows
}

/// What an account shows of its own report.
fn account(
    id: String,
    driver: &str,
    label: String,
    value: &Value,
    (now, checks): (Millis, bool),
) -> Account {
    let unsupported = value["unavailable"]["reason"] == "unsupported";
    Account {
        id,
        driver: driver.to_owned(),
        private: label.contains('@'),
        label,
        plan: None,
        accent: None,
        source: None,
        unsupported,
        notice: if unsupported {
            Some("Usage unavailable for this API connection".to_owned())
        } else {
            report(value).and_then(|one| one.notice())
        },
        windows: windows(driver, value, now, checks),
        manage: some(text(&value["externalUsage"], "url")),
        credits: Vec::new(),
    }
}

/// An account that is signed in here, as the user calls it: `Claude · Work` (`accountLabel` of the
/// redesign).
fn native_label(provider: &Value) -> String {
    let (instance, driver) = (text(provider, "instanceId"), text(provider, "driver"));
    let called = limits::driver_name(driver);
    let name = match text(provider, "displayName").trim() {
        "" if instance == driver => "",
        "" => instance,
        name => name,
    };
    if name.is_empty() || name.to_lowercase() == called.to_lowercase() {
        called.to_owned()
    } else {
        format!("{called} · {name}")
    }
}

/// A login that is signed in here: which instance's report counts, and which one's credits.
struct Native<'a> {
    key: Option<String>,
    row: String,
    usage: &'a Value,
    credits: Option<&'a Value>,
}

fn natives<'a>(
    config: &'a Value,
    keys: &Keys,
    drivers: &HashSet<&str>,
    routed: Option<&HashSet<String>>,
) -> Vec<Native<'a>> {
    let mut found: Vec<Native<'a>> = Vec::new();
    for provider in providers(config, &[]) {
        let Some(own) = report(&provider["usageLimits"]) else {
            continue;
        };
        if !drivers.contains(text(provider, "driver")) {
            continue;
        }
        let key = keys.provider(provider);
        // Behind a hub a login here counts only as one of the accounts the hub routes to.
        if routed.is_some_and(|all| !key.as_ref().is_some_and(|key| all.contains(key))) {
            continue;
        }
        let row =
            { key.clone() }.unwrap_or_else(|| format!("instance:{}", text(provider, "instanceId")));
        let banked = provider["usageLimits"]["resetCredits"].is_object();
        let Some(seen) = found.iter_mut().find(|one| one.row == row) else {
            found.push(Native {
                key,
                row,
                usage: provider,
                credits: banked.then_some(provider),
            });
            continue;
        };
        let read = own.limits.checked_at;
        let before = report(&seen.usage["usageLimits"]);
        let usable_before = before.as_ref().is_some_and(|one| one.failure().is_none());
        let usable = own.failure().is_none();
        let fresher = |other: Option<Millis>| other.is_none_or(|other| read > other);
        if (usable && !usable_before)
            || (usable == usable_before && fresher(before.map(|one| one.limits.checked_at)))
        {
            seen.usage = provider;
        }
        if banked && fresher(seen.credits.and_then(|one| checked(&one["usageLimits"]))) {
            seen.credits = Some(provider);
        }
    }
    found
}

/// The credits of a login here: its own, or those a hub has read of it since.
fn native_credits(native: &Native<'_>, keys: &Keys, shown: &[Value], now: Millis) -> Vec<Choice> {
    let mut theirs: Vec<(&Value, &Value)> = shown
        .iter()
        .flat_map(|source| {
            list(source, "accounts")
                .iter()
                .map(move |one| (source, one))
        })
        .filter(|(_, one)| {
            native.key.is_some()
                && keys.hub(one) == native.key
                && one["usageLimits"]["resetCredits"].is_object()
                && report(&one["usageLimits"]).is_some_and(|one| one.failure().is_none())
        })
        .collect();
    theirs.sort_by_key(|(_, one)| Reverse(checked(&one["usageLimits"])));
    let hub = theirs.first();
    let own = native.credits.map(|one| &one["usageLimits"]);
    let banked = match hub {
        Some((_, one)) if own.is_none_or(|own| checked(&one["usageLimits"]) > checked(own)) => {
            &one["usageLimits"]["resetCredits"]
        }
        _ => match own {
            Some(own) => &own["resetCredits"],
            None => return Vec::new(),
        },
    };
    let through_hub = hub.and_then(|(source, one)| hub_input(source, one));
    let input = through_hub.unwrap_or_else(|| {
        let instance = native.credits.unwrap_or(native.usage);
        json!({"instanceId": text(instance, "instanceId")})
    });
    choices(banked, &input, now, false)
}

/// What redeems a credit of a hub's account.
fn hub_input(source: &Value, account: &Value) -> Option<Value> {
    let credit = account["usageLimits"]["resetCredits"]["nextCreditId"].as_str()?;
    (!credit.is_empty()).then(|| {
        json!({"sourceId": text(source, "id"), "accountId": text(account, "id"),
            "creditId": credit})
    })
}

/// Why a custom endpoint has no accounts to show (`limitPoolNotice`).
fn pool_notice(config: &Value, selected: &Value) -> Option<String> {
    let driver = text(selected, "driver");
    let known = |source: &Value| {
        list(source, "accounts")
            .iter()
            .any(|one| one["driver"] == driver)
    };
    let usage = report(&selected["usageLimits"]);
    let email = text(&selected["auth"], "email");
    if selected["auth"]["type"] != "customEndpoint"
        || super::login(driver, email, usage.as_ref()).is_some()
        || hubs(config).iter().any(known)
    {
        return None;
    }
    let failed = hubs(config).iter().find_map(|one| {
        Some(format!(
            "{}: {}",
            text(one, "label"),
            one["error"].as_str()?
        ))
    });
    Some(failed.unwrap_or_else(|| {
        let name = match text(selected, "displayName").trim() {
            "" => limits::driver_name(driver),
            name => name,
        };
        format!(
            "{name} runs through a custom endpoint. Add its usage provider in Settings → \
             Providers → Usage providers to see the limits of the accounts behind it."
        )
    }))
}

/// The accounts that the instance's requests with `model` may use up. None where nothing is known
/// of their limits.
#[must_use]
pub fn read(
    config: &Value,
    instance: &str,
    model: Option<&str>,
    now: Millis,
    checks: Checks,
) -> Option<Report> {
    let selected =
        { list(config, "providers").iter() }.find(|one| one["instanceId"] == instance)?;
    let driver = text(selected, "driver");
    // Only of an instance that is sent to a hub is it known which accounts it reaches.
    let endpoint = selected["auth"]["endpoint"].as_str();
    let reached: Vec<Value> = { hubs(config).iter() }
        .filter(|one| endpoint.is_some() && one["origin"].as_str() == endpoint)
        .cloned()
        .collect();
    let through_hub = !reached.is_empty();
    let serves = limits::routes(&reached, driver, model);
    let routes = |one: &Value| {
        if through_hub {
            serves(one)
        } else {
            one["driver"] == driver
        }
    };
    let shown: &[Value] = if through_hub { &reached } else { hubs(config) };
    let behind = || {
        shown
            .iter()
            .flat_map(|source| list(source, "accounts"))
            .filter(|one| routes(one))
    };
    let mut drivers: HashSet<&str> = behind().map(|one| text(one, "driver")).collect();
    if drivers.is_empty() {
        drivers.insert(driver);
    }
    if !drivers.iter().any(|one| offered(config, one)) {
        return None;
    }
    let place = Place {
        id: "",
        label: "",
        config,
        checks,
    };
    let keys = Keys::read(&[place], &[]);
    let routed: Option<HashSet<String>> =
        through_hub.then(|| behind().filter_map(|one| keys.hub(one)).collect());
    let natives = natives(config, &keys, &drivers, routed.as_ref());
    let mut here: HashSet<&str> = HashSet::new();
    let mut accounts = Vec::new();
    for native in &natives {
        let provider = native.usage;
        let usage = &provider["usageLimits"];
        let usable = !usage["unavailable"].is_object() && !list(usage, "windows").is_empty();
        here.extend(native.key.as_deref().filter(|_| usable));
        let driver = text(provider, "driver");
        let label = native_label(provider);
        accounts.push(Account {
            plan: some(text(&provider["auth"], "label")),
            accent: some(text(provider, "accentColor")),
            credits: native_credits(native, &keys, shown, now),
            ..account(
                text(provider, "instanceId").to_owned(),
                driver,
                label,
                usage,
                (now, checks.of(driver)),
            )
        });
    }
    let mut notices: Vec<String> = Vec::new();
    let mut nameless = 0;
    for source in shown {
        let theirs = || list(source, "accounts").iter().filter(|one| routes(one));
        for one in theirs() {
            if keys.hub(one).is_some_and(|key| here.contains(key.as_str())) {
                continue;
            }
            nameless += 1;
            let driver = text(one, "driver");
            let id = text(one, "id");
            let label = match (text(one, "email").trim(), hub_name(id)) {
                ("", "") => format!("{} account {nameless}", capital(driver)),
                ("", name) => name.to_owned(),
                (email, _) => email.to_owned(),
            };
            let usage = &one["usageLimits"];
            accounts.push(Account {
                plan: some(text(one, "plan")),
                source: some(text(source, "label")),
                credits: hub_input(source, one).map_or_else(Vec::new, |input| {
                    choices(&usage["resetCredits"], &input, now, false)
                }),
                ..account(
                    format!("{}:{id}", text(source, "id")),
                    driver,
                    label,
                    usage,
                    (now, checks.sources),
                )
            });
        }
        if let Some(error) = source["error"].as_str()
            && (theirs().next().is_some() || list(source, "accounts").is_empty())
        {
            notices.push(format!("{}: {error}", text(source, "label")));
        }
    }
    if let Some(pool) = pool_notice(config, selected)
        && !notices.contains(&pool)
    {
        notices.push(pool);
    }
    Some(Report { accounts, notices })
}

fn capital(driver: &str) -> String {
    if driver == "claudeAgent" {
        return "Claude".to_owned();
    }
    let mut letters = driver.chars();
    let first: String = letters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .collect();
    first + letters.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(report: &Report) -> Value {
        let accounts = report.accounts.iter().map(|one| {
            let windows: Vec<_> = one.windows.iter().map(|one| &one.id).collect();
            let credits: Vec<_> = { one.credits.iter() }
                .map(|one| json!([one.summary, one.about, one.action, one.input]))
                .collect();
            json!({"id": one.id, "driver": one.driver, "label": one.label,
                "private": one.private, "plan": one.plan,
                "accent": one.accent, "source": one.source, "unsupported": one.unsupported,
                "notice": one.notice, "windows": windows, "manage": one.manage,
                "credits": credits})
        });
        json!({"accounts": accounts.collect::<Vec<_>>(), "notices": report.notices,
            "summary": report.summary()})
    }

    #[test]
    fn the_panel_is_the_web_apps() {
        let said: Value = serde_json::from_str(include_str!(
            "../../../tests/upstream/expected/limits_panel.json"
        ))
        .expect("expectations");
        let now = said["now"].as_i64().expect("a time");
        let cases = said["cases"].as_array().expect("cases");
        assert!(cases.len() > 10);
        for case in cases {
            let name = text(case, "name");
            let config = &case["config"];
            for asked in list(case, "asked") {
                let instance = text(asked, "instance");
                let model = asked["model"].as_str();
                let found = read(config, instance, model, now, Checks::default());
                let found = found.as_ref().map_or(Value::Null, written);
                assert_eq!(found, asked["said"], "{name}: {instance} {model:?}");
            }
            for (driver, there) in case["offered"].as_object().expect("drivers") {
                assert_eq!(offered(config, driver), *there, "{name}: {driver}");
            }
        }
    }

    #[test]
    fn only_the_whole_message_is_the_command() {
        assert!(is_command(" /Usage-Limits\n"));
        assert!(!is_command("/usage-limits now"));
        assert!(!is_command("usage-limits"));
    }
}
