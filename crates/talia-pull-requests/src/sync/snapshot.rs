//! What a thread keeps of a pull request, and when an answer of the host
//! differs from it.

use serde_json::{Map, Value, json};
use talia_contracts::ThreadPullRequestStack;
use talia_fold::change_request_key;
use talia_model::PullRequestLink;
use url::Url;

/// The fields compared as they are; null and absent are the same.
const COMPARED: [&str; 15] = [
    "state",
    "title",
    "headBranch",
    "baseBranch",
    "isDraft",
    "updatedAt",
    "closedAt",
    "mergedAt",
    "additions",
    "deletions",
    "changedFiles",
    "reviewDecision",
    "checksState",
    "mergeability",
    "rebaseRequired",
];

/// `snapshotFieldsOf`: a snapshot but for when it was taken.
pub(super) fn of_summary(summary: &Value) -> Value {
    let mut fields = Map::new();
    for name in ["state", "title", "headBranch", "baseBranch"] {
        fields.insert(name.to_owned(), summary[name].clone());
    }
    let draft = summary["isDraft"] == true;
    fields.insert("isDraft".to_owned(), json!(draft));
    for name in ["updatedAt", "closedAt", "mergedAt"] {
        fields.insert(name.to_owned(), summary[name].clone());
    }
    for name in [
        "author",
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "rebaseRequired",
    ] {
        if let Some(value) = summary.get(name) {
            fields.insert(name.to_owned(), value.clone());
        }
    }
    Value::Object(fields)
}

/// `withKnownMergeability`: GitHub says "unknown" for a moment after a push to
/// the base; another host may mean something that lasts.
pub(super) fn with_known_mergeability(previous: &Value, fields: &Value, provider: &Value) -> Value {
    let mut fields = fields.clone();
    let passing = provider == "github"
        && fields["state"] == "open"
        && fields["mergeability"] == "unknown"
        && previous["updatedAt"] == fields["updatedAt"]
        && previous["state"] == "open";
    if passing && !previous["mergeability"].is_null() {
        fields["mergeability"] = previous["mergeability"].clone();
    }
    fields
}

/// The avatar without what changes in it by itself.
fn avatar(author: &Value) -> Option<String> {
    let text = author["avatarUrl"].as_str()?;
    let Ok(mut url) = Url::parse(text) else {
        return Some(text.to_owned());
    };
    let host = url.host_str().unwrap_or_default();
    if host != "ghe.com" && !host.ends_with(".ghe.com") {
        return Some(text.to_owned());
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "token")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.set_query(None);
    if !kept.is_empty() {
        url.query_pairs_mut().extend_pairs(kept);
    }
    Some(url.into())
}

pub(super) fn equal(left: &Value, right: &Value) -> bool {
    COMPARED.iter().all(|name| left[name] == right[name])
        && left["author"]["login"] == right["author"]["login"]
        && avatar(&left["author"]) == avatar(&right["author"])
}

/// The layers of two stacks are the same pull requests.
pub(super) fn same_layers(left: &ThreadPullRequestStack, right: &ThreadPullRequestStack) -> bool {
    let numbers = |stack: &ThreadPullRequestStack| -> Vec<u64> {
        stack.layers.iter().map(|layer| layer.number).collect()
    };
    numbers(left) == numbers(right)
}

/// `hostUrlFor`: the host's address for the pull request, when it is not the
/// one the link was given.
pub(super) fn host_url(link: &PullRequestLink, summary: &Value) -> Option<String> {
    let url = summary["url"].as_str()?;
    let ours = change_request_key(url).is_some_and(|key| key.number == link.number);
    (url != link.url.as_str() && ours).then(|| url.to_owned())
}

/// `siblingChangeRequestUrl`: another pull request of the repository `url` is
/// of. Only GitHub has stacks.
pub(super) fn sibling_url(url: &str, number: u64) -> Option<String> {
    change_request_key(url)?;
    let url = Url::parse(url).ok()?;
    let path: Vec<&str> = url.path_segments()?.take(3).collect();
    let [owner, name, "pull"] = path[..] else {
        return None;
    };
    let origin = url.origin().ascii_serialization();
    (number > 0).then(|| format!("{origin}/{owner}/{name}/pull/{number}"))
}
