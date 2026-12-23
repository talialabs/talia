//! How much agents may use (`agentSliceMemoryLimits` and the constants above it).

/// Yields the processor and the disk to the server when both want them, and
/// leaves it processes to start.
pub const PARENT_PROPERTIES: [&str; 3] = ["CPUWeight=10", "IOWeight=10", "TasksMax=25%"];
/// systemd's own 90 seconds to stop would outlast the wait for leftovers.
/// Delegation lets containers without root manage their own groups.
pub const SCOPE_OPTIONS: [&str; 2] = ["--property=TimeoutStopSec=10s", "--property=Delegate=yes"];

const GIB: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Memory {
    pub total: u64,
    pub has_swap: bool,
}

impl Memory {
    /// From `/proc/meminfo`. Without the line about swap there is some, as
    /// before it was looked at.
    pub fn parse(meminfo: &str) -> Option<Self> {
        let field = |name: &str| {
            let line = meminfo.lines().find_map(|line| line.strip_prefix(name))?;
            line.trim().strip_suffix(" kB")?.trim().parse::<u64>().ok()
        };
        Some(Self {
            total: field("MemTotal:")?.checked_mul(1024).filter(|it| *it > 0)?,
            has_swap: field("SwapTotal:") != Some(0),
        })
    }

    /// Agents leave about 6 GB free before they are slowed down and 4 GB before
    /// one is killed; at least half and three quarters of the memory are theirs.
    /// Without swap the first limit would only stall them all, short of the kill.
    pub fn limits(self) -> Limits {
        let high = self.total.saturating_sub(6 * GIB).max(self.total / 2);
        let max = self.total.saturating_sub(4 * GIB).max(self.total / 4 * 3);
        Limits {
            high: if self.has_swap {
                high.to_string()
            } else {
                "infinity".to_owned()
            },
            max: max.to_string(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Limits {
    pub high: String,
    pub max: String,
}
