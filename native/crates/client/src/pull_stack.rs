//! Stacks in the list of pull requests: the rows of one stack folded into one, what the folded row
//! says, and the layers its host answers (`clusterPullRequestStacks`, `PullRequestStackGroup`).

use std::cmp::Reverse;
use std::collections::HashMap;

use serde::Deserialize;

use crate::lenient;
use crate::pull_list::Entry;
use crate::thread_pulls;
use crate::time::{Millis, millis};

/// A chain with more layers than this names only some of them.
const CHAIN_LIMIT: usize = 4;

/// What the list shows under a heading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item<'a> {
    Row(&'a Entry),
    /// Two or more layers of one stack, the bottom one first.
    Stack {
        key: String,
        layers: Vec<&'a Entry>,
    },
}

/// Which stack it is a layer of.
#[must_use]
pub fn key_of(entry: &Entry) -> Option<String> {
    let number = entry.stack?.number;
    Some(format!("{}:{}#stack{number}", entry.host, entry.repository))
}

/// The rows of one stack are one item, where the first of them was. A layer whose stack has no
/// other row here stays a row.
#[must_use]
pub fn folded(entries: &[Entry]) -> Vec<Item<'_>> {
    let mut stacks: HashMap<String, Vec<&Entry>> = HashMap::new();
    for entry in entries {
        if let Some(key) = key_of(entry) {
            stacks.entry(key).or_default().push(entry);
        }
    }
    stacks.retain(|_, layers| layers.len() > 1);
    let mut placed = Vec::new();
    let mut items = Vec::new();
    for entry in entries {
        let key = key_of(entry).unwrap_or_default();
        if let Some(mut layers) = stacks.remove(&key) {
            layers.sort_by_key(|layer| layer.stack.map(|stack| stack.position));
            placed.push(key.clone());
            items.push(Item::Stack { key, layers });
        } else if !placed.contains(&key) {
            items.push(Item::Row(entry));
        }
    }
    items
}

/// How far it is from being merged, the farthest first.
#[must_use]
pub fn rank(entry: &Entry) -> u8 {
    let checks = entry.checks_state.as_deref();
    let review = entry.review_decision.as_deref();
    if entry.state != "open" {
        9
    } else if checks == Some("failing") {
        0
    } else if entry.mergeability == "conflicting" {
        1
    } else if review == Some("changes-requested") {
        2
    } else if entry.is_draft {
        8
    } else if checks == Some("pending") {
        3
    } else if entry.viewer_review_requested {
        4
    } else if review == Some("review-required") {
        5
    } else {
        6
    }
}

/// Whether this layer holds up those above it.
#[must_use]
pub fn blocks(entry: &Entry) -> bool {
    rank(entry) <= 2
}

/// The layer the folded row speaks for: the farthest from being merged, the lowest of equals.
#[must_use]
pub fn worst<'a>(layers: &[&'a Entry]) -> Option<&'a Entry> {
    layers.iter().copied().min_by_key(|layer| rank(layer))
}

/// A link of the chain in the folded row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link<'a> {
    Layer(&'a Entry),
    /// So many layers that are not named.
    More(usize),
}

/// A long stack keeps its ends and the layer that holds it up.
#[must_use]
pub fn chain<'a>(layers: &[&'a Entry]) -> Vec<Link<'a>> {
    let short = layers.len() <= CHAIN_LIMIT;
    let holding = worst(layers).filter(|worst| blocks(worst));
    let mut links = Vec::new();
    let mut hidden = 0;
    for (index, &layer) in layers.iter().enumerate() {
        let end = index == 0 || index + 1 == layers.len();
        if !short && !end && holding.is_none_or(|held| held.number != layer.number) {
            hidden += 1;
            continue;
        }
        if hidden > 0 {
            links.push(Link::More(hidden));
            hidden = 0;
        }
        links.push(Link::Layer(layer));
    }
    links
}

/// One pull request of a stack as its host answers it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Layer {
    pub number: u64,
    pub title: Option<String>,
    pub is_draft: bool,
    pub head_branch: String,
    pub state: String,
}

impl Layer {
    /// Its title, or its branch where the host gave none.
    #[must_use]
    pub fn name(&self) -> &str {
        let title = self.title.as_deref().filter(|title| !title.is_empty());
        title.unwrap_or(&self.head_branch)
    }
}

/// The answer of `pullRequests.stack` (`PullRequestStack`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Stack {
    pub number: u64,
    /// The branch the bottom layer goes into.
    pub base: String,
    /// The bottom one first.
    #[serde(deserialize_with = "lenient::rows")]
    pub layers: Vec<Layer>,
}

/// The stack of a pull request as the links of the threads keep it, which is shown until its host
/// answers (`savedPullRequestStack`): the newest link that knows of the pull request says it, also
/// that there is none.
#[must_use]
pub fn saved<'a>(
    links: impl Iterator<Item = &'a thread_pulls::Link>,
    host: &str,
    repository: &str,
    number: u64,
) -> Option<Stack> {
    let same = |one: &str, other: &str| one.to_lowercase() == other.to_lowercase();
    let matches: Vec<_> = links
        .filter(|link| {
            link.source != "stack-dismissed"
                && same(&link.host, host)
                && same(&link.repository, repository)
        })
        .collect();
    let has = |stack: &thread_pulls::Stack, number| {
        let mut layers = stack.layers.iter();
        layers.any(|layer| layer.number == number)
    };
    let newest = matches
        .iter()
        .filter(|link| {
            link.number == number || link.stack.as_ref().is_some_and(|stack| has(stack, number))
        })
        .min_by_key(|link| Reverse(noted(link)))?;
    let stack = newest.stack.as_ref().filter(|stack| has(stack, number))?;
    let layers = stack.layers.iter().map(|layer| {
        let snapshot = matches
            .iter()
            .filter(|link| link.number == layer.number)
            .min_by_key(|link| Reverse(noted(link)))
            .and_then(|link| link.snapshot.as_ref());
        Layer {
            number: layer.number,
            title: snapshot.map(|snapshot| snapshot.title.clone()),
            is_draft: snapshot.is_some_and(|snapshot| snapshot.is_draft),
            head_branch: layer.head_branch.clone(),
            state: layer.state.clone(),
        }
    });
    Some(Stack {
        number: stack.number,
        base: stack.base.clone(),
        layers: layers.collect(),
    })
}

