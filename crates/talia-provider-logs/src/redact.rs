//! Taking secrets out of a record, twice: by the names upstream knows
//! (`redactCodexProtocolValue`, `CodexAdapter.ts`), here for every agent, and
//! then by how a secret looks, as talia's own log does ([`Redactor`]). A record
//! is sent along with a bug report, so both lean to taking too much.

use regex::Regex;
use serde_json::{Map, Value};
use talia_prims::js;

use crate::record::bound;

const REMOVED: &str = "[REDACTED]";
const HIDDEN: &str = "<redacted>";
/// Where any value may be a secret, whatever its name: upstream's `env` and
/// `http_headers`, and what the other agents' protocols call the same.
const VARIABLES: &[&str] = &["env", "environment", "headers", "http_headers"];
/// The ends of the names [`Redactor::scrub`] takes beside those of
/// [`sensitive`].
const ALSO_SENSITIVE: &[&str] = &["passwd", "cookie", "credential", "credentials"];

/// Whether the letters and digits of `key` end with one of `ends`.
fn named(key: &str, ends: &[&str]) -> bool {
    let name: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|found| found.to_ascii_lowercase())
        .collect();
    ends.iter().any(|end| name.ends_with(end))
}

/// `isSensitiveCodexProtocolKey`.
fn sensitive(key: &str) -> bool {
    named(
        key,
        &["authorization", "apikey", "token", "password", "secret"],
    )
}

/// A map of variables or headers keeps its names. A list of them, each with a
/// `name` and a `value`, keeps the names too.
fn variables(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let names = map.keys();
            let names = names.map(|name| (name.clone(), REMOVED.into()));
            Value::Object(names.collect())
        }
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Object(map) => {
                    let fields = map.iter().map(|(key, nested)| {
                        let kept = match key.as_str() {
                            "value" => REMOVED.into(),
                            _ => redact(nested),
                        };
                        (key.clone(), kept)
                    });
                    Value::Object(fields.collect())
                }
                // `NAME=value`.
                Value::String(_) => REMOVED.into(),
                _ => redact(item),
            })
            .collect(),
        _ => redact(value),
    }
}

/// `/^Bearer\s+/i`.
fn bearer(text: &str) -> bool {
    let Some((word, rest)) = text.split_at_checked(6) else {
        return false;
    };
    // A text that trimming shortens starts with a space.
    word.eq_ignore_ascii_case("bearer")
        && rest
            .chars()
            .next()
            .is_some_and(|next| js::trim(next.encode_utf8(&mut [0; 4])).is_empty())
}

/// A string that holds JSON is taken apart, so that its names are seen too.
fn string(text: &str) -> Value {
    if bearer(text) {
        return REMOVED.into();
    }
    let trimmed = js::trim(text);
    let wrapped = |open, close| trimmed.starts_with(open) && trimmed.ends_with(close);
    if (wrapped('{', '}') || wrapped('[', ']'))
        && let Ok(parsed) = talia_json::from_str::<Value>(trimmed)
    {
        return talia_json::stringify(&redact(&bound(&parsed))).into();
    }
    text.into()
}

/// `redactCodexProtocolValue`: the value without what its names say is secret:
/// keys, tokens, passwords, bearers, and every value of an environment or of
/// HTTP headers, whatever its name.
#[must_use]
pub fn redact(value: &Value) -> Value {
    match value {
        Value::String(text) => string(text),
        Value::Array(items) => items.iter().map(redact).collect(),
        Value::Object(map) => {
            let cleaned = map.iter().map(|(key, nested)| {
                let kept = match nested {
                    _ if sensitive(key) => REMOVED.into(),
                    _ if VARIABLES.contains(&key.as_str()) => variables(nested),
                    _ => redact(nested),
                };
                (key.clone(), kept)
            });
            Value::Object(cleaned.collect::<Map<_, _>>())
        }
        _ => value.clone(),
    }
}

/// What is cut out: the pattern, and what takes the place of a match.
const SECRETS: &[(&str, &str)] = &[
    // The way in, should a line ever quote what was printed.
    (
        r"(?i)\b(pairing ?url|connection string|token): *\S+",
        "${1}: <redacted>",
    ),
    // In the query or fragment of an address.
    (
        r#"([?#&](?i:token|wsTicket|dpop|access_token|refresh_token|key|apikey|api_key|secret|sig|signature|code|password)=)[^&#\s"'\\<]+"#,
        "${1}<redacted>",
    ),
    // `https://user:password@host`.
    (
        r#"([A-Za-z][A-Za-z0-9+.-]*://)[^/\s"'\\<>]+@"#,
        "${1}<redacted>@",
    ),
    // `SOME_API_KEY=…`, `password="…"`.
    (
        r#"(?i)([\w-]*(?:token|secret|password|passwd|api_?key|api-key|cookie|credential)=\\?["']?)[^\s"'\\&,;<]+"#,
        "${1}<redacted>",
    ),
    // `"apiKey":"…"`, also inside a string that holds JSON.
    (
        r#"(?i)((?:token|secret|password|passwd|api_?key|api-key|cookie|credential|authorization)\\*"\s*:\s*\\*")[^"\\<]+"#,
        "${1}<redacted>",
    ),
    // Headers.
    (
        r#"(?i)\b((?:authorization|set-cookie|cookie|x-api-key)\s*:\s*)[^\r\n"'<]+"#,
        "${1}<redacted>",
    ),
    (r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{8,}", "${1}<redacted>"),
    // Keys that show what they are.
    (
        r"\b(?:sk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{16,}|xox[abposr]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{30,})",
        HIDDEN,
    ),
    // A JSON web token.
    (
        r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}",
        HIDDEN,
    ),
];

/// Cuts what looks like a secret out of a line of text, whatever it is in.
pub struct Redactor(Vec<(Regex, &'static str)>);

impl Redactor {
    /// # Errors
    ///
    /// A pattern that does not compile.
    pub fn new() -> Result<Self, regex::Error> {
        let compiled = SECRETS
            .iter()
            .map(|(pattern, with)| Ok((Regex::new(pattern)?, *with)));
        Ok(Self(compiled.collect::<Result<_, regex::Error>>()?))
    }

    #[must_use]
    pub fn clean(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (pattern, with) in &self.0 {
            if let std::borrow::Cow::Owned(cleaned) = pattern.replace_all(&text, *with) {
                text = cleaned;
            }
        }
        text
    }

    /// Cleans every string and key of `value`. String by string, so that no
    /// match takes the quotes of the JSON around it.
    #[must_use]
    pub fn scrub(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => self.clean(text).into(),
            Value::Array(items) => items.iter().map(|item| self.scrub(item)).collect(),
            Value::Object(map) => {
                let cleaned = map.iter().map(|(key, nested)| {
                    let kept = match nested {
                        Value::String(_) if named(key, ALSO_SENSITIVE) => HIDDEN.into(),
                        _ => self.scrub(nested),
                    };
                    (self.clean(key), kept)
                });
                Value::Object(cleaned.collect())
            }
            _ => value.clone(),
        }
    }
}
