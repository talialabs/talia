//! Small pictures and signs: a project's own favicon (`ProjectFavicon`, `projectFaviconCache`),
//! the icon a project was given instead (`projectIcon`), and where the web app gets the icon of
//! another site (`faviconUrlForOrigin`).

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

mod hosts;
pub use hosts::public_host;

use crate::Call;

/// As the web app's `PROJECT_FAVICON_MAX_SOURCE_BYTES`.
pub const LARGEST_ICON: usize = 4 * 1024 * 1024;
/// As its data URL limit (32 KiB of base64), in bytes of the file.
pub const LARGEST_KEPT: usize = 24 * 1024;
/// As `PROJECT_FAVICON_CACHE_MAX_BYTES`, counted over what is written.
const MOST_KEPT_BYTES: usize = 1024 * 1024;
const MOST_KEPT: usize = 128;
/// What the server names in a URL for a project that has no icon file.
const MISSING: &str = "project-favicon-missing";
/// Each mint signs a new URL, so the shown one is renewed (`REFRESH_INTERVAL`).
pub const RENEW_AFTER_MS: i64 = 30 * 60 * 1000;
/// The web app's `ProjectIconColor`, in its order, which is the order of the letters' colours.
const COLOURS: [&str; 18] = [
    "gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky",
    "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose",
];

/// `assets.createUrl` for a project's icon. Asking again makes the server look for the file again.
#[must_use]
pub fn ask(root: &str, path: Option<&str>) -> Call {
    let mut resource = json!({ "_tag": "project-favicon", "cwd": root });
    if let Some(path) = path {
        resource["path"] = json!(path);
    }
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

fn last_segment(url: &str) -> &str {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    url[..end].rsplit('/').next().unwrap_or_default()
}

/// What `assets.createUrl` answered: the path to get, or `None` for "there is no icon file".
/// An answer that cannot be read is an error, never "no icon".
///
/// # Errors
/// When there is no path of this server in the answer.
pub fn answer(value: &Value) -> Result<Option<(String, String)>, ()> {
    let url = value["relativeUrl"].as_str().ok_or(())?;
    if !url.starts_with('/') || url.starts_with("//") {
        return Err(());
    }
    // The last segment names the file and its version (`v<sha256>-<name>`).
    let revision = last_segment(url);
    Ok((revision != MISSING).then(|| (url.to_owned(), revision.to_owned())))
}

/// The most files the picker shows (the web app lists 200, which are not all drawn here).
pub const PICKED: usize = 50;

/// The image files of a project that match, or those used most for no words.
#[must_use]
pub fn search(root: &str, query: &str) -> Call {
    let mut call = crate::browse::search(root, query, true);
    call.payload["imageOnly"] = json!(true);
    call.payload["limit"] = json!(PICKED);
    call
}

/// Asks where an image file of the project can be got, to draw it in the picker.
#[must_use]
pub fn thumbnail(root: &str, path: &str) -> Call {
    let resource = json!({ "_tag": "draft-workspace-file", "cwd": root, "path": path });
    Call::read("assets.createUrl", json!({ "resource": resource }))
}

/// Makes `path` the project's icon, or gives it back to the server with `None`.
#[must_use]
pub fn choose(command: &str, project: &str, path: Option<&str>) -> Call {
    let payload = json!({
        "type": "project.update", "commandId": command, "projectId": project,
        "faviconPath": path, "projectIcon": null,
    });
    Call::change("projects.mutate", payload)
}

/// What a person gave a project instead of a file (`projectIcon`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Given {
    /// Letters on a tile; the colour is the index of the letters' colours.
    Letters {
        text: String,
        colour: usize,
    },
    Emoji(String),
    /// One of the web app's line icons, which are not drawn here: the letters take its colour.
    Sign {
        colour: usize,
    },
}

