//! A stack of pull requests as a whole: what a merge, auto-merge or rebase through it touches,
//! what the question before it says, what is sent and what became of each layer
//! (`PullRequestStackMenu`, `pullRequestStackMergeScope`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::Store;
use crate::unsent::write_private;

/// What `pullRequests.stack` answers.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Stack {
    /// Which stack it is, whichever of its pull requests or projects it is read through.
    pub url: String,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

/// Whether a server's words leave it open that the merge or a rebase's push is under way or
/// done: it was sent, and its end is not known.
#[must_use]
pub fn may_be_under_way(words: &str) -> bool {
    words.contains("running on GitHub") || words.contains("Whether that push arrived is not known")
}

/// The layers a stopped rebase says it pushed.
#[must_use]
pub fn pushed(words: &str) -> Vec<u64> {
    let list = words.split_once("Pushed: ").map_or("", |(_, rest)| rest);
    let list = list.split('.').next().unwrap_or_default();
    { list.split(", ") }
        .filter_map(|one| one.strip_prefix('#')?.parse().ok())
        .collect()
}

/// The layer the words of a stop name.
#[must_use]
pub fn stopped_at(words: &str) -> Option<u64> {
    let (_, rest) = words.split_once("PR #")?;
    rest.split(|one: char| !one.is_ascii_digit())
        .next()?
        .parse()
        .ok()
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

/// What was sent, for saying afterwards what became of each layer, and for keeping every pull
/// request of the stack out of reach while that is not known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub act: Act,
    pub number: u64,
    pub host: String,
    pub repository: String,
    /// Every pull request of the stack, touched or not.
    pub members: Vec<u64>,
    /// Number, the head that was sent, its name.
    pub layers: Vec<(u64, String, String)>,
}

impl Sent {
    #[must_use]
    pub fn new(stack: &Stack, act: Act, number: u64, host: &str, repository: &str) -> Self {
        let layers = { stack.touched(act, number).into_iter() }
            .map(|layer| {
                let head = layer.head_sha.clone().unwrap_or_default();
                (layer.number, head, layer.name().to_owned())
            })
            .collect();
        Self {
            act,
            number,
            host: host.to_owned(),
            repository: repository.to_owned(),
            members: stack.layers.iter().map(|layer| layer.number).collect(),
            layers,
        }
    }

    /// Whether a pull request is one of the stack it was sent for.
    #[must_use]
    pub fn covers(&self, host: Option<&str>, repository: &str, number: u64) -> bool {
        let same = |one: &str, other: &str| one.eq_ignore_ascii_case(other);
        host.is_none_or(|host| self.host.is_empty() || same(&self.host, host))
            && same(&self.repository, repository)
            && self.members.contains(&number)
    }

    /// Whether the stack as read shows all of it done, which leaves nothing unknown.
    #[must_use]
    pub fn done_in(&self, now: &Stack) -> bool {
        { self.layers.iter() }.all(|(number, head, _)| {
            let layer = now.layers.iter().find(|layer| layer.number == *number);
            layer.is_some_and(|layer| match self.act {
                Act::Rebase => layer.head_sha.as_ref().is_some_and(|now| now != head),
                _ => layer.state == "merged",
            })
        })
    }
}

const SENT: &str = "pull-stacks.json";

/// One server's requests whose end is not known, by the stack's address.
pub type Unsettled = BTreeMap<String, Sent>;

