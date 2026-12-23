//! Comments on lines of a pull request's diff, held for a review: where on the diff one sits
//! (`resolveDiffReviewAnchor`), as the host is told it (`PullRequestReviewCommentDraft`).

use serde::{Deserialize, Serialize};

use crate::review::{Change, Hunk, Spot};

/// `PullRequestReviewPosition`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Position {
    Added {
        new_line: u32,
    },
    Deleted {
        old_line: u32,
    },
    Context {
        old_line: u32,
        new_line: u32,
        /// `left` or `right`: the side it was pressed on.
        side: Side,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

impl Position {
    /// Whether the line is one of this comment's: an unchanged one is both an old and a new one,
    /// and a host may give either back.
    #[must_use]
    pub fn is_at(self, spot: Spot) -> bool {
        match (self, spot) {
            (Self::Added { new_line }, Spot::New(line)) => new_line == line,
            (Self::Deleted { old_line }, Spot::Old(line)) => old_line == line,
            (Self::Context { old_line, .. }, Spot::Old(line)) => old_line == line,
            (Self::Context { new_line, .. }, Spot::New(line)) => new_line == line,
            _ => false,
        }
    }

    /// The line it is drawn under (`getReviewPositionAnchor`).
    #[must_use]
    pub fn spot(self) -> Spot {
        match self {
            Self::Added { new_line } => Spot::New(new_line),
            Self::Deleted { old_line } => Spot::Old(old_line),
            Self::Context {
                old_line,
                new_line,
                side,
            } => match side {
                Side::Left => Spot::Old(old_line),
                Side::Right => Spot::New(new_line),
            },
        }
    }

    /// The hunk that holds it, a context line by its new number.
    fn hunk(self, hunks: &[Hunk]) -> Option<usize> {
        hunks.iter().position(|hunk| match self {
            Self::Deleted { old_line } => {
                old_line >= hunk.old_start && old_line < hunk.old_start + hunk.old_count
            }
            Self::Added { new_line } | Self::Context { new_line, .. } => {
                new_line >= hunk.new_start && new_line < hunk.new_start + hunk.new_count
            }
        })
    }
}

/// Where the line is among the lines of all hunks, and what it is.
fn find(hunks: &[Hunk], spot: Spot) -> Option<(usize, Position)> {
    let mut index = 0;
    for hunk in hunks {
        // A side with no lines names the line before the hunk.
        let mut old = hunk.old_start + u32::from(hunk.old_count == 0);
        let mut new = hunk.new_start + u32::from(hunk.new_count == 0);
        for (change, _) in &hunk.lines {
            let (has_old, has_new) = (*change != Change::Added, *change != Change::Removed);
            let here = match spot {
                Spot::Old(line) => has_old && old == line,
                Spot::New(line) => has_new && new == line,
            };
            if here {
                let position = match change {
                    Change::Added => Position::Added { new_line: new },
                    Change::Removed => Position::Deleted { old_line: old },
                    Change::Context => Position::Context {
                        old_line: old,
                        new_line: new,
                        side: match spot {
                            Spot::Old(_) => Side::Left,
                            Spot::New(_) => Side::Right,
                        },
                    },
                };
                return Some((index, position));
            }
            index += 1;
            old += u32::from(has_old);
            new += u32::from(has_new);
        }
    }
    None
}

/// Where a comment on the lines `start` to `end` sits. With `ranged`, a selection inside one
/// hunk keeps its first line, in the diff's order, because hosts refuse a range that crosses
/// hunks; otherwise it sits on the line the selection ended on. None off the diff.
#[must_use]
pub fn anchor(
    hunks: &[Hunk],
    start: Spot,
    end: Spot,
    ranged: bool,
) -> Option<(Position, Option<Position>)> {
    let (end_at, last) = find(hunks, end)?;
    let Some((start_at, first)) = ranged.then(|| find(hunks, start)).flatten() else {
        return Some((last, None));
    };
    if start_at == end_at {
        return Some((last, None));
    }
    let (from, to) = if start_at < end_at {
        (first, last)
    } else {
        (last, first)
    };
    let hunk = to.hunk(hunks);
    Some(if hunk.is_some() && from.hunk(hunks) == hunk {
        (to, Some(from))
    } else {
        (last, None)
    })
}

/// Whether the diff shows the line, so that something can stand under it (`isLineInFileDiff`).
#[must_use]
pub fn shows(hunks: &[Hunk], spot: Spot) -> bool {
    find(hunks, spot).is_some()
}

/// One comment that waits for the review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    /// This app's own, to take it out by; never sent.
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub position: Position,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_position: Option<Position>,
    pub body: String,
    /// The head of the diff it was written on; none where that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// It was in a review that was refused by a host that posts comments one by one: it may
    /// be there already.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
    /// The conversations there were when it was first sent: one of those is not it. None where
    /// they were not all read, and then nothing tells whether it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<Vec<String>>,
}

