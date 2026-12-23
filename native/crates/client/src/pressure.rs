//! The warning of a machine that is short of something: what of its pressure is worth saying, in
//! what words, and what the person has hidden (`hostPressureDismissals.ts`,
//! `resourceTelemetry.ts`, `SidebarHostPressureWarning.tsx`). The server decides what is severe.
//! A pressure here is the server's `hostPressure` as it came.

use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::details_card::load::bytes;
use crate::store::Store;
use crate::time::Millis;

/// The choice that holds what was hidden, on every server.
const HIDDEN: &str = "hidden-pressure";

impl Store {
    /// What was hidden of the machines' warnings.
    #[must_use]
    pub fn hidden_pressure(&self) -> Vec<Dismissal> {
        let kept = std::fs::read(self.folder().join(HIDDEN));
        let read = kept
            .ok()
            .and_then(|kept| serde_json::from_slice(&kept).ok());
        read.unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_hidden_pressure(&self, hidden: &[Dismissal]) -> std::io::Result<()> {
        let written = serde_json::to_vec(hidden)?;
        let _lock = self.hold_choices()?;
        self.put_choice(HIDDEN, &written)
    }
}

/// What a machine is short of, the most actionable first: memory and disk failures end turns,
/// overload only slows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Memory,
    Disk,
    Cpu,
    Io,
}

pub const KINDS: [Kind; 4] = [Kind::Memory, Kind::Disk, Kind::Cpu, Kind::Io];

impl Kind {
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Kind::Memory => "memory",
            Kind::Disk => "disk",
            Kind::Cpu => "cpu",
            Kind::Io => "io",
        }
    }
}

/// The kinds the machine is warned of: the severe ones, and on macOS an elevated memory that
/// talia may be part of.
#[must_use]
pub fn warning_kinds(pressure: &Value) -> Vec<Kind> {
    let severe = KINDS.into_iter();
    let mut kinds: Vec<Kind> = severe
        .filter(|kind| pressure[kind.word()] == "severe")
        .collect();
    match pressure.get("macOSMemory") {
        Some(Value::Null) => kinds.retain(|kind| *kind != Kind::Memory),
        Some(_) if pressure["memory"] == "elevated" => kinds.insert(0, Kind::Memory),
        _ => {}
    }
    kinds
}

/// When the trouble of this kind began; a new time is a new one.
fn episode(pressure: &Value, kind: Kind) -> Option<Millis> {
    let macos = &pressure["macOSMemory"];
    if kind == Kind::Memory && !macos.is_null() {
        return macos["since"].as_i64();
    }
    pressure["severeSince"][kind.word()].as_i64()
}

/// One machine's warning of one kind, hidden on this device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dismissal {
    pub environment_id: String,
    pub kind: Kind,
    /// When the trouble began; none from a server that does not say.
    pub since: Option<Millis>,
    /// When it may show again; none hides it until the trouble ends.
    pub until: Option<Millis>,
}

/// The warning kinds that are not hidden. A timed hide lasts until its time; "until it clears"
/// covers one trouble, so the problem returning shows it again.
#[must_use]
pub fn shown_kinds(
    dismissals: &[Dismissal],
    environment: &str,
    pressure: &Value,
    now: Millis,
) -> Vec<Kind> {
    let mut kinds = warning_kinds(pressure);
    kinds.retain(|&kind| {
        !dismissals.iter().any(|one| {
            one.environment_id == environment
                && one.kind == kind
                && match one.until {
                    None => one.since == episode(pressure, kind),
                    Some(until) => now < until,
                }
        })
    });
    kinds
}

/// A machine with a warning, and the kinds its notice shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Strained {
    pub environment: String,
    pub label: String,
    pub pressure: Value,
    pub kinds: Vec<Kind>,
}

