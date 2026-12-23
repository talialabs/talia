//! The pull request and the issues a row names (`ThreadPullRequestBadgeControl`,
//! `ThreadLinkedIssueBadgeControl`, and the rules of `source-control-core`'s
//! `threadPullRequests`). The server is taken to keep several links per thread, which talia's does.

use serde_json::Value;

use crate::commits::pulls::{Link, Linked, reference};
use crate::issues::IssueState;
use crate::time::millis;

/// Asks the host how one pull request stands.
pub const SUMMARY: &str = "pullRequests.summary";

/// How old an answer of [`SUMMARY`] may be before it is asked for again. A merged one is final.
pub const SUMMARY_EVERY: i64 = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum State {
    Open,
    Draft,
    Closed,
    Merged,
}

impl State {
    #[must_use]
    pub fn of(state: &str, draft: bool) -> Self {
        match state {
            "merged" => Self::Merged,
            "closed" => Self::Closed,
            _ if draft => Self::Draft,
            _ => Self::Open,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Closed => "closed",
            Self::Merged => "merged",
        }
    }
}

/// How the host says one pull request stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub state: State,
    pub title: String,
}

impl Summary {
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        let draft = answer["isDraft"].as_bool().unwrap_or(false);
        Some(Self {
            state: State::of(answer["state"].as_str()?, draft),
            title: answer["title"].as_str().unwrap_or_default().to_owned(),
        })
    }
}

/// One pull request, as far as a row has to know it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub host: Option<String>,
    pub repository: String,
    pub number: u64,
    pub url: String,
}

impl Target {
    /// The payload of [`SUMMARY`], for a thread of the project `project`.
    #[must_use]
    pub fn payload(&self, project: &str) -> Value {
        reference(project, &self.repository, self.number, self.host.as_deref())
    }

    /// `MR` on GitLab, `PR` elsewhere.
    fn term(&self) -> &'static str {
        if self.url.contains("/-/merge_requests/") {
            "MR"
        } else {
            "PR"
        }
    }
}

/// What the thread itself says of its pull requests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pulls {
    /// The current one of its links.
    pub current: Option<(Target, Option<Summary>)>,
    /// With no link, the one of its branch, of which only the host can say how it stands.
    pub branch: Option<Target>,
    /// How many links it shows.
    links: usize,
    /// They are the layers of one stack.
    stack: bool,
    /// The state of all of them together.
    all: Option<State>,
}

/// The badge of a row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Badge {
    /// None while nobody has said.
    pub state: Option<State>,
    pub stack: bool,
    pub text: String,
    /// What a screen reader is told.
    pub label: String,
    /// The one a press opens.
    pub target: Target,
    /// It stands for several, so the web app's press opens their list.
    pub several: bool,
}

impl Pulls {
    #[must_use]
    pub fn of(links: &[Link], branch: Option<&Linked>) -> Self {
        let visible: Vec<&Link> = { links.iter() }
            .filter(|link| link.source != "stack-dismissed")
            .collect();
        if visible.is_empty() {
            return Self {
                branch: branch.map(|found| Target {
                    host: host_of(&found.url),
                    repository: found.repository.clone(),
                    number: found.number,
                    url: found.url.clone(),
                }),
                ..Self::default()
            };
        }
        let chains = chains(&visible);
        let current = current(&visible, &chains).map(|link| {
            let target = Target {
                host: link.host.clone(),
                repository: link.repository.clone(),
                number: link.number,
                url: link.url.clone(),
            };
            let summary = link.snapshot.as_ref().map(|snapshot| Summary {
                state: State::of(&snapshot.state, snapshot.is_draft),
                title: snapshot.title.clone(),
            });
            (target, summary)
        });
        // A link without a snapshot counts as open, and not as a draft.
        let states = || {
            visible.iter().map(|link| match &link.snapshot {
                Some(snapshot) => State::of(&snapshot.state, snapshot.is_draft),
                None => State::Open,
            })
        };
        let all = if states().all(|state| state == State::Draft) {
            State::Draft
        } else if states().any(|state| matches!(state, State::Open | State::Draft)) {
            State::Open
        } else if states().all(|state| state == State::Merged) {
            State::Merged
        } else {
            State::Closed
        };
        Self {
            current,
            branch: None,
            links: visible.len(),
            stack: visible.len() > 1 && chains.len() == 1,
            all: Some(all),
        }
    }

