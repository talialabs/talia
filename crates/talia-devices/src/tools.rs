//! The agents' tools `device_list`, `device_open`, `device_screenshot` and
//! `device_close` (`mcp/toolkits/device`). An agent reaches devices only with
//! the `device` capability, which the settings and its thread decide.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{Map, Value, json};
use talia_kernel::{ProjectFolders, ThreadShells};
use talia_mcp::{Grant, ToolError, ToolOutput};
use talia_model::{ThreadId, ThreadShell};
use talia_provider::McpCapability;

use crate::error::{DeviceError, OperationReason};
use crate::host::OpenContext;
use crate::model::{Device, HostKind, HostSummary, LOCAL_HOST_ID, Platform, State, Status};
use crate::service::DeviceService;
use crate::service::agent::{HostName, LocateError};
use crate::service::operations::{CloseInput, OpenInput};

pub const NAMES: [&str; 4] = [
    "device_list",
    "device_open",
    "device_screenshot",
    "device_close",
];

const ACCESS_OFF: &str = "Agent device access is turned off for this environment. Ask the user to \
                          turn on the Device hub and Agent device access in Settings > \
                          Integrations > Devices; it applies when the agent session next starts, \
                          such as in a new thread.";
const SUPPORT_OFF: &str = "Device support is off. Ask the user to enable it in the Device panel \
                           before installing or starting device tools.";
const NOT_READY: &str = "Agent device access requires enabled device support, agent access, and \
                         an available simulator platform on this host.";

enum Failed {
    Device(DeviceError),
    Unavailable(String),
    /// `OrchestratorMcpFailure`.
    Orchestrator(&'static str),
    Internal(String),
}

impl From<DeviceError> for Failed {
    fn from(error: DeviceError) -> Self {
        Self::Device(error)
    }
}

/// These tools fail with the message alone (upstream's `failureMode: "error"`).
impl From<Failed> for ToolError {
    fn from(failed: Failed) -> Self {
        let (tag, text) = match failed {
            Failed::Device(error) => (error.tag(), error.message()),
            Failed::Unavailable(reason) => ("DeviceToolUnavailableError", reason),
            Failed::Orchestrator(message) => ("OrchestratorMcpFailure", message.to_owned()),
            Failed::Internal(detail) => return Self::Internal(detail),
        };
        Self::Failure {
            tag: tag.to_owned(),
            text,
        }
    }
}

/// How the screenshot tool fails: an image tool's error result.
fn screenshot_failure(failed: Failed) -> ToolError {
    let (tag, message) = match failed {
        Failed::Device(error) => {
            let mut message = error.message();
            if let DeviceError::Operation {
                reason: OperationReason::HubRejected,
                ..
            } = error
            {
                message.push_str(
                    " Call device_list to check the device state, and device_open if it needs to \
                     be reopened.",
                );
            }
            (error.tag(), message)
        }
        Failed::Unavailable(reason) => ("DeviceToolUnavailableError", reason),
        Failed::Orchestrator(message) => ("OrchestratorMcpFailure", message.to_owned()),
        Failed::Internal(detail) => return ToolError::Internal(detail),
    };
    let error = json!({
        "_tag": tag, "operation": "screenshot", "failureCount": 1, "message": message,
    });
    ToolError::Result(ToolOutput {
        content: vec![json!({ "type": "text", "text": message })],
        structured: Some(json!({ "error": error })),
    })
}

/// The first `max` UTF-16 units, never half a character.
fn prefix(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (index, character) in text.char_indices() {
        units += character.len_utf16();
        if units > max {
            return &text[..index];
        }
    }
    text
}

fn argument<'a>(arguments: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    arguments.get(key).and_then(Value::as_str)
}

