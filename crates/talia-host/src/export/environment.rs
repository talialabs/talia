//! Where traces, metrics and logs go: `shared/otelEnvironment.ts` (the
//! standard `OTEL_*` variables) and the `T3CODE_OTLP_*` variables and saved
//! settings of `cli/config.ts`.
//!
//! An address and its headers can hold a secret. What is read here is only
//! handed to [`super::send`], and no warning quotes a value that could be one.

use std::collections::BTreeMap;

use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Traces,
    Metrics,
    Logs,
}

impl Signal {
    pub(crate) const ALL: [Self; 3] = [Self::Traces, Self::Metrics, Self::Logs];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Traces => "traces",
            Self::Metrics => "metrics",
            Self::Logs => "logs",
        }
    }

    fn upper(self) -> &'static str {
        match self {
            Self::Traces => "TRACES",
            Self::Metrics => "METRICS",
            Self::Logs => "LOGS",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protocol {
    Json,
    Protobuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Environment,
    Settings,
}

impl Source {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::Settings => "settings",
        }
    }
}

/// One signal that is exported. Not `Debug`: the address and headers can hold
/// secrets.
#[derive(Clone)]
pub(crate) struct Endpoint {
    pub url: String,
    pub protocol: Protocol,
    pub headers: Vec<(String, String)>,
    pub interval_ms: u64,
    pub source: Source,
    /// The variable that set the address.
    pub variable: Option<String>,
}

/// `None` for a signal that is not exported.
pub(crate) struct Resolved {
    pub endpoints: [Option<Endpoint>; 3],
    /// What `T3CODE_OTLP_PROTOCOL` says, for a signal that is not exported.
    pub protocol: Protocol,
    pub warnings: Vec<String>,
    /// `OTEL_RESOURCE_ATTRIBUTES`.
    pub attributes: BTreeMap<String, String>,
}

/// The addresses saved in the settings.
#[derive(Default)]
pub(crate) struct Saved<'a> {
    pub traces: &'a str,
    pub metrics: &'a str,
    pub logs: &'a str,
}

/// A value, and why it was not taken.
struct Setting<T> {
    value: Option<T>,
    warning: Option<String>,
}

impl<T> Setting<T> {
    const UNSET: Self = Self {
        value: None,
        warning: None,
    };

    fn claimed(&self) -> bool {
        self.value.is_some() || self.warning.is_some()
    }
}

struct Variables<'a>(&'a dyn Fn(&str) -> Option<String>);

impl Variables<'_> {
    /// The trimmed value, if there is one that is not blank.
    fn get(&self, name: &str) -> Option<String> {
        let value = (self.0)(name)?;
        let value = value.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }

    fn read<T>(
        &self,
        name: &str,
        parse: impl Fn(&str) -> Option<T>,
        why: impl Fn(&str) -> String,
    ) -> Setting<T> {
        let Some(raw) = self.get(name) else {
            return Setting::UNSET;
        };
        match parse(&raw) {
            Some(value) => Setting {
                value: Some(value),
                warning: None,
            },
            None => Setting {
                value: None,
                warning: Some(why(&raw)),
            },
        }
    }
}

const YES: [&str; 5] = ["true", "yes", "on", "1", "y"];
const NO: [&str; 5] = ["false", "no", "off", "0", "n"];
const NOT_EXPORTED: &str = "so the signals it configures are not exported";

/// The settings of the generic variables or of one signal's own.
struct Group {
    endpoint: Setting<Url>,
    protocol: Setting<Protocol>,
    headers: Setting<Vec<(String, String)>>,
}

fn group(env: &Variables, prefix: &str) -> Group {
    let endpoint = format!("{prefix}ENDPOINT");
    let protocol = format!("{prefix}PROTOCOL");
    let headers = format!("{prefix}HEADERS");
    Group {
        endpoint: env.read(&endpoint, http_url, |_| {
            format!("{endpoint} is not an http or https URL, {NOT_EXPORTED}")
        }),
        protocol: env.read(&protocol, protocol_named, |_| {
            format!("{protocol} is not http/protobuf or http/json, {NOT_EXPORTED}")
        }),
        headers: env.read(&headers, header_list, |_| {
            format!(
                "{headers} is not a list of key=value pairs with percent-encoded values, {NOT_EXPORTED}"
            )
        }),
    }
}

