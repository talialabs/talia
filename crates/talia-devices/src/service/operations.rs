//! Opening, closing and driving one device.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{DeviceService, ReadyHost, sessions_opened_by};
use crate::actions::{Action, read_detail, run_action};
use crate::env::RunOptions;
use crate::error::{DeviceError, OperationReason, defect};
use crate::host::{DeviceHost, HostDevice, OpenContext};
use crate::model::{Booting, Device, HostKind, Platform, Session, State};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenInput {
    pub thread_id: String,
    pub host_id: Option<String>,
    pub device_id: String,
    pub platform: Platform,
    pub boot: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseInput {
    pub host_id: Option<String>,
    pub thread_id: String,
    pub device_id: Option<String>,
    pub shutdown: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShutdownInput {
    pub host_id: Option<String>,
    pub device_id: String,
    pub platform: Platform,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub host_id: Option<String>,
    pub device_id: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionInput {
    pub host_id: Option<String>,
    pub device_id: String,
    #[serde(flatten)]
    pub action: Action,
}

/// What the emulator's video encoder says, run with the host's own Node so that
/// `SERVE_EMU_FFMPEG` resolves as it does for the hub.
const ENCODERS_SCRIPT: &str = r#"const { spawnSync } = require("node:child_process");
  const result = spawnSync(process.env.SERVE_EMU_FFMPEG?.trim() || "ffmpeg", ["-hide_banner", "-encoders"], {
    stdio: "inherit", timeout: 10000, killSignal: "SIGKILL",
  });
  process.exitCode = result.error ? 1 : (result.status ?? 1);"#;

const NO_FFMPEG: &str = "Android emulator video needs working ffmpeg with the libx264 encoder. Install it on the device host's PATH or set SERVE_EMU_FFMPEG there, then retry opening the emulator. After changing PATH or SERVE_EMU_FFMPEG, turn device support off and on for SSH hosts, or restart the local environment server.";
const NO_LIBX264: &str = "Android emulator video needs the libx264 encoder. Install an ffmpeg build that includes libx264 on the device host, then retry opening the emulator. After changing PATH or SERVE_EMU_FFMPEG, turn device support off and on for SSH hosts, or restart the local environment server.";

/// Upstream's `/^\s*V\S*[ \t]+libx264(?:[ \t]|$)/m`.
fn lists_libx264(output: &str) -> bool {
    output.lines().any(|line| {
        let Some(rest) = line.trim_start().strip_prefix('V') else {
            return false;
        };
        let Some(at) = rest.find([' ', '\t']) else {
            return false;
        };
        rest[at..]
            .trim_start_matches([' ', '\t'])
            .strip_prefix("libx264")
            .is_some_and(|after| after.is_empty() || after.starts_with([' ', '\t']))
    })
}

fn host_device(device: &Device) -> HostDevice {
    HostDevice {
        id: device.id.clone(),
        name: device.name.clone(),
        version: device.version.clone(),
        platform: device.platform,
        booted: device.booted,
        physical: device.physical,
    }
}

fn find<'a>(state: &'a State, host_id: &str, device_id: &str) -> Option<&'a Device> {
    state
        .devices
        .iter()
        .find(|device| device.host_id == host_id && device.id == device_id)
}

/// Why a platform's listing cannot be trusted, if it cannot.
fn incomplete_detail(state: &State, host_id: &str, platform: Platform) -> Option<String> {
    let status = state.host_statuses.get(host_id)?;
    let incomplete = status
        .incomplete_platforms
        .as_ref()
        .is_some_and(|platforms| platforms.contains(&platform))
        || (platform == Platform::Android && status.android_discovery_incomplete == Some(true));
    incomplete.then(|| {
        status
            .detail
            .clone()
            .flatten()
            .unwrap_or_else(|| "Device listing was incomplete.".to_owned())
    })
}

fn missing(state: &State, host_id: &str, device_id: &str, platform: Platform) -> DeviceError {
    let Some(detail) = incomplete_detail(state, host_id, platform) else {
        return DeviceError::NotFound {
            host_id: host_id.to_owned(),
            device_id: device_id.to_owned(),
        };
    };
    let name = state
        .hosts
        .iter()
        .find(|host| host.id == host_id)
        .map_or_else(|| format!("host {host_id}"), |host| host.label.clone());
    DeviceError::operation(
        "list",
        OperationReason::RequestFailed,
        defect(
            "DeviceListFailedError",
            &format!(
                "Device {device_id} is not in the last device list, and listing devices failed \
                 on {name} ({detail})."
            ),
        ),
    )
}

/// As [`find`], or the one booted emulator of the AVD with that name.
fn find_or_booted_avd<'a>(
    state: &'a State,
    host_id: &str,
    device_id: &str,
    platform: Platform,
) -> Option<&'a Device> {
    let exact = find(state, host_id, device_id);
    if exact.is_some() || platform != Platform::Android {
        return exact;
    }
    if incomplete_detail(state, host_id, Platform::Android).is_some() {
        return None;
    }
    let mut named = state.devices.iter().filter(|device| {
        device.host_id == host_id
            && device.platform == Platform::Android
            && !device.physical
            && device.booted
            && device.name == device_id
    });
    let only = named.next();
    if named.next().is_some() { None } else { only }
}

