//! Which pull request a thread's links stand for
//! (`source-control-core/shared/threadPullRequests.ts`), as far as settlement
//! needs it. A pull request is named by host, repository and number without
//! regard to case; upstream also reads each forge's own URL forms.

use std::collections::{HashMap, HashSet};

use talia_contracts::{
    PullRequestState, ThreadLinkedPullRequest, ThreadPullRequestLinkSource as Source,
};
use talia_model::PullRequestLink;
use talia_prims::datetime::{Zone, date_parse_in};
use talia_prims::js;

/// `Date.parse` of a timestamp a host wrote.
pub(crate) fn parse_ms(text: &str) -> Option<i64> {
    date_parse_in(text, &Zone::system())
}

/// The links a user sees; a dismissed stack member is not one
/// (`visibleThreadPullRequests`).
pub fn visible(links: &[PullRequestLink]) -> Vec<&PullRequestLink> {
    links
        .iter()
        .filter(|link| link.source != Source::StackDismissed)
        .collect()
}

pub(crate) fn key(host: &str, repository: &str, number: u64) -> String {
    format!(
        "{}/{}#{number}",
        js::to_lower_case(js::trim(host)),
        js::to_lower_case(js::trim(repository))
    )
}

pub(crate) fn link_key(link: &PullRequestLink) -> String {
    key(&link.host, &link.repository, link.number)
}

/// The key of the one link a thread stored before there was a list
/// (`legacyThreadPullRequestKey`).
pub(crate) fn linked_key(linked: &ThreadLinkedPullRequest) -> String {
    let host = hostname(&linked.url).unwrap_or_else(|| "unknown".to_owned());
    key(&host, &linked.repository, linked.number)
}

/// `new URL(url).hostname`, for the `https` addresses pull requests have.
fn hostname(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    };
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

pub(crate) fn is_open(link: &PullRequestLink) -> bool {
    link.snapshot
        .as_ref()
        .is_none_or(|snapshot| snapshot.state == PullRequestState::Open)
}

/// A pull request that landed on a branch before the one from that branch was
/// linked is not a layer on it (`landedBeforeLinked`).
fn landed_before_linked(link: &PullRequestLink, parent: &PullRequestLink) -> bool {
    let Some(snapshot) = &link.snapshot else {
        return false;
    };
    if snapshot.state == PullRequestState::Open {
        return false;
    }
    let landed = given(&snapshot.merged_at)
        .or_else(|| given(&snapshot.closed_at))
        .and_then(|at| parse_ms(at));
    match (landed, parse_ms(&parent.linked_at)) {
        (Some(landed), Some(linked)) => landed < linked,
        _ => false,
    }
}

pub(crate) fn given(value: &Option<Option<String>>) -> Option<&String> {
    value.as_ref()?.as_ref()
}

/// One stack or branch chain of a thread's pull requests, base first.
#[derive(Debug)]
pub struct Chain<'a> {
    /// The host says it is a stack; a derived chain follows the branches.
    pub native: bool,
    pub layers: Vec<&'a PullRequestLink>,
    /// How far above the base each layer is.
    pub depths: Vec<usize>,
}

pub(crate) fn chains(links: &[PullRequestLink]) -> Vec<Vec<&PullRequestLink>> {
    let resolved = resolve_chains(links).into_iter();
    resolved.map(|chain| chain.layers).collect()
}