/// The id a `hostId` argument means: an id, or the one host with that label.
fn resolve_host_id(hosts: &[HostSummary], named: Option<&str>) -> Result<Option<String>, Failed> {
    let Some(named) = named.filter(|named| !named.is_empty()) else {
        return Ok(None);
    };
    if let Some(host) = hosts.iter().find(|host| host.id == named) {
        return Ok(Some(host.id.clone()));
    }
    let lower = named.to_lowercase();
    let labelled: Vec<&HostSummary> = hosts
        .iter()
        .filter(|host| host.label.to_lowercase() == lower)
        .collect();
    if let [only] = labelled.as_slice() {
        return Ok(Some(only.id.clone()));
    }
    let several = labelled.len() > 1;
    let candidates: Vec<&HostSummary> = if several {
        labelled
    } else {
        hosts.iter().collect()
    };
    let mut listed: Vec<String> = candidates
        .iter()
        .take(10)
        .map(|host| format!("{} ({})", prefix(&host.label, 64), host.id))
        .collect();
    if candidates.len() > 10 {
        listed.push(format!("{} more", candidates.len() - 10));
    }
    let listed = listed.join(", ");
    let selector = prefix(named, 128);
    Err(Failed::Unavailable(if several {
        format!("Several device hosts are named {selector}; pass one id: {listed}.")
    } else {
        let listed = if listed.is_empty() { "none" } else { &listed };
        format!("No device host {selector}. Known hosts: {listed}.")
    }))
}

fn names(hosts: &[HostName]) -> String {
    hosts
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn located(device_id: &str, error: LocateError) -> Failed {
    Failed::Unavailable(match error {
        LocateError::Ambiguous(hosts) => format!(
            "Device {device_id} is on more than one host: {}. Pass hostId.",
            names(&hosts)
        ),
        LocateError::OtherHost { host, hosts } => format!(
            "Device {device_id} is not on {host}. It is on {}; pass that hostId.",
            names(&hosts)
        ),
        LocateError::ListFailed(hosts) => {
            let hosts: Vec<String> = hosts
                .iter()
                .map(|(host, detail)| format!("{host} ({detail})"))
                .collect();
            format!(
                "Device {device_id} is not in the last device list, and listing devices failed \
                 on {}. Call device_list to retry.",
                hosts.join(", ")
            )
        }
    })
}

/// Why a host failed to start, if it did and said why.
fn failure<'a>(state: &'a State, host_id: &str) -> Option<&'a str> {
    let status = state.host_statuses.get(host_id)?;
    let detail = status.detail.as_ref()?.as_deref()?;
    (status.status == Status::Failed && !detail.is_empty()).then_some(detail)
}

const fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::Ios => "ios",
        Platform::Android => "android",
    }
}

fn pick_device(
    service: &DeviceService,
    state: &State,
    device_id: Option<&str>,
    platform: Option<Platform>,
    host_id: Option<&str>,
) -> Result<Device, Failed> {
    if let Some(device_id) = device_id {
        let found = service
            .locate_device(host_id, device_id)
            .map_err(|error| located(device_id, error))?;
        if let Some(found) = found {
            return Ok(found);
        }
        let name_of = |id: &str| HostName {
            id: id.to_owned(),
            label: state
                .hosts
                .iter()
                .find(|host| host.id == id)
                .map(|host| host.label.clone()),
        };
        let ids: Vec<&str> = match host_id {
            Some(id) => vec![id],
            None => state.hosts.iter().map(|host| host.id.as_str()).collect(),
        };
        let target = host_id.map_or_else(|| "any host".to_owned(), |id| name_of(id).to_string());
        let mut reason = vec![format!("No device {device_id} on {target}.")];
        reason.extend(ids.iter().filter_map(|id| {
            let detail = failure(state, id)?;
            Some(format!("{} failed to start: {detail}", name_of(id)))
        }));
        reason.push("Call device_list for current ids.".to_owned());
        return Err(Failed::Unavailable(reason.join(" ")));
    }
    let host_id = host_id.unwrap_or(LOCAL_HOST_ID);
    let candidates: Vec<&Device> = state
        .devices
        .iter()
        .filter(|device| {
            device.host_id == host_id && platform.is_none_or(|wanted| device.platform == wanted)
        })
        .collect();
    let Some(first) = candidates.first() else {
        return Err(Failed::Unavailable(
            match (failure(state, host_id), platform) {
                (Some(detail), _) => detail.to_owned(),
                (None, None) => {
                    "No simulators or emulators were found. Call device_list to see why.".to_owned()
                }
                (None, Some(platform)) => format!(
                    "No {} devices were found on host {host_id}. Call device_list to see why.",
                    platform_name(platform)
                ),
            },
        ));
    };
    if platform.is_none()
        && candidates
            .iter()
            .any(|device| device.platform != first.platform)
    {
        return Err(Failed::Unavailable(
            "Both iOS and Android devices are available; pass platform or deviceId.".to_owned(),
        ));
    }
    let booted = candidates.iter().find(|device| device.booted);
    Ok((*booted.unwrap_or(first)).clone())
}

