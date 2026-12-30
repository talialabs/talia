//! Small pictures: what of a project's icon stays on this device (`projectFaviconCache`), and
//! where the web app gets the icon of another site (`faviconUrlForOrigin`).

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

mod hosts;
pub use hosts::public_host;

/// As the web app's `PROJECT_FAVICON_MAX_SOURCE_BYTES`.
pub const LARGEST_ICON: usize = 4 * 1024 * 1024;
/// As its data URL limit (32 KiB of base64), in bytes of the file.
pub const LARGEST_KEPT: usize = 24 * 1024;
/// Counted over what is written. The web app keeps the icons of one server in 1 MiB and 128 entries
/// (`PROJECT_FAVICON_CACHE_MAX_BYTES`); here those of all servers are in one file. Where they do not
/// fit, each start drops some that the next one needs.
const MOST_KEPT_BYTES: usize = 4 * 1024 * 1024;
const MOST_KEPT: usize = 1024;
/// What the server names in a URL for a project that has no icon file.
const MISSING: &str = "project-favicon-missing";
/// Each mint signs a new URL, so the shown one is renewed (`REFRESH_INTERVAL`).
pub const RENEW_AFTER_MS: i64 = 30 * 60 * 1000;
/// The version of the file an `assets.createUrl` answer names (`v<sha256>-<name>`, the last part
/// of its path); `None` for "there is no icon file".
#[must_use]
pub fn revision(url: &str) -> Option<&str> {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    let last = url[..end].rsplit('/').next().unwrap_or_default();
    (last != MISSING).then_some(last)
}

/// What a server says of a project's icon file.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Version {
    /// The name the server gave this version of the file.
    pub revision: String,
    /// Where it was found: by its place in the project's folder, or its whole path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// When it last changed, by its server's git, in milliseconds since the epoch. Upstream's
    /// servers and older ones do not say it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<i64>,
}

impl Version {
    /// Of the answer to `assets.createUrl`; `None` for "there is no icon file".
    #[must_use]
    pub fn read(answer: &Value) -> Option<Self> {
        Some(Self {
            revision: revision(answer["relativeUrl"].as_str()?)?.to_owned(),
            source: answer["sourcePath"].as_str().map(str::to_owned),
            changed_at: answer["sourceChangedAt"].as_i64(),
        })
    }

    /// The SHA-256 of what is in the file, the same on every server (`v<sha256>-<name>`).
    #[must_use]
    pub fn digest(&self) -> Option<&str> {
        let (digest, _) = self.revision.strip_prefix('v')?.split_once('-')?;
        let hashed = digest.len() == 64 && digest.bytes().all(|one| one.is_ascii_hexdigit());
        hashed.then_some(digest)
    }
}

/// `faviconUrlForOrigin`: the public service the web app asks for the icon of another site, and
/// only for a host that is on the public internet. `service` is its address.
#[must_use]
pub fn provider_url(service: &str, page: &str) -> Option<String> {
    let url = Url::parse(page).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str().filter(|host| !host.is_empty())?;
    if !public_host(host) {
        return None;
    }
    let of: String =
        url::form_urlencoded::byte_serialize(format!("http://{host}").as_bytes()).collect();
    Some(format!(
        "{service}?client=SOCIAL&type=FAVICON&fallback_opts=TYPE,SIZE,URL&nfrp=2&url={of}&size=32"
    ))
}

/// The host of a web address.
#[must_use]
pub fn site_host(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.host_str().map(str::to_owned))?
}

/// The web app's service.
pub const SERVICE: &str = "https://t2.gstatic.com/faviconV2";

/// An icon file that stays on this device, so that it is there before the server says anything.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub server: String,
    pub root: String,
    pub path: Option<String>,
    #[serde(flatten)]
    pub version: Version,
    /// Base64 of the file.
    data: String,
}

impl Entry {
    #[must_use]
    pub fn bytes(&self) -> Option<Vec<u8>> {
        STANDARD.decode(&self.data).ok()
    }

