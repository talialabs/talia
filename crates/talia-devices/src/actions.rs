//! Typed settings and actions of a booted device (`DeviceActions.ts`).
//! serve-sim's own socket takes shell commands, so the panel only ever sends
//! these.

use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::env::{Ran, RunOptions};
use crate::error::{DeviceError, OperationReason, UnavailableReason};
use crate::host::Ready;
use crate::model::Platform;

#[derive(Clone, Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Action {
    SetAppearance {
        value: String,
    },
    SetTextSize {
        value: String,
    },
    SetToggle {
        setting: String,
        value: bool,
    },
    SetLiquidGlass {
        value: String,
    },
    SetColorFilter {
        value: String,
    },
    SetOrientation {
        value: String,
    },
    SetLocation {
        latitude: f64,
        longitude: f64,
    },
    ClearLocation,
    SetPermission {
        app_id: String,
        permission: String,
        decision: String,
    },
    OpenUrl {
        url: String,
    },
    LaunchApp {
        app_id: String,
    },
    TerminateApp {
        app_id: String,
    },
    Shake,
    SendPush {
        app_id: String,
        payload: Value,
    },
}

impl Action {
    const fn name(&self) -> &'static str {
        match self {
            Self::SetAppearance { .. } => "setAppearance",
            Self::SetTextSize { .. } => "setTextSize",
            Self::SetToggle { .. } => "setToggle",
            Self::SetLiquidGlass { .. } => "setLiquidGlass",
            Self::SetColorFilter { .. } => "setColorFilter",
            Self::SetOrientation { .. } => "setOrientation",
            Self::SetLocation { .. } => "setLocation",
            Self::ClearLocation => "clearLocation",
            Self::SetPermission { .. } => "setPermission",
            Self::OpenUrl { .. } => "openUrl",
            Self::LaunchApp { .. } => "launchApp",
            Self::TerminateApp { .. } => "terminateApp",
            Self::Shake => "shake",
            Self::SendPush { .. } => "sendPush",
        }
    }

    fn supported(&self, platform: Platform) -> bool {
        match self {
            Self::SetToggle { setting, .. } => match platform {
                Platform::Ios => [
                    "reduceMotion",
                    "increaseContrast",
                    "reduceTransparency",
                    "showBorders",
                    "voiceOver",
                ]
                .contains(&setting.as_str()),
                Platform::Android => ["reduceMotion", "networkEnabled"].contains(&setting.as_str()),
            },
            Self::SetAppearance { .. }
            | Self::SetTextSize { .. }
            | Self::SetLocation { .. }
            | Self::ClearLocation
            | Self::SetPermission { .. }
            | Self::OpenUrl { .. }
            | Self::LaunchApp { .. }
            | Self::TerminateApp { .. } => true,
            Self::SetLiquidGlass { .. } | Self::SetColorFilter { .. } | Self::SendPush { .. } => {
                platform == Platform::Ios
            }
            Self::SetOrientation { .. } => platform == Platform::Android,
            Self::Shake => false,
        }
    }
}

fn unsupported(operation: &str, platform: Platform) -> DeviceError {
    DeviceError::ActionUnavailable {
        operation: operation.to_owned(),
        platform,
        reason: UnavailableReason::Unsupported,
    }
}

fn output(operation: &str, ran: Ran) -> Result<String, DeviceError> {
    if ran.code == 0 {
        Ok(ran.stdout)
    } else {
        Err(DeviceError::Operation {
            operation: operation.to_owned(),
            reason: OperationReason::CommandFailed,
            exit_code: Some(ran.code),
            cause: json!({ "stdout": ran.stdout, "stderr": ran.stderr, "code": ran.code }),
        })
    }
}

async fn run(
    ready: &Ready,
    command: &str,
    args: &[&str],
    operation: &str,
) -> Result<String, DeviceError> {
    let ran = ready.run.run(command, args, RunOptions::default()).await;
    output(operation, ran)
}

async fn simctl(
    ready: &Ready,
    udid: &str,
    args: &[&str],
    operation: &str,
) -> Result<String, DeviceError> {
    let mut all = vec!["simctl"];
    all.extend(args.first().copied());
    all.push(udid);
    all.extend(args.iter().skip(1).copied());
    run(ready, "xcrun", &all, operation).await
}

