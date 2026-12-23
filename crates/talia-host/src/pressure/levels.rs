//! How bad a reading of the machine is (`HostResources.ts` `nextPressureLevels`).

use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    #[default]
    None,
    Elevated,
    Severe,
}

impl Level {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Elevated => "elevated",
            Self::Severe => "severe",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Levels {
    pub memory: Level,
    pub cpu: Level,
    pub io: Level,
    pub disk: Level,
}

impl Levels {
    pub(crate) fn to_json(self) -> [(&'static str, Value); 4] {
        [
            ("memory", json!(self.memory.name())),
            ("cpu", json!(self.cpu.name())),
            ("io", json!(self.io.name())),
            ("disk", json!(self.disk.name())),
        ]
    }
}

/// `PressureSample`, without macOS.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Sample {
    /// PSI `avg10` percentages for memory.
    pub memory_some: Option<f64>,
    pub memory_full: Option<f64>,
    /// Of the agents' own slice, where they have one.
    pub agents_memory_full: Option<f64>,
    pub memory_available_share: Option<f64>,
    /// PSI `avg60` percentages.
    pub cpu_some: Option<f64>,
    pub io_full: Option<f64>,
    /// One-minute load average per CPU, where PSI is missing.
    pub load_per_cpu: Option<f64>,
    pub cpu_idle: Option<f64>,
    /// Free and all bytes.
    pub disk: Option<(u64, u64)>,
}

/// A level is left only well below where it was entered, so it does not flicker.
const EXIT_RATIO: f64 = 0.4;
const SATURATED_CPU_IDLE: f64 = 0.1;
pub(crate) const SHORT_MEMORY_SHARE: f64 = 0.1;
const GIB: f64 = (1u64 << 30) as f64;

fn grade(previous: Level, value: Option<f64>, elevated: f64, severe: f64) -> Level {
    let Some(value) = value else {
        return Level::None;
    };
    let holds = |level: Level, threshold: f64| {
        value
            >= if previous >= level {
                threshold * EXIT_RATIO
            } else {
                threshold
            }
    };
    if holds(Level::Severe, severe) {
        Level::Severe
    } else if holds(Level::Elevated, elevated) {
        Level::Elevated
    } else {
        Level::None
    }
}

pub(crate) fn cpu_psi_level(previous: Level, cpu_some: f64) -> Level {
    grade(previous, Some(cpu_some), 25.0, 60.0)
}

/// Waiting work counts as CPU overload only while the CPUs are nearly all busy.
fn while_cpus_busy(previous: Level, level: Level, idle: f64) -> Level {
    let busy = |at: Level| {
        idle < if previous >= at {
            SATURATED_CPU_IDLE / EXIT_RATIO
        } else {
            SATURATED_CPU_IDLE
        }
    };
    if level == Level::Severe && busy(Level::Severe) {
        Level::Severe
    } else if level != Level::None && busy(Level::Elevated) {
        Level::Elevated
    } else {
        Level::None
    }
}

pub(crate) fn disk_level(previous: Level, free: u64, total: u64) -> Level {
    let (free, total) = (free as f64, total as f64);
    let below = |level: Level, limit: f64| {
        free < if previous >= level {
            limit * 1.25
        } else {
            limit
        }
    };
    if below(Level::Severe, (5.0 * GIB).min(total * 0.05)) {
        Level::Severe
    } else if below(Level::Elevated, (20.0 * GIB).min(total * 0.15)) {
        Level::Elevated
    } else {
        Level::None
    }
}

/// `full` means every task waited. Host PSI also rises for a group stalled at
/// its own limit, so it counts only while memory is short. An unreadable kind
/// keeps its level.
pub(crate) fn next_levels(previous: Levels, sample: &Sample) -> Levels {
    let memory_read = sample.memory_some.is_some()
        || sample.memory_full.is_some()
        || sample.agents_memory_full.is_some();
    // No hysteresis: a raised memory level must not hold this gate open.
    let counts = sample
        .memory_available_share
        .is_none_or(|share| share < SHORT_MEMORY_SHARE);
    let memory = match memory_read {
        true => {
            let of_host =
                match counts {
                    true => grade(previous.memory, sample.memory_some, 10.0, f64::INFINITY)
                        .max(grade(previous.memory, sample.memory_full, 2.0, 10.0)),
                    false => Level::None,
                };
            of_host.max(grade(previous.memory, sample.agents_memory_full, 5.0, 20.0))
        }
        false => previous.memory,
    };
    let cpu = match (sample.cpu_some, sample.load_per_cpu, sample.cpu_idle) {
        (Some(some), _, None) => cpu_psi_level(previous.cpu, some),
        (Some(some), _, Some(idle)) => {
            while_cpus_busy(previous.cpu, cpu_psi_level(previous.cpu, some), idle)
        }
        (None, Some(load), Some(idle)) => while_cpus_busy(
            previous.cpu,
            grade(previous.cpu, Some(load), 1.5, 3.0),
            idle,
        ),
        _ => previous.cpu,
    };
    let io = match sample.io_full {
        Some(_) => grade(previous.io, sample.io_full, 10.0, 30.0),
        None => previous.io,
    };
    let disk = match sample.disk {
        Some((free, total)) => disk_level(previous.disk, free, total),
        None => previous.disk,
    };
    Levels {
        memory,
        cpu,
        io,
        disk,
    }
}