/// A head as it is said.
#[must_use]
pub fn commit_words(head: Option<&str>) -> &str {
    head.map_or("an unknown commit", |head| head.get(..7).unwrap_or(head))
}

/// Whether a review of `head` would put a comment written on `written` on other lines, or may.
#[must_use]
pub fn stale(written: Option<&str>, head: Option<&str>) -> bool {
    written.is_none() || written != head
}

/// Hosts that take a review's comments one by one, so that a refused review may be half in.
#[must_use]
pub fn posts_one_by_one(provider: &str) -> bool {
    matches!(provider, "gitlab" | "bitbucket")
}

impl Held {
    /// As `pullRequests.submitReview` takes it.
    #[must_use]
    pub fn payload(&self) -> serde_json::Value {
        let mut payload = serde_json::json!({
            "path": self.path, "position": self.position, "body": self.body,
        });
        if let Some(old) = &self.old_path {
            payload["oldPath"] = old.as_str().into();
        }
        if let Some(start) = self.start_position {
            payload["startPosition"] = serde_json::json!(start);
        }
        payload
    }

    /// `src/lamp.ts:4`, and `:2-4` of a range.
    #[must_use]
    pub fn place(&self) -> String {
        let line = |position: Position| match position.spot() {
            Spot::Old(line) | Spot::New(line) => line,
        };
        let end = line(self.position);
        match self.start_position.map(line) {
            Some(start) if start != end => format!("{}:{start}-{end}", self.path),
            _ => format!("{}:{end}", self.path),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn hunks(of: &Value) -> Vec<Hunk> {
        let number = |value: &Value| u32::try_from(value.as_u64().unwrap_or(0)).expect("small");
        of.as_array()
            .expect("hunks")
            .iter()
            .map(|hunk| Hunk {
                old_start: number(&hunk[0]),
                old_count: number(&hunk[1]),
                new_start: number(&hunk[2]),
                new_count: number(&hunk[3]),
                lines: { hunk[4].as_array().expect("lines").iter() }
                    .map(|line| {
                        let change = match line[0].as_str() {
                            Some("+") => Change::Added,
                            Some("-") => Change::Removed,
                            _ => Change::Context,
                        };
                        (change, line[1].as_str().unwrap_or_default().to_owned())
                    })
                    .collect(),
            })
            .collect()
    }

    fn spot(of: &Value) -> Spot {
        let line = u32::try_from(of[1].as_u64().expect("a line")).expect("small");
        if of[0] == "-" {
            Spot::Old(line)
        } else {
            Spot::New(line)
        }
    }

    #[test]
    fn a_comment_sits_where_the_web_app_puts_it() {
        let expected: Value = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/pull_lines.json"
        ))
        .expect("the expectations");
        let diffs: Vec<Vec<Hunk>> = expected["diffs"]
            .as_array()
            .expect("diffs")
            .iter()
            .map(hunks)
            .collect();
        for case in expected["cases"].as_array().expect("cases") {
            let diff = usize::try_from(case[0].as_u64().expect("a diff")).expect("small");
            let ranged = case[3].as_bool().expect("ranged");
            let found = anchor(&diffs[diff], spot(&case[1]), spot(&case[2]), ranged);
            let found = found.map(|(position, start)| {
                let mut found = json!({ "position": position });
                if let Some(start) = start {
                    found["startPosition"] = json!(start);
                }
                found
            });
            assert_eq!(json!(found), case[4], "{case}");
        }
    }
}