/// Takes the booting entry away again, however the boot ends.
struct BootingGuard {
    service: Arc<DeviceService>,
    host_id: String,
    device_id: String,
    armed: bool,
}

impl BootingGuard {
    fn without(state: &mut State, host_id: &str, device_id: &str) {
        let mut booting = state.booting_devices.take().flatten().unwrap_or_default();
        booting.retain(|entry| entry.device.host_id != host_id || entry.device.id != device_id);
        state.booting_devices = Some(Some(booting));
    }

    async fn clear(mut self) {
        self.armed = false;
        let (host_id, device_id) = (self.host_id.clone(), self.device_id.clone());
        self.service
            .publish(|state| Self::without(state, &host_id, &device_id))
            .await;
    }
}

impl Drop for BootingGuard {
    fn drop(&mut self) {
        if self.armed {
            // The call was cancelled while the device booted.
            let service = self.service.clone();
            let (host_id, device_id) = (self.host_id.clone(), self.device_id.clone());
            tokio::spawn(async move {
                service
                    .publish(|state| Self::without(state, &host_id, &device_id))
                    .await;
            });
        }
    }
}

impl DeviceService {
    async fn ensure_platform(
        host: &Arc<dyn DeviceHost>,
        platform: Platform,
    ) -> Result<(), DeviceError> {
        let availability = host.platform_availability(platform).await;
        if availability.available {
            return Ok(());
        }
        Err(DeviceError::PlatformUnavailable {
            host_id: host.id().to_owned(),
            platform,
            reason: availability
                .reason
                .unwrap_or_else(|| "Platform toolchain missing.".to_owned()),
        })
    }

    async fn ensure_emulator_video(ready: &ReadyHost) -> Result<(), DeviceError> {
        let ran = ready
            .ready
            .run
            .run(
                &ready.ready.node_path,
                &["-e", ENCODERS_SCRIPT],
                RunOptions::default(),
            )
            .await;
        let reason = if ran.code != 0 {
            NO_FFMPEG
        } else if lists_libx264(&format!("{}\n{}", ran.stdout, ran.stderr)) {
            return Ok(());
        } else {
            NO_LIBX264
        };
        Err(DeviceError::PlatformUnavailable {
            host_id: ready.host_id.clone(),
            platform: Platform::Android,
            reason: reason.to_owned(),
        })
    }

