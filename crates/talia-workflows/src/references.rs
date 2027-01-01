//! What a run is about and what it touched, as each is named and kept:
//! `issueReference` and `pullRequestReference` of upstream's `runReferences.ts`,
//! and `subjectReference` and `pullRequestReferenceOf` of `WorkflowForge.ts`.
//! The key of a thing is the same however it was named, so it is found by any.

use serde_json::{Map, Value, json};
use talia_contracts::{ThreadPullRequestLink, ThreadPullRequestLinkSource};
use talia_prims::DateTimeUtc;

const EXAMPLE: &str =
    "an issue or pull request a trigger or listing gave, { threadId }, or a web address";

/// One thing a run is about or touched.
#[derive(Clone)]
pub(crate) struct Reference {
    pub(crate) kind: &'static str,
    pub(crate) key: String,
    pub(crate) address: Value,
    pub(crate) title: String,
    pub(crate) url: Option<String>,
    pub(crate) state: Option<String>,
}

#[cfg(test)]
impl Reference {
    /// As upstream's `ReferenceInput` reads when written as JSON.
    pub(crate) fn as_upstream(&self) -> Value {
        let mut kept = json!({
            "kind": self.kind,
            "key": self.key,
            "address": self.address,
            "title": self.title,
        });
        if let Some(url) = &self.url {
            kept["url"] = url.clone().into();
        }
        if let Some(state) = &self.state {
            kept["state"] = state.clone().into();
        }
        kept
    }
}

/// A web address.
pub(crate) fn web(url: &str) -> Reference {
    Reference {
        kind: "url",
        key: url.to_owned(),
        address: json!({ "url": url }),
        title: String::new(),
        url: Some(url.to_owned()),
        state: None,
    }
}

/// The issue `named` by project, tracker, host, scope and key.
pub(crate) fn issue(
    named: &Value,
    title: &str,
    url: Option<&str>,
    state: Option<&str>,
) -> Option<Reference> {
    let text = |name: &str| named[name].as_str();
    let (project, tracker) = (text("projectId")?, text("tracker")?);
    let (scope, key) = (text("scope")?, text("key")?);
    let host = text("host");
    let mut address = Map::new();
    address.insert("projectId".into(), project.into());
    address.insert("tracker".into(), tracker.into());
    if let Some(host) = host {
        address.insert("host".into(), host.into());
    }
    address.insert("scope".into(), scope.into());
    address.insert("key".into(), key.into());
    let kept = json!([tracker, host.unwrap_or(""), scope.to_lowercase(), key]);
    Some(Reference {
        kind: "issue",
        key: talia_json::stringify(&kept),
        address: Value::Object(address),
        title: title.to_owned(),
        url: url.map(str::to_owned),
        state: state.map(str::to_owned),
    })
}

/// The pull request `named` by project, host, repository and number.
pub(crate) fn pull_request(
    named: &Value,
    title: &str,
    url: Option<&str>,
    state: Option<&str>,
) -> Option<Reference> {
    let project = named["projectId"].as_str()?;
    let number = named["number"].as_u64()?;
    let kept = talia_fold::pull_request_key(
        named["host"].as_str().unwrap_or_default(),
        named["repository"].as_str()?,
        number,
        url,
    );
    Some(Reference {
        kind: "pullRequest",
        key: talia_json::stringify(&json!([kept.host, kept.repository, number])),
        address: json!({
            "projectId": project,
            "host": kept.host,
            "repository": kept.repository,
            "number": number,
        }),
        title: title.to_owned(),
        url: url.map(str::to_owned),
        state: state.map(str::to_owned),
    })
}

/// An issue or pull request as a trigger or a listing gave it.
pub(crate) fn item(entry: &Value) -> Option<Reference> {
    let title = entry["title"].as_str().unwrap_or_default();
    let url = entry["url"].as_str();
    if entry["tracker"].is_string() {
        return issue(entry, title, url, entry["state"]["category"].as_str());
    }
    pull_request(entry, title, url, entry["state"].as_str())
}