/// A word of the command line agents are given.
fn shell_word(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:-".contains(c));
    if plain {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', r#"'"'"'"#))
    }
}

/// The text that tells the agent how to drive the device with its launcher,
/// which is bound to it and needs no target flags.
fn quick_start(
    device: &Device,
    command: &str,
    host: HostKind,
    install_directory: Option<&str>,
) -> String {
    let executable = shell_word(command);
    let run = |args: &str| format!("{executable} {args}");
    let ios = device.platform == Platform::Ios;
    let notes = match host {
        HostKind::Simlock => {
            let lease = if device.physical {
                "This is a real device leased from a Simlock pool (alpha in T3 Code). It is not \
                 wiped when the lease ends: Simlock removes apps that were not on it when it was \
                 enrolled (on an iPhone, not App Store or TestFlight apps) and leaves all other \
                 data, including keychain items, so call device_close with shutdown: true when \
                 you are done."
            } else {
                "This device is leased from a Simlock pool (alpha in T3 Code). The lease returns \
                 it to the pool, wiped, when it ends, so call device_close with shutdown: true \
                 when you are done. It starts with no apps installed."
            };
            match install_directory {
                Some(directory) => format!(
                    "{lease} agent-device accepts install for this lease only when run from \
                     {directory}."
                ),
                None => lease.to_owned(),
            }
        }
        HostKind::Eas => "This is an Expo Simulators session in the cloud. It bills the Expo \
                          account per minute until it stops, so call device_close with shutdown: \
                          true when you are done. It starts with no apps installed: \
                          install-from-source <url> installs a build from a URL (iOS needs a \
                          .tar.gz containing a .app), and install uploads one from this machine."
            .to_owned(),
        HostKind::Local | HostKind::Ssh if ios => {
            "First use builds an XCTest runner and can take a couple of minutes; later commands \
             are fast."
                .to_owned()
        }
        HostKind::Local | HostKind::Ssh => {
            "The Android snapshot helper installs itself on first use.".to_owned()
        }
    };
    let screenshot_note = if ios {
        "iOS saves 1x points; add --pixel-density <n> (3 on most iPhones) for device resolution, "
    } else {
        ""
    };
    [
        format!(
            "The user is watching {} ({}) in the Device panel.",
            device.name, device.version
        ),
        format!(
            "Drive it with {executable}. It is bound to this device and session, so it needs no \
             --platform, --udid, --serial, --config or --session flags. Use this exact path; \
             login shells may reset PATH."
        ),
        "Every app launch, deep link, tap, text entry, alert, setting, screenshot and recording \
         on this device goes through it. Run open <bundle-or-package-id> (apps lists them) \
         before snapshots, CLI screenshots or input; it starts the session they need. Use \
         device_screenshot just to look."
            .to_owned(),
        format!(
            "  {}  # restarts the app; Expo dev clients connect to their Metro, --metro-port \
             <port> picks it",
            run("open <bundle-or-package-id> --relaunch")
        ),
        format!("  {}", run("open <bundle-or-package-id> <deep-link-url>")),
        format!(
            "  {}  # accessibility tree with @eN refs",
            run("snapshot -i")
        ),
        format!("  {}", run("press \"@e3\" --settle")),
        format!("  {}", run("fill \"@e5\" \"text\" --settle")),
        format!("  {}", run("alert accept")),
        format!(
            "  {}  # also text-size, permission grant <name>",
            run("settings appearance dark")
        ),
        format!(
            "  {}  # {screenshot_note}or call device_screenshot to look",
            run("screenshot /tmp/shot.png")
        ),
        format!(
            "  {}  # then record stop",
            run("record start --scope device /tmp/run.mp4")
        ),
        format!("  {}", run("install <app> <path-to-.app-or-.apk>")),
        format!(
            "Prefer snapshot refs over coordinates. Run {executable} help <command> for flags and \
             {executable} help workflow for guides."
        ),
        "Do not use simctl, idb, adb or ssh for those actions. They stay fine for builds, \
         installs, code sync, Metro, port forwards, logs, test runners and what this command \
         cannot do; come back to it for every UI action and screenshot so the user can watch."
            .to_owned(),
        "Each device_open returns its own command; opening another device does not retarget this \
         one."
            .to_owned(),
        "The command is removed when the device closes or T3 Code restarts. If it is missing, \
         call device_open again."
            .to_owned(),
        notes,
    ]
    .join("\n")
}

