//! What needs the viewer: why an open pull request does, what stands in the group "Needs you"
//! first, and the sentence that says where one stands (refurnish's `pullRequestNeed`,
//! `shapePullRequestGroups`, `pullRequestNeedReason` and `pullRequestStateSentence`).

use std::collections::BTreeMap;

use crate::commits::pulls::Detail;
use crate::pull_branch::checks_state;
use crate::pull_list::{Entry, Filter, Group, GroupKey, Involvement, Sort, by_recency, sorted};
use crate::time::millis;

/// What an own pull request has to have fixed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Fix {
    pub changes_requested: bool,
    pub conflicting: bool,
    pub checks_failing: bool,
}

impl Fix {
    fn any(self) -> bool {
        self.changes_requested || self.conflicting || self.checks_failing
    }

    fn words(self, base: &str) -> String {
        match (
            self.changes_requested,
            self.conflicting,
            self.checks_failing,
        ) {
            (true, true, true) => {
                format!("Changes requested, conflicts with {base}, and failing checks")
            }
            (true, true, false) => {
                format!("Changes requested, and it has conflicts with {base}")
            }
            (true, false, true) => "Changes requested, and its checks are failing".to_owned(),
            (false, true, true) => {
                format!("It has conflicts with {base}, and its checks are failing")
            }
            (true, false, false) => "Changes requested".to_owned(),
            (false, true, false) => format!("It has conflicts with {base}"),
            (false, false, _) => "Checks are failing".to_owned(),
        }
    }
}

/// Why it needs the viewer, in the order the group lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Fix(Fix),
    Merge,
    Review,
}

impl Need {
    fn order(self) -> u8 {
        match self {
            Self::Fix(_) => 0,
            Self::Merge => 1,
            Self::Review => 2,
        }
    }

    #[must_use]
    pub fn reason(self, base: &str) -> String {
        match self {
            Self::Fix(fix) => fix.words(base),
            Self::Merge => format!("Ready to merge into {base}"),
            Self::Review => "Waiting on your review".to_owned(),
        }
    }
}

/// What is asked about one pull request: a row of the list, or its page.
#[derive(Clone, Copy, Debug, Default)]
pub struct Standing<'a> {
    pub state: &'a str,
    pub is_draft: bool,
    pub mergeability: &'a str,
    pub review: Option<&'a str>,
    pub checks: Option<&'a str>,
    pub base: &'a str,
    /// The viewer wrote it.
    pub own: bool,
    /// The viewer was asked to review it.
    pub asked: bool,
}

impl Standing<'_> {
    fn fix(&self) -> Fix {
        Fix {
            changes_requested: self.review == Some("changes-requested"),
            conflicting: self.mergeability == "conflicting",
            checks_failing: self.checks == Some("failing"),
        }
    }

    /// None: it waits for somebody or something else.
    #[must_use]
    pub fn need(&self) -> Option<Need> {
        if self.state != "open" {
            return None;
        }
        if !self.own {
            return (self.asked && !self.is_draft).then_some(Need::Review);
        }
        let fix = self.fix();
        if fix.any() {
            return Some(Need::Fix(fix));
        }
        let ready =
            !self.is_draft && self.review == Some("approved") && self.checks != Some("pending");
        ready.then_some(Need::Merge)
    }

    /// Where it stands: why it needs the viewer, else what it waits for, or how it ended.
    #[must_use]
    pub fn sentence(&self) -> String {
        let base = self.base;
        match self.need() {
            Some(Need::Review) if self.checks == Some("failing") => {
                return "Checks are failing. Your review is requested.".to_owned();
            }
            Some(need) => return need.reason(base),
            None => {}
        }
        let fix = self.fix();
        match self.state {
            "merged" => format!("Merged into {base}"),
            "closed" => "Closed without merging".to_owned(),
            _ if fix.any() => fix.words(base),
            _ if self.is_draft => "A draft, not ready for review yet".to_owned(),
            _ if self.checks == Some("pending") => "Checks are running".to_owned(),
            _ => match self.review {
                Some("approved") => format!("Approved, ready to merge into {base}"),
                Some("review-required") => "Waiting on a review".to_owned(),
                _ => format!("Open against {base}"),
            },
        }
    }
}

