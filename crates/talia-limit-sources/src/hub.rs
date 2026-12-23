//! A CLIProxyAPI hub (`usage/cliproxyApi.ts`): the accounts it shares and
//! what each has left, asked of the provider through the hub, which puts the
//! account's token in itself. talia never sees one.

use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::time::Duration;

use futures_util::future::join_all;
use futures_util::stream::{self, StreamExt as _};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use talia_prims::datetime::{Zone, date_parse_in};
use talia_prims::{Clock, DateTimeUtc, js, timeout};
use url::Url;

use crate::fetch::{Ask, Failure, Http};

const CODEX_BASE: &str = "https://chatgpt.com/backend-api/wham";
const CLAUDE_USAGE: &str = "https://api.anthropic.com/api/oauth/usage";
const GROK_USAGE: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const GROK_CLI_VERSION: &str = "1.0.77";
const MANAGEMENT_TIMEOUT: Duration = Duration::from_secs(15);
/// For what an account can be shown without.
const OPTIONAL_TIMEOUT: Duration = Duration::from_secs(2);
/// Upstream reads any length; this is far past any hub's list.
const MOST_BYTES: usize = 16 * 1024 * 1024;
const PAGE: &str = "/management.html";
/// Names a redemption the same however often, and from wherever, it is tried.
const REDEEM_NAMESPACE: [u8; 16] = [
    0x6f, 0x1c, 0x2a, 0x9e, 0x2d, 0x4b, 0x4c, 0x1e, 0x9a, 0x7f, 0x3b, 0x8d, 0x5e, 0x0c, 0x1a, 0x42,
];

/// Why something failed, in words a client may be shown: at most a status or
/// the name of a failure, never what the hub answered.
#[derive(Debug)]
pub(crate) enum Failed {
    Told(String),
    /// An answer that does not have the form.
    Unreadable,
}

impl Failed {
    fn or(self, unreadable: &str) -> String {
        match self {
            Self::Told(detail) => detail,
            Self::Unreadable => unreadable.to_owned(),
        }
    }
}

fn told(detail: impl Into<String>) -> Failed {
    Failed::Told(detail.into())
}

/// A key that may be left out, but is not `null` when it is there.
fn given<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

/// A key that has to be there, but may be `null`.
fn there<'de, T: Deserialize<'de>, D: Deserializer<'de>>(from: D) -> Result<Option<T>, D::Error> {
    Option::deserialize(from)
}

#[derive(Deserialize)]
struct AuthFiles {
    files: Vec<AuthFile>,
}

#[derive(Deserialize)]
struct AuthFile {
    id: String,
    auth_index: String,
    provider: String,
    #[serde(default, deserialize_with = "given")]
    email: Option<String>,
    #[serde(default, deserialize_with = "given")]
    disabled: Option<bool>,
    #[serde(default, deserialize_with = "given")]
    id_token: Option<IdToken>,
}

#[derive(Deserialize)]
struct IdToken {
    #[serde(default, deserialize_with = "given")]
    chatgpt_account_id: Option<String>,
    #[serde(default, deserialize_with = "given")]
    chatgpt_plan_type: Option<String>,
    #[serde(default, deserialize_with = "given")]
    plan_type: Option<String>,
}

#[derive(Deserialize)]
struct Models {
    models: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
}

#[derive(Deserialize)]
struct Passed {
    status_code: f64,
    body: String,
}

#[derive(Deserialize)]
struct CodexUsage {
    #[serde(default, deserialize_with = "given")]
    plan_type: Option<String>,
    #[serde(deserialize_with = "there")]
    rate_limit: Option<RateLimit>,
}

#[derive(Deserialize)]
struct RateLimit {
    primary_window: Option<CodexWindow>,
    secondary_window: Option<CodexWindow>,
}

#[derive(Deserialize)]
struct CodexWindow {
    used_percent: f64,
    reset_at: Option<f64>,
    #[serde(default)]
    reset_after_seconds: Value,
    #[serde(default, deserialize_with = "given")]
    limit_window_seconds: Option<f64>,
}

#[derive(Deserialize)]
struct Credits {
    credits: Vec<Credit>,
}

#[derive(Deserialize)]
struct Credit {
    id: String,
    status: String,
    reset_type: String,
    expires_at: String,
}

