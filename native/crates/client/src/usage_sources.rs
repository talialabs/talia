//! "Usage providers": the hubs and endpoints whose quota a server shows beside its providers (the
//! web app's `UsageProviderSettings` and `AddUsageLimitSourceDialog`).

use serde_json::{Map, Value, json};
use url::Url;

use crate::providers::Reference;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A CLIProxyAPI hub.
    Hub,
    /// An endpoint that answers with quotas.
    Http,
}

impl Kind {
    /// The word of the wire.
    #[must_use]
    pub const fn wire(self) -> &'static str {
        match self {
            Self::Hub => "cliproxy",
            Self::Http => "http",
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hub => "CLI Proxy",
            Self::Http => "HTTP quota source",
        }
    }
}

/// One saved source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub kind: Kind,
    /// Its label, or else its address.
    pub label: String,
    pub url: String,
    pub enabled: bool,
}

/// The saved sources, in the order of the settings.
#[must_use]
pub fn list(settings: &Value) -> Vec<Source> {
    let saved = settings["usageLimitSources"].as_object();
    saved
        .into_iter()
        .flatten()
        .map(|(id, entry)| {
            let url = entry["url"].as_str().unwrap_or_default().to_owned();
            let label = entry["label"].as_str().unwrap_or_default().trim();
            Source {
                id: id.clone(),
                kind: if entry["kind"] == "http" {
                    Kind::Http
                } else {
                    Kind::Hub
                },
                label: if label.is_empty() {
                    url.clone()
                } else {
                    label.to_owned()
                },
                enabled: entry["enabled"] != false,
                url,
            }
        })
        .collect()
}

/// Whether the dialog's button may be pressed. `keyed` says that there is a key or a reference.
#[must_use]
pub fn can_add(kind: Kind, url: &str, keyed: bool) -> bool {
    let url = url.trim();
    match kind {
        Kind::Hub => !url.is_empty() && keyed,
        Kind::Http => Url::parse(url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.username().is_empty()
                && url.password().is_none_or(str::is_empty)
        }),
    }
}

/// The id an address is saved under (`sourceIdFromUrl`): the one it has, else one from its host
/// that no other source has, since settings merge by id.
#[must_use]
pub fn id_from_url(url: &str, settings: &Value, kind: Kind) -> String {
    let saved = &settings["usageLimitSources"];
    let same = saved
        .as_object()
        .into_iter()
        .flatten()
        .find(|(_, entry)| entry["kind"] == kind.wire() && entry["url"] == url);
    if let Some((id, _)) = same {
        return id.clone();
    }
    let host = match Url::parse(url) {
        Ok(parsed) => {
            let host = parsed.host_str().unwrap_or_default();
            parsed
                .port()
                .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"))
        }
        Err(_) => url.to_owned(),
    };
    let mut slug = String::new();
    let mut gap = false;
    for letter in host.to_lowercase().chars() {
        if letter.is_ascii_lowercase() || letter.is_ascii_digit() || matches!(letter, '.' | '-') {
            if gap {
                slug.push('-');
                gap = false;
            }
            slug.push(letter);
        } else {
            gap = true;
        }
    }
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "source" } else { slug };
    let base = format!("{}-{slug}", kind.wire());
    let mut id = base.clone();
    let mut suffix = 2;
    while !saved[id.as_str()].is_null() {
        id = format!("{base}-{suffix}");
        suffix += 1;
    }
    id
}

/// The payload of `server.updateSettings` that saves a source. `typed` is the key as it was
/// typed; a reference is read from a secret provider instead. Holds a secret: not for a log.
#[must_use]
pub fn add(
    settings: &Value,
    kind: Kind,
    url: &str,
    label: &str,
    typed: &str,
    from: Option<&Reference>,
) -> Value {
    let (url, label) = (url.trim(), label.trim());
    let mut entry = Map::new();
    entry.insert("kind".to_owned(), kind.wire().into());
    if !label.is_empty() {
        entry.insert("label".to_owned(), label.into());
    }
    entry.insert("url".to_owned(), url.into());
    let key = from.map_or_else(|| typed.trim().into(), Reference::value);
    entry.insert("managementKey".to_owned(), key);
    entry.insert("enabled".to_owned(), true.into());
    let id = id_from_url(url, settings, kind);
    json!({ "patch": { "usageLimitSources": { id: entry } } })
}

/// The payload that removes a source and what is kept of its key.
#[must_use]
pub fn remove(id: &str) -> Value {
    json!({ "patch": { "usageLimitSources": { id: null } } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_the_web_apps() {
        let theirs: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/usage-sources.json"
        ))
        .expect("expectations");
        let cases = theirs.as_array().expect("cases");
        assert!(cases.len() > 20);
        for case in cases {
            let kind = if case["kind"] == "http" {
                Kind::Http
            } else {
                Kind::Hub
            };
            let url = case["url"].as_str().expect("url");
            assert_eq!(
                id_from_url(url, &case["settings"], kind),
                case["id"].as_str().expect("id"),
                "{url} {}",
                kind.wire()
            );
        }
    }

    #[test]
    fn the_button_waits_for_what_the_kind_needs() {
        assert!(can_add(Kind::Hub, "hub:8318", true));
        assert!(!can_add(Kind::Hub, "  ", true));
        assert!(!can_add(Kind::Hub, "hub:8318", false));
        assert!(can_add(Kind::Http, " https://quota.example/a ", false));
        assert!(!can_add(Kind::Http, "quota.example", true));
        assert!(!can_add(Kind::Http, "ftp://quota.example", false));
        assert!(!can_add(Kind::Http, "https://me:pw@quota.example", false));
    }

    #[test]
    fn a_source_is_saved_and_listed() {
        let payload = add(
            &json!({}),
            Kind::Hub,
            " https://hub.example:8318 ",
            " ",
            " made-up ",
            None,
        );
        let entry = &payload["patch"]["usageLimitSources"]["cliproxy-hub.example-8318"];
        assert_eq!(
            entry,
            &json!({"kind": "cliproxy", "url": "https://hub.example:8318",
                "managementKey": "made-up", "enabled": true})
        );
        let listed = list(&payload["patch"]);
        assert_eq!(listed[0].label, "https://hub.example:8318");
        assert_eq!(listed[0].kind, Kind::Hub);
    }
}
