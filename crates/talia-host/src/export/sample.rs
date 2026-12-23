//! The server's own gauges (`observability/EventLoopMonitor.ts`): every half a
//! minute its memory, its share of the processor, how busy the async runtime
//! was and how late a timer came. A tokio runtime with workers stands where
//! Node's event loop does; there is no JavaScript heap to report.

use std::time::Duration;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use talia_prims::meter::{self, Meter};
use tokio_util::sync::CancellationToken;

use super::Metering;

/// Lateness is measured against this timer.
const TIMER: Duration = Duration::from_secs(1);
/// Looked at this often.
const EVERY: u32 = 30;

/// What the process has used, as far as the machine tells.
#[derive(Clone, Copy, Default)]
pub(crate) struct Usage {
    pub resident_bytes: Option<u64>,
    /// Processor time since the process started.
    pub cpu: Option<Duration>,
}

impl Usage {
    /// This process's.
    pub(crate) fn of_self() -> Self {
        if cfg!(target_os = "macos") {
            return Self::as_the_system_tells();
        }
        let read = |file: &str| std::fs::read_to_string(file).unwrap_or_default();
        let resident = read("/proc/self/statm")
            .split(' ')
            .nth(1)
            .and_then(|pages| pages.parse::<u64>().ok())
            .map(|pages| pages * rustix::param::page_size() as u64);
        let stat = read("/proc/self/stat");
        // The fields after the name, which may hold spaces; `utime` is the 14th.
        let ticks: Option<u64> = stat.rsplit_once(')').and_then(|(_, fields)| {
            let mut fields = fields.split_whitespace().skip(11);
            Some(fields.next()?.parse::<u64>().ok()? + fields.next()?.parse::<u64>().ok()?)
        });
        let per_second = rustix::param::clock_ticks_per_second().max(1);
        Self {
            resident_bytes: resident,
            cpu: ticks.map(|ticks| Duration::from_millis(ticks * 1000 / per_second)),
        }
    }
}

impl Usage {
    /// The same where there is no `/proc`.
    fn as_the_system_tells() -> Self {
        let pid = Pid::from_u32(std::process::id());
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            false,
            ProcessRefreshKind::nothing().with_memory().with_cpu(),
        );
        let process = system.process(pid);
        Self {
            resident_bytes: process.map(sysinfo::Process::memory),
            cpu: process.map(|it| Duration::from_millis(it.accumulated_cpu_time())),
        }
    }
}

/// What the runtime's workers have been busy for, all of them together.
fn busy() -> (Duration, usize) {
    let metrics = tokio::runtime::Handle::current().metrics();
    let workers = metrics.num_workers();
    let busy = (0..workers).map(|at| metrics.worker_total_busy_duration(at));
    (busy.sum(), workers)
}

/// The readings since the last sample.
#[derive(Clone, Copy)]
pub(crate) struct Since {
    pub elapsed: Duration,
    pub cpu: Option<Duration>,
    pub busy: Duration,
    pub workers: usize,
    pub late: Duration,
}

/// Says the gauges of one sample.
pub(crate) fn record(meter: &dyn Meter, resident: Option<u64>, since: Since) {
    if let Some(bytes) = resident {
        meter.set(&meter::RESIDENT_BYTES, &[], bytes as f64);
    }
    let seconds = since.elapsed.as_secs_f64();
    if seconds <= 0.0 {
        return;
    }
    if let Some(used) = since.cpu {
        meter.set(&meter::CPU_UTILIZATION, &[], used.as_secs_f64() / seconds);
    }
    let room = seconds * since.workers.max(1) as f64;
    let share = (since.busy.as_secs_f64() / room).min(1.0);
    meter.set(&meter::LOOP_UTILIZATION, &[], share);
    let late = (since.late.as_secs_f64() * 1000.0).round();
    meter.set(&meter::LOOP_DELAY_MAX, &[], late);
}

/// Samples until `stop`.
pub(super) async fn run(metering: &Metering, stop: CancellationToken) {
    let clock = &*metering.clock;
    let mut usage = Usage::of_self();
    let (mut at, (mut worked, _)) = (clock.monotonic(), busy());
    let (mut late, mut ticked, mut ticks) = (Duration::ZERO, at, 0);
    loop {
        tokio::select! {
            () = clock.sleep(TIMER) => {}
            () = stop.cancelled() => return,
        }
        let now = clock.monotonic();
        late = late.max(now.saturating_sub(ticked).saturating_sub(TIMER));
        ticked = now;
        ticks = (ticks + 1) % EVERY;
        if ticks != 0 {
            continue;
        }
        let next = Usage::of_self();
        let (total, workers) = busy();
        let since = Since {
            elapsed: now.saturating_sub(at),
            cpu: next
                .cpu
                .zip(usage.cpu)
                .map(|(after, before)| after.saturating_sub(before)),
            busy: total.saturating_sub(worked),
            workers,
            late,
        };
        record(metering, next.resident_bytes, since);
        (usage, at, worked, late) = (next, now, total, Duration::ZERO);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mac_tells_what_the_server_uses() {
        let usage = Usage::as_the_system_tells();
        assert!(usage.resident_bytes.is_some_and(|bytes| bytes > 0));
        assert!(usage.cpu.is_some());
    }
}
