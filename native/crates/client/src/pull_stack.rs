//! Stacks in the list of pull requests: the rows of one stack folded into one, what the folded row
//! says, and the layers its host answers (`clusterPullRequestStacks`, `PullRequestStackGroup`).

use std::collections::HashMap;

use serde::Deserialize;

use crate::lenient;
use crate::pull_list::Entry;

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
}
