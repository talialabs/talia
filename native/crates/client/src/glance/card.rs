//! What a row's hover card says that a row does not (`SidebarThreadTooltip`, the hover cards of
//! its badges, `SidebarThreadHostPressureLine`).

use serde_json::Value;

use crate::details_card::load::bytes;
use crate::thread_pulls::{self, Line, Link};

/// A hover card shows no more lines of a list (`LINKED_ITEMS_PREVIEW_LIMIT`).
pub const PREVIEW: usize = 8;

/// A chain of the list: a single pull request, or the layers of a stack.
#[derive(Debug)]
pub struct Group<'a> {
    /// How many layers it has, the ones past the limit too.
    pub size: usize,
    pub lines: Vec<Line<'a>>,
}

/// The lines a hover card shows, those of open chains first (`openFirstPullRequestListLines`,
/// `previewChains`), and how many are left out.
#[must_use]
pub fn preview(links: &[Link]) -> (Vec<Group<'_>>, usize) {
    let lines = thread_pulls::lines(links);
    // A line that does not stand in a stack starts a group of its own.
    let mut groups: Vec<Vec<Line<'_>>> = Vec::new();
    let mut left = 0;
    for line in lines {
        match groups.last_mut() {
            Some(group) if left > 0 => group.push(line),
            _ => {
                left = line.stack.map_or(1, |(_, size)| size);
                groups.push(vec![line]);
            }
        }
        left -= 1;
    }
    let open = |group: &Vec<Line<'_>>| {
        group.iter().any(|line| {
            let snapshot = line.link.snapshot.as_ref();
            snapshot.is_none_or(|one| one.state == "open")
        })
    };
    // A stable sort, so that each half keeps its order.
    groups.sort_by_key(|group| !open(group));
    let total: usize = groups.iter().map(Vec::len).sum();
    let mut budget = PREVIEW;
    let mut shown = Vec::new();
    for mut lines in groups {
        if budget == 0 {
            break;
        }
        let size = lines.len();
        lines.truncate(budget);
        budget = budget.saturating_sub(size);
        shown.push(Group { size, lines });
    }
    (shown, total.saturating_sub(PREVIEW))
}

/// The words under "Stack": how many of them, by what the host calls them.
#[must_use]
pub fn stack_words(size: usize, url: &str) -> String {
    let term = if url.contains("/-/merge_requests/") {
        "merge request"
    } else {
        "pull request"
    };
    let s = if size == 1 { "" } else { "s" };
    format!("{size} {term}{s}")
}

/// What says that the agent of `thread` is among the heaviest while its machine is short
/// (`hostPressureCulprit`, `useThreadHostPressureNote`). `pressure` is the server's
/// `hostPressure`.
#[must_use]
pub fn pressure_note(pressure: &Value, thread: &str) -> Option<String> {
    let rank = |kind: &str| match pressure[kind].as_str() {
        Some("severe") => 2,
        Some("elevated") => 1,
        _ => 0,
    };
    let macos = !pressure["macOSMemory"].is_null();
    if !macos && rank("memory") != 2 && rank("cpu") != 2 {
        return None;
    }
    let agents = pressure["heaviestAgents"].as_array()?;
    let agent = agents.iter().find(|agent| agent["threadId"] == thread)?;
    let by_memory = macos || rank("cpu") <= rank("memory");
    let cores = agent["cpuCores"].as_f64().filter(|_| !by_memory);
    let usage = match cores {
        Some(cores) => {
            let s = if cores == 1.0 { "" } else { "s" };
            format!("{cores} core{s}")
        }
        None => bytes(agent["memoryBytes"].as_u64().unwrap_or(0)),
    };
    let short = if by_memory {
        "low on memory"
    } else {
        "overloaded"
    };
    Some(format!(
        "Using {usage} while this machine is {short}. Stopping it helps the rest."
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_hover_card_lists_what_the_web_app_lists() {
        let text = include_str!("../../tests/upstream/expected/row-layout.json");
        let recorded: Value = serde_json::from_str(text).expect("the expectations are JSON");
        for case in recorded["previews"].as_array().expect("previews") {
            let links: Vec<Link> = serde_json::from_value(case["links"].clone()).expect("links");
            let (groups, hidden) = preview(&links);
            let shown: Vec<Value> = { groups.iter() }
                .map(|group| {
                    let numbers: Vec<u64> = group.lines.iter().map(|one| one.link.number).collect();
                    json!([group.size, numbers])
                })
                .collect();
            assert_eq!(json!(shown), case["shown"], "{}", case["links"]);
            assert_eq!(json!(hidden), case["hidden"], "{}", case["links"]);
        }
    }

    #[test]
    fn only_a_heavy_agent_on_a_machine_that_is_short_is_named() {
        let pressure = |memory: &str, cpu: &str| {
            json!({"memory": memory, "cpu": cpu, "macOSMemory": null, "heaviestAgents": [
                {"threadId": "t", "memoryBytes": 3_221_225_472_u64, "cpuCores": 3.5},
            ]})
        };
        assert_eq!(pressure_note(&pressure("elevated", "none"), "t"), None);
        assert_eq!(pressure_note(&pressure("severe", "none"), "other"), None);
        let memory = pressure_note(&pressure("severe", "none"), "t").expect("a note");
        assert!(
            memory.contains("GB while this machine is low on memory"),
            "{memory}"
        );
        let cpu = pressure_note(&pressure("none", "severe"), "t").expect("a note");
        assert!(
            cpu.starts_with("Using 3.5 cores while this machine is overloaded"),
            "{cpu}"
        );
    }
}
