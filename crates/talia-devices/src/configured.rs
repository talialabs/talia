//! The hosts the settings name, kept in step with them, and `device.testHost`
//! (`DeviceService.make`'s `reconcile`).

use std::sync::{Arc, Weak};

use futures_util::StreamExt as _;
use futures_util::stream;
use talia_contracts::{
    EasDeviceHostConfig, ServerSettings, SimlockDeviceHostConfig, SshDeviceHostConfig,
};

use crate::agent_target::config_path;
use crate::eas::{EasContext, EasHost};
use crate::error::DeviceError;
use crate::host::DeviceHost;
use crate::model::{HostSummary, LOCAL_HOST_ID, Platform};
use crate::service::DeviceService;
use crate::simlock::{OnLeaseEnded, SimlockContext, SimlockHost};
use crate::ssh::{LocalAddresses, OnStatus, SshContext, SshHost, is_this_machine, probe};

#[derive(Clone)]
enum Config {
    Ssh(SshDeviceHostConfig),
    Eas(EasDeviceHostConfig),
    Simlock(SimlockDeviceHostConfig),
}

impl Config {
    fn id(&self) -> &str {
        match self {
            Self::Ssh(config) => config.id.as_ref(),
            Self::Eas(config) => config.id.as_ref(),
            Self::Simlock(config) => config.id.as_ref(),
        }
    }

    /// Whether two settings of one id describe the same host.
    fn unchanged(&self, before: &Self) -> bool {
        match (self, before) {
            (Self::Ssh(now), Self::Ssh(before)) => {
                now.label == before.label
                    && now.target == before.target
                    && now.port == before.port
                    && now.identity_file == before.identity_file
            }
            (Self::Eas(now), Self::Eas(before)) => now == before,
            (Self::Simlock(now), Self::Simlock(before)) => now == before,
            _ => false,
        }
    }
}

struct Configured {
    config: Config,
    host: Arc<dyn DeviceHost>,
}

pub(crate) struct ConfiguredHosts {
    ssh: SshContext,
    eas: EasContext,
    simlock: SimlockContext,
    here: LocalAddresses,
    /// In the order they were configured.
    configured: tokio::sync::Mutex<Vec<Configured>>,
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

/// A lease that ended without a close: the host is listed again, so that
/// sessions on it go.
fn relisting(service: &Arc<DeviceService>, host_id: &str) -> OnLeaseEnded {
    let service: Weak<DeviceService> = Arc::downgrade(service);
    let host_id = host_id.to_owned();
    Arc::new(move || {
        if let Some(service) = service.upgrade() {
            let host_id = host_id.clone();
            tokio::spawn(async move {
                if let Err(error) = service.retry_host(&host_id).await {
                    tracing::warn!(host = %host_id, error = %error.message(), "could not list the host");
                }
            });
        }
    })
}

impl ConfiguredHosts {
    pub(crate) fn new(
        ssh: SshContext,
        eas: EasContext,
        simlock: SimlockContext,
        here: LocalAddresses,
    ) -> Self {
        Self {
            ssh,
            eas,
            simlock,
            here,
            configured: tokio::sync::Mutex::new(Vec::new()),
        }
    }

    /// The remote hosts `settings` name: SSH ones that are not this machine,
    /// then Expo ones, then Simlock ones. Each id is the first's.
    async fn wanted(&self, settings: &ServerSettings) -> Vec<Config> {
        let hosts = &settings.device_hosts;
        // Owned futures: borrowing ones are not `Send` for every lifetime.
        let checks: Vec<_> = hosts
            .iter()
            .cloned()
            .map(|host| {
                let env = self.ssh.env.clone();
                let here = self.here.clone();
                async move { is_this_machine(&env, &here, &host).await }
            })
            .collect();
        let local: Vec<bool> = stream::iter(checks).buffered(4).collect().await;
        let ssh = hosts
            .iter()
            .zip(local)
            .filter(|(_, local)| !local)
            .map(|(host, _)| Config::Ssh(host.clone()));
        let eas = settings
            .eas_device_hosts
            .iter()
            .map(|host| Config::Eas(host.clone()));
        let simlock = settings
            .simlock_device_hosts
            .iter()
            .filter(|_| settings.simlock_device_hosts_enabled)
            .map(|host| Config::Simlock(host.clone()));
        let mut next: Vec<Config> = Vec::new();
        for config in ssh.chain(eas).chain(simlock) {
            // This machine's id stays its own.
            let taken =
                config.id() == LOCAL_HOST_ID || next.iter().any(|one| one.id() == config.id());
            if !taken {
                next.push(config);
            }
        }
        next
    }

    /// Makes the service's hosts those the settings name now.
    pub(crate) async fn reconcile(&self, service: &Arc<DeviceService>, settings: &ServerSettings) {
        let mut configured = self.configured.lock().await;
        let next = self.wanted(settings).await;
        let (kept, removed): (Vec<_>, Vec<_>) = std::mem::take(&mut *configured)
            .into_iter()
            .partition(|old| {
                next.iter()
                    .any(|new| new.id() == old.config.id() && new.unchanged(&old.config))
            });
        *configured = kept;
        let ids: Vec<String> = removed
            .iter()
            .map(|old| old.config.id().to_owned())
            .collect();
        service.remove_hosts(&ids).await;
        // Old writers stop before their config goes and before replacements
        // show, without holding up healthy hosts.
        let stops: Vec<_> = removed
            .into_iter()
            .map(|old| {
                let file = config_path(&self.ssh.state_dir, old.config.id(), None);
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
        let mut pools: Vec<Arc<dyn DeviceHost>> = Vec::new();
        for config in next {
            if configured.iter().any(|old| old.config.id() == config.id()) {
                continue;
            }
            let host: Arc<dyn DeviceHost> = match &config {
                Config::Ssh(ssh) => Arc::new(SshHost::new(
                    self.ssh.clone(),
                    ssh.clone(),
                    status_of(service, config.id()),
                )),
                Config::Eas(eas) => Arc::new(EasHost::new(self.eas.clone(), eas.clone())),
                Config::Simlock(simlock) => {
                    let host: Arc<dyn DeviceHost> = Arc::new(SimlockHost::new(
                        self.simlock.clone(),
                        simlock.clone(),
                        relisting(service, config.id()),
                    ));
                    pools.push(host.clone());
                    host
                }
            };
            added.push(host.clone());
            configured.push(Configured { config, host });
        }
        // Refreshed after removals too, so that a late status of an old host
        // does not stay.
        if !added.is_empty() || !ids.is_empty() {
            service.add_hosts(added).await;
        }
        // Each gateway is asked now, so that a refused token shows before
        // anyone opens a device.
        if settings.enable_device_support {
            for host in pools {
                let service = service.clone();
                tokio::spawn(async move {
                    host.platform_availability(Platform::Ios).await;
                    service.refresh_hosts().await;
                });
            }
        }
    }

    /// `device.testHost`: asks a host what it is without starting anything.
    pub(crate) async fn test(
        &self,
        service: &Arc<DeviceService>,
        config: &SshDeviceHostConfig,
    ) -> Result<HostSummary, DeviceError> {
        if is_this_machine(&self.ssh.env, &self.here, config).await {
            return service.local_summary().await;
        }
        let owner = self.ssh.owner(config.id.as_ref());
        probe(&self.ssh.env, config, &owner)
            .await
            .map_err(|failure| failure.device_error(config))
    }
}
