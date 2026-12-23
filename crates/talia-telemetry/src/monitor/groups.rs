//! `resourceTelemetry/ProcessGroupMetrics.ts`: what the server's processes use,
//! summed by group and sent with the metrics. Looking takes a walk of the
//! process table, so only a server that sends its metrics looks, once a minute.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use talia_contracts_rpc::{ResourceTelemetryProcess, ResourceTelemetryProcessCategory};
use talia_prims::meter;
use tokio_util::sync::CancellationToken;

use super::Monitor;

const EVERY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Totals {
    resident: u64,
    cpu: f64,
    count: u64,
}

fn runtime(name: &str) -> bool {
    matches!(
        name.strip_suffix(".exe").unwrap_or(name),
        "node" | "bun" | "deno"
    )
}

fn shell(name: &str) -> bool {
    let stem = name.strip_suffix(".exe").unwrap_or(name);
    matches!(stem, "sh" | "bash" | "zsh" | "fish" | "dash" | "csh")
        || name.starts_with("pwsh")
        || name.starts_with("powershell")
        || name == "cmd.exe"
}

/// The group of a direct child of the server, which is that of all below it.
fn child_group(name: &str, command: &str) -> &'static str {
    const PROVIDERS: [(&str, &str); 7] = [
        ("codex", "codex"),
        ("claude", "claude"),
        ("cursor", "cursor"),
        ("opencode", "opencode"),
        ("grok", "grok"),
        ("antigravity", "antigravity"),
        ("gemini", "antigravity"),
    ];
    let name = name.to_lowercase();
    // A script provider has a runtime's name. For others the name says it all.
    let label = match runtime(&name) {
        true => command.to_lowercase(),
        false => name.clone(),
    };
    let provider = PROVIDERS.iter().find(|(word, _)| label.contains(word));
    match provider {
        Some((_, group)) => group,
        None if name.contains("chrom") => "browser",
        None if shell(&name) => "terminal",
        None => "other",
    }
}

fn group_of(
    process: &ResourceTelemetryProcess,
    by_pid: &HashMap<u64, &ResourceTelemetryProcess>,
    server: Option<u64>,
) -> &'static str {
    use ResourceTelemetryProcessCategory as Category;
    match process.category {
        Category::Server => return "server",
        Category::ResourceMonitor => return "resource-monitor",
        Category::ElectronMain
        | Category::ElectronRenderer
        | Category::ElectronGpu
        | Category::ElectronUtility => return "electron",
        _ => {}
    }
    let mut current = process;
    // Bounded, in case a reused process id makes the chain of parents a loop.
    for _ in 0..by_pid.len() {
        if Some(current.ppid) == server {
            return child_group(&current.name, &current.command);
        }
        let Some(parent) = by_pid.get(&current.ppid) else {
            break;
        };
        current = parent;
    }
    "other"
}

fn totals(processes: &[ResourceTelemetryProcess]) -> BTreeMap<&'static str, Totals> {
    let by_pid: HashMap<u64, &ResourceTelemetryProcess> = processes
        .iter()
        .map(|process| (process.identity.pid, process))
        .collect();
    let server = processes
        .iter()
        .find(|process| process.category == ResourceTelemetryProcessCategory::Server)
        .map(|process| process.identity.pid);
    let mut totals = BTreeMap::<_, Totals>::new();
    for process in processes {
        let total = totals
            .entry(group_of(process, &by_pid, server))
            .or_default();
        total.resident += process.resident_bytes;
        total.cpu += process.cpu_percent.get();
        total.count += 1;
    }
    totals
}

/// Says the gauges of each group. A group that empties reads zero rather than
/// holding its last value, so `seen` remembers them all.
fn say(seen: &mut BTreeSet<&'static str>, processes: &[ResourceTelemetryProcess]) {
    let totals = totals(processes);
    seen.extend(totals.keys());
    for group in seen.iter() {
        let total = totals.get(group).copied().unwrap_or_default();
        let labels = [("group", *group)];
        meter::set(&meter::GROUP_RESIDENT, &labels, total.resident as f64);
        meter::set(&meter::GROUP_CPU, &labels, total.cpu);
        meter::set(&meter::GROUP_COUNT, &labels, total.count as f64);
    }
}

pub(crate) async fn export_until(monitor: Arc<Monitor>, stop: CancellationToken) {
    let mut seen = BTreeSet::new();
    loop {
        tokio::select! {
            () = stop.cancelled() => return,
            () = monitor.env.get().clock.sleep(EVERY) => {}
        }
        // Who sends metrics is known once the server has started.
        if !meter::installed() {
            continue;
        }
        if let Some(snapshot) = monitor.refresh().await {
            say(&mut seen, &snapshot.processes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_of_the_server_names_its_group() {
        for (name, command, group) in [
            ("codex", "codex", "codex"),
            ("node", "claude", "claude"),
            ("claude-helper", "x", "claude"),
            ("bun.exe", "gemini", "antigravity"),
            // Only a runtime is judged by what it runs.
            ("rg", "codex", "other"),
            ("Chromium", "chromium", "browser"),
            ("zsh", "zsh", "terminal"),
            ("pwsh.exe", "pwsh", "terminal"),
            ("cmd.exe", "cmd", "terminal"),
            ("ssh", "ssh", "other"),
        ] {
            assert_eq!(child_group(name, command), group, "{name} {command}");
        }
    }
}
