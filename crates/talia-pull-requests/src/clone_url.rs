//! A clone URL said the other way (`packages/shared/src/cloneUrl.ts`): the
//! forges that serve SSH and HTTPS from different hosts or paths need more
//! than another scheme.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::remote::encode_component;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Protocol {
    Ssh,
    Https,
}

fn pattern(source: &str) -> Option<Regex> {
    Regex::new(source).ok()
}

static SCP: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^(?:[^@/\s]+@)?(\[[^\]@/\s]+\]|[^:/\s\[\]]+):(.+)$"));
// Userinfo may hold `@`; the last one before the first slash ends it.
static SSH: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^ssh://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:[0-9]+)?/(.+)$"));
static HTTPS: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^https?://(?:[^/\s]*@)?(\[[^\]@/\s]+\]|[^@:/\s]+)(:[0-9]+)?/(.+)$"));
static AZURE_SSH: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^v3/([^/?#]+)/([^/?#]+)/([^/?#]+)/*$"));
static AZURE_HTTPS: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^([^/?#]+)/(?:([^/?#]+)/)?_git/([^/?#]+)/*$"));
static LEGACY_HOST: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)^([^.]+)\.visualstudio\.com$"));
static LEGACY_PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)^(?:([^/?#]+)/)?_git/([^/?#]+)/*$"));

fn captures<'a>(pattern: &LazyLock<Option<Regex>>, text: &'a str) -> Option<Captures<'a>> {
    pattern.as_ref()?.captures(text)
}

struct Parsed<'a> {
    protocol: Protocol,
    host: &'a str,
    path: &'a str,
    custom_port: bool,
    scp: bool,
}

fn parsed(url: &str) -> Option<Parsed<'_>> {
    let url = talia_prims::js::trim(url);
    // `C:\…` is a folder of a Windows machine, not a host.
    let drive = url.as_bytes();
    if drive.first().is_some_and(u8::is_ascii_alphabetic)
        && drive.get(1) == Some(&b':')
        && matches!(drive.get(2), None | Some(b'/' | b'\\'))
    {
        return None;
    }
    let of = |protocol, found: Captures<'_>| {
        let part = |at| found.get(at).map(|part: regex::Match<'_>| part.range());
        Some((protocol, part(1)?, part(3)?, part(2).is_some()))
    };
    let found = captures(&SSH, url)
        .and_then(|found| of(Protocol::Ssh, found))
        .or_else(|| of(Protocol::Https, captures(&HTTPS, url)?));
    if let Some((protocol, host, path, custom_port)) = found {
        return Some(Parsed {
            protocol,
            host: &url[host],
            path: &url[path],
            custom_port,
            scp: false,
        });
    }
    let found = captures(&SCP, url)?;
    let (host, path) = (found.get(1)?.as_str(), found.get(2)?.as_str());
    // `scheme://…` is no `host:path`.
    (!path.starts_with("//")).then_some(Parsed {
        protocol: Protocol::Ssh,
        host,
        path,
        custom_port: false,
        scp: true,
    })
}

/// `cloneUrlProtocol`.
pub(crate) fn protocol(url: &str) -> Option<Protocol> {
    parsed(url).map(|parsed| parsed.protocol)
}

/// `cloneUrlForProtocol`: `None` when the URL cannot be said safely the other
/// way, such as one with a port of its own.
pub(crate) fn for_protocol(url: &str, wanted: Protocol) -> Option<String> {
    let parsed = parsed(url)?;
    if parsed.protocol == wanted {
        return Some(talia_prims::js::trim(url).to_owned());
    }
    let Parsed {
        protocol,
        host,
        path,
        custom_port,
        scp,
    } = parsed;
    if custom_port || (scp && path.starts_with('/')) {
        return None;
    }
    if protocol == Protocol::Https && url.contains(['?', '#']) {
        return None;
    }
    let lower = host.to_lowercase();
    if protocol == Protocol::Ssh && lower == "ssh.dev.azure.com" {
        let azure = captures(&AZURE_SSH, path)?;
        let (org, project, name) = (&azure[1], &azure[2], &azure[3]);
        return Some(format!("https://dev.azure.com/{org}/{project}/_git/{name}"));
    }
    if protocol == Protocol::Https && lower == "dev.azure.com" {
        let azure = captures(&AZURE_HTTPS, path)?;
        let (org, name) = (&azure[1], &azure[3]);
        let project = azure.get(2).map_or(name, |project| project.as_str());
        return Some(format!("git@ssh.dev.azure.com:v3/{org}/{project}/{name}"));
    }
    if protocol == Protocol::Ssh && lower == "vs-ssh.visualstudio.com" {
        let azure = captures(&AZURE_SSH, path)?;
        let (org, project, name) = (&azure[1], &azure[2], &azure[3]);
        return Some(format!(
            "https://{org}.visualstudio.com/{project}/_git/{name}"
        ));
    }
    if protocol == Protocol::Https
        && let Some(legacy) = captures(&LEGACY_HOST, host)
    {
        let collection = "DefaultCollection/";
        let below = path
            .get(..collection.len())
            .filter(|start| start.eq_ignore_ascii_case(collection))
            .map_or(path, |start| &path[start.len()..]);
        let azure = captures(&LEGACY_PATH, below)?;
        let (org, name) = (&legacy[1], &azure[2]);
        let project = azure.get(1).map_or(name, |project| project.as_str());
        return Some(format!(
            "{org}@vs-ssh.visualstudio.com:v3/{org}/{project}/{name}"
        ));
    }
    // Bitbucket Cloud serves SSH only from one host and HTTPS from another.
    let bitbucket = ["bitbucket.org", "ssh.bitbucket.org", "altssh.bitbucket.org"];
    let host = match bitbucket.contains(&lower.as_str()) {
        true if wanted == Protocol::Ssh => "ssh.bitbucket.org",
        true => "bitbucket.org",
        false => host,
    };
    // SCP paths are literal; URI paths use percent escapes.
    if wanted == Protocol::Ssh {
        let path = talia_prims::js::decode_uri_component(path).ok()?;
        return Some(format!("git@{host}:{path}"));
    }
    let path = match scp {
        true => {
            let parts: Vec<String> = path.split('/').map(encode_component).collect();
            parts.join("/")
        }
        // Git sends an `ssh://` path's space, `#`, `?` and lone `%` as typed.
        false => escaped(path),
    };
    Some(format!("https://{host}/{path}"))
}

fn escaped(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for (at, c) in path.char_indices() {
        let hex = |offset| {
            path.as_bytes()
                .get(at + offset)
                .is_some_and(u8::is_ascii_hexdigit)
        };
        match c {
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            ' ' => out.push_str("%20"),
            '%' if !(hex(1) && hex(2)) => out.push_str("%25"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{Protocol, for_protocol, protocol};

    #[test]
    fn a_clone_url_is_said_the_other_way_as_upstream_says_it() {
        let recorded: Vec<Value> =
            serde_json::from_str(include_str!("../tests/upstream/expected/clone_url.json"))
                .unwrap();
        for case in recorded {
            let url = case["url"].as_str().unwrap();
            let named = protocol(url).map(|protocol| match protocol {
                Protocol::Ssh => "ssh",
                Protocol::Https => "https",
            });
            assert_eq!(named, case["protocol"].as_str(), "{url:?}");
            let https = for_protocol(url, Protocol::Https);
            assert_eq!(https.as_deref(), case["https"].as_str(), "{url:?}");
            let ssh = for_protocol(url, Protocol::Ssh);
            assert_eq!(ssh.as_deref(), case["ssh"].as_str(), "{url:?}");
        }
    }
}