#[derive(Deserialize)]
struct ClaudeUsage {
    #[serde(default)]
    five_hour: Option<ClaudeWindow>,
    #[serde(default)]
    seven_day: Option<ClaudeWindow>,
    #[serde(default)]
    spend: Value,
    #[serde(default)]
    extra_usage: Option<ExtraUsage>,
    #[serde(default, deserialize_with = "given")]
    limits: Option<Vec<ClaudeLimit>>,
}

#[derive(Deserialize)]
struct ClaudeWindow {
    #[serde(deserialize_with = "there")]
    utilization: Option<f64>,
    #[serde(deserialize_with = "there")]
    resets_at: Option<String>,
}

#[derive(Deserialize)]
struct ExtraUsage {
    is_enabled: bool,
    #[serde(deserialize_with = "there")]
    monthly_limit: Option<f64>,
    #[serde(deserialize_with = "there")]
    used_credits: Option<f64>,
    #[serde(deserialize_with = "there")]
    utilization: Option<f64>,
}

#[derive(Deserialize)]
struct ClaudeLimit {
    kind: String,
    percent: Option<f64>,
    resets_at: Option<String>,
    scope: Option<Scope>,
}

#[derive(Deserialize)]
struct Scope {
    model: Option<Named>,
}

#[derive(Deserialize)]
struct Named {
    display_name: String,
}

