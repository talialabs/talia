//! The agents' tools on a made-up host, compared with what upstream's tools
//! answered for the same world (`tests/upstream/tools.tail.ts`).

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use base64::Engine as _;
use serde_json::{Map, Value, json};
use talia_devices::{
    AgentBinding, AgentEndpoint, AgentReady, Availability, Deps, DeviceError, DeviceHost,
    DeviceOperations, DeviceService, DeviceTools, Flags, Helpers, HostDevice, HostError, HostKind,
    HostRun, HostSummary, HubEndpoint, Launchers, Listing, OnPhase, OpenContext, OpenInput,
    Platform, Ran, Ready, RunOptions, Settings,
};
use talia_kernel::{Cause, ThreadShells};
use talia_mcp::{Grant, ToolError, ToolOutput};
use talia_model::{ThreadId, ThreadShell};
use talia_prims::SystemClock;
use talia_provider::McpCapability;

const RECORDED: &str = include_str!("../expected/tools.json");
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn device(id: &str, platform: Platform, name: &str, version: &str, booted: bool) -> HostDevice {
    HostDevice {
        id: id.to_owned(),
        name: name.to_owned(),
        version: version.to_owned(),
        platform,
        booted,
        physical: false,
    }
}

/// A host whose devices are a table; `short` makes its screenshots unreadable.
#[derive(Clone)]
struct Host {
    short: bool,
}

#[async_trait]
impl DeviceOperations for Host {
    async fn list(&self) -> Result<Listing, DeviceError> {
        Ok(Listing {
            devices: vec![
                device("A1", Platform::Ios, "iPhone 17", "iOS 26.0", true),
                device("B2", Platform::Ios, "iPad", "iOS 26.0", false),
                device(
                    "emulator-5554",
                    Platform::Android,
                    "Pixel 9",
                    "Android 16",
                    true,
                ),
            ],
            ..Listing::default()
        })
    }

    async fn boot(&self, device: &HostDevice, _: &OpenContext) -> Result<String, DeviceError> {
        Ok(device.id.clone())
    }

    async fn attach(&self, _: &HostDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn shutdown(&self, _: &str, _: Platform) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn screenshot(&self, _: &HostDevice) -> Result<Vec<u8>, DeviceError> {
        if self.short {
            return Ok(vec![1, 2, 3]);
        }
        Ok(base64::engine::general_purpose::STANDARD
            .decode(PNG)
            .unwrap_or_default())
    }
}

#[async_trait]
impl HostRun for Host {
    async fn run(&self, _: &str, _: &[&str], _: RunOptions) -> Ran {
        Ran {
            stdout: " V....D libx264".to_owned(),
            stderr: String::new(),
            code: 0,
        }
    }
}

impl Host {
    fn ready(&self) -> Ready {
        Ready {
            node_path: "node".to_owned(),
            release_agent_session: None,
            hub: HubEndpoint {
                origin: "http://127.0.0.1:9".to_owned(),
                token: None,
            },
            devices: Arc::new(self.clone()),
            run: Arc::new(self.clone()),
            helpers: Helpers::default(),
            upstream: None,
        }
    }
}

#[async_trait]
impl DeviceHost for Host {
    fn id(&self) -> &str {
        "local"
    }

    fn label(&self) -> &str {
        "This machine"
    }

    async fn summary(&self) -> HostSummary {
        let available = |platform| Availability {
            platform,
            available: true,
            reason: None,
        };
        HostSummary {
            id: "local".to_owned(),
            label: "This machine".to_owned(),
            platforms: vec![available(Platform::Ios), available(Platform::Android)],
            tools: None,
            tool_inspection_error: None,
            hub_installed: true,
            agent_device_installed: true,
            kind: HostKind::Local,
        }
    }

    async fn platform_availability(&self, platform: Platform) -> Availability {
        Availability {
            platform,
            available: true,
            reason: None,
        }
    }

    async fn ensure_ready(&self, _: OnPhase) -> Result<Ready, HostError> {
        Ok(self.ready())
    }

