//! Where `server.getHostResources` has its figures from: the files of Linux,
//! within the limits of the server's cgroup (`limits.rs`), or a Mac's programs
//! (`mac.rs`).

use std::path::PathBuf;

use talia_prims::Clock;

use crate::limits::{self, Files as _, Under};
use crate::mac::Mac;

pub(crate) enum Source {
    Linux(Under),
    Mac(Box<Mac>),
}

/// The processors at one moment.
pub(crate) enum Cpu {
    Linux(Option<limits::Cpu>),
    /// A Mac says how busy they were since it was last asked: this asked it.
    Mac,
}

/// The list of what is mounted.
pub(crate) enum Mounts {
    /// `/proc/self/mountinfo`.
    Linux(String),
    /// What `/sbin/mount` says.
    Mac(String),
}

pub(crate) struct Figures {
    pub utilization: Option<f64>,
    pub cpus: usize,
    pub total: u64,
    pub available: u64,
    pub mounts: Mounts,
}

fn kibibytes(meminfo: &str, name: &str) -> Option<u64> {
    limits::field(meminfo, name)?.checked_mul(1024)
}

fn processors() -> usize {
    std::thread::available_parallelism().map_or(0, usize::from)
}

impl Source {
    /// This machine's, whose `/` is `root`.
    pub(crate) fn here(root: PathBuf) -> Self {
        match cfg!(target_os = "macos") {
            true => Self::Mac(Box::new(Mac::new(root))),
            false => Self::Linux(Under(root)),
        }
    }

    pub(crate) fn cpu(&self) -> Cpu {
        match self {
            Self::Linux(files) => Cpu::Linux(limits::cpu(files)),
            Self::Mac(mac) => {
                mac.busy();
                Cpu::Mac
            }
        }
    }

