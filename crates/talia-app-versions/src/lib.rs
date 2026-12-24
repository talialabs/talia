//! talia's own, upstream has nothing like it: versions of the desktop app that somebody put into
//! `<base>/app-versions` reach the apps connected to this server. The server only hands out bytes.
//! Whether a version is one of talia's, and newer, is asked by the app, which takes nothing that is
//! not signed as talia's own (`updater` of the native client).
//!
//! ```text
//! GET /api/talia/app-versions                                     what lies there
//! GET /api/talia/app-versions/file?version=..&name=..&from=..     a piece of a file
//! ```
//!
//! Both need `orchestration:read`, as reading a thread does. A file comes in pieces of [`PIECE`] at
//! most, so that a slow link loses little when it breaks and no request lasts long.

use std::collections::HashMap;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::Request;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::routing::get;
use serde::Serialize;
use talia_app::{Feature, Registry, ServerOptions};
use talia_auth::SessionCheck;
use talia_contracts::AuthEnvironmentScope as Scope;

pub const LIST: &str = "/api/talia/app-versions";
pub const FILE: &str = "/api/talia/app-versions/file";
/// Below the server's base folder.
pub const FOLDER: &str = "app-versions";
/// The most a request gets of a file.
pub const PIECE: u64 = 4 << 20;
/// Versions that are listed, and files of each.
const MOST: usize = 200;
const MOST_FILES: usize = 16;

/// A version as its folder has it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Version {
    pub version: String,
    pub files: Vec<File>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct File {
    pub name: String,
    pub size: u64,
}

/// A name that stays in its folder. What is being put there begins with a dot.
fn is_name(name: &str) -> bool {
    let plain = |one: u8| one.is_ascii_alphanumeric() || b"._+-".contains(&one);
    (1..=100).contains(&name.len()) && !name.starts_with('.') && name.bytes().all(plain)
}

/// Blocks. Folders and plain files only: nothing that a link leads to.
#[must_use]
pub fn list(folder: &Path) -> Vec<Version> {
    let entries = |of: &Path| {
        let entries = std::fs::read_dir(of).into_iter().flatten().flatten();
        entries.filter_map(|entry| {
            let name = entry.file_name().into_string().ok();
            let name = name.filter(|name| is_name(name))?;
            Some((name, entry.path(), entry.metadata().ok()?))
        })
    };
    let versions = entries(folder).filter(|(_, _, about)| about.is_dir());
    let mut versions: Vec<Version> = versions
        .take(MOST)
        .map(|(version, path, _)| {
            let files = entries(&path).filter(|(_, _, about)| about.is_file());
            let files = files.map(|(name, _, about)| File {
                name,
                size: about.len(),
            });
            let mut files: Vec<File> = files.take(MOST_FILES).collect();
            files.sort_by(|a, b| a.name.cmp(&b.name));
            Version { version, files }
        })
        .collect();
    versions.sort_by(|a, b| a.version.cmp(&b.version));
    versions
}

/// What a request for a piece names.
#[derive(Debug, PartialEq, Eq)]
struct Wanted {
    version: String,
    name: String,
    from: u64,
}

fn wanted(query: &str) -> Option<Wanted> {
    let query: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let name = |key: &str| {
        let value = query.get(key).filter(|value| is_name(value))?;
        Some(value.clone().into_owned())
    };
    Some(Wanted {
        version: name("version")?,
        name: name("name")?,
        from: query.get("from").map_or(Some(0), |from| from.parse().ok())?,
    })
}

/// Blocks. The bytes at `from`, none at the end of the file. None: there is no such file.
fn piece(folder: &Path, wanted: &Wanted) -> Option<Vec<u8>> {
    let of_it = folder.join(&wanted.version);
    let path = of_it.join(&wanted.name);
    let is_there = std::fs::symlink_metadata(&of_it).ok()?.is_dir()
        && std::fs::symlink_metadata(&path).ok()?.is_file();
    if !is_there {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(wanted.from)).ok()?;
    let mut bytes = Vec::new();
    file.take(PIECE).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Answers a request for the list, or for a piece of a file.
pub async fn answer(folder: PathBuf, auth: &dyn SessionCheck, request: Request) -> Response {
    let (parts, _) = request.into_parts();
    let allowed = auth.authenticate_for(&parts, Scope::OrchestrationRead);
    if let Err(refusal) = allowed.await {
        return refusal;
    }
    if parts.uri.path() != FILE {
        let Ok(versions) = tokio::task::spawn_blocking(move || list(&folder)).await else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        return Json(serde_json::json!({ "versions": versions })).into_response();
    }
    let Some(wanted) = wanted(parts.uri.query().unwrap_or_default()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match tokio::task::spawn_blocking(move || piece(&folder, &wanted)).await {
        Ok(Some(bytes)) => {
            let kind = (header::CONTENT_TYPE, "application/octet-stream");
            ([kind, (header::CACHE_CONTROL, "no-store")], bytes).into_response()
        }
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub struct AppVersionsFeature;

impl Feature for AppVersionsFeature {
    fn name(&self) -> &'static str {
        "app-versions"
    }

    fn register(&self, app: &mut Registry) {
        for path in [LIST, FILE] {
            let options = app.needs::<ServerOptions>();
            let auth = app.needs::<dyn SessionCheck>();
            app.http(
                Method::GET,
                path,
                get(move |request: Request| {
                    let folder = options.get().base_dir.join(FOLDER);
                    let auth = std::sync::Arc::clone(auth.get());
                    async move { answer(folder, auth.as_ref(), request).await }
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_in_its_folder() {
        for good in ["0.1.0-rehearsal.11.4", "SHA256SUMS", "talia-mac-app-arm64.zip"] {
            assert!(is_name(good), "{good}");
        }
        for bad in ["", ".", "..", ".putting", "a/b", "../a", "a\\b", "a b", "a\0", "ä"] {
            assert!(!is_name(bad), "{bad:?}");
        }
        let of = |query: &str| wanted(query);
        assert_eq!(of("version=..&name=x"), None);
        assert_eq!(of("version=1.0.0&name=..%2F..%2Fsecret"), None);
        assert_eq!(of("version=1.0.0"), None);
        assert_eq!(of("version=1.0.0&name=x&from=-1"), None);
        let from = of("version=1.0.0&name=x&from=7").map(|one| one.from);
        assert_eq!(from, Some(7));
    }
}
