//! What is known of an account's limits, and what of it holds a start back
//! (`shared/usageLimits.ts`, `usageReports` of `provider-core`).

use talia_contracts::{
    ServerProviderAuth, ServerProviderAuthStatus, ServerProvidersItemUsageLimits as Limits,
    ServerProvidersItemUsageLimitsUnavailableReason as Reason,
    ServerProvidersItemUsageLimitsWindowsItem as ContractWindow, TrimmedNonEmptyString,
};
use talia_kernel::{Credentials, InstanceUsage};
use talia_model::ProviderInstanceId;
use talia_prims::Zone;
use talia_prims::datetime::date_parse_in;

pub const OPENCODE: &str = "opencode";
const CLAUDE: &str = "claudeAgent";
const CODEX: &str = "codex";

/// `Date.parse`. Times are JavaScript numbers here: one that does not read is
/// NaN, and no comparison with it holds.
pub fn date(text: Option<&str>) -> f64 {
    let millis = text.and_then(|text| date_parse_in(text, &Zone::utc()));
    millis.map_or(f64::NAN, |millis| millis as f64)
}

/// `value || 0`
pub fn or_zero(value: f64) -> f64 {
    if value.is_nan() { 0.0 } else { value }
}

/// Whether JavaScript takes it as true.
pub fn is_set(time: f64) -> bool {
    or_zero(time) != 0.0
}

