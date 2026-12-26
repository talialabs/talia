//! A project's icon: where it is (`project/ProjectFaviconResolver.ts`) and
//! the `project-favicon` asset upstream makes of it (`assets/AssetAccess.ts`).
//! `talia-web` signs and serves it.

mod changed;
mod kept;
mod source;

pub(crate) use source::decode_attribute;

use std::fs::File;
use std::io::{self, Read as _};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use talia_kernel::{Favicon, FaviconSource, ProjectFavicons};
use talia_prims::js::{decode_uri_component, trim};
use talia_store::rusqlite::{self, Row};
use talia_store::{FromRow, Query};

pub(crate) use kept::Kept;

use crate::Files;
use crate::errno::{NodeError, defect, walk_realpath};
use crate::internal_paths::Internal;
use crate::known::platform_error;
use crate::node_path;
use crate::search::{blocking, is_icon_path};
use crate::workspace_paths::within_root;

const CANDIDATES: [&str; 26] = [
    "favicon.svg",
    "favicon.ico",
    "favicon.png",
    "public/favicon.svg",
    "public/favicon.ico",
    "public/favicon.png",
    "web/public/favicon.svg",
    "web/public/favicon.ico",
    "web/public/favicon.png",
    "app/favicon.ico",
    "app/favicon.png",
    "app/icon.svg",
    "app/icon.png",
    "app/icon.ico",
    "src/favicon.ico",
    "src/favicon.svg",
    "src/app/favicon.ico",
    "src/app/icon.svg",
    "src/app/icon.png",
    "assets/icon.svg",
    "assets/icon.png",
    "assets/logo.svg",
    "assets/logo.png",
    ".idea/icon.svg",
    "Resources/AppIcon.icns",
    "AppIcon.icns",
];
/// Below what a page declares: Flutter's default and SvelteKit's.
const FALLBACKS: [&str; 5] = [
    "web/favicon.png",
    "static/favicon.svg",
    "static/favicon.ico",
    "static/favicon.png",
    "src/lib/assets/favicon.svg",
];
const SOURCES: [&str; 8] = [
    "index.html",
    "public/index.html",
    "app/routes/__root.tsx",
    "src/routes/__root.tsx",
    "app/root.tsx",
    "src/root.tsx",
    "src/index.html",
    "web/index.html",
];
const SCAN_BYTES: u64 = 128 * 1024;
const MISSING: &str = "project-favicon-missing";

/// `data:`, `https:` and `//host` icons name no file of the project.
static ELSEWHERE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("^(?:[a-zA-Z][a-zA-Z0-9+.-]*:|//)").ok());

/// `path.join` of relative paths.
pub(crate) fn join(base: &str, rest: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in base.split('/').chain(rest.split('/')) {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut joined = parts.join("/");
    if joined.is_empty() {
        joined.push('.');
    }
    if rest.ends_with('/') {
        joined.push('/');
    }
    joined
}

/// Where a declared `href` may be in the project.
fn places(href: &str, source_file: &str) -> Vec<String> {
    let href = trim(href);
    if ELSEWHERE.as_ref().is_some_and(|r| r.is_match(href)) {
        return Vec::new();
    }
    let path = href.strip_prefix('/').unwrap_or(href);
    let clean = decode_uri_component(path).unwrap_or_else(|_| path.to_owned());
    if clean.contains('\0') {
        return Vec::new();
    }
    let mut places = vec![join("public", &clean), clean.clone()];
    // HTML in a subfolder is a Vite `root`: its hrefs are served from there.
    if source_file.ends_with(".html")
        && let Some((folder, _)) = source_file.rsplit_once('/')
    {
        let below = if href.starts_with('/') {
            join("public", &clean)
        } else {
            clean
        };
        places.push(join(folder, &below));
    }
    places
}

/// Why the icon could not be looked for.
struct Failed {
    operation: &'static str,
    cause: Value,
}

/// Whether there is a file at `path`; a path through a file or a loop of
/// links names none.
fn is_file(path: &str) -> Result<bool, Failed> {
    match std::fs::metadata(path) {
        Ok(info) => Ok(info.is_file()),
        Err(error) if names_nothing(&error) => Ok(false),
        Err(error) => Err(failed("stat-candidate", &error, "stat", path)),
    }
}

fn names_nothing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::IsADirectory
    ) || error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error())
}

fn failed(operation: &'static str, error: &io::Error, call: &'static str, path: &str) -> Failed {
    let method = if call == "stat" { "stat" } else { "open" };
    Failed {
        operation,
        cause: platform_error(&NodeError::new(error, call, path), method, path),
    }
}

struct Search<'a> {
    root: &'a str,
    process_cwd: &'a str,
}

