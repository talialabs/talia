//! The four calls of the resource monitor, over a made-up `/proc`.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use talia_contracts_rpc as contract;
use talia_telemetry::{Machine, Procfs};

use super::{Server, Subscription};

pub(super) const SERVER: u32 = 100;
pub(super) const CHILD: u32 = 101;
const WATCH: &str = "subscribeResourceTelemetry";

/// A `/proc` with a server, its child and a stranger.
pub(super) struct Proc {
    folder: tempfile::TempDir,
}

impl Proc {
    pub(super) fn new() -> Result<Self> {
        let proc = Self {
            folder: tempfile::tempdir()?,
        };
        proc.boot()?;
        std::fs::write(proc.folder.path().join("uptime"), "100.50 200.00")?;
        proc.process(SERVER, 1, "talia", 0)?;
        proc.process(CHILD, SERVER, "claude", 0)?;
        proc.process(7, 1, "stranger", 0)?;
        Ok(proc)
    }

    pub(super) fn boot(&self) -> Result<()> {
        // 2026-01-02T03:00:00Z
        let text = "cpu 1 2 3\nbtime 1767322800\n";
        Ok(std::fs::write(self.folder.path().join("stat"), text)?)
    }

    /// Writes a process that has used `half_seconds` of processor time.
    fn process(&self, pid: u32, parent: u32, name: &str, half_seconds: u64) -> Result<()> {
        let folder = self.folder.path().join(pid.to_string());
        std::fs::create_dir_all(&folder)?;
        let ticks = rustix::param::clock_ticks_per_second();
        let used = half_seconds * ticks / 2;
        let start = 10 * ticks;
        let stat = format!(
            "{pid} ({name}) S {parent} {pid} 1 0 -1 0 0 0 0 0 {used} 0 0 0 20 0 1 0 {start} \
             4096000 250 0\n"
        );
        std::fs::write(folder.join("stat"), stat)?;
        std::fs::write(folder.join("statm"), "1000 250 0 0 0 0 0\n")?;
        std::fs::write(folder.join("cmdline"), format!("{name}\0--secret\0"))?;
        let io = format!("rchar: 9\nread_bytes: {used}\nwrite_bytes: 7\n");
        Ok(std::fs::write(folder.join("io"), io)?)
    }

