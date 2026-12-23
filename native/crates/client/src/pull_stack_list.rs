//! Stacks of pull requests on the page of all of them: which rows fold into one, and what that one
//! row says (`clusterPullRequestStacks`, `PullRequestStackGroup`).

use serde::Deserialize;

use crate::pull_list::{Entry, Label};

/// Where a row stands in its stack, as the list says it (`PullRequestStackMembership`).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Membership {
    pub number: u64,
    /// The lowest is 1.
    pub position: u64,
    /// How many layers the stack holds, shown or not.
    pub size: u64,
}

/// One thing the list draws.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item<'a> {
    Row(&'a Entry),
    /// Two or more shown layers of one stack, the lowest first.
    Stack {
        key: String,
        layers: Vec<&'a Entry>,
    },
}

/// The folded row of this entry's stack.
#[must_use]
pub fn key(entry: &Entry) -> Option<String> {
    let number = entry.stack.as_ref()?.number;
    Some(format!("{}:{}#stack{number}", entry.host, entry.repository))
}

/// The rows of one stack become one item where the first of them stood. A stack with one row
/// shown stays a plain row.
#[must_use]
pub fn cluster(entries: &[Entry]) -> Vec<Item<'_>> {
    let mut items = Vec::new();
    let mut placed = Vec::new();
    for entry in entries {
        let Some(key) = key(entry) else {
            items.push(Item::Row(entry));
            continue;
        };
        if placed.contains(&key) {
            continue;
        }
        let mut layers: Vec<&Entry> = { entries.iter() }
            .filter(|other| self::key(other).as_ref() == Some(&key))
            .collect();
        if layers.len() < 2 {
            items.push(Item::Row(entry));
            continue;
        }
        layers.sort_by_key(|layer| layer.stack.map_or(0, |stack| stack.position));
        placed.push(key.clone());
        items.push(Item::Stack { key, layers });
    }
    items
}

/// How far a layer is from merging, the worst lowest.
#[must_use]
pub fn rank(entry: &Entry) -> u8 {
    let review = entry.review_decision.as_deref();
    let checks = entry.checks_state.as_deref();
    match () {
        () if entry.state != "open" => 9,
        () if checks == Some("failing") => 0,
        () if entry.mergeability == "conflicting" => 1,
        () if review == Some("changes-requested") => 2,
        () if entry.is_draft => 8,
        () if checks == Some("pending") => 3,
        () if entry.viewer_review_requested => 4,
        () if review == Some("review-required") => 5,
        () => 6,
    }
}

/// A layer's node on the chain and the rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
    Merged,
    Closed,
    /// Drawn hollow.
    Draft,
    Stuck,
    Running,
    Fine,
}

#[must_use]
pub fn dot(entry: &Entry) -> Dot {
    match () {
        () if entry.state == "merged" => Dot::Merged,
        () if entry.state == "closed" => Dot::Closed,
        () if entry.is_draft => Dot::Draft,
        () => match rank(entry) {
            0..=2 => Dot::Stuck,
            3 => Dot::Running,
            _ => Dot::Fine,
        },
    }
}

/// One link of the folded row's chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// The layer at this place, the lowest being 0.
    Layer(usize),
    /// So many left out between two.
    Hidden(usize),
}

const CHAIN: usize = 4;

/// The layer that speaks for the stack: the first of the worst.
#[must_use]
pub fn worst(layers: &[&Entry]) -> usize {
    let mut worst = 0;
    for (at, layer) in layers.iter().enumerate() {
        if rank(layer) < rank(layers[worst]) {
            worst = at;
        }
    }
    worst
}

/// A long stack keeps its ends, and the layer holding it up, and says how many are between.
#[must_use]
pub fn chain(layers: &[&Entry]) -> Vec<Link> {
    if layers.len() <= CHAIN {
        return (0..layers.len()).map(Link::Layer).collect();
    }
    let worst = worst(layers);
    let kept =
        |at: usize| at == 0 || at == layers.len() - 1 || (at == worst && rank(layers[worst]) <= 2);
    let mut links = Vec::new();
    let mut hidden = 0;
    for at in 0..layers.len() {
        if !kept(at) {
            hidden += 1;
            continue;
        }
        if hidden > 0 {
            links.push(Link::Hidden(hidden));
        }
        hidden = 0;
        links.push(Link::Layer(at));
    }
    links
}

/// What the folded row says besides its chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folded {
    pub worst: usize,
    pub all_drafts: bool,
    /// Where one layer speaks for all of them, its number stands before its words.
    pub same_rank: bool,
    pub additions: u64,
    pub deletions: u64,
    pub updated_at: String,
    /// Each name once, in the order first seen.
    pub labels: Vec<Label>,
}

/// `layers` has at least one.
#[must_use]
pub fn folded(layers: &[&Entry]) -> Folded {
    let worst = worst(layers);
    let mut labels: Vec<Label> = Vec::new();
    for label in layers.iter().flat_map(|layer| &layer.labels) {
        match labels.iter_mut().find(|held| held.name == label.name) {
            Some(held) => *held = label.clone(),
            None => labels.push(label.clone()),
        }
    }
    let worst_rank = layers.get(worst).map(|layer| rank(layer));
    let latest = layers.iter().map(|layer| layer.updated_at.as_str()).max();
    Folded {
        worst,
        all_drafts: { layers.iter() }.all(|layer| layer.state == "open" && layer.is_draft),
        same_rank: { layers.iter() }.all(|layer| Some(rank(layer)) == worst_rank),
        additions: layers.iter().map(|layer| layer.additions).sum(),
        deletions: layers.iter().map(|layer| layer.deletions).sum(),
        updated_at: latest.unwrap_or_default().to_owned(),
        labels,
    }
}

/// What all drafts are called in one line.
#[must_use]
pub fn drafts(count: usize) -> String {
    match count {
        2 => "Both drafts".to_owned(),
        count => format!("All {count} drafts"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn rows_fold_into_stacks_as_the_web_folds_them() {
        let text = include_str!("../tests/upstream/expected/pull_stack_list.json");
        let cases: Vec<Value> = serde_json::from_str(text).expect("cases");
        for (at, case) in cases.iter().enumerate() {
            let entries: Vec<Entry> =
                serde_json::from_value(case["entries"].clone()).expect("entries");
            let items: Vec<Value> = cluster(&entries)
                .into_iter()
                .map(|item| match item {
                    Item::Row(entry) => json!({ "row": entry.number }),
                    Item::Stack { layers, .. } => {
                        let folded = folded(&layers);
                        let chain: Vec<Value> = chain(&layers)
                            .into_iter()
                            .map(|link| match link {
                                Link::Layer(at) => json!({ "layer": at }),
                                Link::Hidden(count) => json!({ "hidden": count }),
                            })
                            .collect();
                        json!({
                            "layers": layers.iter().map(|one| one.number).collect::<Vec<_>>(),
                            "ranks": layers.iter().map(|one| rank(one)).collect::<Vec<_>>(),
                            "dots": layers
                                .iter()
                                .map(|one| format!("{:?}", dot(one)))
                                .collect::<Vec<_>>(),
                            "worst": folded.worst,
                            "chain": chain,
                            "allDrafts": folded.all_drafts,
                            "sameRank": folded.same_rank,
                        })
                    }
                })
                .collect();
            assert_eq!(Value::Array(items), case["items"], "case {at}");
        }
    }
}