impl Search<'_> {
    fn first(&self, candidates: &[impl AsRef<str>]) -> Result<Option<String>, Failed> {
        for candidate in candidates {
            let Some(within) = within_root(self.root, candidate.as_ref(), self.process_cwd) else {
                continue;
            };
            if is_file(&within.absolute)? {
                return Ok(Some(within.absolute));
            }
        }
        Ok(None)
    }

    /// The icon a page or route file of the project declares.
    fn declared_in(&self, source_file: &str) -> Result<Option<String>, Failed> {
        let Some(within) = within_root(self.root, source_file, self.process_cwd) else {
            return Ok(None);
        };
        let path = within.absolute;
        if !is_file(&path)? {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        let read = File::open(&path).and_then(|file| file.take(SCAN_BYTES).read_to_end(&mut bytes));
        match read {
            Ok(0) => return Ok(None),
            Ok(_) => {}
            Err(error) if names_nothing(&error) => return Ok(None),
            Err(error) => return Err(failed("read-source", &error, "open", &path)),
        }
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let places: Vec<String> = source::icon_hrefs(text, source_file.ends_with(".html"))
            .iter()
            .flat_map(|href| places(href, source_file))
            .collect();
        self.first(&places)
    }

    /// The path the project names, its `t3.json`'s, a usual place, one its
    /// pages declare, or a usual default.
    fn icon(&self, named: Option<&str>) -> Result<Option<String>, Failed> {
        if let Some(named) = named {
            if named.starts_with('/') {
                if is_file(named)? {
                    return Ok(Some(named.to_owned()));
                }
            } else if let Some(found) = self.first(&[named])? {
                return Ok(Some(found));
            }
        }
        let declared = std::fs::read(node_path::join(self.root, "t3.json"))
            .ok()
            .and_then(|bytes| talia_git::project_icon_path(&String::from_utf8_lossy(&bytes)));
        if let Some(declared) = declared
            && let Some(found) = self.first(&[declared])?
        {
            return Ok(Some(found));
        }
        if let Some(found) = self.first(&CANDIDATES)? {
            return Ok(Some(found));
        }
        for source_file in SOURCES {
            if let Some(found) = self.declared_in(source_file)? {
                return Ok(Some(found));
            }
        }
        self.first(&FALLBACKS)
    }
}

/// The real path of a file that may be served; `None` when there is none.
fn servable(internal: &Internal, path: &str) -> Result<Option<String>, NodeError> {
    let real = match walk_realpath(path) {
        Ok(real) => real,
        Err(error) if error.is_missing() => return Ok(None),
        Err(error) => return Err(error),
    };
    let is_file = std::fs::metadata(&real).is_ok_and(|info| info.is_file());
    Ok((is_file && !internal.holds(&real)).then_some(real))
}