    fn server(&self) -> Result<Server> {
        Server::new(Machine {
            proc: Procfs::new(self.folder.path()),
            server_pid: SERVER,
            linux: true,
            ..Machine::current()
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.folder.path()
    }
}

/// Waits for the monitor to sleep until its next reading, then lets a second
/// pass.
async fn second(server: &Server) {
    while server.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    server.clock.advance(Duration::from_secs(1)).await;
}

fn fits<T: serde::de::DeserializeOwned>(value: &Value) {
    if let Err(error) = serde_json::from_value::<T>(value.clone()) {
        panic!("{error}: {value}");
    }
}

fn pids(snapshot: &Value) -> Vec<u64> {
    let processes = snapshot["processes"].as_array().into_iter().flatten();
    processes
        .filter_map(|process| process["identity"]["pid"].as_u64())
        .collect()
}

#[tokio::test]
async fn the_server_and_its_child_are_read_while_somebody_subscribes() -> Result<()> {
    let proc = Proc::new()?;
    let server = proc.server()?;
    let mut stream = Subscription::new(&server, WATCH, json!({}));

    let empty = stream.next().await?;
    fits::<contract::ResourceTelemetrySnapshot>(&empty);
    assert_eq!(pids(&empty), [0; 0]);
    assert_eq!(empty["sampleIntervalMs"], 0);
    assert_eq!(empty["health"]["native"]["status"], "healthy");
    assert_eq!(
        empty["health"]["native"]["lastSampleAt"],
        json!({ "_tag": "None" })
    );

    let first = stream.next().await?;
    fits::<contract::ResourceTelemetrySnapshot>(&first);
    assert_eq!(pids(&first), [u64::from(SERVER), u64::from(CHILD)]);
    assert_eq!(first["sampleIntervalMs"], 1_000);
    assert_eq!(first["health"]["scannedProcessCount"], 3);
    assert_eq!(first["health"]["retainedProcessCount"], 2);
    let child = &first["processes"][1];
    assert_eq!(child["category"], "server-child");
    // A name, never a command line.
    assert_eq!(child["command"], "claude");
    assert!(!first.to_string().contains("--secret"));
    // Started ten seconds after the machine did.
    assert_eq!(child["identity"]["startTimeMs"], 1_767_322_810_000_u64);
    assert_eq!(child["runTimeMs"], 90_000);
    assert_eq!(child["residentBytes"], 250 * rustix::param::page_size());

    proc.process(CHILD, SERVER, "claude", 1)?;
    second(&server).await;
    let next = stream.next().await?;
    // Half a second of processor time in a second.
    assert_eq!(next["processes"][1]["cpuPercent"], 50);
    assert_eq!(next["groups"]["allT3"]["cpuTimeMs"], 500);
    assert_eq!(next["groups"]["allT3"]["processStarts"], 2);
    assert_eq!(next["groups"]["electron"]["processCount"], 0);

    let window = json!({ "windowMs": 60_000, "bucketMs": 10_000 });
    let method = "server.getResourceTelemetryHistory";
    let history = server.call(method, window.clone()).await?;
    fits::<contract::ResourceTelemetryHistory>(&history);
    assert_eq!(history["sampleIntervalMs"], 1_000);
    assert_eq!(history["retainedSampleCount"], 6);
    assert_eq!(history["topProcesses"][0]["identity"]["pid"], CHILD);
    assert_eq!(history["topProcesses"][0]["cpuTimeMs"], 500);

    let method = "server.getProcessResourceHistory";
    let older = server.call(method, window.clone()).await?;
    fits::<contract::ServerProcessResourceHistoryResult>(&older);
    assert_eq!(older["totalCpuSecondsApprox"], 0.5);
    assert_eq!(older["topProcesses"][1]["isServerRoot"], true);
    assert_eq!(older["error"], json!({ "_tag": "None" }));

    // Closed, the page costs nothing.
    stream.end().await?;
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
    assert_eq!(server.clock.sleepers(), 0);
    let history = server
        .call("server.getResourceTelemetryHistory", window)
        .await?;
    assert_eq!(history["sampleIntervalMs"], 0);
    assert_eq!(history["retainedSampleCount"], 6);
    Ok(())
}

/// Upstream's sidecar looks once when it is set up, so its first reading has an
/// average for what ran then. What started later has none yet.
#[tokio::test]
async fn the_first_reading_has_the_average_since_the_server_started() -> Result<()> {
    let proc = Proc::new()?;
    let ticks = rustix::param::clock_ticks_per_second();
    let machine = |all: u64| {
        let text = format!("cpu  {all} 0 0 0\ncpu0 {all} 0 0 0\nbtime 1767322800\n");
        std::fs::write(proc.path().join("stat"), text)
    };
    machine(1_000 * ticks)?;
    proc.process(CHILD, SERVER, "claude", 1)?;
    let server = proc.server()?;
    // Two seconds later it has had one more of the only processor.
    machine(1_002 * ticks)?;
    proc.process(CHILD, SERVER, "claude", 3)?;
    proc.process(CHILD + 1, SERVER, "codex", 4)?;
    let mut stream = Subscription::new(&server, WATCH, json!({}));
    stream.next().await?;
    let first = stream.next().await?;
    assert_eq!(pids(&first), [100, 101, 102]);
    assert_eq!(first["processes"][1]["cpuPercent"], 50);
    assert_eq!(first["processes"][2]["cpuPercent"], 0);
    stream.end().await
}

#[tokio::test]
async fn retry_reads_again_after_a_reading_failed_and_not_before() -> Result<()> {
    let proc = Proc::new()?;
    let server = proc.server()?;
    let mut stream = Subscription::new(&server, WATCH, json!({}));
    stream.next().await?;
    stream.next().await?;
    let healthy = server
        .call("server.retryResourceTelemetry", json!({}))
        .await?;
    fits::<contract::ResourceTelemetryRetryResult>(&healthy);
    assert_eq!(healthy["accepted"], false);

    std::fs::remove_file(proc.path().join("stat"))?;
    second(&server).await;
    let failed = stream.next().await?;
    let health = &failed["health"]["native"];
    assert_eq!(health["status"], "degraded");
    assert_eq!(health["lastError"]["value"], "/proc/stat has no boot time");
    let window = json!({ "windowMs": 60_000, "bucketMs": 10_000 });
    let older = server
        .call("server.getProcessResourceHistory", window.clone())
        .await?;
    assert_eq!(
        older["error"]["value"]["failureTag"],
        "ProcessDiagnosticsQueryFailedError"
    );

    proc.boot()?;
    let again = server
        .call("server.retryResourceTelemetry", json!({}))
        .await?;
    assert_eq!(again["accepted"], true);
    // The health first, then the reading the retry asked for.
    let cleared = stream.next().await?;
    assert_eq!(cleared["health"]["native"]["status"], "healthy");
    assert_eq!(cleared["health"]["restartCount"], 1);
    let read = stream.next().await.context("no reading")?;
    assert_eq!(pids(&read), [u64::from(SERVER), u64::from(CHILD)]);
    // The history began again.
    let older = server
        .call("server.getProcessResourceHistory", window)
        .await?;
    assert_eq!(older["retainedSampleCount"], 3);
    stream.end().await
}
