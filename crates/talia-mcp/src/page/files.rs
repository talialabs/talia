//! The files behind a page: the page itself when a path names it, and the
//! local images it asks for. The bytes are judged, not the names, so a renamed
//! key or `.env` is not read into a page.

use std::fs;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use regress::Regex;
use rustix::fs::OFlags;
use talia_prims::js;

use super::markup::{Reference, is_network_path, local_images};
use super::{Inlined, MAX_IMAGE_BYTES, MAX_PAGE_BYTES, PageError};

/// What `isServerInternalPath` judges by.
#[derive(Clone, Debug)]
pub(crate) struct Internal {
    pub state_dir: PathBuf,
}

/// Without `.` and `..`, for a path that does not resolve.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| lexical(path))
}

impl Internal {
    /// The server's secrets and databases, which file reads do not serve.
    fn holds(&self, file: &Path) -> bool {
        let file = real(file);
        let state = real(&self.state_dir);
        let secrets = real(&self.state_dir.join("secrets"));
        file.starts_with(secrets)
            || (file.parent() == Some(state.as_path())
                && file
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().contains(".sqlite")))
            // macOS does not resolve `/dev/fd/N` to the open file's path.
            || file.starts_with("/dev/fd")
    }
}

/// A path as a page writes it, as the file system takes it.
fn file_path(reference: &str) -> String {
    let lower = reference.to_ascii_lowercase();
    let after = |prefix: &str| {
        lower
            .strip_prefix(prefix)
            .map(|_| &reference[prefix.len()..])
    };
    let drive = |rest: &str| {
        let mut chars = rest.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.next() == Some(':')
    };
    let local = match (after("file:///"), after("file://")) {
        (Some(rest), _) if drive(rest) && matches!(rest.as_bytes().get(2), Some(b'/' | b'\\')) => {
            rest
        }
        (Some(rest), Some(with_slash)) if !rest.starts_with(['/', '\\']) => with_slash,
        _ => reference,
    };
    if drive(local) {
        local.replace("\\\\", "\\")
    } else {
        local.to_owned()
    }
}

/// The paths a reference may mean: a `file:` URL its decoded form first, a raw
/// path itself first.
fn candidates(reference: &str) -> Vec<String> {
    let literal = file_path(reference);
    let is_url = |it: &str| it.to_ascii_lowercase().starts_with("file:");
    if is_url(&literal) {
        return Vec::new();
    }
    let decoded = js::decode_uri_component(&literal).unwrap_or_else(|_| literal.clone());
    let mut both = if is_url(reference) {
        [decoded, literal]
    } else {
        [literal, decoded]
    }
    .to_vec();
    both.dedup();
    both.retain(|path| !path.contains('\0') && !is_network_path(path));
    both
}

// ---- local images ---------------------------------------------------------

fn mime_type(path: &str) -> &'static str {
    let extension = path.rsplit('.').next().unwrap_or_default();
    match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn data_uri_prefix(path: &str) -> String {
    format!("data:{};base64,", mime_type(path))
}

fn is_image(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(12)];
    let at = |from: usize, to: usize| head.get(from..to.min(head.len())).unwrap_or_default();
    head.starts_with(b"\x89PNG")
        || head.starts_with(b"\xff\xd8\xff")
        || head.starts_with(b"GIF8")
        || head.starts_with(b"\0\0\x01\0")
        || (head.starts_with(b"BM") && at(6, 10) == b"\0\0\0\0")
        || (head.starts_with(b"RIFF") && at(8, 12) == b"WEBP")
        || matches!(at(4, 12), b"ftypavif" | b"ftypavis" | b"ftypmif1")
        || has_svg_root(&String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]))
}

/// The text past the next `token`.
fn after<'a>(text: &'a str, token: &str) -> Option<&'a str> {
    text.find(token).map(|at| &text[at + token.len()..])
}

