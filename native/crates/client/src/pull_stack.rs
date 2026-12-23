//! A stack of pull requests as a whole: what a merge, auto-merge or rebase through it touches,
//! what the question before it says, what is sent and what became of each layer
//! (`PullRequestStackMenu`, `pullRequestStackMergeScope`).

use serde::Deserialize;
use serde_json::{Value, json};

/// What `pullRequests.stack` answers.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Stack {
    pub number: u64,
    /// The branch under the whole stack, which a merge goes into.
    pub base: String,
    /// The lowest first.
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Layer {
    pub number: u64,
    pub title: Option<String>,
    pub is_draft: Option<bool>,
    pub head_sha: Option<String>,
    pub head_branch: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
}

impl Layer {
    /// Its title, or its branch where the host did not say one.
    #[must_use]
    pub fn name(&self) -> &str {
        match self.title.as_deref() {
            Some(title) if !title.is_empty() => title,
            _ => &self.head_branch,
        }
    }

    /// `Merged`, `Closed`, `Draft` or `Open`.
    #[must_use]
    pub fn state_words(&self) -> &'static str {
        match self.state.as_str() {
            "merged" => "Merged",
            "closed" => "Closed",
            _ if self.is_draft == Some(true) => "Draft",
            _ => "Open",
        }
    }

    fn head(&self) -> Option<&str> {
        self.head_sha.as_deref().filter(|sha| !sha.is_empty())
    }
}

/// The first seven characters of a commit.
#[must_use]
pub fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// What is done with the whole stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    Merge,
    Arm,
    Rebase,
}

impl Act {
    /// The `action` of `pullRequests.runAction`.
    #[must_use]
    pub fn action(self) -> &'static str {
        match self {
            Act::Merge => "merge",
            Act::Arm => "enable-auto-merge",
            Act::Rebase => "update-branch",
        }
    }
}

/// Why nothing can be done through a layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocker {
    NotInStack,
    NoOpenLayers,
    ClosedLayers,
    DraftLayers,
    MissingRevisions,
}

impl Stack {
    /// `None` where the host has it in no stack, or the answer is not one.
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        let stack: Self = serde_json::from_value(answer.clone()).ok()?;
        (stack.number > 0 && !stack.layers.is_empty()).then_some(stack)
    }

    /// Where `number` stands, the lowest being 1; 0 where it is not in it.
    #[must_use]
    pub fn position(&self, number: u64) -> usize {
        let at = self.layers.iter().position(|layer| layer.number == number);
        at.map_or(0, |at| at + 1)
    }

    /// What it touches, the lowest first: for a merge through `number` that one and all unmerged
    /// below it, for a rebase every unmerged one.
    #[must_use]
    pub fn touched(&self, act: Act, number: u64) -> Vec<&Layer> {
        let upto = match act {
            Act::Rebase => self.layers.len(),
            _ => self.position(number),
        };
        { self.layers.iter().take(upto) }
            .filter(|layer| layer.state != "merged")
            .collect()
    }

    /// The pull request the request names: the chosen layer of a merge, the top one of a rebase.
    #[must_use]
    pub fn target(&self, act: Act, number: u64) -> Option<&Layer> {
        match act {
            Act::Rebase => self.layers.last(),
            _ => self.layers.get(self.position(number).checked_sub(1)?),
        }
    }

    /// Why `act` cannot be done through `number`.
    #[must_use]
    pub fn blocker(&self, act: Act, number: u64) -> Option<Blocker> {
        let touched = self.touched(act, number);
        let unheld = touched.iter().any(|layer| layer.head().is_none());
        let closed = touched.iter().any(|layer| layer.state != "open");
        if act == Act::Rebase {
            return if unheld {
                Some(Blocker::MissingRevisions)
            } else if closed {
                Some(Blocker::ClosedLayers)
            } else {
                touched.is_empty().then_some(Blocker::NoOpenLayers)
            };
        }
        let at = self.position(number).checked_sub(1);
        let Some(chosen) = at.and_then(|at| self.layers.get(at)) else {
            return Some(Blocker::NotInStack);
        };
        if chosen.state != "open" || touched.is_empty() {
            Some(Blocker::NoOpenLayers)
        } else if closed {
            Some(Blocker::ClosedLayers)
        } else if touched.iter().any(|layer| layer.is_draft == Some(true)) {
            Some(Blocker::DraftLayers)
        } else {
            unheld.then_some(Blocker::MissingRevisions)
        }
    }

    /// The heads `act` is pinned to; only of layers the host named one for.
    #[must_use]
    pub fn heads(&self, act: Act, number: u64) -> Vec<(u64, String)> {
        { self.touched(act, number).into_iter() }
            .filter_map(|layer| Some((layer.number, layer.head()?.to_owned())))
            .collect()
    }

    /// What the question says is left as it is.
    #[must_use]
    pub fn left_out(&self, act: Act, number: u64) -> Option<String> {
        let named = |layers: Vec<&Layer>| {
            let names: Vec<String> = { layers.iter() }
                .map(|layer| format!("#{} {}", layer.number, layer.name()))
                .collect();
            (!names.is_empty()).then(|| names.join(", "))
        };
        if act == Act::Rebase {
            let merged = { self.layers.iter() }
                .filter(|layer| layer.state == "merged")
                .collect();
            return named(merged).map(|names| format!("Already merged, not rebased: {names}."));
        }
        let above = { self.layers.iter().skip(self.position(number)) }
            .filter(|layer| layer.state != "merged")
            .collect();
        named(above).map(|names| format!("Not merged, above #{number}: {names}."))
    }
}

