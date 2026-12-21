//! Branded ids. Placeholder for the same names in `talia-contracts`.

use std::fmt;

use serde::{Deserialize, Serialize};

macro_rules! ids {
    ($($name:ident),* $(,)?) => {$(
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    )*};
}

ids!(
    CheckpointId,
    CheckpointScopeId,
    CommandId,
    ContextHandoffId,
    ContextTransferId,
    EventId,
    MessageId,
    NodeId,
    PlanId,
    ProjectId,
    ProviderDriverKind,
    ProviderInstanceId,
    ProviderSessionId,
    ProviderThreadId,
    ProviderTurnId,
    RawEventId,
    RunAttemptId,
    RunId,
    RuntimeRequestId,
    ThreadId,
    TurnItemId,
);

// Closed sets upstream declares with `Schema.Literals`; enums in `talia-contracts`.
ids!(ApprovalDecision, InteractionMode, RunStatus, RuntimeMode);
