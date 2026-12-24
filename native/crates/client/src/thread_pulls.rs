//! A thread's linked pull requests: what the shell says of each, the stacks they make and the
//! order they are listed in (`threadPullRequests.ts`), and what linking and unlinking send
//! (`threadPullRequestCompatibility.ts`). Reading what the user typed is [`input`].

pub mod identity;
pub mod input;
pub mod url;

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::commits::pulls;
use crate::time::{Millis, millis};

/// One of a thread's `pullRequests`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Link {
    pub host: String,
    pub repository: String,
    pub number: u64,
    pub url: String,
    pub source: String,
    pub linked_at: String,
    pub snapshot: Option<Snapshot>,
    pub stack: Option<Stack>,
    /// The agent is woken about it.
    #[serde(deserialize_with = "present")]
    pub watch: bool,
}

/// What the host last said of it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshot {
    pub title: String,
    pub state: String,
    pub is_draft: bool,
    pub head_branch: String,
    pub base_branch: String,
    pub updated_at: Option<String>,
    pub synced_at: Option<String>,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
    pub author: Option<pulls::Actor>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub review_decision: Option<String>,
    pub checks_state: Option<String>,
    pub mergeability: Option<String>,
}

/// A stack the host itself keeps.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Stack {
    pub id: String,
    pub number: u64,
    pub url: String,
    /// The branch the bottom layer goes into.
    pub base: String,
    /// Bottom to top.
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Layer {
    pub number: u64,
    pub head_branch: String,
    pub state: String,
}

fn present<'de, D: Deserializer<'de>>(from: D) -> Result<bool, D::Error> {
    Ok(Option::<serde::de::IgnoredAny>::deserialize(from)?.is_some())
}

impl From<&Link> for pulls::Link {
    fn from(link: &Link) -> Self {
        Self {
            host: Some(link.host.clone()).filter(|host| !host.is_empty()),
            repository: link.repository.clone(),
            number: link.number,
            url: link.url.clone(),
            source: link.source.clone(),
            linked_at: link.linked_at.clone(),
            snapshot: link.snapshot.as_ref().map(|one| pulls::Snapshot {
                title: one.title.clone(),
                state: one.state.clone(),
                is_draft: one.is_draft,
                updated_at: one.updated_at.clone(),
            }),
        }
    }
}

impl Link {
    /// The key in its one spelling (`normalizeThreadPullRequestKey`).
    #[must_use]
    pub fn key(&self) -> url::Key {
        url::key(&self.host, &self.repository, self.number, Some(&self.url))
    }

    fn open(&self) -> bool {
        self.snapshot
            .as_ref()
            .is_none_or(|snapshot| snapshot.state == "open")
    }

    fn updated_at(&self) -> Millis {
        let written = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.updated_at.as_deref());
        millis(written.unwrap_or(&self.linked_at)).unwrap_or(0)
    }

    /// The words of its title, else its repository's.
    #[must_use]
    pub fn title(&self) -> &str {
        match &self.snapshot {
            Some(snapshot) if !snapshot.title.is_empty() => &snapshot.title,
            _ => &self.repository,
        }
    }
}

/// A dismissed link is kept so that nothing brings it back (`visibleThreadPullRequests`).
pub fn visible(links: &[Link]) -> impl Iterator<Item = &Link> {
    links.iter().filter(|link| link.source != "stack-dismissed")
}

/// Pull requests that stand on one another.
#[derive(Debug)]
pub struct Chain<'a> {
    /// The host's own stack; else worked out from the branches.
    pub native: bool,
    pub layers: Vec<&'a Link>,
    /// One per layer: 0 for the base, its parent's and one above it.
    pub depths: Vec<usize>,
}

/// A pull request that landed on a branch before the one of that branch was linked is not a layer
/// on it.
fn landed_before_linked(link: &Link, parent: &Link) -> bool {
    let Some(snapshot) = &link.snapshot else {
        return false;
    };
    if snapshot.state == "open" {
        return false;
    }
    let landed = snapshot
        .merged_at
        .as_deref()
        .or(snapshot.closed_at.as_deref());
    match (landed.and_then(millis), millis(&parent.linked_at)) {
        (Some(landed), Some(linked)) => landed < linked,
        _ => false,
    }
}