    async fn ensure_agent_ready(&self, _: OnPhase) -> Result<AgentReady, HostError> {
        Ok(AgentReady {
            ready: self.ready(),
            agent: Some(AgentEndpoint {
                base_url: "http://127.0.0.1:9".to_owned(),
                token: "token".to_owned(),
                entry_path: "agent-device.mjs".to_owned(),
            }),
        })
    }

    async fn current(&self) -> Option<Ready> {
        Some(self.ready())
    }

    async fn stop_agent(&self) {}

    async fn stop(&self) {}
}

struct Switched(bool);

#[async_trait]
impl Settings for Switched {
    fn flags(&self) -> Flags {
        Flags {
            enabled: self.0,
            agent_access_enabled: true,
            onboarding_completed: true,
        }
    }

    async fn update(&self, _: Value) -> Result<(), String> {
        Ok(())
    }
}

struct Shims;

#[async_trait]
impl Launchers for Shims {
    async fn configure(
        &self,
        _: &str,
        _: Option<&str>,
        _: &AgentBinding,
    ) -> Result<String, DeviceError> {
        Ok("/state/device/hosts/local.json".to_owned())
    }

    async fn bind(&self, _: &str, _: &[String]) -> Result<String, DeviceError> {
        Ok("/state/device/targets/one session/agent-device".to_owned())
    }

    async fn prune(&self, _: &HashSet<String>) {}

    async fn release(&self, _: &str) {}
}

/// The caller's thread as upstream's test had it, and one more that works.
struct Threads(ThreadShell);

#[async_trait]
impl ThreadShells for Threads {
    async fn thread_shells(&self, ids: &[ThreadId]) -> Result<Vec<ThreadShell>, Cause> {
        Ok(ids
            .iter()
            .filter_map(|id| {
                if *id == self.0.id {
                    return Some(self.0.clone());
                }
                (id.as_str() == "thread-running").then(|| ThreadShell {
                    id: id.clone(),
                    title: "Fix login".to_owned(),
                    ..self.0.clone()
                })
            })
            .collect())
    }
}

fn grant(thread: &ThreadId, shell: &ThreadShell, access: bool) -> Grant {
    Grant {
        credential_id: "credential".to_owned(),
        thread_id: thread.clone(),
        instance_id: shell.provider_instance_id.clone(),
        subagent: false,
        capabilities: if access {
            BTreeSet::from([McpCapability::Device])
        } else {
            BTreeSet::new()
        },
        issued_at: 0,
    }
}

/// A result as the MCP endpoint puts it on the wire.
fn wire(result: Result<ToolOutput, ToolError>) -> Value {
    let output = |output: ToolOutput, failed: bool| {
        let mut value = json!({ "content": output.content });
        if let Some(structured) = output.structured {
            value["structuredContent"] = structured;
        }
        value["isError"] = json!(failed);
        value
    };
    match result {
        Ok(found) => output(found, false),
        Err(ToolError::Result(found)) => output(found, true),
        Err(ToolError::Failure { tag, text }) => json!({
            "_meta": { "website.effect/toolError": { "kind": "failure", "tag": tag } },
            "content": [{ "type": "text", "text": text }],
            "isError": true,
        }),
        Err(other) => json!({ "unexpected": format!("{other:?}") }),
    }
}

#[tokio::test]
async fn the_tools_answer_as_upstream_does() -> anyhow::Result<()> {
    let recorded: Value = serde_json::from_str(RECORDED)?;
    let shell: ThreadShell = serde_json::from_value(recorded["shell"].clone())?;
    let cases = recorded["cases"].as_array().cloned().unwrap_or_default();
    anyhow::ensure!(cases.len() >= 17, "the recording has lost cases");
    for case in &cases {
        let name = case["name"].as_str().unwrap_or_default();
        let service = DeviceService::new(Deps {
            settings: Arc::new(Switched(case["disabled"] != true)),
            clock: Arc::new(SystemClock::new()),
            hosts: vec![Arc::new(Host {
                short: case["shot"] == "short",
            })],
            installer: None,
            launchers: Some(Arc::new(Shims)),
        })
        .await;
        let tools = DeviceTools {
            service,
            shells: Some(Arc::new(Threads(shell.clone()))),
            folders: None,
        };
        // What is open beforehand is opened as its thread's agent would.
        for open in case["open"].as_array().into_iter().flatten() {
            let thread = ThreadId::try_from(open[0].as_str().unwrap_or_default().to_owned())?;
            let mut arguments = Map::new();
            arguments.insert("deviceId".to_owned(), open[1].clone());
            let grant = grant(&thread, &shell, true);
            let opened = tools.call("device_open", &grant, &arguments).await;
            anyhow::ensure!(opened.is_ok(), "{name}: {opened:?}");
        }
        let access = case["access"] != false;
        let arguments = case["arguments"].as_object().cloned().unwrap_or_default();
        let tool = case["tool"].as_str().unwrap_or_default();
        let answered = tools
            .call(tool, &grant(&shell.id, &shell, access), &arguments)
            .await;
        // Both as an agent of a thread here reads them.
        let (mut told, mut expected) = (wire(answered), case["result"].clone());
        talia_agent_names::texts(&mut told);
        talia_agent_names::texts(&mut expected);
        assert_eq!(told, expected, "{name}");
    }
    Ok(())
}

/// An SSH host beside [`Host`], whose connection can be lost.
struct Remote {
    host: Host,
    lost: Arc<AtomicBool>,
}

#[async_trait]
impl DeviceHost for Remote {
    fn id(&self) -> &str {
        "remote"
    }