/// What `pullRequests.runAction` is sent over the reference of the pull request the page shows.
/// `shown`: the head of that one which was seen, which a merge is also held to.
#[must_use]
pub fn payload(
    mut reference: Value,
    stack: &Stack,
    act: Act,
    method: Option<&str>,
    shown: Option<&str>,
) -> Value {
    let number = reference["number"].as_u64().unwrap_or_default();
    if let Some(target) = stack.target(act, number) {
        reference["number"] = target.number.into();
    }
    reference["stackNumber"] = stack.number.into();
    let heads: Vec<Value> = { stack.heads(act, number).into_iter() }
        .map(|(number, sha)| json!({"number": number, "headSha": sha}))
        .collect();
    reference["expectedStackHeads"] = heads.into();
    reference["action"] = act.action().into();
    if act == Act::Rebase {
        reference["updateMethod"] = "rebase".into();
    } else {
        if let Some(shown) = shown {
            reference["expectedHeadSha"] = shown.into();
        }
        if let Some(method) = method {
            reference["mergeMethod"] = method.into();
        }
    }
    reference
}

/// The host as the sentences name it. Only GitHub merges stacks.
#[must_use]
pub fn host_words(provider: &str) -> &'static str {
    if provider == "github" {
        "GitHub"
    } else {
        "The host"
    }
}

/// `term`: "pull request".
#[must_use]
pub fn counted(count: usize, term: &str) -> String {
    let ending = if count == 1 { "" } else { "s" };
    format!("{count} {term}{ending}")
}

/// The question's title.
#[must_use]
pub fn title(act: Act, count: usize, term: &str) -> String {
    let verb = match act {
        Act::Merge => "Merge",
        Act::Arm => "Auto-merge",
        Act::Rebase => "Rebase",
    };
    format!("{verb} {}?", counted(count, term))
}

/// The question's sentences, as upstream says them.
#[must_use]
pub fn description(act: Act, number: u64, base: &str, method: &str, host: &str) -> String {
    match act {
        Act::Merge => format!(
            "Merge #{number} and its unmerged layers below into {base} using {method}. {host} \
             checks their rules before merging or queueing them and rebases the remaining stack \
             after merging."
        ),
        Act::Arm => format!(
            "Merge #{number} and its unmerged layers below into {base} using {method} once every \
             one of them meets the requirements on {host}. This may happen immediately."
        ),
        Act::Rebase => format!(
            "Rebase the remote branches from bottom to top onto {base}. This rewrites branch \
             history and may restart checks. If a layer fails, earlier updates remain."
        ),
    }
}

#[must_use]
pub fn yes_words(act: Act) -> &'static str {
    match act {
        Act::Merge => "Merge stack",
        Act::Arm => "Enable auto-merge",
        Act::Rebase => "Rebase stack",
    }
}

#[must_use]
pub fn running_words(act: Act) -> &'static str {
    match act {
        Act::Merge => "Merging stack...",
        Act::Arm => "Enabling stack auto-merge...",
        Act::Rebase => "Rebasing stack...",
    }
}

/// The notice's title and words once the host has taken it.
#[must_use]
pub fn done_words(act: Act, number: u64, host: &str) -> (&'static str, Option<String>) {
    match act {
        Act::Merge => (
            "Stack merge request completed",
            Some(format!(
                "{host} merged the stack or added it to its merge queue."
            )),
        ),
        Act::Arm => (
            "Stack auto-merge enabled",
            Some(format!(
                "{host} merges the stack through #{number} once its requirements are met."
            )),
        ),
        Act::Rebase => ("Stack rebased", None),
    }
}

