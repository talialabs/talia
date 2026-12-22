//! The commits that are the branch's own, and the diff of one of them.

use serde_json::{Value, json};

use crate::time::{self, Millis};

/// `review.getBranchCommits` of a folder, against the chosen base if there is one.
#[must_use]
pub fn payload(cwd: &str, base: Option<&str>) -> Value {
    let mut payload = json!({"cwd": cwd});
    if let Some(base) = base {
        payload["baseRef"] = json!(base);
    }
    payload
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub committed: Option<Millis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commits {
    /// The latest first.
    pub commits: Vec<Commit>,
    /// There are more than these.
    pub truncated: bool,
}

#[must_use]
pub fn read(answer: &Value) -> Option<Commits> {
    let one = |one: &Value| {
        Some(Commit {
            sha: one["sha"].as_str()?.to_owned(),
            subject: one["subject"].as_str().unwrap_or_default().to_owned(),
            committed: one["committedAt"].as_str().and_then(time::millis),
        })
    };
    Some(Commits {
        commits: answer
            .get("commits")?
            .as_array()?
            .iter()
            .filter_map(one)
            .collect(),
        truncated: answer["truncated"] == true,
    })
}

/// A commit's name as a person reads it.
#[must_use]
pub fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// How long ago a commit was made (`formatRelativeTimeLabel`): `just now`, `5m ago`, `2d ago`.
#[must_use]
pub fn ago(then: Millis, now: Millis) -> String {
    match time::age(then, now).as_str() {
        "now" => "just now".to_owned(),
        age => format!("{age} ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commits_are_read_and_dated() {
        let answer = json!({"commits": [
            {"sha": "0123456789abcdef", "subject": "signal", "committedAt": "2026-12-22T08:00:00Z"},
        ], "truncated": true});
        let read = read(&answer).unwrap();
        assert!(read.truncated);
        let commit = &read.commits[0];
        assert_eq!(
            (short(&commit.sha), commit.subject.as_str()),
            ("0123456", "signal")
        );
        let at = commit.committed.unwrap();
        assert_eq!(ago(at, at + 30_000), "just now");
        assert_eq!(ago(at, at + 5 * 60_000), "5m ago");
        assert_eq!(ago(at, at + 49 * 3_600_000), "2d ago");
    }
}