fn after_doctype(mut text: &str) -> Option<&str> {
    let mut in_subset = false;
    while let Some(next) = text.chars().next() {
        text = if next == '"' || next == '\'' {
            after(&text[1..], if next == '"' { "\"" } else { "'" })?
        } else if in_subset && text.starts_with("<!--") {
            after(&text[4..], "-->")?
        } else if in_subset && text.starts_with("<?") {
            after(&text[2..], "?>")?
        } else if next == '>' && !in_subset {
            return Some(&text[1..]);
        } else {
            match next {
                '[' => in_subset = true,
                ']' => in_subset = false,
                _ => {}
            }
            &text[next.len_utf8()..]
        };
    }
    None
}

fn has_svg_root(text: &str) -> bool {
    // A byte order mark is not part of the decoded text.
    let mut rest = Some(text.strip_prefix('\u{feff}').unwrap_or(text));
    while let Some(here) = rest {
        let here = js::trim_start(here);
        rest = if let Some(instruction) = here.strip_prefix("<?") {
            after(instruction, "?>")
        } else if let Some(comment) = here.strip_prefix("<!--") {
            after(comment, "-->")
        } else if here
            .get(..9)
            .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype"))
        {
            after_doctype(&here[9..])
        } else {
            // XML names are case-sensitive.
            return here
                .strip_prefix("<svg")
                .is_some_and(|end| end.starts_with([' ', '\t', '\r', '\n', '/', '>']));
        };
    }
    false
}

/// The bytes a data URI of `size` bytes has.
fn base64_length(size: u64) -> u64 {
    size.div_ceil(3) * 4
}

struct Named {
    path: String,
    /// The file and its size, when the path names one.
    file: Option<(String, u64)>,
}

fn unique(references: &[Reference]) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for reference in references {
        if !paths.contains(&reference.path) {
            paths.push(reference.path.clone());
        }
    }
    paths
}

