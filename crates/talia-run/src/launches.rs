//! Tells [`talia_kernel::DelegateLaunches`] how a run's start went.

use crate::job::Job;

impl Job {
    /// The agent has the prompt.
    pub async fn launch_accepted(&self) {
        if let Some(launches) = self.services.launches.get() {
            launches.accepted(&self.origin.attempt).await;
        }
    }

    /// The turn ended or never began. Said before the end is stored, which can
    /// take long. A second call for the same attempt changes nothing.
    pub async fn launch_over(&self, completed: bool) {
        if let Some(launches) = self.services.launches.get() {
            launches.finish(&self.origin.attempt, completed).await;
        }
    }
}