impl Entry {
    /// Whether what the list called ready to merge still is, by the host's own answer. Its row
    /// names no commit, so that anything new on it counts.
    #[must_use]
    pub fn still_ready(&self, now: &Detail) -> bool {
        let checks = checks_state(&now.checks);
        let at = |updated: &str| millis(updated);
        now.state == "open"
            && !now.is_draft
            && now.head_sha.is_some()
            && now.merge_queue.is_none()
            && now.base_branch == self.base_branch
            && matches!(checks, None | Some("passing"))
            // A host that does not say its decision with the page said it with the list.
            && { now.review_decision.as_deref() }.is_none_or(|one| one == "approved")
            && { now.updated_at.as_deref() }.is_none_or(|one| at(one) == at(&self.updated_at))
    }

    #[must_use]
    pub fn standing(&self, viewers: &BTreeMap<String, String>) -> Standing<'_> {
        Standing {
            state: &self.state,
            is_draft: self.is_draft,
            mergeability: &self.mergeability,
            review: self.review_decision.as_deref(),
            checks: self.checks_state.as_deref(),
            base: &self.base_branch,
            own: self.authored_by(viewers),
            asked: self.viewer_review_requested,
        }
    }
}

/// The groups the list shows, ordered. As ordered by itself, what needs the viewer goes first:
/// what is to fix, to merge, to review. An answer to a search and "Blocked on me" keep the groups,
/// and any other order is one list.
#[must_use]
pub(crate) fn shaped(
    groups: Vec<Group>,
    filter: &Filter,
    text: &str,
    viewers: &BTreeMap<String, String>,
) -> Vec<Group> {
    if !text.trim().is_empty() || filter.sort == Sort::Blocked {
        return sorted(groups, filter, text);
    }
    if filter.sort != Sort::Ready {
        let mut entries: Vec<Entry> = { groups.into_iter() }
            .flat_map(|group| group.entries)
            .collect();
        if entries.is_empty() {
            return Vec::new();
        }
        by_recency(&mut entries);
        let one = Group {
            key: GroupKey::Others,
            label: "",
            entries,
        };
        return sorted(vec![one], filter, text);
    }
    let mut needs: Vec<(u8, Entry)> = Vec::new();
    let mut waiting = sorted(groups, filter, text);
    for group in &mut waiting {
        group.entries.retain(|entry| {
            let need = entry.standing(viewers).need();
            needs.extend(need.map(|need| (need.order(), entry.clone())));
            need.is_none()
        });
    }
    if needs.is_empty() {
        return waiting;
    }
    let mut entries: Vec<Entry> = Vec::new();
    for order in 0..=2 {
        let mut same: Vec<Entry> = { needs.iter() }
            .filter(|(of, _)| *of == order)
            .map(|(_, entry)| entry.clone())
            .collect();
        by_recency(&mut same);
        entries.extend(same);
    }
    let first = Group {
        key: GroupKey::Needs,
        label: GroupKey::Needs.label(),
        entries,
    };
    waiting.retain(|group| !group.entries.is_empty());
    for group in &mut waiting {
        // A list narrowed to one part is one group without a name; after "Needs you" it has one.
        if group.label.is_empty() && filter.involvement != Involvement::All {
            group.key = if filter.involvement == Involvement::Authored {
                GroupKey::Authored
            } else {
                GroupKey::ReviewRequested
            };
            group.label = group.key.label();
        }
    }
    [vec![first], waiting].concat()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn it_says_where_one_stands_as_refurnish_does() {
        let text = include_str!("../tests/upstream/expected/pull_list.json");
        let web: Value = serde_json::from_str(text).unwrap();
        let viewers = BTreeMap::from([("github.com".to_owned(), "mira".to_owned())]);
        for one in web["standing"].as_array().unwrap() {
            let mut row: Entry = serde_json::from_value(one["row"].clone()).unwrap();
            row.host = "github.com".to_owned();
            let standing = row.standing(&viewers);
            let need = standing.need().map(|need| match need {
                Need::Fix(_) => "fix",
                Need::Merge => "merge",
                Need::Review => "review",
            });
            assert_eq!(need, one["need"].as_str(), "{one}");
            assert_eq!(standing.sentence(), one["sentence"], "{one}");
        }
    }
}