    /// The figures now, `before` having been read `elapsed_ms` ago. `agents`
    /// is the slice of the agents, when they have one. `None` when the memory
    /// cannot be read.
    pub(crate) async fn figures(
        &self,
        clock: &dyn Clock,
        before: Cpu,
        elapsed_ms: i64,
        agents: Option<&str>,
    ) -> Option<Figures> {
        match self {
            Self::Linux(files) => {
                let after = limits::cpu(files);
                let (utilization, cpus) = match (before, after) {
                    (Cpu::Linux(Some(before)), Some(after)) => {
                        limits::utilization(&before, &after, elapsed_ms)
                    }
                    _ => (None, processors()),
                };
                let meminfo = files.read("/proc/meminfo");
                let total = kibibytes(&meminfo, "MemTotal:")?;
                let available = kibibytes(&meminfo, "MemAvailable:")?;
                let (total, available) = limits::memory(files, agents, total, available);
                Some(Figures {
                    utilization,
                    cpus,
                    total,
                    available,
                    mounts: Mounts::Linux(files.read("/proc/self/mountinfo")),
                })
            }
            Self::Mac(mac) => {
                let utilization = mac.busy();
                let (total, available) = mac.memory(clock).await?;
                Some(Figures {
                    utilization,
                    cpus: processors(),
                    total,
                    available,
                    mounts: Mounts::Mac(mac.output(clock, "sbin/mount", &[]).await),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::Value;
    use talia_prims::ManualClock;

    use super::*;
    use crate::resources::Resources;

    /// Upstream's answers, recorded by `tests/upstream/make-resources.mjs`.
    const EXPECTED: &str = include_str!("../tests/upstream/expected/resources.json");

    /// The files of a made-up machine at its first or second reading.
    fn lay(root: &Path, files: &Value, reading: usize) {
        for (path, readings) in files.as_object().expect("files") {
            let readings = readings.as_array().expect("readings");
            let text = &readings[reading.min(readings.len() - 1)];
            let path = root.join(path.trim_start_matches('/'));
            fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            fs::write(path, text.as_str().expect("text")).expect("written");
        }
    }

    /// A folder for `/` whose programs say what a Mac's said.
    fn mac(programs: &Value) -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("a folder");
        let say = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream/say.sh");
        let sysctl = ("/usr/sbin/sysctl", Value::from("34359738368\n"));
        let programs = programs.as_object().expect("programs");
        let programs = programs
            .iter()
            .map(|(path, said)| (path.as_str(), said.clone()));
        for (path, said) in programs.chain([sysctl]) {
            let path = root.path().join(path.trim_start_matches('/'));
            fs::create_dir_all(path.parent().expect("a folder")).expect("made");
            let file = path.file_name().expect("a name").to_string_lossy();
            let said_in = path.with_file_name(format!("{file}.said"));
            fs::write(said_in, said.as_str().expect("text")).expect("written");
            std::os::unix::fs::symlink(&say, &path).expect("linked");
        }
        root
    }

    fn recorded(machines: &str) -> Vec<Value> {
        let all: Value = serde_json::from_str(EXPECTED).expect("JSON");
        serde_json::from_value(all[machines].clone()).expect("machines")
    }

    #[tokio::test]
    async fn a_linux_machine_with_limits_is_read_as_upstream_reads_it() {
        let cases = recorded("linux");
        assert!(cases.len() >= 11);
        for case in cases {
            let root = tempfile::tempdir().expect("a folder");
            let source = Source::Linux(Under(root.path().to_owned()));
            lay(root.path(), &case["files"], 0);
            let before = source.cpu();
            lay(root.path(), &case["files"], 1);
            let clock = ManualClock::default();
            let slice = case["slice"].as_str();
            let figures = source.figures(&clock, before, 200, slice).await;
            let figures = figures.expect("read");
            let (name, expected) = (&case["name"], &case["snapshot"]);
            let busy = expected["cpuUtilization"].as_f64().expect("a share");
            let ours = figures.utilization.expect("a share");
            assert!((ours - busy).abs() < 1e-9, "{name}: {ours} {busy}");
            assert_eq!(figures.cpus as u64, expected["cpuCount"], "{name}");
            assert_eq!(figures.total, expected["totalMemoryBytes"], "{name}");
            assert_eq!(
                figures.available, expected["availableMemoryBytes"],
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_mac_is_read_from_its_programs() {
        for case in recorded("mac") {
            let root = mac(&case["programs"]);
            let resources = Arc::new(Resources::of(Source::Mac(Box::new(Mac::new(
                root.path().into(),
            )))));
            let clock = ManualClock::default();
            let asked = {
                let (resources, clock) = (Arc::clone(&resources), clock.clone());
                let base = root.path().to_owned();
                tokio::spawn(async move { resources.read(&clock, base).await })
            };
            clock.advance(Duration::ZERO).await;
            clock.advance(Duration::from_millis(200)).await;
            let ours = asked.await.expect("asked").expect("read");
            let expected = &case["snapshot"];
            let name = &case["name"];
            assert_eq!(
                ours["totalMemoryBytes"], expected["totalMemoryBytes"],
                "{name}"
            );
            assert!(ours["cpuUtilization"].is_f64(), "{name}: {ours}");
            // What `os.freemem` says upstream is this machine's own here.
            if case["programs"]["/usr/bin/vm_stat"] != "" {
                let available = &expected["availableMemoryBytes"];
                assert_eq!(ours["availableMemoryBytes"], *available, "{name}");
            }
            let disks = ours["disks"].as_array().expect("disks");
            let system = disks.iter().find(|disk| disk["mount"] == "/");
            assert_eq!(system.expect("the system's")["isT3Storage"], true, "{ours}");
        }
    }

    #[test]
    fn the_memory_of_a_mac_that_says_too_little_is_not_made_up() {
        let said = recorded("mac")[0]["programs"]["/usr/bin/vm_stat"].clone();
        let said = said.as_str().expect("text");
        assert_eq!(crate::mac::available_memory(said), Some(5_012_127_744));
        let without = said.replace("Pages speculative", "Pages other");
        assert_eq!(crate::mac::available_memory(&without), None);
        assert_eq!(crate::mac::available_memory(""), None);
    }
}
