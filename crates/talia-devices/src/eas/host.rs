//! The host the service sees: what it lists, how a device is watched and
//! driven. Starting and ending sessions is `sessions.rs`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use hyper::Method;
use talia_contracts::EasDeviceHostConfig;
use talia_prims::timeout;

use super::sessions::{EasContext, Sessions, kind};
use crate::agent_target::DaemonRelease;
use crate::env::{Ran, RunOptions};
use crate::error::{DeviceError, OperationReason, defect};
use crate::host::{
    AgentBinding, AgentReady, AgentRelease, DeviceHost, DeviceOperations, Helpers, HostDevice,
    HostError, HostRun, HubEndpoint, HubRouter, HubUpstream, Listing, OnPhase, OpenContext, Ready,
};
use crate::model::{Availability, HostKind, HostSummary, Platform};
use crate::simlock::{decode, encode};

const PREVIEW_TIMEOUT: Duration = Duration::from_secs(20);
const PLATFORMS: [Platform; 2] = [Platform::Ios, Platform::Android];
/// Named by the server, not sent to: each session has a preview host of its own.
const HUB_ORIGIN: &str = "https://api.expo.dev";

pub(crate) struct EasHost {
    sessions: Arc<Sessions>,
    ready: tokio::sync::Mutex<Option<Ready>>,
}

/// The ready host's operations.
struct Ops(Arc<Sessions>);

impl EasHost {
    #[cfg(test)]
    pub(super) fn pending(&self) -> usize {
        self.sessions.pending()
    }

    pub(crate) fn new(context: EasContext, config: EasDeviceHostConfig) -> Self {
        Self {
            sessions: Sessions::new(context, config),
            ready: tokio::sync::Mutex::new(None),
        }
    }

    /// Each server signs in on its own, so one with no Expo credential answers
    /// for itself. Reading the credential is local; whether Expo accepts it is
    /// only known once a session starts.
    async fn availability(&self, platform: Platform) -> Availability {
        let reason = match self.sessions.credential().await {
            Ok(_) => None,
            Err(DeviceError::HostUnavailable { reason, .. }) => Some(reason),
            Err(error) => Some(error.message()),
        };
        Availability::new(platform, reason)
    }
}

/// Expo picks the simulator model; one entry of each starts a session.
fn catalog() -> Vec<HostDevice> {
    PLATFORMS
        .iter()
        .map(|&platform| HostDevice {
            id: match platform {
                Platform::Ios => "eas-ios".to_owned(),
                Platform::Android => "eas-android".to_owned(),
            },
            name: kind(platform).name.to_owned(),
            version: "Cloud".to_owned(),
            platform,
            booted: false,
            physical: false,
        })
        .collect()
}

fn operation_error(operation: &str, cause: serde_json::Value) -> DeviceError {
    DeviceError::operation(operation, OperationReason::RequestFailed, cause)
}

#[async_trait]
impl DeviceOperations for Ops {
    async fn list(&self) -> Result<Listing, DeviceError> {
        self.0.drop_ended().await;
        let mut devices = catalog();
        devices.extend(self.0.all().iter().map(|session| HostDevice {
            id: session.session_id.clone(),
            name: kind(session.platform).name.to_owned(),
            version: "Cloud".to_owned(),
            platform: session.platform,
            booted: true,
            physical: false,
        }));
        Ok(Listing {
            devices,
            ..Listing::default()
        })
    }

    async fn boot(
        &self,
        device: &HostDevice,
        context: &OpenContext,
    ) -> Result<String, DeviceError> {
        if self.0.find(&device.id).is_some() {
            return Ok(device.id.clone());
        }
        self.0.start(device, context).await
    }

    async fn attach(&self, _device: &HostDevice) -> Result<(), DeviceError> {
        Ok(())
    }