/// The pull requests an agent's thread linked from `since` on, as what its step
/// touched (`linkedPullRequestReferences`).
pub(crate) fn linked(
    project: &str,
    links: &[ThreadPullRequestLink],
    since: Option<i64>,
) -> Vec<Reference> {
    let new = |link: &&ThreadPullRequestLink| {
        let at = DateTimeUtc::parse(&link.linked_at).map(DateTimeUtc::millis);
        link.source != ThreadPullRequestLinkSource::StackDismissed
            && since.is_none_or(|since| at.is_some_and(|at| at >= since))
    };
    let reference = |link: &ThreadPullRequestLink| {
        let named = json!({
            "projectId": project,
            "host": link.host.as_str(),
            "repository": link.repository.as_str(),
            "number": link.number,
        });
        let snapshot = link.snapshot.as_ref();
        let title = snapshot.map_or("", |snapshot| snapshot.title.as_str());
        let state = snapshot.and_then(|snapshot| {
            serde_json::to_value(snapshot.state)
                .ok()?
                .as_str()
                .map(str::to_owned)
        });
        pull_request(&named, title, Some(link.url.as_str()), state.as_deref())
    };
    links.iter().filter(new).filter_map(reference).collect()
}

/// What `subject`, `start` and `runs` take for what a run is about, when it is
/// not a web address (the host reads those). The `Err` is what upstream throws:
/// a subject that names nothing would be a run no one can find.
pub(crate) fn subject(what: &str, value: &Value) -> Result<Reference, String> {
    let refused = |why: &str| format!("{what} takes {EXAMPLE}{why}");
    if let Some(url) = value.as_str() {
        return Ok(web(url));
    }
    let Some(given) = value.as_object() else {
        return Err(refused("."));
    };
    let seen = |name: &str| {
        let held = given.get(name).and_then(Value::as_str);
        held.filter(|held| !held.trim().is_empty())
    };
    // The fields upstream decodes, which trims them.
    let trimmed = |names: &[&str]| -> Option<Map<String, Value>> {
        let field = |name: &&str| Some(((*name).to_owned(), seen(name)?.trim().into()));
        names.iter().map(field).collect()
    };
    if given.contains_key("repository") && given.contains_key("number") {
        let number = given["number"].as_f64();
        let number = number.filter(|number| number.fract() == 0.0 && *number >= 1.0);
        let named = trimmed(&["projectId", "host", "repository"]).zip(number);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let found = named.and_then(|(mut named, number)| {
            named.insert("number".into(), (number as u64).into());
            let title = seen("title").unwrap_or_default();
            pull_request(&Value::Object(named), title, seen("url"), None)
        });
        return found.ok_or_else(|| {
            refused("; a pull request needs its projectId, host, repository and number.")
        });
    }
    if given.contains_key("tracker") && given.contains_key("key") {
        let named = trimmed(&["projectId", "tracker", "host", "scope", "key"]);
        let found = named
            .filter(|named| named["tracker"].as_str().is_some_and(is_tracker))
            .and_then(|named| {
                let title = seen("title").unwrap_or_default();
                issue(&Value::Object(named), title, seen("url"), None)
            });
        return found.ok_or_else(|| {
            refused("; an issue needs its projectId, tracker, host, scope and key.")
        });
    }
    let Some(thread) = seen("threadId") else {
        return Err(refused("."));
    };
    Ok(Reference {
        kind: "thread",
        key: thread.to_owned(),
        address: json!({ "threadId": thread }),
        title: String::new(),
        url: None,
        state: None,
    })
}

/// `IssueTrackerKind`.
fn is_tracker(kind: &str) -> bool {
    kind.len() <= 64
        && kind.starts_with(|first: char| first.is_ascii_lowercase())
        && kind
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_subject_as_upstream_does() {
        let recorded = include_str!("../tests/fixtures/subjects.json");
        let recorded: Vec<Value> = serde_json::from_str(recorded).unwrap();
        for case in recorded {
            let kept = subject("subject", &case["given"]);
            let kept = kept.map(|kept| kept.as_upstream());
            let expected = match case["problem"].as_str() {
                Some(problem) => Err(problem.to_owned()),
                None => Ok(case["kept"].clone()),
            };
            assert_eq!(kept, expected, "{}", case["given"]);
        }
    }

    #[test]
    fn keeps_an_agents_linked_pull_requests_as_upstream_does() {
        let recorded = include_str!("../tests/fixtures/linked.json");
        let case: Value = serde_json::from_str(recorded).unwrap();
        let links: Vec<ThreadPullRequestLink> =
            serde_json::from_value(case["thread"]["pullRequests"].clone()).unwrap();
        let since = case["since"].as_i64();
        let kept: Vec<Value> = linked("p", &links, since)
            .iter()
            .map(Reference::as_upstream)
            .collect();
        assert_eq!(json!(kept), case["kept"]);
    }
}