/// An image file's bytes, up to one more than may be taken.
fn read_image(path: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

pub(super) fn inline_local_images(html: &str, allowed: bool) -> Result<Inlined, PageError> {
    let references = local_images(html);
    // Decided on the references read below, before any file is touched.
    if !allowed && !references.is_empty() {
        return Err(PageError::LocalImagesDenied(unique(&references)));
    }
    let files: Vec<Named> = unique(&references)
        .into_iter()
        .map(|path| {
            let file = candidates(&path).into_iter().find_map(|candidate| {
                let found = fs::metadata(&candidate).ok()?;
                found.is_file().then_some((candidate, found.len()))
            });
            Named { path, file }
        })
        .collect();
    let too_large = |path: &str, size| PageError::ImageTooLarge {
        path: path.to_owned(),
        size,
    };
    for named in &files {
        if let Some((_, size)) = named.file
            && size > MAX_IMAGE_BYTES
        {
            return Err(too_large(&named.path, size));
        }
    }
    let size_of = |path: &str| {
        let named = files.iter().find(|named| named.path == path);
        named.and_then(|named| named.file.as_ref()).map(|it| it.1)
    };
    let mut page = html.len() as u64;
    for reference in &references {
        if let Some(size) = size_of(&reference.path) {
            let written = data_uri_prefix(&reference.path).len() as u64 + base64_length(size);
            page = (page + written).saturating_sub(reference.range.len() as u64);
        }
    }
    if page > MAX_PAGE_BYTES {
        return Err(PageError::PageTooLarge(page));
    }
    // A file may have grown since, so each read and their sum stay bounded.
    let mut read = 0;
    let mut uris: Vec<(&str, String)> = Vec::new();
    for named in &files {
        let Some(bytes) = named.file.as_ref().and_then(|(file, _)| read_image(file)) else {
            continue;
        };
        if !is_image(&bytes) {
            continue;
        }
        let size = bytes.len() as u64;
        if size > MAX_IMAGE_BYTES {
            return Err(too_large(&named.path, size));
        }
        read += base64_length(size);
        if read > MAX_PAGE_BYTES {
            return Err(PageError::PageTooLarge(read));
        }
        let mut uri = data_uri_prefix(&named.path);
        STANDARD.encode_string(&bytes, &mut uri);
        uris.push((&named.path, uri));
    }
    let uri_of = |path: &str| uris.iter().find(|(name, _)| *name == path).map(|it| &it.1);
    let mut inlined = String::with_capacity(html.len());
    let mut taken = 0;
    for reference in &references {
        if let Some(uri) = uri_of(&reference.path) {
            inlined.push_str(&html[taken..reference.range.start]);
            inlined.push_str(uri);
            taken = reference.range.end;
        }
    }
    inlined.push_str(&html[taken..]);
    let size = inlined.len() as u64;
    if size > MAX_PAGE_BYTES {
        return Err(PageError::PageTooLarge(size));
    }
    Ok(Inlined {
        html: inlined,
        missing: files
            .iter()
            .filter(|named| uri_of(&named.path).is_none())
            .map(|named| named.path.clone())
            .collect(),
    })
}

// ---- the page itself ------------------------------------------------------

/// As for images, the bytes are judged: a key does not start like a page.
static DOCUMENT_START: LazyLock<Regex> = LazyLock::new(|| {
    Regex::with_flags(r"^\s*<(?:!doctype\s+html|html)[\s>]", "i").expect("the pattern is fixed")
});

fn is_html_name(path: &Path) -> bool {
    let name = path.to_string_lossy().to_ascii_lowercase();
    name.ends_with(".html") || name.ends_with(".htm")
}

/// `openMediaFile`: the file the resolved path names, not one swapped in since.
fn open_as_named(path: &Path) -> Option<(fs::File, fs::Metadata)> {
    let before = fs::symlink_metadata(path).ok()?;
    if !before.is_file() {
        return None;
    }
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)
        .ok()?;
    let opened = file.metadata().ok()?;
    let same = |other: &fs::Metadata| {
        other.is_file() && other.dev() == opened.dev() && other.ino() == opened.ino()
    };
    if !same(&before) || fs::canonicalize(path).ok()? != path {
        return None;
    }
    same(&fs::symlink_metadata(path).ok()?).then_some((file, opened))
}

pub(super) fn read_page(path: &str, internal: &Internal) -> Result<String, PageError> {
    let unreadable = || PageError::File(path.to_owned());
    let mut named = candidates(path);
    named.retain(|candidate| candidate.starts_with('/'));
    let mut named = named.into_iter();
    let primary = named.next().ok_or_else(unreadable)?;
    let missing = |error: &std::io::Error| {
        matches!(
            error.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidFilename
        )
    };
    // The resolved file is checked, so a link named .html reaches no other.
    let resolved = match (fs::canonicalize(primary), named.next()) {
        (Err(error), Some(fallback)) if missing(&error) => fs::canonicalize(fallback),
        (resolved, _) => resolved,
    };
    let resolved = resolved.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            PageError::FileNotFound(path.to_owned())
        } else {
            unreadable()
        }
    })?;
    if !is_html_name(&resolved) || internal.holds(&resolved) {
        return Err(unreadable());
    }
    let (file, found) = open_as_named(&resolved).ok_or_else(unreadable)?;
    // Unlike a client's read, the caller may be sandboxed: a second hard link
    // could give any file an .html name.
    if found.nlink() != 1 {
        return Err(unreadable());
    }
    if found.len() > MAX_PAGE_BYTES {
        return Err(PageError::FileTooLarge {
            path: path.to_owned(),
            size: found.len(),
        });
    }
    let mut bytes = Vec::new();
    file.take(found.len())
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    let page = String::from_utf8_lossy(&bytes).into_owned();
    if DOCUMENT_START.find(&page).is_some() {
        Ok(page)
    } else {
        Err(unreadable())
    }
}
