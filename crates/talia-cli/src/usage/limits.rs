//! The subscription limits of one environment as `cli/usage.ts` reports them,
//! with what it takes from `shared/usageLimits.ts`: one row an account, however
//! many providers and hubs report it.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::ops::ControlFlow;

use serde_json::{Map, Value, json};
use talia_prims::{DateTimeUtc, js};

/// Folds the events of `subscribeServerConfig` into the settings' snapshot, and
/// ends when every hub that is on has said what it has.
pub(super) fn follow(config: &mut Option<Value>, mut event: Value) -> ControlFlow<Value> {
    let kind = event["type"].as_str().unwrap_or_default().to_owned();
    if kind == "snapshot" {
        *config = Some(event["config"].take());
    } else if let Some(config) = config.as_mut() {
        match kind.as_str() {
            "settingsUpdated" => config["settings"] = event["payload"]["settings"].take(),
            "providerStatuses" => config["providers"] = event["payload"]["providers"].take(),
            "usageLimitSourcesUpdated" => {
                config["usageLimitSources"] = event["payload"]["sources"].take();
            }
            _ => {}
        }
    }
    let complete = |config: &Value| {
        if config["environment"]["capabilities"]["usageLimitSources"] != true {
            return true;
        }
        let Some(sources) = config["usageLimitSources"].as_array() else {
            return false;
        };
        config["settings"]["usageLimitSources"]
            .as_object()
            .into_iter()
            .flatten()
            .all(|(id, source)| {
                source["enabled"] != true || sources.iter().any(|read| read["id"] == id.as_str())
            })
    };
    match config.take_if(|config| complete(config)) {
        Some(config) => ControlFlow::Break(config),
        None => ControlFlow::Continue(()),
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A field that is there.
fn said(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

fn checked(value: &Value) -> i64 {
    DateTimeUtc::parse(text(&value["checkedAt"])).map_or(i64::MIN, DateTimeUtc::millis)
}

/// `providersWithLimits`.
fn providers(config: &Value) -> impl Iterator<Item = &Value> {
    list(&config["providers"]).iter().filter(|provider| {
        provider["enabled"] == true
            && provider["installed"] == true
            && provider["availability"] != "unavailable"
            && provider["usageLimits"].is_object()
    })
}

/// `limitsNotice` of `usageLimits.ts`: why an account has no bars.
fn no_bars(limits: &Value) -> Option<String> {
    let message = |or: &str| {
        said(&limits["unavailable"]["message"])
            .unwrap_or(or)
            .to_owned()
    };
    match text(&limits["unavailable"]["reason"]) {
        "unsupported" => Some(message("This account has no subscription limits.")),
        "probeFailed" => Some(message("Could not read limits.")),
        _ => list(&limits["windows"])
            .is_empty()
            .then(|| "No limits reported.".to_owned()),
    }
}

/// `limitsNotice` of `usageLimitsCopy.ts`.
fn notice(limits: &Value) -> Option<String> {
    if limits["needsUsageAccess"] == true {
        return Some("Allow usage access to show this agent's limits.".to_owned());
    }
    no_bars(limits)
}

/// Who an account is, by its e-mail or its credential.
fn login(driver: &str, email: Option<&str>, limits: &Value) -> Option<String> {
    if let Some(email) = email.map(|email| js::to_lower_case(js::trim(email)))
        && !email.is_empty()
    {
        return Some(format!("{driver}:{email}"));
    }
    said(&limits["credentialFingerprint"]).map(|print| format!("{driver}:credential:{print}"))
}

/// Which workspaces each login is known with, so that a report without one can
/// be given the only one there is.
struct Logins(HashMap<String, Vec<String>>);

impl Logins {
    fn new(config: &Value) -> Self {
        let native = list(&config["providers"])
            .iter()
            .filter(|provider| provider["enabled"] == true)
            .map(|provider| {
                (
                    login_of_provider(provider),
                    &provider["auth"]["workspaceId"],
                )
            });
        let hubs = list(&config["usageLimitSources"])
            .iter()
            .flat_map(|source| list(&source["accounts"]))
            .map(|account| (login_of_hub(account), &account["workspaceId"]));
        let mut workspaces: HashMap<String, Vec<String>> = HashMap::new();
        for (login, workspace) in native.chain(hubs) {
            if let (Some(login), Some(workspace)) = (login, said(workspace)) {
                let known = workspaces.entry(login).or_default();
                if !known.iter().any(|seen| seen == workspace) {
                    known.push(workspace.to_owned());
                }
            }
        }
        Self(workspaces)
    }

    fn resolve(&self, login: Option<String>, workspace: &Value) -> Option<String> {
        let login = login?;
        if let Some(workspace) = said(workspace) {
            return Some(format!("{login}:{workspace}"));
        }
        match self.0.get(&login) {
            None => Some(login),
            Some(known) => match known.as_slice() {
                [only] => Some(format!("{login}:{only}")),
                _ => None,
            },
        }
    }

    /// The row a provider's report goes in.
    fn native_row(&self, environment: &str, provider: &Value) -> String {
        self.resolve(
            login_of_provider(provider),
            &provider["auth"]["workspaceId"],
        )
        .unwrap_or_else(|| format!("{environment}:{}", text(&provider["instanceId"])))
    }

    /// The row a hub's report goes in.
    fn hub_row(&self, environment: &str, source: &Value, account: &Value) -> String {
        self.resolve(login_of_hub(account), &account["workspaceId"])
            .unwrap_or_else(|| account_in(&hub(environment, source), account))
    }
}

fn login_of_provider(provider: &Value) -> Option<String> {
    login(
        text(&provider["driver"]),
        provider["auth"]["email"].as_str(),
        &provider["usageLimits"],
    )
}

fn login_of_hub(account: &Value) -> Option<String> {
    login(
        text(&account["driver"]),
        account["email"].as_str(),
        &account["usageLimits"],
    )
}

fn account_in(hub: &str, account: &Value) -> String {
    let workspace = said(&account["workspaceId"]).map(|id| format!(":{id}"));
    format!(
        "{hub}:{}{}",
        text(&account["id"]),
        workspace.unwrap_or_default()
    )
}

/// Whether only this machine is meant by a hub's address.
fn local(endpoint: &str) -> bool {
    let Some(rest) = endpoint
        .strip_prefix("http://")
        .or_else(|| endpoint.strip_prefix("https://"))
    else {
        return true;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.contains(['?', '#', '@']) {
        return true;
    }
    let host = match authority.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or_default(),
        None => authority.split(':').next().unwrap_or_default(),
    };
    let host = host.to_ascii_lowercase();
    let name = host.trim_end_matches('.');
    name.is_empty()
        || name == "localhost"
        || name.ends_with(".localhost")
        || name == "::1"
        || name == "::"
        || name == "0.0.0.0"
        || name.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
        || name.starts_with("::ffff:127.")
        || name.starts_with("::ffff:7f")
}

/// `hubIdentity`: only a remote address names the same hub anywhere.
fn hub(environment: &str, source: &Value) -> String {
    match said(&source["endpoint"]) {
        Some(endpoint) if !local(endpoint) => endpoint.to_owned(),
        _ => own(environment, source),
    }
}

fn own(environment: &str, source: &Value) -> String {
    format!("{environment}:{}", text(&source["id"]))
}

/// `hubAccountName`: the id without a `.json` at its end.
fn hub_name(account: &Value) -> &str {
    let id = text(&account["id"]);
    let cut = id.len().saturating_sub(5);
    match id.get(cut..) {
        Some(end) if end.eq_ignore_ascii_case(".json") => id.get(..cut).unwrap_or(id),
        _ => id,
    }
}

/// `PROVIDER_DISPLAY_NAMES`.
fn driver_name(driver: &str) -> Option<&'static str> {
    Some(match driver {
        "antigravity" => "Antigravity",
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        "cursor" => "Grok Build",
        "grok" => "Grok Build (legacy ACP)",
        "fx" => "fx",
        "kiro" => "Kiro",
        "muse" => "Muse Code",
        "acpRegistry" => "ACP Registry",
        "pi" => "Pi",
        "opencode" => "OpenCode",
        _ => return None,
    })
}

struct Account {
    key: String,
    driver: String,
    name: Option<String>,
    email: Option<String>,
    plan: Option<String>,
    /// Reported by a provider of this environment, not only by a hub.
    here: bool,
    source_label: Option<String>,
    limits: Value,
}

#[derive(Default)]
struct Accounts {
    rows: Vec<String>,
    by_row: HashMap<String, Account>,
    /// The freshest resets and plan reported for a row, and when.
    credits: HashMap<String, (i64, Value)>,
    plans: HashMap<String, (i64, String)>,
}

fn fresher<T>(into: &mut HashMap<String, (i64, T)>, row: &str, at: i64, value: T) {
    if into.get(row).is_none_or(|(seen, _)| at > *seen) {
        into.insert(row.to_owned(), (at, value));
    }
}

impl Accounts {
    fn merge(&mut self, row: String, next: Account) {
        let at = checked(&next.limits);
        let credits = &next.limits["resetCredits"];
        if credits.is_object() {
            fresher(&mut self.credits, &row, at, credits.clone());
        }
        if let Some(plan) = next.plan.clone().filter(|plan| !plan.is_empty()) {
            fresher(&mut self.plans, &row, at, plan);
        }
        let Some(previous) = self.by_row.get_mut(&row) else {
            self.rows.push(row.clone());
            self.by_row.insert(row, next);
            return;
        };
        let hub_email = [&*previous, &next]
            .iter()
            .any(|account| !account.here && account.email.is_some());
        let default = driver_name(&previous.driver).map(js::to_lower_case);
        let is_default = |name: Option<&str>| name.map(js::to_lower_case) == default;
        let name = [&previous.name, &next.name]
            .into_iter()
            .flatten()
            .find(|name| !is_default(Some(name)))
            .or(previous.name.as_ref())
            .or(next.name.as_ref())
            .cloned();
        previous.name = name.filter(|name| !(hub_email && is_default(Some(name))));
        previous.plan = self
            .plans
            .get(&row)
            .map(|(_, plan)| plan.clone())
            .or_else(|| previous.plan.clone())
            .or(next.plan);
        previous.here |= next.here;
        previous.source_label = match previous.here {
            true => None,
            false => previous.source_label.take().or(next.source_label),
        };
        if at > checked(&previous.limits) {
            previous.limits = next.limits;
        }
        if let Some(limits) = previous.limits.as_object_mut() {
            match self.credits.get(&row) {
                Some((_, credits)) => {
                    limits.insert("resetCredits".to_owned(), credits.clone());
                }
                None => {
                    limits.shift_remove("resetCredits");
                }
            }
        }
    }
}

/// `collectLimitAccounts` of one environment.
fn accounts(config: &Value, environment: &str, logins: &Logins) -> Vec<Account> {
    let mut accounts = Accounts::default();
    for provider in providers(config) {
        let limits = &provider["usageLimits"];
        if no_bars(limits).is_some() {
            continue;
        }
        let account = Account {
            key: format!("{environment}:{}", text(&provider["instanceId"])),
            driver: text(&provider["driver"]).to_owned(),
            name: said(&provider["displayName"])
                .map(js::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
            email: provider["auth"]["email"].as_str().map(str::to_owned),
            plan: provider["auth"]["label"].as_str().map(str::to_owned),
            here: true,
            source_label: None,
            limits: limits.clone(),
        };
        accounts.merge(logins.native_row(environment, provider), account);
    }
    for source in list(&config["usageLimitSources"]) {
        for reported in list(&source["accounts"]) {
            let limits = &reported["usageLimits"];
            if no_bars(limits).is_some() {
                continue;
            }
            // A known login keeps the public id apart from others'.
            let resolved = logins.resolve(login_of_hub(reported), &reported["workspaceId"]);
            let prefix = match resolved {
                Some(_) => own(environment, source),
                None => hub(environment, source),
            };
            let email = reported["email"].as_str().map(str::to_owned);
            let account = Account {
                key: account_in(&prefix, reported),
                driver: text(&reported["driver"]).to_owned(),
                name: match email.as_deref().is_some_and(|email| !email.is_empty()) {
                    true => None,
                    false => Some(hub_name(reported).to_owned()),
                },
                email,
                plan: reported["plan"].as_str().map(str::to_owned),
                here: false,
                source_label: Some(text(&source["label"]).to_owned()),
                limits: limits.clone(),
            };
            accounts.merge(logins.hub_row(environment, source, reported), account);
        }
    }
    let Accounts {
        rows, mut by_row, ..
    } = accounts;
    rows.iter().filter_map(|row| by_row.remove(row)).collect()
}

fn window(window: &Value) -> Value {
    let used = window["usedPercent"].as_f64().unwrap_or(0.0);
    // `Math.round`, on a number from 0 to 100.
    let remaining = (100.0 - used.clamp(0.0, 100.0) + 0.5).floor();
    let mut window = window.clone();
    if let Some(window) = window.as_object_mut() {
        window.insert("remainingPercent".to_owned(), json!(remaining));
    }
    window
}

fn windows(list_of: &Value) -> Value {
    list(list_of).iter().map(window).collect()
}

/// An object without the fields that have nothing in them.
fn object(fields: Vec<(&str, Option<Value>)>) -> Value {
    let fields = fields
        .into_iter()
        .filter_map(|(name, value)| Some((name.to_owned(), value?)));
    Value::Object(fields.collect::<Map<_, _>>())
}

fn account_report(account: Account) -> Value {
    let limits = &account.limits;
    let credits = limits["resetCredits"].is_object().then(|| {
        let credits = &limits["resetCredits"];
        object(vec![
            ("availableCount", credits.get("availableCount").cloned()),
            ("nextExpiresAt", credits.get("nextExpiresAt").cloned()),
        ])
    });
    let limits = object(vec![
        ("checkedAt", limits.get("checkedAt").cloned()),
        ("windows", Some(windows(&limits["windows"]))),
        ("resetCredits", credits),
    ]);
    object(vec![
        ("id", Some(json!(account.key))),
        ("driver", Some(json!(account.driver))),
        ("displayName", Some(json!(account.name))),
        ("email", account.email.map(Value::from)),
        ("plan", account.plan.map(Value::from)),
        ("sourceLabel", Some(json!(account.source_label))),
        ("limits", Some(limits)),
    ])
}

/// `collectHttpQuotaSources`: each HTTP hub with quotas once, as last read.
fn quota_sources(config: &Value, environment: &str) -> Vec<Value> {
    let mut hubs: Vec<(String, &Value)> = Vec::new();
    for source in list(&config["usageLimitSources"]) {
        if source["kind"] != "http" || list(&source["quotaAccounts"]).is_empty() {
            continue;
        }
        let key = hub(environment, source);
        match hubs.iter_mut().find(|(seen, _)| *seen == key) {
            Some((_, seen)) if checked(seen) >= checked(source) => {}
            Some((_, seen)) => *seen = source,
            None => hubs.push((key, source)),
        }
    }
    hubs.into_iter()
        .map(|(_, source)| {
            let accounts: Vec<Value> = list(&source["quotaAccounts"])
                .iter()
                .map(|account| {
                    let mut account = account.clone();
                    let reported = windows(&account["windows"]);
                    account["windows"] = reported;
                    account
                })
                .collect();
            json!({
                "id": source["id"],
                "label": source["label"],
                "checkedAt": source["checkedAt"],
                "accounts": accounts,
            })
        })
        .collect()
}

/// `collectLimitNotices` of one environment: what has no row, and why.
fn notices(config: &Value, environment: &str, logins: &Logins) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut add = |line: String| {
        if !all.contains(&line) {
            all.push(line);
        }
    };
    // A failed hub read needs no notice when another report has the row.
    let mut shown: HashSet<String> = providers(config)
        .filter(|provider| notice(&provider["usageLimits"]).is_none())
        .map(|provider| logins.native_row(environment, provider))
        .collect();
    let sources = list(&config["usageLimitSources"]);
    for source in sources {
        for account in list(&source["accounts"]) {
            if notice(&account["usageLimits"]).is_none() {
                shown.insert(logins.hub_row(environment, source, account));
            }
        }
    }
    for provider in providers(config) {
        let limits = &provider["usageLimits"];
        // A bare unsupported means there are no limits to have.
        if limits["unavailable"]["reason"] == "unsupported"
            && (said(&limits["unavailable"]["message"]).is_none()
                || limits["externalUsage"].is_object())
        {
            continue;
        }
        let name = said(&provider["displayName"])
            .map(js::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| text(&provider["driver"]));
        if let Some(notice) = notice(limits) {
            add(format!("{name}: {notice}"));
        }
    }
    for source in sources {
        let label = text(&source["label"]);
        let accounts = list(&source["accounts"]);
        let unread: Vec<&str> = list(&source["unreadProviders"]).iter().map(text).collect();
        let reported = match source["kind"] == "http" {
            true => list(&source["quotaAccounts"]).len(),
            false => accounts.len(),
        };
        if let Some(error) = said(&source["error"]) {
            add(format!("{label}: {error}"));
        } else if accounts.is_empty() && !unread.is_empty() {
            add(format!(
                "{label}: No Codex, Claude, or Grok accounts. Skipped {}.",
                unread.join(", ")
            ));
        } else if reported == 0 {
            add(format!("{label}: No accounts reported."));
        }
        for account in accounts {
            if account["usageLimits"]["unavailable"]["reason"] != "probeFailed" {
                continue;
            }
            if shown.insert(logins.hub_row(environment, source, account)) {
                let name = account["email"]
                    .as_str()
                    .unwrap_or_else(|| hub_name(account));
                let why = notice(&account["usageLimits"]).unwrap_or_default();
                add(format!("{label} · {name}: {why}"));
            }
        }
    }
    all
}

pub(super) fn report(config: &Value, read_at: &str) -> Value {
    let environment = text(&config["environment"]["environmentId"]);
    let logins = Logins::new(config);
    let accounts: Vec<Value> = accounts(config, environment, &logins)
        .into_iter()
        .map(account_report)
        .collect();
    json!({
        "readAt": read_at,
        "cached": true,
        "accounts": accounts,
        "quotaSources": quota_sources(config, environment),
        "notices": notices(config, environment, &logins),
    })
}