/// `None` for none, and for a kind that is not known here.
#[must_use]
pub fn given(icon: &Value) -> Option<Given> {
    let colour = || {
        let name = icon["color"].as_str()?;
        COLOURS.iter().position(|one| *one == name)
    };
    match icon["kind"].as_str()? {
        "monogram" => Some(Given::Letters {
            text: icon["text"].as_str()?.to_owned(),
            colour: colour()?,
        }),
        "emoji" => Some(Given::Emoji(icon["emoji"].as_str()?.to_owned())),
        "lucide" => Some(Given::Sign { colour: colour()? }),
        _ => None,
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
    /// The name the server gave this version of the file.
    pub revision: String,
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

/// The icons kept, the one used longest ago first.
#[derive(Debug, Default)]
pub struct Kept {
    entries: Vec<Entry>,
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
        let mut kept = Self { entries };
        kept.trim();
        kept
    }

    /// Writes all of it. What cannot be written is only got again.
    pub fn save(&self, file: &Path) {
        let Ok(bytes) = serde_json::to_vec(&self.entries) else {
            return;
        };
        let new = file.with_extension("new");
        if std::fs::write(&new, bytes).is_ok() {
            let _ = std::fs::rename(new, file);
        }
    }

    #[must_use]
    pub fn get(&self, server: &str, root: &str, path: Option<&str>) -> Option<&Entry> {
        self.entries.iter().find(|one| one.is(server, root, path))
    }

    /// Keeps `file` as this version of the icon; one too large to keep drops the older version.
    pub fn put(
        &mut self,
        server: &str,
        root: &str,
        path: Option<&str>,
        revision: &str,
        file: &[u8],
    ) {
        self.remove(server, root, path);
        if file.len() > LARGEST_KEPT {
            return;
        }
        self.entries.push(Entry {
            server: server.to_owned(),
            root: root.to_owned(),
            path: path.map(str::to_owned),
            revision: revision.to_owned(),
            data: STANDARD.encode(file),
        });
        self.trim();
    }

    /// Whether there was one.
    pub fn remove(&mut self, server: &str, root: &str, path: Option<&str>) -> bool {
        let before = self.entries.len();
        self.entries.retain(|one| !one.is(server, root, path));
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
    fn an_answer_names_the_file_and_its_version_as_the_web_app_reads_it() {
        for case in cases("urls") {
            let url = case["url"].as_str().expect("a url");
            let read = answer(&json!({ "relativeUrl": url })).expect("an answer");
            assert_eq!(json!(read.is_none()), case["missing"], "{url}");
            assert_eq!(json!(last_segment(url)), case["revision"], "{url}");
        }
        for bad in [
            json!({}),
            json!({"relativeUrl": "//other/x"}),
            json!({"relativeUrl": "http://x/y"}),
        ] {
            assert_eq!(answer(&bad), Err(()), "{bad}");
        }
    }

    #[test]
    fn a_given_icon_is_read_and_an_unknown_one_is_none() {
        assert_eq!(
            given(&json!({"kind": "monogram", "text": "Q", "color": "sky"})),
            Some(Given::Letters {
                text: "Q".into(),
                colour: 10
            })
        );
        assert_eq!(
            given(&json!({"kind": "emoji", "emoji": "🐙"})),
            Some(Given::Emoji("🐙".into()))
        );
        assert_eq!(
            given(&json!({"kind": "lucide", "name": "anchor", "color": "red"})),
            Some(Given::Sign { colour: 1 })
        );
        assert_eq!(given(&json!({"kind": "image", "url": "https://x"})), None);
    }

    #[test]
    fn what_is_kept_is_bounded_and_read_back() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("icons.json");
        let mut kept = Kept::default();
        kept.put("s", "/a", None, "v1-f.png", &[7; 100]);
        kept.put("s", "/b", Some("logo.png"), "v2-logo.png", &[1]);
        kept.put("s", "/a", None, "v3-f.png", &vec![0; LARGEST_KEPT + 1]);
        assert!(kept.get("s", "/a", None).is_none(), "the old version goes");
        kept.save(&file);
        let back = Kept::load(&file);
        let one = back.get("s", "/b", Some("logo.png")).expect("kept");
        assert_eq!(
            (one.revision.as_str(), one.bytes()),
            ("v2-logo.png", Some(vec![1]))
        );
        assert!(back.get("s", "/b", None).is_none());
        for n in 0..200 {
            kept.put("s", &format!("/{n}"), None, "v", &[0; 8000]);
        }
        assert!(kept.entries.len() < MOST_KEPT);
        assert!(kept.entries.iter().map(|one| one.data.len()).sum::<usize>() <= MOST_KEPT_BYTES);
        std::fs::write(&file, b"not json").expect("written");
        assert!(Kept::load(&file).entries.is_empty());
    }
}