    async fn shutdown(&self, id: &str, _platform: Platform) -> Result<(), DeviceError> {
        let Some(session) = self.0.find(id) else {
            return Ok(());
        };
        let credential =
            self.0.credential_to_stop().await.map_err(|error| {
                operation_error("shutdown", defect(error.tag(), &error.message()))
            })?;
        // A task of its own: a client that goes away does not give the stop up.
        let sessions = self.0.clone();
        let stopped =
            tokio::spawn(async move { sessions.stop_tracked(&credential, &session).await });
        match stopped.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(operation_error(
                "shutdown",
                defect("ExpoApiError", &error.message("stop a simulator session")),
            )),
            Err(error) => Err(operation_error(
                "shutdown",
                defect("Error", &error.to_string()),
            )),
        }
    }

    async fn screenshot(&self, device: &HostDevice) -> Result<Vec<u8>, DeviceError> {
        let failed =
            |name: &str, message: &str| operation_error("screenshot", defect(name, message));
        let Some(session) = self.0.find(&device.id) else {
            return Err(failed("Error", "The Expo Simulator is not running"));
        };
        let url = format!(
            "{}{}/api/screenshot?device={}",
            session.preview_origin,
            kind(session.platform).preview_prefix,
            encode(&session.remote_device_id)
        );
        let authorization = format!("Bearer {}", session.preview_token);
        let headers = [("authorization", authorization.as_str())];
        let context = &self.0.context;
        let sent = context.http.send(Method::POST, &url, &headers, None);
        let reply = timeout(&*context.clock, PREVIEW_TIMEOUT, sent)
            .await
            .ok_or_else(|| failed("TimeoutError", "Operation timed out"))?
            .map_err(|error| failed("HttpClientError", &error.0))?;
        if !reply.ok() {
            let message = format!("StatusCode: non 2xx status code ({})", reply.status);
            return Err(failed("HttpClientError", &message));
        }
        Ok(reply.body.to_vec())
    }

    async fn agent_endpoint(&self, device_id: &str) -> Option<Result<AgentBinding, DeviceError>> {
        Some(match self.0.find(device_id) {
            Some(session) => Ok(AgentBinding {
                base_url: session.agent.url.clone(),
                token: session.agent.token.clone(),
                agent_device_id: Some(session.remote_device_id.clone()),
                session: None,
                state_dir: None,
                install_directory: None,
            }),
            None => Err(self
                .0
                .unavailable("This Expo Simulator is no longer running.")),
        })
    }

    fn ends_devices(&self) -> bool {
        true
    }
}

/// Each session runs its own daemon, so one that has ended holds no agent
/// sessions.
#[async_trait]
impl AgentRelease for Ops {
    async fn release(&self, session: &str, device_id: &str) -> Result<(), DeviceError> {
        let Some(running) = self.0.find(device_id) else {
            return Ok(());
        };
        let daemon = DaemonRelease {
            http: self.0.context.http.clone(),
            base_url: running.agent.url.clone(),
            token: running.agent.token.clone(),
        };
        daemon.release(session, device_id).await
    }
}