async fn ax_settings(ready: &Ready, udid: &str, args: &[&str]) -> Result<String, DeviceError> {
    let Some(helper) = ready.helpers.serve_sim_ax_settings.as_deref() else {
        return Err(DeviceError::ActionUnavailable {
            operation: "accessibility".to_owned(),
            platform: Platform::Ios,
            reason: UnavailableReason::HelperMissing,
        });
    };
    let mut all = vec!["simctl", "spawn", udid, helper];
    all.extend_from_slice(args);
    run(ready, "xcrun", &all, "accessibility").await
}

fn ios_text_size(value: &str) -> &'static str {
    match value {
        "small" => "small",
        "large" => "extra-extra-large",
        "extra-large" => "accessibility-large",
        _ => "large",
    }
}

fn android_text_size(value: &str) -> &'static str {
    match value {
        "small" => "0.85",
        "large" => "1.15",
        "extra-large" => "1.3",
        _ => "1.0",
    }
}

fn text_size_from_ios(category: &str) -> &'static str {
    match category {
        "small" => "small",
        "large" => "default",
        "extra-extra-large" => "large",
        "accessibility-large" => "extra-large",
        _ if category.starts_with("accessibility") => "extra-large",
        "extra-small" | "medium" => "small",
        _ if category.contains("extra") => "large",
        _ => "default",
    }
}

fn text_size_from_android(scale: f64) -> &'static str {
    if scale <= 0.9 {
        "small"
    } else if scale >= 1.25 {
        "extra-large"
    } else if scale >= 1.1 {
        "large"
    } else {
        "default"
    }
}

const fn android_permissions(permission: &str) -> Option<&'static [&'static str]> {
    match permission.as_bytes() {
        b"camera" => Some(&["android.permission.CAMERA"]),
        b"microphone" => Some(&["android.permission.RECORD_AUDIO"]),
        b"photos" => Some(&[
            "android.permission.READ_MEDIA_IMAGES",
            "android.permission.READ_EXTERNAL_STORAGE",
        ]),
        b"contacts" => Some(&[
            "android.permission.READ_CONTACTS",
            "android.permission.WRITE_CONTACTS",
        ]),
        b"calendar" => Some(&[
            "android.permission.READ_CALENDAR",
            "android.permission.WRITE_CALENDAR",
        ]),
        b"location" => Some(&[
            "android.permission.ACCESS_FINE_LOCATION",
            "android.permission.ACCESS_COARSE_LOCATION",
        ]),
        b"notifications" => Some(&["android.permission.POST_NOTIFICATIONS"]),
        b"motion" => Some(&["android.permission.ACTIVITY_RECOGNITION"]),
        _ => None,
    }
}

fn gravity(orientation: &str) -> &'static str {
    match orientation {
        "landscape_left" => "9.81:0:0",
        "portrait_upside_down" => "0:-9.81:0",
        "landscape_right" => "-9.81:0:0",
        _ => "0:9.81:0",
    }
}

fn rotation(orientation: &str) -> &'static str {
    match orientation {
        "landscape_left" => "1",
        "portrait_upside_down" => "2",
        "landscape_right" => "3",
        _ => "0",
    }
}

/// A landscape-native tablet sits a quarter turn further along.
fn landscape_native(orientation: &str) -> &'static str {
    match orientation {
        "portrait" => "landscape_right",
        "landscape_left" => "portrait",
        "portrait_upside_down" => "landscape_left",
        _ => "portrait_upside_down",
    }
}

static WM_SIZE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"size: ([0-9]+)x([0-9]+)").ok());
static FOCUSED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"m(?:CurrentFocus|FocusedApp)=[A-Za-z0-9_]+\{[^ ]+ u[0-9]+ ([^/ ]+)/").ok()
});

fn is_landscape_native(wm_size: &str) -> bool {
    let Some(pattern) = WM_SIZE.as_ref() else {
        return false;
    };
    pattern.captures_iter(wm_size).last().is_some_and(|found| {
        found[1].parse::<u64>().unwrap_or(0) > found[2].parse::<u64>().unwrap_or(0)
    })
}

