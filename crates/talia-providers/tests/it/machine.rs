//! A machine in a temporary folder with the scripted `claude` instances of
//! `fixtures/scenarios.json`, laid out as `oracle/server-config.mjs` lays them
//! out for upstream's server.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_claude::ClaudeModels;
use talia_contracts::ServerSettings;
use talia_prims::ManualClock;
use talia_providers::{Host, Providers, Timeouts};
use tempfile::TempDir;

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn read(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(fixture(name)).unwrap()).unwrap()
}

pub struct Machine {
    _folder: TempDir,
    pub root: PathBuf,
    path: String,
    instances: Map<String, Value>,
    /// Stands for the server settings; tests change it as a user would.
    pub settings: Arc<std::sync::Mutex<Arc<ServerSettings>>>,
}

fn write(file: &Path, content: &Value) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    match content {
        Value::String(text) => std::fs::write(file, text),
        other => std::fs::write(file, other.to_string()),
    }
    .unwrap();
}

impl Machine {
    pub fn new() -> Self {
        let scenarios = read("scenarios.json");
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        for part in ["home", "base/userdata"] {
            std::fs::create_dir_all(root.join(part)).unwrap();
        }
        let mut instances = scenarios["others"].as_object().unwrap().clone();
        let mut path = "/usr/bin:/bin".to_owned();
        for scenario in scenarios["claude"].as_array().unwrap() {
            let name = scenario["name"].as_str().unwrap();
            let case = root.join("cases").join(name);
            for (file, content) in scenario["files"].as_object().unwrap() {
                write(&case.join(file), content);
            }
            // A link, not a copy: running a file just written can fail while
            // another thread forks.
            std::os::unix::fs::symlink(fixture("fake-claude"), case.join("claude")).unwrap();
            let mut config = scenario["config"].as_object().cloned().unwrap_or_default();
            if name == "claudeAgent" {
                path = format!("{}:{path}", case.display());
            } else {
                let binary = scenario["binary"].as_str().unwrap_or("claude");
                config.insert("binaryPath".into(), json!(case.join(binary)));
            }
            if scenario["home"] == true {
                config.insert("homePath".into(), json!(case.join("home")));
            }
            let mut entry = json!({"driver": "claudeAgent"});
            for key in ["displayName", "accentColor", "environment", "enabled"] {
                if let Some(value) = scenario.get(key) {
                    entry[key] = value.clone();
                }
            }
            if !config.is_empty() {
                entry["config"] = config.into();
            }
            instances.insert(name.to_owned(), entry);
        }
        let machine = Self {
            _folder: folder,
            root,
            path,
            instances,
            settings: Arc::new(std::sync::Mutex::new(Arc::new(
                talia_providers::config::default_settings(),
            ))),
        };
        machine.configure(|_| {});
        machine
    }

    /// Sets the server settings: the instances of the scenarios, altered.
    pub fn configure(&self, alter: impl FnOnce(&mut Map<String, Value>)) {
        let mut instances = self.instances.clone();
        alter(&mut instances);
        let settings = json!({"providerInstances": instances});
        *self.settings.lock().unwrap() = Arc::new(serde_json::from_value(settings).unwrap());
    }

    pub fn host(&self, timeouts: Timeouts) -> Host {
        let env = [
            ("PATH", OsString::from(&self.path)),
            ("HOME", self.root.join("home").into_os_string()),
        ];
        Host {
            models: Arc::new(ClaudeModels::bundled()),
            env: env
                .into_iter()
                .map(|(name, value)| (name.into(), value))
                .collect(),
            state_dir: self.root.join("base/userdata"),
            managed_dir: self.root.join("managed"),
            timeouts,
        }
    }

    pub fn providers(&self, clock: &Arc<ManualClock>, timeouts: Timeouts) -> Arc<Providers> {
        let settings = Arc::clone(&self.settings);
        let clock = Arc::clone(clock);
        Providers::new(
            self.host(timeouts),
            Arc::new(move || Arc::clone(&settings.lock().unwrap())),
            Arc::new(talia_kernel::DriverList::default),
            move || Arc::clone(&clock) as Arc<dyn talia_prims::Clock>,
            talia_app::Want::absent(),
        )
    }

    /// A scripted `claude` of its own under `cases/`, saying what these files
    /// say.
    pub fn case<'a>(&self, name: &str, files: impl Iterator<Item = (&'a String, &'a Value)>) {
        let case = self.root.join("cases").join(name);
        for (file, content) in files {
            write(&case.join(file), content);
        }
        std::os::unix::fs::symlink(fixture("fake-claude"), case.join("claude")).unwrap();
    }

    /// How often the scripted `claude` of a case ran `--version`.
    pub fn version_runs(&self, case: &str) -> usize {
        let runs = self.root.join("cases").join(case).join("runs");
        std::fs::read_to_string(runs)
            .unwrap_or_default()
            .lines()
            .filter(|line| *line == "--version")
            .count()
    }
}

/// Short limits for the cases whose CLI never answers.
pub fn impatient() -> Timeouts {
    Timeouts {
        version: Duration::from_secs(3),
        initialize: Duration::from_secs(3),
        settings: Duration::from_secs(1),
        usage: Duration::from_secs(1),
    }
}

/// A list as the recording has it: the machine's folder named `<root>`, and
/// without what differs from run to run.
pub fn comparable(provider: &Value, root: &Path) -> Value {
    let text = provider
        .to_string()
        .replace(&root.display().to_string(), "<root>");
    let mut provider: Value = serde_json::from_str(&text).unwrap();
    let provider_map = provider.as_object_mut().unwrap();
    provider_map.shift_remove("checkedAt");
    // talia reads no limits of a driver it does not run, not even to say that
    // it would need access to them.
    if provider["driver"] != "claudeAgent" {
        provider
            .as_object_mut()
            .unwrap()
            .shift_remove("usageLimits");
    } else if let Some(limits) = provider.get_mut("usageLimits") {
        limits["checkedAt"] = Value::Null;
    }
    if let Some(advisory) = provider.get_mut("versionAdvisory") {
        advisory["checkedAt"] = Value::Null;
    }
    provider
}
