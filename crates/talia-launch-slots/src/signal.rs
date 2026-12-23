//! What a stored error says about the account (`retryAt`).

use std::sync::LazyLock;

use regex::Regex;
use talia_contracts::{
    OrchestrationV2ProviderFailureClass as Class, OrchestrationV2TurnItemStatus as Status,
};
use talia_kernel::{LimitReport, LoginCurrent, StoredLimit};
use talia_model::ProviderInstanceId;

use crate::pressure::BACKOFF_MS;
use crate::usage::{date, or_zero};

const PRESSURE_CODES: [&str; 5] = [
    "serverOverloaded",
    "429",
    "api_error_529",
    "overloaded",
    "rate_limit",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub at: f64,
    /// No start before this.
    pub until: f64,
    /// When the limit resets, 0 when that is not said.
    pub reset: f64,
}

/// One model is at its limit.
#[derive(Clone, Debug, PartialEq)]
pub struct Cooldown {
    pub model: String,
    /// The allowance, when it is for more than this model.
    pub window: Option<String>,
    pub reset: Option<f64>,
    /// The account is at a limit too, and until when, if that is known.
    pub is_account_limited: bool,
    pub account_reset: Option<f64>,
}

pub struct Signal<'a> {
    pub instance: &'a ProviderInstanceId,
    pub model: Option<&'a str>,
    /// `None`: it says nothing about the account.
    pub timing: Option<Timing>,
    /// From before the start of the server.
    pub is_restored: bool,
    pub has_reset: bool,
    /// The agent is trying again.
    pub is_running: bool,
    pub is_usage_limit: bool,
    pub cooldown: Option<Cooldown>,
    /// `isUsageLoginCurrent`
    pub session: Option<LoginCurrent<'a>>,
}

impl<'a> Signal<'a> {
    pub fn restored(limit: &'a StoredLimit) -> Self {
        let at = limit.at.epoch_millis() as f64;
        let reset_at = limit.reset_at.as_deref().filter(|text| !text.is_empty());
        Self {
            instance: &limit.instance,
            model: Some(&limit.model),
            timing: Some(Timing {
                at,
                until: at,
                reset: reset_at.map_or(0.0, |text| date(Some(text))),
            }),
            is_restored: true,
            has_reset: reset_at.is_some(),
            is_running: false,
            is_usage_limit: false,
            cooldown: None,
            session: None,
        }
    }

    pub fn reported(report: &'a LimitReport<'a>) -> Self {
        let cooldown = report.cooldown.as_ref().map(|cooldown| {
            let reported = &cooldown.reported;
            let account = reported.account_reset_at.as_ref();
            let reset_at = reported.reset_at.as_deref();
            Cooldown {
                model: cooldown.model.clone(),
                window: reported.window_id.clone(),
                reset: reset_at
                    .filter(|text| !text.is_empty())
                    .map(|text| date(Some(text))),
                is_account_limited: account.is_some_and(Option::is_none),
                account_reset: account
                    .and_then(Option::as_deref)
                    .map(|text| or_zero(date(Some(text)))),
            }
        });
        Self {
            instance: report.instance,
            model: report.model,
            timing: timing(report),
            is_restored: false,
            has_reset: false,
            is_running: report.item.status == Status::Running,
            is_usage_limit: report.item.failure.class == Class::UsageLimit,
            cooldown,
            session: report.login_current,
        }
    }
}

fn timing(report: &LimitReport<'_>) -> Option<Timing> {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        let words =
            r"(?i-u)\b(?:HTTP(?: status)?[: ]+429|429 Too Many Requests|rate limit exceeded)\b";
        Regex::new(words).expect("the pattern is fixed")
    });
    let item = report.item;
    // The failure that ends a retry can name another native turn; the provider
    // thread and the start of the retry stay.
    let key = match (&item.provider_thread_id, &item.started_at) {
        (Some(thread), Some(started)) => format!("{thread}\0{}", started.epoch_millis()),
        _ => item.id.to_string(),
    };
    let retry = item.retry.as_ref().and_then(Option::as_ref);
    let is_failed = item.status == Status::Failed;
    if !is_failed {
        report.retries.lock().remove(&key);
        if item.status != Status::Running || retry.is_none() {
            return None;
        }
    }
    let failure = &item.failure;
    let code = failure.code.as_ref().map(|code| code.as_str());
    if !report.rate_limited
        && failure.class != Class::UsageLimit
        && !code.is_some_and(|code| PRESSURE_CODES.contains(&code))
        && !WORDS.is_match(failure.message.as_str())
    {
        return None;
    }
    let at = item.updated_at.epoch_millis() as f64;
    let reset_at = failure.reset_at.as_ref().and_then(Option::as_deref);
    let reset = reset_at.map_or(0.0, |text| date(Some(text)));
    let after = |until| Some(Timing { at, until, reset });
    // A failure can keep a retry that was for another error. Only if this run
    // has already waited for the same one it says nothing new.
    if let Some(retry) = retry
        && let Some(delay) = &retry.retry_delay_ms
    {
        let attempt = retry.attempt;
        if item.status == Status::Running {
            report.retries.lock().insert(key, attempt);
            return after(at + *delay as f64);
        }
        if report.retries.lock().get(&key) == Some(&attempt) {
            return after(at);
        }
    }
    after(if reset > at { at } else { at + BACKOFF_MS })
}