#[must_use]
pub fn failed_words(act: Act) -> &'static str {
    match act {
        Act::Merge => "Could not merge the stack",
        Act::Arm => "Could not enable stack auto-merge",
        Act::Rebase => "Could not rebase the stack",
    }
}

/// What the notice says where the host gave no reason worth showing.
#[must_use]
pub fn hint_words(act: Act) -> &'static str {
    match act {
        Act::Rebase => {
            "The host refused the rebase. A rebase stops at the first commit that does not apply \
             cleanly."
        }
        _ => {
            "The host refused the merge. Check that you have write access, that the checks it \
             requires have passed, and that the branch is not conflicting."
        }
    }
}

/// Whether a server's words leave it open that the merge is under way or done: it was sent, and
/// its end is not known.
#[must_use]
pub fn may_be_under_way(words: &str) -> bool {
    words.contains("running on GitHub")
}

/// How the request ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The host took it.
    Taken,
    /// The host said no. A rebase may still have done the layers before the one it stopped at.
    Refused,
    /// No answer, or one that leaves it open.
    Unsure,
}

/// What was sent, for saying afterwards what became of each layer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub act: Act,
    pub number: u64,
    /// Number, the head that was sent, its name.
    pub layers: Vec<(u64, String, String)>,
}

impl Sent {
    #[must_use]
    pub fn new(stack: &Stack, act: Act, number: u64) -> Self {
        let layers = { stack.touched(act, number).into_iter() }
            .map(|layer| {
                let head = layer.head_sha.clone().unwrap_or_default();
                (layer.number, head, layer.name().to_owned())
            })
            .collect();
        Self {
            act,
            number,
            layers,
        }
    }
}

/// One line for each layer that was sent: its number and what became of it. `now`: the stack as
/// it was read after the answer, where it could be read.
#[must_use]
pub fn report(sent: &Sent, outcome: &Outcome, now: Option<&Stack>) -> Vec<String> {
    { sent.layers.iter() }
        .map(|(number, head, name)| {
            let layer = now.and_then(|now| now.layers.iter().find(|one| one.number == *number));
            let said = became(sent.act, outcome, head, now.is_some(), layer);
            format!("#{number} {name}: {said}")
        })
        .collect()
}