#[derive(Deserialize)]
struct GrokUsage {
    #[serde(default, deserialize_with = "given")]
    config: Option<GrokConfig>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GrokConfig {
    #[serde(default, deserialize_with = "given")]
    credit_usage_percent: Option<f64>,
    #[serde(default, deserialize_with = "given")]
    current_period: Option<Period>,
}

#[derive(Deserialize)]
struct Period {
    #[serde(default, rename = "type", deserialize_with = "given")]
    kind: Option<String>,
    #[serde(default)]
    start: Value,
    #[serde(default, deserialize_with = "given")]
    end: Option<String>,
}

#[derive(Deserialize)]
struct Consumed {
    code: String,
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, Failed> {
    serde_json::from_value(value).map_err(|_| Failed::Unreadable)
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, Failed> {
    serde_json::from_str(text).map_err(|_| Failed::Unreadable)
}

fn millis(text: &str) -> Option<i64> {
    date_parse_in(text, &Zone::utc())
}

fn iso(millis: i64) -> Option<String> {
    DateTimeUtc::from_millis(millis).map(DateTimeUtc::format_iso)
}

fn now(clock: &dyn Clock) -> String {
    iso(clock.now_millis()).unwrap_or_default()
}

/// Whose an account is, as the hub lists it.
fn identity(account: &AuthFile) -> Map<String, Value> {
    let mut identity = Map::new();
    if let Some(email) = account.email.as_deref().filter(|email| !email.is_empty()) {
        identity.insert("email".to_owned(), email.into());
    }
    let workspace = account.id_token.as_ref();
    let workspace = workspace.and_then(|token| token.chatgpt_account_id.as_deref());
    if let Some(workspace) = workspace.map(js::trim).filter(|id| !id.is_empty()) {
        identity.insert("workspaceId".to_owned(), workspace.into());
    }
    identity
}

fn driver(provider: &str) -> Option<&'static str> {
    match provider {
        "codex" => Some("codex"),
        "claude" => Some("claudeAgent"),
        // Grok Build logins report as the cursor driver.
        "xai" => Some("cursor"),
        _ => None,
    }
}

/// What the provider is sent, with `$TOKEN$` where the hub puts the token.
fn headers(account: &AuthFile) -> Value {
    match account.provider.as_str() {
        "codex" => {
            let mut header = json!({
                "Authorization": "Bearer $TOKEN$",
                "Content-Type": "application/json",
                "OpenAI-Beta": "codex-1",
                "Originator": "Codex Desktop",
            });
            let token = account.id_token.as_ref();
            let workspace = token.and_then(|token| token.chatgpt_account_id.as_deref());
            if let Some(workspace) = workspace.filter(|id| !id.is_empty()) {
                header["Chatgpt-Account-Id"] = workspace.into();
            }
            header
        }
        "claude" => json!({
            "Authorization": "Bearer $TOKEN$",
            "anthropic-beta": "oauth-2025-04-20",
            // Without it the usage endpoint can answer 429.
            "User-Agent": "claude-code/2.1.273",
        }),
        _ => json!({
            "Authorization": "Bearer $TOKEN$",
            "x-xai-token-auth": "xai-grok-cli",
            "x-grok-client-version": GROK_CLI_VERSION,
            "User-Agent": format!("grok-cli/{GROK_CLI_VERSION}"),
        }),
    }
}

/// A number as JavaScript writes it: whole ones without a fraction.
fn number(value: f64) -> Value {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the number is whole and small enough"
    )]
    if value.fract() == 0.0 && value.abs() < 9e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// A date and time with a zone, of a day that exists: `Date.parse` alone would
/// move an impossible day into the next month.
fn boundary(text: &str) -> Option<i64> {
    static FORM: LazyLock<Option<regex::Regex>> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"^(?:[0-9]{4}|[+-][0-9]{6})-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])",
            r"T(?:(?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9](?:\.[0-9]+)?)?",
            r"|24:00(?::00(?:\.0+)?)?)(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9])$",
        ))
        .ok()
    });
    let found = FORM.as_ref()?.captures(text)?;
    let date = &text[..text.find('T')?];
    let midnight = millis(&format!("{date}T00:00:00.000Z"))?;
    let day = DateTimeUtc::from_millis(midnight)?.parts();
    let month_of: i64 = found[1].parse().ok()?;
    let day_of: i64 = found[2].parse().ok()?;
    if day.month != month_of || day.day != day_of {
        return None;
    }
    millis(text)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "milliseconds of a Date are whole doubles"
)]
fn grok_limits(usage: GrokUsage, checked_at: &str) -> Value {
    let config = usage.config;
    let period = config
        .as_ref()
        .and_then(|config| config.current_period.as_ref());
    let named = period.and_then(|period| period.kind.as_deref());
    let named = named.map(|kind| kind.strip_prefix("USAGE_PERIOD_TYPE_").unwrap_or(kind));
    let (kind, label) = match named {
        Some("WEEKLY") => ("weekly", "Weekly"),
        Some("MONTHLY") => ("monthly", "Monthly"),
        _ => ("other", "Subscription"),
    };
    let start = period.and_then(|period| boundary(period.start.as_str()?));
    let end = period.and_then(|period| period.end.as_deref());
    let ends = end.and_then(boundary);
    let used = config
        .as_ref()
        .and_then(|config| config.credit_usage_percent);
    // Grok leaves out a zero of a period it gives whole.
    let whole = kind != "other" && start.zip(ends).is_some_and(|(start, end)| start < end);
    let Some(used) = used.or_else(|| whole.then_some(0.0)) else {
        return json!({ "checkedAt": checked_at, "windows": [] });
    };
    let mut window = json!({
        "id": "subscription",
        "kind": kind,
        "label": label,
        "usedPercent": number(used.clamp(0.0, 100.0)),
    });
    let reset = end.and_then(DateTimeUtc::parse);
    if let Some(reset) = reset {
        window["resetsAt"] = reset.format_iso().into();
    }
    if let Some((start, end)) = start.zip(ends) {
        // `Math.round`: halves go up.
        let minutes = ((end - start) as f64 / 60_000.0 + 0.5).floor();
        if minutes > 0.0 {
            window["windowDurationMins"] = number(minutes);
        }
    }
    json!({ "checkedAt": checked_at, "windows": [window] })
}

/// The UUID, of version 5, of redeeming `credit` for `account`.
fn redeem_id(account: &str, credit: &str) -> String {
    let mut input = REDEEM_NAMESPACE.to_vec();
    input.extend_from_slice(format!("{account}:{credit}").as_bytes());
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &input);
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest.as_ref()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The path of the hub itself: people paste the address of its web page.
fn root_of(path: &str) -> String {
    let path = path.strip_suffix('/').unwrap_or(path);
    let kept = path.len().checked_sub(PAGE.len()).filter(|at| {
        path.get(*at..)
            .is_some_and(|end| end.eq_ignore_ascii_case(PAGE))
    });
    format!("{}/", kept.map_or(path, |at| &path[..at]))
}

pub(crate) struct Accounts {
    pub accounts: Vec<Value>,
    pub unread_providers: Vec<String>,
}

pub(crate) struct Hub<'a> {
    pub http: &'a Http,
    pub clock: &'a dyn Clock,
    /// As the settings have it.
    pub url: &'a str,
    pub key: &'a str,
}