    fn is(&self, server: &str, root: &str, path: Option<&str>) -> bool {
        self.server == server && self.root == root && self.path.as_deref() == path
    }
}

impl crate::Store {
    /// Where the projects' icons are kept on this device.
    #[must_use]
    pub fn icons_file(&self) -> std::path::PathBuf {
        self.folder().join("project-icons.json")
    }
}

/// The icons kept, the one that came longest ago first. A copy of it is cheap, for the thread that
/// writes it.
#[derive(Clone, Debug, Default)]
pub struct Kept {
    entries: Vec<Arc<Entry>>,
}

impl Kept {
    /// What `file` holds; a file that cannot be read holds nothing.
    #[must_use]
    pub fn load(file: &Path) -> Self {
        let read = std::fs::metadata(file)
            .ok()
            .filter(|meta| meta.len() <= 2 * MOST_KEPT_BYTES as u64)
            .and_then(|_| std::fs::read(file).ok());
        let entries: Vec<Entry> = read
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let entries = entries.into_iter().map(Arc::new).collect();
        let mut kept = Self { entries };
        kept.trim();
        kept
    }

    /// Writes all of it. What cannot be written is only got again.
    pub fn save(&self, file: &Path) {
        let entries: Vec<&Entry> = self.entries.iter().map(|one| &**one).collect();
        let Ok(bytes) = serde_json::to_vec(&entries) else {
            return;
        };
        // Two running apps have this file: each writes beside it under a name of its own.
        let new = file.with_extension(format!("new-{}", std::process::id()));
        let written = std::fs::write(&new, bytes).and_then(|()| std::fs::rename(&new, file));
        if written.is_err() {
            let _ = std::fs::remove_file(new);
        }
    }

    #[must_use]
    pub fn get(&self, server: &str, root: &str, path: Option<&str>) -> Option<&Arc<Entry>> {
        self.entries.iter().find(|one| one.is(server, root, path))
    }

    /// Keeps `file` as this version of the icon; one too large to keep drops the older version.
    pub fn put(
        &mut self,
        server: &str,
        root: &str,
        path: Option<&str>,
        version: &Version,
        file: &[u8],
    ) {
        self.remove(server, root, path);
        if file.len() > LARGEST_KEPT {
            return;
        }
        self.entries.push(Arc::new(Entry {
            server: server.to_owned(),
            root: root.to_owned(),
            path: path.map(str::to_owned),
            version: version.clone(),
            data: STANDARD.encode(file),
        }));
        self.trim();
    }

    /// Notes what the server says now of the file that is kept. True when that is something else.
    pub fn tell(&mut self, server: &str, root: &str, path: Option<&str>, now: &Version) -> bool {
        let mut entries = self.entries.iter_mut();
        let Some(entry) = entries.find(|one| one.is(server, root, path)) else {
            return false;
        };
        let changed = entry.version.revision == now.revision && entry.version != *now;
        if changed {
            Arc::make_mut(entry).version = now.clone();
        }
        changed
    }

    /// Whether there was one.
    pub fn remove(&mut self, server: &str, root: &str, path: Option<&str>) -> bool {
        let before = self.entries.len();
        self.entries.retain(|one| !one.is(server, root, path));
        before != self.entries.len()
    }

