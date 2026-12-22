//! What the agents' tools ask of the service (`DeviceService`: `locateDevice`,
//! `locateSession`, `agentTarget`, `agentLauncher`, `agentClaims`,
//! `releaseIdleClaim`).

use std::sync::Arc;

use super::{DeviceService, sessions_opened_by};
use crate::agent_target::session_name;
use crate::error::DeviceError;
use crate::host::AgentBinding;
use crate::model::{Device, HostKind, Platform, Session, State};

/// A host as an error names it; one that is gone has no label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostName {
    pub id: String,
    pub label: Option<String>,
}

impl std::fmt::Display for HostName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.label {
            Some(label) => write!(f, "'{label}' (hostId {})", self.id),
            None => write!(f, "hostId {}", self.id),
        }
    }
}

/// Why an id does not name one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocateError {
    Ambiguous(Vec<HostName>),
    OtherHost {
        host: HostName,
        hosts: Vec<HostName>,
    },
    /// The hosts whose listing failed, with why.
    ListFailed(Vec<(HostName, String)>),
}

/// How `agent-device` is pointed at one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentTarget {
    /// `None` when the session alone picks the device.
    pub agent_device_id: Option<String>,
    pub session: String,
    pub args: Vec<String>,
    /// Where `agent-device install` has to be run from, on hosts that say so.
    pub install_directory: Option<String>,
}

fn named(state: &State, id: &str) -> HostName {
    HostName {
        id: id.to_owned(),
        label: state
            .hosts
            .iter()
            .find(|host| host.id == id)
            .map(|host| host.label.clone()),
    }
}

/// The one match on the host asked for, or on the only host that has any.
fn locate<T: Clone>(
    state: &State,
    host_id: Option<&str>,
    matches: &[T],
    host_of: impl Fn(&T) -> &str,
) -> Result<Option<T>, LocateError> {
    let on_host: Vec<&T> = matches
        .iter()
        .filter(|found| host_id.is_none_or(|id| host_of(found) == id))
        .collect();
    let distinct = |found: &[&T]| {
        let mut ids: Vec<String> = Vec::new();
        for each in found {
            if !ids.iter().any(|id| id == host_of(each)) {
                ids.push(host_of(each).to_owned());
            }
        }
        ids
    };
    let ids = distinct(&on_host);
    if ids.len() == 1 {
        return Ok(on_host.last().map(|found| (*found).clone()));
    }
    if ids.len() > 1 {
        return Err(LocateError::Ambiguous(
            ids.iter().map(|id| named(state, id)).collect(),
        ));
    }
    let elsewhere = distinct(&matches.iter().collect::<Vec<_>>());
    match host_id {
        Some(id) if !elsewhere.is_empty() => Err(LocateError::OtherHost {
            host: named(state, id),
            hosts: elsewhere.iter().map(|id| named(state, id)).collect(),
        }),
        _ => Ok(None),
    }
}

