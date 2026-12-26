//! A [`Call`] that the server answers over HTTP and not on the socket: its name is the path of
//! the route (`/api/pull-requests/diff`), to which its payload is posted. Whoever asks need not
//! know: the answer is an [`Event::Answered`] as every other, and it is asked again after a broken
//! connection by the same rule.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use hyper::{Method, Request, StatusCode, header};
use serde_json::Value;

use super::calls::{Call, not_reached};
use super::{Event, Worker};
use crate::http::HttpError;
use crate::keys::Keys;
use crate::rpc::{self, Refusal};

/// The words of an answer that was lost with the connection.
pub(super) const BROKE: &str = "The connection broke before the server answered.";
const LATE: &str = "The server did not confirm it in time.";
/// When a request breaks, the socket beside it is about to: so long is waited to see it.
const NOTICE: Duration = Duration::from_secs(1);

impl Call {
    /// Its name is a path of the server's HTTP API.
    #[must_use]
    pub fn is_posted(&self) -> bool {
        self.method.starts_with('/')
    }
}

impl Worker {
    /// Asks beside the socket.
    pub(super) fn post(&self, number: u64, call: Call) {
        let keys = self.gate.keys();
        let (events, wake) = (self.events.clone(), Arc::clone(&self.wake));
        let once = (!call.asks_again()).then(|| Arc::clone(&self.posting));
        tokio::spawn(async move {
            let answer = ask(&keys, &call).await;
            drop(once);
            // Nobody listens when the app is closing.
            let _ = events.send(Event::Answered { number, answer });
            wake();
        });
    }
}

async fn ask(keys: &Keys, call: &Call) -> Result<Value, Refusal> {
    let apart = AtomicBool::new(false);
    let asking = async {
        // It failed once on a connection that did not break.
        let mut failed = false;
        loop {
            let error = tokio::select! {
                biased;
                sent = send(keys, call) => match sent {
                    Ok((status, body)) => return read(status, &body),
                    Err(error) => error.to_string(),
                },
                () = keys.lost() => BROKE.to_owned(),
            };
            if !call.asks_again() {
                return Err(not_reached(&error));
            }
            if tokio::time::timeout(NOTICE, keys.lost()).await.is_ok() {
                apart.store(true, Relaxed);
                if keys.connected().await.is_err() {
                    return Err(not_reached(BROKE));
                }
                apart.store(false, Relaxed);
                failed = false;
            } else if std::mem::replace(&mut failed, true) {
                return Err(not_reached(&error));
            }
        }
    };
    let answer = tokio::time::timeout(call.waits(), asking).await;
    answer.unwrap_or_else(|_| Err(not_reached(if apart.load(Relaxed) { BROKE } else { LATE })))
}

async fn send(keys: &Keys, call: &Call) -> Result<(StatusCode, hyper::body::Bytes), HttpError> {
    let body = talia_json::stringify(&call.payload);
    let request = Request::builder()
        .method(Method::POST)
        .uri(call.method)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, body.len());
    keys.transfer(call.waits(), request, body.into(), true)
        .await
}

fn read(status: StatusCode, body: &[u8]) -> Result<Value, Refusal> {
    let answer = serde_json::from_slice::<Value>(body);
    if status.is_success() {
        return answer.map_err(|error| Refusal {
            tag: String::new(),
            text: HttpError::Unreadable(error.to_string()).to_string(),
        });
    }
    let error = answer.unwrap_or_default();
    let tag = error["_tag"].as_str().unwrap_or_default();
    Err(Refusal {
        tag: tag.to_owned(),
        text: words(tag, &error).unwrap_or_else(|| match status {
            StatusCode::UNAUTHORIZED => HttpError::SignInRefused.to_string(),
            _ if tag.is_empty() => HttpError::Status(status).to_string(),
            // As an error of a call on the socket arrives.
            _ => rpc::said(&error),
        }),
    })
}

/// The errors that every route can answer with, whose words the web app has and not the wire
/// (`environmentHttp.ts`, `pullRequestDiffHttp.ts`).
fn words(tag: &str, error: &Value) -> Option<String> {
    let field = |name: &str| error[name].as_str().filter(|word| !word.trim().is_empty());
    let reason = field("reason").unwrap_or("unknown");
    Some(match tag {
        "EnvironmentAuthInvalidError" => match field("credentialFailureReason") {
            Some("session_expired") => {
                "This environment session has expired. Pair this device again.".to_owned()
            }
            Some("session_revoked") => "This environment session was revoked. Pair this device \
                                        again to restore access."
                .to_owned(),
            _ if reason == "invalid_credential" => "This environment session is no longer valid \
                                                    (invalid_credential). Pair this device again."
                .to_owned(),
            _ => format!("The environment rejected this client's credentials ({reason})."),
        },
        "EnvironmentScopeRequiredError" => {
            let scope = field("requiredPermission").or_else(|| field("requiredScope"));
            format!(
                "This request needs the {} scope, which this client does not have.",
                scope.unwrap_or("missing")
            )
        }
        "EnvironmentConnectApprovalPendingError" => {
            "This device is waiting for approval on the host.".to_owned()
        }
        "EnvironmentOperationForbiddenError" => {
            format!("The environment refused this operation ({reason}).")
        }
        "EnvironmentRequestInvalidError" => {
            format!("The environment rejected the request ({reason}).")
        }
        "EnvironmentInternalError" => field("detail").map_or_else(
            || format!("The environment failed to answer this request ({reason})."),
            |detail| detail.trim().to_owned(),
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