    /// The badge, with what the host answered about [`Pulls::branch`].
    #[must_use]
    pub fn badge(&self, answered: Option<&Summary>) -> Option<Badge> {
        let (target, summary) = match &self.current {
            Some((target, summary)) => (target, summary.as_ref()),
            None => (self.branch.as_ref()?, Some(answered?)),
        };
        let (term, number) = (target.term(), target.number);
        let tooltip = match summary {
            Some(summary) => {
                let state = match summary.state {
                    State::Open => "Open",
                    State::Draft => "Draft",
                    State::Closed => "Closed",
                    State::Merged => "Merged",
                };
                format!("{term} #{number} - {state}: {}", summary.title)
            }
            None => format!("{term} #{number}, status pending"),
        };
        let others = self.links.saturating_sub(1);
        let all = self.all.filter(|_| others > 0);
        let (state, text, label) = match all {
            Some(all) if self.stack => {
                let what = if term == "MR" { "merge" } else { "pull" };
                let label = format!("Stack of {} {what} requests, {}", self.links, all.word());
                (Some(all), self.links.to_string(), label)
            }
            Some(all) => {
                let label = format!(
                    "{tooltip}, and {others} more linked; overall {}",
                    all.word()
                );
                (Some(all), format!("+{}", self.links), label)
            }
            None => (summary.map(|one| one.state), number.to_string(), tooltip),
        };
        Some(Badge {
            state,
            stack: all.is_some() && self.stack,
            text,
            label,
            target: target.clone(),
            several: all.is_some(),
        })
    }
}

/// The host of an `https://host/…` address.
fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split('/').next()?;
    (!host.is_empty()).then(|| host.to_owned())
}

/// Which repository of which host a link is in.
fn repository(link: &Link) -> (String, String) {
    let host = link.host.clone().or_else(|| host_of(&link.url));
    (
        host.unwrap_or_default().to_lowercase(),
        link.repository.to_lowercase(),
    )
}

fn open(link: &Link) -> bool {
    link.snapshot
        .as_ref()
        .is_none_or(|snapshot| snapshot.state == "open")
}

/// A chain of layers: the index of each in the links, and how far from the base it is.
type Chain = Vec<(usize, usize)>;

/// `resolveThreadPullRequestChains`: the stacks the host names, then those that the branches say.
fn chains(links: &[&Link]) -> Vec<Chain> {
    let mut chains: Vec<Chain> = Vec::new();
    let mut placed = vec![false; links.len()];
    let mut native: Vec<((String, String), &str, Vec<usize>)> = Vec::new();
    for (index, link) in links.iter().enumerate() {
        let Some(stack) = &link.stack else { continue };
        let at = repository(link);
        match native
            .iter_mut()
            .find(|one| one.0 == at && one.1 == stack.id)
        {
            Some(one) => one.2.push(index),
            None => native.push((at, &stack.id, vec![index])),
        }
    }
    for (_, _, mut members) in native {
        // Saved snapshots can lag behind newer members of the same stack.
        let layers_of = |index: usize| {
            let stack = links.get(index).and_then(|link| link.stack.as_ref());
            stack.map_or(&[][..], |stack| &stack.layers[..])
        };
        let covered = |index: usize| {
            let numbers = |number: u64| {
                (members.iter()).any(|&m| links.get(m).is_some_and(|l| l.number == number))
            };
            let layers = layers_of(index);
            let covered = layers.iter().filter(|layer| numbers(layer.number)).count();
            (covered, layers.len())
        };
        let mut best = members.first().copied().unwrap_or_default();
        for &member in &members {
            if covered(member) > covered(best) {
                best = member;
            }
        }
        let order = layers_of(best);
        members.sort_by_key(|&member| {
            let number = links.get(member).map(|link| link.number);
            (order.iter())
                .position(|layer| Some(layer.number) == number)
                .unwrap_or(order.len())
        });
        for &member in &members {
            if let Some(placed) = placed.get_mut(member) {
                *placed = true;
            }
        }
        chains.push(members.into_iter().zip(0..).collect());
    }
    let taken = |placed: &[bool], index: usize| placed.get(index).copied().unwrap_or(true);
    let remaining: Vec<usize> = (0..links.len())
        .filter(|&index| !taken(&placed, index))
        .collect();
    // The one pull request whose head is `branch`; of several the open one, if only one is.
    let at_head = |of: &Link, branch: &str| {
        let heads: Vec<usize> = { remaining.iter().copied() }
            .filter(|&index| {
                links.get(index).is_some_and(|link| {
                    let head = link.snapshot.as_ref().map(|s| s.head_branch.as_str());
                    head == Some(branch) && repository(link) == repository(of)
                })
            })
            .collect();
        let pick: Vec<usize> = if heads.len() == 1 {
            heads
        } else {
            { heads.into_iter() }
                .filter(|&index| links.get(index).is_some_and(|link| open(link)))
                .collect()
        };
        (pick.len() == 1).then(|| pick.first().copied()).flatten()
    };
    let parent = |index: usize| {
        let link = *links.get(index)?;
        let snapshot = link.snapshot.as_ref()?;
        let parent = at_head(link, &snapshot.base_branch).filter(|&found| found != index)?;
        // One that landed on a branch before that branch's pull request was linked is no layer.
        let landed = (snapshot.merged_at.as_deref()).or(snapshot.closed_at.as_deref());
        let before = !open(link)
            && matches!(
                (landed.and_then(millis), links.get(parent).and_then(|p| millis(&p.linked_at))),
                (Some(landed), Some(linked)) if landed < linked
            );
        (!before).then_some(parent)
    };
    let parents: Vec<Option<usize>> = (0..links.len()).map(parent).collect();
    let parent_of = |index: usize| parents.get(index).copied().flatten();
    for &base in &remaining {
        if parent_of(base).is_some() {
            continue;
        }
        let mut chain = Chain::new();
        let mut pending = vec![(base, 0)];
        while let Some((index, depth)) = pending.pop() {
            match placed.get_mut(index) {
                Some(done) if !*done => *done = true,
                _ => continue,
            }
            chain.push((index, depth));
            let above = remaining.iter().rev().copied();
            pending.extend(
                above
                    .filter(|&child| parent_of(child) == Some(index))
                    .map(|child| (child, depth + 1)),
            );
        }
        if !chain.is_empty() {
            chains.push(chain);
        }
    }
    // Branches that point at each other have no base.
    for index in remaining {
        if !taken(&placed, index) {
            chains.push(vec![(index, 0)]);
        }
    }
    chains
}