fn http_url(raw: &str) -> Option<Url> {
    Url::parse(raw)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn protocol_named(raw: &str) -> Option<Protocol> {
    match raw.to_lowercase().as_str() {
        "http/json" => Some(Protocol::Json),
        "http/protobuf" => Some(Protocol::Protobuf),
        _ => None,
    }
}

/// `decodeURIComponent`: nothing for a broken escape.
fn unescape(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let high = char::from(rest.next()?).to_digit(16)?;
            let low = char::from(rest.next()?).to_digit(16)?;
            bytes.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

/// `OtlpHeadersFromString`. A name that comes twice keeps its last value.
fn header_list(raw: &str) -> Option<Vec<(String, String)>> {
    let mut headers: Vec<(String, String)> = Vec::new();
    for pair in raw.split(',').filter(|pair| !pair.trim().is_empty()) {
        let (name, value) = pair.split_once('=')?;
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let value = unescape(value.trim())?;
        match headers.iter_mut().find(|header| header.0 == name) {
            Some(header) => header.1 = value,
            None => headers.push((name.to_owned(), value)),
        }
    }
    Some(headers)
}

fn flag(env: &Variables, name: &str, yes: &[&str], no: &[&str]) -> (Option<bool>, Option<String>) {
    let Some(raw) = env.get(name) else {
        return (None, None);
    };
    let value = raw.to_lowercase();
    if yes.contains(&value.as_str()) {
        (Some(true), None)
    } else if no.contains(&value.as_str()) {
        (Some(false), None)
    } else {
        (None, Some(raw))
    }
}

/// `OTEL_RESOURCE_ATTRIBUTES`, or nothing when a part of it is not
/// percent-encoded. A part without a name or a value counts for nothing.
fn attribute_list(raw: &str) -> Option<BTreeMap<String, String>> {
    let mut attributes = BTreeMap::new();
    for pair in raw.split(',') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        let (name, value) = (unescape(name.trim())?, unescape(value.trim())?);
        if !name.is_empty() && !value.is_empty() {
            attributes.insert(name, value);
        }
    }
    Some(attributes)
}

/// What `OTEL_*_EXPORTER` says: `true` for `none`, which turns the signal off.
fn turned_off(env: &Variables, name: &str) -> (bool, Option<String>) {
    let mut ignored: Vec<String> = Vec::new();
    let (mut otlp, mut none) = (false, false);
    for entry in env.get(name).unwrap_or_default().split(',') {
        match entry.trim().to_lowercase().as_str() {
            "" => {}
            "otlp" => otlp = true,
            "none" => none = true,
            other if !ignored.iter().any(|seen| seen == other) => ignored.push(other.to_owned()),
            _ => {}
        }
    }
    let warning = (!ignored.is_empty()).then(|| {
        let were = if ignored.len() == 1 {
            "it was"
        } else {
            "they were"
        };
        format!(
            "{name} names {}, which talia does not export to, so {were} ignored",
            ignored.join(", ")
        )
    });
    (none && !otlp, warning)
}

/// The path of the signal after the generic address, keeping its query.
fn with_path(signal: Signal, mut url: Url) -> Url {
    let slash = if url.path().ends_with('/') { "" } else { "/" };
    let path = format!("{}{slash}v1/{}", url.path(), signal.name());
    url.set_path(&path);
    url
}

/// What the `OTEL_*` variables say of one signal.
enum Standard {
    Unset,
    Off,
    Export(Endpoint),
}

fn standard(
    env: &Variables,
    signal: Signal,
    generic: &Group,
    interval_ms: u64,
    warnings: &mut Vec<String>,
) -> Standard {
    let (off, warning) = turned_off(env, &format!("OTEL_{}_EXPORTER", signal.upper()));
    add(warnings, warning.as_ref());
    if off {
        return Standard::Off;
    }
    let own = group(env, &format!("OTEL_EXPORTER_OTLP_{}_", signal.upper()));
    let own_endpoint = own.endpoint.claimed();
    let endpoint = if own_endpoint {
        &own.endpoint
    } else {
        &generic.endpoint
    };
    add(warnings, endpoint.warning.as_ref());
    let Some(url) = endpoint.value.clone() else {
        return if endpoint.warning.is_none() {
            Standard::Unset
        } else {
            Standard::Off
        };
    };
    let protocol = if own.protocol.claimed() {
        &own.protocol
    } else {
        &generic.protocol
    };
    let headers = if own.headers.claimed() {
        &own.headers
    } else {
        &generic.headers
    };
    add(warnings, protocol.warning.as_ref());
    add(warnings, headers.warning.as_ref());
    if protocol.warning.is_some() || headers.warning.is_some() {
        return Standard::Off;
    }
    let (url, variable) = if own_endpoint {
        (
            url,
            format!("OTEL_EXPORTER_OTLP_{}_ENDPOINT", signal.upper()),
        )
    } else {
        (
            with_path(signal, url),
            "OTEL_EXPORTER_OTLP_ENDPOINT".to_owned(),
        )
    };
    Standard::Export(Endpoint {
        url: url.to_string(),
        protocol: protocol.value.unwrap_or(Protocol::Protobuf),
        headers: headers.value.clone().unwrap_or_default(),
        interval_ms,
        source: Source::Environment,
        variable: Some(variable),
    })
}

/// Once each.
fn add(warnings: &mut Vec<String>, warning: Option<&String>) {
    if let Some(warning) = warning
        && !warnings.contains(warning)
    {
        warnings.push(warning.clone());
    }
}

/// What the three settings of talia's own say of every signal whose address one
/// of its variables names (`cli/config.ts:96-110`).
struct Own {
    protocol: Protocol,
    headers: Vec<(String, String)>,
    interval_ms: u64,
}

/// `Config.Int`, as `Number` reads the text: a sign and an exponent are fine,
/// spaces, a dot at the end and another base are not. A time that has passed
/// waits for nothing, so one below a millisecond is one.
fn milliseconds(raw: &str) -> Option<u64> {
    const SAFE: f64 = 9_007_199_254_740_991.0;
    let written = raw
        .bytes()
        .all(|byte| byte.is_ascii_digit() || b"+-.eE".contains(&byte));
    let dots = raw
        .match_indices('.')
        .all(|(at, _)| raw[at + 1..].starts_with(|next: char| next.is_ascii_digit()));
    let number: f64 = raw.parse().ok().filter(|_| written && dots)?;
    (number.fract() == 0.0 && number.abs() <= SAFE).then(|| (number as u64).max(1))
}

/// Reads the settings upstream does not start without reading; an empty one is
/// unset. The error names no value: the headers are secrets.
fn own(var: &dyn Fn(&str) -> Option<String>) -> Result<Own, &'static str> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    let protocol = match set("T3CODE_OTLP_PROTOCOL").as_deref() {
        None | Some("http/json") => Protocol::Json,
        Some("http/protobuf") => Protocol::Protobuf,
        Some(_) => return Err("T3CODE_OTLP_PROTOCOL is not http/json or http/protobuf"),
    };
    let headers = match set("T3CODE_OTLP_HEADERS") {
        None => Vec::new(),
        Some(raw) => header_list(&raw).ok_or(
            "T3CODE_OTLP_HEADERS is not a list of key=value pairs with percent-encoded values",
        )?,
    };
    let interval_ms = match set("T3CODE_OTLP_EXPORT_INTERVAL_MS") {
        None => 10_000,
        Some(raw) => milliseconds(&raw)
            .ok_or("T3CODE_OTLP_EXPORT_INTERVAL_MS is not a whole number of milliseconds")?,
    };
    Ok(Own {
        protocol,
        headers,
        interval_ms,
    })
}