fn text(value: &Option<Option<TrimmedNonEmptyString>>) -> Option<String> {
    let value = value.as_ref().and_then(Option::as_ref);
    value.map(|value| value.as_str().to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Auth {
    pub status: ServerProviderAuthStatus,
    pub kind: Option<String>,
    pub email: Option<String>,
    pub profile: Option<String>,
    pub workspace: Option<String>,
    pub endpoint: Option<String>,
}

impl Auth {
    fn of(auth: &ServerProviderAuth) -> Self {
        Self {
            status: auth.status,
            kind: text(&auth.r#type),
            email: text(&auth.email),
            profile: text(&auth.profile_id),
            workspace: text(&auth.workspace_id),
            endpoint: text(&auth.endpoint),
        }
    }

    pub fn is_authenticated(&self) -> bool {
        self.status == ServerProviderAuthStatus::Authenticated
    }

    /// `{ ...previous, ...this }`
    pub fn over(self, previous: Option<Self>) -> Self {
        let Some(previous) = previous else {
            return self;
        };
        Self {
            status: self.status,
            kind: self.kind.or(previous.kind),
            email: self.email.or(previous.email),
            profile: self.profile.or(previous.profile),
            workspace: self.workspace.or(previous.workspace),
            endpoint: self.endpoint.or(previous.endpoint),
        }
    }

    /// `loginChanged`: whether `next` is another account than this.
    pub fn is_replaced_by(&self, next: &Self) -> bool {
        let differ = |before: &Option<String>, after: &Option<String>| {
            before.is_some() && after.is_some() && before != after
        };
        next.is_authenticated()
            && (differ(&self.kind, &next.kind)
                || self.endpoint != next.endpoint
                || differ(&self.email, &next.email)
                || differ(&self.profile, &next.profile)
                || differ(&self.workspace, &next.workspace))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: String,
    pub used_percent: f64,
    pub resets_at: Option<String>,
    pub models: Option<Vec<String>>,
    pub providers: Option<Vec<String>>,
}

impl Window {
    fn of(window: &ContractWindow) -> Self {
        let list = |list: &Option<Option<Vec<TrimmedNonEmptyString>>>| {
            let list = list.as_ref().and_then(Option::as_ref)?;
            Some(list.iter().map(|id| id.as_str().to_owned()).collect())
        };
        Self {
            id: window.id.as_str().to_owned(),
            used_percent: window.used_percent.get(),
            resets_at: window.resets_at.clone().flatten(),
            models: list(&window.model_ids),
            providers: list(&window.provider_ids),
        }
    }

    pub fn reset(&self) -> f64 {
        date(self.resets_at.as_deref())
    }
}

#[derive(Clone, Debug)]
pub struct Usage {
    pub checked_at: String,
    pub windows: Vec<Window>,
    pub credential: Option<String>,
    pub unavailable: Option<Reason>,
}

impl Usage {
    fn of(limits: &Limits) -> Self {
        let unavailable = limits.unavailable.as_ref().and_then(Option::as_ref);
        Self {
            checked_at: limits.checked_at.clone(),
            windows: limits.windows.iter().map(Window::of).collect(),
            credential: text(&limits.credential_fingerprint),
            unavailable: unavailable.map(|unavailable| unavailable.reason),
        }
    }
}

/// `UsageReport`: an instance with one reading of its limits.
#[derive(Clone, Debug)]
pub struct Report {
    pub instance: ProviderInstanceId,
    pub driver: String,
    pub auth: Auth,
    /// Of the whole snapshot.
    pub checked_at: String,
    /// When the account's limits were last read in whole.
    pub probed_at: Option<String>,
    pub usage: Option<Usage>,
    /// The workspace's own reading beside a whole `usage` of another key, by
    /// which all but that key's pool are judged (`workspaceUsage`).
    pub workspace: Option<Usage>,
    /// Only what a turn named.
    pub partial: bool,
}

impl Report {
    /// `checkedAt`
    pub fn time(&self) -> f64 {
        let probe = if self.partial {
            0.0
        } else {
            or_zero(date(self.probed_at.as_deref()))
        };
        if self.driver == CODEX && self.auth.workspace.is_some() && self.usage.is_some() {
            return probe;
        }
        date(Some(&self.checked_at)).max(probe)
    }
}

/// One configured instance, as this crate needs it.
#[derive(Clone, Debug)]
pub struct Instance {
    pub id: ProviderInstanceId,
    pub driver: String,
    pub credentials: Option<Credentials>,
    /// The snapshot as it is shown.
    pub shown: Report,
    /// `usageReports`
    pub reports: Vec<Report>,
    pub awaiting_first_check: bool,
    /// Every name a model can be asked for with.
    pub models: Vec<String>,
}

impl Instance {
    pub fn of(usage: &InstanceUsage, credentials: Option<Credentials>) -> Self {
        let snapshot = &usage.snapshot;
        let mut whole = usage.readings.iter().filter(|reading| !reading.partial);
        let limits = snapshot.usage_limits.as_ref().and_then(Option::as_ref);
        let shown = Report {
            instance: snapshot.instance_id.clone(),
            driver: snapshot.driver.as_str().to_owned(),
            auth: Auth::of(&snapshot.auth),
            checked_at: snapshot.checked_at.clone(),
            probed_at: whole
                .next()
                .map(|reading| reading.limits.checked_at.clone()),
            usage: limits.map(Usage::of),
            workspace: usage.workspace.as_ref().map(Usage::of),
            partial: false,
        };
        let reports = match limits {
            None => vec![shown.clone()],
            Some(_) => usage
                .readings
                .iter()
                .map(|reading| Report {
                    usage: Some(Usage::of(&reading.limits)),
                    workspace: shown.workspace.clone().filter(|_| !reading.partial),
                    partial: reading.partial,
                    ..shown.clone()
                })
                .collect(),
        };
        let models = snapshot.models.iter().flat_map(|model| {
            let aliases = model.aliases.as_ref().and_then(Option::as_ref);
            let aliases = aliases.into_iter().flatten();
            std::iter::once(&model.slug)
                .chain(aliases)
                .map(|name| name.as_str().to_owned())
        });
        Self {
            id: snapshot.instance_id.clone(),
            driver: shown.driver.clone(),
            credentials,
            models: models.collect(),
            awaiting_first_check: usage.awaiting_first_check,
            shown,
            reports,
        }
    }
}

const SCOPED: &str = "seven_day_";

fn scope_token(name: &str) -> String {
    let mut token = String::new();
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            token.push(ch);
        } else if !token.ends_with('_') {
            token.push('_');
        }
    }
    token
}

/// `windowLimitsModel`: a weekly allowance for one model holds back only that
/// model; one that is not known is not held back.
pub fn window_limits_model(window: &str, model: Option<&str>) -> bool {
    match window.strip_prefix(SCOPED) {
        None => true,
        Some(scope) => model.is_some_and(|model| scope_token(model).contains(scope)),
    }
}

/// `exhaustedUsageWindow` for the account as a whole (`model` null): the window
/// after which its first usable pool opens again.
pub fn exhausted_window(report: &Report, now: f64) -> Option<&Window> {
    let all = report.usage.as_ref()?.windows.as_slice();
    let has = |id: &str| all.iter().any(|window| window.id == id);
    let driver = report.driver.as_str();
    // `planUsageWindows`: credits are spent only after the plan's windows.
    let has_plan = driver == CODEX && (has("primary") || has("secondary"));
    let has_rolling = driver == CLAUDE && (has("five_hour") || has("seven_day"));
    let exhausted = all.iter().filter(|window| {
        let reset = window.reset();
        !(has_plan && window.id == "individual")
            && !(has_rolling && window.id == "monthly_spend")
            && window.used_percent >= 100.0
            && (reset.is_nan() || reset > now)
            && window.models.is_none()
            && window.providers.is_none()
    });
    let mut limits: Vec<&Window> = exhausted.collect();
    limits.sort_by(|a, b| or_zero(b.reset()).total_cmp(&or_zero(a.reset())));
    let mut limits = limits.into_iter();
    match driver {
        CLAUDE => limits.find(|window| !window.id.starts_with(SCOPED)),
        "cursor" => {
            let pools = ["apiPercentUsed", "autoPercentUsed"];
            if !pools.iter().all(|pool| has(pool)) {
                return limits.find(|window| window.id == "totalPercentUsed");
            }
            limits
                .filter(|window| pools.contains(&window.id.as_str()))
                .nth(1)
        }
        "antigravity" => {
            let pools = ["gemini-", "3p-"];
            let in_pool = |pool: &str| all.iter().any(|window| window.id.starts_with(pool));
            let required = if pools.iter().all(|pool| in_pool(pool)) {
                2
            } else {
                1
            };
            let mut seen = [false; 2];
            limits.find(|window| {
                let pool = pools.iter().position(|pool| window.id.starts_with(pool));
                let Some(pool) = pool else { return true };
                seen[pool] = true;
                seen.iter().filter(|seen| **seen).count() == required
            })
        }
        _ => limits.next(),
    }
}
