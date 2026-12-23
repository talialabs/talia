//! Where traces, metrics and logs are sent (`TelemetryExportSettings.tsx`).

use serde_json::{Value, json};

/// Asks an OTLP receiver whether it takes a signal.
pub const CHECK: &str = "server.checkOtlpEndpoint";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Traces,
    Metrics,
    Logs,
}

impl Signal {
    pub const ALL: [Self; 3] = [Self::Traces, Self::Metrics, Self::Logs];

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Traces => "traces",
            Self::Metrics => "metrics",
            Self::Logs => "logs",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Traces => "Traces endpoint",
            Self::Metrics => "Metrics endpoint",
            Self::Logs => "Logs endpoint",
        }
    }

    /// Its key in `observability`.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Traces => "otlpTracesUrl",
            Self::Metrics => "otlpMetricsUrl",
            Self::Logs => "otlpLogsUrl",
        }
    }

    fn running_key(self, what: &str) -> String {
        format!("otlp{}{what}", ["Traces", "Metrics", "Logs"][self as usize])
    }
}

/// The address the server runs with, when something else than the settings chose it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Override {
    pub url: String,
    pub words: &'static str,
    pub variable: Option<String>,
}

#[must_use]
pub fn overridden(config: &Value, signal: Signal) -> Option<Override> {
    let running = &config["observability"];
    let url = running[signal.key()].as_str()?;
    let words = match running[signal.running_key("Source")].as_str() {
        Some("environment") => "Set by environment",
        Some("bootstrap") => "Set by desktop",
        _ => return None,
    };
    Some(Override {
        url: url.to_owned(),
        words,
        variable: running[signal.running_key("Variable")]
            .as_str()
            .map(str::to_owned),
    })
}

/// What the running server does with the signal, when it is not what is saved.
#[must_use]
pub fn running_words(config: &Value, settings: &Value, signal: Signal) -> Option<String> {
    let running = config["observability"][signal.key()].as_str().unwrap_or("");
    let saved = settings["observability"][signal.key()]
        .as_str()
        .unwrap_or("");
    let variable = overridden(config, signal).and_then(|one| one.variable);
    if saved == running && variable.is_none() {
        return None;
    }
    Some(match (variable, running.is_empty()) {
        (Some(variable), false) => format!("Running: {running} from {variable}"),
        (Some(variable), true) => format!("Running: Disabled from {variable}"),
        (None, false) => format!("Running: {running}"),
        (None, true) => "Running: Disabled".to_owned(),
    })
}

/// Whether it is an address that can be asked: `http:` or `https:` with something after it.
#[must_use]
pub fn is_http(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://"].iter().any(|scheme| {
        lower
            .strip_prefix(scheme)
            .is_some_and(|rest| !rest.is_empty())
    })
}

/// What a check answered, or that it has not.
#[derive(Clone, Debug, PartialEq)]
pub enum Checked {
    Asking,
    Accepted(f64),
    Rejected(u64),
    Unreachable(bool),
}

impl Checked {
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        Some(match value["_tag"].as_str()? {
            "Accepted" => Self::Accepted(value["latencyMs"].as_f64().unwrap_or(0.0)),
            "Rejected" => Self::Rejected(value["status"].as_u64().unwrap_or(0)),
            "Unreachable" => Self::Unreachable(value["timedOut"] == true),
            _ => return None,
        })
    }
}

/// How good a status is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Warning,
    Success,
    Danger,
}

/// The words of an address's state; `checked` is the answer for this very address.
#[must_use]
pub fn status(url: &str, checked: Option<&Checked>) -> (String, Option<String>, Tone) {
    let plain = |words: &str, tone| (words.to_owned(), None, tone);
    if url.is_empty() {
        return plain("Off", Tone::Neutral);
    }
    match checked {
        None => plain("Not checked", Tone::Neutral),
        Some(Checked::Asking) => plain("Checking…", Tone::Warning),
        Some(Checked::Accepted(latency)) => (
            "Connected".to_owned(),
            Some(format!("{} ms", (latency + 0.5).floor())),
            Tone::Success,
        ),
        Some(Checked::Rejected(status)) => (
            "Rejected".to_owned(),
            Some(format!("HTTP {status}")),
            Tone::Danger,
        ),
        Some(Checked::Unreachable(true)) => plain("Timed out", Tone::Danger),
        Some(Checked::Unreachable(false)) => plain("Unreachable", Tone::Danger),
    }
}

#[must_use]
pub fn check_payload(signal: Signal, url: &str) -> Value {
    json!({"signal": signal.word(), "url": url})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_from_the_environment_is_said_to_be_so() {
        let config = json!({"observability": {
            "otlpLogsUrl": "http://127.0.0.1:4318", "otlpLogsSource": "environment",
            "otlpLogsVariable": "OTEL_LOGS",
        }});
        let one = overridden(&config, Signal::Logs).unwrap();
        assert_eq!(one.words, "Set by environment");
        assert_eq!(
            running_words(&config, &json!({}), Signal::Logs).as_deref(),
            Some("Running: http://127.0.0.1:4318 from OTEL_LOGS")
        );
        assert_eq!(running_words(&config, &json!({}), Signal::Traces), None);
        assert!(is_http("HTTPS://x") && !is_http("http://") && !is_http("ftp://x"));
    }
}