/// The visible links grouped into stacks and branch chains
/// (`resolveThreadPullRequestChains`).
pub fn resolve_chains(links: &[PullRequestLink]) -> Vec<Chain<'_>> {
    let visible = visible(links);
    let mut chains: Vec<Chain<'_>> = Vec::new();
    let mut placed: HashSet<String> = HashSet::new();

    // Native stacks first, in the order their first member appears.
    let mut stacks: Vec<(String, Vec<&PullRequestLink>)> = Vec::new();
    for link in &visible {
        let Some(stack) = &link.stack else {
            continue;
        };
        let name = format!(
            "{}/{}#stack:{}",
            js::to_lower_case(js::trim(&link.host)),
            js::to_lower_case(js::trim(&link.repository)),
            stack.id.as_str()
        );
        match stacks.iter_mut().find(|(known, _)| *known == name) {
            Some((_, members)) => members.push(link),
            None => stacks.push((name, vec![link])),
        }
    }
    for (_, mut members) in stacks {
        // Saved snapshots can lag behind newer members of the same stack.
        let numbers: HashSet<u64> = members.iter().map(|member| member.number).collect();
        let layers_of = |member: &PullRequestLink| {
            member.stack.as_ref().map_or_else(Vec::new, |stack| {
                stack.layers.iter().map(|layer| layer.number).collect()
            })
        };
        let covered = |layers: &[u64]| layers.iter().filter(|n| numbers.contains(n)).count();
        let mut layers: Vec<u64> = layers_of(members[0]);
        let mut coverage = covered(&layers);
        for member in &members[1..] {
            let candidate = layers_of(member);
            let candidate_coverage = covered(&candidate);
            if candidate_coverage > coverage
                || (candidate_coverage == coverage && candidate.len() > layers.len())
            {
                layers = candidate;
                coverage = candidate_coverage;
            }
        }
        let order: HashMap<u64, usize> = layers.iter().enumerate().map(|(i, n)| (*n, i)).collect();
        members.sort_by_key(|member| order.get(&member.number).copied().unwrap_or(layers.len()));
        for member in &members {
            placed.insert(link_key(member));
        }
        chains.push(Chain {
            native: true,
            depths: (0..members.len()).collect(),
            layers: members,
        });
    }

    let remaining: Vec<&PullRequestLink> = visible
        .iter()
        .copied()
        .filter(|link| !placed.contains(&link_key(link)))
        .collect();
    let branch_key = |link: &PullRequestLink, branch: &str| {
        format!(
            "{}/{}:{branch}",
            js::to_lower_case(js::trim(&link.host)),
            js::to_lower_case(js::trim(&link.repository)),
        )
    };
    let mut heads: HashMap<String, Vec<&PullRequestLink>> = HashMap::new();
    for link in &remaining {
        if let Some(snapshot) = &link.snapshot {
            heads
                .entry(branch_key(link, snapshot.head_branch.as_str()))
                .or_default()
                .push(link);
        }
    }
    // A reopened branch keeps its closed or merged ones; its single open one is
    // the parent.
    let by_head: HashMap<String, Option<&PullRequestLink>> = heads
        .into_iter()
        .map(|(key, candidates)| {
            let pick: Vec<&PullRequestLink> = if candidates.len() == 1 {
                candidates
            } else {
                candidates
                    .into_iter()
                    .filter(|link| is_open(link))
                    .collect()
            };
            (key, (pick.len() == 1).then(|| pick[0]))
        })
        .collect();
    let parent_of = |link: &PullRequestLink| {
        let snapshot = link.snapshot.as_ref()?;
        let parent = by_head
            .get(&branch_key(link, snapshot.base_branch.as_str()))
            .copied()
            .flatten()?;
        (!std::ptr::eq(parent, link) && !landed_before_linked(link, parent)).then_some(parent)
    };
    let mut children: HashMap<String, Vec<&PullRequestLink>> = HashMap::new();
    for link in &remaining {
        if let Some(parent) = parent_of(link) {
            children.entry(link_key(parent)).or_default().push(link);
        }
    }
    for base in &remaining {
        if parent_of(base).is_some() {
            continue;
        }
        let mut layers = Vec::new();
        let mut depths = Vec::new();
        let mut pending = vec![(*base, 0)];
        while let Some((next, depth)) = pending.pop() {
            let key = link_key(next);
            // Two links with one identity would otherwise expand forever.
            if !placed.insert(key.clone()) {
                continue;
            }
            layers.push(next);
            depths.push(depth);
            if let Some(below) = children.get(&key) {
                pending.extend(below.iter().rev().map(|child| (*child, depth + 1)));
            }
        }
        if !layers.is_empty() {
            chains.push(Chain {
                native: false,
                layers,
                depths,
            });
        }
    }
    for link in &remaining {
        if !placed.contains(&link_key(link)) {
            chains.push(Chain {
                native: false,
                layers: vec![link],
                depths: vec![0],
            });
        }
    }
    chains
}