    /// `device.open`: boots the device if asked and lets the thread watch it.
    pub async fn open(
        self: &Arc<Self>,
        input: OpenInput,
        context: OpenContext,
    ) -> Result<Session, DeviceError> {
        let host = self.resolve_host(input.host_id.as_deref())?;
        Self::ensure_platform(&host, input.platform).await?;
        let ready = self.readiness(Some(host.id())).await?;
        let mut state = self.refresh(&ready).await?;
        let Some(mut device) =
            find_or_booted_avd(&state, host.id(), &input.device_id, input.platform).cloned()
        else {
            return Err(missing(&state, host.id(), &input.device_id, input.platform));
        };
        // Hosts that route their own streams never encode with serve-emu's ffmpeg.
        if device.platform == Platform::Android
            && !device.physical
            && ready.ready.upstream.is_none()
        {
            Self::ensure_emulator_video(&ready).await?;
        }
        if !device.booted && input.boot != Some(false) {
            let booting = Booting {
                device: device.clone(),
                thread_id: input.thread_id.clone(),
            };
            let guard = BootingGuard {
                service: self.clone(),
                host_id: device.host_id.clone(),
                device_id: device.id.clone(),
                armed: true,
            };
            self.publish(|state| {
                BootingGuard::without(state, &booting.device.host_id, &booting.device.id);
                if let Some(Some(list)) = state.booting_devices.as_mut() {
                    list.push(booting.clone());
                }
            })
            .await;
            let booted = ready
                .ready
                .devices
                .boot(&host_device(&device), &context)
                .await;
            guard.clear().await;
            let booted = booted?;
            state = self.refresh(&ready).await?;
            let platform = device.platform;
            let status = state.host_statuses.get(host.id());
            // Entries kept from before the boot prove nothing; only a complete
            // listing confirms the booted device.
            let found = if status
                .and_then(|status| status.incomplete_platforms.as_ref())
                .is_some_and(|platforms| platforms.contains(&platform))
            {
                None
            } else if platform == Platform::Android
                && status.and_then(|status| status.android_discovery_incomplete) == Some(true)
            {
                find(&state, host.id(), &booted)
            } else {
                find(&state, host.id(), &booted).or_else(|| find(&state, host.id(), &device.id))
            };
            let Some(found) = found else {
                return Err(missing(&state, host.id(), &booted, platform));
            };
            device = found.clone();
        } else if device.booted {
            ready.ready.devices.attach(&host_device(&device)).await?;
        }
        if !self.still_current(&host) {
            return Err(Self::changed_host(&host));
        }
        let opened_at = self.now();
        let mut session = Session {
            thread_id: input.thread_id,
            host_id: host.id().to_owned(),
            device_id: device.id.clone(),
            opened_as: (device.id != input.device_id).then_some(input.device_id),
            platform: device.platform,
            opened_at,
        };
        let _lifecycle = self.lifecycle.lock().await;
        if !self.settings.flags().enabled {
            return Err(DeviceError::labelled(
                host.id(),
                host.label(),
                "Device support was turned off while the device was opening.",
            ));
        }
        if !self.still_current(&host) {
            return Err(Self::changed_host(&host));
        }
        let answer = session.clone();
        self.publish(|state| {
            let replaced = state.sessions.iter().position(|existing| {
                existing.thread_id == session.thread_id
                    && existing.host_id == session.host_id
                    && existing.device_id == session.device_id
            });
            if let Some(index) = replaced {
                let replaced = state.sessions.remove(index);
                // Opening again by the booted id keeps the id it was first opened as.
                if session.opened_as.is_none() {
                    session.opened_as.clone_from(&replaced.opened_as);
                }
            }
            state.sessions.push(Arc::new(session));
        })
        .await;
        Ok(answer)
    }

    async fn refresh_after_shutdown(&self, ready: &ReadyHost) {
        if let Err(error) = self.refresh(ready).await {
            tracing::warn!(%error, "Device discovery unavailable after shutdown");
        }
    }

    /// Releases the launchers of the sessions first, while the device is still
    /// up, and keeps their bindings for a retry if powering off fails.
    async fn shutdown_with_launchers(
        &self,
        ready: &ReadyHost,
        device_id: &str,
        platform: Platform,
        ending: &[Arc<Session>],
    ) -> Result<(), DeviceError> {
        let mut bound = self.bound.lock().await;
        let mut released = Vec::new();
        for session in ending {
            let name = crate::agent_target::session_name(
                &session.thread_id,
                &session.host_id,
                &session.device_id,
            );
            let Some(launchers) = &self.launchers else {
                continue;
            };
            let Some(launcher) = bound.launchers.get(&name).cloned() else {
                continue;
            };
            if bound.host_sessions.contains(&name) {
                continue;
            }
            launchers.release(&launcher).await;
            released.push(name);
        }
        ready.ready.devices.shutdown(device_id, platform).await?;
        for name in released {
            bound.launchers.remove(&name);
        }
        Ok(())
    }

