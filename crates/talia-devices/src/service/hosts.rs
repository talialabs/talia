//! Hosts that come and go with the settings (`refreshHosts`).

use std::sync::Arc;

use crate::error::DeviceError;
use crate::host::DeviceHost;
use crate::model::{HostSummary, LOCAL_HOST_ID, Status};

use super::{DeviceService, lock};

impl DeviceService {
    /// Forgets hosts, their devices and the sessions on them.
    pub(crate) async fn remove_hosts(&self, ids: &[String]) {
        // Whoever is connecting to one of them holds the lifecycle lock.
        for host in self.hosts() {
            if ids.iter().any(|id| id == host.id()) {
                host.interrupt();
            }
        }
        if ids.is_empty() {
            return;
        }
        let _lifecycle = self.lifecycle.lock().await;
        lock(&self.hosts).retain(|host| !ids.iter().any(|id| id == host.id()));
        {
            let mut book = lock(&self.book);
            for id in ids {
                book.discovery_details.remove(id);
                book.failed_listings.remove(id);
                book.listing_revisions.remove(id);
                book.published_listing_starts.remove(id);
            }
        }
        self.publish_hosts().await;
    }

    pub(crate) async fn add_hosts(&self, added: Vec<Arc<dyn DeviceHost>>) {
        let _lifecycle = self.lifecycle.lock().await;
        lock(&self.hosts).extend(added);
        self.publish_hosts().await;
    }

    /// Publishes the hosts there are, keeping only what belongs to one.
    /// Publishes what the hosts say of themselves now.
    pub(crate) async fn refresh_hosts(&self) {
        let _lifecycle = self.lifecycle.lock().await;
        self.publish_hosts().await;
    }

    async fn publish_hosts(&self) {
        let summaries = self.summaries().await;
        let ids: Vec<String> = summaries.iter().map(|host| host.id.clone()).collect();
        let present = |id: &str| ids.iter().any(|one| one == id);
        self.publish(|state| {
            state.hosts = summaries;
            state.host_statuses.retain(present);
            state.devices.retain(|device| present(&device.host_id));
            state.sessions.retain(|session| present(&session.host_id));
        })
        .await;
    }

    /// What a host that reconnects on its own says about itself.
    pub(crate) fn report(&self, host_id: &str, status: Status, detail: Option<String>) {
        let detail = detail.map(Some);
        self.set_host_status(host_id, Self::status(status, detail));
    }

    pub(crate) async fn local_summary(&self) -> Result<HostSummary, DeviceError> {
        Ok(self.resolve_host(Some(LOCAL_HOST_ID))?.summary().await)
    }

    /// Stops what this server started, on every host. Devices keep running.
    pub async fn stop_helpers(&self) {
        // An agent's tool call that is installing is not ended by the server
        // stopping, and it holds the lifecycle lock.
        for host in self.hosts() {
            host.interrupt();
        }
        let _lifecycle = self.lifecycle.lock().await;
        futures_util::future::join_all(self.hosts().iter().map(|host| host.stop())).await;
    }
}
