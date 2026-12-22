//! When not to ask GitHub: the quota GitHub reports (`GitHubQuota.ts`) and the
//! pause after it refused for a rate limit (`SourceControlRateLimit.ts`). Both
//! are kept for each credential.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use super::errors::GitHubError;

/// A request that is not waited for by a person keeps this much of the quota
/// free.
const RESERVE_RATIO: f64 = 0.1;
const FALLBACK_COOLDOWN: i64 = 30_000;
const MAX_FALLBACK_COOLDOWN: i64 = 15 * 60_000;

/// One reset window that runs low.
#[derive(Clone, Copy, Debug)]
struct Window {
    remaining: f64,
    reset_at: i64,
}

#[derive(Clone, Copy, Debug)]
struct Pause {
    attempt: u32,
    generation: u64,
    retry_at: i64,
}

type QuotaKey = (String, String, String);

#[derive(Default)]
pub(crate) struct Limits {
    quota: Mutex<HashMap<QuotaKey, Vec<Window>>>,
    pauses: Mutex<HashMap<(String, String), Pause>>,
}

/// Header values as JavaScript's `Number` reads them.
fn number(value: Option<&str>) -> Option<f64> {
    let value = value?.trim();
    value.parse::<f64>().ok().filter(|n| n.is_finite())
}

impl Limits {
    /// `GitHubQuota.admit`.
    pub(crate) fn admit(
        &self,
        host: &str,
        resource: &str,
        scope: &str,
        allow_reserve: bool,
        now: i64,
    ) -> Result<(), GitHubError> {
        let key = (host.to_owned(), resource.to_owned(), scope.to_owned());
        let quota = self.quota.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(windows) = quota.get(&key) else {
            return Ok(());
        };
        let retry_at = windows
            .iter()
            .filter(|window| !(allow_reserve && window.remaining > 0.0))
            .map(|window| window.reset_at)
            .fold(now, i64::max);
        if retry_at == now {
            return Ok(());
        }
        Err(GitHubError::Paused {
            host: host.to_owned(),
            resource: Some(resource.to_owned()),
            retry_at,
        })
    }

    /// `GitHubQuota.observe`: the resource a live window reports as used up.
    pub(crate) fn observe(
        &self,
        host: &str,
        scope: &str,
        header: &dyn Fn(&str) -> Option<String>,
        now: i64,
    ) -> Option<String> {
        let resource = header("x-ratelimit-resource")?.trim().to_owned();
        let limit = number(header("x-ratelimit-limit").as_deref())?;
        let remaining = number(header("x-ratelimit-remaining").as_deref())?;
        let reset = number(header("x-ratelimit-reset").as_deref())?;
        if resource.is_empty() || limit <= 0.0 || remaining < 0.0 {
            return None;
        }
        let reset_at = (reset * 1000.0) as i64;
        if reset_at <= now {
            return None;
        }
        let key = (host.to_owned(), resource.clone(), scope.to_owned());
        let low = remaining < limit * RESERVE_RATIO;
        let used_up = (remaining == 0.0).then_some(resource);
        let mut quota = self.quota.lock().unwrap_or_else(PoisonError::into_inner);
        if !low && !quota.contains_key(&key) {
            return used_up;
        }
        let previous = quota.get(&key).cloned().unwrap_or_default();
        let same = previous.iter().find(|window| window.reset_at == reset_at);
        // A higher balance can be a delayed response. Only a reset lifts a pause.
        if same.is_some_and(|same| !low || same.remaining == 0.0) {
            return used_up;
        }
        let mut windows: Vec<Window> = previous
            .into_iter()
            .filter(|window| window.reset_at > now && window.reset_at != reset_at)
            .collect();
        if low {
            windows.push(Window {
                remaining,
                reset_at,
            });
        }
        if windows.is_empty() {
            quota.remove(&key);
        } else {
            quota.insert(key, windows);
        }
        used_up
    }

    /// `SourceControlRateLimit.check`: the lease to settle the request with.
    pub(crate) fn check(
        &self,
        host: &str,
        scope: &str,
        allow_paused: bool,
        now: i64,
    ) -> Result<u64, GitHubError> {
        let pauses = self.pauses.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = pauses.get(&(host.to_owned(), scope.to_owned()));
        match entry {
            Some(pause) if pause.retry_at > now && !allow_paused => Err(GitHubError::Paused {
                host: host.to_owned(),
                resource: None,
                retry_at: pause.retry_at,
            }),
            Some(pause) => Ok(pause.generation),
            None => Ok(0),
        }
    }

