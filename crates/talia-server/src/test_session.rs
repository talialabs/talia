//! A session for whoever knows a secret, in place of `talia-auth`. Only a
//! server started with [`crate::options::TEST_SESSION`] has it. No other machine
//! can link to such a server.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use subtle::ConstantTimeEq;
use talia_app::{BodyDeadline, ClientSession, Feature, Registry, RpcError};
use talia_auth::{
    CodeRefused, Connection, LinkCode, LinkRefused, LinkSession, LinkSessions, LinkedCaller,
    SessionCheck, TicketUse,
};
use talia_contracts::{AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access};
use talia_tunnel::TunnelFeature;
use tokio_util::sync::CancellationToken;

pub struct TestSession(pub String);

/// The name of `talia-auth`'s feature, which provides the same services.
const SIGN_IN: &str = "auth";

impl TestSession {
    /// Such a server never opens a tunnel either, and calls no phone: whose a
    /// session is and the signatures come from the two that are taken out.
    pub fn replace_sign_in(self, features: &mut Vec<Box<dyn Feature>>) {
        let without = [SIGN_IN, "tunnel", "connect", "notices"];
        features.retain(|feature| !without.contains(&feature.name()));
        features.push(Box::new(TunnelFeature::closed()));
        features.push(Box::new(self));
    }
}

struct Check(String);

impl Feature for TestSession {
    fn name(&self) -> &'static str {
        "test-session"
    }

    fn register(&self, app: &mut Registry) {
        app.provides::<dyn SessionCheck>(Arc::new(Check(self.0.clone())));
        app.provides::<dyn LinkSessions>(Arc::new(NoLinks));
    }
}

/// All that a client on this machine may do.
const SCOPES: &[Scope] = &[
    Scope::OrchestrationRead,
    Scope::OrchestrationOperate,
    Scope::SettingsWrite,
    Scope::ProvidersManage,
    Scope::EnvironmentMaintain,
    Scope::PreviewOperate,
    Scope::DiagnosticsRead,
    Scope::TerminalRead,
    Scope::TerminalOperate,
    Scope::FilesystemRead,
    Scope::FilesystemWrite,
    Scope::ReviewWrite,
    Scope::SourceControlWrite,
    Scope::AccessRead,
    Scope::AccessWrite,
    Scope::RelayRead,
    Scope::RelayWrite,
];

impl Check {
    fn session(&self, parts: &Parts, ticket: bool) -> Result<ClientSession, Response> {
        let query = parts.uri.query().unwrap_or_default();
        let mut query: BTreeMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        let shown = query.remove("wsTicket").filter(|_| ticket);
        let bearer = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        let secret = shown.as_deref().or(bearer).unwrap_or_default();
        if !bool::from(secret.as_bytes().ct_eq(self.0.as_bytes())) {
            return Err(StatusCode::UNAUTHORIZED.into_response());
        }
        BodyDeadline::vouch_for(&parts.extensions);
        Ok(ClientSession {
            session_id: "test-session".to_owned(),
            client_id: String::new(),
            scopes: SCOPES
                .iter()
                .map(|scope| scope.as_str().to_owned())
                .collect(),
            query,
        })
    }
}

#[async_trait]
impl SessionCheck for Check {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        self.session(parts, false)
    }

    /// It has every scope.
    async fn authenticate_for(&self, parts: &Parts, _: Scope) -> Result<ClientSession, Response> {
        self.session(parts, false)
    }

    async fn authenticate_upgrade(
        &self,
        parts: &Parts,
        _route: TicketUse,
    ) -> Result<ClientSession, Response> {
        self.session(parts, true)
    }

    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn connected(&self, _: &ClientSession) -> Connection {
        Connection::new(CancellationToken::new(), ())
    }
}

/// Without sign-in there are no sessions for links.
struct NoLinks;

#[async_trait]
impl LinkSessions for NoLinks {
    async fn authenticate(&self, _: &Parts) -> Result<LinkedCaller, LinkRefused> {
        Err(LinkRefused::Credential)
    }

    async fn ended(&self, _: &str) {}

    fn revocations(&self) -> u64 {
        0
    }

    async fn spend_code(&self, _: &str, _: Access) -> Result<(), CodeRefused> {
        Err(CodeRefused::Unknown)
    }

    async fn issue(
        &self,
        _: &Parts,
        _: &str,
        _: Access,
        _: u64,
    ) -> Result<LinkSession, LinkRefused> {
        Err(LinkRefused::Credential)
    }

    async fn revoke(&self, _: &str) -> Result<(), LinkRefused> {
        Ok(())
    }

    async fn link_code(
        &self,
        _: &LinkedCaller,
        _: Access,
        _: &str,
    ) -> Result<LinkCode, LinkRefused> {
        Err(LinkRefused::Credential)
    }

    async fn client_code(
        &self,
        _: &LinkedCaller,
        _: &[Scope],
        _: &str,
    ) -> Result<Option<LinkCode>, LinkRefused> {
        Err(LinkRefused::Credential)
    }

    async fn client_label(&self, _: &str) -> String {
        String::new()
    }
}
