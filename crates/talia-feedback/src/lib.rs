//! The cards that ask a user to approve a feedback report about T3 Code which
//! an agent wrote for them (`apps/server/src/feedback` of upstream).
//!
//! An agent makes a report with `t3_feedback` (`submit.rs`). talia sends nothing to anybody either: an approved report is
//! kept in the database, and its card says that it was not sent, as upstream's
//! does when telemetry is off.

mod answer;
mod card;
mod list;
mod subject;
mod submit;
mod trace;

pub use list::{ListError, list};
use std::sync::Arc;

use serde_json::Value;
use talia_app::{EnvironmentCapabilities, Feature, Registry, RpcError, RpcRequest};
use talia_contracts_rpc::AgentFeedbackAnswerInput;
use talia_kernel::{AGENT_FEEDBACK_OFFERED, AgentFeedback, OrchestrationRegistry};
use talia_reports::scrub;

pub struct FeedbackFeature {
    /// Whether agents are offered reports ([`AGENT_FEEDBACK_OFFERED`]).
    pub offered: bool,
}

impl Default for FeedbackFeature {
    fn default() -> Self {
        Self {
            offered: AGENT_FEEDBACK_OFFERED,
        }
    }
}

impl Feature for FeedbackFeature {
    fn name(&self) -> &'static str {
        "feedback"
    }

    fn register(&self, app: &mut Registry) {
        app.command(card::COMMAND, Arc::new(card::Record));
        let submit = submit::Submit {
            env: app.needs(),
            store: app.needs(),
            reads: app.needs(),
            dispatcher: app.needs(),
            settings: app.needs(),
            providers: app.wants(),
            limits: tokio::sync::Mutex::default(),
            offered: self.offered,
        };
        app.provides::<dyn AgentFeedback>(Arc::new(submit));
        if self.offered {
            app.slot::<EnvironmentCapabilities>()
                .announce(&["agentFeedback"]);
        }
        let reports = Arc::new(answer::Reports {
            env: app.needs(),
            store: app.needs(),
            reads: app.needs(),
            dispatcher: app.needs(),
            settings: app.needs(),
            answering: tokio::sync::Mutex::default(),
            offered: self.offered,
        });
        app.unary("agentFeedback.answerRequest", move |request: RpcRequest| {
            let reports = Arc::clone(&reports);
            async move {
                let input: AgentFeedbackAnswerInput = serde_json::from_value(request.payload)
                    .map_err(|error| RpcError::Die(error.to_string()))?;
                // Runs to its end if the client leaves, so that a stored
                // report does not leave its card open.
                match tokio::spawn(async move { reports.answer(input).await }).await {
                    Ok(Ok(())) => Ok(Value::Null),
                    Ok(Err(refused)) => Err(refused.rpc()),
                    Err(error) => Err(RpcError::Die(error.to_string())),
                }
            }
        });
    }
}
