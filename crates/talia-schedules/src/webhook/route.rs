//! What the sender is told (`webhookRoute.ts`). The route itself, with the
//! limits on method and size, is `talia-workflows`', which hands over every hook
//! that is not a workflow's.

use async_trait::async_trait;
use serde_json::json;
use talia_kernel::{HookAnswer, HookRequest, TaskHooks};
use talia_prims::meter;

use super::trigger::Outcome;
use crate::service::Schedules;

fn answer(status: u16, body: serde_json::Value, outcome: &'static str) -> HookAnswer {
    HookAnswer {
        status,
        body,
        outcome,
    }
}

#[async_trait]
impl TaskHooks for Schedules {
    async fn deliver(&self, request: HookRequest) -> HookAnswer {
        let this = self.clone();
        let hook_id = request.hook_id.clone();
        let source = match request.relayed {
            Some(_) => "relay",
            None => "direct",
        };
        // A sender that hangs up must not leave a delivery half taken in.
        let taken = self.spawn(async move {
            meter::timed(&meter::WEBHOOK_DELIVERY_DURATION, this.trigger(request)).await
        });
        let told = match taken.await {
            Ok(Some(Ok(Outcome::Accepted {
                delivery_id,
                outcome,
            }))) => answer(202, json!({ "deliveryId": delivery_id }), outcome),
            Ok(Some(Ok(Outcome::NotFound))) => {
                answer(404, json!({ "error": "hook_not_found" }), "not_found")
            }
            Ok(Some(Ok(Outcome::RejectedSignature))) => answer(
                401,
                json!({ "error": "invalid_signature" }),
                "rejected_signature",
            ),
            Ok(Some(Ok(Outcome::Disabled))) => {
                answer(409, json!({ "error": "hook_disabled" }), "disabled")
            }
            Ok(Some(Ok(Outcome::RateLimited(outcome)))) => {
                answer(429, json!({ "error": outcome }), outcome)
            }
            Ok(Some(Ok(Outcome::Expired))) => {
                answer(410, json!({ "error": "delivery_too_old" }), "expired")
            }
            failed => {
                if let Ok(Some(Err(error))) = failed {
                    tracing::warn!(hook = hook_id, %error, "a webhook delivery failed");
                }
                answer(500, json!({ "error": "internal_error" }), "error")
            }
        };
        meter::count(
            &meter::WEBHOOK_DELIVERIES,
            &[("outcome", told.outcome), ("source", source)],
        );
        told
    }

    async fn refused(&self, hook_id: &str, token: &str) -> Option<HookAnswer> {
        match self.opened(hook_id, token).await {
            Ok(Some(_)) => None,
            Ok(None) => Some(answer(
                404,
                json!({ "error": "hook_not_found" }),
                "not_found",
            )),
            Err(error) => {
                tracing::warn!(hook = hook_id, %error, "a webhook delivery failed");
                Some(answer(500, json!({ "error": "internal_error" }), "error"))
            }
        }
    }
}