/// `resolveThreadPullRequestChains`.
#[must_use]
pub fn chains(links: &[Link]) -> Vec<Chain<'_>> {
    let visible: Vec<&Link> = visible(links).collect();
    let keys: Vec<url::Key> = visible.iter().map(|link| link.key()).collect();
    let mut chains = Vec::new();
    let mut placed: HashSet<String> = HashSet::new();

    // In the order in which each stack is first met.
    let mut stacks: Vec<(String, Vec<usize>)> = Vec::new();
    for (at, link) in visible.iter().enumerate() {
        let Some(stack) = &link.stack else { continue };
        let key = &keys[at];
        let id = format!("{}/{}#stack:{}", key.host, key.repository, stack.id);
        match stacks.iter_mut().find(|(known, _)| *known == id) {
            Some((_, members)) => members.push(at),
            None => stacks.push((id, vec![at])),
        }
    }
    for (_, members) in stacks {
        // Saved snapshots can lag behind newer members of the same stack.
        let numbers: HashSet<u64> = members.iter().map(|&at| visible[at].number).collect();
        let layers_of = |at: usize| {
            let stack = visible[at].stack.as_ref();
            stack.map_or(&[][..], |stack| &stack.layers)
        };
        let coverage = |layers: &[Layer]| {
            let known = layers
                .iter()
                .filter(|layer| numbers.contains(&layer.number));
            known.count()
        };
        let mut layers = layers_of(members[0]);
        let mut covered = coverage(layers);
        for &at in &members[1..] {
            let candidate = layers_of(at);
            let better = coverage(candidate);
            if better > covered || (better == covered && candidate.len() > layers.len()) {
                (layers, covered) = (candidate, better);
            }
        }
        let order: HashMap<u64, usize> = layers
            .iter()
            .enumerate()
            .map(|(at, layer)| (layer.number, at))
            .collect();
        let mut members = members;
        members.sort_by_key(|&at| *order.get(&visible[at].number).unwrap_or(&layers.len()));
        placed.extend(members.iter().map(|&at| keys[at].to_string()));
        chains.push(Chain {
            native: true,
            depths: (0..members.len()).collect(),
            layers: members.iter().map(|&at| visible[at]).collect(),
        });
    }

    let remaining: Vec<usize> = (0..visible.len())
        .filter(|&at| !placed.contains(&keys[at].to_string()))
        .collect();
    let branch =
        |at: usize, name: &str| format!("{}/{}:{name}", keys[at].host, keys[at].repository);
    let mut heads: HashMap<String, Vec<usize>> = HashMap::new();
    for &at in &remaining {
        if let Some(snapshot) = &visible[at].snapshot {
            let head = branch(at, &snapshot.head_branch);
            heads.entry(head).or_default().push(at);
        }
    }
    // A reopened branch keeps its closed or merged ones; its single open one is the parent.
    let by_head: HashMap<String, usize> = heads
        .into_iter()
        .filter_map(|(head, candidates)| {
            let picked: Vec<usize> = if candidates.len() == 1 {
                candidates
            } else {
                candidates
                    .into_iter()
                    .filter(|&at| visible[at].open())
                    .collect()
            };
            (picked.len() == 1).then(|| (head, picked[0]))
        })
        .collect();
    let parent_of = |at: usize| {
        let snapshot = visible[at].snapshot.as_ref()?;
        let parent = *by_head.get(&branch(at, &snapshot.base_branch))?;
        (parent != at && !landed_before_linked(visible[at], visible[parent])).then_some(parent)
    };
    let mut children: HashMap<String, Vec<usize>> = HashMap::new();
    for &at in &remaining {
        if let Some(parent) = parent_of(at) {
            children
                .entry(keys[parent].to_string())
                .or_default()
                .push(at);
        }
    }
    for &base in &remaining {
        if parent_of(base).is_some() {
            continue;
        }
        let (mut layers, mut depths) = (Vec::new(), Vec::new());
        let mut pending = vec![(base, 0)];
        while let Some((at, depth)) = pending.pop() {
            // Two links with one identity would otherwise share a child list and expand forever.
            if !placed.insert(keys[at].to_string()) {
                continue;
            }
            layers.push(visible[at]);
            depths.push(depth);
            let below = children.get(&keys[at].to_string());
            let below = below.map_or(&[][..], Vec::as_slice);
            pending.extend(below.iter().rev().map(|&child| (child, depth + 1)));
        }
        if !layers.is_empty() {
            chains.push(Chain {
                native: false,
                layers,
                depths,
            });
        }
    }
    for &at in &remaining {
        if !placed.contains(&keys[at].to_string()) {
            chains.push(Chain {
                native: false,
                layers: vec![visible[at]],
                depths: vec![0],
            });
        }
    }
    chains
}

/// One row of the list.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
    pub link: &'a Link,
    pub depth: usize,
    /// Of the chain's bottom, the same for every row of it.
    chain: &'a Link,
    /// On the first row of a chain of more than one: whether it is the host's, and how many.
    pub stack: Option<(bool, usize)>,
}

impl Line<'_> {
    fn chain_key(&self) -> String {
        format!(
            "{}/{}#{}",
            self.chain.host, self.chain.repository, self.chain.number
        )
    }
}

fn flatten<'a>(chains: impl IntoIterator<Item = Chain<'a>>) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    for chain in chains {
        let size = chain.layers.len();
        let bottom = chain.layers[0];
        for (at, (link, depth)) in chain.layers.into_iter().zip(chain.depths).enumerate() {
            lines.push(Line {
                link,
                depth,
                chain: bottom,
                stack: (at == 0 && size > 1).then_some((chain.native, size)),
            });
        }
    }
    lines
}