/// When a link was last heard of from its host.
fn noted(link: &thread_pulls::Link) -> Millis {
    let synced = { link.snapshot.as_ref() }.and_then(|snapshot| snapshot.synced_at.as_deref());
    millis(synced.unwrap_or(&link.linked_at)).unwrap_or(0)
}

/// Why what is shown of a stack may not be how it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// The host was asked and did not answer.
    Stale,
    /// The host has not answered yet.
    Refreshing,
}

impl Doubt {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Stale => "Stack data may be stale. We couldn’t refresh it.",
            Self::Refreshing => "Refreshing stack… Showing saved data.",
        }
    }
}

/// What is shown of a stack, and the doubt about it (`pullRequestStackView`). `answered` is the
/// host's last answer, which may be that there is no stack; `failed`: it refused since.
#[must_use]
pub fn shown(
    answered: Option<&Option<Stack>>,
    failed: bool,
    loading: bool,
    saved: impl FnOnce() -> Option<Stack>,
) -> Option<(Stack, Option<Doubt>)> {
    let success = answered.is_some() && !failed;
    let known = answered.cloned().flatten();
    let stack = if success {
        known?
    } else {
        known.or_else(saved)?
    };
    let doubt = if failed {
        Some(Doubt::Stale)
    } else {
        (!success || loading).then_some(Doubt::Refreshing)
    };
    Some((stack, doubt))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// What the web app's own code says (`tests/upstream/pull_list.mjs`).
    #[test]
    fn stacks_fold_as_the_web_app_folds_them() {
        let text = include_str!("../tests/upstream/expected/pull_list.json");
        let web: Value = serde_json::from_str(text).unwrap();
        let cases = web["stacks"].as_array().unwrap();
        assert!(cases.len() > 5);
        for case in cases {
            let rows: Vec<Entry> = serde_json::from_value(case["rows"].clone()).unwrap();
            let ranks: Vec<u8> = rows.iter().map(rank).collect();
            assert_eq!(json!(ranks), case["ranks"]);
            let folded = folded(&rows);
            let items: Vec<Value> = { folded.iter() }
                .map(|item| match item {
                    Item::Row(entry) => json!({"row": entry.number}),
                    Item::Stack { layers, .. } => {
                        let numbers: Vec<u64> = layers.iter().map(|one| one.number).collect();
                        let links = chain(layers);
                        let links: Vec<Value> = { links.iter() }
                            .map(|link| match link {
                                Link::Layer(layer) => json!({"number": layer.number}),
                                Link::More(hidden) => json!({"hidden": hidden}),
                            })
                            .collect();
                        json!({"layers": numbers, "worst": worst(layers).unwrap().number,
                            "chain": links})
                    }
                })
                .collect();
            assert_eq!(json!(items), case["items"]);
        }
    }

    fn written(stack: &Stack) -> Value {
        let layers: Vec<Value> = { stack.layers.iter() }
            .map(|layer| {
                json!([
                    layer.number,
                    layer.name(),
                    layer.is_draft,
                    layer.head_branch,
                    layer.state
                ])
            })
            .collect();
        json!({"number": stack.number, "base": stack.base, "layers": layers})
    }

    #[test]
    fn a_stack_is_known_from_the_links_as_in_the_web_app() {
        let text = include_str!("../tests/upstream/expected/pull_list.json");
        let web: Value = serde_json::from_str(text).unwrap();
        let cases = web["saved"].as_array().unwrap();
        assert!(cases.len() > 60);
        for case in cases {
            let links: Vec<thread_pulls::Link> =
                serde_json::from_value(case["links"].clone()).unwrap();
            let of = |field: &str| case[field].as_str().unwrap();
            let number = case["number"].as_u64().unwrap();
            let found = saved(links.iter(), of("host"), of("repository"), number);
            assert_eq!(json!(found.as_ref().map(written)), case["found"], "{case}");
        }
        let views = web["views"].as_array().unwrap();
        assert!(views.len() > 10);
        for case in views {
            let stack = |number: u64| Stack {
                number,
                ..Stack::default()
            };
            let answered = match &case["answered"] {
                Value::String(_) => None,
                answer => Some(answer.as_u64().map(stack)),
            };
            let flag = |field: &str| case[field].as_bool().unwrap();
            let kept = case["saved"].as_u64().map(stack);
            let view = shown(answered.as_ref(), flag("failed"), flag("loading"), || kept);
            let number = view.as_ref().map(|(stack, _)| stack.number);
            let doubt = view
                .as_ref()
                .and_then(|(_, doubt)| *doubt)
                .map(Doubt::words);
            assert_eq!(json!([number, doubt]), case["view"], "{case}");
        }
    }
}