    fn label(&self) -> &str {
        "Remote"
    }

    async fn summary(&self) -> HostSummary {
        HostSummary {
            id: "remote".to_owned(),
            label: "Remote".to_owned(),
            kind: HostKind::Ssh,
            ..self.host.summary().await
        }
    }

    async fn platform_availability(&self, platform: Platform) -> Availability {
        self.host.platform_availability(platform).await
    }

    async fn ensure_ready(&self, on_phase: OnPhase) -> Result<Ready, HostError> {
        self.host.ensure_ready(on_phase).await
    }

    async fn ensure_agent_ready(&self, on_phase: OnPhase) -> Result<AgentReady, HostError> {
        self.host.ensure_agent_ready(on_phase).await
    }

    async fn current(&self) -> Option<Ready> {
        if self.lost.load(Ordering::Relaxed) {
            return None;
        }
        self.host.current().await
    }

    async fn stop_agent(&self) {}

    async fn stop(&self) {}
}

#[tokio::test]
async fn a_thread_that_goes_closes_what_can_be_closed() -> anyhow::Result<()> {
    let lost = Arc::new(AtomicBool::new(false));
    let remote = Remote {
        host: Host { short: false },
        lost: lost.clone(),
    };
    let service = DeviceService::new(Deps {
        settings: Arc::new(Switched(true)),
        clock: Arc::new(SystemClock::new()),
        hosts: vec![Arc::new(remote), Arc::new(Host { short: false })],
        installer: None,
        launchers: Some(Arc::new(Shims)),
    })
    .await;
    // The host that will be lost is opened first, so that its close comes first.
    for host in ["remote", "local"] {
        let input = OpenInput {
            thread_id: "thread".to_owned(),
            host_id: Some(host.to_owned()),
            device_id: "A1".to_owned(),
            platform: Platform::Ios,
            boot: None,
        };
        let opened = service.open(input, OpenContext::default()).await;
        opened.map_err(|error| anyhow::anyhow!(error.message()))?;
    }
    lost.store(true, Ordering::Relaxed);
    assert!(service.close_thread("thread").await.is_err());
    let left: Vec<String> = service
        .state()
        .sessions
        .iter()
        .map(|session| session.host_id.clone())
        .collect();
    assert_eq!(left, ["remote"]);
    Ok(())
}