/// `adb shell` joins arguments without escaping before the device's shell
/// reads them.
fn shell_word(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if plain {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

async fn adb(
    ready: &Ready,
    serial: &str,
    args: &[&str],
    operation: &str,
) -> Result<String, DeviceError> {
    let mut all = vec!["-s", serial];
    all.extend_from_slice(args);
    run(ready, "adb", &all, operation).await
}

async fn shell(
    ready: &Ready,
    serial: &str,
    args: &[&str],
    operation: &str,
) -> Result<String, DeviceError> {
    let words: Vec<String> = args.iter().map(|arg| shell_word(arg)).collect();
    let mut all = vec!["shell"];
    all.extend(words.iter().map(String::as_str));
    adb(ready, serial, &all, operation).await
}

fn number(value: f64) -> String {
    talia_json::stringify(&json!(value))
}

pub async fn run_action(
    ready: &Ready,
    platform: Platform,
    device_id: &str,
    action: &Action,
) -> Result<(), DeviceError> {
    if !action.supported(platform) {
        return Err(unsupported(action.name(), platform));
    }
    match platform {
        Platform::Ios => ios(ready, device_id, action).await,
        Platform::Android => android(ready, device_id, action).await,
    }
}

async fn ios(ready: &Ready, udid: &str, action: &Action) -> Result<(), DeviceError> {
    match action {
        Action::SetAppearance { value } => {
            simctl(ready, udid, &["ui", "appearance", value], "appearance").await?;
        }
        Action::SetTextSize { value } => {
            let size = ios_text_size(value);
            simctl(ready, udid, &["ui", "content_size", size], "text size").await?;
        }
        Action::SetToggle { setting, value } => {
            if setting == "increaseContrast" {
                let state = if *value { "enabled" } else { "disabled" };
                simctl(
                    ready,
                    udid,
                    &["ui", "increase_contrast", state],
                    "increase contrast",
                )
                .await?;
            } else {
                let option = match setting.as_str() {
                    "reduceMotion" => "reduce-motion",
                    "reduceTransparency" => "reduce-transparency",
                    "showBorders" => "show-borders",
                    _ => "voiceover",
                };
                let state = if *value { "on" } else { "off" };
                ax_settings(ready, udid, &["set", option, state]).await?;
            }
        }
        Action::SetLiquidGlass { value } => {
            ax_settings(ready, udid, &["set", "liquid-glass", value]).await?;
        }
        Action::SetColorFilter { value } => {
            ax_settings(ready, udid, &["set", "color-filter", value]).await?;
        }
        Action::SetLocation {
            latitude,
            longitude,
        } => {
            let place = format!("{},{}", number(*latitude), number(*longitude));
            simctl(ready, udid, &["location", "set", &place], "location").await?;
        }
        Action::ClearLocation => {
            simctl(ready, udid, &["location", "clear"], "location").await?;
        }
        Action::SetPermission {
            app_id,
            permission,
            decision,
        } => {
            if permission == "notifications" {
                // simctl lacks notification permissions; serve-sim edits the plist.
                return serve_sim_permissions(ready, udid, decision, permission, app_id).await;
            }
            let service = match permission.as_str() {
                "location" | "camera" | "microphone" | "photos" | "contacts" | "calendar"
                | "reminders" | "motion" | "media-library" | "faceid" => permission.as_str(),
                _ => return Err(unsupported("permission", Platform::Ios)),
            };
            simctl(
                ready,
                udid,
                &["privacy", decision, service, app_id],
                "permission",
            )
            .await?;
        }
        Action::OpenUrl { url } => {
            simctl(ready, udid, &["openurl", url], "open url").await?;
        }
        Action::LaunchApp { app_id } => {
            simctl(ready, udid, &["launch", app_id], "launch").await?;
        }
        Action::TerminateApp { app_id } => {
            simctl(ready, udid, &["terminate", app_id], "terminate").await?;
        }
        Action::SendPush { app_id, payload } => {
            let payload = match payload {
                Value::String(text) => json!({ "aps": { "alert": text } }),
                other => other.clone(),
            };
            let ran = ready
                .run
                .run(
                    "xcrun",
                    &["simctl", "push", udid, app_id, "-"],
                    RunOptions {
                        stdin: Some(talia_json::stringify(&payload).into_bytes()),
                        ..RunOptions::default()
                    },
                )
                .await;
            output("push", ran)?;
        }
        Action::Shake | Action::SetOrientation { .. } => {
            return Err(unsupported(action.name(), Platform::Ios));
        }
    }
    Ok(())
}

async fn serve_sim_permissions(
    ready: &Ready,
    udid: &str,
    decision: &str,
    permission: &str,
    app_id: &str,
) -> Result<(), DeviceError> {
    let Some(cli) = ready.helpers.serve_sim_cli.as_deref() else {
        return Err(DeviceError::ActionUnavailable {
            operation: "permission".to_owned(),
            platform: Platform::Ios,
            reason: UnavailableReason::HelperMissing,
        });
    };
    run(
        ready,
        &ready.node_path,
        &[cli, "permissions", decision, permission, app_id, "-d", udid],
        "permission",
    )
    .await?;
    Ok(())
}

async fn android(ready: &Ready, serial: &str, action: &Action) -> Result<(), DeviceError> {
    match action {
        Action::SetAppearance { value } => {
            let night = if value == "dark" { "yes" } else { "no" };
            shell(
                ready,
                serial,
                &["cmd", "uimode", "night", night],
                "appearance",
            )
            .await?;
        }
        Action::SetTextSize { value } => {
            let scale = android_text_size(value);
            shell(
                ready,
                serial,
                &["settings", "put", "system", "font_scale", scale],
                "text size",
            )
            .await?;
        }
        Action::SetToggle { setting, value } => {
            if setting == "networkEnabled" {
                let state = if *value { "enable" } else { "disable" };
                shell(ready, serial, &["svc", "wifi", state], "network").await?;
                shell(ready, serial, &["svc", "data", state], "network").await?;
            } else if setting == "reduceMotion" {
                let scale = if *value { "0" } else { "1" };
                for key in [
                    "animator_duration_scale",
                    "transition_animation_scale",
                    "window_animation_scale",
                ] {
                    shell(
                        ready,
                        serial,
                        &["settings", "put", "global", key, scale],
                        "reduce motion",
                    )
                    .await?;
                }
            } else {
                return Err(unsupported(action.name(), Platform::Android));
            }
        }
        Action::SetOrientation { value } => {
            let wm_size = shell(ready, serial, &["wm", "size"], "orientation")
                .await
                .unwrap_or_default();
            let target = if is_landscape_native(&wm_size) {
                landscape_native(value)
            } else {
                value.as_str()
            };
            // Tilting an emulator's accelerometer rotates what is captured.
            if serial.starts_with("emulator-") {
                shell(
                    ready,
                    serial,
                    &["settings", "put", "system", "accelerometer_rotation", "1"],
                    "orientation",
                )
                .await?;
                shell(
                    ready,
                    serial,
                    &["cmd", "window", "user-rotation", "free"],
                    "orientation",
                )
                .await?;
                adb(
                    ready,
                    serial,
                    &["emu", "sensor", "set", "acceleration", gravity(target)],
                    "orientation",
                )
                .await?;
            } else {
                shell(
                    ready,
                    serial,
                    &["cmd", "window", "user-rotation", "lock", rotation(target)],
                    "orientation",
                )
                .await?;
            }
        }
        Action::SetLocation {
            latitude,
            longitude,
        } => {
            adb(
                ready,
                serial,
                &["emu", "geo", "fix", &number(*longitude), &number(*latitude)],
                "location",
            )
            .await?;
        }
        // The emulator cannot clear a location; the fix stays.
        Action::ClearLocation => {}
        Action::SetPermission {
            app_id,
            permission,
            decision,
        } => {
            let Some(permissions) = android_permissions(permission) else {
                return Err(unsupported("permission", Platform::Android));
            };
            let verb = if decision == "grant" {
                "grant"
            } else {
                "revoke"
            };
            // `pm` rejects a permission the app does not declare, so only a
            // failure of all of them is one.
            let mut first = None;
            let mut any = false;
            for name in permissions {
                match shell(ready, serial, &["pm", verb, app_id, name], "permission").await {
                    Ok(_) => any = true,
                    Err(error) => {
                        first.get_or_insert(error);
                    }
                }
            }
            if let Some(error) = first.filter(|_| !any) {
                return Err(error);
            }
        }
        Action::OpenUrl { url } => {
            shell(
                ready,
                serial,
                &["am", "start", "-a", "android.intent.action.VIEW", "-d", url],
                "open url",
            )
            .await?;
        }
        Action::LaunchApp { app_id } => {
            shell(
                ready,
                serial,
                &[
                    "monkey",
                    "-p",
                    app_id,
                    "-c",
                    "android.intent.category.LAUNCHER",
                    "1",
                ],
                "launch",
            )
            .await?;
        }
        Action::TerminateApp { app_id } => {
            shell(ready, serial, &["am", "force-stop", app_id], "terminate").await?;
        }
        Action::SetLiquidGlass { .. }
        | Action::SetColorFilter { .. }
        | Action::Shake
        | Action::SendPush { .. } => {
            return Err(unsupported(action.name(), Platform::Android));
        }
    }
    Ok(())
}

/// What the panel shows of a device's settings and foreground app.
pub async fn read_detail(ready: &Ready, platform: Platform, id: &str) -> (Value, Value) {
    match platform {
        Platform::Ios => read_ios(ready, id).await,
        Platform::Android => read_android(ready, id).await,
    }
}

async fn read_ios(ready: &Ready, udid: &str) -> (Value, Value) {
    let ui = |option: &'static str| async move {
        simctl(ready, udid, &["ui", option], option)
            .await
            .ok()
            .map(|out| out.trim().to_lowercase())
    };
    let (appearance, size, contrast, ax) = tokio::join!(
        ui("appearance"),
        ui("content_size"),
        ui("increase_contrast"),
        async {
            let text = ax_settings(ready, udid, &["status"]).await.ok()?;
            let status: std::collections::HashMap<String, String> =
                serde_json::from_str(&text).ok()?;
            Some(status)
        }
    );
    let mut settings = json!({});
    if let Some(value @ ("light" | "dark")) = appearance.as_deref() {
        settings["appearance"] = json!(value);
    }
    if let Some(size) = size.as_deref().filter(|size| !size.is_empty()) {
        settings["textSize"] = json!(text_size_from_ios(size));
    }
    if let Some(contrast) = contrast.as_deref().filter(|value| !value.is_empty()) {
        settings["increaseContrast"] = json!(contrast == "enabled");
    }
    if let Some(ax) = ax {
        for (key, option) in [
            ("reduceMotion", "reduce-motion"),
            ("reduceTransparency", "reduce-transparency"),
            ("showBorders", "show-borders"),
            ("voiceOver", "voiceover"),
        ] {
            match ax.get(option).map(String::as_str) {
                Some("on") => settings[key] = json!(true),
                Some("off") => settings[key] = json!(false),
                _ => {}
            }
        }
        if let Some(glass @ ("clear" | "tinted")) = ax.get("liquid-glass").map(String::as_str) {
            settings["liquidGlass"] = json!(glass);
        }
        if let Some(filter @ ("none" | "grayscale" | "red-green" | "green-red" | "blue-yellow")) =
            ax.get("color-filter").map(String::as_str)
        {
            settings["colorFilter"] = json!(filter);
        }
    }
    (settings, Value::Null)
}

async fn read_android(ready: &Ready, serial: &str) -> (Value, Value) {
    let read = |args: &'static [&'static str]| async move {
        let mut all = vec!["shell"];
        all.extend_from_slice(args);
        adb(
            ready,
            serial,
            &all,
            args.first().copied().unwrap_or("shell"),
        )
        .await
        .ok()
        .map(|out| out.trim().to_owned())
    };
    let (night, scale, animator, wifi, focus) = tokio::join!(
        read(&["cmd", "uimode", "night"]),
        read(&["settings", "get", "system", "font_scale"]),
        read(&["settings", "get", "global", "animator_duration_scale"]),
        read(&["settings", "get", "global", "wifi_on"]),
        // API 36 dropped focus from `dumpsys window windows`.
        read(&["dumpsys", "window"]),
    );
    let mut settings = json!({});
    match night.as_deref() {
        Some(night) if night.contains("yes") => settings["appearance"] = json!("dark"),
        Some(night) if night.contains("no") => settings["appearance"] = json!("light"),
        _ => {}
    }
    if let Some(scale) = scale
        .as_deref()
        .filter(|s| !s.is_empty() && *s != "null")
        .and_then(js_number)
    {
        settings["textSize"] = json!(text_size_from_android(scale));
    }
    if let Some(animator) = animator.as_deref().filter(|value| *value != "null") {
        settings["reduceMotion"] = json!(js_number(animator) == Some(0.0));
    }
    if let Some(wifi @ ("1" | "0")) = wifi.as_deref() {
        settings["networkEnabled"] = json!(wifi == "1");
    }
    let foreground = focus
        .as_deref()
        .and_then(|focus| FOCUSED.as_ref()?.captures(focus))
        .map_or(Value::Null, |found| json!({ "id": &found[1] }));
    (settings, foreground)
}

/// `Number(text)` of an already trimmed text, `None` for `NaN`.
fn js_number(text: &str) -> Option<f64> {
    if text.is_empty() {
        return Some(0.0);
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}