/// `resolveThreadCurrentPullRequestLink`.
fn current<'a>(links: &[&'a Link], chains: &[Chain]) -> Option<&'a Link> {
    let at = |index: usize| links.get(index).copied();
    let opened = links.iter().filter(|link| open(link)).count();
    if opened == 1 {
        return links.iter().copied().find(|link| open(link));
    }
    let from_top = |chain: &Chain| {
        let mut layers: Vec<(usize, usize, usize)> = { chain.iter().enumerate() }
            .map(|(place, &(index, depth))| (depth, place, index))
            .collect();
        layers.sort_unstable_by(|a, b| b.cmp(a));
        layers.into_iter().map(|layer| layer.2)
    };
    if opened > 1 {
        // The top of the chain that was linked to last.
        let mut best: Option<(i64, &'a Link)> = None;
        for chain in chains {
            let layers: Vec<&Link> = { from_top(chain) }
                .filter_map(at)
                .filter(|link| open(link))
                .collect();
            let newest = { layers.iter() }
                .map(|link| millis(&link.linked_at).unwrap_or_default())
                .max();
            if let (Some(newest), Some(&top)) = (newest, layers.first())
                && best.is_none_or(|(found, _)| newest > found)
            {
                best = Some((newest, top));
            }
        }
        return best.map(|best| best.1);
    }
    if let [chain] = chains {
        return from_top(chain).next().and_then(at);
    }
    let updated = |link: &Link| {
        let updated = link.snapshot.as_ref().and_then(|s| s.updated_at.as_deref());
        millis(updated.unwrap_or(&link.linked_at)).unwrap_or_default()
    };
    let mut latest = *links.first()?;
    for &link in links {
        if updated(link) > updated(latest) {
            latest = link;
        }
    }
    Some(latest)
}

/// How an issue badge is coloured (`issueStatePresentation`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IssueTone {
    /// Nobody has said.
    Unknown,
    Open,
    /// Closed as not to be done.
    Dropped,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IssueBadge {
    pub tone: IssueTone,
    pub text: String,
    pub label: String,
}

/// The badge of a thread's issues, with what the trackers said of each, in the same order.
#[must_use]
pub fn issue_badge(
    issues: &[crate::issues::Link],
    states: &[Option<&IssueState>],
) -> Option<IssueBadge> {
    let first = issues.first()?;
    let said = || states.iter().copied().flatten();
    let all = states.len() == issues.len() && states.iter().all(Option::is_some);
    let dropped = |state: &&IssueState| {
        (state.close_reason.as_deref()).is_some_and(|reason| reason != "completed")
    };
    let state = (said().find(|state| state.category == "open")).or_else(|| {
        all.then(|| said().find(dropped).or_else(|| said().next()))
            .flatten()
    });
    let tone = match state {
        None => IssueTone::Unknown,
        Some(state) if state.category == "open" => IssueTone::Open,
        Some(state) if dropped(&state) => IssueTone::Dropped,
        Some(_) => IssueTone::Done,
    };
    let (text, label) = if issues.len() == 1 {
        let key = &first.display_key;
        let word = state.map_or_else(String::new, |state| format!(", {}", state.name));
        (
            key.strip_prefix('#').unwrap_or(key).to_owned(),
            format!("Issue {key}: {}{word}", first.title),
        )
    } else {
        let count = issues.len();
        (format!("+{count}"), format!("{count} linked issues"))
    };
    Some(IssueBadge { tone, text, label })
}