/// Without the times troubles began, the end of one cannot be known, so only timed hides are
/// offered.
#[must_use]
pub fn can_hide_until_clear<'a>(mut pressures: impl Iterator<Item = &'a Value>) -> bool {
    pressures.all(|pressure| pressure.get("severeSince").is_some())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hide {
    UntilClear,
    Hour,
    Tomorrow,
}

const HOUR: Millis = 60 * 60 * 1000;

/// 9:00 the next day, by the calendar of `zone`.
#[must_use]
pub fn tomorrow_morning(now: Millis, zone: &TimeZone) -> Millis {
    let morning = || {
        let now = jiff::Timestamp::from_millisecond(now).ok()?;
        let day = now.to_zoned_datetime(zone.clone()).date().tomorrow().ok()?;
        let at = day.at(9, 0, 0, 0).to_zoned_datetime(zone.clone()).ok()?;
        Some(at.timestamp().as_millisecond())
    };
    morning().unwrap_or_else(|| now.saturating_add(24 * HOUR))
}

/// Hides the kinds the notice showed, and drops the hides that have ended.
#[must_use]
pub fn hide(
    dismissals: &[Dismissal],
    shown: &[Strained],
    hide: Hide,
    now: Millis,
    zone: &TimeZone,
) -> Vec<Dismissal> {
    let added: Vec<Dismissal> = (shown.iter())
        .flat_map(|one| one.kinds.iter().map(move |&kind| (one, kind)))
        .map(|(one, kind)| {
            let since = episode(&one.pressure, kind);
            let until = match hide {
                Hide::Tomorrow => Some(tomorrow_morning(now, zone)),
                Hide::UntilClear if since.is_some() => None,
                _ => Some(now + HOUR),
            };
            Dismissal {
                environment_id: one.environment.clone(),
                kind,
                since,
                until,
            }
        })
        .collect();
    let replaced = |old: &Dismissal| {
        (added.iter())
            .any(|next| next.environment_id == old.environment_id && next.kind == old.kind)
    };
    let kept = dismissals
        .iter()
        .filter(|old| !replaced(old) && old.until.is_none_or(|until| now < until));
    let mut all: Vec<Dismissal> = kept.cloned().collect();
    all.extend(added);
    all
}

/// [`hide`] by this device's calendar.
#[must_use]
pub fn hide_here(
    dismissals: &[Dismissal],
    shown: &[Strained],
    how: Hide,
    now: Millis,
) -> Vec<Dismissal> {
    hide(dismissals, shown, how, now, &TimeZone::system())
}

/// The title of one kind, with the machine's name where one is meant.
#[must_use]
pub fn title(kind: Kind, name: Option<&str>) -> String {
    match (kind, name) {
        (Kind::Memory, None) => "Low on memory".to_owned(),
        (Kind::Memory, Some(name)) => format!("{name} is low on memory"),
        (Kind::Disk, None) => "Almost out of disk space".to_owned(),
        (Kind::Disk, Some(name)) => format!("{name} is almost out of disk space"),
        (Kind::Io, None) => "Disk I/O waits".to_owned(),
        (Kind::Io, Some(name)) => format!("Disk I/O waits on {name}"),
        (Kind::Cpu, None) => "Machine overloaded".to_owned(),
        (Kind::Cpu, Some(name)) => format!("{name} is overloaded"),
    }
}

/// What the sign of the warning says.
#[must_use]
pub fn sign_words(shown: &[Strained]) -> Option<String> {
    let first = |one: &Strained| one.kinds.first().copied();
    let kind = shown.first().and_then(first)?;
    if let [one] = shown {
        return Some(title(kind, Some(&one.label)));
    }
    let count = shown.len();
    if shown.iter().any(|one| first(one) != Some(kind)) {
        return Some(format!("{count} machines need attention"));
    }
    Some(match kind {
        Kind::Memory => format!("{count} machines are low on memory"),
        Kind::Disk => format!("{count} machines are almost out of disk space"),
        Kind::Io => format!("{count} machines have disk I/O waits"),
        Kind::Cpu => format!("{count} machines are overloaded"),
    })
}

/// What one kind means. Without one machine's reading, the disk explanation leaves out the free
/// space.
#[must_use]
pub fn explanation(kind: Kind, pressure: Option<&Value>) -> String {
    match kind {
        Kind::Memory => pressure.and_then(macos_words).unwrap_or_else(|| {
            "Agents keep waiting while the system frees up memory, so they may stop responding. \
             Stopping the largest agent helps the rest."
                .to_owned()
        }),
        Kind::Disk => match pressure.and_then(|pressure| pressure["diskFreeBytes"].as_u64()) {
            None => {
                "Agents fail once the disk is full. Remove worktrees you no longer need.".to_owned()
            }
            Some(free) => format!(
                "{} left where talia keeps its data and worktrees. Agents fail once it is full. \
                 Remove worktrees you no longer need.",
                bytes(free)
            ),
        },
        Kind::Cpu => "Some tasks are waiting for a free CPU.".to_owned(),
        Kind::Io => "Some tasks are waiting for disk reads or writes.".to_owned(),
    }
}

/// What macOS counts into talia's memory, where it measures.
#[must_use]
pub fn macos_words(pressure: &Value) -> Option<String> {
    let memory = pressure.get("macOSMemory").filter(|one| !one.is_null())?;
    Some(match memory["agentBytes"].as_u64() {
        None => {
            "macOS can include local agents and their tools in talia’s memory total.".to_owned()
        }
        Some(used) => format!(
            "Local agents and their tools use about {}. macOS can include this in talia’s memory \
             total.",
            bytes(used)
        ),
    })
}

/// Whether the server ranked its agents by memory: macOS only measures that, and Linux ranks by
/// the higher pressure, memory on a tie.
#[must_use]
pub fn by_memory(pressure: &Value) -> bool {
    let rank = |kind: &str| match pressure[kind].as_str() {
        Some("severe") => 2,
        Some("elevated") => 1,
        _ => 0,
    };
    !pressure["macOSMemory"].is_null() || rank("cpu") <= rank("memory")
}

/// One of a machine's heaviest agents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    /// None for a process several threads share.
    pub thread: Option<String>,
    /// What launched it, such as `claude`.
    pub agent: String,
    /// Its memory or its cores, whichever they are ranked by.
    pub usage: String,
}

