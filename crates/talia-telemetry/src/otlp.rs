//! `server.checkOtlpEndpoint` (`observability/OtlpEndpointCheck.ts`): posts an
//! empty export to an endpoint and says how it answered. The running address is
//! checked with its headers, which are secrets: they go there and nowhere else.

use std::time::Duration;

use http_body_util::Full;
use hyper::header::{CONTENT_TYPE, HeaderName, HeaderValue};
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_contracts_rpc::{OtlpEndpointCheckInput, OtlpSignal};
use talia_kernel::SignalExport;
use talia_prims::{Clock, timeout};
use talia_settings::redact_url;
use url::Url;

use crate::http::client;

const TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) fn name(signal: OtlpSignal) -> &'static str {
    match signal {
        OtlpSignal::Traces => "traces",
        OtlpSignal::Metrics => "metrics",
        OtlpSignal::Logs => "logs",
    }
}

/// The endpoint meant by `url`, which a client may have been shown redacted: the
/// running or the saved one it stands for, or itself. `true` for the running
/// one, which alone gets the headers.
fn target<'a>(saved: &'a str, running: Option<&'a str>, url: &'a str) -> (&'a str, bool) {
    // A saved endpoint whose credentials changed since the start can look like
    // the running one; the saved one is what is shown, so it is checked, without
    // headers, as at a start.
    let saved = (running != Some(url) && url == redact_url(saved)).then_some(saved);
    if let Some(running) = running {
        let meant = url == running
            || match saved {
                Some(saved) => saved == running,
                None => url == redact_url(running),
            };
        if meant {
            return (running, true);
        }
    }
    (saved.unwrap_or(url), false)
}

/// The request of an empty export, or nothing for an address or a header that
/// upstream's `fetch` refuses, an address with a user name among them.
fn export(
    signal: OtlpSignal,
    target: &str,
    headers: &[(String, String)],
    protobuf: bool,
) -> Option<hyper::Request<Full<hyper::body::Bytes>>> {
    let mut url = Url::parse(target).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_fragment(None);
    // An empty list is nothing at all in protobuf.
    let (kind, body) = match (protobuf, signal) {
        (true, _) => ("application/x-protobuf", ""),
        (false, OtlpSignal::Traces) => ("application/json", r#"{"resourceSpans":[]}"#),
        (false, OtlpSignal::Metrics) => ("application/json", r#"{"resourceMetrics":[]}"#),
        (false, OtlpSignal::Logs) => ("application/json", r#"{"resourceLogs":[]}"#),
    };
    let mut request = hyper::Request::post(url.as_str());
    let sent = request.headers_mut()?;
    for (name, value) in headers {
        let name = HeaderName::try_from(name.as_str()).ok()?;
        let mut value = HeaderValue::try_from(value.as_str()).ok()?;
        value.set_sensitive(true);
        sent.insert(name, value);
    }
    sent.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    request.body(Full::from(body)).ok()
}

pub(crate) async fn check(
    clock: &dyn Clock,
    settings: &ServerSettings,
    running: Option<SignalExport>,
    input: OtlpEndpointCheckInput,
) -> Value {
    let unreachable = |timed_out| json!({"_tag": "Unreachable", "timedOut": timed_out});
    let observability = &settings.observability;
    let saved = match input.signal {
        OtlpSignal::Traces => &observability.otlp_traces_url,
        OtlpSignal::Metrics => &observability.otlp_metrics_url,
        OtlpSignal::Logs => &observability.otlp_logs_url,
    };
    let url = running.as_ref().and_then(|running| running.url.as_deref());
    let (target, is_running) = target(saved.as_str(), url, input.url.as_ref());
    let headers = running
        .as_ref()
        .filter(|_| is_running)
        .map_or(&[][..], |running| running.headers.as_slice());
    let protobuf = running.as_ref().is_some_and(|running| running.protobuf);
    let request = export(input.signal, target, headers, protobuf);
    let Some((request, client)) = request.zip(client()) else {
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