/// The same below `root`, which the file's real path must not leave.
fn servable_within(
    internal: &Internal,
    root: &str,
    relative: &str,
) -> Result<Option<String>, NodeError> {
    let Some(within) = within_root(root, relative, &internal.process_cwd) else {
        return Ok(None);
    };
    let real_root = match walk_realpath(root) {
        Ok(real) => real,
        Err(error) if error.is_missing() => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(real) = servable(internal, &within.absolute)? else {
        return Ok(None);
    };
    let below = node_path::relative(&real_root, &real);
    Ok((!below.is_empty() && !below.starts_with("..")).then_some(real))
}

/// An upstream asset error: its name, the resource and what caused it.
fn refused(tag: &str, resource: &Value, cause: Option<Value>) -> Value {
    let mut fields = Map::new();
    fields.insert("_tag".into(), tag.into());
    fields.insert("resource".into(), resource.clone());
    if let Some(cause) = cause {
        fields.insert("cause".into(), cause);
    }
    fields.into()
}

/// The icon the project's row names.
struct Project(Option<String>);

impl FromRow for Project {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// Looks for the icon of the project in `root`, which the project's row may
/// name (`named`), and describes its asset, with the file's real path where it
/// is of the project. Blocks.
fn describe(
    internal: &Internal,
    resource: &Value,
    root: &str,
    named: Option<&str>,
    (kept, now): (&Kept, Duration),
) -> Result<(Favicon, Option<String>), Value> {
    let search = Search {
        root,
        process_cwd: &internal.process_cwd,
    };
    if resource["projectCheckout"] == "cloned" {
        kept.forget(root);
    }
    let found = match kept.get(root, named, now) {
        Some(found) => Ok(found),
        None => search.icon(named).inspect(|found| {
            kept.keep(root, named, found.as_deref(), now);
        }),
    };
    let found = found.map_err(|error| {
        let message = format!(
            "Failed to resolve project favicon during {} for workspace {root}.",
            error.operation
        );
        let cause = defect("ProjectFaviconResolutionError", &message, Some(error.cause));
        refused("AssetProjectFaviconResolutionError", resource, Some(cause))
    })?;
    let external = named.filter(|named| {
        named.starts_with('/')
            && found.as_deref().is_some_and(|found| {
                node_path::resolve("/", found) == node_path::resolve("/", named)
            })
    });
    let source = match (&found, external) {
        (Some(found), Some(_)) => Some(found.clone()),
        (Some(found), None) => Some(node_path::relative(root, found)),
        (None, _) => None,
    };
    let wrong_type = || refused("AssetPreviewTypeValidationError", resource, None);
    let Some(source) = source else {
        let real_root = walk_realpath(root).map_err(|error| {
            let cause = platform_error(&error, "realPath", root);
            refused("AssetWorkspaceResolutionError", resource, Some(cause))
        })?;
        let missing = Favicon {
            source: FaviconSource::Workspace {
                root: real_root,
                relative: None,
            },
            name: MISSING.to_owned(),
            source_path: None,
            changed_at: None,
        };
        return Ok((missing, None));
    };
    if !is_icon_path(&source) {
        return Err(wrong_type());
    }
    let inspect = |error: NodeError, path: &str| {
        let cause = platform_error(&error, "realPath", path);
        refused("AssetProjectFaviconInspectionError", resource, Some(cause))
    };
    let real = if external.is_some() {
        servable(internal, &source)
    } else {
        servable_within(internal, root, &source)
    }
    .map_err(|error| inspect(error, &source))?;
    let Some(real) = real else {
        return Err(refused("AssetProjectFaviconNotFoundError", resource, None));
    };
    // A link must still lead to an image.
    if !is_icon_path(&real) {
        return Err(wrong_type());
    }
    let signed = if external.is_some() {
        FaviconSource::External { path: real.clone() }
    } else {
        let real_root = walk_realpath(root).map_err(|error| {
            let cause = platform_error(&error, "realPath", root);
            refused("AssetWorkspaceResolutionError", resource, Some(cause))
        })?;
        FaviconSource::Workspace {
            root: real_root,
            relative: Some(source.clone()),
        }
    };
    let bytes = std::fs::read(&real)
        .map_err(|error| inspect(NodeError::new(&error, "open", &real), &real))?;
    let revision: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let favicon = Favicon {
        source: signed,
        name: format!("v{revision}-{}", node_path::basename(&source)),
        source_path: Some(source),
        changed_at: None,
    };
    Ok((favicon, external.is_none().then_some(real)))
}

/// The service `talia-web` asks.
pub(crate) struct Favicons(pub Arc<Files>);

#[async_trait]
impl ProjectFavicons for Favicons {
    async fn locate(&self, resource: &Value) -> Result<Favicon, Value> {
        let files = &self.0;
        let cwd = resource["cwd"].as_str().unwrap_or_default().to_owned();
        let asked = cwd.clone();
        let project: Result<Option<Project>, _> = files
            .store
            .get()
            .read(move |conn| {
                conn.first(
                    "SELECT favicon_path FROM projection_projects
                     WHERE workspace_root = ?1 AND deleted_at IS NULL",
                    [asked],
                )
            })
            .await;
        let project = project
            .map_err(|error| {
                let cause = defect("ProjectStoreV2Error", &error.to_string(), None);
                refused(
                    "AssetWorkspaceContextResolutionError",
                    resource,
                    Some(cause),
                )
            })?
            .ok_or_else(|| refused("AssetWorkspaceContextNotFoundError", resource, None))?;
        let root = files.workspace_root(&cwd).await.map_err(|error| {
            refused(
                "AssetWorkspaceRootNormalizationError",
                resource,
                Some(error.defect()),
            )
        })?;
        let internal = files.internal();
        let resource = resource.clone();
        let clock = Arc::clone(&files.env.get().clock);
        let now = clock.monotonic();
        let named = project.0.filter(|path| !path.is_empty());
        let (mut favicon, file) = {
            let (files, root, named) = (Arc::clone(files), root.clone(), named.clone());
            blocking(move || {
                let kept = (&files.icons, now);
                describe(&internal, &resource, &root, named.as_deref(), kept)
            })
            .await?
        };
        if let Some(file) = file {
            let of = (root.as_str(), named.as_deref());
            favicon.changed_at = match files.icons.changed(of, &favicon.name) {
                Some(kept) => kept,
                None => {
                    let found = changed::changed_at(&files.git, &file, clock.now_millis()).await;
                    files.icons.keep_changed(of, &favicon.name, found);
                    found
                }
            };
        }
        Ok(favicon)
    }

    async fn file(&self, source: &FaviconSource) -> Option<PathBuf> {
        let internal = self.0.internal();
        let source = source.clone();
        blocking(move || {
            let real = match source {
                FaviconSource::Workspace { root, relative } => {
                    servable_within(&internal, &root, &relative?).ok()??
                }
                FaviconSource::External { path } => servable(&internal, &path)
                    .ok()?
                    .filter(|real| *real == path)?,
            };
            // Checked again: a link can have been repointed.
            is_icon_path(&real).then(|| PathBuf::from(real))
        })
        .await
    }
}
