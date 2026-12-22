//! The hosts the settings name, kept in step with them, and `device.testHost`
//! (`DeviceService.make`'s `reconcile`).

use std::sync::{Arc, Weak};

use futures_util::StreamExt as _;
use futures_util::stream;
use talia_contracts::SshDeviceHostConfig;

use crate::agent_target::config_path;
use crate::error::DeviceError;
use crate::host::DeviceHost;
use crate::model::{HostSummary, LOCAL_HOST_ID};
use crate::service::DeviceService;

use super::host::{OnStatus, SshContext, SshHost};
use super::local::{LocalAddresses, is_this_machine};
use super::probe::probe;

struct Configured {
    config: SshDeviceHostConfig,
    host: Arc<dyn DeviceHost>,
}

pub(crate) struct SshHosts {
    context: SshContext,
    here: LocalAddresses,
    /// In the order they were configured.
    configured: tokio::sync::Mutex<Vec<Configured>>,
}

/// Whether two settings of one id describe the same host.
fn unchanged(now: &SshDeviceHostConfig, before: &SshDeviceHostConfig) -> bool {
    now.label == before.label
        && now.target == before.target
        && now.port == before.port
        && now.identity_file == before.identity_file
}

fn status_of(service: &Arc<DeviceService>, host_id: &str) -> OnStatus {
    let service: Weak<DeviceService> = Arc::downgrade(service);
    let host_id = host_id.to_owned();
    Arc::new(move |status, detail| {
        if let Some(service) = service.upgrade() {
            service.report(&host_id, status, detail);
        }
    })
}

impl SshHosts {
    pub(crate) fn new(context: SshContext, here: LocalAddresses) -> Self {
        Self {
            context,
            here,
            configured: tokio::sync::Mutex::new(Vec::new()),
        }
    }

    /// Makes the service's hosts those the settings name now.
    pub(crate) async fn reconcile(
        &self,
        service: &Arc<DeviceService>,
        hosts: Vec<SshDeviceHostConfig>,
    ) {
        let mut configured = self.configured.lock().await;
        // Owned futures: borrowing ones are not `Send` for every lifetime.
        let checks: Vec<_> = hosts
            .iter()
            .cloned()
            .map(|host| {
                let env = self.context.env.clone();
                let here = self.here.clone();
                async move { is_this_machine(&env, &here, &host).await }
            })
            .collect();
        let local: Vec<bool> = stream::iter(checks).buffered(4).collect().await;
        let mut next: Vec<SshDeviceHostConfig> = Vec::new();
        for (host, local) in hosts.into_iter().zip(local) {
            let id = host.id.to_string();
            // The first of an id is the one; this machine's id stays its own.
            let taken = id == LOCAL_HOST_ID || next.iter().any(|one| one.id == host.id);
            if !local && !taken {
                next.push(host);
            }
        }
        let (kept, removed): (Vec<_>, Vec<_>) = std::mem::take(&mut *configured)
            .into_iter()
            .partition(|old| {
                next.iter()
                    .any(|new| new.id == old.config.id && unchanged(new, &old.config))
            });
        *configured = kept;
        let ids: Vec<String> = removed
            .iter()
            .map(|old| old.config.id.to_string())
            .collect();
        service.remove_hosts(&ids).await;
        // Old writers stop before their config goes and before replacements
        // show, without holding up healthy hosts.
        let stops: Vec<_> = removed
            .into_iter()
            .map(|old| {
                let file = config_path(&self.context.state_dir, old.config.id.as_ref(), None);
                async move {
                    old.host.stop().await;
                    let _ = std::fs::remove_file(file);
                }
            })
            .collect();
        stream::iter(stops)
            .buffer_unordered(4)
            .collect::<Vec<()>>()
            .await;
        let mut added: Vec<Arc<dyn DeviceHost>> = Vec::new();
        for config in next {
            if configured.iter().any(|old| old.config.id == config.id) {
                continue;
            }
            let status = status_of(service, config.id.as_ref());
            let host: Arc<dyn DeviceHost> =
                Arc::new(SshHost::new(self.context.clone(), config.clone(), status));
            added.push(host.clone());
            configured.push(Configured { config, host });
        }
        // Refreshed after removals too, so that a late status of an old host
        // does not stay.
        if !added.is_empty() || !ids.is_empty() {
            service.add_hosts(added).await;
        }
    }

    /// `device.testHost`: asks a host what it is without starting anything.
    pub(crate) async fn test(
        &self,
        service: &Arc<DeviceService>,
        config: &SshDeviceHostConfig,
    ) -> Result<HostSummary, DeviceError> {
        if is_this_machine(&self.context.env, &self.here, config).await {
            return service.local_summary().await;
        }
        let owner = self.context.owner(config.id.as_ref());
        probe(&self.context.env, config, &owner)
            .await
            .map_err(|failure| failure.device_error(config))
    }
}
