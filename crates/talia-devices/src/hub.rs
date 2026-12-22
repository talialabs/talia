//! Device operations for a host that runs expo-device-hub
//! (`DeviceHubOperations.ts`): what the hub lists, boots and pictures, with
//! `adb` and `emulator` where the hub does not say enough.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use hyper::Method;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::env::RunOptions;
use crate::error::{BootReason, DeviceError, OperationReason, defect};
use crate::host::{DeviceOperations, HostDevice, HostRun, HubEndpoint, Listing, OpenContext};
use crate::http::{Http, Reply};
use crate::model::Platform;

const BOOT_TIMEOUT: Duration = Duration::from_secs(180);
/// Outlasts the hub's own wait for adb, so its failure answer, which carries
/// the serial needed to stop that emulator, arrives.
const HUB_BOOT_REQUEST_TIMEOUT: Duration = Duration::from_secs(240);
const ANDROID_BOOT_COMPLETED_TIMEOUT: Duration = Duration::from_secs(120);
const ANDROID_BOOT_POLL: Duration = Duration::from_millis(1_500);
const ANDROID_WARMUP_TIMEOUT: Duration = Duration::from_secs(60);
const ANDROID_STREAM_POLL: Duration = Duration::from_secs(2);
const ANDROID_MAX_WARMUP_FAILURES: u32 = 2;
const ANDROID_EXIT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Room for two probes that confirm an exit, so no check overshoots.
const EXIT_CONFIRM_RESERVE: Duration = Duration::from_millis(2 * 2_000 + 1_500);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(20);
const ANDROID_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(45);
const ADB_DEVICES_TIMEOUT: Duration = Duration::from_secs(10);
const ANDROID_SPAWN_REGISTER_TIMEOUT: Duration = Duration::from_secs(30);
const LIST_TIMEOUT: Duration = Duration::from_secs(40);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

fn encode_component(text: &str) -> String {
    // A Rust string has no lone surrogate, which is all this refuses.
    talia_prims::js::encode_uri_component(text).unwrap_or_default()
}

const AVDMANAGER_LIST_FAILED: &str = "[android-utils] Failed to run `avdmanager list avd`";
const HUB_EMULATOR_PROCESS_ENDED: &str = "The emulator process for ";
const DEFAULT_DISPLAY_SCREENSHOT: &str = "f=$(mktemp -t t3-screenshot) || exit 1
trap 'rm -f \"$f\"' 0
xcrun simctl io \"$1\" screenshot --type=png \"$f\" >/dev/null && base64 -i \"$f\"";

fn pattern(source: &str) -> Regex {
    // Every pattern below is a literal of this file.
    #[allow(clippy::unwrap_used)]
    let regex = Regex::new(source).unwrap();
    regex
}

