//! The accounts `fj` is signed in to (`readKeys`), and a request sent with one
//! (`requestFj`): `fj` has no command for the API, so its stored token is used.
//! The file is only read; a token goes to the server it is stored for, and
//! follows no redirect that leaves that server's API.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, LINK, LOCATION};
use serde_json::Value;
use url::Url;

use crate::forgejo::{ForgejoError, Reply, hostname, next_of};
use crate::github::{Method, Transport};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

/// What `keys.json` holds. A token is never written anywhere.
#[derive(Default)]
pub(crate) struct Keys {
    /// By the host as `fj` names it, with its port.
    hosts: Vec<(String, String)>,
    /// An SSH name, and the host it stands for.
    aliases: Vec<(String, String)>,
}

impl Keys {
    pub(crate) fn is_empty(&self) -> bool {
        self.hosts.is_empty()
    }

    pub(crate) fn token(&self, host: &str) -> Option<&str> {
        let found = self.hosts.iter().find(|(each, _)| each == host);
        found.map(|(_, token)| token.as_str())
    }

    /// The servers `fj` holds, without those below a path, which it cannot.
    pub(crate) fn servers(&self) -> impl Iterator<Item = &str> {
        let held = self.hosts.iter().map(|(each, _)| each.as_str());
        held.filter(|each| !each.contains('/'))
    }

    /// The server an HTTP(S) remote on `host` means: that name and port.
    pub(crate) fn named(&self, host: &str, plain: bool) -> Vec<&str> {
        let own = if plain { ":80" } else { ":443" };
        self.servers()
            .filter(|each| {
                each.strip_suffix(own)
                    .unwrap_or(each)
                    .eq_ignore_ascii_case(host)
            })
            .collect()
    }

    /// The servers an SSH remote on `host` may mean, which names no web port:
    /// every port of that name, and those it is an SSH name of. A `host` with
    /// a port means that one only.
    pub(crate) fn serving(&self, host: &str) -> Vec<&str> {
        let same = |a: &str| a.eq_ignore_ascii_case(host);
        self.servers()
            .filter(|each| {
                same(each)
                    || same(hostname(each))
                    || self.aliases.iter().any(|(alias, target)| {
                        target == each && (same(alias) || same(hostname(alias)))
                    })
            })
            .collect()
    }
}

fn invalid_storage() -> ForgejoError {
    ForgejoError::Unauthenticated(
        "fj authentication storage is invalid. Authenticate again with fj.".to_owned(),
    )
}

/// Where `fj` keeps its accounts (`forgejoKeysPaths`).
fn key_files(env: &HashMap<String, String>) -> Vec<PathBuf> {
    let Some(home) = env.get("HOME").map(Path::new) else {
        return Vec::new();
    };
    if cfg!(target_os = "macos") {
        let support = home.join("Library/Application Support");
        return ["forgejo-cli", "Cyborus"]
            .iter()
            .map(|by| support.join(format!("{by}.forgejo-cli/keys.json")))
            .collect();
    }
    let data = env.get("XDG_DATA_HOME").map(Path::new);
    let data = data.filter(|path| path.is_absolute()).map(Path::to_owned);
    let data = data.unwrap_or_else(|| home.join(".local/share"));
    vec![data.join("forgejo-cli/keys.json")]
}

fn parsed(raw: &str) -> Option<Keys> {
    let raw: Value = serde_json::from_str(raw).ok()?;
    let hosts = raw["hosts"].as_object()?;
    let hosts = hosts
        .iter()
        .map(|(host, key)| {
            matches!(key["type"].as_str()?, "Application" | "OAuth")
                .then_some(())
                .and_then(|()| Some((host.clone(), key["token"].as_str()?.to_owned())))
        })
        .collect::<Option<Vec<_>>>()?;
    let aliases = match &raw["aliases"] {
        Value::Null => Vec::new(),
        aliases => aliases
            .as_object()?
            .iter()
            .map(|(alias, target)| Some((alias.clone(), target.as_str()?.to_owned())))
            .collect::<Option<Vec<_>>>()?,
    };
    Some(Keys { hosts, aliases })
}

/// The accounts, or none without the file.
pub(crate) async fn read_keys(env: &HashMap<String, String>) -> Result<Keys, ForgejoError> {
    for path in key_files(env) {
        match tokio::fs::read_to_string(&path).await {
            Ok(raw) => return parsed(&raw).ok_or_else(invalid_storage),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(ForgejoError::Unauthenticated(
                    "Could not read fj authentication storage.".to_owned(),
                ));
            }
        }
    }
    Ok(Keys::default())
}

/// `url` when it stays in the API at `base`: same origin, below its path, and
/// naming no account of its own.
fn inside(base: &Url, url: Url) -> Option<Url> {
    let stays = url.origin() == base.origin()
        && url.path().starts_with(base.path())
        && url.username().is_empty()
        && url.password().is_none();
    stays.then_some(url)
}

