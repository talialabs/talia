//! `POST /api/observability/v1/traces`, where the web app sends its own spans.
//! Upstream records them and passes them on; talia keeps none yet, but only a
//! signed-in client that may operate gets to send them, as upstream has it.

use std::sync::Arc;

use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse as _, Response};
use talia_auth::SessionCheck;
use talia_contracts::AuthEnvironmentScope as Scope;

use crate::reply;

pub(crate) const PATH: &str = "/api/observability/v1/traces";

/// Without sign-in on this server nobody may.
pub(crate) async fn receive(auth: Option<&Arc<dyn SessionCheck>>, parts: &Parts) -> Response {
    let mut response = match auth {
        None => StatusCode::UNAUTHORIZED.into_response(),
        Some(auth) => match auth
            .authenticate_for(parts, Scope::OrchestrationOperate)
            .await
        {
            Ok(_) => StatusCode::NO_CONTENT.into_response(),
            Err(refusal) => refusal,
        },
    };
    reply::add_cors(response.headers_mut());
    response
}
