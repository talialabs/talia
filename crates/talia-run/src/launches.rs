//! Tells [`talia_kernel::DelegateLaunches`] how a run's start went and which
//! limits its account met.

use std::sync::Arc;

use talia_kernel::{Cooldown, LimitReport};
use talia_model::{EventBody, StoredEvent, TurnItem};
use talia_provider::{AdapterEvent, ModelCooldown, TerminalStatus, TurnFailure};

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

    /// Passes on the errors that were stored of `event`
    /// (`RunExecutionService.ts:2030-2063`).
    pub async fn report_limits(&self, event: &AdapterEvent, stored: &[Arc<StoredEvent>]) {
        let Some(launches) = self.services.launches.get() else {
            return;
        };
        let (failed, rate_limited, retry_model) = match event {
            AdapterEvent::TurnTerminal { status, .. } => match status {
                TerminalStatus::Failed(failed) => (Some(&**failed), failed.rate_limited, None),
                _ => (None, None, None),
            },
            AdapterEvent::TurnItemUpdated {
                item,
                rate_limited,
                retry_model,
                ..
            } if matches!(**item, TurnItem::Error(_)) => (None, *rate_limited, retry_model.clone()),
            _ => return,
        };
        let own_model = self.records.run.model_selection.model.to_string();
        let model = retry_model.filter(|model| !model.is_empty());
        let model = model.unwrap_or_else(|| own_model.clone());
        for stored in stored {
            let EventBody::TurnItemUpdated(item) = &stored.event.body else {
                continue;
            };
            let TurnItem::Error(item) = &**item else {
                continue;
            };
            let stored_reset = item.failure.reset_at.as_ref().and_then(Option::as_deref);
            let cooldown = failed.and_then(|failed| cooldown_of(failed, stored_reset));
            let retry = |retry: Option<(&str, &str)>| self.session.is_usage_login_current(retry);
            launches
                .observe(LimitReport {
                    instance: &self.origin.instance,
                    item,
                    model: Some(&model),
                    rate_limited: rate_limited == Some(true),
                    cooldown: cooldown.map(|reported| Cooldown {
                        model: own_model.clone(),
                        reported,
                    }),
                    retries: &self.retries,
                    login_current: Some(&retry),
                })
                .await;
        }
    }
}

/// What the agent said about the model, or the reset that was filled in when
/// the failure was stored without one.
fn cooldown_of(failed: &TurnFailure, stored_reset: Option<&str>) -> Option<ModelCooldown> {
    let cooldown = failed.model_cooldown.as_ref();
    let has = |text: Option<&str>| text.is_some_and(|text| !text.is_empty());
    let own_reset = failed.failure.reset_at.as_ref().and_then(Option::as_deref);
    let filled_in = stored_reset.filter(|reset| !reset.is_empty() && !has(own_reset));
    let known = cooldown.and_then(|cooldown| cooldown.reset_at.as_deref());
    match filled_in {
        // Both are ISO texts, compared as such.
        Some(reset) if !has(known) || known.is_some_and(|known| reset > known) => {
            Some(ModelCooldown {
                reset_at: Some(reset.to_owned()),
                window_id: None,
                account_reset_at: cooldown.and_then(|cooldown| cooldown.account_reset_at.clone()),
            })
        }
        _ => cooldown.cloned(),
    }
}
