//! When what was read of a pull request is read again: what the server says by itself
//! (`pullRequests.subscribeRefreshes`, upstream's `state/pullRequestRefreshes.ts` and the scopes in
//! `state/pullRequests.ts`), and its checks alone (`pullRequestChecks.ts`).

use serde::Deserialize;
use serde_json::{Value, json};

use crate::commits::pulls::{Check, Detail};
use crate::lenient;
use crate::thread_pulls::url;
use crate::time::Millis;
use crate::{Call, Follow};

pub const CHECKS: &str = "pullRequests.checks";
const REFRESHES: &str = "pullRequests.subscribeRefreshes";
const LINK_REFRESHES: &str = "pullRequests.subscribeLinkedThreadRefreshes";

/// The server's word on what may have changed, as long as it is followed.
#[must_use]
pub fn follow() -> Follow {
    Follow::always(REFRESHES, json!({"scoped": true}))
}

/// A number that grows whenever a thread is linked to a pull request or an issue, or no longer is.
/// For a server with the capability `linkedThreadRefreshes`.
#[must_use]
pub fn follow_links() -> Follow {
    Follow::always(LINK_REFRESHES, json!({}))
}

/// The checks of the pull request of this [`crate::commits::pulls::reference`].
#[must_use]
pub fn checks(of: Value) -> Call {
    Call::read(CHECKS, of)
}

/// The server's word as it is heard (`appendPullRequestRefreshLog`).
#[derive(Debug, Default)]
pub struct Heard {
    last: Option<Value>,
}

impl Heard {
    /// What a signal says is to be read again. One that was heard already, which a new connection
    /// repeats, says nothing; one after others that were missed says everything.
    pub fn hear(&mut self, signal: Value) -> Option<Told> {
        let signal = match signal {
            Value::Number(revision) => json!({"revision": revision}),
            signal => signal,
        };
        let revision = signal["revision"].as_u64()?;
        let missed = match &self.last {
            None if revision == 0 => return None,
            None => revision > 1,
            Some(last) if *last == signal => return None,
            Some(last) => {
                let before = last["revision"].as_u64().unwrap_or_default();
                last["streamId"] != signal["streamId"] || revision != before + 1
            }
        };
        let scope = if missed {
            Value::Null
        } else {
            signal["scope"].clone()
        };
        let turn = !missed && signal["reason"] == "turn";
        self.last = Some(signal);
        Some(Told { scope, turn })
    }
}

/// What is to be read again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    /// Null for everything.
    scope: Value,
    /// A turn ended without a push: the server's lists are what they were.
    turn: bool,
}

fn lower(value: &Value) -> Option<String> {
    value.as_str().map(str::to_lowercase)
}

/// `samePullRequestRepository`.
fn same_repository(one: &Value, other: &Value) -> bool {
    let path = |of: &Value| lower(&of["repository"]).unwrap_or_default();
    let hosts = lower(&one["host"]).zip(lower(&other["host"]));
    if path(one) == path(other) && hosts.as_ref().is_none_or(|(one, other)| one == other) {
        return true;
    }
    hosts.is_some_and(|(host, others)| {
        let key = |host: &str, of: &Value| {
            let key = format!("{host}/{}", path(of));
            url::forge_key(&key).unwrap_or(key)
        };
        key(&host, one) == key(&others, other)
    })
}

impl Told {
    fn names(&self, target: &Value) -> bool {
        let named = self.scope["repositories"].as_array().into_iter().flatten();
        named.into_iter().any(|one| same_repository(one, target))
    }

    /// Whether the project is among those named; nothing where none is.
    fn has_project(&self, target: &Value) -> Option<bool> {
        let project = &target["projectId"];
        if let Some(all) = self.scope["projectIds"].as_array() {
            return Some(all.contains(project));
        }
        let one = &self.scope["projectId"];
        (!one.is_null()).then(|| one == project)
    }

    /// Whether it is about the pull request with this [`crate::commits::pulls::reference`], which
    /// its own project's checkout answers for (`pullRequestRefreshMatchesRef`).
    #[must_use]
    pub fn covers(&self, target: &Value) -> bool {
        let one = &self.scope["reference"];
        if !one.is_null() {
            return one["number"] == target["number"]
                && (same_repository(one, target) || self.names(target));
        }
        self.scope.is_null() || self.names(target) || self.has_project(target).unwrap_or(true)
    }

    /// Whether the list that was asked for with `input` may be another one now
    /// (`pullRequestRefreshMatchesList`).
    #[must_use]
    pub fn covers_list(&self, input: &Value) -> bool {
        let scope = &self.scope;
        if self.turn || scope.is_null() {
            return !self.turn;
        }
        if let Some(host) = lower(&input["host"]) {
            let named = scope["repositories"].as_array();
            let elsewhere = match named.filter(|named| !named.is_empty()) {
                Some(named) => !named
                    .iter()
                    .any(|one| lower(&one["host"]).as_ref() == Some(&host)),
                None => lower(&scope["reference"]["host"]).is_some_and(|its| its != host),
            };
            if elsewhere {
                return false;
            }
        }
        let lists = |project: &dyn Fn(&Value) -> bool| {
            let one = &input["projectId"];
            let all = input["projectIds"].as_array();
            (one.is_null() || project(one)) && all.is_none_or(|all| all.iter().any(project))
        };
        if let Some(named) = scope["projectIds"].as_array() {
            return lists(&|project| named.contains(project));
        }
        // Another checkout may be of the same repository.
        if !scope["reference"].is_null() || scope["projectId"].is_null() {
            return true;
        }
        lists(&|project| *project == scope["projectId"])
    }

