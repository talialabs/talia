//! `server.checkOtlpEndpoint` (`observability/OtlpEndpointCheck.ts`): posts an
//! empty export to an endpoint and says how it answered. talia exports nothing
//! itself, so no endpoint is a running one and no headers are added.

use std::time::Duration;

use http_body_util::Full;
use hyper::header::CONTENT_TYPE;
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_contracts_rpc::{OtlpEndpointCheckInput, OtlpSignal};
use talia_prims::{Clock, timeout};
use talia_settings::redact_url;
use url::Url;

use crate::http::client;

const TIMEOUT: Duration = Duration::from_secs(5);

/// The endpoint meant by `url`, which a client may have been shown redacted: the
/// saved one it stands for, or itself.
fn target<'a>(settings: &'a ServerSettings, signal: OtlpSignal, url: &'a str) -> &'a str {
    let observability = &settings.observability;
    let saved = match signal {
        OtlpSignal::Traces => &observability.otlp_traces_url,
        OtlpSignal::Metrics => &observability.otlp_metrics_url,
        OtlpSignal::Logs => &observability.otlp_logs_url,
    };
    let saved = saved.as_str();
    if url == redact_url(saved) { saved } else { url }
}

/// The request of an empty export, or nothing for an address that upstream's
/// `fetch` refuses, one with a user name among them.
fn export(signal: OtlpSignal, target: &str) -> Option<hyper::Request<Full<hyper::body::Bytes>>> {
    let mut url = Url::parse(target).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_fragment(None);
    let body = match signal {
        OtlpSignal::Traces => r#"{"resourceSpans":[]}"#,
        OtlpSignal::Metrics => r#"{"resourceMetrics":[]}"#,
        OtlpSignal::Logs => r#"{"resourceLogs":[]}"#,
    };
    hyper::Request::post(url.as_str())
        .header(CONTENT_TYPE, "application/json")
        .body(Full::from(body))
        .ok()
}

pub(crate) async fn check(
    clock: &dyn Clock,
    settings: &ServerSettings,
    input: OtlpEndpointCheckInput,
) -> Value {
    let unreachable = |timed_out| json!({"_tag": "Unreachable", "timedOut": timed_out});
    let target = target(settings, input.signal, input.url.as_ref());
    let Some((request, client)) = export(input.signal, target).zip(client()) else {
        return unreachable(false);
    };
    let started = clock.now_millis();
    match timeout(clock, TIMEOUT, client.request(request)).await {
        None => unreachable(true),
        Some(Err(_)) => unreachable(false),
        Some(Ok(response)) if response.status().is_success() => {
            json!({"_tag": "Accepted", "latencyMs": clock.now_millis() - started})
        }
        Some(Ok(response)) => json!({"_tag": "Rejected", "status": response.status().as_u16()}),
    }
}