/// Sends one API request with `token` (`requestFj`).
pub(crate) async fn request(
    http: &Transport,
    base_url: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Reply, ForgejoError> {
    let failed = || ForgejoError::Failed("Forgejo API request failed.".to_owned());
    let bad_path = || ForgejoError::Failed("Invalid Forgejo API path.".to_owned());
    let base = Url::parse(&format!("{base_url}/api/v1/")).map_err(|_| bad_path())?;
    let mut url = base
        .join(path)
        .ok()
        .and_then(|url| inside(&base, url))
        .ok_or_else(bad_path)?;
    let method = Method::from_bytes(method.as_bytes()).map_err(|_| failed())?;
    let mut headers = HeaderMap::new();
    let mut authorization =
        HeaderValue::from_str(&format!("token {token}")).map_err(|_| invalid_storage())?;
    authorization.set_sensitive(true);
    headers.insert(AUTHORIZATION, authorization);
    if body.is_some() {
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    let body = body.map(|body| body.to_string().into_bytes());
    let mut hops = 0;
    let answer = loop {
        let answer = http
            .send_following(
                0,
                method.clone(),
                url.as_str(),
                headers.clone(),
                body.clone(),
                MAX_BYTES,
                None,
            )
            .await
            .map_err(|_| failed())?;
        // Forgejo redirects a renamed repository before doing anything, so the
        // same request is sent again.
        let next = matches!(answer.status, 301 | 302 | 307 | 308)
            .then(|| answer.headers.get(LOCATION)?.to_str().ok())
            .flatten()
            .and_then(|location| url.join(location).ok())
            .and_then(|next| inside(&base, next));
        match next {
            Some(next) if hops < MAX_REDIRECTS => {
                url = next;
                hops += 1;
            }
            _ => break answer,
        }
    };
    let status = answer.status;
    let text = match String::from_utf8(answer.body) {
        Ok(text) if !answer.truncated => text,
        _ => {
            return Err(ForgejoError::Failed(
                "Forgejo returned an oversized or invalid response.".to_owned(),
            ));
        }
    };
    if !(200..300).contains(&status) {
        let detail = if text.trim().is_empty() {
            format!(
                "Forgejo API request failed (HTTP {status}). Check this server's fj credentials \
                 and permissions."
            )
        } else {
            format!("Forgejo API request failed (HTTP {status}): {text}")
        };
        return Err(match status {
            401 => ForgejoError::Unauthenticated(detail),
            403 => ForgejoError::Forbidden(detail),
            404 => ForgejoError::NotFound,
            429 => ForgejoError::RateLimited,
            _ => ForgejoError::Failed(detail),
        });
    }
    let header = |name: &str| answer.headers.get(name)?.to_str().ok();
    Ok(Reply {
        next: header(LINK.as_str()).map(next_of),
        total: header("x-total-count").and_then(|total| total.parse().ok()),
        body: text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_serves_its_own_host_and_the_names_given_to_it() {
        let keys = parsed(
            r#"{ "hosts": {
                    "code.example.test": { "type": "Application", "token": "not-a-real-one" },
                    "local.example.test:3000": { "type": "OAuth", "token": "not-a-real-two" },
                    "example.test/forge": { "type": "OAuth", "token": "not-a-real-three" }
                 },
                 "aliases": { "ssh.example.test": "code.example.test" } }"#,
        )
        .unwrap();
        assert_eq!(keys.serving("Code.example.test"), ["code.example.test"]);
        assert_eq!(keys.serving("ssh.example.test"), ["code.example.test"]);
        assert_eq!(
            keys.serving("local.example.test"),
            ["local.example.test:3000"]
        );
        // Another port is another server.
        assert!(keys.serving("local.example.test:4000").is_empty());
        assert!(keys.serving("other.example.test").is_empty());
        assert!(keys.serving("example.test").is_empty());
        assert!(parsed(r#"{ "hosts": { "a": { "type": "Other", "token": "t" } } }"#).is_none());
        assert!(parsed("{}").is_none());
    }

    #[test]
    fn a_redirect_stays_in_the_api() {
        let base = Url::parse("https://code.example.test/api/v1/").unwrap();
        let goes = |to: &str| inside(&base, base.join(to).unwrap()).is_some();
        assert!(goes("repos/a/b"));
        assert!(goes("https://code.example.test/api/v1/repos/a/c"));
        for elsewhere in [
            "https://other.example.test/api/v1/repos/a/b",
            "http://code.example.test/api/v1/user",
            "https://code.example.test:8443/api/v1/user",
            "https://code.example.test/login",
            "https://someone@code.example.test/api/v1/user",
            "../../user",
        ] {
            assert!(!goes(elsewhere), "{elsewhere}");
        }
    }
}