static SIMULATOR_LIST_FAILED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^\[apple-utils\] (?:Failed to (?:run `xcrun simctl list devices|parse JSON output:|list devices:)|`xcrun simctl list devices --json` did not respond within )",
    )
});
static COOLING_DOWN: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)cooling down after a failure"));
static EMULATOR_SERIAL: LazyLock<Regex> = LazyLock::new(|| pattern(r"^emulator-[0-9]+$"));
static GETPROP_LINE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\[([^\]]+)\]: \[(.*)\]$"));
static STACK_FRAME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s+at "));
static PLIST_PATH: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"/CoreSimulator/Devices/[^/]+/device\.plist:$"));
static PLIST_GONE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?:^Error:\s*ENOENT:|\bcode:\s*['"]ENOENT['"])"#));
static NO_SPACE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)insufficient.*(?:disk|space)|not enough.*(?:disk|space)|no space left")
});
static TIMED_OUT: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)timed? out|timeout"));
static IOS_VERSION: LazyLock<Regex> = LazyLock::new(|| pattern(r"^iOS ([0-9]+)"));

#[derive(Deserialize)]
struct HubDevice {
    id: String,
    name: String,
    version: String,
    platform: Platform,
    booted: bool,
    physical: bool,
}

impl From<HubDevice> for HostDevice {
    fn from(device: HubDevice) -> Self {
        Self {
            id: device.id,
            name: device.name,
            version: device.version,
            platform: device.platform,
            booted: device.booted,
            physical: device.physical,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct HubProblem {
    message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Deserialize)]
struct HubDeviceList {
    simulators: Vec<HubDevice>,
    emulators: Vec<HubDevice>,
    #[serde(default)]
    errors: Option<Vec<HubProblem>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct HubActionResult {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    serial: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    errors: Option<Vec<HubProblem>>,
}

impl HubActionResult {
    fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[derive(Debug, Deserialize)]
struct ServeEmuHealth {
    ok: bool,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// Cuts to 2000 UTF-16 units as upstream does, without half a surrogate pair.
fn bound(text: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= 2_000 {
        return text.to_owned();
    }
    let mut kept = units[..1_999].to_vec();
    if kept
        .last()
        .is_some_and(|unit| (0xd800..0xdc00).contains(unit))
    {
        kept.pop();
    }
    format!("{}…", String::from_utf16_lossy(&kept))
}

/// The lines of the hub's `error` before the first stack frame.
fn error_head(error: &str) -> String {
    error
        .lines()
        .take_while(|line| !STACK_FRAME.is_match(line))
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

const fn vendor(platform: Platform) -> &'static str {
    match platform {
        Platform::Ios => "/vendor/serve-sim",
        Platform::Android => "/vendor/serve-emu",
    }
}

fn runs_on_xcode26(version: &str) -> bool {
    IOS_VERSION
        .captures(version)
        .and_then(|found| found.get(1)?.as_str().parse::<u64>().ok())
        .is_some_and(|major| major <= 26)
}

/// What the host knows about its own toolchain.
#[async_trait]
pub trait HostFacts: Send + Sync {
    async fn available(&self, platform: Platform) -> bool;
    /// Whether AVDs can be listed. Phones need only adb.
    async fn avds_available(&self) -> bool;
}

pub struct HubOperations {
    pub host_id: String,
    pub hub: HubEndpoint,
    pub http: Http,
    pub run: Arc<dyn HostRun>,
    pub facts: Arc<dyn HostFacts>,
}

enum Call {
    Failed(Value),
}

impl HubOperations {
    fn headers(&self) -> Vec<(&'static str, String)> {
        self.hub
            .token
            .iter()
            .map(|token| ("authorization", format!("Bearer {token}")))
            .collect()
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        limit: Duration,
    ) -> Result<Reply, Call> {
        let url = format!("{}{path}", self.hub.origin);
        let owned = self.headers();
        let mut headers: Vec<(&str, &str)> = owned
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        if body.is_some() {
            headers.push(("content-type", "application/json"));
        }
        let body = body.map(|body| talia_json::stringify(body).into_bytes());
        match tokio::time::timeout(limit, self.http.send(method, &url, &headers, body)).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(error)) => Err(Call::Failed(defect("HttpClientError", &error.0))),
            Err(_) => Err(Call::Failed(defect("TimeoutError", "Operation timed out"))),
        }
    }

    /// A `2xx` answer read as `T`, or why not.
    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        limit: Duration,
        operation: &str,
    ) -> Result<T, DeviceError> {
        let failed =
            |cause: Value| DeviceError::operation(operation, OperationReason::RequestFailed, cause);
        let reply = self
            .request(method, path, body, limit)
            .await
            .map_err(|Call::Failed(cause)| failed(cause))?;
        if !reply.ok() {
            return Err(failed(defect(
                "HttpClientError",
                &format!("StatusCode: non 2xx status code ({})", reply.status),
            )));
        }
        serde_json::from_slice(&reply.body)
            .map_err(|error| failed(defect("HttpClientError", &format!("Decode: {error}"))))
    }

    async fn adb_devices(&self) -> Option<Vec<HostDevice>> {
        let listed = self
            .run
            .run("adb", &["devices", "-l"], RunOptions::default())
            .await;
        if listed.code != 0 {
            return None;
        }
        let serials: Vec<String> = listed
            .stdout
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let serial = parts.next()?;
                (parts.next() == Some("device")).then(|| serial.to_owned())
            })
            .collect();
        let mut devices = Vec::new();
        for serial in serials {
            let getprop = self
                .run
                .run(
                    "adb",
                    &["-s", &serial, "shell", "getprop"],
                    RunOptions::default(),
                )
                .await;
            let mut props = std::collections::HashMap::new();
            for line in getprop.stdout.lines() {
                if let Some(found) = GETPROP_LINE.captures(line.trim()) {
                    props.insert(found[1].to_owned(), found[2].to_owned());
                }
            }
            let prop = |name: &str| props.get(name).filter(|value| !value.is_empty());
            let emulator = ["ro.kernel.qemu", "ro.boot.qemu"]
                .iter()
                .any(|name| props.get(*name).is_some_and(|value| value == "1"));
            let avd = if emulator {
                let named = self
                    .run
                    .run(
                        "adb",
                        &["-s", &serial, "emu", "avd", "name"],
                        RunOptions::default(),
                    )
                    .await;
                named
                    .stdout
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty() && *line != "OK" && !line.starts_with("KO"))
                    .map(str::to_owned)
            } else {
                None
            };
            let name = if emulator {
                avd.unwrap_or_else(|| serial.clone())
            } else if let Some(model) = prop("ro.product.model") {
                prop("ro.product.manufacturer")
                    .into_iter()
                    .chain([model])
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                serial.clone()
            };
            let version = match prop("ro.build.version.release") {
                Some(release) if release.bytes().all(|b| b.is_ascii_digit()) => {
                    format!("Android {release}.0")
                }
                Some(release) => format!("Android {release}"),
                None => "Android".to_owned(),
            };
            devices.push(HostDevice {
                id: serial,
                name,
                version,
                platform: Platform::Android,
                booted: true,
                physical: !emulator,
            });
        }
        Some(devices)
    }

    async fn attach_ios(&self, udid: &str) -> Result<(), DeviceError> {
        let _: HubActionResult = self
            .json(
                Method::POST,
                &format!("{}/grid/api/start", vendor(Platform::Ios)),
                Some(&json!({ "udid": udid })),
                BOOT_TIMEOUT,
                "attach stream",
            )
            .await?;
        Ok(())
    }

    async fn adb_lists(&self, serial: &str, limit: Duration) -> Option<bool> {
        let listed = self
            .run
            .run(
                "adb",
                &["devices"],
                RunOptions {
                    timeout: Some(limit),
                    ..RunOptions::default()
                },
            )
            .await;
        (listed.code == 0).then(|| {
            listed
                .stdout
                .lines()
                .any(|line| line.split_whitespace().next() == Some(serial))
        })
    }

    async fn exited(&self, serial: &str, limit: Duration) -> bool {
        EMULATOR_SERIAL.is_match(serial)
            && !limit.is_zero()
            && self.adb_lists(serial, limit).await == Some(false)
    }

    async fn wait_until_listed(&self, serial: &str) -> bool {
        let deadline = Instant::now() + ANDROID_SPAWN_REGISTER_TIMEOUT;
        loop {
            if self.adb_lists(serial, ANDROID_EXIT_PROBE_TIMEOUT).await == Some(true) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(ANDROID_BOOT_POLL).await;
        }
    }

    /// Two omissions a poll apart, so a blip of adb is not read as an exit.
    async fn confirm_exited(&self, serial: &str, deadline: Instant) -> bool {
        let first =
            ANDROID_EXIT_PROBE_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
        if !self.exited(serial, first).await {
            return false;
        }
        if deadline.saturating_duration_since(Instant::now()) <= ANDROID_BOOT_POLL {
            return false;
        }
        tokio::time::sleep(ANDROID_BOOT_POLL).await;
        let second =
            ANDROID_EXIT_PROBE_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
        self.exited(serial, second).await
    }

    fn gone_during_boot(
        &self,
        device: &HostDevice,
        serial: &str,
        stage: &str,
        cause: Value,
    ) -> DeviceError {
        DeviceError::Boot {
            host_id: self.host_id.clone(),
            device_id: device.id.clone(),
            reason: BootReason::LaunchFailed,
            diagnostics: Some(bound(&format!(
                "The emulator process for \"{}\" ({serial}) exited {stage}.",
                device.name
            ))),
            cause,
        }
    }

    /// True once `sys.boot_completed=1`, false when a slow boot outlasts the
    /// deadline, an error only when the emulator is confirmed gone.
    async fn wait_boot_completed(
        &self,
        device: &HostDevice,
        serial: &str,
        deadline: Instant,
    ) -> Result<bool, DeviceError> {
        let probe_deadline = deadline
            .checked_sub(EXIT_CONFIRM_RESERVE)
            .unwrap_or(deadline);
        loop {
            let remaining = probe_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            let probe = self
                .run
                .run(
                    "adb",
                    &["-s", serial, "shell", "getprop", "sys.boot_completed"],
                    RunOptions {
                        timeout: Some(ADB_DEVICES_TIMEOUT.min(remaining)),
                        ..RunOptions::default()
                    },
                )
                .await;
            if probe.code == 0 && probe.stdout.trim() == "1" {
                return Ok(true);
            }
            if probe.code != 0 && self.confirm_exited(serial, deadline).await {
                let cause = json!({
                    "stdout": probe.stdout, "stderr": probe.stderr, "code": probe.code
                });
                return Err(self.gone_during_boot(device, serial, "before finishing boot", cause));
            }
            if probe_deadline.saturating_duration_since(Instant::now()) <= ANDROID_BOOT_POLL {
                tracing::warn!(serial, "timed out waiting for Android boot completion");
                return Ok(false);
            }
            tokio::time::sleep(ANDROID_BOOT_POLL).await;
        }
    }

    /// serve-emu starts capturing on `/health`. A failure leaves the device
    /// open without pictures; only a confirmed exit fails the boot.
    async fn warm_stream(
        &self,
        device: &HostDevice,
        serial: &str,
        deadline: Instant,
    ) -> Result<(), DeviceError> {
        let probe_deadline = deadline
            .checked_sub(EXIT_CONFIRM_RESERVE)
            .unwrap_or(deadline);
        let mut failures = 0;
        loop {
            let remaining = probe_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(());
            }
            let path = format!(
                "{}/health?device={}",
                vendor(Platform::Android),
                encode_component(serial)
            );
            let reply = match self.request(Method::GET, &path, None, remaining).await {
                Ok(reply) => reply,
                Err(Call::Failed(cause)) => {
                    if self.confirm_exited(serial, deadline).await {
                        return Err(self.gone_during_boot(
                            device,
                            serial,
                            "during stream warm-up",
                            cause,
                        ));
                    }
                    return Ok(());
                }
            };
            let body: Option<ServeEmuHealth> = serde_json::from_slice(&reply.body).ok();
            if reply.ok()
                && body.as_ref().is_some_and(|body| {
                    body.ok && body.status.as_deref().is_none_or(|s| s == "streaming")
                })
            {
                return Ok(());
            }
            if reply.status != 503 {
                return Ok(());
            }
            if self.confirm_exited(serial, deadline).await {
                let cause = serde_json::from_slice(&reply.body)
                    .unwrap_or_else(|_| json!({ "status": reply.status }));
                return Err(self.gone_during_boot(device, serial, "during stream warm-up", cause));
            }
            let cooling = body
                .as_ref()
                .and_then(|body| body.error.as_deref())
                .is_some_and(|error| COOLING_DOWN.is_match(error));
            if !cooling {
                failures += 1;
                if failures >= ANDROID_MAX_WARMUP_FAILURES {
                    return Ok(());
                }
            }
            if probe_deadline.saturating_duration_since(Instant::now()) <= ANDROID_STREAM_POLL {
                return Ok(());
            }
            tokio::time::sleep(ANDROID_STREAM_POLL).await;
        }
    }

    async fn post_shutdown(
        &self,
        path: &str,
        body: &Value,
        limit: Duration,
    ) -> Result<(), DeviceError> {
        let result: HubActionResult = self
            .json(Method::POST, path, Some(body), limit, "shutdown")
            .await?;
        if result.ok {
            Ok(())
        } else {
            Err(DeviceError::operation(
                "shutdown",
                OperationReason::HubRejected,
                result.value(),
            ))
        }
    }

    async fn default_display_screenshot(&self, udid: &str) -> Result<Vec<u8>, DeviceError> {
        let capture = self
            .run
            .run(
                "sh",
                &["-c", DEFAULT_DISPLAY_SCREENSHOT, "sh", udid],
                RunOptions {
                    timeout: Some(SCREENSHOT_TIMEOUT),
                    max_output_bytes: 64 * 1024 * 1024,
                    ..RunOptions::default()
                },
            )
            .await;
        if capture.code != 0 {
            return Err(DeviceError::Operation {
                operation: "screenshot".to_owned(),
                reason: OperationReason::CommandFailed,
                exit_code: Some(capture.code),
                cause: json!(capture.stderr.trim()),
            });
        }
        let text: String = capture.stdout.split_whitespace().collect();
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|error| {
                DeviceError::operation(
                    "screenshot",
                    OperationReason::CommandFailed,
                    defect("Error", &error.to_string()),
                )
            })
    }
}

#[async_trait]
impl DeviceOperations for HubOperations {
    async fn list(&self) -> Result<Listing, DeviceError> {
        let listed = tokio::time::timeout(
            LIST_TIMEOUT,
            self.json::<HubDeviceList>(
                Method::GET,
                "/api/devices",
                None,
                LIST_TIMEOUT + Duration::from_secs(1),
                "list",
            ),
        )
        .await;
        let Ok(listed) = listed else {
            let mut incomplete = Vec::new();
            for platform in [Platform::Ios, Platform::Android] {
                if self.facts.available(platform).await {
                    incomplete.push(platform);
                }
            }
            return Ok(Listing {
                detail: Some(format!(
                    "The device hub did not answer within {} seconds.",
                    LIST_TIMEOUT.as_secs()
                )),
                incomplete_platforms: incomplete,
                ..Listing::default()
            });
        };
        let list = listed?;
        let no_simulators = list.simulators.is_empty();
        let errors = list.errors.unwrap_or_default();
        let mut devices: Vec<HostDevice> = list
            .simulators
            .into_iter()
            .chain(list.emulators)
            .map(HostDevice::from)
            .collect();
        let android = self.facts.available(Platform::Android).await;
        let avds = android && self.facts.avds_available().await;
        let mut details: Vec<String> = errors
            .iter()
            .filter(|problem| {
                let message = problem.message.as_str();
                // The host summary already explains a missing Android SDK.
                if !android && message.starts_with("[android-utils] ") {
                    return false;
                }
                if !avds && message.starts_with(AVDMANAGER_LIST_FAILED) {
                    return false;
                }
                // CoreSimulator can retain deleted devices.
                !(message.starts_with("[apple-utils] Failed to read CoreSimulator plist at ")
                    && PLIST_PATH.is_match(message)
                    && PLIST_GONE.is_match(problem.error.as_deref().unwrap_or_default()))
            })
            .map(|problem| {
                let head = error_head(problem.error.as_deref().unwrap_or_default());
                if head.is_empty() {
                    bound(&problem.message)
                } else {
                    bound(&format!("{} {head}", problem.message))
                }
            })
            .collect();
        let mut incomplete_android = false;
        if android
            && errors
                .iter()
                .any(|problem| problem.message.starts_with(AVDMANAGER_LIST_FAILED))
        {
            match self.adb_devices().await {
                Some(found) => devices.extend(found),
                None => {
                    incomplete_android = true;
                    details.push("Could not list Android devices (adb devices -l).".to_owned());
                }
            }
        }
        if avds {
            let listed = self
                .run
                .run("emulator", &["-list-avds"], RunOptions::default())
                .await;
            if listed.code != 0 {
                incomplete_android = true;
                details.push(format!(
                    "Could not list Android virtual devices (emulator -list-avds, exit code {}). Discovered devices remain available.",
                    listed.code
                ));
            } else {
                for name in listed
                    .stdout
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                {
                    if !devices
                        .iter()
                        .any(|d| d.platform == Platform::Android && d.name == name)
                    {
                        devices.push(HostDevice {
                            id: name.to_owned(),
                            name: name.to_owned(),
                            version: "Android".to_owned(),
                            platform: Platform::Android,
                            booted: false,
                            physical: false,
                        });
                    }
                }
            }
        }
        let unlisted = no_simulators
            && errors
                .iter()
                .any(|problem| SIMULATOR_LIST_FAILED.is_match(&problem.message));
        let detail = details.join("\n");
        Ok(Listing {
            devices,
            detail: (!detail.is_empty()).then_some(detail),
            android_discovery_incomplete: incomplete_android,
            incomplete_platforms: if unlisted {
                vec![Platform::Ios]
            } else {
                Vec::new()
            },
        })
    }

    async fn boot(
        &self,
        device: &HostDevice,
        _context: &OpenContext,
    ) -> Result<String, DeviceError> {
        let result: HubActionResult = self
            .json(
                Method::POST,
                "/api/devices/boot",
                Some(&json!({
                    "platform": device.platform, "id": device.id, "name": device.name
                })),
                HUB_BOOT_REQUEST_TIMEOUT,
                "boot",
            )
            .await?;
        if !result.ok {
            return Err(self.boot_failed(device, &result).await);
        }
        let booted = result
            .serial
            .clone()
            .or_else(|| result.id.clone())
            .unwrap_or_else(|| device.id.clone());
        if device.platform == Platform::Ios {
            self.attach_ios(&device.id).await?;
        } else if !device.physical && EMULATOR_SERIAL.is_match(&booted) {
            let deadline = Instant::now() + ANDROID_BOOT_COMPLETED_TIMEOUT;
            if self.wait_boot_completed(device, &booted, deadline).await? {
                let deadline = Instant::now() + ANDROID_WARMUP_TIMEOUT;
                self.warm_stream(device, &booted, deadline).await?;
            }
        }
        Ok(booted)
    }

    async fn attach(&self, device: &HostDevice) -> Result<(), DeviceError> {
        match device.platform {
            Platform::Ios => self.attach_ios(&device.id).await,
            Platform::Android => Ok(()),
        }
    }

    async fn shutdown(&self, id: &str, platform: Platform) -> Result<(), DeviceError> {
        match platform {
            // serve-sim closes its capture session before `simctl shutdown`;
            // a simulator that is already off fails there.
            Platform::Ios => {
                let path = format!("{}/grid/api/shutdown", vendor(Platform::Ios));
                let Err(failed) = self
                    .post_shutdown(&path, &json!({ "udid": id }), REQUEST_TIMEOUT)
                    .await
                else {
                    return Ok(());
                };
                let listing = self.list().await?;
                let off = listing
                    .devices
                    .iter()
                    .find(|device| device.id == id)
                    .is_some_and(|device| !device.booted);
                if off { Ok(()) } else { Err(failed) }
            }
            Platform::Android => {
                let body = json!({ "platform": platform, "id": id });
                let Err(failed) = self
                    .post_shutdown("/api/devices/shutdown", &body, ANDROID_SHUTDOWN_TIMEOUT)
                    .await
                else {
                    return Ok(());
                };
                if self.exited(id, ADB_DEVICES_TIMEOUT).await {
                    Ok(())
                } else {
                    Err(failed)
                }
            }
        }
    }

    async fn screenshot(&self, device: &HostDevice) -> Result<Vec<u8>, DeviceError> {
        let path = format!(
            "{}/api/screenshot?device={}",
            vendor(device.platform),
            encode_component(&device.id)
        );
        let taken = match self
            .request(Method::POST, &path, None, SCREENSHOT_TIMEOUT)
            .await
        {
            Ok(reply) if reply.ok() => Ok(reply.body.to_vec()),
            Ok(reply) => Err(DeviceError::operation(
                "screenshot",
                OperationReason::HubRejected,
                defect(
                    "HttpClientError",
                    &format!("StatusCode: non 2xx status code ({})", reply.status),
                ),
            )),
            Err(Call::Failed(cause)) => Err(DeviceError::operation(
                "screenshot",
                OperationReason::RequestFailed,
                cause,
            )),
        };
        match taken {
            Err(DeviceError::Operation {
                reason: OperationReason::HubRejected,
                ..
            }) if device.platform == Platform::Ios && runs_on_xcode26(&device.version) => {
                self.default_display_screenshot(&device.id).await
            }
            other => other,
        }
    }
}

impl HubOperations {
    async fn boot_failed(&self, device: &HostDevice, result: &HubActionResult) -> DeviceError {
        let mut parts: Vec<&str> = Vec::new();
        parts.extend(result.error.as_deref());
        for problem in result.errors.iter().flatten() {
            parts.push(&problem.message);
            parts.extend(problem.error.as_deref());
        }
        let diagnostics = parts
            .into_iter()
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        // The hub leaves the emulator running when its wait for adb fails.
        if device.platform == Platform::Android
            && !device.physical
            && let Some(serial) = result.serial.as_deref()
            && EMULATOR_SERIAL.is_match(serial)
            && !result
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with(HUB_EMULATOR_PROCESS_ENDED))
        {
            if self.wait_until_listed(serial).await {
                if let Err(error) = self.shutdown(serial, device.platform).await {
                    tracing::warn!(serial, %error, "could not stop an emulator a failed boot left");
                }
            } else {
                tracing::warn!(
                    serial,
                    "the emulator a failed boot spawned never reached adb"
                );
            }
        }
        DeviceError::Boot {
            host_id: self.host_id.clone(),
            device_id: device.id.clone(),
            reason: if NO_SPACE.is_match(&diagnostics) {
                BootReason::DiskSpace
            } else if TIMED_OUT.is_match(&diagnostics) {
                BootReason::Timeout
            } else {
                BootReason::LaunchFailed
            },
            diagnostics: (!diagnostics.is_empty()).then(|| bound(&diagnostics)),
            cause: result.value(),
        }
    }
}
