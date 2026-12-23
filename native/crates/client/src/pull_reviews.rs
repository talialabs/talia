//! Where a pull request stands with its reviewers: the reviews row of the web app's
//! `PullRequestReadinessCard`.

use crate::time::millis;

/// What one person concluded last, unless it was dismissed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Whose it is: the login, or `ghost:` and the review's id.
    pub key: String,
    /// None where the host has no account for them any more.
    pub login: Option<String>,
    /// `approved` or `changes-requested`.
    pub outcome: &'static str,
    /// Given before the newest commit.
    pub stale: bool,
}

/// One review as it was read.
pub(crate) struct Given<'a> {
    pub id: &'a str,
    pub login: Option<&'a str>,
    pub state: &'a str,
    pub at: &'a str,
}

fn verdict(state: &str) -> Option<&'static str> {
    match state.trim().to_lowercase().replace('_', "-").as_str() {
        "approved" => Some("approved"),
        "changes-requested" => Some("changes-requested"),
        "dismissed" => Some("dismissed"),
        _ => None,
    }
}

/// `latestPullRequestReviewOutcomes`: each person's newest verdict, in the order they first spoke.
pub(crate) fn latest<'a>(
    given: impl Iterator<Item = Given<'a>>,
    commits: impl Iterator<Item = &'a str>,
) -> Vec<Outcome> {
    let newest = commits.filter_map(millis).max();
    // The key, when it was given, and what it says.
    let mut latest: Vec<(String, Option<i64>, Outcome)> = Vec::new();
    for one in given {
        let Some(outcome) = verdict(one.state) else {
            continue;
        };
        let key = one
            .login
            .map_or_else(|| format!("ghost:{}", one.id), str::to_owned);
        let at = millis(one.at);
        let held = latest.iter().position(|(other, ..)| *other == key);
        // Hosts can return reviews out of order.
        if held.is_some_and(|held| latest[held].1.zip(at).is_some_and(|(old, new)| old > new)) {
            continue;
        }
        let entry = Outcome {
            key: key.clone(),
            login: one.login.map(str::to_owned),
            outcome,
            stale: at.zip(newest).is_some_and(|(at, newest)| at < newest),
        };
        match held {
            Some(held) => latest[held] = (key, at, entry),
            None => latest.push((key, at, entry)),
        }
    }
    let said = latest.into_iter().map(|(.., entry)| entry);
    said.filter(|one| one.outcome != "dismissed").collect()
}

/// A reviewer of the row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reviewer {
    pub login: String,
    /// What is said of them: `Pending` where they have not spoken.
    pub verdict: &'static str,
    pub outcome: Option<&'static str>,
    /// What they said was said before the newest commit.
    pub stale: bool,
}

/// The reviews row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Standing {
    pub label: String,
    /// "1 of 4 approved".
    pub meta: Option<String>,
    /// What colours the row: `approved` or `changes-requested`.
    pub outcome: Option<&'static str>,
    pub reviewers: Vec<Reviewer>,
}

fn said(outcome: &str, stale: bool) -> &'static str {
    match (outcome, stale) {
        ("approved", false) => "Approved",
        ("approved", true) => "Approved earlier changes",
        (_, false) => "Changes requested",
        (_, true) => "Changes requested earlier changes",
    }
}

fn by(words: &str, entries: &[&Outcome]) -> String {
    let first = entries.first().and_then(|one| one.login.as_deref());
    let first = first.unwrap_or("ghost");
    match entries.len().saturating_sub(1) {
        0 => format!("{words} by {first}"),
        more => format!("{words} by {first} and {more} more"),
    }
}