/// Width and height from the header of a PNG; zeros for anything else.
fn png_dimensions(png: &[u8]) -> (u32, u32) {
    let word = |at: usize| {
        png.get(at..at + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_be_bytes)
    };
    let is_png = png.len() >= 24
        && word(0) == Some(0x8950_4e47)
        && word(4) == Some(0x0d0a_1a0a)
        && word(12) == Some(0x4948_4452);
    match (is_png, word(16), word(20)) {
        (true, Some(width), Some(height)) => (width, height),
        _ => (0, 0),
    }
}

/// `threadWorkspaceRoot`: the thread's checkout, else its project's folder.
/// `None` when the thread or its project is gone, or cannot be read.
pub(crate) async fn thread_workspace_root(
    shells: Option<&Arc<dyn ThreadShells>>,
    folders: Option<&Arc<dyn ProjectFolders>>,
    thread_id: &ThreadId,
) -> Option<String> {
    let found = shells?.thread_shells(std::slice::from_ref(thread_id)).await;
    let shell = found.ok()?.into_iter().next()?;
    if let Some(path) = &shell.worktree_path {
        return Some(path.to_string());
    }
    folders?.workspace_root(&shell.project_id).await.ok()?
}

/// The tools on a device service.
pub struct DeviceTools {
    pub service: Arc<DeviceService>,
    pub shells: Option<Arc<dyn ThreadShells>>,
    pub folders: Option<Arc<dyn ProjectFolders>>,
}

impl DeviceTools {
    /// Runs one of [`NAMES`] for the agent `grant` was given to.
    pub async fn call(
        &self,
        name: &str,
        grant: &Grant,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        match name {
            "device_list" => self.list(grant, arguments).await.map_err(Into::into),
            "device_open" => self.open(grant, arguments).await.map_err(Into::into),
            "device_screenshot" => self
                .screenshot(grant, arguments)
                .await
                .map_err(screenshot_failure),
            "device_close" => self.close(grant, arguments).await.map_err(Into::into),
            other => Err(ToolError::Internal(format!("no device tool {other}"))),
        }
    }

    fn access(grant: &Grant) -> Result<(), Failed> {
        if grant.capabilities.contains(&McpCapability::Device) {
            return Ok(());
        }
        Err(Failed::Unavailable(ACCESS_OFF.to_owned()))
    }

    /// The thread's row, `None` for one that is gone.
    async fn shell(&self, thread_id: &ThreadId) -> Result<Option<ThreadShell>, String> {
        let shells = self.shells.as_ref().ok_or("no thread rows")?;
        let found = shells.thread_shells(std::slice::from_ref(thread_id)).await;
        let found = found.map_err(|error| error.to_string())?;
        Ok(found.into_iter().next())
    }

    /// Only an agent whose thread is at work may change anything
    /// (`assertLiveCaller`).
    async fn acting(&self, grant: &Grant) -> Result<(), Failed> {
        let shell = self
            .shell(&grant.thread_id)
            .await
            .map_err(Failed::Internal)?
            .ok_or(Failed::Orchestrator("The calling thread was not found."))?;
        let live = shell.archived_at.is_none()
            && shell.provider_instance_id == grant.instance_id
            && (shell.active_run_id.is_some()
                || talia_rules::has_pending_background_subagent(
                    &shell.pending_background_tasks,
                    Some(grant.instance_id.as_str()),
                ));
        if live {
            return Ok(());
        }
        Err(Failed::Orchestrator(
            "The calling provider no longer owns an active thread run.",
        ))
    }