    pub(crate) fn record_rate_limit(
        &self,
        host: &str,
        scope: &str,
        lease: u64,
        retry_at: Option<i64>,
        now: i64,
    ) {
        let key = (host.to_owned(), scope.to_owned());
        let mut pauses = self.pauses.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = pauses.get(&key).copied();
        if let Some(previous) = previous
            && previous.generation > lease
        {
            if previous.retry_at <= now && retry_at.is_none_or(|at| at <= now) {
                return;
            }
            let later = retry_at.map_or(previous.retry_at, |at| at.max(previous.retry_at));
            if later != previous.retry_at {
                pauses.insert(
                    key,
                    Pause {
                        retry_at: later,
                        ..previous
                    },
                );
            }
            return;
        }
        let attempt = previous.map_or(0, |p| p.attempt).saturating_add(1);
        let doubled = FALLBACK_COOLDOWN.saturating_mul(1 << (attempt - 1).min(20));
        let proposed = retry_at
            .filter(|at| *at > now)
            .unwrap_or_else(|| now + doubled.min(MAX_FALLBACK_COOLDOWN));
        let retry_at = previous
            .filter(|p| p.retry_at > now)
            .map_or(proposed, |p| p.retry_at.max(proposed));
        pauses.insert(
            key,
            Pause {
                attempt,
                generation: previous.map_or(0, |p| p.generation).max(lease) + 1,
                retry_at,
            },
        );
    }

    pub(crate) fn record_success(&self, host: &str, scope: &str, lease: u64, now: i64) {
        let key = (host.to_owned(), scope.to_owned());
        let mut pauses = self.pauses.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(previous) = pauses.get(&key).copied()
            && previous.generation == lease
            && previous.retry_at <= now
        {
            pauses.insert(
                key,
                Pause {
                    attempt: 0,
                    retry_at: 0,
                    ..previous
                },
            );
        }
    }
}

/// `SourceControlRateLimit.retryAtFromHeader`: seconds or an HTTP date.
pub(crate) fn retry_at_from_header(value: Option<&str>, now: i64) -> Option<i64> {
    let value = value?.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let at = now.checked_add(value.parse::<i64>().ok()?.checked_mul(1000)?)?;
        return (at > now && at <= 9_007_199_254_740_991).then_some(at);
    }
    let at = talia_prims::DateTimeUtc::parse(value)?.millis();
    (at > now).then_some(at)
}

/// `rateLimitTag`: whether a refusal is a rate limit, and which kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    Primary,
    Secondary,
}

/// One error of a GraphQL answer.
pub struct GraphQlProblem<'a> {
    pub kind: Option<&'a str>,
    pub message: Option<&'a str>,
}

fn names_limit(text: Option<&str>) -> bool {
    text.is_some_and(|t| {
        let t = t.to_lowercase();
        t.contains("rate limit") || t.contains("abuse detection mechanism")
    })
}

/// `/rate limit (already )?exceeded/i`.
fn says_exceeded(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("rate limit exceeded") || t.contains("rate limit already exceeded")
}

/// A 403 is a limit only when its quota, body or GraphQL errors name one: a
/// proxy in front of GitHub Enterprise can refuse with `Retry-After` alone.
pub fn rate_limit_kind(
    status: u16,
    header: &dyn Fn(&str) -> Option<String>,
    problems: Option<&[GraphQlProblem<'_>]>,
    body: Option<&str>,
) -> Option<LimitKind> {
    let used_up = header("x-ratelimit-remaining").as_deref() == Some("0");
    let limited = status == 429
        || problems.is_some_and(|problems| {
            used_up
                || problems
                    .iter()
                    .any(|p| p.kind == Some("RATE_LIMITED") || p.message.is_some_and(says_exceeded))
        })
        || (status == 403
            && (used_up
                || names_limit(body)
                || problems
                    .unwrap_or_default()
                    .iter()
                    .any(|p| names_limit(p.message))));
    if !limited {
        return None;
    }
    let secondary = |text: Option<&str>| {
        text.is_some_and(|t| {
            let t = t.to_lowercase();
            t.contains("secondary rate limit") || t.contains("abuse detection mechanism")
        })
    };
    let is_secondary = header("retry-after").is_some()
        || secondary(body)
        || problems
            .unwrap_or_default()
            .iter()
            .any(|p| secondary(p.message));
    Some(if is_secondary {
        LimitKind::Secondary
    } else {
        LimitKind::Primary
    })
}