impl Store {
    fn all_stacks_sent(&self) -> BTreeMap<String, Unsettled> {
        let text = std::fs::read_to_string(self.folder().join(SENT));
        text.ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// What was sent to this server's stacks and is not known to have ended.
    #[must_use]
    pub fn stacks_sent(&self, environment: &str) -> Unsettled {
        self.all_stacks_sent()
            .remove(environment)
            .unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_stacks_sent(&self, environment: &str, sent: &Unsettled) -> std::io::Result<()> {
        let mut all = self.all_stacks_sent();
        all.insert(environment.to_owned(), sent.clone());
        all.retain(|_, sent| !sent.is_empty());
        let bytes = serde_json::to_vec(&all).map_err(std::io::Error::other)?;
        write_private(self.folder(), SENT, &bytes)
    }
}

/// One line for each layer that was sent: its number and what became of it. `now`: the stack as
/// it was read after the answer, where it could be read. `failed`: reading it again did not work,
/// as against still going on.
#[must_use]
pub fn report(sent: &Sent, outcome: &Outcome, now: Option<&Stack>, failed: bool) -> Vec<String> {
    { sent.layers.iter() }
        .map(|(number, head, name)| {
            let layer = now.and_then(|now| now.layers.iter().find(|one| one.number == *number));
            let unread = match now {
                Some(_) => "",
                None if failed => " (the stack could not be read again)",
                None => " (reading the stack again)",
            };
            let said = became(sent.act, outcome, head, unread, layer);
            format!("#{number} {name}: {said}")
        })
        .collect()
}

fn became(act: Act, outcome: &Outcome, head: &str, unread: &str, layer: Option<&Layer>) -> String {
    use Outcome::{Refused, Taken, Unsure};
    let read = unread.is_empty();
    if layer.is_some_and(|layer| layer.state == "merged") {
        return "merged".to_owned();
    }
    if read && layer.is_none() {
        return "no longer in the stack; look at it".to_owned();
    }
    let moved = layer
        .and_then(|layer| layer.head_sha.as_deref())
        .filter(|now| *now != head);
    let said = match (act, outcome) {
        (Act::Merge, Taken) if read => "not merged yet; it may be in the merge queue",
        (Act::Merge, Taken) => "the host took the merge",
        (Act::Merge, Refused) if read => "not merged",
        // What was not read is not said to be untouched.
        (Act::Merge, Refused | Unsure) => "unknown: it may have been merged",
        (Act::Arm, Taken) => "set to merge once ready",
        (Act::Arm, Refused) if read => "auto-merge not switched on",
        (Act::Arm, Refused | Unsure) => "unknown: it may have been done",
        (Act::Rebase, _) => {
            return match (moved, outcome) {
                (Some(now), Taken) => format!("rebased, now at {}", short(now)),
                (Some(now), _) => format!("has a new head, {}", short(now)),
                (None, Taken) => match read {
                    // The host's answer may lag behind the push.
                    true => "no new head seen yet".to_owned(),
                    false => format!("the host took the rebase{unread}"),
                },
                // A rebase stops part of the way: what was not read may have been done.
                (None, Refused) if read => "no new head seen yet".to_owned(),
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
        let sent = Sent::new(&before, Act::Merge, 2, "github.com", "keeper/lamp");
        let after = stack(&[("merged", "aaaaaaaaa"), ("open", "bbbbbbbbb")]);
        assert_eq!(
            report(&sent, &Outcome::Unsure, Some(&after), false),
            [
                "#1 Part 1: merged",
                "#2 Part 2: unknown: it may have been merged"
            ]
        );
        assert_eq!(
            report(&sent, &Outcome::Refused, Some(&before), false),
            ["#1 Part 1: not merged", "#2 Part 2: not merged"]
        );
        assert_eq!(
            report(&sent, &Outcome::Taken, None, true)[0],
            "#1 Part 1: the host took the merge (the stack could not be read again)"
        );

        let sent = Sent::new(&before, Act::Rebase, 2, "github.com", "keeper/lamp");
        let moved = stack(&[("open", "ccccccccc"), ("open", "bbbbbbbbb")]);
        assert_eq!(
            report(&sent, &Outcome::Refused, Some(&moved), false),
            [
                "#1 Part 1: has a new head, ccccccc",
                "#2 Part 2: no new head seen yet"
            ]
        );
        assert_eq!(
            report(&sent, &Outcome::Taken, Some(&moved), false)[0],
            "#1 Part 1: rebased, now at ccccccc"
        );
        assert_eq!(
            report(&sent, &Outcome::Refused, None, true)[1],
            "#2 Part 2: unknown: it may have been done (the stack could not be read again)"
        );
        assert!(sent.covers(Some("GitHub.com"), "Keeper/Lamp", 1));
        assert!(!sent.covers(None, "keeper/lamp", 3));
        assert!(!sent.done_in(&before));
        assert!(may_be_under_way(
            "The merge may still be running on GitHub. Check its status there."
        ));
        let stop = "Stack rebase stopped at PR #45 while pushing. 1 layers were rebased. Whether \
                    that push arrived is not known; look at its branch on GitHub. Pushed: #43, #44.";
        assert!(may_be_under_way(stop));
        assert_eq!(pushed(stop), [43, 44]);
        assert_eq!(stopped_at(stop), Some(45));
        assert!(pushed("No branch was moved.").is_empty());
    }
}