/// Clients name a device by its session id; the preview host knows it by an id
/// of its own, so that is swapped in, in the path and in `device`. A session
/// answers only on its own platform's server.
#[async_trait]
impl HubRouter for Ops {
    async fn upstream(&self, hub_path: &str, query: &[(String, String)]) -> Option<HubUpstream> {
        let platform = PLATFORMS.into_iter().find(|&platform| {
            hub_path
                .strip_prefix(kind(platform).hub_prefix)
                .is_some_and(|rest| rest.starts_with('/'))
        })?;
        let helper = hub_path
            .strip_prefix("/vendor/serve-sim/helper/")
            .and_then(|rest| rest.find('/').map(|end| rest.split_at(end)))
            .filter(|(id, _)| !id.is_empty());
        let asked = query.iter().find(|(name, _)| name == "device");
        let device_id = match helper {
            Some((id, _)) => Some(decode(id)?),
            None => asked.map(|(_, id)| id.clone()),
        };
        let session = match device_id {
            Some(id) => self.0.find(&id)?,
            None => match self.0.all().as_slice() {
                [only] => only.clone(),
                _ => return None,
            },
        };
        if session.platform != platform {
            return None;
        }
        let kind = kind(platform);
        let path = match helper {
            Some((_, rest)) => format!("/helper/{}{rest}", encode(&session.remote_device_id)),
            None => format!(
                "{}{}",
                kind.preview_prefix,
                &hub_path[kind.hub_prefix.len()..]
            ),
        };
        let mut params = url::form_urlencoded::Serializer::new(String::new());
        let mut swapped = false;
        for (name, value) in query {
            if name != "device" {
                params.append_pair(name, value);
            } else if !swapped {
                swapped = true;
                params.append_pair(name, &session.remote_device_id);
            }
        }
        let search = params.finish();
        let search = if search.is_empty() {
            search
        } else {
            format!("?{search}")
        };
        let token = &session.preview_token;
        Some(HubUpstream {
            url: format!("{}{path}{search}", session.preview_origin),
            headers: vec![("authorization".to_owned(), format!("Bearer {token}"))],
            protocols: vec![format!("{}.token.{token}", kind.protocol)],
        })
    }
}

/// Device settings run `simctl` on the simulator's own machine, which Expo does
/// not expose.
#[async_trait]
impl HostRun for Ops {
    async fn run(&self, _command: &str, _args: &[&str], _options: RunOptions) -> Ran {
        Ran {
            stdout: String::new(),
            stderr: "Devices from Expo Simulators cannot run host commands.".to_owned(),
            code: 127,
        }
    }
}

#[async_trait]
impl DeviceHost for EasHost {
    fn id(&self) -> &str {
        &self.sessions.id
    }

    fn label(&self) -> &str {
        &self.sessions.label
    }

    async fn summary(&self) -> HostSummary {
        // One credential, so one read of it serves both platforms.
        let mut platforms = Vec::new();
        for platform in PLATFORMS {
            platforms.push(self.availability(platform).await);
        }
        HostSummary {
            id: self.sessions.id.clone(),
            label: self.sessions.label.clone(),
            kind: HostKind::Eas,
            platforms,
            tools: None,
            tool_inspection_error: None,
            // Nothing to install: the hub and agent daemon run in each session.
            hub_installed: true,
            agent_device_installed: true,
        }
    }

    async fn platform_availability(&self, platform: Platform) -> Availability {
        self.availability(platform).await
    }

    /// Without a credential the host is still ready: opening a device then says
    /// how to sign in, and listing looks for leftovers once there is one.
    async fn ensure_ready(&self, _on_phase: OnPhase) -> Result<Ready, HostError> {
        let mut ready = self.ready.lock().await;
        if let Some(ready) = ready.clone() {
            return Ok(ready);
        }
        self.sessions.adopt_recorded();
        self.sessions.sweep();
        let ops = Arc::new(Ops(self.sessions.clone()));
        let node = self.sessions.context.env.node();
        let made = Ready {
            node_path: node
                .map(|node| node.to_string_lossy().into_owned())
                .unwrap_or_default(),
            release_agent_session: Some(ops.clone()),
            hub: HubEndpoint {
                origin: HUB_ORIGIN.to_owned(),
                token: None,
            },
            devices: ops.clone(),
            run: ops.clone(),
            helpers: Helpers::default(),
            upstream: Some(ops),
        };
        *ready = Some(made.clone());
        Ok(made)
    }

    async fn ensure_agent_ready(&self, on_phase: OnPhase) -> Result<AgentReady, HostError> {
        // Each session has its own daemon.
        Ok(AgentReady {
            ready: self.ensure_ready(on_phase).await?,
            agent: None,
        })
    }

    async fn current(&self) -> Option<Ready> {
        self.ready.lock().await.clone()
    }

    async fn stop_agent(&self) {}

    /// Unlike machines the user owns, every running session here is billed.
    async fn stop(&self) {
        self.sessions.stop_all().await;
    }

    fn interrupt(&self) {
        self.sessions.go();
    }
}
