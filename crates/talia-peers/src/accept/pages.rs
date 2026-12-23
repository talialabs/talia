//! What a client reads before it signs in (the two metadata documents) and
//! where it sends a person to approve it: the address it opens, which leads to
//! the app's `/connect-agent` page, and what that page asks about the request.
//! Upstream: `auth/mcpOAuthHttp.ts`, `McpOAuth.ts` (the metadata).

use std::sync::Arc;

use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, LOCATION, REFERRER_POLICY};
use axum::http::request::Parts;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::Response;
use serde::Serialize;
use serde_json::json;
use talia_contracts_rpc::AuthMcpClientAccess as Access;
use url::Url;

use super::http::{Answer, json_answer, not_approved, not_stored, read_json, urls};
use super::{Accept, AuthorizationRequest, NotAuthorized};

/// The app's own page for approving (`APPROVAL_PAGE_PATH`).
const APPROVAL_PAGE: &str = "/connect-agent";
const SCOPES: [&str; 2] = ["orchestration:read", "orchestration:operate"];
/// Upstream's `mcpOAuthError.raw.html`.
const ERROR_PAGE: &str = include_str!("error.html");

pub(super) async fn protected_resource(_: Arc<Accept>, parts: Parts, _: Body) -> Answer {
    let urls = urls(&parts);
    Ok(json_answer(
        StatusCode::OK,
        &json!({
            "resource": urls.resource,
            "authorization_servers": [urls.issuer],
            "scopes_supported": SCOPES,
            "bearer_methods_supported": ["header"],
            "resource_name": "T3 Code",
        }),
    ))
}

pub(super) async fn authorization_server(_: Arc<Accept>, parts: Parts, _: Body) -> Answer {
    let issuer = urls(&parts).issuer;
    Ok(json_answer(
        StatusCode::OK,
        &json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/oauth/mcp/authorize"),
            "token_endpoint": format!("{issuer}/oauth/mcp/token"),
            "registration_endpoint": format!("{issuer}/oauth/mcp/register"),
            "revocation_endpoint": format!("{issuer}/oauth/mcp/revoke"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "scopes_supported": SCOPES,
            "authorization_response_iss_parameter_supported": true,
        }),
    ))
}

fn answer(status: StatusCode, headers: &[(HeaderName, &str)], body: Body) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    for (name, value) in headers {
        if let Ok(value) = HeaderValue::from_str(value) {
            response.headers_mut().insert(name.clone(), value);
        }
    }
    response
}

fn moved(to: &str) -> Response {
    let headers = [
        (LOCATION, to),
        (CACHE_CONTROL, "no-store"),
        (REFERRER_POLICY, "no-referrer"),
    ];
    answer(StatusCode::FOUND, &headers, Body::empty())
}

/// Shown instead of a redirect: no address in the request can be trusted.
fn error_page(description: &str) -> Response {
    let escaped = description
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;");
    let headers = [
        (CONTENT_TYPE, "text/html; charset=utf-8"),
        (
            HeaderName::from_static("content-security-policy"),
            "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
        ),
        (HeaderName::from_static("x-frame-options"), "DENY"),
        (CACHE_CONTROL, "no-store"),
        (REFERRER_POLICY, "no-referrer"),
        (HeaderName::from_static("x-content-type-options"), "nosniff"),
    ];
    let body = ERROR_PAGE.replace("__description__", &escaped);
    answer(StatusCode::BAD_REQUEST, &headers, Body::from(body))
}

/// The address an agent opens in a browser. A request that holds goes on to the
/// app's approval page with the same query.
pub(super) async fn authorize(accept: Arc<Accept>, parts: Parts, _: Body) -> Answer {
    let urls = urls(&parts);
    // As a URL writes it, so that nothing odd reaches the `Location` header.
    let query = parts.uri.query().and_then(|query| {
        let mut url = Url::parse(&urls.issuer).ok()?;
        url.set_query(Some(query));
        url.query().map(str::to_owned)
    });
    let mut request = AuthorizationRequest::default();
    let given = query.as_deref().unwrap_or_default();
    for (name, value) in url::form_urlencoded::parse(given.as_bytes()) {
        request.set(&name, value.into_owned());
    }
    Ok(match accept.asked_on_a_page(&parts, urls, request) {
        Ok(_) => moved(&match &query {
            Some(query) => format!("{APPROVAL_PAGE}?{query}"),
            None => APPROVAL_PAGE.to_owned(),
        }),
        Err(NotAuthorized::Page(message)) => error_page(&message),
        Err(NotAuthorized::Redirect(url)) => moved(&url),
    })
}

/// `AuthMcpApprovalPrompt`: what the approval page shows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Prompt {
    client_name: String,
    redirect_host: String,
    environment_host: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    csrf_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    one_click_access: Option<Vec<Access>>,
}

/// `URL.host`: with the port, unless it is the scheme's own.
fn host(address: &str) -> String {
    let Ok(url) = Url::parse(address) else {
        return String::new();
    };
    let name = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_owned(),
    }
}

pub(super) async fn approval(accept: Arc<Accept>, parts: Parts, body: Body) -> Answer {
    let request: AuthorizationRequest = read_json(&parts, body).await?;
    let urls = urls(&parts);
    let environment_host = host(&urls.issuer);
    let authorization = match accept.asked_on_a_page(&parts, urls, request) {
        Ok(authorization) => authorization,
        Err(NotAuthorized::Page(message)) => return Err(not_approved(&message)),
        Err(NotAuthorized::Redirect(url)) => {
            return Ok(json_answer(StatusCode::OK, &json!({ "redirectTo": url })));
        }
    };
    let approving = accept.approving(&parts, &authorization).await;
    let (csrf_token, one_click_access) = approving.unzip();
    let prompt = Prompt {
        client_name: authorization.name,
        redirect_host: host(&authorization.redirect_uri),
        environment_host,
        csrf_token,
        one_click_access,
    };
    Ok(not_stored(json_answer(StatusCode::OK, &prompt)))
}