/// `asked`: who was asked to review. `decision`: the host's `reviewDecision`. `outcomes` is None
/// until the conversation has been read.
#[must_use]
pub fn standing(asked: &[&str], decision: Option<&str>, outcomes: Option<&[Outcome]>) -> Standing {
    let pending = outcomes.is_none();
    let outcomes = outcomes.unwrap_or_default();
    let of = |login: &str| {
        let lower = login.to_lowercase();
        let same = |one: &&Outcome| {
            one.login
                .as_ref()
                .is_some_and(|it| it.to_lowercase() == lower)
        };
        // The newest of those that are one person in another spelling.
        outcomes.iter().rev().find(same)
    };
    let reviewer = |login: &str, outcome: Option<&Outcome>| Reviewer {
        login: login.to_owned(),
        verdict: outcome.map_or("Pending", |one| said(one.outcome, one.stale)),
        outcome: outcome.map(|one| one.outcome),
        stale: outcome.is_some_and(|one| one.stale),
    };
    let mut reviewers: Vec<Reviewer> = { asked.iter() }
        .map(|login| reviewer(login, of(login)))
        .collect();
    for one in outcomes {
        let asked = one.login.as_ref().is_some_and(|login| {
            { asked.iter() }.any(|other| other.to_lowercase() == login.to_lowercase())
        });
        if !asked {
            reviewers.push(reviewer(one.login.as_deref().unwrap_or("ghost"), Some(one)));
        }
    }
    let standing: Vec<&Outcome> = outcomes.iter().filter(|one| !one.stale).collect();
    let having = |outcome: &str| {
        let found = standing.iter().filter(|one| one.outcome == outcome);
        found.copied().collect::<Vec<_>>()
    };
    let changes = having("changes-requested");
    let approved = having("approved");
    // Where the host says what its rules require, a personal approval does not stand for it.
    let required = decision == Some("review-required") && changes.is_empty();
    let outcome = if !changes.is_empty() {
        Some("changes-requested")
    } else {
        (!approved.is_empty() && !required).then_some("approved")
    };
    let label = if pending {
        "Reading reviews".to_owned()
    } else if required && !approved.is_empty() {
        "Awaiting review".to_owned()
    } else if !changes.is_empty() {
        by("Changes requested", &changes)
    } else if !approved.is_empty() {
        by("Approved", &approved)
    } else if !reviewers.is_empty() {
        "Waiting on reviews".to_owned()
    } else {
        "No reviews yet".to_owned()
    };
    let meta = (!pending && !reviewers.is_empty())
        .then(|| format!("{} of {} approved", approved.len(), reviewers.len()));
    Standing {
        label,
        meta,
        outcome: if pending { None } else { outcome },
        reviewers,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::pull_talk;

    #[test]
    fn each_persons_newest_verdict_is_the_web_apps() {
        let recorded = include_str!("../tests/upstream/expected/pull_reviews.json");
        let recorded: Vec<Value> = serde_json::from_str(recorded).expect("the recorded answers");
        assert!(!recorded.is_empty());
        for one in &recorded {
            let talk = pull_talk::read(&one["activity"]);
            let ours: Vec<Value> = (talk.outcomes.iter())
                .map(|one| json!({"login": one.login, "outcome": one.outcome, "stale": one.stale}))
                .collect();
            assert_eq!(json!(ours), one["outcomes"], "{}", one["name"]);
        }
    }

    fn one(login: &str, outcome: &'static str, stale: bool) -> Outcome {
        Outcome {
            key: login.to_owned(),
            login: Some(login.to_owned()),
            outcome,
            stale,
        }
    }

    #[test]
    fn the_row_says_where_it_stands() {
        let row = |asked: &[&str], decision, outcomes: &[Outcome]| {
            let row = standing(asked, decision, Some(outcomes));
            (row.label, row.meta.unwrap_or_default())
        };
        let said = |label: &str, meta: &str| (label.to_owned(), meta.to_owned());
        assert_eq!(row(&[], None, &[]), said("No reviews yet", ""));
        assert_eq!(
            row(&["cal"], None, &[]),
            said("Waiting on reviews", "0 of 1 approved")
        );
        let two = [one("bea", "approved", false), one("Cal", "approved", false)];
        assert_eq!(
            row(&["cal", "dot", "eve"], Some("review-required"), &two),
            said("Awaiting review", "2 of 4 approved")
        );
        assert_eq!(
            row(&[], None, &two),
            said("Approved by bea and 1 more", "2 of 2 approved")
        );
        let against = [
            one("bea", "approved", false),
            one("cal", "changes-requested", false),
        ];
        assert_eq!(
            row(&[], Some("review-required"), &against),
            said("Changes requested by cal", "1 of 2 approved")
        );
        let old = standing(&["bea"], None, Some(&[one("bea", "approved", true)]));
        assert_eq!(old.label, "Waiting on reviews");
        assert_eq!(old.reviewers[0].verdict, "Approved earlier changes");
        let unread = standing(&["bea"], None, None);
        assert_eq!(
            (unread.label.as_str(), unread.meta),
            ("Reading reviews", None)
        );
    }
}