    /// Drops all of a server that is not on this device any more. Whether there was one.
    pub fn forget(&mut self, server: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|one| one.server != server);
        before != self.entries.len()
    }

    fn trim(&mut self) {
        let mut size: usize = self.entries.iter().map(|one| one.data.len()).sum();
        let mut drop = 0;
        while self.entries.len() - drop > MOST_KEPT || size > MOST_KEPT_BYTES {
            size -= self.entries[drop].data.len();
            drop += 1;
        }
        self.entries.drain(..drop);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const EXPECTED: &str = include_str!("../tests/upstream/expected/favicons.json");

    fn cases(of: &str) -> Vec<Value> {
        let all: Value = serde_json::from_str(EXPECTED).expect("cases");
        all[of].as_array().expect("cases").clone()
    }

    #[test]
    fn a_host_is_asked_about_where_the_web_app_asks_about_it() {
        for case in cases("hosts") {
            let host = case["host"].as_str().expect("a host");
            assert_eq!(json!(public_host(host)), case["public"], "{host}");
        }
        for case in cases("pages") {
            let page = case["page"].as_str().expect("a page");
            assert_eq!(json!(provider_url(SERVICE, page)), case["asked"], "{page}");
        }
    }

    #[test]
    fn a_version_names_the_digest_of_the_file() {
        let of = |revision: String| Version {
            revision,
            ..Version::default()
        };
        let hash = "0a".repeat(32);
        let named = of(format!("v{hash}-my-mark.svg"));
        assert_eq!(named.digest(), Some(hash.as_str()));
        for other in ["", "v1-mark.svg", &hash] {
            assert_eq!(of(other.to_owned()).digest(), None, "{other}");
        }
    }

    #[test]
    fn an_answer_names_the_file_and_its_version_as_the_web_app_reads_it() {
        for case in cases("urls") {
            let url = case["url"].as_str().expect("a url");
            let read = revision(url);
            assert_eq!(json!(read.is_none()), case["missing"], "{url}");
            if let Some(read) = read {
                assert_eq!(json!(read), case["revision"], "{url}");
            }
        }
    }

    #[test]
    fn what_is_kept_is_bounded_and_read_back() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("icons.json");
        let mut kept = Kept::default();
        let version = |revision: &str| Version {
            revision: revision.to_owned(),
            ..Version::default()
        };
        kept.put("s", "/a", None, &version("v1-f.png"), &[7; 100]);
        let logo = version("v2-logo.png");
        kept.put("s", "/b", Some("logo.png"), &logo, &[1]);
        let large = vec![0; LARGEST_KEPT + 1];
        kept.put("s", "/a", None, &version("v3-f.png"), &large);
        let timed = Version {
            changed_at: Some(7),
            ..logo
        };
        assert!(kept.tell("s", "/b", Some("logo.png"), &timed));
        assert!(!kept.tell("s", "/b", Some("logo.png"), &timed), "known");
        assert!(!kept.tell("s", "/b", Some("logo.png"), &version("v9")));
        assert!(kept.get("s", "/a", None).is_none(), "the old version goes");
        kept.save(&file);
        let back = Kept::load(&file);
        let one = back.get("s", "/b", Some("logo.png")).expect("kept");
        assert_eq!((&one.version, one.bytes()), (&timed, Some(vec![1])));
        assert!(back.get("s", "/b", None).is_none());
        // Those of 300 projects, on however many machines, stay.
        for n in 0..300 {
            kept.put("t", &format!("/{n}"), None, &version("v"), &[0; 8000]);
        }
        assert!((0..300).all(|n| kept.get("t", &format!("/{n}"), None).is_some()));
        let mut without = kept.clone();
        assert!(without.forget("t") && !without.forget("t"));
        assert!(without.get("t", "/1", None).is_none());
        assert!(without.get("s", "/b", Some("logo.png")).is_some());
        for n in 0..500 {
            kept.put("s", &format!("/{n}"), None, &version("v"), &[0; 8000]);
        }
        assert!(kept.entries.len() < MOST_KEPT);
        assert!(kept.entries.iter().map(|one| one.data.len()).sum::<usize>() <= MOST_KEPT_BYTES);
        // As an app before this one wrote it.
        let old = br#"[{"server":"s","root":"/a","path":null,"revision":"v1","data":"AQ=="}]"#;
        std::fs::write(&file, old).expect("written");
        let back = Kept::load(&file);
        let one = back.get("s", "/a", None).expect("read");
        assert_eq!((&one.version, one.bytes()), (&version("v1"), Some(vec![1])));
        std::fs::write(&file, b"not json").expect("written");
        assert!(Kept::load(&file).entries.is_empty());
    }
}