    /// The same of the stack it is in, which another of its layers changes too
    /// (`pullRequestRefreshMatchesStack`).
    #[must_use]
    pub fn covers_stack(&self, target: &Value) -> bool {
        let one = &self.scope["reference"];
        if one.is_null() {
            return self.covers(target);
        }
        if same_repository(one, target) || self.names(target) {
            return true;
        }
        match self.scope["projectIds"].as_array() {
            Some(all) => all.contains(&target["projectId"]),
            None => one["projectId"] == target["projectId"],
        }
    }
}

/// What [`CHECKS`] answers.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Checks {
    observed_at: Option<Millis>,
    state: String,
    #[serde(deserialize_with = "lenient::rows")]
    checks: Vec<Check>,
    workflow_approvals_required: Option<u64>,
}

impl Checks {
    /// When the server saw them, if it says so.
    #[must_use]
    pub fn seen(&self) -> Option<Millis> {
        self.observed_at
    }

    /// Puts these into what was read of the pull request, where they are the newer
    /// (`resolvePullRequestDetailChecks`). `later`: they came after it, for a server that says of
    /// neither when it was seen.
    pub fn put(&self, detail: &mut Detail, later: bool) {
        let seen = self.observed_at.zip(detail.observed_at);
        if !seen.map_or(later, |(these, its)| these >= its) {
            return;
        }
        let waits = |check: &Check| check.status == "action-required";
        let required = detail.workflow_approvals_required;
        // An older server leaves the number out.
        detail.workflow_approvals_required = self.workflow_approvals_required.or(match required {
            Some(_) if !self.checks.iter().any(waits) => Some(0),
            required => required,
        });
        // A merged one stays merged.
        if detail.state != "merged" {
            detail.state.clone_from(&self.state);
        }
        detail.checks.clone_from(&self.checks);
    }
}

/// How often checks are looked at: more often while some run, or none is there yet
/// (`pullRequestChecksRefreshIntervalMs`).
#[must_use]
pub fn checks_every(checks: &[Check]) -> Millis {
    let runs = |check: &Check| matches!(check.status.as_str(), "pending" | "action-required");
    if checks.is_empty() || checks.iter().any(runs) {
        45_000
    } else {
        60_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expected() -> Value {
        let text = include_str!("../tests/upstream/expected/pull_refresh.json");
        serde_json::from_str(text).expect("json")
    }

    fn rows(value: &Value) -> &[Value] {
        value.as_array().expect("rows")
    }

    #[test]
    fn signals_say_what_upstream_takes_from_them() {
        for case in rows(&expected()["logs"]) {
            let mut heard = Heard::default();
            for step in rows(case) {
                let told = heard.hear(step["signal"].clone()).map(|told| told.scope);
                let theirs = (step["news"] == true).then(|| step["scope"].clone());
                assert_eq!(told, theirs, "{step} of {case}");
            }
        }
    }

    #[test]
    fn scopes_cover_what_they_cover_upstream() {
        let expected = expected();
        let cases = rows(&expected["scopes"]);
        assert!(cases.len() > 50);
        for case in cases {
            let told = Told {
                scope: case["scope"].clone(),
                turn: false,
            };
            let target = &case["target"];
            assert_eq!(told.covers(target), case["one"] == true, "{case}");
            assert_eq!(told.covers_stack(target), case["stack"] == true, "{case}");
        }
    }

    #[test]
    fn a_list_is_covered_as_upstream_does() {
        let expected = expected();
        let cases = rows(&expected["lists"]);
        assert!(cases.len() > 100);
        for case in cases {
            let told = Told {
                scope: case["scope"].clone(),
                turn: case["reason"] == "turn",
            };
            assert_eq!(
                told.covers_list(&case["input"]),
                case["again"] == true,
                "{case}"
            );
        }
    }

    #[test]
    fn checks_are_put_into_a_detail_as_upstream_does() {
        for case in rows(&expected()["checks"]) {
            let read = |value: &Value| serde_json::from_value::<Detail>(value.clone());
            let mut detail = read(&case["detail"]).expect("a detail");
            let checks: Checks = serde_json::from_value(case["checks"].clone()).expect("checks");
            checks.put(&mut detail, case["later"] == true);
            assert_eq!(detail, read(&case["shown"]).expect("a detail"), "{case}");
            assert_eq!(checks_every(&detail.checks), case["every"], "{case}");
        }
    }
}