    async fn shutdown_device(
        &self,
        ready: &ReadyHost,
        device_id: &str,
        platform: Platform,
        ending: Option<&[Arc<Session>]>,
    ) -> Result<(), DeviceError> {
        match ending {
            Some(ending) => {
                self.shutdown_with_launchers(ready, device_id, platform, ending)
                    .await?;
            }
            None => ready.ready.devices.shutdown(device_id, platform).await?,
        }
        self.publish(|state| {
            if let Some(ending) = ending {
                state
                    .sessions
                    .retain(|session| !ending.iter().any(|gone| Arc::ptr_eq(gone, session)));
            }
            for device in &mut state.devices {
                if device.host_id == ready.host_id && device.id == device_id {
                    device.booted = false;
                }
            }
        })
        .await;
        Ok(())
    }

    /// `device.close`: the thread stops watching, and the device goes off too
    /// if asked.
    pub async fn close(&self, input: CloseInput) -> Result<(), DeviceError> {
        let power_off = input.shutdown == Some(true);
        let closing = {
            // Opening publishes under the same lock; an old close must not
            // release a session opened again.
            let _lifecycle = self.lifecycle.lock().await;
            let sessions = self.state().sessions;
            let in_scope: Vec<_> = sessions
                .iter()
                .filter(|session| {
                    session.thread_id == input.thread_id
                        && input
                            .host_id
                            .as_ref()
                            .is_none_or(|host| &session.host_id == host)
                })
                .cloned()
                .collect();
            let closing = match &input.device_id {
                Some(device_id) => sessions_opened_by(&in_scope, device_id),
                None => in_scope,
            };
            let ending: Vec<_> = if power_off {
                sessions
                    .iter()
                    .filter(|session| {
                        closing.iter().any(|closed| {
                            closed.host_id == session.host_id
                                && closed.device_id == session.device_id
                        })
                    })
                    .cloned()
                    .collect()
            } else {
                closing.clone()
            };
            let mut resolved = Vec::new();
            for session in &ending {
                let host = self.resolve_host(Some(&session.host_id))?;
                let ready = host.current().await;
                // A lost SSH tunnel does not show that the remote daemon stopped.
                if ready.is_none() && host.summary().await.kind == HostKind::Ssh {
                    return Err(DeviceError::labelled(
                        &session.host_id,
                        host.label(),
                        "Device host is reconnecting. Retry close after it reconnects.",
                    ));
                }
                if power_off && ready.is_none() {
                    return Err(DeviceError::labelled(
                        &session.host_id,
                        host.label(),
                        "Device host is not running. Reconnect before retrying close.",
                    ));
                }
                resolved.push((session.clone(), ready));
            }
            for (session, ready) in &resolved {
                if let Some(release) = ready
                    .as_ref()
                    .and_then(|ready| ready.release_agent_session.clone())
                {
                    let name = crate::agent_target::session_name(
                        &session.thread_id,
                        &session.host_id,
                        &session.device_id,
                    );
                    release.release(&name, &session.device_id).await?;
                }
            }
            if power_off {
                for session in &closing {
                    let Some(ready) = self.current_readiness(Some(&session.host_id)).await else {
                        return Err(DeviceError::unavailable(
                            &session.host_id,
                            "Device host is not running. Reconnect before retrying close.",
                        ));
                    };
                    let on_device: Vec<_> = ending
                        .iter()
                        .filter(|entry| {
                            entry.host_id == session.host_id && entry.device_id == session.device_id
                        })
                        .cloned()
                        .collect();
                    self.shutdown_device(
                        &ready,
                        &session.device_id,
                        session.platform,
                        Some(&on_device),
                    )
                    .await?;
                }
            } else {
                self.publish(|state| {
                    state
                        .sessions
                        .retain(|session| !ending.iter().any(|gone| Arc::ptr_eq(gone, session)));
                })
                .await;
            }
            closing
        };
        if power_off {
            for session in closing {
                if let Some(ready) = self.current_readiness(Some(&session.host_id)).await {
                    self.refresh_after_shutdown(&ready).await;
                }
            }
        }
        Ok(())
    }