impl DeviceService {
    /// The listed device an id names, the id being a booted emulator's AVD name
    /// too.
    pub fn locate_device(
        &self,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<Option<Device>, LocateError> {
        let state = self.state();
        let by_id: Vec<Device> = state
            .devices
            .iter()
            .filter(|device| device.id == device_id)
            .cloned()
            .collect();
        let host_of = |device: &Device| device.host_id.clone();
        if by_id
            .iter()
            .any(|device| host_id.is_none_or(|id| host_of(device) == id))
        {
            return locate(&state, host_id, &by_id, |device| &device.host_id);
        }
        let scope: Vec<String> = match host_id {
            Some(id) => vec![id.to_owned()],
            None => state.hosts.iter().map(|host| host.id.clone()).collect(),
        };
        let (failed, android_incomplete) = {
            let book = super::lock(&self.book);
            let failed: Vec<(HostName, String)> = scope
                .iter()
                .filter_map(|id| {
                    let failure = book.failed_listings.get(id)?;
                    Some((named(&state, id), failure.detail.clone()))
                })
                .collect();
            let incomplete = scope.iter().any(|id| {
                book.failed_listings
                    .get(id)
                    .is_some_and(|failure| failure.android_incomplete)
            });
            (failed, incomplete)
        };
        // A shut-down AVD is listed by its name and a running one by its adb
        // serial.
        let by_avd: Vec<Device> = if android_incomplete {
            Vec::new()
        } else {
            state
                .devices
                .iter()
                .filter(|device| {
                    device.platform == Platform::Android
                        && !device.physical
                        && device.booted
                        && device.name == device_id
                })
                .cloned()
                .collect()
        };
        let in_scope: Vec<Device> = by_avd
            .iter()
            .filter(|device| host_id.is_none_or(|id| device.host_id == id))
            .cloned()
            .collect();
        if !in_scope.is_empty() {
            let located = locate(&state, host_id, &in_scope, |device| &device.host_id)?;
            // Several emulators running one AVD: its name picks none of them.
            return Ok(located.filter(|device| {
                in_scope
                    .iter()
                    .filter(|other| other.host_id == device.host_id)
                    .count()
                    == 1
            }));
        }
        // A failed or incomplete refresh keeps the previous devices, so the
        // device may be there unlisted.
        if !failed.is_empty() {
            return Err(LocateError::ListFailed(failed));
        }
        let mut all = by_id;
        all.extend(by_avd);
        locate(&state, host_id, &all, |device| &device.host_id)
    }

    /// The session of this thread an id names.
    pub fn locate_session(
        &self,
        thread_id: &str,
        host_id: Option<&str>,
        device_id: &str,
    ) -> Result<Option<Arc<Session>>, LocateError> {
        let state = self.state();
        let own: Vec<Arc<Session>> = state
            .sessions
            .iter()
            .filter(|session| session.thread_id == thread_id)
            .cloned()
            .collect();
        let matches = sessions_opened_by(&own, device_id);
        locate(&state, host_id, &matches, |session| &session.host_id)
    }

    /// The config and session `agent-device` needs for a device.
    pub async fn agent_target(
        self: &Arc<Self>,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
    ) -> Result<AgentTarget, DeviceError> {
        let host = self.resolve_host(Some(host_id))?;
        let Some((ready, agent)) = self.agent_readiness_if_supported(Some(host_id)).await? else {
            return Err(DeviceError::labelled(
                host.id(),
                host.label(),
                "Agent device access requires enabled device support, agent access, and an \
                 available simulator platform on this host.",
            ));
        };
        let _lifecycle = self.lifecycle.lock().await;
        if !self.still_current(&host) {
            return Err(Self::changed_host(&host));
        }
        let Some(launchers) = self.launchers.clone() else {
            return Err(DeviceError::labelled(
                host.id(),
                host.label(),
                "Agent launchers are unavailable in this device service.",
            ));
        };
        let binding = match ready.ready.devices.agent_endpoint(device_id).await {
            Some(binding) => binding?,
            None => {
                let Some(agent) = agent else {
                    return Err(DeviceError::labelled(
                        host.id(),
                        host.label(),
                        "This host has no agent-device daemon.",
                    ));
                };
                AgentBinding {
                    base_url: agent.base_url,
                    token: agent.token,
                    agent_device_id: Some(device_id.to_owned()),
                    session: None,
                    state_dir: None,
                    install_directory: None,
                }
            }
        };
        // Hosts with a daemon per device get a config of its own for each.
        let per_device = ready
            .ready
            .devices
            .agent_endpoint(device_id)
            .await
            .is_some();
        let config = launchers
            .configure(host_id, per_device.then_some(device_id), &binding)
            .await?;
        let own = session_name(thread_id, host_id, device_id);
        if binding.session.is_some() {
            self.bound.lock().await.host_sessions.insert(own.clone());
        }
        let session = binding.session.unwrap_or(own);
        Ok(AgentTarget {
            agent_device_id: binding.agent_device_id,
            args: vec![
                "--config".to_owned(),
                config,
                "--session".to_owned(),
                session.clone(),
            ],
            session,
            install_directory: binding.install_directory,
        })
    }

    /// The launcher of an open session, or `None` if it was closed meanwhile.
    pub async fn agent_launcher(
        &self,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
        target_args: &[String],
    ) -> Result<Option<String>, DeviceError> {
        let Some(launchers) = self.launchers.clone() else {
            return Err(DeviceError::unavailable(
                host_id,
                "Agent launchers are unavailable in this device service.",
            ));
        };
        let name = session_name(thread_id, host_id, device_id);
        // The lock pruning takes, so a close cannot miss this launcher.
        let mut bound = self.bound.lock().await;
        let open = self.state().sessions.iter().any(|live| {
            live.thread_id == thread_id && live.host_id == host_id && live.device_id == device_id
        });
        if !open {
            return Ok(None);
        }
        let launcher = launchers.bind(&name, target_args).await?;
        bound.launchers.insert(name, launcher.clone());
        Ok(Some(launcher))
    }

    /// Other threads' sessions on a device that agents were given a launcher
    /// for, which may hold its claim.
    pub async fn agent_claims(
        &self,
        thread_id: &str,
        host_id: &str,
        device_id: &str,
    ) -> Vec<Arc<Session>> {
        let bound = self.bound.lock().await;
        self.state()
            .sessions
            .into_iter()
            .filter(|session| {
                session.thread_id != thread_id
                    && session.host_id == host_id
                    && session.device_id == device_id
            })
            .filter(|session| {
                let name = session_name(&session.thread_id, &session.host_id, &session.device_id);
                bound.launchers.contains_key(&name) && !bound.host_sessions.contains(&name)
            })
            .collect()
    }

    /// Ends a session another thread holds if `idle` says it is not working,
    /// asked once nothing can open or close meanwhile. `false` if it stays.
    pub async fn release_idle_claim(
        &self,
        claim: &Arc<Session>,
        idle: impl Future<Output = bool>,
    ) -> Result<bool, DeviceError> {
        let _lifecycle = self.lifecycle.lock().await;
        // Identity, not thread and device: a reopened session is a new claim.
        if !self
            .state()
            .sessions
            .iter()
            .any(|session| Arc::ptr_eq(session, claim))
        {
            return Ok(false);
        }
        if !idle.await {
            return Ok(false);
        }
        let host = self.resolve_host(Some(&claim.host_id))?;
        let ready = host.current().await;
        if ready.is_none() && host.summary().await.kind == HostKind::Ssh {
            return Ok(false);
        }
        if let Some(release) = ready.and_then(|ready| ready.release_agent_session) {
            let name = session_name(&claim.thread_id, &claim.host_id, &claim.device_id);
            release.release(&name, &claim.device_id).await?;
        }
        self.publish(|state| {
            state
                .sessions
                .retain(|session| !Arc::ptr_eq(session, claim));
        })
        .await;
        Ok(true)
    }
}