/// Why the server does not start with these variables, if it does not.
///
/// # Errors
///
/// What is wrong with a `T3CODE_OTLP_*` setting, without its value.
pub fn check_export_environment(var: &dyn Fn(&str) -> Option<String>) -> Result<(), &'static str> {
    own(var).map(drop)
}

/// `resolveServerConfig`'s part about export.
pub(crate) fn resolve(var: &dyn Fn(&str) -> Option<String>, saved: &Saved<'_>) -> Resolved {
    let env = Variables(var);
    let mut warnings = Vec::new();

    let (t3, raw) = flag(&env, "T3CODE_OTEL_SDK_DISABLED", &YES, &NO);
    add(
        &mut warnings,
        raw.map(|raw| {
            format!("T3CODE_OTEL_SDK_DISABLED={raw} is not a yes or a no and was ignored")
        })
        .as_ref(),
    );
    let (spec, raw) = flag(&env, "OTEL_SDK_DISABLED", &["true"], &["false"]);
    add(
        &mut warnings,
        raw.map(|raw| {
            format!(
                "OTEL_SDK_DISABLED={raw} was read as false; the OpenTelemetry specification recognizes only the string true, so use OTEL_SDK_DISABLED=true or T3CODE_OTEL_SDK_DISABLED to say it any other way"
            )
        })
        .as_ref(),
    );

    let mut attributes = BTreeMap::new();
    if let Some(raw) = env.get("OTEL_RESOURCE_ATTRIBUTES") {
        match attribute_list(&raw) {
            Some(read) => attributes = read,
            // Left out: attributes can carry credentials.
            None => warnings.push(
                "OTEL_RESOURCE_ATTRIBUTES is not a list of percent-encoded key=value pairs and was ignored"
                    .to_owned(),
            ),
        }
    }

    if t3.or(spec).unwrap_or(false) {
        warnings.push(
            if t3 == Some(true) {
                "T3CODE_OTEL_SDK_DISABLED is set, so no telemetry is exported, whatever configured it"
            } else {
                "OTEL_SDK_DISABLED is set, so no telemetry is exported, whatever configured it; set T3CODE_OTEL_SDK_DISABLED=false to export anyway"
            }
            .to_owned(),
        );
        return Resolved {
            endpoints: [None, None, None],
            protocol: own(var).map_or(Protocol::Json, |own| own.protocol),
            warnings,
            attributes,
        };
    }

    // The server has refused to start with one that cannot be read.
    let (own, readable) = match own(var) {
        Ok(own) => (own, true),
        Err(why) => {
            warnings.push(why.to_owned());
            let unset = Own {
                protocol: Protocol::Json,
                headers: Vec::new(),
                interval_ms: 10_000,
            };
            (unset, false)
        }
    };
    let Own {
        protocol,
        headers,
        interval_ms,
    } = own;

    let generic = group(&env, "OTEL_EXPORTER_OTLP_");
    let endpoints = Signal::ALL.map(|signal| {
        // Read first, so that its warnings are said even when another wins.
        let standard = standard(&env, signal, &generic, interval_ms, &mut warnings);
        let variable = format!("T3CODE_OTLP_{}_URL", signal.upper());
        if let Some(url) = env.get(&variable) {
            return readable.then(|| Endpoint {
                url,
                protocol,
                headers: headers.clone(),
                interval_ms,
                source: Source::Environment,
                variable: Some(variable),
            });
        }
        match standard {
            Standard::Export(endpoint) => Some(endpoint),
            Standard::Off => None,
            Standard::Unset => {
                let url = match signal {
                    Signal::Traces => saved.traces,
                    Signal::Metrics => saved.metrics,
                    Signal::Logs => saved.logs,
                }
                .trim();
                // A saved address is not the operator's, so it gets no headers.
                (!url.is_empty()).then(|| Endpoint {
                    url: url.to_owned(),
                    protocol,
                    headers: Vec::new(),
                    interval_ms,
                    source: Source::Settings,
                    variable: None,
                })
            }
        }
    });

    Resolved {
        endpoints,
        protocol,
        warnings,
        attributes,
    }
}
