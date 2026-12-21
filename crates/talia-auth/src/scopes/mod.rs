//! Scopes: who has which, and how they look to a client.
//! Upstream: `packages/contracts/src/auth.ts`.

use serde::Serialize;
use serde_json::Value;
use talia_app::{ClientSession, RpcError};
use talia_contracts::AuthEnvironmentScope as Scope;

/// What a pairing code gives when nobody says otherwise.
const STANDARD: [Scope; 16] = [
    Scope::OrchestrationRead,
    Scope::OrchestrationOperate,
    Scope::SettingsWrite,
    Scope::ProvidersManage,
    Scope::EnvironmentMaintain,
    Scope::PreviewOperate,
    Scope::DiagnosticsRead,
    Scope::TerminalRead,
    Scope::TerminalOperate,
    Scope::SourceControlWrite,
    Scope::FilesystemRead,
    Scope::FilesystemWrite,
    Scope::RelayRead,
    Scope::AccessRead,
    Scope::AccessWrite,
    Scope::RelayWrite,
];

pub(crate) fn standard() -> Vec<Scope> {
    STANDARD.to_vec()
}

/// What the startup address gives.
pub(crate) fn administrative() -> Vec<Scope> {
    let mut scopes = standard();
    scopes.push(Scope::RelayConfigure);
    scopes
}

/// Whether a client may ask for it. `review:write` is only read from old rows.
pub(crate) fn can_be_granted(scope: Scope) -> bool {
    scope != Scope::ReviewWrite
}

/// Scopes as clients read them: `scopes` has only the names older clients
/// know, `permissions` has all.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Granted {
    pub scopes: Vec<Scope>,
    pub permissions: Vec<Scope>,
}

impl From<&[Scope]> for Granted {
    fn from(permissions: &[Scope]) -> Self {
        let known = |scope: &Scope| {
            matches!(
                scope,
                Scope::OrchestrationRead
                    | Scope::OrchestrationOperate
                    | Scope::TerminalOperate
                    | Scope::ReviewWrite
                    | Scope::AccessRead
                    | Scope::AccessWrite
                    | Scope::RelayRead
                    | Scope::RelayWrite
            )
        };
        Self {
            scopes: permissions.iter().copied().filter(known).collect(),
            permissions: permissions.to_vec(),
        }
    }
}

/// A missing scope: its nearest name older clients know, and its own.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Required {
    pub required_scope: Scope,
    pub required_permission: Scope,
}

impl From<Scope> for Required {
    fn from(scope: Scope) -> Self {
        let required_scope = match scope {
            Scope::RelayConfigure => Scope::RelayWrite,
            Scope::FilesystemRead | Scope::DiagnosticsRead => Scope::OrchestrationRead,
            Scope::SettingsWrite
            | Scope::ProvidersManage
            | Scope::EnvironmentMaintain
            | Scope::PreviewOperate
            | Scope::SourceControlWrite
            | Scope::FilesystemWrite => Scope::OrchestrationOperate,
            Scope::TerminalRead => Scope::TerminalOperate,
            other => other,
        };
        Self {
            required_scope,
            required_permission: scope,
        }
    }
}

/// Until the table of methods is in, nobody may call anything.
pub(crate) fn authorize(
    _session: &ClientSession,
    _method: &str,
    _payload: &Value,
) -> Result<(), RpcError> {
    Err(RpcError::Die("no scopes yet".to_owned()))
}