    /// Closes every session of a thread that is being cleaned up.
    pub async fn close_thread(&self, thread_id: &str) -> Result<(), DeviceError> {
        // One close per session, so that a host which is reconnecting does not
        // keep the claims on the other hosts.
        let sessions = self.state().sessions;
        let mut failed = None;
        for session in sessions.iter().filter(|s| s.thread_id == thread_id) {
            let closed = self
                .close(CloseInput {
                    host_id: Some(session.host_id.clone()),
                    thread_id: thread_id.to_owned(),
                    device_id: Some(session.device_id.clone()),
                    shutdown: None,
                })
                .await;
            if let Err(error) = closed {
                failed.get_or_insert(error);
            }
        }
        failed.map_or(Ok(()), Err)
    }

    /// `device.shutdown`.
    pub async fn shutdown(self: &Arc<Self>, input: ShutdownInput) -> Result<(), DeviceError> {
        let host = self.resolve_host(input.host_id.as_deref())?;
        // Sessions retire first, while their agent-device sessions can still
        // close the app: agent-device keeps a claim whose app close fails.
        self.publish(|state| {
            state.sessions.retain(|session| {
                !(session.host_id == host.id() && session.device_id == input.device_id)
            });
        })
        .await;
        let ready = self.readiness(Some(host.id())).await?;
        self.shutdown_device(&ready, &input.device_id, input.platform, None)
            .await?;
        self.refresh_after_shutdown(&ready).await;
        Ok(())
    }

    /// A device of a ready host, listing again if it is not known.
    async fn resolve_device(
        self: &Arc<Self>,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(ReadyHost, Device), DeviceError> {
        let host = self.resolve_host(host_id)?;
        let ready = self.readiness(Some(host.id())).await?;
        if let Some(device) = find(&self.state(), host.id(), device_id) {
            return Ok((ready, device.clone()));
        }
        let state = self.refresh(&ready).await?;
        match find(&state, host.id(), device_id) {
            Some(device) => Ok((ready, device.clone())),
            None => Err(DeviceError::NotFound {
                host_id: host.id().to_owned(),
                device_id: device_id.to_owned(),
            }),
        }
    }

    /// The device's screen as a PNG.
    pub async fn screenshot(
        self: &Arc<Self>,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<(Device, Vec<u8>), DeviceError> {
        let (ready, device) = self.resolve_device(host_id, device_id).await?;
        let bytes = ready
            .ready
            .devices
            .screenshot(&host_device(&device))
            .await?;
        let Some(png) = crate::png::extract(&bytes) else {
            return Err(DeviceError::operation(
                "screenshot",
                OperationReason::HubRejected,
                Value::String(format!(
                    "The hub returned {} bytes without a complete PNG.",
                    bytes.len()
                )),
            ));
        };
        Ok((device, png.to_vec()))
    }

    /// `device.detail`.
    pub async fn detail(self: &Arc<Self>, target: Target) -> Result<Value, DeviceError> {
        let (ready, device) = self
            .resolve_device(target.host_id.as_deref(), &target.device_id)
            .await?;
        let (settings, foreground_app) =
            read_detail(&ready.ready, device.platform, &device.id).await;
        Ok(json!({
            "hostId": ready.host_id,
            "deviceId": device.id,
            "settings": settings,
            "foregroundApp": foreground_app,
            "readAt": self.now(),
        }))
    }

    /// `device.action`: does it and reads the device again.
    pub async fn action(self: &Arc<Self>, input: ActionInput) -> Result<Value, DeviceError> {
        let (ready, device) = self
            .resolve_device(input.host_id.as_deref(), &input.device_id)
            .await?;
        run_action(&ready.ready, device.platform, &device.id, &input.action).await?;
        self.detail(Target {
            host_id: Some(ready.host_id),
            device_id: device.id,
        })
        .await
    }

    pub fn sessions_for_thread(&self, thread_id: &str) -> Vec<Arc<Session>> {
        self.state()
            .sessions
            .into_iter()
            .filter(|session| session.thread_id == thread_id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::lists_libx264;

    #[test]
    fn finds_the_encoder_line() {
        assert!(lists_libx264(" V....D libx264             libx264 H.264"));
        assert!(lists_libx264("x\n V..... libx264"));
        assert!(!lists_libx264(
            " V....D libx264rgb          libx264 H.264 RGB"
        ));
        assert!(!lists_libx264(" A....D libx264 "));
        assert!(!lists_libx264(" (codec libx264)"));
    }
}
