//! The errors of the device calls (`DeviceError` in `contracts/src/device.ts`)
//! and the ones only the service uses. `message` is upstream's `get message()`,
//! which also ends up in state snapshots and as the `cause` of other errors.

use serde_json::{Value, json};

use crate::model::Platform;

/// The `cause` of an error as upstream's codec writes a defect.
pub fn defect(name: &str, message: &str) -> Value {
    json!({ "name": name, "message": message })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationReason {
    CommandFailed,
    RequestFailed,
    InvalidPayload,
    SettingsFailed,
    HubRejected,
    PackageManagerMissing,
}

impl OperationReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::CommandFailed => "command_failed",
            Self::RequestFailed => "request_failed",
            Self::InvalidPayload => "invalid_payload",
            Self::SettingsFailed => "settings_failed",
            Self::HubRejected => "hub_rejected",
            Self::PackageManagerMissing => "package_manager_missing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootReason {
    DiskSpace,
    Timeout,
    LaunchFailed,
}

impl BootReason {
    const fn as_str(self) -> &'static str {
        match self {
            Self::DiskSpace => "disk_space",
            Self::Timeout => "timeout",
            Self::LaunchFailed => "launch_failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnavailableReason {
    Unsupported,
    HelperMissing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DeviceError {
    HostUnavailable {
        host_id: String,
        host_label: Option<String>,
        reason: String,
        cause: Option<Value>,
    },
    PlatformUnavailable {
        host_id: String,
        platform: Platform,
        reason: String,
    },
    NotFound {
        host_id: String,
        device_id: String,
    },
    Boot {
        host_id: String,
        device_id: String,
        reason: BootReason,
        diagnostics: Option<String>,
        cause: Value,
    },
    Operation {
        operation: String,
        reason: OperationReason,
        exit_code: Option<i64>,
        cause: Value,
    },
    ActionUnavailable {
        operation: String,
        platform: Platform,
        reason: UnavailableReason,
    },
}

impl DeviceError {
    pub fn unavailable(host_id: &str, reason: impl Into<String>) -> Self {
        Self::HostUnavailable {
            host_id: host_id.to_owned(),
            host_label: None,
            reason: reason.into(),
            cause: None,
        }
    }

    pub fn labelled(host_id: &str, label: &str, reason: impl Into<String>) -> Self {
        Self::HostUnavailable {
            host_id: host_id.to_owned(),
            host_label: Some(label.to_owned()),
            reason: reason.into(),
            cause: None,
        }
    }

    pub fn operation(operation: &str, reason: OperationReason, cause: Value) -> Self {
        Self::Operation {
            operation: operation.to_owned(),
            reason,
            exit_code: None,
            cause,
        }
    }

    pub const fn tag(&self) -> &'static str {
        match self {
            Self::HostUnavailable { .. } => "DeviceHostUnavailableError",
            Self::PlatformUnavailable { .. } => "DevicePlatformUnavailableError",
            Self::NotFound { .. } => "DeviceNotFoundError",
            Self::Boot { .. } => "DeviceBootError",
            Self::Operation { .. } => "DeviceOperationError",
            Self::ActionUnavailable { .. } => "DeviceActionUnavailableError",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::HostUnavailable {
                host_id,
                host_label,
                reason,
                ..
            } => {
                let name = host_label
                    .clone()
                    .unwrap_or_else(|| format!("Device host {host_id}"));
                format!("{name} is unavailable: {reason}")
            }
            Self::PlatformUnavailable {
                host_id,
                platform,
                reason,
            } => format!(
                "{} devices are unavailable on host {host_id}: {reason}",
                platform.as_str()
            ),
            Self::NotFound { host_id, device_id } => {
                format!("Device {device_id} was not found on host {host_id}.")
            }
            Self::Boot {
                device_id,
                reason,
                diagnostics,
                ..
            } => {
                let explanation = match reason {
                    BootReason::DiskSpace => {
                        "There is not enough free disk space on its device host."
                    }
                    BootReason::Timeout => "The device did not become ready in time.",
                    BootReason::LaunchFailed => "The simulator or emulator could not start.",
                };
                let summary = format!("Device {device_id} failed to boot: {explanation}");
                match diagnostics.as_deref().filter(|text| !text.is_empty()) {
                    Some(diagnostics) => format!("{summary}\n\n{diagnostics}"),
                    None => format!(
                        "{summary} The device host sent no details. Try again or open another \
                         device; if it keeps failing, check the device on that host."
                    ),
                }
            }
            Self::Operation {
                operation,
                reason,
                exit_code,
                ..
            } => {
                let explanation = match reason {
                    OperationReason::CommandFailed => {
                        let code = exit_code
                            .map(|code| format!(" (exit code {code})"))
                            .unwrap_or_default();
                        format!("The device command failed{code}.")
                    }
                    OperationReason::RequestFailed => {
                        "Could not communicate with device support. Try refreshing devices."
                            .to_owned()
                    }
                    OperationReason::InvalidPayload => {
                        "The device request could not be encoded.".to_owned()
                    }
                    OperationReason::SettingsFailed => {
                        "Could not read or save device settings.".to_owned()
                    }
                    OperationReason::HubRejected => {
                        "The device hub could not complete the request.".to_owned()
                    }
                    OperationReason::PackageManagerMissing => "Device support needs npm, which is \
                         not on the T3 server's PATH. Install npm (it comes with Node.js from \
                         nodejs.org), restart T3 Code, then retry."
                        .to_owned(),
                };
                format!("Device {operation} failed: {explanation}")
            }
            Self::ActionUnavailable {
                operation,
                platform,
                reason,
            } => match reason {
                UnavailableReason::HelperMissing => format!(
                    "Device {operation} requires a helper missing from this install. Set up \
                     device support again."
                ),
                UnavailableReason::Unsupported => format!(
                    "Device {operation} is not supported on {}.",
                    platform.as_str()
                ),
            },
        }
    }

    /// The error as the client decodes it.
    pub fn wire(&self) -> Value {
        let tag = self.tag();
        let mut value = match self {
            Self::HostUnavailable {
                host_id,
                host_label,
                reason,
                cause,
            } => {
                let mut value = json!({ "_tag": tag, "hostId": host_id });
                if let Some(label) = host_label {
                    value["hostLabel"] = json!(label);
                }
                value["reason"] = json!(reason);
                if let Some(cause) = cause {
                    value["cause"] = cause.clone();
                }
                value
            }
            Self::PlatformUnavailable {
                host_id,
                platform,
                reason,
            } => json!({
                "_tag": tag, "hostId": host_id, "platform": platform, "reason": reason
            }),
            Self::NotFound { host_id, device_id } => {
                json!({ "_tag": tag, "hostId": host_id, "deviceId": device_id })
            }
            Self::Boot {
                host_id,
                device_id,
                reason,
                diagnostics,
                cause,
            } => {
                let mut value = json!({
                    "_tag": tag, "hostId": host_id, "deviceId": device_id,
                    "reason": reason.as_str()
                });
                if let Some(diagnostics) = diagnostics {
                    value["diagnostics"] = json!(diagnostics);
                }
                value["cause"] = cause.clone();
                value
            }
            Self::Operation {
                operation,
                reason,
                exit_code,
                cause,
            } => {
                let mut value = json!({
                    "_tag": tag, "operation": operation, "reason": reason.as_str()
                });
                if let Some(code) = exit_code {
                    value["exitCode"] = json!(code);
                }
                value["cause"] = cause.clone();
                value
            }
            Self::ActionUnavailable {
                operation,
                platform,
                reason,
            } => json!({
                "_tag": tag, "operation": operation, "platform": platform,
                "reason": match reason {
                    UnavailableReason::Unsupported => "unsupported",
                    UnavailableReason::HelperMissing => "helper_missing",
                }
            }),
        };
        if value.is_null() {
            value = json!({ "_tag": tag });
        }
        value
    }

    /// The error as the `cause` of another one.
    pub fn as_defect(&self) -> Value {
        defect(self.tag(), &self.message())
    }
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for DeviceError {}
