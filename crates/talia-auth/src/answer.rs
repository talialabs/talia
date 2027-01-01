//! HTTP answers, in upstream's words. Upstream: `auth/http.ts`,
//! `packages/contracts/src/environmentHttp.ts` 198-311.

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONNECTION, CONTENT_TYPE, HeaderName, PRAGMA, SET_COOKIE, WWW_AUTHENTICATE,
};
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use serde::Serialize;
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_prims::{DateTimeUtc, Random};

use crate::error::{AuthError, Ended};
use crate::scopes::Required;

fn with(mut response: Response, name: HeaderName, value: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(value) {
        response.headers_mut().append(name, value);
    }
    response
}

fn respond(status: StatusCode, body: impl Into<Body>) -> Response {
    let mut response = Response::new(body.into());
    *response.status_mut() = status;
    response
}

pub(crate) fn json(status: StatusCode, body: &impl Serialize) -> Response {
    match talia_json::to_vec(body) {
        Ok(body) => with(respond(status, body), CONTENT_TYPE, "application/json"),
        Err(error) => {
            tracing::error!(%error, "could not write an answer");
            respond(StatusCode::INTERNAL_SERVER_ERROR, Body::empty())
        }
    }
}

pub(crate) fn ok(body: &impl Serialize) -> Response {
    json(StatusCode::OK, body)
}

/// A body that is not what the route takes: upstream says no more than this.
pub(crate) fn malformed() -> Response {
    respond(StatusCode::BAD_REQUEST, Body::empty())
}

pub(crate) fn too_large() -> Response {
    with(
        respond(StatusCode::PAYLOAD_TOO_LARGE, Body::empty()),
        CONNECTION,
        "close",
    )
}

pub(crate) fn unsupported_type(content_type: &str) -> Response {
    with(
        respond(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            format!("Unsupported content-type: {content_type}"),
        ),
        CONTENT_TYPE,
        "text/plain",
    )
}

/// For answers with a credential in them, and refusals of one.
pub(crate) fn not_stored(response: Response) -> Response {
    let response = with(response, CACHE_CONTROL, "no-store");
    with(response, PRAGMA, "no-cache")
}

pub(crate) fn with_dpop_challenge(response: Response, wanted: bool) -> Response {
    if wanted {
        with(response, WWW_AUTHENTICATE, "DPoP")
    } else {
        response
    }
}

/// Adds the session cookie. `token` is this server's own: letters, digits,
/// `-`, `_` and `.`, which a cookie takes as they are.
pub(crate) fn with_session_cookie(
    response: Response,
    name: &str,
    token: &str,
    expires_at: DateTimeUtc,
    secure: bool,
) -> Response {
    let expires = http_date(expires_at);
    let secure = if secure { "Secure; " } else { "" };
    with(
        response,
        SET_COOKIE,
        &format!("{name}={token}; Path=/; Expires={expires}; HttpOnly; {secure}SameSite=Lax"),
    )
}

/// `Date.prototype.toUTCString`.
fn http_date(time: DateTimeUtc) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts = time.parts();
    let name = |names: &[&'static str], index: i64| {
        usize::try_from(index)
            .ok()
            .and_then(|index| names.get(index).copied())
            .unwrap_or_default()
    };
    format!(
        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
        name(&DAYS, parts.week_day),
        parts.day,
        name(&MONTHS, parts.month - 1),
        parts.year,
        parts.hour,
        parts.minute,
        parts.second,
    )
}