fn became(act: Act, outcome: &Outcome, head: &str, read: bool, layer: Option<&Layer>) -> String {
    use Outcome::{Refused, Taken, Unsure};
    if layer.is_some_and(|layer| layer.state == "merged") {
        return "merged".to_owned();
    }
    if read && layer.is_none() {
        return "no longer in the stack; look at it".to_owned();
    }
    let moved = layer
        .and_then(|layer| layer.head_sha.as_deref())
        .filter(|now| *now != head);
    let unread = if read {
        ""
    } else {
        " (the stack could not be read again)"
    };
    let said = match (act, outcome) {
        (Act::Merge, Taken) if read => "not merged yet; it may be in the merge queue",
        (Act::Merge, Taken) => "the host took the merge",
        (Act::Merge, Refused) => "not merged",
        (Act::Merge, Unsure) => "unknown: it may have been merged",
        (Act::Arm, Taken) => "set to merge once ready",
        (Act::Arm, Refused) => "auto-merge not switched on",
        (Act::Arm, Unsure) => "unknown: it may have been done",
        (Act::Rebase, _) => {
            return match (moved, outcome) {
                (Some(now), Taken) => format!("rebased, now at {}", short(now)),
                (Some(now), _) => format!("has a new head, {}", short(now)),
                (None, Taken) if read => "no new commits; it was up to date".to_owned(),
                (None, Taken) => format!("the host took the rebase{unread}"),
                // A rebase stops part of the way: what was not read may have been done.
                (None, Refused) if read => "not rebased".to_owned(),
                (None, _) => format!("unknown: it may have been done{unread}"),
            };
        }
    };
    format!("{said}{unread}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn upstream() -> Value {
        let text = include_str!("../tests/upstream/expected/pull_stack.json");
        serde_json::from_str(text).expect("the expectations")
    }

    #[test]
    fn what_a_merge_and_a_rebase_touch_and_send_is_what_the_web_app_does() {
        let cases = upstream();
        let cases = cases["cases"].as_array().expect("cases");
        assert_eq!(cases.len(), 54);
        for case in cases {
            let stack = Stack::read(&case["stack"]).expect("a stack");
            let number = case["number"].as_u64().expect("a number");
            let act = match case["action"].as_str() {
                Some("merge") => Act::Merge,
                Some("enable-auto-merge") => Act::Arm,
                _ => Act::Rebase,
            };
            let what = format!("{act:?} #{number} of {}", case["stack"]);
            let off = case["disabled"].as_bool().expect("said");
            assert_eq!(stack.blocker(act, number).is_some(), off, "{what}");
            let touched: Vec<u64> = { stack.touched(act, number).into_iter() }
                .map(|layer| layer.number)
                .collect();
            assert_eq!(json!(touched), case["layers"], "{what}");
            if let Some(blocker) = case["blocker"].as_str() {
                let own = match stack.blocker(act, number).expect(&what) {
                    Blocker::NotInStack => "not-in-stack",
                    Blocker::NoOpenLayers => "no-open-layers",
                    Blocker::ClosedLayers => "closed-layers",
                    Blocker::DraftLayers => "draft-layers",
                    Blocker::MissingRevisions => "missing-revisions",
                };
                assert_eq!(own, blocker, "{what}");
            }
            if off {
                continue;
            }
            let reference = case["reference"].clone();
            let shown = case["shownHeadSha"].as_str();
            let sent = payload(reference, &stack, act, Some("squash"), shown);
            assert_eq!(sent, case["payload"], "{what}");
            let said = description(act, number, &stack.base, "squash", "GitHub");
            assert_eq!(Some(said.as_str()), case["description"].as_str(), "{what}");
        }
    }

    fn stack(states: &[(&str, &str)]) -> Stack {
        let layers: Vec<Value> = { states.iter().enumerate() }
            .map(|(at, (state, sha))| {
                let number = at + 1;
                json!({"number": number, "title": format!("Part {number}"), "state": state,
                    "headBranch": format!("part-{number}"), "headSha": sha})
            })
            .collect();
        Stack::read(&json!({"number": 3, "base": "main", "layers": layers})).expect("a stack")
    }

    #[test]
    fn the_question_names_what_is_left_as_it_is() {
        let stack = stack(&[("merged", "a"), ("open", "b"), ("open", "c")]);
        assert_eq!(
            stack.left_out(Act::Merge, 2).as_deref(),
            Some("Not merged, above #2: #3 Part 3.")
        );
        assert_eq!(stack.left_out(Act::Merge, 3), None);
        assert_eq!(
            stack.left_out(Act::Rebase, 3).as_deref(),
            Some("Already merged, not rebased: #1 Part 1.")
        );
        assert_eq!(
            title(Act::Merge, 1, "pull request"),
            "Merge 1 pull request?"
        );
        assert_eq!(
            title(Act::Arm, 2, "pull request"),
            "Auto-merge 2 pull requests?"
        );
    }

    #[test]
    fn each_layer_is_said_to_be_done_not_done_or_unknown() {
        let before = stack(&[("open", "aaaaaaaaa"), ("open", "bbbbbbbbb")]);
        let sent = Sent::new(&before, Act::Merge, 2);
        let after = stack(&[("merged", "aaaaaaaaa"), ("open", "bbbbbbbbb")]);
        assert_eq!(
            report(&sent, &Outcome::Unsure, Some(&after)),
            [
                "#1 Part 1: merged",
                "#2 Part 2: unknown: it may have been merged"
            ]
        );
        assert_eq!(
            report(&sent, &Outcome::Refused, Some(&before)),
            ["#1 Part 1: not merged", "#2 Part 2: not merged"]
        );
        assert_eq!(
            report(&sent, &Outcome::Taken, None)[0],
            "#1 Part 1: the host took the merge (the stack could not be read again)"
        );

        let sent = Sent::new(&before, Act::Rebase, 2);
        let moved = stack(&[("open", "ccccccccc"), ("open", "bbbbbbbbb")]);
        assert_eq!(
            report(&sent, &Outcome::Refused, Some(&moved)),
            [
                "#1 Part 1: has a new head, ccccccc",
                "#2 Part 2: not rebased"
            ]
        );
        assert_eq!(
            report(&sent, &Outcome::Taken, Some(&moved))[0],
            "#1 Part 1: rebased, now at ccccccc"
        );
        assert_eq!(
            report(&sent, &Outcome::Refused, None)[1],
            "#2 Part 2: unknown: it may have been done (the stack could not be read again)"
        );
        assert!(may_be_under_way(
            "The merge may still be running on GitHub. Check its status there."
        ));
    }
}