#[must_use]
pub fn usage(agent: &Value, by_memory: bool) -> String {
    match agent["cpuCores"].as_f64().filter(|_| !by_memory) {
        Some(cores) => {
            let s = if cores == 1.0 { "" } else { "s" };
            format!("{cores} core{s}")
        }
        None => bytes(agent["memoryBytes"].as_u64().unwrap_or(0)),
    }
}

#[must_use]
pub fn agents(pressure: &Value) -> Vec<Agent> {
    let by_memory = by_memory(pressure);
    let all = pressure["heaviestAgents"].as_array().into_iter().flatten();
    all.map(|one| Agent {
        thread: one["threadId"].as_str().map(str::to_owned),
        agent: one["agent"].as_str().unwrap_or_default().to_owned(),
        usage: usage(one, by_memory),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn shown(environment: &str, pressure: &Value) -> Strained {
        Strained {
            environment: environment.to_owned(),
            label: "Ridge".to_owned(),
            pressure: pressure.clone(),
            kinds: warning_kinds(pressure),
        }
    }

    #[test]
    fn warnings_and_their_hiding_are_as_the_web_apps() {
        let text = include_str!("../tests/upstream/expected/host-pressure.json");
        let recorded: Value = serde_json::from_str(text).expect("the expectations are JSON");
        // The web app's name is not talia's.
        let ours = |words: &Value| {
            let words = words.as_str().expect("words");
            words.replace("T3 Code", "talia")
        };
        let mut pressures = std::collections::HashMap::new();
        for case in recorded["pressures"].as_array().expect("pressures") {
            let name = case["name"].as_str().expect("a name");
            let pressure = &case["pressure"];
            pressures.insert(name, pressure);
            let kinds = warning_kinds(pressure);
            assert_eq!(json!(kinds), case["kinds"], "{name}");
            assert_eq!(json!(by_memory(pressure)), case["byMemory"], "{name}");
            assert_eq!(
                json!(can_hide_until_clear([pressure].into_iter())),
                case["untilClear"],
                "{name}"
            );
            for (at, &kind) in kinds.iter().enumerate() {
                assert_eq!(json!(title(kind, Some("Ridge"))), case["titles"][at]);
                assert_eq!(json!(title(kind, None)), case["bare"][at]);
                let one = explanation(kind, Some(pressure));
                assert_eq!(one, ours(&case["explanations"][at]), "{name}");
                assert_eq!(
                    explanation(kind, None),
                    ours(&case["general"][at]),
                    "{name}"
                );
            }
        }
        for case in recorded["summaries"].as_array().expect("summaries") {
            let firsts: Vec<Kind> = serde_json::from_value(case["firsts"].clone()).expect("kinds");
            let shown: Vec<Strained> = (firsts.iter())
                .map(|&kind| Strained {
                    kinds: vec![kind],
                    ..shown("a", &Value::Null)
                })
                .collect();
            assert_eq!(json!(sign_words(&shown)), case["words"], "{firsts:?}");
        }
        for case in recorded["hidden"].as_array().expect("hidden") {
            let name = case["name"].as_str().expect("a name");
            let pressure = pressures[name];
            let how = match case["hide"].as_str() {
                Some("untilClear") => Hide::UntilClear,
                Some("hour") => Hide::Hour,
                _ => Hide::Tomorrow,
            };
            let at = case["at"].as_i64().expect("a time");
            let notice = [shown("a", pressure)];
            let kept = hide(&[], &notice, how, at, &TimeZone::UTC);
            assert_eq!(json!(kept), case["dismissals"], "{name} {how:?}");
            let mut anew = pressure.clone();
            if let Some(since) = anew["severeSince"].as_object_mut() {
                since.values_mut().for_each(|one| *one = json!(5000));
            }
            if anew["macOSMemory"].is_object() {
                anew["macOSMemory"]["since"] = json!(5000);
            }
            for look in case["looks"].as_array().expect("looks") {
                let now = at + look["after"].as_i64().expect("a time");
                let seen = |environment: &str, pressure: &Value| {
                    json!(shown_kinds(&kept, environment, pressure, now))
                };
                assert_eq!(seen("a", pressure), look["same"], "{name} {how:?} {now}");
                assert_eq!(seen("a", &anew), look["anew"], "{name} {how:?} {now}");
                assert_eq!(seen("b", pressure), look["other"], "{name} {how:?} {now}");
            }
        }
    }

    #[test]
    fn an_agent_is_measured_by_what_the_server_ranked_by() {
        let pressure = json!({"memory": "none", "cpu": "severe", "heaviestAgents": [
            {"threadId": "t", "agent": "claude", "memoryBytes": 2048, "cpuCores": 1},
            {"threadId": null, "agent": "codex", "memoryBytes": 2048, "cpuCores": null},
        ]});
        let usage: Vec<String> = agents(&pressure).into_iter().map(|one| one.usage).collect();
        assert_eq!(usage, ["1 core", "2.00 KB"]);
    }
}