    async fn list(
        &self,
        grant: &Grant,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, Failed> {
        Self::access(grant)?;
        let state = self.service.list().await;
        if state.host_status == Status::Disabled {
            return Err(Failed::Unavailable(SUPPORT_OFF.to_owned()));
        }
        let host_id = resolve_host_id(&state.hosts, argument(arguments, "hostId"))?;
        let wanted = |id: &str| host_id.as_deref().is_none_or(|host| host == id);
        let mut statuses = state.host_statuses.clone();
        statuses.retain(wanted);
        let open: Vec<Value> = state
            .sessions
            .iter()
            .filter(|session| {
                session.thread_id == grant.thread_id.as_str() && wanted(&session.host_id)
            })
            .map(|session| json!({ "hostId": session.host_id, "deviceId": session.device_id }))
            .collect();
        let hosts: Vec<&HostSummary> = state.hosts.iter().filter(|h| wanted(&h.id)).collect();
        let devices: Vec<&Device> = state
            .devices
            .iter()
            .filter(|device| wanted(&device.host_id))
            .collect();
        Ok(json!({
            "hostStatuses": statuses,
            "hosts": hosts,
            "devices": devices,
            "open": open,
        })
        .into())
    }

    /// The folder the thread works in, which some hosts need.
    async fn workspace_root(&self, thread_id: &ThreadId) -> Option<String> {
        thread_workspace_root(self.shells.as_ref(), self.folders.as_ref(), thread_id).await
    }

    /// `agent-device` refuses a device another session holds, and a thread keeps
    /// its session after its run ends. Releases the claims of threads that are
    /// not working and names the rest.
    async fn settle_claims(&self, thread_id: &str, host_id: &str, device_id: &str) -> Vec<String> {
        let mut holders = Vec::new();
        for claim in self
            .service
            .agent_claims(thread_id, host_id, device_id)
            .await
        {
            let mut holder = None;
            // Read once nothing can open or close, so that a holder that resumed
            // keeps its session. An unreadable thread counts as working.
            let idle = async {
                let Ok(id) = ThreadId::try_from(claim.thread_id.clone()) else {
                    return false;
                };
                let Ok(shell) = self.shell(&id).await else {
                    holder = Some(claim.thread_id.clone());
                    return false;
                };
                let Some(thread) = shell else {
                    holder = Some(claim.thread_id.clone());
                    return true;
                };
                holder = Some(format!("'{}' ({})", prefix(&thread.title, 64), id.as_str()));
                thread.active_run_id.is_none()
                    && !talia_rules::background_work_holds_completion(
                        &thread.pending_background_tasks,
                    )
            };
            let released = self
                .service
                .release_idle_claim(&claim, idle)
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not release an idle thread's device claim");
                    false
                });
            // No holder means the claim was gone before the check.
            if !released {
                holders.extend(holder);
            }
        }
        holders
    }

    async fn open(
        &self,
        grant: &Grant,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, Failed> {
        self.acting(grant).await?;
        Self::access(grant)?;
        let state = self.service.list().await;
        if state.host_status == Status::Disabled {
            return Err(Failed::Unavailable(SUPPORT_OFF.to_owned()));
        }
        let host_id = resolve_host_id(&state.hosts, argument(arguments, "hostId"))?;
        let platform = match argument(arguments, "platform") {
            Some("ios") => Some(Platform::Ios),
            Some("android") => Some(Platform::Android),
            _ => None,
        };
        let target = pick_device(
            &self.service,
            &state,
            argument(arguments, "deviceId"),
            platform,
            host_id.as_deref(),
        )?;
        // Consent and agent connectivity come before booting or a session.
        if self
            .service
            .agent_readiness_if_supported(Some(&target.host_id))
            .await?
            .is_none()
        {
            return Err(Failed::Unavailable(NOT_READY.to_owned()));
        }
        let thread_id = grant.thread_id.as_str();
        let input = OpenInput {
            thread_id: thread_id.to_owned(),
            host_id: Some(target.host_id.clone()),
            device_id: target.id.clone(),
            platform: target.platform,
            boot: None,
        };
        let context = OpenContext {
            workspace_root: self.workspace_root(&grant.thread_id).await,
        };
        let session = self
            .service
            .open(input, context)
            .await
            .map_err(|error| match &error {
                DeviceError::Operation {
                    operation, cause, ..
                } if operation == "list" => {
                    let listing = (cause["name"] == "DeviceListFailedError")
                        .then(|| cause["message"].as_str())
                        .flatten();
                    let message = listing.map_or_else(|| error.message(), str::to_owned);
                    Failed::Unavailable(format!("{message} Call device_list to retry."))
                }
                _ => Failed::Device(error),
            })?;
        let after = self.service.state();
        // The opened device: Android ids change on boot, and some hosts' devices
        // exist only once their session runs.
        let device = after
            .devices
            .iter()
            .find(|device| device.host_id == session.host_id && device.id == session.device_id)
            .cloned()
            .unwrap_or(target);
        let holders = self
            .settle_claims(thread_id, &session.host_id, &session.device_id)
            .await;
        let agent = self
            .service
            .agent_target(thread_id, &session.host_id, &session.device_id)
            .await?;
        let host = after
            .hosts
            .iter()
            .find(|host| host.id == device.host_id)
            .map_or(HostKind::Local, |host| host.kind);
        let mut target_args: Vec<String> = Vec::new();
        if let Some(id) = &agent.agent_device_id {
            let flag = match device.platform {
                Platform::Ios => "--udid",
                Platform::Android => "--serial",
            };
            let platform = platform_name(device.platform);
            target_args.extend(["--platform", platform, flag, id].map(str::to_owned));
        }
        target_args.extend(agent.args.iter().cloned());
        let launcher = self
            .service
            .agent_launcher(
                thread_id,
                &session.host_id,
                &session.device_id,
                &target_args,
            )
            .await?;
        let Some(command) = launcher else {
            return Err(Failed::Unavailable(
                "The device was closed while device_open was preparing it. Call device_open again \
                 only if you still need it."
                    .to_owned(),
            ));
        };
        let mut lines = Vec::new();
        match holders.as_slice() {
            [] => {}
            [holder] => lines.push(format!(
                "Thread {holder} also has this device open and may be driving it. If a command \
                 fails with DEVICE_IN_USE, open another device from device_list or wait for that \
                 thread."
            )),
            several => lines.push(format!(
                "Threads {} also have this device open and may be driving it. If a command fails \
                 with DEVICE_IN_USE, open another device from device_list or wait for those \
                 threads.",
                several.join(", ")
            )),
        }
        lines.push(quick_start(
            &device,
            &command,
            host,
            agent.install_directory.as_deref(),
        ));
        Ok(json!({
            "device": device,
            "agentDevice": {
                "command": command,
                "targetArgs": target_args,
                "session": agent.session,
            },
            "quickStart": lines.join("\n"),
        })
        .into())
    }

    async fn screenshot(
        &self,
        grant: &Grant,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, Failed> {
        Self::access(grant)?;
        let thread_id = grant.thread_id.as_str();
        let host_id = match argument(arguments, "hostId") {
            None => None,
            named => resolve_host_id(&self.service.state().hosts, named)?,
        };
        let device_id = argument(arguments, "deviceId");
        let target = match device_id {
            None => self
                .service
                .sessions_for_thread(thread_id)
                .into_iter()
                .rfind(|session| host_id.as_ref().is_none_or(|host| &session.host_id == host)),
            Some(device_id) => self
                .service
                .locate_session(thread_id, host_id.as_deref(), device_id)
                .map_err(|error| located(device_id, error))?,
        };
        let Some(target) = target else {
            return Err(Failed::Unavailable(match device_id {
                None => "No device is open in this thread. Call device_open first.".to_owned(),
                Some(id) => {
                    format!("Device {id} is not open in this thread. Call device_open first.")
                }
            }));
        };
        let (device, png) = self
            .service
            .screenshot(Some(&target.host_id), &target.device_id)
            .await?;
        let (width, height) = png_dimensions(&png);
        let metadata = json!({
            "device": device,
            "screenshot": { "mimeType": "image/png", "width": width, "height": height },
        });
        let data = base64::engine::general_purpose::STANDARD.encode(&png);
        Ok(ToolOutput {
            content: vec![
                json!({ "type": "text", "text": talia_json::stringify(&metadata) }),
                json!({ "type": "image", "data": data, "mimeType": "image/png" }),
            ],
            structured: Some(metadata),
        })
    }

    async fn close(
        &self,
        grant: &Grant,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, Failed> {
        self.acting(grant).await?;
        Self::access(grant)?;
        let thread_id = grant.thread_id.as_str();
        let device_id = argument(arguments, "deviceId");
        let named = match argument(arguments, "hostId") {
            None => None,
            named => resolve_host_id(&self.service.state().hosts, named)?,
        };
        let open = match device_id {
            None => None,
            Some(device_id) => self
                .service
                .locate_session(thread_id, named.as_deref(), device_id)
                .map_err(|error| located(device_id, error))?,
        };
        self.service
            .close(CloseInput {
                thread_id: thread_id.to_owned(),
                host_id: open.map(|session| session.host_id.clone()).or(named),
                device_id: device_id.map(str::to_owned),
                shutdown: arguments.get("shutdown").and_then(Value::as_bool),
            })
            .await?;
        Ok(json!({}).into())
    }
}
