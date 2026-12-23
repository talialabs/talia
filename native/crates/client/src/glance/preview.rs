//! The sample threads the row layout's editor draws (`threadRowPreviewThreads.ts`): one that has
//! something for every item, a fixed set that shows every state, and a new mix of them by a seed.

use serde::Serialize;

use super::Glance;
use super::marks::{Badge, IssueBadge, State, Target, issue_badge};
use crate::alerts;
use crate::issues;
use crate::shell::{ThreadRow, ThreadState};
use crate::time::Millis;

/// How a sample thread is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Working,
    Waiting,
    Input,
    Approval,
    Failed,
    Done,
    Woke,
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Pull {
    pub number: u64,
    pub state: &'static str,
    pub draft: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sample {
    /// Which of [`TITLES`].
    pub title: usize,
    pub status: Status,
    /// Which of [`PROJECTS`].
    pub project: usize,
    pub branch: Option<&'static str>,
    pub pull_request: Option<Pull>,
    pub issues: u64,
    pub minutes_ago: u64,
    /// Runs on another machine, when the preview shows several.
    pub remote: bool,
    pub subagents: u64,
    pub terminals: usize,
    pub pinned: bool,
}

pub const TITLES: [&str; 8] = [
    "Add dynamic workflows to mobile",
    "Quick question about the sidebar",
    "Fix the flaky deploy check",
    "Rename the settings sections",
    "Speed up the build cache",
    "Review the onboarding copy",
    "Upgrade the editor to the new API",
    "Find out why the sidebar jumps when the window is resized in split view",
];

/// The two projects of the samples: the title, and the letters and colour of its sign.
pub const PROJECTS: [(&str, &str, &str); 2] =
    [("t3code", "T3", "blue"), ("website", "WS", "emerald")];

const BRANCHES: [&str; 5] = [
    "talia/mobile-workflows",
    "fix/deploy-check",
    "feature/settings-rename",
    "perf/build-cache",
    "fix/sidebar-jumps-when-the-window-is-resized-in-split-view",
];

const fn pull(number: u64, state: &'static str, draft: bool) -> Option<Pull> {
    Some(Pull {
        number,
        state,
        draft,
    })
}

const PLAIN: Sample = Sample {
    title: 0,
    status: Status::Idle,
    project: 0,
    branch: None,
    pull_request: None,
    issues: 0,
    minutes_ago: 0,
    remote: false,
    subagents: 0,
    terminals: 0,
    pinned: false,
};

/// The card the editor arranges: it has something for every item.
pub const STAGE: Sample = Sample {
    title: 1,
    status: Status::Input,
    branch: Some(BRANCHES[0]),
    pull_request: pull(18642, "open", false),
    issues: 2,
    minutes_ago: 4,
    subagents: 2,
    terminals: 1,
    ..PLAIN
};

const EXAMPLES: [Sample; 8] = [
    Sample {
        status: Status::Working,
        branch: Some(BRANCHES[0]),
        pull_request: pull(18642, "open", false),
        issues: 2,
        minutes_ago: 4,
        terminals: 1,
        pinned: true,
        ..PLAIN
    },
    Sample {
        title: 3,
        status: Status::Input,
        project: 1,
        branch: Some(BRANCHES[2]),
        minutes_ago: 12,
        remote: true,
        ..PLAIN
    },
    Sample {
        title: 2,
        status: Status::Done,
        branch: Some(BRANCHES[1]),
        pull_request: pull(18630, "merged", false),
        issues: 1,
        minutes_ago: 35,
        ..PLAIN
    },
    Sample {
        title: 6,
        status: Status::Approval,
        project: 1,
        branch: Some(BRANCHES[3]),
        pull_request: pull(18660, "open", true),
        minutes_ago: 50,
        remote: true,
        ..PLAIN
    },
    Sample {
        title: 5,
        status: Status::Woke,
        project: 1,
        minutes_ago: 180,
        ..PLAIN
    },
    Sample {
        title: 4,
        status: Status::Waiting,
        branch: Some(BRANCHES[3]),
        issues: 3,
        minutes_ago: 9,
        remote: true,
        subagents: 2,
        ..PLAIN
    },
    Sample {
        title: 7,
        status: Status::Failed,
        branch: Some(BRANCHES[4]),
        pull_request: pull(18501, "closed", false),
        minutes_ago: 300,
        ..PLAIN
    },
    Sample {
        title: 1,
        minutes_ago: 2880,
        ..PLAIN
    },
];

const STATUSES: [Status; 9] = [
    Status::Working,
    Status::Waiting,
    Status::Input,
    Status::Approval,
    Status::Failed,
    Status::Done,
    Status::Woke,
    Status::Idle,
    Status::Idle,
];

/// Mulberry32, so that a seed gives the mix the web app draws from it.
struct Random(u32);

impl Random {
    /// The next number of 32 bits: the web app's fraction times 2^32.
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let state = self.0;
        let mut t = (state ^ (state >> 15)).wrapping_mul(state | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        t ^ (t >> 14)
    }

    fn fraction(&mut self) -> f64 {
        f64::from(self.next()) / 4_294_967_296.0
    }

    /// A whole number under `count`.
    fn under(&mut self, count: usize) -> usize {
        let scaled = u64::from(self.next()) * count as u64;
        usize::try_from(scaled >> 32).unwrap_or(0)
    }

    fn chance(&mut self, of: f64) -> bool {
        self.fraction() < of
    }
}

fn mix(random: &mut Random) -> Vec<Sample> {
    // Each title once, in a random order.
    let mut titles: [usize; 8] = std::array::from_fn(|index| index);
    for index in (1..titles.len()).rev() {
        titles.swap(index, random.under(index + 1));
    }
    titles
        .iter()
        .map(|&title| {
            let status = STATUSES[random.under(STATUSES.len())];
            let running = matches!(
                status,
                Status::Working | Status::Waiting | Status::Input | Status::Approval
            );
            let project = usize::from(!random.chance(0.6));
            let branch = random
                .chance(0.7)
                .then(|| BRANCHES[random.under(BRANCHES.len())]);
            let pull_request = random.chance(0.5).then(|| {
                let number = 18000 + random.under(900) as u64;
                let state = ["open", "open", "merged", "closed"][random.under(4)];
                Pull {
                    number,
                    state,
                    draft: random.chance(0.2),
                }
            });
            let issues = if random.chance(0.4) {
                1 + random.under(3) as u64
            } else {
                0
            };
            // A run in progress started minutes ago; anything else may be days old.
            let minutes_ago = if running {
                1 + random.under(45) as u64
            } else {
                2 + random.under(4000) as u64
            };
            let remote = random.chance(0.4);
            let subagents = if status == Status::Waiting {
                1 + random.under(3) as u64
            } else {
                0
            };
            let terminals = usize::from(running && random.chance(0.4));
            let pinned = random.chance(0.15);
            Sample {
                title,
                status,
                project,
                branch,
                pull_request,
                issues,
                minutes_ago,
                remote,
                subagents,
                terminals,
                pinned,
            }
        })
        .collect()
}

/// Where the samples' pull requests and issues would be.
const HOST: &str = "github.com";
const SCOPE: &str = "example/talia";

impl Sample {
    /// The sample as a row of the thread list reads a thread, so that it is drawn as any row is.
    #[must_use]
    pub fn row(&self, index: usize, now: Millis) -> ThreadRow {
        let at = now - Millis::try_from(self.minutes_ago).unwrap_or(0) * 60_000;
        let state = match self.status {
            Status::Working => ThreadState::Working,
            Status::Input => ThreadState::NeedsInput,
            Status::Approval => ThreadState::NeedsApproval,
            Status::Failed => ThreadState::Failed,
            Status::Done => ThreadState::Completed,
            Status::Woke => ThreadState::Woke,
            Status::Waiting | Status::Idle => ThreadState::Idle,
        };
        let id = format!("preview-thread-{index}");
        let (project, ..) = PROJECTS[self.project];
        let mut row = ThreadRow::sample(&id, TITLES[self.title], project, state, at);
        row.branch = self.branch.map(str::to_owned);
        row.pinned = self.pinned;
        row.glance = Glance {
            // Waiting has no state of its own on a row.
            status: (self.status == Status::Waiting).then_some(alerts::Status::Waiting),
            waiting_since: Some(at),
            subagents: self.subagents,
            ..Glance::default()
        };
        row
    }

    #[must_use]
    pub fn pull_badge(&self) -> Option<Badge> {
        let pull = self.pull_request?;
        let (state, word) = match pull.state {
            "open" if pull.draft => (State::Draft, "Draft"),
            "open" => (State::Open, "Open"),
            "merged" => (State::Merged, "Merged"),
            _ => (State::Closed, "Closed"),
        };
        let number = pull.number;
        Some(Badge {
            state: Some(state),
            stack: false,
            text: number.to_string(),
            label: format!("PR #{number} - {word}: {}", TITLES[self.title]),
            target: Target {
                host: Some(HOST.to_owned()),
                repository: SCOPE.to_owned(),
                number,
                url: format!("https://{HOST}/{SCOPE}/pull/{number}"),
            },
            several: false,
        })
    }

    /// Nobody is asked where its issues stand.
    #[must_use]
    pub fn issue_badge(&self) -> Option<IssueBadge> {
        let links: Vec<issues::Link> = (0..self.issues)
            .map(|one| {
                let key = (41 + one).to_string();
                issues::Link {
                    tracker: "github".to_owned(),
                    host: HOST.to_owned(),
                    scope: SCOPE.to_owned(),
                    key: key.clone(),
                    project_id: String::new(),
                    url: format!("https://{HOST}/{SCOPE}/issues/{key}"),
                    display_key: format!("#{key}"),
                    title: TITLES[self.title].to_owned(),
                    linked_at: String::new(),
                }
            })
            .collect();
        let unknown = vec![None; links.len()];
        issue_badge(&links, &unknown)
    }
}

/// A seed of the mixes, from an id that was made at random.
#[must_use]
pub fn seed_of(id: &str) -> u32 {
    // FNV-1a.
    id.bytes().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

/// The sample rows beside the card: the fixed ones, or the mix of a seed.
#[must_use]
pub fn samples(seed: Option<u32>) -> Vec<Sample> {
    seed.map_or_else(|| EXAMPLES.to_vec(), |seed| mix(&mut Random(seed)))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// As the web app writes it: what it leaves out, this has as none or zero.
    fn whole(mut sample: Value) -> Value {
        for (key, absent) in [("terminals", json!(0)), ("pinned", json!(false))] {
            if sample[key].is_null() {
                sample[key] = absent;
            }
        }
        sample
    }

    fn assert_same(ours: &[Sample], web: &Value, of: &str) {
        let web = web.as_array().expect("a list");
        let web: Vec<Value> = web.iter().cloned().map(whole).collect();
        assert_eq!(json!(ours), json!(web), "{of}");
    }

    #[test]
    fn the_fixed_samples_show_every_word_of_a_row() {
        use crate::glance::{Mark, shown};

        let now = 1_000_000_000;
        let marks: Vec<Option<Mark>> = samples(None)
            .iter()
            .enumerate()
            .map(|(index, sample)| shown(&sample.row(index, now), None).mark)
            .collect();
        let expected = [
            Some(Mark::Working),
            Some(Mark::Input),
            Some(Mark::Done),
            Some(Mark::Approval),
            Some(Mark::Woke),
            Some(Mark::Waiting),
            Some(Mark::Failed),
            None,
        ];
        assert_eq!(marks, expected);
    }

    #[test]
    fn the_samples_are_the_web_apps() {
        let text = include_str!("../../tests/upstream/expected/row_preview.json");
        let web: Value = serde_json::from_str(text).expect("JSON");
        assert_eq!(json!(STAGE), whole(web["stage"].clone()));
        assert_same(&samples(None), &web["examples"], "the fixed ones");
        let mixes = web["mixes"].as_array().expect("mixes");
        assert!(mixes.len() > 40);
        for mix in mixes {
            let seed = mix[0].as_u64().and_then(|seed| u32::try_from(seed).ok());
            let seed = seed.expect("a seed");
            assert_same(&samples(Some(seed)), &mix[1], &seed.to_string());
        }
    }
}