/// The newest chain first (`pullRequestListLines`).
#[must_use]
pub fn lines(links: &[Link]) -> Vec<Line<'_>> {
    let mut chains = chains(links);
    // A stable sort, so that equals keep their order.
    chains.sort_by_key(|chain| {
        std::cmp::Reverse(chain.layers.iter().map(|link| link.updated_at()).max())
    });
    flatten(chains)
}

/// The order of the panel's list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    Ready,
    Blocked,
    #[default]
    Updated,
    Number,
}

impl Sort {
    pub const ALL: [Self; 4] = [Self::Ready, Self::Blocked, Self::Updated, Self::Number];

    /// Where the web app keeps the choice.
    pub const KEPT: &'static str = "t3code.linkedPullRequestsSort";

    /// As the web app keeps it.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Blocked => "blocked",
            Self::Updated => "updated",
            Self::Number => "number",
        }
    }

    /// The default for what was never chosen or is not one of them.
    #[must_use]
    pub fn of_id(id: Option<&str>) -> Self {
        let found = Self::ALL.into_iter().find(|sort| Some(sort.id()) == id);
        found.unwrap_or_default()
    }

    /// As the web app's menu names it.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Ready => "Merge readiness",
            Self::Blocked => "Blocked on me",
            Self::Updated => "Recently updated",
            Self::Number => "Number",
        }
    }
}

/// What of it needs its author first (`pullRequestAuthorPriority`).
fn needs_work(snapshot: Option<&Snapshot>) -> u64 {
    let Some(one) = snapshot else { return 4 };
    let approved = one.review_decision.as_deref() == Some("approved");
    let checks = one.checks_state.as_deref();
    if one.state != "open" {
        6
    } else if one.mergeability.as_deref() == Some("conflicting") {
        0
    } else if one.review_decision.as_deref() == Some("changes-requested") {
        1
    } else if checks == Some("failing") {
        2
    } else if one.is_draft {
        3
    } else if checks == Some("passing") && approved {
        5
    } else {
        4
    }
}

/// How near it is to merging (`pullRequestMergeReadinessTier`).
fn ready(snapshot: Option<&Snapshot>) -> u64 {
    let Some(one) = snapshot else { return 2 };
    let passing = one.checks_state.as_deref() == Some("passing");
    if one.mergeability.as_deref() == Some("conflicting") {
        4
    } else if one.state != "open" {
        3
    } else if one.is_draft {
        2
    } else if passing && one.review_decision.as_deref() == Some("approved") {
        0
    } else if passing {
        1
    } else {
        2
    }
}

/// The lines in the chosen order, a stack staying together (`sortPullRequestListLines`).
#[must_use]
pub fn sorted(links: &[Link], sort: Sort) -> Vec<Line<'_>> {
    let lines = lines(links);
    if sort == Sort::Updated {
        return lines;
    }
    let rank = |line: &Line<'_>| match sort {
        Sort::Number => line.link.number,
        Sort::Blocked => needs_work(line.link.snapshot.as_ref()),
        _ => ready(line.link.snapshot.as_ref()),
    };
    let mut stacks: Vec<Vec<Line<'_>>> = Vec::new();
    for line in lines {
        match stacks.last_mut() {
            Some(stack) if stack[0].chain_key() == line.chain_key() => stack.push(line),
            _ => stacks.push(vec![line]),
        }
    }
    stacks.sort_by_cached_key(|stack| {
        let repository = if sort == Sort::Number {
            format!("{}/{}", stack[0].link.host, stack[0].link.repository)
        } else {
            String::new()
        };
        // `<` of JavaScript compares UTF-16 units.
        let repository: Vec<u16> = repository.encode_utf16().collect();
        (repository, stack.iter().map(rank).min())
    });
    stacks.into_iter().flatten().collect()
}

/// What `thread.pull-request.link` sends for a pull request of this address, which [`url::parse`]
/// must read.
#[must_use]
pub fn link_command(thread: &str, url: &str) -> Option<Value> {
    let parsed = url::parse(url)?;
    let key = url::key(&parsed.host, &parsed.repository, parsed.number, Some(url));
    Some(json!({
        "type": "thread.pull-request.link", "threadId": thread,
        "host": key.host, "repository": key.repository, "number": key.number,
        "url": url, "source": "manual",
    }))
}

/// What the row's "Unlink from thread" sends.
#[must_use]
pub fn unlink_command(thread: &str, link: &Link) -> Value {
    json!({
        "type": "thread.pull-request.unlink", "threadId": thread,
        "host": link.host, "repository": link.repository, "number": link.number,
    })
}

#[cfg(test)]
mod tests;
