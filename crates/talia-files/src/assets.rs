//! Which files of the machine a browser can read through a signed URL
//! (`assets/AssetAccess.ts`): what a `media-file`, `workspace-file` or
//! `draft-workspace-file` resource means, which of them may be served, and the
//! same checks again when one is fetched. `talia-web` signs and serves.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use rustix::fs::OFlags;
use serde_json::{Map, Value};
use talia_kernel::{AssetSource, FileAssets, LocatedAsset, ServedAsset};
use talia_prims::js::decode_uri_component;
use talia_store::rusqlite::{self, Row};
use talia_store::{FromRow, Query};

use crate::Files;
use crate::errno::{NodeError, defect, walk_realpath};
use crate::favicon::join;
use crate::host::{expand_home, is_network_path, is_within, to_host_path};
use crate::internal_paths::Internal;
use crate::known::platform_error;
use crate::node_path;
use crate::search::blocking;
use crate::workspace_paths::within_root;

/// `WORKSPACE_BROWSER_PREVIEW_EXTENSIONS`, the images, fonts, office documents
/// and archives the file viewer shows (`isWorkspacePreviewEntryPath`).
const ENTRY: &[&str] = &[
    ".htm", ".html", ".pdf", ".apng", ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jfif",
    ".jpeg", ".jpg", ".png", ".svg", ".tif", ".tiff", ".webp", ".ttf", ".otf", ".woff", ".woff2",
    ".docx", ".xlsx", ".pptx", ".odt", ".ods", ".odp", ".rtf", ".epub", ".ipynb", ".zip", ".jar",
    ".tar", ".gz", ".tgz", ".dmg", ".sqlite", ".sqlite3", ".db",
];
/// What an opened HTML page may load beside itself (`PREVIEW_ASSET_EXTENSIONS`).
const DEPENDENCY: &[&str] = &[
    ".htm", ".html", ".pdf", ".avif", ".gif", ".ico", ".jpeg", ".jpg", ".png", ".svg", ".webp",
    ".m4v", ".mp4", ".ogv", ".webm", ".aac", ".flac", ".m4a", ".mp3", ".oga", ".ogg", ".opus",
    ".wav", ".css", ".js", ".mjs", ".otf", ".ttf", ".woff", ".woff2",
];
const AUDIO: &[&str] = &[
    ".mp3",
    ".wav",
    ".ogg",
    ".oga",
    ".flac",
    ".aac",
    ".m4a",
    ".opus",
    ".aiff",
    ".webm-audio",
    ".weba",
];
const VIDEO: &[&str] = &[
    "avi", "m2t", "m2ts", "m4v", "mkv", "mov", "mp4", "ogv", "webm",
];
/// Images whose size is read for the app (`HEADER_IMAGE_EXTENSIONS`).
pub(crate) const SIZED: &[&str] = &[".png", ".jpg", ".jpeg", ".gif", ".webp"];
/// `hostPreviewMimeTypeFromExtension`: what may be shown inline, and as what.
const PREVIEW_TYPES: &[(&str, &str)] = &[
    ("aac", "audio/aac"),
    ("aiff", "audio/aiff"),
    ("apng", "image/apng"),
    ("avi", "video/x-msvideo"),
    ("avif", "image/avif"),
    ("bmp", "image/bmp"),
    ("db", "application/vnd.sqlite3"),
    ("dmg", "application/x-apple-diskimage"),
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    ("epub", "application/epub+zip"),
    ("flac", "audio/flac"),
    ("gif", "image/gif"),
    ("gz", "application/gzip"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("htm", "text/html"),
    ("html", "text/html"),
    ("ico", "image/x-icon"),
    ("ipynb", "application/x-ipynb+json"),
    ("jar", "application/java-archive"),
    ("jfif", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("jpg", "image/jpeg"),
    ("m2t", "video/mp2t"),
    ("m2ts", "video/mp2t"),
    ("m4a", "audio/mp4"),
    ("m4v", "video/mp4"),
    ("mkv", "video/x-matroska"),
    ("mov", "video/quicktime"),
    ("mp3", "audio/mpeg"),
    ("mp4", "video/mp4"),
    ("odp", "application/vnd.oasis.opendocument.presentation"),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
    ("odt", "application/vnd.oasis.opendocument.text"),
    ("oga", "audio/ogg"),
    ("ogg", "audio/ogg"),
    ("ogv", "video/ogg"),
    ("opus", "audio/ogg"),
    ("otf", "font/otf"),
    ("pdf", "application/pdf"),
    ("png", "image/png"),
    (
        "pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    ("rtf", "application/rtf"),
    ("sqlite", "application/vnd.sqlite3"),
    ("sqlite3", "application/vnd.sqlite3"),
    ("svg", "image/svg+xml"),
    ("tar", "application/x-tar"),
    ("tgz", "application/gzip"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("ttf", "font/ttf"),
    ("wav", "audio/wav"),
    ("weba", "audio/webm"),
    ("webm", "video/webm"),
    ("webm-audio", "audio/webm"),
    ("webp", "image/webp"),
    ("woff", "font/woff"),
    ("woff2", "font/woff2"),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("zip", "application/zip"),
];

/// The type of a file by `node:path`'s `extname`, dot included.
fn preview_type(path: &str) -> Option<&'static str> {
    let extension = node_path::extname(path)
        .strip_prefix('.')?
        .to_ascii_lowercase();
    PREVIEW_TYPES
        .iter()
        .find(|(known, _)| *known == extension)
        .map(|(_, kind)| *kind)
}

fn ends_with_one(path: &str, extensions: &[&str]) -> bool {
    let lower = path.to_lowercase();
    extensions
        .iter()
        .any(|extension| lower.ends_with(extension))
}

fn is_entry(path: &str) -> bool {
    ends_with_one(path, ENTRY)
}

/// `isWorkspaceAudioPreviewPath` or `isWorkspaceVideoPreviewPath`.
fn is_played(path: &str) -> bool {
    path.rfind('.').is_some_and(|at| {
        let (dotted, bare) = (
            path[at..].to_ascii_lowercase(),
            path[at + 1..].to_lowercase(),
        );
        AUDIO.contains(&dotted.as_str()) || VIDEO.contains(&bare.as_str())
    })
}

/// `isPreviewDependencyPath`: nothing hidden, and only what a page is made of.
fn is_dependency(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && !path.split(['\\', '/']).any(|part| part.starts_with('.'))
        && DEPENDENCY.contains(&node_path::extname(path).to_lowercase().as_str())
}

/// What a request asked for.
struct Asked {
    resource: Value,
    tag: String,
    path: String,
    cwd: Option<String>,
    /// `disposition: "attachment"`.
    attachment: bool,
}

impl Asked {
    fn of(resource: &Value) -> Self {
        let text = |name: &str| resource[name].as_str().map(str::to_owned);
        Self {
            tag: text("_tag").unwrap_or_default(),
            path: text("path").unwrap_or_default(),
            cwd: text("cwd"),
            attachment: resource["disposition"] == "attachment",
            resource: resource.clone(),
        }
    }

    /// An upstream asset error about this resource.
    fn refused(&self, tag: &str, extra: Option<(&str, Value)>) -> Value {
        let mut fields = Map::new();
        fields.insert("_tag".into(), tag.into());
        fields.insert("resource".into(), self.resource.clone());
        if let Some((name, value)) = extra {
            fields.insert(name.to_owned(), value);
        }
        fields.into()
    }

    fn not_found(&self, checked: Option<&str>) -> Value {
        self.refused(
            "AssetWorkspaceAssetNotFoundError",
            checked.map(|path| ("checkedPath", path.into())),
        )
    }

    fn wrong_type(&self) -> Value {
        self.refused("AssetPreviewTypeValidationError", None)
    }

    fn failed_inspection(&self, cause: Value) -> Value {
        self.refused("AssetWorkspaceAssetInspectionError", Some(("cause", cause)))
    }

    /// A draft's download, or a film or sound of a draft.
    fn downloads(&self) -> bool {
        self.attachment && matches!(self.tag.as_str(), "media-file" | "draft-workspace-file")
    }
}

/// Why a file could not be looked at.
pub(crate) struct Unreadable {
    method: &'static str,
    path: String,
    error: NodeError,
}

impl Unreadable {
    fn cause(&self) -> Value {
        platform_error(&self.error, self.method, &self.path)
    }
}

fn unreadable(method: &'static str, path: &str) -> impl FnOnce(NodeError) -> Unreadable {
    let path = path.to_owned();
    move |error| Unreadable {
        method,
        path,
        error,
    }
}

/// `realPath`, `None` for a missing entry.
fn real(path: &str) -> Result<Option<String>, Unreadable> {
    match walk_realpath(path) {
        Ok(real) => Ok(Some(real)),
        Err(error) if error.is_missing() => Ok(None),
        Err(error) => Err(unreadable("realPath", path)(error)),
    }
}

fn is_file(path: &str) -> Result<bool, Unreadable> {
    match fs::metadata(path) {
        Ok(info) => Ok(info.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(unreadable("stat", path)(NodeError::new(
            &error, "stat", path,
        ))),
    }
}

/// `resolveCanonicalFile`: the real path of a file that may be served, wherever
/// it is.
fn canonical_file(internal: &Internal, path: &str) -> Result<Option<String>, Unreadable> {
    let Some(canonical) = real(path)? else {
        return Ok(None);
    };
    Ok((is_file(&canonical)? && !internal.holds(&canonical)).then_some(canonical))
}

/// `resolveCanonicalWorkspaceFile`: the same, for a file whose real path must
/// be inside `root`. `page` is the folder of the opened HTML page and whether
/// this is the page itself.
fn workspace_file(
    internal: &Internal,
    root: &str,
    relative: &str,
    page: Option<(&str, bool)>,
) -> Result<Option<String>, Unreadable> {
    let Some(within) = within_root(root, relative, &internal.process_cwd) else {
        return Ok(None);
    };
    let (real_root, canonical) = (real(root)?, real(&within.absolute)?);
    let (Some(real_root), Some(canonical)) = (real_root, canonical) else {
        return Ok(None);
    };
    let below = node_path::relative(&real_root, &canonical);
    if below.is_empty() || below.starts_with("..") {
        return Ok(None);
    }
    if let Some((folder, is_page)) = page {
        // The page's own folder may be hidden; nothing below it may.
        let base = real(&node_path::resolve(
            "/",
            &node_path::join(&real_root, folder),
        ))?;
        let below_base = base.map_or_else(
            || "..".to_owned(),
            |base| node_path::relative(&base, &canonical),
        );
        let outside = below_base.starts_with("..");
        // Only the page may be a link to elsewhere in the root.
        if outside && !is_page {
            return Ok(None);
        }
        if !is_dependency(if outside { &below } else { &below_base }) {
            return Ok(None);
        }
    }
    Ok((is_file(&canonical)? && !internal.holds(&canonical)).then_some(canonical))
}

/// `openMediaFile`: the file at a canonical path, opened so that what is read
/// is what was checked: a regular file, no link, and the same one.
pub(crate) fn open_media(
    path: &str,
    identity: Option<(&str, &str)>,
) -> Result<Option<(File, Metadata)>, Unreadable> {
    let failed = |method: &'static str| {
        move |error: io::Error| unreadable(method, path)(NodeError::new(&error, method, path))
    };
    let same = |info: &Metadata| {
        identity.is_none_or(|(device, inode)| {
            info.dev().to_string() == device && info.ino().to_string() == inode
        })
    };
    let before = fs::symlink_metadata(path).map_err(failed("lstat"))?;
    if !before.is_file() || before.ino() == 0 || !same(&before) {
        return Ok(None);
    }
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
        .map_err(failed("open"))?;
    let info = file.metadata().map_err(failed("fstat"))?;
    let unchanged = |other: &Metadata| other.dev() == info.dev() && other.ino() == info.ino();
    if !info.is_file() || !unchanged(&before) || !same(&info) {
        return Ok(None);
    }
    // A folder on the way may have become a link.
    if walk_realpath(path).map_err(unreadable("realPath", path))? != path {
        return Ok(None);
    }
    let after = fs::symlink_metadata(path).map_err(failed("lstat"))?;
    Ok((after.is_file() && unchanged(&after)).then_some((file, info)))
}

/// Identity, size and nanosecond times (`mediaFileRevision`).
fn file_revision(info: &Metadata) -> String {
    let nanos = |seconds: i64, rest: i64| i128::from(seconds) * 1_000_000_000 + i128::from(rest);
    format!(
        "{}:{}:{}:{}:{}",
        info.dev(),
        info.ino(),
        info.size(),
        nanos(info.mtime(), info.mtime_nsec()),
        nanos(info.ctime(), info.ctime_nsec()),
    )
}

/// The revisions of opened HTML pages (`WorkspacePreviewRevisions.ts`): a
/// page's revision moves when the page or a file it has loaded changes.
#[derive(Default)]
pub(crate) struct Previews {
    /// The least recently opened first.
    pages: Vec<((String, String), Page)>,
    versions: u64,
}

struct Page {
    version: u64,
    /// The page loads more files than are tracked.
    overflowed: bool,
    /// What each file looked like; `None` while it is missing.
    files: Vec<(String, Option<String>)>,
}

const MAX_PAGES: usize = 64;
const MAX_PAGE_FILES: usize = 256;

fn read_revision(root: &str, relative: &str) -> Option<String> {
    fs::metadata(node_path::join(root, relative))
        .ok()
        .map(|info| file_revision(&info))
}

impl Page {
    fn record(&mut self, versions: &mut u64, relative: &str, revision: Option<String>) {
        if self.overflowed {
            return;
        }
        match self.files.iter().position(|(path, _)| path == relative) {
            None if self.files.len() >= MAX_PAGE_FILES => {
                self.overflowed = true;
                self.files.clear();
            }
            None => self.files.push((relative.to_owned(), revision)),
            Some(at) if self.files[at].1 == revision => {}
            Some(at) => {
                self.files[at].1 = revision;
                *versions += 1;
                self.version = *versions;
            }
        }
    }
}

impl Previews {
    /// The revision of a page as it is now; `None` when it cannot be followed.
    fn revision(&mut self, root: &str, entry: &str) -> Option<u64> {
        let key = (root.to_owned(), entry.to_owned());
        let mut page = match self.pages.iter().position(|(known, _)| *known == key) {
            Some(at) => self.pages.remove(at).1,
            None => {
                self.versions += 1;
                Page {
                    version: self.versions,
                    overflowed: false,
                    files: Vec::new(),
                }
            }
        };
        if !page.overflowed {
            let mut paths = vec![entry.to_owned()];
            paths.extend(
                page.files
                    .iter()
                    .map(|(path, _)| path.clone())
                    .filter(|path| path != entry),
            );
            for path in paths {
                let revision = read_revision(root, &path);
                page.record(&mut self.versions, &path, revision);
            }
        }
        let version = (!page.overflowed).then_some(page.version);
        self.pages.push((key, page));
        if self.pages.len() > MAX_PAGES {
            self.pages.remove(0);
        }
        version
    }

    /// A file the page asked for, found or not.
    fn observe(&mut self, root: &str, entry: &str, relative: &str) {
        let Some((_, page)) = self
            .pages
            .iter_mut()
            .find(|((known_root, known_entry), _)| known_root == root && known_entry == entry)
        else {
            return;
        };
        if !page.overflowed {
            let revision = read_revision(root, relative);
            page.record(&mut self.versions, relative, revision);
        }
    }
}

/// What the checks read.
struct Look {
    internal: Internal,
    home: String,
    previews: Arc<Mutex<Previews>>,
    /// Revisions of an earlier process must not match.
    process: String,
}

impl Look {
    fn previews(&self) -> std::sync::MutexGuard<'_, Previews> {
        self.previews.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `normalizeWorkspaceRoot`.
    fn workspace_root(&self, asked: &Asked, root: &str) -> Result<String, Value> {
        let normalized =
            node_path::resolve(&self.internal.process_cwd, &expand_home(root, &self.home));
        let failed = |name: &str, message: String| {
            asked.refused(
                "AssetWorkspaceRootNormalizationError",
                Some(("cause", defect(name, &message, None))),
            )
        };
        match fs::metadata(&normalized) {
            Ok(info) if info.is_dir() => Ok(normalized),
            Ok(_) => Err(failed(
                "WorkspaceRootNotDirectoryError",
                format!("Workspace root is not a directory: {normalized}"),
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(failed(
                "WorkspaceRootNotExistsError",
                format!("Workspace root does not exist: {normalized}"),
            )),
            Err(_) => Err(failed(
                "WorkspaceRootStatFailedError",
                format!("Failed to stat workspace root '{normalized}' during 'validate-existing'."),
            )),
        }
    }

    /// `finalizeAbsoluteMediaFileAsset`: one file, anywhere. `expected` pins
    /// the file a containment check found.
    fn exact_file(
        &self,
        asked: &Asked,
        requested: &str,
        expected: Option<&str>,
        root: Option<&str>,
    ) -> Result<LocatedAsset, Value> {
        let resolved = node_path::resolve(&self.internal.process_cwd, requested);
        // Resolving a network path signs in to its host on Windows, so only the
        // project itself may be on a share.
        let outside = is_network_path(requested)
            && root.is_none_or(|root| {
                !is_within(
                    &resolved,
                    &node_path::resolve(&self.internal.process_cwd, root),
                )
            });
        if outside {
            return Err(asked.not_found(Some(requested)));
        }
        let canonical = canonical_file(&self.internal, &resolved)
            .map_err(|error| asked.failed_inspection(error.cause()))?
            .filter(|canonical| expected.is_none_or(|expected| expected == canonical))
            .ok_or_else(|| asked.not_found(Some(requested)))?;
        let download = asked.downloads();
        if !download && preview_type(&canonical).is_none() {
            return Err(asked.wrong_type());
        }
        let (file, info) = open_media(&canonical, None)
            .map_err(|error| asked.failed_inspection(error.cause()))?
            .ok_or_else(|| asked.not_found(Some(requested)))?;
        let sized = SIZED.contains(&node_path::extname(&canonical).to_lowercase().as_str());
        Ok(LocatedAsset {
            name: node_path::basename(&canonical).to_owned(),
            revision: Some(file_revision(&info)),
            image: sized.then_some(file),
            source: AssetSource::MediaFile {
                device: info.dev().to_string(),
                inode: info.ino().to_string(),
                path: canonical,
                download,
            },
        })
    }

    /// `finalizeWorkspaceFileAsset`: a file of the folder `root`.
    fn file_of(&self, asked: &Asked, root: &str) -> Result<LocatedAsset, Value> {
        let written = if asked.path.starts_with('/') {
            node_path::relative(root, &asked.path)
        } else {
            asked.path.clone()
        };
        let Some(within) = within_root(root, &written, &self.internal.process_cwd) else {
            let message =
                format!("Workspace file path must be relative to the project root: {written}");
            let cause = defect("WorkspacePathOutsideRootError", &message, None);
            return Err(asked.refused("AssetWorkspacePathValidationError", Some(("cause", cause))));
        };
        let relative = within.relative;
        let draft_media =
            asked.tag == "draft-workspace-file" && (asked.attachment || is_played(&relative));
        if !draft_media && !is_entry(&relative) {
            return Err(asked.wrong_type());
        }
        let found = workspace_file(&self.internal, root, &relative, None)
            .map_err(|error| asked.failed_inspection(error.cause()))?;
        let Some(canonical) = found else {
            // A link out of the root gets what an absolute path would.
            let linked = canonical_file(&self.internal, &within.absolute)
                .map_err(|error| asked.failed_inspection(error.cause()))?;
            return match linked {
                Some(linked) => self.exact_file(asked, &linked, Some(&linked), Some(root)),
                None => Err(asked.not_found(None)),
            };
        };
        if draft_media {
            return self.exact_file(asked, &canonical, Some(&canonical), Some(root));
        }
        // The response's type follows the file a link points at.
        if !is_entry(&canonical) {
            return Err(asked.wrong_type());
        }
        let real_root = walk_realpath(root).map_err(|error| {
            let cause = platform_error(&error, "realPath", root);
            asked.refused("AssetWorkspaceResolutionError", Some(("cause", cause)))
        })?;
        let sized = SIZED.contains(&node_path::extname(&relative).to_lowercase().as_str());
        let image = sized
            .then(|| open_media(&canonical, None).ok().flatten())
            .flatten()
            .map(|(file, _)| file);
        let name = node_path::basename(&relative).to_owned();
        let lower = relative.to_ascii_lowercase();
        if !(lower.ends_with(".html") || lower.ends_with(".htm")) {
            return Ok(LocatedAsset {
                source: AssetSource::WorkspaceFile {
                    root: real_root,
                    relative,
                },
                name,
                image,
                revision: None,
            });
        }
        let version = self.previews().revision(&real_root, &relative);
        Ok(LocatedAsset {
            source: AssetSource::Preview {
                base: node_path::dirname(&relative).to_owned(),
                entry: Some(name.clone()),
                root: real_root,
            },
            name,
            image,
            revision: version.map(|version| format!("{}:{version}", self.process)),
        })
    }

    /// `issueAssetUrl` for the three kinds of files. `root` is the folder of
    /// the thread or draft, `host` the path after `~` and drive letters.
    fn locate(&self, asked: &Asked, root: Option<&str>, host: &str) -> Result<LocatedAsset, Value> {
        let no_context = || asked.refused("AssetWorkspaceContextNotFoundError", None);
        match asked.tag.as_str() {
            "media-file" => {
                let mut requested = host.to_owned();
                if !requested.starts_with('/') {
                    let root = self.workspace_root(asked, root.ok_or_else(no_context)?)?;
                    requested = node_path::resolve(&root, &requested);
                }
                self.exact_file(asked, &requested, None, root)
            }
            "draft-workspace-file" if host.starts_with('/') => {
                self.exact_file(asked, host, None, root)
            }
            _ => {
                let root = self.workspace_root(asked, root.ok_or_else(no_context)?)?;
                self.file_of(asked, &root)
            }
        }
    }

    /// `resolveAsset` for the three kinds of files.
    fn open(&self, source: &AssetSource, name: &str) -> Option<ServedAsset> {
        let name = decode_uri_component(name).ok()?;
        match source {
            AssetSource::MediaFile {
                path,
                download,
                device,
                inode,
            } => {
                if name != node_path::basename(path) {
                    return None;
                }
                let canonical = canonical_file(&self.internal, path).ok().flatten()?;
                if canonical != *path {
                    return None;
                }
                let mime_type = if *download {
                    "application/octet-stream"
                } else {
                    preview_type(&canonical)?
                };
                let (file, _) = open_media(&canonical, Some((device, inode)))
                    .ok()
                    .flatten()?;
                Some(ServedAsset {
                    path: PathBuf::from(canonical),
                    file: Some(file),
                    mime_type: Some(mime_type),
                    download: *download,
                    preview: false,
                })
            }
            AssetSource::WorkspaceFile { root, relative } => {
                if name != node_path::basename(relative) {
                    return None;
                }
                // Checked again: a link can be repointed after the URL was issued.
                let found = workspace_file(&self.internal, root, relative, None)
                    .ok()
                    .flatten()
                    .filter(|found| is_entry(found))?;
                Some(ServedAsset::plain(found, false))
            }
            AssetSource::Preview { root, base, entry } => {
                if !is_dependency(&name) {
                    return None;
                }
                let joined = if base == "." {
                    name.clone()
                } else {
                    join(base, &name)
                };
                if let Some(entry) = entry {
                    // Before the file is read, so the recorded state is never
                    // newer than the answer.
                    self.previews().observe(root, &join(base, entry), &joined);
                }
                let is_page = entry.as_deref() == Some(name.as_str());
                let found = workspace_file(&self.internal, root, &joined, Some((base, is_page)))
                    .ok()
                    .flatten()?;
                Some(ServedAsset::plain(found, true))
            }
        }
    }
}

/// A file read by its path.
trait Plain {
    fn plain(path: String, preview: bool) -> Self;
}

impl Plain for ServedAsset {
    fn plain(path: String, preview: bool) -> Self {
        Self {
            path: PathBuf::from(path),
            file: None,
            mime_type: None,
            download: false,
            preview,
        }
    }
}

/// A thread's worktree and project.
struct Place {
    worktree: Option<String>,
    project: String,
}

impl FromRow for Place {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            worktree: row.get(0)?,
            project: row.get(1)?,
        })
    }
}

struct Folder(String);

impl FromRow for Folder {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        row.get(0).map(Self)
    }
}

/// The folder a thread works in: its worktree, or its project's.
async fn thread_folder(files: &Files, asked: &Asked) -> Result<String, Value> {
    let thread = asked.resource["threadId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let unresolved = |cause: Value| {
        asked.refused(
            "AssetWorkspaceContextResolutionError",
            Some(("cause", cause)),
        )
    };
    // The orchestrator's error around the store's.
    let projection = |name: &str, message: String| {
        unresolved(defect(
            "OrchestratorProjectionError",
            &format!("Failed to load orchestration projection for thread {thread}."),
            Some(defect(name, &message, None)),
        ))
    };
    let read_failed = |error: talia_store::Error| {
        tracing::warn!(%error, "could not read a thread's folder");
        projection(
            "ProjectionStoreReadError",
            format!("Failed to read orchestration projection for thread {thread}."),
        )
    };
    let store = files.store.get();
    let id = thread.clone();
    let place: Option<Place> = store
        .read(move |conn| {
            conn.first(
                "SELECT CASE WHEN json_valid(payload_json)
                          THEN json_extract(payload_json, '$.worktreePath') END,
                        project_id
                 FROM orchestration_v2_projection_threads WHERE thread_id = ?1",
                [&id],
            )
        })
        .await
        .map_err(read_failed)?;
    let Some(place) = place else {
        return Err(projection(
            "ProjectionStoreThreadNotFoundError",
            format!("No orchestration projection exists for thread {thread}."),
        ));
    };
    let project = place.project;
    let folder: Option<Folder> = store
        .read(move |conn| {
            conn.first(
                "SELECT workspace_root FROM projection_projects
                 WHERE project_id = ?1 AND deleted_at IS NULL",
                [&project],
            )
        })
        .await
        .map_err(read_failed)?;
    let Some(Folder(folder)) = folder else {
        return Err(asked.refused("AssetWorkspaceContextNotFoundError", None));
    };
    Ok(place.worktree.unwrap_or(folder))
}

/// The `FileAssets` port.
pub(crate) struct Assets(pub Arc<Files>);

impl Assets {
    fn look(&self) -> Look {
        let files = &self.0;
        Look {
            internal: files.internal(),
            home: files.home.clone(),
            previews: Arc::clone(&files.previews),
            process: files
                .preview_process
                .get_or_init(|| files.env.get().uuids.v4())
                .clone(),
        }
    }
}

#[async_trait]
impl FileAssets for Assets {
    async fn locate(&self, resource: &Value) -> Result<LocatedAsset, Value> {
        let files = &self.0;
        let asked = Asked::of(resource);
        let root = match asked.tag.as_str() {
            "draft-workspace-file" => asked.cwd.clone(),
            // An absolute path needs no thread; a network path is served only
            // from the thread's project.
            "media-file" if asked.path.starts_with('/') && !is_network_path(&asked.path) => None,
            _ => Some(thread_folder(files, &asked).await?),
        };
        let clock = Arc::clone(&files.env.get().clock);
        let tilde = asked.path.starts_with("~/") || asked.path.starts_with("~\\");
        let host = match asked.tag.as_str() {
            "media-file" => expand_home(
                &to_host_path(clock.as_ref(), &asked.path).await,
                &files.home,
            ),
            "draft-workspace-file" if tilde => expand_home(&asked.path, &files.home),
            "draft-workspace-file" => to_host_path(clock.as_ref(), &asked.path).await,
            _ => asked.path.clone(),
        };
        let look = self.look();
        blocking(move || look.locate(&asked, root.as_deref(), &host)).await
    }

    async fn open(&self, source: &AssetSource, name: &str) -> Option<ServedAsset> {
        let look = self.look();
        let (source, name) = (source.clone(), name.to_owned());
        blocking(move || look.open(&source, &name)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lists against upstream's functions over many names
    /// (`tests/upstream/asset-lists.mjs`).
    #[test]
    fn names_are_classed_as_upstream_classes_them() {
        let recorded: Vec<(String, bool, bool, bool, Option<String>)> =
            serde_json::from_str(include_str!("../tests/upstream/expected/asset-lists.json"))
                .expect("the recording");
        let wrong: Vec<String> = recorded
            .iter()
            .filter_map(|(name, entry, played, dependency, preview)| {
                let ours = (
                    is_entry(name),
                    is_played(name),
                    is_dependency(name),
                    preview_type(name).map(str::to_owned),
                );
                let theirs = (*entry, *played, *dependency, preview.clone());
                (ours != theirs).then(|| format!("{name:?}: {ours:?}, upstream {theirs:?}"))
            })
            .collect();
        assert!(recorded.len() > 400);
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