impl Hub<'_> {
    fn address(&self, path: &str) -> Option<Url> {
        let mut base = Url::parse(self.url).ok()?;
        if base.cannot_be_a_base() {
            return None;
        }
        let root = root_of(base.path());
        base.set_path(&root);
        base.join(&format!("v0/management/{path}")).ok()
    }

    /// One call of the hub's management API.
    async fn management(&self, path: &str, body: Option<Value>) -> Result<Value, Failed> {
        let url = self
            .address(path)
            .ok_or_else(|| told("The hub URL is not valid."))?;
        let ask = Ask {
            url: &url,
            key: self.key,
            body: body.map(|body| talia_json::stringify(&body)),
            accept: "*/*",
            limit: MANAGEMENT_TIMEOUT,
            most_bytes: MOST_BYTES,
        };
        const FAILED: &str = "The hub management request failed.";
        let answer = self.http.send(self.clock, ask).await;
        let answer = answer.map_err(|failure| {
            told(match failure {
                Failure::Timeout => "The hub did not answer within 15 seconds.".to_owned(),
                Failure::Status(status) => format!("The hub answered with HTTP {status}."),
                Failure::Code(
                    code @ ("UNABLE_TO_VERIFY_LEAF_SIGNATURE" | "DEPTH_ZERO_SELF_SIGNED_CERT"),
                ) => format!(
                    "The hub's TLS certificate is not trusted ({code}). If it comes from a \
                     private CA, add that CA to NODE_EXTRA_CA_CERTS."
                ),
                Failure::Code(code) => format!("The hub request failed ({code})."),
                Failure::Other => FAILED.to_owned(),
            })
        })?;
        serde_json::from_slice(&answer).map_err(|_| told(FAILED))
    }

    async fn auth_files(&self) -> Result<Vec<AuthFile>, Failed> {
        let answer = self.management("auth-files", None).await?;
        Ok(decode::<AuthFiles>(answer)?.files)
    }

    /// The models the hub routes to an account. Older hubs cannot say.
    async fn models(&self, account: &AuthFile) -> Option<Vec<String>> {
        let name = js::encode_uri_component(&account.id).ok()?;
        let path = format!("auth-files/models?name={name}");
        let answer = self.management(&path, None).await.ok()?;
        let models = decode::<Models>(answer).ok()?.models.into_iter();
        let names = models.map(|model| js::trim(&model.id).to_owned());
        Some(names.filter(|name| !name.is_empty()).collect())
    }

    /// Has the hub send a request with the account's token.
    async fn pass(
        &self,
        account: &AuthFile,
        url: &str,
        data: Option<Value>,
    ) -> Result<String, Failed> {
        let mut body = json!({
            "auth_index": account.auth_index,
            "method": if data.is_some() { "POST" } else { "GET" },
            "url": url,
            "header": headers(account),
        });
        if let Some(data) = data {
            body["data"] = talia_json::stringify(&data).into();
        }
        let answer = decode::<Passed>(self.management("api-call", Some(body)).await?)?;
        if !(200.0..300.0).contains(&answer.status_code) {
            let status = talia_json::stringify(&json!(answer.status_code));
            return Err(told(format!(
                "The provider refused the hub request (HTTP {status})."
            )));
        }
        Ok(answer.body)
    }

    /// The banked resets that can still be redeemed, the soonest to run out
    /// first.
    async fn credits(&self, account: &AuthFile) -> Result<Vec<(i64, Credit)>, Failed> {
        let url = format!("{CODEX_BASE}/rate-limit-reset-credits");
        let answer = parse::<Credits>(&self.pass(account, &url, None).await?)?;
        let now = self.clock.now_millis();
        let mut left: Vec<(i64, Credit)> = answer
            .credits
            .into_iter()
            .filter(|credit| {
                credit.reset_type == "codex_rate_limits" && credit.status == "available"
            })
            .filter_map(|credit| Some((millis(&credit.expires_at)?, credit)))
            .filter(|(expires, _)| *expires > now)
            .collect();
        left.sort_by_key(|(expires, _)| *expires);
        Ok(left)
    }

    async fn codex(&self, account: &AuthFile, checked_at: &str) -> Result<Value, Failed> {
        let url = format!("{CODEX_BASE}/usage");
        let usage = async {
            let usage = parse::<CodexUsage>(&self.pass(account, &url, None).await?)?;
            Ok::<_, Failed>((usage, self.clock.now_millis()))
        };
        let credits = timeout(self.clock, OPTIONAL_TIMEOUT, self.credits(account));
        let (usage, credits) = tokio::join!(usage, credits);
        let (usage, received) = usage?;
        let credits = credits.and_then(Result::ok);

        #[expect(
            clippy::cast_precision_loss,
            reason = "milliseconds of a Date are whole doubles"
        )]
        let received = received as f64;
        let window = |window: &Option<CodexWindow>| {
            let Some(window) = window else {
                return Value::Null;
            };
            let after = window.reset_after_seconds.as_f64();
            let after = after.filter(|after| after.fract() == 0.0 && *after > 0.0);
            let resets_at = window
                .reset_at
                .or_else(|| after.map(|after| received / 1000.0 + after));
            let mut shown = json!({ "usedPercent": window.used_percent, "resetsAt": resets_at });
            if let Some(seconds) = window.limit_window_seconds {
                shown["windowDurationMins"] = json!(seconds / 60.0);
            }
            shown
        };
        let token = account.id_token.as_ref();
        let plan = usage
            .plan_type
            .as_deref()
            .or_else(|| token.and_then(|token| token.plan_type.as_deref()))
            .or_else(|| token.and_then(|token| token.chatgpt_plan_type.as_deref()));
        let limit = usage.rate_limit.as_ref();
        let snapshot = json!({
            "planType": plan,
            "primary": limit.map(|limit| window(&limit.primary_window)),
            "secondary": limit.map(|limit| window(&limit.secondary_window)),
        });
        let mut limits =
            talia_codex::limits::of_answer(&json!({ "rateLimits": snapshot }), checked_at);
        if let Some(left) = credits {
            let mut shown = json!({ "availableCount": left.len() });
            if let Some((expires, next)) = left.first() {
                shown["nextCreditId"] = next.id.clone().into();
                shown["nextExpiresAt"] = json!(iso(*expires));
            }
            limits["resetCredits"] = shown;
        }
        let mut reading = identity(account);
        if let Some(plan) = plan.and_then(talia_codex::plan_label) {
            reading.insert("plan".to_owned(), plan.into());
        }
        reading.insert("usageLimits".to_owned(), limits);
        Ok(Value::Object(reading))
    }

    async fn claude(&self, account: &AuthFile, checked_at: &str) -> Result<Value, Failed> {
        let usage = parse::<ClaudeUsage>(&self.pass(account, CLAUDE_USAGE, None).await?)?;
        let scoped: Vec<Value> = usage
            .limits
            .into_iter()
            .flatten()
            .filter_map(|limit| {
                let model = limit.scope?.model?;
                let percent = limit.percent?;
                (limit.kind == "weekly_scoped").then(|| {
                    json!({
                        "display_name": model.display_name,
                        "utilization": percent,
                        "resets_at": limit.resets_at,
                    })
                })
            })
            .collect();
        let window = |window: Option<ClaudeWindow>| {
            window.map(|window| {
                json!({ "utilization": window.utilization, "resets_at": window.resets_at })
            })
        };
        let extra = usage.extra_usage.map(|extra| {
            json!({
                "is_enabled": extra.is_enabled,
                "monthly_limit": extra.monthly_limit,
                "used_credits": extra.used_credits,
                "utilization": extra.utilization,
            })
        });
        let response = json!({
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": window(usage.five_hour),
                "seven_day": window(usage.seven_day),
                "model_scoped": scoped,
                "spend": usage.spend,
                "extra_usage": extra,
            },
        });
        let (limits, _) = talia_providers::usage::response_limits(&response, checked_at);
        let mut reading = identity(account);
        reading.insert("plan".to_owned(), "Claude Subscription".into());
        reading.insert("usageLimits".to_owned(), json!(limits));
        Ok(Value::Object(reading))
    }

    async fn grok(&self, account: &AuthFile, checked_at: &str) -> Result<Value, Failed> {
        let usage = parse::<GrokUsage>(&self.pass(account, GROK_USAGE, None).await?)?;
        let mut reading = identity(account);
        reading.insert("usageLimits".to_owned(), grok_limits(usage, checked_at));
        Ok(Value::Object(reading))
    }

    async fn read_account(&self, account: &AuthFile, driver: &str) -> Value {
        let checked_at = now(self.clock);
        let reading = match account.provider.as_str() {
            "codex" => self.codex(account, &checked_at).await,
            "claude" => self.claude(account, &checked_at).await,
            _ => self.grok(account, &checked_at).await,
        };
        let reading = reading.unwrap_or_else(|failed| {
            let message = failed.or("The hub could not read this account's usage.");
            let mut reading = identity(account);
            let limits =
                talia_codex::limits::unavailable(&checked_at, "probeFailed", Some(&message));
            reading.insert("usageLimits".to_owned(), limits);
            Value::Object(reading)
        });
        let mut shown = json!({ "id": account.id, "driver": driver });
        if let (Some(shown), Value::Object(reading)) = (shown.as_object_mut(), reading) {
            shown.extend(reading);
        }
        shown
    }

    /// Every account the hub shares that can be read, with what is left.
    pub(crate) async fn read(&self) -> Result<Accounts, String> {
        let files = self.auth_files().await;
        let files = files.map_err(|failed| failed.or("The hub could not list accounts."))?;
        let files: Vec<AuthFile> = files
            .into_iter()
            .filter(|account| account.disabled != Some(true))
            .collect();
        let unread: BTreeSet<&str> = files
            .iter()
            .filter(|account| driver(&account.provider).is_none())
            .map(|account| js::trim(&account.provider))
            .filter(|provider| !provider.is_empty())
            .collect();
        let mut unread_providers: Vec<String> = unread.into_iter().map(str::to_owned).collect();
        unread_providers.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let readable = || {
            files
                .iter()
                .filter_map(|account| Some((account, driver(&account.provider)?)))
        };
        let readings = stream::iter(
            readable()
                .map(|(account, driver)| self.read_account(account, driver))
                .collect::<Vec<_>>(),
        )
        .buffered(16)
        .collect::<Vec<_>>();
        // The model lists can be done without, so they have a deadline of
        // their own and do not hold up what is left.
        let models = join_all(
            readable()
                .map(|(account, _)| timeout(self.clock, OPTIONAL_TIMEOUT, self.models(account))),
        );
        let (mut accounts, models) = tokio::join!(readings, models);
        for (account, models) in accounts.iter_mut().zip(models) {
            if let Some(Some(models)) = models {
                account["models"] = json!(models);
            }
        }
        Ok(Accounts {
            accounts,
            unread_providers,
        })
    }

    async fn redeem(&self, account: &str, credit: &str) -> Result<Value, Failed> {
        let files = self.auth_files().await?;
        let account = files
            .iter()
            .find(|file| file.id == account)
            .filter(|file| file.disabled != Some(true) && file.provider == "codex")
            .ok_or_else(|| told("The Codex hub account is missing or disabled."))?;
        let token = account.id_token.as_ref();
        let workspace = token.and_then(|token| token.chatgpt_account_id.as_deref());
        let data = json!({
            "redeem_request_id": redeem_id(workspace.unwrap_or(&account.id), credit),
            "credit_id": credit,
        });
        let url = format!("{CODEX_BASE}/rate-limit-reset-credits/consume");
        let body = self.pass(account, &url, Some(data)).await?;
        let outcome = match parse::<Consumed>(&body)?.code.as_str() {
            "reset" => "reset",
            "nothing_to_reset" => "nothingToReset",
            "no_credit" => "noCredit",
            "already_redeemed" => "alreadyRedeemed",
            _ => return Err(Failed::Unreadable),
        };
        let mut result = json!({ "outcome": outcome });
        if outcome == "reset" || outcome == "alreadyRedeemed" {
            let body = json!({ "auth_index": account.auth_index });
            if self.management("reset-quota", Some(body)).await.is_err() {
                result["warning"] = "Credit redeemed, but the hub cooldown could not be cleared. \
                                     Routing may resume after its cooldown expires."
                    .into();
            }
        }
        Ok(result)
    }

    /// Redeems a banked reset of a Codex account.
    pub(crate) async fn consume(&self, account: &str, credit: &str) -> Result<Value, String> {
        let done = self.redeem(account, credit).await;
        done.map_err(|failed| failed.or("The hub returned an unexpected reset-credit response."))
    }
}