fn trace_id(random: &dyn Random) -> String {
    let mut bytes = [0; 16];
    random.fill(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Refusal<'a> {
    #[serde(rename = "_tag")]
    tag: &'static str,
    code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_failure_reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dpop_failure_reason: Option<&'static str>,
    #[serde(flatten)]
    required: Option<Required>,
    trace_id: String,
}

impl<'a> Refusal<'a> {
    fn new(random: &dyn Random, tag: &'static str, code: &'static str, reason: &'a str) -> Self {
        Self {
            tag,
            code,
            reason: Some(reason),
            credential_failure_reason: None,
            dpop_failure_reason: None,
            required: None,
            trace_id: trace_id(random),
        }
    }
}

pub(crate) fn invalid_request(random: &dyn Random, reason: &str) -> Response {
    json(
        StatusCode::BAD_REQUEST,
        &Refusal::new(
            random,
            "EnvironmentRequestInvalidError",
            "invalid_request",
            reason,
        ),
    )
}

pub(crate) fn scope_required(random: &dyn Random, scope: Scope) -> Response {
    let refusal = Refusal {
        reason: None,
        required: Some(scope.into()),
        ..Refusal::new(
            random,
            "EnvironmentScopeRequiredError",
            "insufficient_scope",
            "",
        )
    };
    json(StatusCode::FORBIDDEN, &refusal)
}

/// The answer to a request that failed. `internal` names what was not done
/// when the server is at fault; the cause is only in the log.
pub(crate) fn refusal(random: &dyn Random, error: &AuthError, internal: &str) -> Response {
    let invalid = |reason| {
        Refusal::new(
            random,
            "EnvironmentAuthInvalidError",
            "auth_invalid",
            reason,
        )
    };
    let refusal = match error {
        AuthError::Missing => invalid("missing_credential"),
        AuthError::Invalid(_) => invalid("invalid_credential"),
        AuthError::Ended(ended) => Refusal {
            credential_failure_reason: Some(match ended {
                Ended::Expired => "session_expired",
                Ended::Revoked => "session_revoked",
            }),
            ..invalid("invalid_credential")
        },
        AuthError::Proof(failure, _) => Refusal {
            dpop_failure_reason: Some(failure.wire()),
            ..invalid("invalid_credential")
        },
        AuthError::Waiting(_) => {
            let refusal = Refusal {
                reason: None,
                ..Refusal::new(
                    random,
                    "EnvironmentConnectApprovalPendingError",
                    "connect_approval_pending",
                    "",
                )
            };
            return json(StatusCode::FORBIDDEN, &refusal);
        }
        // Not upstream's, and only for an app that asks for what is not upstream's.
        AuthError::ServiceIsThere => {
            let refusal = Refusal {
                reason: None,
                ..Refusal::new(random, "TaliaConnectIsThereError", "connect_is_there", "")
            };
            return json(StatusCode::CONFLICT, &refusal);
        }
        AuthError::WithoutService => {
            let refusal = Refusal {
                reason: None,
                ..Refusal::new(random, "TaliaConnectOutageError", "connect_outage", "")
            };
            return json(StatusCode::FORBIDDEN, &refusal);
        }
        // Not one of upstream's that says the session is over: it is good everywhere else.
        AuthError::AccountOnly => {
            let refusal = Refusal {
                reason: None,
                ..Refusal::new(random, "TaliaAccountOnlyError", "account_only", "")
            };
            return json(StatusCode::FORBIDDEN, &refusal);
        }
        AuthError::CodeForAnybody => {
            let refusal = Refusal {
                reason: None,
                ..Refusal::new(random, "TaliaUnencryptedError", "unencrypted", "")
            };
            return json(StatusCode::FORBIDDEN, &refusal);
        }
        AuthError::ScopeNotGranted => return invalid_request(random, "scope_not_granted"),
        AuthError::OwnSession => {
            let refusal = Refusal::new(
                random,
                "EnvironmentOperationForbiddenError",
                "operation_forbidden",
                "current_session_revoke_not_allowed",
            );
            return json(StatusCode::FORBIDDEN, &refusal);
        }
        AuthError::Store(_) | AuthError::Record(_) | AuthError::Starting | AuthError::Claims => {
            let refusal = Refusal::new(
                random,
                "EnvironmentInternalError",
                "internal_error",
                internal,
            );
            tracing::error!(
                reason = internal,
                trace_id = refusal.trace_id,
                cause = %error,
                "environment api operation failed"
            );
            return json(StatusCode::INTERNAL_SERVER_ERROR, &refusal);
        }
    };
    json(StatusCode::UNAUTHORIZED, &refusal)
}
